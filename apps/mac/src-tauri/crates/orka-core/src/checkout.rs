//! Read-only Git checkout identity used by thencee and the native companion.

use std::{
    fs,
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::Command,
};

type Result<T> = std::result::Result<T, String>;
pub const NEEDS_GIT: &str = "thencee needs Git. Install Git and try again.";

/// `fs::canonicalize` without Windows' `\\?\` prefix on ordinary drive paths,
/// so Git, Claude Code's folder names and messages see the usual form.
pub fn canonical(path: &Path) -> io::Result<PathBuf> {
    let path = fs::canonicalize(path)?;
    if cfg!(windows) {
        if let Some(plain) = path.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
            if plain.as_bytes().get(1) == Some(&b':') && plain.len() < 260 {
                return Ok(PathBuf::from(plain));
            }
        }
    }
    Ok(path)
}

/// A path for messages, without the `\\?\` prefix Windows adds to canonical
/// paths. On Windows its separators are all Windows' own, though thencee
/// joins paths such as `.thencee/checkout-id` to a folder as they are.
pub fn display(path: &Path) -> String {
    let text = path.display().to_string();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    if cfg!(windows) {
        text.replace('/', r"\")
    } else {
        text.to_owned()
    }
}

/// Mirrors `discovery::git_metadata` (16 KB) and `indexer::small_git_file`
/// (8 KB): a small regular file's text.
pub fn small_file(path: &Path, limit: u64) -> Option<String> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > limit {
        return None;
    }
    let mut text = String::new();
    fs::File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= limit).then_some(text)
}

fn git_metadata(path: &Path) -> Option<String> {
    small_file(path, 16 * 1024)
}

fn resolved(path: &Path) -> PathBuf {
    canonical(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Mirrors `discovery::git_dirs`: the checkout's Git folder and the common
/// folder it shares with other worktrees.
pub fn git_dirs(root: &Path) -> Option<(PathBuf, PathBuf)> {
    let git = root.join(".git");
    if git.is_dir() {
        let directory = canonical(&git).ok()?;
        return Some((directory.clone(), directory));
    }
    let value = git_metadata(&git)?;
    let target = value.trim().strip_prefix("gitdir:")?.trim();
    if target.is_empty() {
        return None;
    }
    let directory = resolved(&root.join(target));
    let common = match git_metadata(&directory.join("commondir")) {
        Some(common) if !common.trim().is_empty() => resolved(&directory.join(common.trim())),
        _ => directory.clone(),
    };
    Some((directory, common))
}

/// Mirrors `discovery::remote_urls` without the display-only include lookup:
/// remote URLs from the checkout's own config, origin first.
pub fn remote_urls(root: &Path) -> Result<(Vec<String>, Vec<String>)> {
    if !root.join(".git").exists() {
        return Ok(Default::default());
    }
    let (directory, common) = git_dirs(root).ok_or("Invalid Git directory")?;
    let config = if directory.join("config").is_file() {
        directory.join("config")
    } else if common != directory {
        common.join("config")
    } else {
        return Ok(Default::default());
    };
    let file = fs::File::open(config).map_err(|error| error.to_string())?;
    let mut other = Vec::new();
    let mut origin = Vec::new();
    let mut current = String::new();
    for line in BufReader::new(file.take(1_000_000)).lines() {
        let line = match line {
            Ok(line) => line,
            Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
                return Ok(Default::default())
            }
            Err(error) => return Err(error.to_string()),
        };
        let line = line.trim();
        if line.starts_with('[') {
            current = line.to_owned();
        } else if current.starts_with("[remote ") {
            if let Some((key, value)) = line.split_once('=') {
                if key.trim() == "url" {
                    let urls = if current == "[remote \"origin\"]" {
                        &mut origin
                    } else {
                        &mut other
                    };
                    urls.push(value.trim().trim_matches('"').to_owned());
                }
            }
        }
    }
    Ok((origin, other))
}

/// The normalized primary remote, matching the CLI's link selection.
pub fn primary_remote(origin: &[String], other: &[String]) -> Option<String> {
    origin
        .last()
        .or(other.first())
        .and_then(|url| crate::sources::key_for_remote(url))
}

/// Git in `root` without inherited `GIT_*` settings, as the app runs it.
pub fn command(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    command.arg("-C").arg(root).args(args);
    command
}

/// The paths `git rev-parse` gives for `args` in `root`, canonical. Git
/// gives some relative to the folder it runs in, `root`. Its
/// `--path-format=absolute` needs Git 2.31, and older Git prints it back as
/// if it were a path. When Git can't give them, what it says.
pub fn rev_parse_paths(root: &Path, args: &[&str]) -> Result<Vec<PathBuf>> {
    let mut all = vec!["rev-parse"];
    all.extend(args);
    let output = command(root, &all)
        .output()
        .map_err(|_| NEEDS_GIT.to_owned())?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        return Err(match said.trim() {
            "" => format!("Git stopped with {}", output.status),
            said => format!("Git says: {said}"),
        });
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| {
            // So does Git before 2.5 with `--git-common-dir`, as with any
            // option it doesn't know.
            if args.contains(&line) {
                return Err("thencee needs Git 2.7 or later.".into());
            }
            let path = root.join(line);
            canonical(&path).map_err(|error| format!("Git names {}: {error}", display(&path)))
        })
        .collect()
}

