//! thencee's blocks in Git's exclude file (`info/exclude`), which every
//! worktree of a repository shares, and the `.gitignore` that keeps
//! thencee's own folder hidden if the shared file changes.

use crate::error::{Error, Result};
use crate::files::{self, digest};
use crate::git;
use crate::paths::{canonical, display};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

/// thencee's own folder. It stays in the blocks whatever a checkout holds
/// there: nothing in it is yours to commit, and `git add -A` must never add
/// the team's mirrored knowledge.
pub const OWN: &str = ".thencee/";

/// The `.gitignore` in thencee's own folder. It ignores everything there,
/// itself too, so the folder stays hidden when thencee can't update the
/// exclude file, as when that file is a link or another pull holds it.
pub const OWN_IGNORE: &str = ".thencee/.gitignore";

/// Writes `OWN_IGNORE` in the checkout at `root` when it's missing, never
/// through a link and never in place of anything, in place where the file
/// system needs that (`files::create_own`). One you changed, or that Git
/// tracks, stays as it is.
pub fn hide_own(root: &Path, tracked: &BTreeSet<String>) -> Result<()> {
    if tracked.contains(OWN_IGNORE) {
        return Ok(());
    }
    let path = root.join(OWN_IGNORE);
    files::safe_directory(root, path.parent().ok_or("Missing parent folder")?)?;
    // Something there stays as it is, so nothing goes through `files::TEMP`
    // for it: a pull may be emptying that folder, as `open` doesn't wait.
    if fs::symlink_metadata(&path).is_ok() {
        return Ok(());
    }
    files::create_own(root, &path, b"*\n").map(|_| ())
}

/// The exclude file of the checkout at `root`, or the `info` folder that
/// holds it, when it is a link. Other repositories may share it, so thencee
/// leaves it alone.
pub fn link(root: &Path) -> Option<PathBuf> {
    let file = git::exclude_file(root).ok()?;
    let found = [file.parent(), Some(file.as_path())]
        .into_iter()
        .flatten()
        .find(|path| {
            fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink())
        })
        .map(Path::to_path_buf);
    found
}

/// Provider settings contain a user's executable path and stay local. Keep
/// hook rules independent of the blocks that pull recalculates.
pub(crate) fn protect_prompt_hook(root: &Path, relative: &str, install: bool) -> Result<()> {
    let target = root.join(relative);
    let file = git::exclude_file(root)?;
    if link(root).is_some() {
        return if !install || git::ignored(&target) == Some(true) {
            Ok(())
        } else {
            Err(Error::failed("Git's exclude file is linked. Ignore the provider's local hook file before installing."))
        };
    }
    let parent = file.parent().ok_or("Missing Git info folder")?;
    if !install && !parent.exists() {
        return Ok(());
    }
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let _lock = Lock::take(&file, WAIT, git::shared_with_group(root))?
        .ok_or("The Git exclude file needs a file system that supports locking.")?;
    let old = crate::hook_context::read_bytes(&file, 1_048_576)?;
    let current = std::str::from_utf8(old.as_deref().unwrap_or_default())
        .map_err(|_| "Git's exclude file is not UTF-8.")?;
    let root_id = digest(root.as_os_str().as_encoded_bytes());
    let rule = format!("# thencee prompt hook {root_id} {relative}\n/{relative}\n");
    let own = current
        .match_indices(&rule)
        .find(|(offset, _)| *offset == 0 || current.as_bytes()[offset - 1] == b'\n')
        .map(|(offset, _)| offset);
    if !install && own.is_none() {
        return Ok(());
    }
    let ignored = git::ignored(&target) == Some(true);
    if install && ignored {
        let another_installation = current.lines().any(|line| {
            line.starts_with("# thencee prompt hook ") && line.ends_with(&format!(" {relative}"))
        });
        if own.is_some() || !another_installation {
            return Ok(());
        }
    }
    if install && !ignored {
        let common =
            git::common_dir(root).ok_or("Can't find the repository's shared Git folder")?;
        let worktrees = git::worktrees(root, &common).ok_or("Can't inspect other Git worktrees")?;
        if worktrees
            .into_iter()
            .filter(|worktree| worktree.path != root)
            .any(|worktree| {
                let sibling = worktree.path.join(relative);
                sibling.exists() && git::ignored(&sibling) != Some(true)
            })
        {
            return Err(Error::failed("Another Git worktree has a visible provider settings file. Keep your prompt hook in a repository whose local settings are ignored."));
        }
    }
    let next = if install {
        if own.is_some() {
            return Err(Error::failed(
                "Git includes the provider's hook file. Review the ignore rules first.",
            ));
        }
        let newline = if current.is_empty() || current.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        format!("{current}{newline}{rule}")
    } else {
        let mut next = current.to_owned();
        let start = own.expect("found owned exclude lines");
        next.replace_range(start..start + rule.len(), "");
        next
    };
    let unchanged = || Ok(crate::hook_context::read_bytes(&file, 1_048_576)? == old);
    let written = if old.is_some() {
        files::replace_if(&file, next.as_bytes(), &unchanged)?
    } else {
        files::create(&file, next.as_bytes())?
    };
    if !written {
        return Err(Error::failed(
            "Git's exclude file changed. Try the command again.",
        ));
    }
    if install && git::ignored(&target) != Some(true) {
        files::replace_if(&file, current.as_bytes(), &|| {
            Ok(
                crate::hook_context::read_bytes(&file, 1_048_576)?.as_deref()
                    == Some(next.as_bytes()),
            )
        })?;
        return Err(Error::failed(
            "Git includes the provider's hook file. Review the ignore rules first.",
        ));
    }
    Ok(())
}

