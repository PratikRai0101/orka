//! Path safety and file capture, mirrored from the desktop's `packages.rs` and
//! `db.rs` so the CLI accepts and writes exactly what the app does.

use crate::error::{Error, Result};
use crate::paths::{display, said};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Component, Path, PathBuf},
};

pub use orka_core::digest;
pub use orka_core::paths::{is_env_path, is_os_metadata};

pub const ENV_FILE_ERROR: &str =
    "Secret files cannot be included in shared content. Local files are preserved.";

pub fn safe_relative(raw: &str) -> Result<PathBuf> {
    orka_core::paths::safe_relative(raw).map_err(|error| match error {
        orka_core::paths::RelativePathError::Unsafe => {
            Error::failed(format!("Unsafe relative path: {raw:?}"))
        }
        _ => relative_path_error(error),
    })
}

pub fn portable_relative(path: &Path) -> Result<String> {
    orka_core::paths::portable_relative(path).map_err(relative_path_error)
}

pub fn validate_windows_name(relative: &str) -> Result<()> {
    orka_core::paths::validate_windows_name(relative).map_err(relative_path_error)
}

fn relative_path_error(error: orka_core::paths::RelativePathError) -> Error {
    match error {
        orka_core::paths::RelativePathError::WindowsName(name) => {
            Error::failed(format!("Unsupported Windows file name: {name:?}"))
        }
        _ => Error::failed(error.to_string()),
    }
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}

/// Mirrors `packages::check_existing_directory`: every folder from `base` to
/// `target` exists and none is a symlink or a file.
pub fn check_existing_directory(base: &Path, target: &Path) -> Result<()> {
    walk_directories(base, target, false)
}

/// Mirrors `packages::safe_directory`: like `check_existing_directory`, but
/// creates missing folders one at a time.
pub fn safe_directory(base: &Path, target: &Path) -> Result<()> {
    walk_directories(base, target, true)
}

fn walk_directories(base: &Path, target: &Path, create: bool) -> Result<()> {
    if fs::symlink_metadata(base).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        return Err(Error::failed(format!("{} is a symlink", display(base))));
    }
    let relative = target
        .strip_prefix(base)
        .map_err(|_| Error::failed(format!("{} is outside the checkout", display(target))))?;
    let mut current = base.to_path_buf();
    for part in relative.components() {
        if !matches!(part, Component::Normal(_)) {
            return Err(Error::failed("Unsafe folder path"));
        }
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if is_link(&metadata) || !metadata.is_dir() => {
                return Err(Error::failed(format!(
                    "{} is a symlink or a file, so thencee left it alone",
                    display(&current)
                )))
            }
            Ok(_) => {}
            Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&current).map_err(|error| {
                    Error::failed(format!("Can't create {}: {error}", display(&current)))
                })?
            }
            Err(error) => {
                return Err(Error::failed(format!(
                    "Can't open {}: {error}",
                    display(&current)
                )))
            }
        }
    }
    Ok(())
}

/// Mirrors `db::atomic`: write a sibling temporary file, then rename it over the target.
/// Unlike the app, it keeps the mode of a file that is there, and gives a new
/// one 0644 less what the umask takes away, as Git's template gives its
/// exclude file.
pub fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    write(
        path,
        bytes,
        Mode::Replace,
        path.parent().ok_or("Missing parent folder")?,
        &|| Ok(true),
    )
    .map(|_| ())
}

/// Replaces the file only if it still has the bytes the caller inspected.
pub(crate) fn replace_if(
    path: &Path,
    bytes: &[u8],
    still: &dyn Fn() -> Result<bool>,
) -> Result<bool> {
    write(
        path,
        bytes,
        Mode::Replace,
        path.parent().ok_or("Missing parent folder")?,
        still,
    )
}

/// Like `atomic`, but never replaces anything at `path`, even something that
/// appears while it writes: `false` says something was there.
pub fn create(path: &Path, bytes: &[u8]) -> Result<bool> {
    write(
        path,
        bytes,
        Mode::Create,
        path.parent().ok_or("Missing parent folder")?,
        &|| Ok(true),
    )
}