/// Identify a working tree as Git sees it and bind its own administration
/// directory and shared repository. Branch and file changes leave these
/// directory identities alone. Recreating a checkout at the same name does
/// not give it the old link, even when it uses the same remote.
pub fn fingerprint(root: &Path) -> Result<(String, PathBuf)> {
    let found = rev_parse_paths(root, &["--show-toplevel", "--git-dir", "--git-common-dir"])?;
    let [worktree, directory, common] = found.as_slice() else {
        return Err("Git did not identify this checkout.".into());
    };
    if worktree != root || git_dirs(root).as_ref() != Some(&(directory.clone(), common.clone())) {
        return Err("Git identifies a different checkout or Git directory.".into());
    }
    Ok((identity([worktree, directory, common])?, directory.clone()))
}

/// Recheck a previously Git-verified checkout without depending on Git being
/// in the assistant hook's PATH. All three directory identities must match.
pub fn local_fingerprint(root: &Path) -> Result<String> {
    let (directory, common) = git_dirs(root).ok_or("Invalid Git directory")?;
    identity([root, &directory, &common])
}

fn identity(paths: [&Path; 3]) -> Result<String> {
    let identities = paths.map(|path| {
        directory_identity(path)
            .map_err(|error| format!("Can't identify {}: {error}", display(path)))
    });
    let [worktree, git_identity, common] = identities;
    Ok(crate::digest(
        serde_json::json!(["checkout-v1", worktree?, git_identity?, common?])
            .to_string()
            .as_bytes(),
    ))
}

#[cfg(unix)]
fn directory_identity(path: &Path) -> std::io::Result<String> {
    use std::os::unix::fs::MetadataExt as _;
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let created = metadata
        .created()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |time| time.as_nanos());
    Ok(format!("{}:{}:{created}", metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
fn directory_identity(path: &Path) -> std::io::Result<String> {
    use std::{
        io,
        os::windows::{fs::OpenOptionsExt as _, io::AsRawHandle as _},
    };
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES,
    };

    let file = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The handle remains live while Windows reads this directory's identity.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
        != FILE_ATTRIBUTE_DIRECTORY
        || info.nFileIndexHigh == 0 && info.nFileIndexLow == 0
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(format!(
        "{}:{}:{}:{}:{}",
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
        info.ftCreationTime.dwHighDateTime,
        info.ftCreationTime.dwLowDateTime
    ))
}

#[cfg(not(any(unix, windows)))]
fn directory_identity(_: &Path) -> std::io::Result<String> {
    Err(std::io::ErrorKind::Unsupported.into())
}