const BLOCK_START: &str = "# thencee: files written by `thencee pull`";
const BLOCK_NOTE: &str = " (managed; edits inside are replaced)";
const BLOCK_END: &str = "# thencee: end";

/// The first line of the block for the checkout at `root`. Linked worktrees
/// share one exclude file, so each keeps its own block.
fn block_start(root: &Path) -> String {
    let root: String = root
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    format!("{BLOCK_START} in {root}{BLOCK_NOTE}")
}

/// The checkout a block's first line names.
fn named(line: &str) -> Option<&str> {
    line.strip_prefix(BLOCK_START)?
        .strip_prefix(" in ")?
        .strip_suffix(BLOCK_NOTE)
}

/// A checkout of this repository, whose block stays.
struct Checkout {
    path: PathBuf,
    /// Whether its folder is there: a locked worktree's may be on a drive
    /// that isn't mounted.
    readable: bool,
}

/// The checkouts of this repository: the worktrees Git lists that are still
/// there or that `git worktree lock` keeps, and those that the blocks in
/// `text` name and that are still checkouts of this repository. Git doesn't
/// list a main checkout whose Git folder is elsewhere, as with
/// `--separate-git-dir` or a submodule: it names that folder instead, and
/// keeps no record of the checkout, so it is found among the `linked`
/// checkouts. Nor does Git list one moved by hand. With them, the worktrees
/// Git lists as missing, with this system's separators. `None` when Git
/// can't list its worktrees.
fn checkouts(root: &Path, text: &str, linked: &[PathBuf]) -> Option<(Vec<Checkout>, Vec<PathBuf>)> {
    let common = git::common_dir(root)?;
    let mut found = Vec::new();
    let mut missing = Vec::new();
    for worktree in git::worktrees(root, &common)? {
        if worktree.prunable {
            missing.push(worktree.path.components().collect());
        }
        match canonical(&worktree.path) {
            Ok(path) if path == common => {
                found.extend(
                    linked
                        .iter()
                        .filter(|checkout| git::git_dir(checkout).as_ref() == Some(&common))
                        .filter_map(|checkout| canonical(checkout).ok())
                        .map(|path| Checkout {
                            path,
                            readable: true,
                        }),
                );
            }
            Ok(path) => found.push(Checkout {
                path,
                readable: true,
            }),
            // With this system's separators, which Git's `C:/` lacks.
            Err(_) if worktree.locked => found.push(Checkout {
                path: worktree.path.components().collect(),
                readable: false,
            }),
            Err(_) => {}
        }
    }
    for named in text.lines().filter_map(named) {
        let Ok(path) = canonical(Path::new(named)) else {
            continue;
        };
        if !found.iter().any(|checkout| checkout.path == path) && git::checkout_of(&path, &common) {
            found.push(Checkout {
                path,
                readable: true,
            });
        }
    }
    Some((found, missing))
}

/// The record of the last pull in a checkout, as far as its block goes.
pub struct Recorded {
    /// The folder the checkout was in, which its block names. So a worktree
    /// that `git worktree move` moved keeps its block until it pulls again.
    pub root: PathBuf,
    /// What thencee wrote or staged there, by path with its hash.
    pub files: BTreeMap<String, String>,
}

/// What a pull did with Git's exclude file.
pub struct Update {
    pub file: PathBuf,
    /// The paths no block hides, because a checkout has a file of yours
    /// there, each with that checkout.
    pub visible: Vec<(String, PathBuf)>,
    /// The worktrees Git lists whose folder is missing, as after a move or
    /// deletion by hand. No pull can read them.
    pub missing: Vec<PathBuf>,
    /// Whether the file was updated without the lock, because its file
    /// system can't lock files.
    pub unlocked: bool,
}