/// Like `create`, for a small file of thencee's own in `.thencee/` of the
/// checkout at `base`, written in `TEMP` first, as a pull writes the others.
/// Where the file system can't add a file without the risk of replacing
/// one, as exFAT drives on macOS can't, it writes the file in place,
/// still never replacing anything. A write cut short there leaves part of
/// it.
pub fn create_own(base: &Path, path: &Path, bytes: &[u8]) -> Result<bool> {
    let temp = base.join(TEMP);
    safe_directory(base, &temp)?;
    write(path, bytes, Mode::CreateOwn, &temp, &|| Ok(true))
}

/// What `write` does with what is at its path.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Replaces a file there, but never a symlink.
    Replace,
    /// Never replaces anything.
    Create,
    /// Never replaces anything, and writes in place where the file system
    /// can't add a file without the risk of replacing one.
    CreateOwn,
}

/// Writes `bytes` to a temporary file in `temp` and moves it to `path`. Its
/// errors name `path`, never the temporary file. In `Mode::Replace`, `still`
/// says last, just before the move, whether it may replace what is there:
/// `false` leaves that as it is.
fn write(
    path: &Path,
    bytes: &[u8],
    mode: Mode,
    temp: &Path,
    still: &dyn Fn() -> Result<bool>,
) -> Result<bool> {
    let failed = |error: io::Error| {
        Error::failed(format!("Can't write {}: {}", display(path), said(&error)))
    };
    if mode == Mode::Replace
        && fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink())
    {
        return Err(Error::failed(format!(
            "{} is a symlink, so thencee left it alone",
            display(path)
        )));
    }
    // The umask applies to the mode a file is created with.
    #[cfg(unix)]
    let created = tempfile::Builder::new()
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o644))
        .tempfile_in(temp);
    #[cfg(not(unix))]
    let created = tempfile::NamedTempFile::new_in(temp);
    let mut staged = created.map_err(failed)?;
    // A file that is there, such as Git's exclude file in a folder shared
    // with a group, keeps its mode, which the umask may not allow.
    #[cfg(unix)]
    if let Ok(metadata) = fs::metadata(path) {
        staged
            .as_file()
            .set_permissions(metadata.permissions())
            .map_err(failed)?;
    }
    io::Write::write_all(&mut staged, bytes).map_err(failed)?;
    staged.as_file().sync_all().map_err(failed)?;
    if mode == Mode::Replace {
        let error = move_error_for_tests(path, temp);
        if error.is_none() && !still()? {
            return Ok(false);
        }
        let moved = match error {
            Some(error) => Err(error),
            None => staged.persist(path).map(drop).map_err(|error| error.error),
        };
        moved.map_err(|error| match error.kind() {
            io::ErrorKind::CrossesDevices => Error::failed(format!(
                "Can't write {}: it is on another file system than the checkout's .thencee folder, where thencee writes each file before it moves it into place",
                display(path)
            )),
            _ => failed(error),
        })?;
    } else if let Err(error) =
        move_error_for_tests(path, temp).map_or_else(|| persist_new(staged, path), Err)
    {
        return match error.kind() {
            io::ErrorKind::AlreadyExists => Ok(false),
            io::ErrorKind::Unsupported if mode == Mode::CreateOwn => create_in_place(path, bytes),
            // Writing in place instead could leave part of a file there.
            io::ErrorKind::Unsupported => Err(Error::failed(format!(
                "Can't write {}: its file system can't add a file without the risk of replacing one, as with exFAT drives on macOS ({}).",
                display(path),
                said(&error)
            ))),
            _ => Err(failed(error)),
        };
    }
    #[cfg(unix)]
    fs::File::open(path.parent().ok_or("Missing parent folder")?)
        .and_then(|folder| folder.sync_all())
        .map_err(failed)?;
    Ok(true)
}

/// Renames `staged` to `path` only if nothing is there. Debug builds fail
/// with the OS error that `THENCEE_TEST_CREATE_ERROR` names, as a file
/// system without that rename would, since tests can't mount one.
fn persist_new(staged: tempfile::NamedTempFile, path: &Path) -> io::Result<()> {
    // Unit tests honour it in release builds too.
    #[cfg(any(debug_assertions, test))]
    if let Some(code) = std::env::var("THENCEE_TEST_CREATE_ERROR")
        .ok()
        .and_then(|code| code.parse().ok())
    {
        return Err(io::Error::from_raw_os_error(code));
    }
    staged
        .persist_noclobber(path)
        .map(drop)
        .map_err(|error| error.error)
}

