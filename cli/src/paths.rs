use crate::error::{Error, Result};
use serde::{de::DeserializeOwned, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// Debug builds can run against a throwaway home folder, so tests never read or
/// write the real one or its keychain. Mirrors `db::home` and `ORKA_TEST_HOME`.
pub fn test_home() -> Option<PathBuf> {
    // Unit tests honour it in release builds too.
    #[cfg(any(debug_assertions, test))]
    if let Some(path) = std::env::var_os("THENCEE_TEST_HOME") {
        return Some(path.into());
    }
    None
}

/// A build without test support would ignore `THENCEE_TEST_HOME` and use
/// your real home folder, keychain and service manager, so a test that runs
/// one gets this error instead, before thencee does anything.
pub fn refuse_test_home() -> Result<()> {
    if cfg!(any(debug_assertions, test)) || std::env::var_os("THENCEE_TEST_HOME").is_none() {
        return Ok(());
    }
    Err(Error::failed(
        "THENCEE_TEST_HOME is set, and this release build of thencee can't use a test home: it would use your own home folder, keychain and service manager. Run tests with a debug build.",
    ))
}

pub fn home() -> Result<PathBuf> {
    test_home()
        .or_else(dirs::home_dir)
        .ok_or_else(|| Error::failed("Can't find your home folder."))
}

/// `~/.thencee`, which holds the sign-in metadata and links.
pub fn state_root() -> Result<PathBuf> {
    Ok(home()?.join(".thencee"))
}

/// Creates a folder only its owner can open (0700 on Unix), along with any
/// folders between it and `~/.thencee`.
pub fn private_dir(path: &Path) -> Result<()> {
    fs::create_dir_all(path).map_err(|error| write_error(path, &error))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let root = state_root().ok().filter(|root| path.starts_with(root));
        for folder in path.ancestors() {
            fs::set_permissions(folder, fs::Permissions::from_mode(0o700))
                .map_err(|error| write_error(folder, &error))?;
            if root.as_deref().is_none_or(|root| folder == root) {
                break;
            }
        }
    }
    Ok(())
}

/// Replaces a file atomically with owner-only permissions (0600 on Unix). On
/// Windows the file inherits the user profile's private access list.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().ok_or("Missing parent folder")?;
    private_dir(parent)?;
    let mut staged =
        tempfile::NamedTempFile::new_in(parent).map_err(|error| write_error(path, &error))?;
    io::Write::write_all(&mut staged, bytes).map_err(|error| write_error(path, &error))?;
    staged
        .as_file()
        .sync_all()
        .map_err(|error| write_error(path, &error))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(staged.path(), fs::Permissions::from_mode(0o600))
            .map_err(|error| write_error(path, &error))?;
    }
    // Windows won't replace a file while another process has it open, even
    // for the moment it takes to read it, so it gets half a second to close.
    let mut tries = 0;
    loop {
        match staged.persist(path) {
            Ok(_) => return Ok(()),
            Err(error) if tries < 50 && in_use(&error.error) => {
                tries += 1;
                staged = error.file;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => return Err(write_error(path, &error.error)),
        }
    }
}

/// Whether Windows refused to change a file because another process has it
/// open: `ERROR_ACCESS_DENIED` or `ERROR_SHARING_VIOLATION`.
fn in_use(error: &io::Error) -> bool {
    cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32))
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(Error::failed(format!(
                "Can't read {}: {error}",
                display(path)
            )))
        }
    };
    serde_json::from_slice(&bytes).map(Some).map_err(|_| {
        Error::failed(format!(
            "{} is damaged. Move it aside and try again.",
            display(path)
        ))
    })
}

pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    write_private(path, &bytes)
}

pub fn remove_file(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Error::failed(format!(
            "Can't remove {}: {error}",
            display(path)
        ))),
    }
}

pub use orka_core::checkout::{canonical, display};

fn write_error(path: &Path, error: &io::Error) -> Error {
    Error::failed(format!("Can't write {}: {}", display(path), said(error)))
}

/// What `error` says, for a message. tempfile's own errors end with
/// " at path " and the temporary file's path, which means nothing to you,
/// on every platform, so that part goes and the OS's words stay.
pub fn said(error: &io::Error) -> String {
    let text = error.to_string();
    match (error.get_ref(), text.split_once(" at path ")) {
        (Some(_), Some((said, _))) => said.to_owned(),
        _ => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn private_files_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join(".thencee");
        let file = folder.join("credentials.json");
        write_private(&file, b"{}").unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&folder), 0o700);
        assert_eq!(mode(&file), 0o600);

        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        write_private(&file, b"{\"changed\":true}").unwrap();
        assert_eq!(mode(&folder), 0o700);
        assert_eq!(mode(&file), 0o600);
        assert_eq!(fs::read(&file).unwrap(), b"{\"changed\":true}");
    }

    /// Windows won't replace a file that another process is reading, so the
    /// write waits for the reader to close it.
    #[cfg(windows)]
    #[test]
    fn a_write_waits_for_a_reader_to_close_the_file() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("version.json");
        fs::write(&file, "old").unwrap();
        let reader = fs::File::open(&file).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(100));
                drop(reader);
            });
            write_private(&file, b"new").unwrap();
        });
        assert_eq!(fs::read(&file).unwrap(), b"new");
    }

    /// tempfile's errors name its temporary file; a message names the file
    /// being written and keeps only what the OS said.
    #[test]
    fn messages_keep_only_what_the_os_said() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("config.json");
        let error = tempfile::NamedTempFile::new_in(home.path().join("missing")).unwrap_err();
        assert!(error.to_string().contains(" at path "), "{error}");
        // A folder that isn't there: ENOENT, or on Windows ERROR_PATH_NOT_FOUND.
        let os = io::Error::from_raw_os_error(if cfg!(windows) { 3 } else { 2 });
        let expected = format!("Can't write {}: {os}", display(&path));
        assert_eq!(write_error(&path, &error).message, expected);
        assert_eq!(write_error(&path, &os).message, expected);
    }

    /// thencee joins paths such as `.thencee/checkout-id` to a folder as
    /// they are, so on Windows a message shows Windows' separator in their
    /// place. Elsewhere a backslash belongs to a file's name, and stays.
    #[test]
    fn messages_show_the_systems_separators() {
        let path = Path::new("app").join(".thencee/checkout-id");
        let parts = Path::new("app").join(".thencee").join("checkout-id");
        assert_eq!(display(&path), parts.display().to_string());
        #[cfg(unix)]
        assert_eq!(display(Path::new(r"app/a\b")), r"app/a\b");
    }

    #[test]
    fn damaged_json_names_the_file() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("links.json");
        fs::write(&file, "{").unwrap();
        let error = read_json::<serde_json::Value>(&file).unwrap_err();
        assert!(error.message.contains("links.json is damaged"));
        assert!(
            read_json::<serde_json::Value>(&home.path().join("missing.json"))
                .unwrap()
                .is_none()
        );
    }
}