/// Writes `paths` (relative to the checkout) into the checkout's managed block
/// of `info/exclude`. Git applies every block in every worktree. A path
/// stays in the blocks only while
/// no checkout thencee can read has a file of yours there; otherwise it
/// leaves every block. `OWN` always stays. `recorded` gives the record of
/// the last pull in a checkout, or `None` when it has none there. `linked`
/// lists the checkouts thencee links. The blocks of checkouts that are gone
/// go; when Git can't list them, every other block stays. An exclude file or
/// `info` folder that is a link may be shared with other repositories, so it
/// is left alone.
pub fn update(
    root: &Path,
    paths: &BTreeSet<String>,
    linked: &[PathBuf],
    recorded: impl Fn(&Path) -> Option<Recorded>,
) -> Result<Update> {
    let file = git::exclude_file(root)?;
    if let Some(link) = link(root) {
        return Err(Error::failed(format!(
            "{} is a link, which other repositories may share, so thencee left it alone",
            display(&link)
        )));
    }
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| Error::failed(format!("Can't create {}: {error}", display(parent))))?;
    }
    // Pulls in other worktrees read and write the same file.
    let lock = Lock::take(&file, WAIT, git::shared_with_group(root))?;
    let current = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            return Err(Error::failed(format!(
                "Can't read {}: {error}",
                display(&file)
            )))
        }
    };
    let start = block_start(root);
    let (checkouts, missing) = checkouts(root, &current, linked).unzip();
    let mut readable = vec![root.to_path_buf()];
    readable.extend(
        checkouts
            .iter()
            .flatten()
            .filter(|checkout| checkout.readable && checkout.path != root)
            .map(|checkout| checkout.path.clone()),
    );
    let records: Vec<(PathBuf, Option<Recorded>)> = readable
        .into_iter()
        .map(|checkout| {
            let record = recorded(&checkout);
            (checkout, record)
        })
        .collect();
    let live: Option<BTreeSet<String>> = checkouts.as_ref().map(|checkouts| {
        checkouts
            .iter()
            .map(|checkout| block_start(&checkout.path))
            .chain(
                records
                    .iter()
                    .filter_map(|(_, record)| Some(block_start(&record.as_ref()?.root))),
            )
            .collect()
    });
    // Every path a block will hide: these, and those in the other blocks
    // that stay.
    let mut hidden = paths.clone();
    let lines: Vec<&str> = current.lines().collect();
    for (first, last) in blocks(&lines) {
        if lines[first] != start && live.as_ref().is_none_or(|live| live.contains(lines[first])) {
            hidden.extend(
                lines[first + 1..last]
                    .iter()
                    .filter_map(|line| unpattern(line)),
            );
        }
    }
    let pathspecs: BTreeSet<String> = hidden
        .iter()
        .map(|path| path.trim_end_matches('/').to_owned())
        .collect();
    let mut visible = Vec::new();
    for (checkout, record) in &records {
        let recorded = record.as_ref().map(|record| &record.files);
        // A tracked file is never hidden. When Git can't say, every file
        // counts as untracked.
        let tracked = git::tracked(checkout, &pathspecs).unwrap_or_default();
        for path in hidden.iter().filter(|path| *path != OWN) {
            if yours(checkout, path, recorded, &tracked) {
                visible.push((path.clone(), checkout.clone()));
            }
        }
    }
    visible.sort();
    let removed: BTreeSet<String> = visible.iter().map(|(path, _)| path.clone()).collect();
    let kept: BTreeSet<String> = paths.difference(&removed).cloned().collect();
    let updated = with_block(&current, &start, &kept, live.as_ref(), &removed);
    if updated != current {
        crate::files::atomic(&file, updated.as_bytes())?;
    }
    Ok(Update {
        file,
        visible,
        missing: missing.unwrap_or_default(),
        unlocked: lock.is_none(),
    })
}

/// How long a pull waits for another to finish with the exclude file, or
/// with its checkout.
pub const WAIT: Duration = Duration::from_secs(10);

/// The file beside Git's exclude file that a pull locks.
const EXCLUDE_LOCK: &str = "thencee-exclude.lock";

/// What one pull at a time holds, such as Git's exclude file: an OS lock on
/// a file, for the exclude file one beside it. The file stays; the lock
/// goes when this is dropped, or when the process ends, also when it is
/// stopped with Ctrl-C.
pub struct Lock(fs::File);

impl Lock {
    /// Takes the lock on Git's exclude `file`, as `on` does.
    fn take(file: &Path, wait: Duration, group: bool) -> Result<Option<Lock>> {
        Lock::on(
            &file.with_file_name(EXCLUDE_LOCK),
            wait,
            group,
            "another thencee pull is updating it",
        )
    }

    /// Takes the lock on the file at `path`, waiting up to `wait` for another
    /// pull to let it go; `busy` says why it couldn't. `None` when the file
    /// system can't lock the file: the pull goes on without it. In a
    /// repository shared with a `group`, the group may write the lock's file
    /// too, as Git lets it write its own, so every member's pull can lock it.
    pub fn on(path: &Path, wait: Duration, group: bool, busy: &str) -> Result<Option<Lock>> {
        // Most file systems lock a file opened only to read, so a lock file
        // only someone else can write, such as an earlier thencee's in a
        // repository shared with a group, is opened to read.
        let (lock, read_only) = match fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
        {
            Ok(lock) => {
                if group {
                    share(&lock);
                }
                (lock, false)
            }
            Err(error) => (
                fs::File::open(path)
                    .map_err(|_| Error::failed(format!("Can't open {}: {error}", display(path))))?,
                true,
            ),
        };
        let deadline = Instant::now() + wait;
        loop {
            match try_lock(&lock, path) {
                Ok(()) => return Ok(Some(Lock(lock))),
                Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(20));
                }
                Err(fs::TryLockError::WouldBlock) => return Err(Error::failed(busy.to_owned())),
                Err(fs::TryLockError::Error(error)) if cant_lock(&error, read_only) => {
                    return Ok(None)
                }
                Err(fs::TryLockError::Error(error)) => {
                    return Err(Error::failed(format!(
                        "Can't lock {}: {error}",
                        display(path)
                    )))
                }
            }
        }
    }
}