/// Writes `bytes` to a new file at `path`, unless something is there, with
/// no temporary file.
fn create_in_place(path: &Path, bytes: &[u8]) -> Result<bool> {
    let failed =
        |error: io::Error| Error::failed(format!("Can't write {}: {error}", display(path)));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o644);
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
        Err(error) => return Err(failed(error)),
    };
    io::Write::write_all(&mut file, bytes).map_err(failed)?;
    file.sync_all().map_err(failed)?;
    Ok(true)
}

/// Debug builds hold up the move into place of a file whose path ends with
/// what `THENCEE_TEST_MOVE` names after its colon, since tests can't time a
/// kill or mount a file system: `wait` waits a minute, so a test can kill
/// the pull with the file written but not yet in place, then exits with 9;
/// `pause` adds a `paused` file to `temp` and goes on once the test removes
/// it, so a test can change what is at `path` meanwhile; and a number fails
/// the move with that OS error, as moving a file between file systems does.
fn move_error_for_tests(path: &Path, temp: &Path) -> Option<io::Error> {
    #[cfg(any(debug_assertions, test))]
    if let Some((what, _)) = std::env::var("THENCEE_TEST_MOVE")
        .ok()
        .as_deref()
        .and_then(|value| value.split_once(':'))
        .filter(|(_, name)| path.ends_with(name))
    {
        let minute = std::time::Duration::from_secs(60);
        if what == "wait" {
            std::thread::sleep(minute);
            std::process::exit(9);
        }
        if what == "pause" {
            let (paused, start) = (temp.join("paused"), std::time::Instant::now());
            let _ = fs::write(&paused, "");
            while paused.exists() {
                if start.elapsed() > minute {
                    std::process::exit(9);
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            return None;
        }
        return what.parse().ok().map(io::Error::from_raw_os_error);
    }
    let _ = (path, temp);
    None
}

/// Whether thencee can add and replace files in `folder`: it adds one
/// there, and removes it. For a missing folder, the nearest folder above it
/// counts, as thencee would make it there, so this makes no folder. Its
/// error names no file.
pub fn writable(folder: &Path) -> io::Result<()> {
    let existing = folder
        .ancestors()
        .find(|path| path.exists())
        .unwrap_or(folder);
    let probe = existing.join(format!(".thencee-{}", uuid::Uuid::new_v4()));
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)?;
    fs::remove_file(&probe)
}

/// Where a pull writes each file of the checkout before it moves it into
/// place: in thencee's own folder, which its `.gitignore` hides. So a pull
/// that stops on the way, also one killed or stopped with Ctrl-C, leaves no
/// file Git can commit and none in a skill's folder. Each pull empties it.
pub const TEMP: &str = ".thencee/tmp";

/// Mirrors `packages::write_file`: safe parent folders, atomic bytes, and the
/// package's executable bit on Unix. Unlike the app, it writes the bytes in
/// `TEMP` of the checkout at `base` first, and asks `still` last, just
/// before they replace what is at `path`, whether they may: `false` leaves
/// that as it is, and makes no folder, so one you deleted meanwhile stays
/// deleted.
pub fn write_file(
    base: &Path,
    path: &Path,
    bytes: &[u8],
    executable: bool,
    still: &dyn Fn() -> Result<bool>,
) -> Result<bool> {
    let parent = path.parent().ok_or("Missing parent folder")?;
    let temp = base.join(TEMP);
    safe_directory(base, &temp)?;
    let ready = || -> Result<bool> {
        if !still()? {
            return Ok(false);
        }
        safe_directory(base, parent)?;
        Ok(true)
    };
    if !write(path, bytes, Mode::Replace, &temp, &ready)? {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if executable { 0o755 } else { 0o644 };
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
            .map_err(|error| Error::failed(format!("Can't write {}: {error}", display(path))))?;
    }
    #[cfg(not(unix))]
    let _ = executable;
    Ok(true)
}

/// A file read from disk with its manifest entry `{path, hash, size, executable}`.
#[derive(Clone, Debug)]
pub struct Captured {
    pub entry: Value,
    pub bytes: Vec<u8>,
}

/// Mirrors `packages::capture_file`.
pub fn capture_file(path: &Path, name: &str) -> Result<Captured> {
    if is_env_path(name) {
        return Err(Error::failed(ENV_FILE_ERROR));
    }
    let read = |error: io::Error| Error::failed(format!("Can't read {}: {error}", display(path)));
    if fs::symlink_metadata(path)
        .map_err(read)?
        .file_type()
        .is_symlink()
    {
        return Err(Error::failed("Symlinked files are excluded"));
    }
    let bytes = fs::read(path).map_err(read)?;
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).map_err(read)?.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let executable = false;
    Ok(Captured {
        entry: json!({"path":name,"hash":digest(&bytes),"size":bytes.len(),"executable":executable}),
        bytes,
    })
}

/// Mirrors `packages::directory`: every file in a skill folder but its
/// operating-system metadata, sorted by path, within the service's size
/// limits and with no symlinks or ENV files.
pub fn directory(path: &Path) -> Result<Vec<Captured>> {
    if fs::symlink_metadata(path)
        .map_err(|error| Error::failed(format!("Can't read {}: {error}", display(path))))?
        .file_type()
        .is_symlink()
    {
        return Err(Error::failed("Symlinked packages are excluded"));
    }
    let mut files = Vec::new();
    let mut total = 0;
    for (relative, file) in walk_files(path)? {
        if is_env_path(&relative) {
            return Err(Error::failed(ENV_FILE_ERROR));
        }
        let captured = capture_file(&file, &relative)?;
        let size = captured.bytes.len() as u64;
        total += size;
        if files.len() >= 200 || total > 4_000_000 || size > 1_000_000 {
            return Err(Error::failed("Skill exceeds size limits"));
        }
        files.push(captured);
    }
    files.sort_by(|a, b| a.entry["path"].as_str().cmp(&b.entry["path"].as_str()));
    if !files.iter().any(|file| file.entry["path"] == "SKILL.md") {
        return Err(Error::failed("Skill is missing SKILL.md"));
    }
    Ok(files)
}

/// The hash of every file below `root`, keyed by portable relative path. A
/// symlink anywhere below it is an error, so callers never follow one.
pub fn folder_hashes(root: &Path) -> Result<BTreeMap<String, String>> {
    walk_files(root)?
        .into_iter()
        .map(|(relative, path)| {
            let bytes = fs::read(&path).map_err(|error| {
                Error::failed(format!("Can't read {}: {error}", display(&path)))
            })?;
            Ok((relative, digest(&bytes)))
        })
        .collect()
}