/// Tries to take the lock on `lock`, the file at `path`, once. For the one
/// beside Git's exclude file and the pinned copy's, debug builds fail with
/// the OS error that `THENCEE_TEST_LOCK_ERROR` names, as a file system that
/// can't lock files would, since tests can't mount one.
fn try_lock(lock: &fs::File, path: &Path) -> std::result::Result<(), fs::TryLockError> {
    // Unit tests honour it in release builds too.
    #[cfg(any(debug_assertions, test))]
    if let Some(code) = std::env::var("THENCEE_TEST_LOCK_ERROR")
        .ok()
        .and_then(|code| code.parse().ok())
        .filter(|_| path.ends_with(EXCLUDE_LOCK) || path.ends_with(crate::pin::LOCK))
    {
        return Err(fs::TryLockError::Error(io::Error::from_raw_os_error(code)));
    }
    let _ = path;
    lock.try_lock()
}

/// Lets the group write `lock` as well, when this user owns it, as Git
/// does with its own files in a repository shared with a group.
fn share(lock: &fs::File) {
    #[cfg(unix)]
    if let Ok(metadata) = lock.metadata() {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode();
        if mode & 0o060 != 0o060 {
            let _ = lock.set_permissions(fs::Permissions::from_mode(mode | 0o060));
        }
    }
    #[cfg(not(unix))]
    let _ = lock;
}

/// Whether `error` says the file system can't lock the file, as a Mac
/// volume mounted with `nolocks` (`ENOTSUP`, which Rust calls
/// `Unsupported`), NFS without its lock service (`ENOLCK`, which it
/// doesn't), or, for a file opened only to read, NFS on Linux (`EBADF`).
fn cant_lock(error: &io::Error, read_only: bool) -> bool {
    #[cfg(unix)]
    let (codes, read_only_codes) = ([libc::ENOLCK], [libc::EBADF]);
    // ERROR_NOT_SUPPORTED
    #[cfg(windows)]
    let (codes, read_only_codes): ([i32; 1], [i32; 0]) = ([50], []);
    #[cfg(not(any(unix, windows)))]
    let (codes, read_only_codes): ([i32; 0], [i32; 0]) = ([], []);
    error.kind() == io::ErrorKind::Unsupported
        || error.raw_os_error().is_some_and(|code| {
            codes.contains(&code) || (read_only && read_only_codes.contains(&code))
        })
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Whether `checkout` has a file of yours at `path`, which a block would
/// hide there: one Git doesn't track, unless thencee wrote it there and it
/// is unchanged since. For a folder (ending in `/`), any such file in it.
/// `recorded` is what thencee wrote or staged in the checkout; without a
/// record, every file is yours. What thencee can't read counts as yours.
fn yours(
    checkout: &Path,
    path: &str,
    recorded: Option<&BTreeMap<String, String>>,
    tracked: &BTreeSet<String>,
) -> bool {
    let relative = path.trim_end_matches('/');
    let full = checkout.join(relative);
    // Git doesn't look past a link or a file on the way, so nothing there is
    // hidden.
    if full
        .parent()
        .is_none_or(|parent| files::check_existing_directory(checkout, parent).is_err())
    {
        return false;
    }
    let metadata = match fs::symlink_metadata(&full) {
        Ok(metadata) => metadata,
        Err(error) => return error.kind() != io::ErrorKind::NotFound,
    };
    // Unchanged since thencee wrote or staged it.
    let thencees = |relative: &str, file: &Path| {
        recorded
            .and_then(|recorded| recorded.get(relative))
            .is_some_and(|hash| fs::read(file).is_ok_and(|bytes| digest(&bytes) == *hash))
    };
    if path.ends_with('/') {
        // A folder's pattern matches only a folder.
        if !metadata.is_dir() {
            return false;
        }
        // A link in it counts as yours: thencee never writes one.
        let Ok(found) = files::walk_files(&full) else {
            return true;
        };
        found.iter().any(|(name, file)| {
            let relative = format!("{relative}/{name}");
            !tracked.contains(&relative) && !thencees(&relative, file)
        })
    } else {
        !tracked.contains(relative) && !(metadata.is_file() && thencees(relative, &full))
    }
}

/// Whether the rule `git check-ignore --verbose` names, by its source file,
/// line number and pattern, is a line of one of thencee's blocks in the
/// exclude file.
pub fn managed(root: &Path, source: &str, number: &str, pattern: &str) -> Result<bool> {
    let Some(index) = number
        .parse::<usize>()
        .ok()
        .and_then(|number| number.checked_sub(1))
    else {
        return Ok(false);
    };
    if !Path::new(source).ends_with("info/exclude") {
        return Ok(false);
    }
    let Ok(text) = fs::read_to_string(git::exclude_file(root)?) else {
        return Ok(false);
    };
    let lines: Vec<&str> = text.lines().collect();
    Ok(lines.get(index) == Some(&pattern)
        && blocks(&lines)
            .into_iter()
            .any(|(start, end)| start < index && index < end))
}

/// thencee's blocks in an exclude file's lines, as the indexes of their start
/// and end lines. A start with no end before the next start, or before the
/// end of the file, makes no block: what follows it may be yours.
fn blocks(lines: &[&str]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut open = None;
    for (index, line) in lines.iter().enumerate() {
        if line.starts_with(BLOCK_START) {
            open = Some(index);
        } else if *line == BLOCK_END {
            if let Some(start) = open.take() {
                found.push((start, index));
            }
        }
    }
    found
}

/// Replaces the managed block that begins with `start` in an exclude file's
/// text where it stands, keeping everything else as it is, so pulls in
/// several worktrees leave the shared file stable. A new block goes at the
/// end after a blank line. Given the start lines of the `live` worktrees'
/// blocks, any other block goes too: a removed worktree's, or one from
/// earlier builds, which named no worktree. The blocks that stay lose the
/// `removed` paths, and one left empty goes. A block that goes takes the
/// blank line that separates it. A start line of such a block with no end
/// goes, and the lines after it stay.
fn with_block(
    text: &str,
    start: &str,
    paths: &BTreeSet<String>,
    live: Option<&BTreeSet<String>>,
    removed: &BTreeSet<String>,
) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let replaced = |line: &str| line == start || live.is_some_and(|live| !live.contains(line));
    let found: BTreeMap<usize, usize> = blocks(&lines).into_iter().collect();
    let mut block = Vec::new();
    if !paths.is_empty() {
        block.push(start.to_owned());
        block.extend(paths.iter().map(|path| pattern(path)));
        block.push(BLOCK_END.to_owned());
    }
    let mut out: Vec<String> = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        let Some(&last) = found.get(&index) else {
            if !(line.starts_with(BLOCK_START) && replaced(line)) {
                out.push(line.to_owned());
            }
            index += 1;
            continue;
        };
        let kept: Vec<&str> = if replaced(line) {
            Vec::new()
        } else {
            lines[index + 1..last]
                .iter()
                .copied()
                .filter(|line| unpattern(line).is_none_or(|path| !removed.contains(&path)))
                .collect()
        };
        index = last + 1;
        // The block goes in the first one's place; any other copy goes.
        if line == start && !block.is_empty() {
            out.append(&mut block);
        } else if !kept.is_empty() {
            out.push(line.to_owned());
            out.extend(kept.iter().map(|line| (*line).to_owned()));
            out.push(BLOCK_END.to_owned());
        } else if out.last().is_some_and(|line| line.trim().is_empty()) {
            out.pop();
        } else if out.is_empty() && lines.get(index).is_some_and(|line| line.trim().is_empty()) {
            index += 1;
        }
    }
    if !block.is_empty() {
        while out.last().is_some_and(|line| line.trim().is_empty()) {
            out.pop();
        }
        if !out.is_empty() {
            out.push(String::new());
        }
        out.append(&mut block);
    }
    let mut result = out.join("\n");
    if !result.is_empty() {
        result.push('\n');
    }
    result
}