/// Every file below `root` but operating-system metadata, which is no part of
/// anything thencee writes, by portable relative path, with its path. A
/// symlink anywhere below it is an error.
pub fn walk_files(root: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        let entries = fs::read_dir(&folder)
            .map_err(|error| Error::failed(format!("Can't read {}: {error}", display(&folder))))?;
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).map_err(|error| {
                Error::failed(format!("Can't read {}: {error}", display(&path)))
            })?;
            if is_link(&metadata) {
                return Err(Error::failed("Package contains symlink"));
            }
            if metadata.is_dir() {
                pending.push(path);
            } else if metadata.is_file() {
                let relative = path.strip_prefix(root).map_err(|error| error.to_string())?;
                // Before the name is checked, so `Icon\r` stays out too.
                if !orka_core::paths::is_os_metadata_path(relative) {
                    found.push((portable_relative(relative)?, path));
                }
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_must_stay_inside() {
        for unsafe_path in [
            "",
            "/etc/passwd",
            "../outside",
            "a/../../b",
            "./a",
            "a\\b",
            "a\nb",
        ] {
            assert!(safe_relative(unsafe_path).is_err(), "{unsafe_path:?}");
        }
        assert_eq!(
            safe_relative("notes/plan.md").unwrap(),
            Path::new("notes/plan.md")
        );
        assert_eq!(
            portable_relative(&Path::new("a").join("b").join("c.md")).unwrap(),
            "a/b/c.md"
        );
    }

    #[test]
    fn windows_names_follow_the_app() {
        for name in [
            "CON", "aux.txt", "COM1", "lpt²", "name.", "name ", "a:b", "x*y",
        ] {
            assert!(validate_windows_name(name).is_err(), "{name}");
        }
        assert!(validate_windows_name("COM10/notes.md").is_ok());
    }

    #[test]
    fn env_files_are_recognized() {
        for path in [".env", "config/.env.local", "prod.env", "A/.ENV"] {
            assert!(is_env_path(path), "{path}");
        }
        assert!(!is_env_path("environment.md"));
    }

    #[cfg(unix)]
    #[test]
    fn folders_refuse_symlinks_on_the_way() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("link")).unwrap();
        let error = safe_directory(root.path(), &root.path().join("link/inner")).unwrap_err();
        assert!(error.message.contains("symlink"));
        assert!(!outside.path().join("inner").exists());

        fs::write(root.path().join("file"), "").unwrap();
        assert!(safe_directory(root.path(), &root.path().join("file/inner")).is_err());

        safe_directory(root.path(), &root.path().join("new/deeper")).unwrap();
        assert!(root.path().join("new/deeper").is_dir());
        assert!(check_existing_directory(root.path(), &root.path().join("missing")).is_err());
        assert!(safe_directory(root.path(), Path::new("/elsewhere")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn writes_replace_files_but_not_symlinks() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("dir/run.sh");
        write_file(root.path(), &target, b"echo hi", true, &|| Ok(true)).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"echo hi");
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o755
        );
        let secret = root.path().join("secret");
        fs::write(&secret, "keep").unwrap();
        let link = root.path().join("dir/link.md");
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        assert!(write_file(root.path(), &link, b"overwrite", false, &|| Ok(true)).is_err());
        assert_eq!(fs::read(&secret).unwrap(), b"keep");
    }

    /// A file goes through `TEMP`, so nothing but the file itself lands
    /// where it goes, also for a pull that stops on the way.
    #[test]
    fn files_are_written_through_thencees_own_folder() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("dir").join("a.md");
        write_file(root.path(), &target, b"a", false, &|| Ok(true)).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"a");
        let names = |folder: &Path| -> Vec<_> {
            fs::read_dir(folder)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect()
        };
        assert_eq!(names(&root.path().join("dir")), ["a.md"]);
        assert!(names(&root.path().join(TEMP)).is_empty());
    }

    /// Errors name the file being written, never the temporary file, whose
    /// name means nothing to you, and say what the OS said.
    #[test]
    fn errors_name_the_file_never_the_temporary_one() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("AGENTS.md");
        let missing = root.path().join("missing");
        // tempfile's own error names its temporary file, on every platform.
        let theirs = tempfile::NamedTempFile::new_in(&missing).unwrap_err();
        assert!(theirs.to_string().contains(" at path "), "{theirs}");
        let error = write(&path, b"a", Mode::Replace, &missing, &|| Ok(true)).unwrap_err();
        let said = error
            .message
            .strip_prefix(&format!("Can't write {}: ", display(&path)))
            .unwrap_or_else(|| panic!("{}", error.message));
        assert!(
            said.contains("(os error ") && !said.contains("at path") && !said.contains("missing"),
            "{said}"
        );
    }

    #[test]
    fn skill_folders_match_the_app_manifest() {
        let root = tempfile::tempdir().unwrap();
        let skill = root.path().join("review");
        fs::create_dir_all(skill.join("scripts")).unwrap();
        fs::write(skill.join("SKILL.md"), "# Review\n").unwrap();
        fs::write(skill.join("scripts/check.sh"), "exit 0\n").unwrap();
        // Operating-system metadata is no part of it, `Icon\r` included,
        // whose name no path may have. Windows allows no such name.
        fs::create_dir_all(skill.join("__MACOSX/scripts")).unwrap();
        let mut metadata = vec![
            ".DS_Store",
            "._.env",
            "__MACOSX/scripts/._check.sh",
            "scripts/._check.sh",
        ];
        if cfg!(unix) {
            metadata.push("Icon\r");
        }
        for name in metadata {
            fs::write(skill.join(name), "metadata").unwrap();
        }
        let files = directory(&skill).unwrap();
        let entries: Vec<_> = files.iter().map(|file| file.entry.clone()).collect();
        assert_eq!(
            Value::Array(entries),
            json!([
                {"path":"SKILL.md","hash":digest(b"# Review\n"),"size":9,"executable":false},
                {"path":"scripts/check.sh","hash":digest(b"exit 0\n"),"size":7,"executable":false},
            ])
        );
        fs::write(skill.join(".env"), "TOKEN=1").unwrap();
        assert_eq!(directory(&skill).unwrap_err().message, ENV_FILE_ERROR);
        fs::remove_file(skill.join(".env")).unwrap();
        fs::remove_file(skill.join("SKILL.md")).unwrap();
        assert_eq!(
            directory(&skill).unwrap_err().message,
            "Skill is missing SKILL.md"
        );
    }

    #[test]
    fn digest_is_lowercase_sha256() {
        assert_eq!(
            digest(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