/// Escapes an exact Git exclude path rooted at the checkout. Folder paths end in `/`.
fn pattern(path: &str) -> String {
    let mut escaped = String::from("/");
    for c in path.chars() {
        if matches!(c, '\\' | '*' | '?' | '[' | ']' | '#' | '!' | ' ') {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// The path a line of a block names, as `pattern` wrote it.
fn unpattern(line: &str) -> Option<String> {
    let mut chars = line.strip_prefix('/')?.chars();
    let mut path = String::new();
    while let Some(c) = chars.next() {
        path.push(if c == '\\' { chars.next()? } else { c });
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclude_block_is_replaced_in_place() {
        let paths = BTreeSet::from([
            ".thencee/".to_owned(),
            ".claude/skills/my skill/".to_owned(),
        ]);
        let start = block_start(Path::new("/work/app"));
        assert_eq!(
            start,
            format!("{BLOCK_START} in /work/app (managed; edits inside are replaced)")
        );
        let text = with_block("# mine\n*.log\n", &start, &paths, None, &BTreeSet::new());
        assert_eq!(
            text,
            format!(
                "# mine\n*.log\n\n{start}\n/.claude/skills/my\\ skill/\n/.thencee/\n{BLOCK_END}\n"
            )
        );
        assert_eq!(
            with_block(&text, &start, &paths, None, &BTreeSet::new()),
            text
        );
        let fewer = with_block(
            &text,
            &start,
            &BTreeSet::from([".thencee/".to_owned()]),
            None,
            &BTreeSet::new(),
        );
        assert_eq!(
            fewer,
            format!("# mine\n*.log\n\n{start}\n/.thencee/\n{BLOCK_END}\n")
        );
        assert_eq!(
            with_block(&fewer, &start, &BTreeSet::new(), None, &BTreeSet::new()),
            "# mine\n*.log\n"
        );
    }

    /// Pulls in two worktrees, in any order, leave the shared file as it is.
    #[test]
    fn blocks_stay_where_they_are() {
        let first = block_start(Path::new("/work/app"));
        let second = block_start(Path::new("/work/feature"));
        let paths = BTreeSet::from(["AGENTS.md".to_owned()]);
        let text = with_block("# mine\n", &first, &paths, None, &BTreeSet::new());
        let both = with_block(&text, &second, &paths, None, &BTreeSet::new());
        assert_eq!(
            both,
            format!(
                "# mine\n\n{first}\n/AGENTS.md\n{BLOCK_END}\n\n{second}\n/AGENTS.md\n{BLOCK_END}\n"
            )
        );
        let mut text = both.clone();
        for start in [&first, &second, &first, &first, &second] {
            text = with_block(&text, start, &paths, None, &BTreeSet::new());
            assert_eq!(text, both);
        }
        // A block that changes stays in its place, and one that empties goes
        // with the blank line before it.
        let more = BTreeSet::from(["AGENTS.md".to_owned(), "CLAUDE.md".to_owned()]);
        assert_eq!(
            with_block(&both, &first, &more, None, &BTreeSet::new()),
            format!("# mine\n\n{first}\n/AGENTS.md\n/CLAUDE.md\n{BLOCK_END}\n\n{second}\n/AGENTS.md\n{BLOCK_END}\n")
        );
        assert_eq!(
            with_block(&both, &first, &BTreeSet::new(), None, &BTreeSet::new()),
            format!("# mine\n\n{second}\n/AGENTS.md\n{BLOCK_END}\n")
        );
        let alone = with_block("", &first, &paths, None, &BTreeSet::new());
        assert_eq!(
            with_block(
                &with_block(&alone, &second, &paths, None, &BTreeSet::new()),
                &first,
                &BTreeSet::new(),
                None,
                &BTreeSet::new()
            ),
            format!("{second}\n/AGENTS.md\n{BLOCK_END}\n")
        );
    }

    /// The blocks of worktrees that are gone go, as does the block of earlier
    /// builds, which named no worktree. Live worktrees' blocks stay.
    #[test]
    fn blocks_of_worktrees_that_are_gone_go() {
        let start = block_start(Path::new("/work/app"));
        let live = block_start(Path::new("/work/feature"));
        let gone = block_start(Path::new("/work/removed"));
        let unnamed = format!("{BLOCK_START} (managed; edits inside are replaced)");
        let paths = BTreeSet::from(["AGENTS.md".to_owned()]);
        let text = format!(
            "# mine\n\n{unnamed}\n/AGENTS.md\n{BLOCK_END}\n\n{start}\n/AGENTS.md\n{BLOCK_END}\n\n{gone}\n/CLAUDE.md\n{BLOCK_END}\n\n{live}\n/AGENTS.md\n{BLOCK_END}\n{gone}\n*.log\n"
        );
        let worktrees = BTreeSet::from([start.clone(), live.clone()]);
        assert_eq!(
            with_block(&text, &start, &paths, Some(&worktrees), &BTreeSet::new()),
            format!("# mine\n\n{start}\n/AGENTS.md\n{BLOCK_END}\n\n{live}\n/AGENTS.md\n{BLOCK_END}\n*.log\n")
        );
        // When Git can't list the worktrees, every other block stays.
        assert_eq!(
            with_block(&text, &start, &paths, None, &BTreeSet::new()),
            text
        );
    }

    #[test]
    fn a_block_without_its_end_keeps_the_lines_after_it() {
        let start = block_start(Path::new("/work/app"));
        let other = block_start(Path::new("/work/other"));
        let paths = BTreeSet::from([".thencee/".to_owned()]);
        let text = format!("# mine\n{start}\n/.thencee/\n*.log\n");
        assert_eq!(
            with_block(&text, &start, &paths, None, &BTreeSet::new()),
            format!("# mine\n/.thencee/\n*.log\n\n{start}\n/.thencee/\n{BLOCK_END}\n")
        );
        // Another worktree's block after an unfinished one of ours stays whole.
        let text = format!("{start}\n*.log\n{other}\n/AGENTS.md\n{BLOCK_END}\n");
        assert_eq!(
            with_block(&text, &start, &BTreeSet::new(), None, &BTreeSet::new()),
            format!("*.log\n{other}\n/AGENTS.md\n{BLOCK_END}\n")
        );
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(blocks(&lines), [(2, 4)]);
    }

    /// A path leaves every block: the other blocks lose its line, and one
    /// left empty goes. Lines thencee didn't write stay.
    #[test]
    fn removed_paths_leave_every_block() {
        let start = block_start(Path::new("/work/app"));
        let other = block_start(Path::new("/work/other"));
        let third = block_start(Path::new("/work/third"));
        let text = format!(
            "# mine\n\n{other}\n/AGENTS.md\n/my\\ notes.md\n{BLOCK_END}\n\n{third}\n/AGENTS.md\n{BLOCK_END}\n\n{start}\n/AGENTS.md\n{BLOCK_END}\n"
        );
        let live = BTreeSet::from([start.clone(), other.clone(), third.clone()]);
        let removed = BTreeSet::from(["AGENTS.md".to_owned(), "my notes.md".to_owned()]);
        let paths = BTreeSet::from([".thencee/".to_owned()]);
        assert_eq!(
            with_block(&text, &start, &paths, Some(&live), &removed),
            format!("# mine\n\n{start}\n/.thencee/\n{BLOCK_END}\n")
        );
        let text = format!("{other}\n# edited\n/AGENTS.md\n{BLOCK_END}\n");
        assert_eq!(
            with_block(&text, &start, &BTreeSet::new(), Some(&live), &removed),
            format!("{other}\n# edited\n{BLOCK_END}\n")
        );
    }

    /// One pull at a time holds the file; another waits, then gives up. A
    /// held lock is never taken over, however old its file looks.
    #[test]
    fn one_pull_at_a_time_holds_the_exclude_file() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("exclude");
        let held = Lock::take(&file, Duration::ZERO, false).unwrap().unwrap();
        fs::File::options()
            .write(true)
            .open(folder.path().join("thencee-exclude.lock"))
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
        let error = Lock::take(&file, Duration::from_millis(50), false)
            .err()
            .unwrap();
        assert_eq!(error.message, "another thencee pull is updating it");
        drop(held);
        drop(Lock::take(&file, Duration::ZERO, false).unwrap().unwrap());
    }

    /// A pull that stopped, also with Ctrl-C, leaves the lock's file but not
    /// the lock, so the next pull doesn't wait.
    #[test]
    fn a_lock_file_left_behind_doesnt_block() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("thencee-exclude.lock"), "").unwrap();
        drop(
            Lock::take(&folder.path().join("exclude"), Duration::ZERO, false)
                .unwrap()
                .unwrap(),
        );
    }

    /// A lock file that only someone else can write, as another member's in
    /// a repository shared with a group, still locks: a lock needs only read
    /// access.
    #[test]
    fn a_lock_file_you_cant_write_still_locks() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("exclude");
        let path = folder.path().join("thencee-exclude.lock");
        fs::write(&path, "").unwrap();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).unwrap();
        let held = Lock::take(&file, Duration::ZERO, false).unwrap();
        assert!(held.is_some());
        let error = Lock::take(&file, Duration::ZERO, false).err().unwrap();
        assert_eq!(error.message, "another thencee pull is updating it");
        drop(held);
        // So the folder can go.
        #[cfg(windows)]
        #[allow(clippy::permissions_set_readonly_false)]
        {
            let mut permissions = fs::metadata(&path).unwrap().permissions();
            permissions.set_readonly(false);
            fs::set_permissions(&path, permissions).unwrap();
        }
    }

    /// A pull goes on without the lock only where the file system can't lock
    /// the file; any other error stops it.
    #[test]
    fn file_systems_that_cant_lock_are_told_apart() {
        for read_only in [false, true] {
            assert!(cant_lock(
                &io::Error::from(io::ErrorKind::Unsupported),
                read_only
            ));
            #[cfg(unix)]
            for code in [libc::ENOLCK, libc::ENOTSUP, libc::EOPNOTSUPP] {
                assert!(cant_lock(&io::Error::from_raw_os_error(code), read_only));
            }
            #[cfg(windows)]
            assert!(cant_lock(&io::Error::from_raw_os_error(50), read_only));
            assert!(!cant_lock(
                &io::Error::from(io::ErrorKind::PermissionDenied),
                read_only
            ));
        }
        // NFS on Linux can't lock a file opened only to read for one pull
        // alone. For one opened to write, the error means something else.
        #[cfg(unix)]
        {
            assert!(cant_lock(&io::Error::from_raw_os_error(libc::EBADF), true));
            assert!(!cant_lock(
                &io::Error::from_raw_os_error(libc::EBADF),
                false
            ));
        }
    }

    /// In a repository shared with a group, the group may write the lock's
    /// file too, also one an earlier thencee made.
    #[cfg(unix)]
    #[test]
    fn the_group_can_write_the_lock_file_in_a_shared_repository() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("exclude");
        let path = folder.path().join("thencee-exclude.lock");
        let usual = folder.path().join("usual");
        fs::File::create(&usual).unwrap();
        drop(Lock::take(&file, Duration::ZERO, false).unwrap());
        assert_eq!(mode(&path), mode(&usual));
        drop(Lock::take(&file, Duration::ZERO, true).unwrap());
        assert_eq!(mode(&path), mode(&usual) | 0o060);
    }

    /// Pulls never hold the file at the same time.
    #[test]
    fn pulls_take_turns() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("exclude");
        let holders = AtomicUsize::new(0);
        let most = AtomicUsize::new(0);
        thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..300 {
                        let _lock = Lock::take(&file, WAIT, false).unwrap().unwrap();
                        let now = holders.fetch_add(1, Ordering::SeqCst) + 1;
                        most.fetch_max(now, Ordering::SeqCst);
                        thread::yield_now();
                        holders.fetch_sub(1, Ordering::SeqCst);
                    }
                });
            }
        });
        assert_eq!(most.load(Ordering::SeqCst), 1);
    }

    /// A rule is thencee's only when the line Git names holds that very
    /// rule, inside a block: not when the line holds another, as after a
    /// pull rewrote the file, nor outside the blocks, nor in another file.
    #[test]
    fn only_rules_on_a_blocks_own_lines_are_managed() {
        let root = tempfile::tempdir().unwrap();
        let status = std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(root.path())
            .status()
            .unwrap();
        assert!(status.success());
        let info = root.path().join(".git/info");
        fs::create_dir_all(&info).unwrap();
        let start = block_start(root.path());
        fs::write(
            info.join("exclude"),
            format!("*.log\n{start}\n/AGENTS.md\n{BLOCK_END}\n"),
        )
        .unwrap();
        let source = ".git/info/exclude";
        assert!(managed(root.path(), source, "3", "/AGENTS.md").unwrap());
        assert!(!managed(root.path(), source, "3", "/CLAUDE.md").unwrap());
        assert!(!managed(root.path(), source, "1", "*.log").unwrap());
        assert!(!managed(root.path(), ".gitignore", "3", "/AGENTS.md").unwrap());
    }

    /// A pull leaves an exclude file that is a link alone, but Git applies
    /// its rules, so a rule on a line of a block there, which a pull in the
    /// repository that owns the file wrote, is still thencee's.
    #[cfg(unix)]
    #[test]
    fn rules_in_a_linked_exclude_file_are_read_through_the_link() {
        let root = tempfile::tempdir().unwrap();
        let status = std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(root.path())
            .status()
            .unwrap();
        assert!(status.success());
        let shared = tempfile::tempdir().unwrap();
        let target = shared.path().join("exclude");
        let start = block_start(Path::new("/work/owner"));
        fs::write(
            &target,
            format!("*.log\n{start}\n/AGENTS.md\n{BLOCK_END}\n"),
        )
        .unwrap();
        let info = root.path().join(".git/info");
        fs::create_dir_all(&info).unwrap();
        let _ = fs::remove_file(info.join("exclude"));
        std::os::unix::fs::symlink(&target, info.join("exclude")).unwrap();
        assert!(link(root.path()).is_some());
        let source = ".git/info/exclude";
        assert!(managed(root.path(), source, "3", "/AGENTS.md").unwrap());
        assert!(!managed(root.path(), source, "1", "*.log").unwrap());
    }

    /// Like a handoff, `.thencee/.gitignore` is never written through a link
    /// or in place of anything.
    #[cfg(unix)]
    #[test]
    fn thencees_gitignore_goes_only_where_nothing_is() {
        let checkout = tempfile::tempdir().unwrap();
        let root = canonical(checkout.path()).unwrap();
        let tracked = BTreeSet::new();
        let path = root.join(OWN_IGNORE);
        let other = tempfile::tempdir().unwrap();
        fs::write(other.path().join(".gitignore"), "!theirs\n").unwrap();
        std::os::unix::fs::symlink(other.path(), root.join(".thencee")).unwrap();
        let refused = hide_own(&root, &tracked).unwrap_err().message;
        assert!(refused.contains("is a symlink or a file"), "{refused}");
        fs::remove_file(root.join(".thencee")).unwrap();
        fs::create_dir(root.join(".thencee")).unwrap();
        std::os::unix::fs::symlink(other.path().join(".gitignore"), &path).unwrap();
        hide_own(&root, &tracked).unwrap();
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        hide_own(&root, &tracked).unwrap();
        assert!(path.is_dir());
        fs::remove_dir(&path).unwrap();
        hide_own(&root, &tracked).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "*\n");
        assert_eq!(
            fs::read_to_string(other.path().join(".gitignore")).unwrap(),
            "!theirs\n"
        );
    }

    /// Once it's there, it writes nothing in `.thencee/tmp/`, which a pull
    /// may be emptying meanwhile, as when `open` saves a handoff.
    #[test]
    fn thencees_gitignore_that_is_there_needs_no_temporary_file() {
        let checkout = tempfile::tempdir().unwrap();
        let root = canonical(checkout.path()).unwrap();
        hide_own(&root, &BTreeSet::new()).unwrap();
        let temp = root.join(files::TEMP);
        fs::remove_dir_all(&temp).unwrap();
        fs::write(&temp, "").unwrap();
        hide_own(&root, &BTreeSet::new()).unwrap();
        assert!(temp.is_file());
    }

    #[test]
    fn patterns_read_back_as_paths() {
        for path in [".thencee/", ".claude/skills/my skill/", "a\\b*c?[d]#e!f.md"] {
            assert_eq!(unpattern(&pattern(path)).as_deref(), Some(path));
        }
        assert_eq!(unpattern("*.log"), None);
        assert_eq!(unpattern("# a comment"), None);
    }
}
