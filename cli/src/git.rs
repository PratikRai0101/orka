//! Git checkouts: finding the root, reading remotes the way the desktop app
//! does (`onboarding::discovery`), refusing folders that are too broad
//! (`sources::too_broad`), and keeping pulled files out of commits.

use crate::error::{Error, Result};
#[cfg(test)]
use crate::files::digest;
use crate::paths::{canonical, display};
use orka_core::checkout::{command, git_dirs, remote_urls, small_file, NEEDS_GIT};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Output, Stdio},
};

/// Mirrors `discovery::source_git_root`: the nearest folder with a `.git`
/// entry, never the home folder or anything above it.
pub fn checkout_root(path: &Path, home: Option<&Path>) -> Result<Option<PathBuf>> {
    let path =
        canonical(path).map_err(|_| Error::failed(format!("Can't open {}", display(path))))?;
    Ok(path
        .ancestors()
        .take_while(|root| !home.is_some_and(|home| home.starts_with(root)))
        .find(|root| root.join(".git").exists())
        .map(Path::to_path_buf))
}

/// The home folder, canonical so it compares with canonical checkout paths.
pub fn canonical_home() -> Option<PathBuf> {
    crate::paths::home()
        .ok()
        .map(|home| canonical(&home).unwrap_or(home))
}

/// Mirrors `indexer::claude_memory_root` for a checkout root: the main
/// checkout of a linked worktree when Git's files agree, otherwise the
/// checkout itself.
pub fn main_checkout(checkout: &Path) -> Option<PathBuf> {
    let home = canonical_home();
    let dot_git = checkout.join(".git");
    if dot_git.is_dir() && dot_git.join("HEAD").is_file() {
        return Some(checkout.to_path_buf());
    }
    let pointer = small_file(&dot_git, 8192)?;
    let gitdir = pointer
        .trim()
        .strip_prefix("gitdir:")
        .map(str::trim)
        .filter(|path| !path.is_empty())?;
    let gitdir = canonical(&checkout.join(gitdir)).ok()?;
    if !gitdir.join("HEAD").is_file() {
        return None;
    }
    if let Some(common) = small_file(&gitdir.join("commondir"), 8192)
        .and_then(|text| canonical(&gitdir.join(text.trim())).ok())
    {
        let matching_worktree = gitdir.parent() == Some(common.join("worktrees").as_path())
            && small_file(&gitdir.join("gitdir"), 8192)
                .and_then(|back| canonical(&gitdir.join(back.trim())).ok())
                .as_deref()
                == Some(dot_git.as_path());
        if let Some(main) = common.parent().filter(|main| {
            matching_worktree
                && common.ends_with(".git")
                && common.join("HEAD").is_file()
                && !home.as_ref().is_some_and(|home| home.starts_with(main))
        }) {
            return Some(main.to_path_buf());
        }
    }
    Some(checkout.to_path_buf())
}

fn resolved(path: &Path) -> PathBuf {
    canonical(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The Git folder of the checkout at `root`: its `.git` folder, or the one
/// its `.git` file names, as a linked worktree's does. `git worktree move`
/// and `git worktree repair` keep a worktree's.
pub fn git_dir(root: &Path) -> Option<PathBuf> {
    git_dirs(root).map(|(directory, _)| directory)
}

pub use orka_core::sources::key_for_remote;
#[cfg(test)]
use orka_core::sources::normalize_remote;

/// The checkout's remote keys, as `discovery::remote_keys` computes them,
/// and its main key, as `discovery::remote_key` does.
pub struct Remotes {
    pub keys: Result<Vec<String>>,
    pub primary: Option<String>,
}

pub fn remotes(root: &Path) -> Remotes {
    match remote_urls(root) {
        Ok((origin, other)) => Remotes {
            primary: orka_core::checkout::primary_remote(&origin, &other),
            keys: Ok(origin
                .iter()
                .chain(&other)
                .filter_map(|url| key_for_remote(url))
                .collect()),
        },
        Err(error) => Remotes {
            keys: Err(Error::failed(error)),
            primary: None,
        },
    }
}

/// Mirrors `sources::too_broad`, plus common Linux and Windows system folders.
pub fn too_broad(root: &Path, home: Option<&Path>) -> Option<&'static str> {
    if root.parent().is_none() {
        return Some("It is the top of the disk.");
    }
    if let Some(home) = home {
        if root == home {
            return Some("It is your home folder.");
        }
        if home.starts_with(root) {
            return Some("It contains your home folder.");
        }
        if root.starts_with(home.join("Library")) {
            return Some("It is inside your Library folder.");
        }
    }
    let depth = root.components().count();
    if root.starts_with("/Volumes") && depth <= 3 {
        return Some("It is the top of a drive.");
    }
    #[cfg(target_os = "macos")]
    if is_mount_root(root) {
        return Some("It is the top of a drive.");
    }
    if root.starts_with("/System")
        || root.starts_with("/Library")
        || [
            "/Applications",
            "/Users",
            "/private",
            "/private/var",
            "/private/etc",
            "/var",
            "/usr",
            "/opt",
            "/etc",
            "/bin",
            "/boot",
            "/dev",
            "/home",
            "/lib",
            "/lib64",
            "/media",
            "/mnt",
            "/proc",
            "/root",
            "/run",
            "/sbin",
            "/srv",
            "/sys",
            "/tmp",
        ]
        .iter()
        .any(|system| root == Path::new(system))
        || windows_system_folder(root, home)
    {
        return Some("It is a system folder.");
    }
    None
}

/// The top of a drive on macOS: a folder on a different device from its
/// parent, where the app's macOS `sources::is_mount_root` asks `statfs` for
/// the mount point. Only on macOS: Linux and Windows containers often
/// bind-mount a checkout, which would look like the top of a drive.
#[cfg(target_os = "macos")]
fn is_mount_root(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Some(parent) = path.parent() else {
        return true;
    };
    match (fs::metadata(path), fs::metadata(parent)) {
        (Ok(path), Ok(parent)) => path.dev() != parent.dev(),
        _ => false,
    }
}

fn windows_system_folder(root: &Path, home: Option<&Path>) -> bool {
    if !cfg!(windows) {
        return false;
    }
    let mut folders: Vec<PathBuf> = [
        "SystemRoot",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
    ]
    .iter()
    .filter_map(std::env::var_os)
    .map(|path| resolved(Path::new(&path)))
    .collect();
    folders.extend(home.and_then(Path::parent).map(Path::to_path_buf));
    folders
        .iter()
        .any(|folder| root.starts_with(folder) && (root == folder || folder.ends_with("Windows")))
}

/// Runs Git in `root` without inherited `GIT_*` settings, as the app does.
fn git(root: &Path, args: &[&str]) -> Result<Output> {
    command(root, args)
        .output()
        .map_err(|_| Error::failed(NEEDS_GIT))
}

/// Whether Git ignores the file at `path`, by any rule, so it can't be
/// committed by accident. A file Git tracks isn't ignored. `None` outside a
/// Git checkout, or when Git can't say.
pub fn ignored(path: &Path) -> Option<bool> {
    let status = command(path.parent()?, &["check-ignore", "-q", "--"])
        .arg(path.file_name()?)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?;
    match status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

/// Mirrors `indexer::git_instruction_allowed` for a file in a checkout:
/// whether Git would let it be committed. thencee's own block in the exclude
/// file doesn't count, so a pulled instruction file can be shared back.
pub fn not_ignored(root: &Path, relative: &str) -> Result<bool> {
    let unchecked = || Error::failed(format!("Can't check Git's ignore rules for {relative}"));
    // On a line, Git quotes a path outside ASCII in its answer. With `-z`,
    // which it takes only with `--stdin`, it quotes nothing.
    let mut child = command(root, &["check-ignore", "-z", "--stdin", "--verbose"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Error::failed(NEEDS_GIT))?;
    child
        .stdin
        .take()
        .ok_or_else(unchecked)?
        .write_all(format!("{relative}\0").as_bytes())
        .map_err(|_| unchecked())?;
    let output = child.wait_with_output().map_err(|_| unchecked())?;
    match output.status.code() {
        // The rule that decided: its source, line number and pattern.
        Some(0) => {
            let text = String::from_utf8_lossy(&output.stdout);
            match text.split('\0').collect::<Vec<_>>()[..] {
                // A `!` rule took the file back: Git won't ignore it.
                [_, _, pattern, ..] if pattern.starts_with('!') => Ok(true),
                [source, number, pattern, ..] => {
                    crate::exclude::managed(root, source, number, pattern)
                }
                _ => Err(unchecked()),
            }
        }
        Some(1) => Ok(true),
        _ => Err(unchecked()),
    }
}

/// Whether `core.sharedRepository` lets the group write the repository's
/// files, as Git reads it: `group`, `all` and their other names, or a mode
/// that lets the group write.
pub fn shared_with_group(root: &Path) -> bool {
    let Ok(output) = git(root, &["config", "--get", "core.sharedRepository"]) else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    let value = String::from_utf8_lossy(output.stdout.trim_ascii()).to_ascii_lowercase();
    match value.as_str() {
        "umask" => false,
        "group" | "all" | "world" | "everybody" => true,
        value => match u32::from_str_radix(value, 8) {
            // 1 and 2 are old names for `group` and `all`.
            Ok(mode) => matches!(mode, 1 | 2) || mode & 0o020 != 0,
            // A name with no value means `group`.
            Err(_) => matches!(value, "" | "true" | "yes" | "on"),
        },
    }
}

/// The tracked files under the given top-level folders or files, relative to
/// the checkout. With `core.ignorecase`, as on most Mac and Windows volumes,
/// a name that differs only in case is the same file, so it counts too,
/// spelled as `tops` spells the part they share.
pub fn tracked(root: &Path, tops: &BTreeSet<String>) -> Result<BTreeSet<String>> {
    if tops.is_empty() {
        return Ok(BTreeSet::new());
    }
    // Git before 2.18 has no `--type=bool`.
    let ignorecase = git(root, &["config", "--bool", "--get", "core.ignorecase"])
        .is_ok_and(|output| output.stdout.trim_ascii() == b"true");
    let magic = if ignorecase {
        ":(literal,icase)"
    } else {
        ":(literal)"
    };
    let pathspecs: Vec<String> = tops.iter().map(|top| format!("{magic}{top}")).collect();
    let mut args = vec!["ls-files", "-z", "--"];
    args.extend(pathspecs.iter().map(String::as_str));
    let output = git(root, &args)?;
    if !output.status.success() {
        return Err(Error::failed("Can't list the files Git tracks here"));
    }
    // Git ignores the case of ASCII letters only, so the part of a path
    // that matches `top` is as long as `top`.
    let under = |path: &str, top: &str| {
        path.len() >= top.len()
            && path.as_bytes()[..top.len()].eq_ignore_ascii_case(top.as_bytes())
            && (path.len() == top.len() || path.as_bytes()[top.len()] == b'/')
    };
    Ok(output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| {
            let path = String::from_utf8_lossy(path).into_owned();
            match tops.iter().find(|top| ignorecase && under(&path, top)) {
                Some(top) => format!("{top}{}", &path[top.len()..]),
                None => path,
            }
        })
        .collect())
}

/// A worktree as `git worktree list` gives it.
pub struct Worktree {
    /// The folder Git names, which may be gone. For a checkout whose Git
    /// folder is elsewhere, as with `--separate-git-dir` or a submodule, Git
    /// names that folder instead.
    pub path: PathBuf,
    /// Kept by `git worktree lock`, as one on a drive that isn't mounted
    /// should be.
    pub locked: bool,
    /// Missing with nothing to keep it, as after a move or deletion by hand,
    /// so `git worktree prune` would remove it.
    pub prunable: bool,
}

/// The worktrees of this repository, whose shared Git folder is `common`:
/// its main worktree and the linked ones. `None` when Git can't list them.
/// Git before 2.36 has no `-z`, and lists one field a line, the same but for
/// a path with a line break in it. Git before 2.31 doesn't say which ones
/// are locked or prunable, so thencee also reads that where Git keeps them.
pub fn worktrees(root: &Path, common: &Path) -> Option<Vec<Worktree>> {
    let list = |args: &[&str]| {
        git(root, args)
            .ok()
            .filter(|output| output.status.success())
    };
    let (output, separator) = match list(&["worktree", "list", "--porcelain", "-z"]) {
        Some(output) => (output, '\0'),
        None => (list(&["worktree", "list", "--porcelain"])?, '\n'),
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let fields: Vec<&str> = text.split(separator).collect();
    let linked = linked_worktrees(common);
    Some(
        fields
            // One record per worktree, each ending with an empty field.
            .split(|field| field.is_empty())
            .filter_map(|record| {
                let flag = |name: &str| {
                    record.iter().any(|field| {
                        field
                            .strip_prefix(name)
                            .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
                    })
                };
                let path = PathBuf::from(record.first()?.strip_prefix("worktree ")?);
                let kept = linked.get(&path);
                let locked = flag("locked") || kept == Some(&true);
                // As Git decides it: a linked worktree whose folder is
                // missing, unless it is locked.
                let prunable = flag("prunable")
                    || kept.is_some() && !locked && fs::symlink_metadata(&path).is_err();
                Some(Worktree {
                    path,
                    locked,
                    prunable,
                })
            })
            .collect(),
    )
}

/// The linked worktrees Git keeps in `common`, each by the folder it lists,
/// with whether `git worktree lock` keeps it: Git's `worktrees/<id>` folder
/// for it holds a `locked` file.
fn linked_worktrees(common: &Path) -> BTreeMap<PathBuf, bool> {
    let Ok(entries) = fs::read_dir(common.join("worktrees")) else {
        return Default::default();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let folder = entry.path();
            let gitdir = fs::read_to_string(folder.join("gitdir")).ok()?;
            let path = PathBuf::from(gitdir.trim_end().strip_suffix("/.git")?);
            Some((path, fs::symlink_metadata(folder.join("locked")).is_ok()))
        })
        .collect()
}

/// The Git folder that all worktrees of this repository share, canonical.
pub fn common_dir(root: &Path) -> Option<PathBuf> {
    orka_core::checkout::rev_parse_paths(root, &["--git-common-dir"])
        .ok()?
        .pop()
}

/// Whether `path`, canonical, is the top of a checkout of the repository
/// whose shared Git folder is `common`.
pub fn checkout_of(path: &Path, common: &Path) -> bool {
    orka_core::checkout::rev_parse_paths(path, &["--git-common-dir", "--show-toplevel"])
        .is_ok_and(|found| found == [common, path])
}

pub fn checkout_fingerprint(root: &Path) -> Result<String> {
    orka_core::checkout::fingerprint(root)
        .map(|(fingerprint, _)| fingerprint)
        .map_err(Error::failed)
}

/// Git's exclude file for the checkout at `root`: `info/exclude` in the Git
/// folder its worktrees share. Keep a symlink at this path visible so a
/// pull can detect it and leave the shared file alone.
pub fn exclude_file(root: &Path) -> Result<PathBuf> {
    let common = orka_core::checkout::rev_parse_paths(root, &["--git-common-dir"])
        .and_then(|mut found| found.pop().ok_or_else(|| "Git names no folder".to_owned()))
        .map_err(|error| {
            Error::failed(format!(
                "Can't find this checkout's Git exclude file. {}",
                error
            ))
        })?;
    Ok(common.join("info").join("exclude"))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remotes_normalize_like_the_app() {
        for url in [
            "git@github.com:Org/Repo.git",
            "https://github.com/org/repo",
            "ssh://git@github.com:22/org/repo.git",
            "https://github.com/ORG/REPO/",
        ] {
            assert_eq!(
                normalize_remote(url).as_deref(),
                Some("github.com/org/repo"),
                "{url}"
            );
        }
        assert_eq!(
            normalize_remote("https://gitlab.example.com:8443/Team/App.git").as_deref(),
            Some("gitlab.example.com:8443/Team/App")
        );
        assert_eq!(normalize_remote("file:///tmp/repo"), None);
        assert_eq!(
            key_for_remote("git@github.com:org/repo.git").unwrap(),
            digest(b"orka-remote-v1:github.com/org/repo")
        );
    }

    #[test]
    fn remotes_come_from_the_checkout_config() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join(".git")).unwrap();
        fs::write(
            root.path().join(".git/config"),
            "[core]\n\tbare = false\n[remote \"upstream\"]\n\turl = https://github.com/org/upstream.git\n[remote \"origin\"]\n\turl = git@github.com:me/fork.git\n",
        )
        .unwrap();
        let remotes = remotes(root.path());
        assert_eq!(
            remotes.primary,
            key_for_remote("git@github.com:me/fork.git")
        );
        assert_eq!(
            remotes.keys.unwrap(),
            [
                key_for_remote("git@github.com:me/fork.git").unwrap(),
                key_for_remote("https://github.com/org/upstream.git").unwrap()
            ]
        );
    }

    #[test]
    fn worktree_remotes_use_the_common_config() {
        let main = tempfile::tempdir().unwrap();
        let worktree = tempfile::tempdir().unwrap();
        let admin = main.path().join(".git/worktrees/feature");
        fs::create_dir_all(&admin).unwrap();
        fs::write(admin.join("commondir"), "../..\n").unwrap();
        fs::write(
            main.path().join(".git/config"),
            "[remote \"origin\"]\n\turl = https://github.com/org/repo\n",
        )
        .unwrap();
        fs::write(
            worktree.path().join(".git"),
            format!("gitdir: {}\n", admin.display()),
        )
        .unwrap();
        assert_eq!(
            remotes(worktree.path()).primary,
            key_for_remote("https://github.com/org/repo")
        );
    }

    #[test]
    fn refuses_broad_folders() {
        let home = Path::new("/Users/me");
        assert!(too_broad(Path::new("/"), Some(home)).is_some());
        assert_eq!(too_broad(home, Some(home)), Some("It is your home folder."));
        assert_eq!(
            too_broad(Path::new("/Users"), Some(home)),
            Some("It contains your home folder.")
        );
        assert!(too_broad(Path::new("/Users/me/Library/Mobile Documents"), Some(home)).is_some());
        assert!(too_broad(Path::new("/Volumes/Backup"), Some(home)).is_some());
        assert!(too_broad(Path::new("/etc"), Some(home)).is_some());
        assert!(too_broad(Path::new("/home"), None).is_some());
        assert_eq!(too_broad(Path::new("/Users/me/code/app"), Some(home)), None);
    }

    #[test]
    fn checkout_root_stops_at_home() {
        let home = tempfile::tempdir().unwrap();
        let home = canonical(home.path()).unwrap();
        fs::create_dir_all(home.join(".git")).unwrap();
        fs::create_dir_all(home.join("notes/deep")).unwrap();
        assert_eq!(
            checkout_root(&home.join("notes/deep"), Some(&home)).unwrap(),
            None
        );
        fs::create_dir_all(home.join("notes/.git")).unwrap();
        assert_eq!(
            checkout_root(&home.join("notes/deep"), Some(&home)).unwrap(),
            Some(home.join("notes"))
        );
    }

    /// With `core.ignorecase`, a tracked file whose name differs only in
    /// case is the same file, spelled as asked; without it, it isn't.
    #[test]
    fn tracked_files_follow_core_ignorecase() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        git(root, &["init", "--quiet"]).unwrap();
        fs::create_dir_all(root.join(".claude/Skills/review")).unwrap();
        fs::write(root.join(".claude/Skills/review/SKILL.md"), "skill").unwrap();
        fs::write(root.join("Agents.md"), "rules").unwrap();
        // `A*` read as a pattern, not as a name, would take this file. Its
        // name has no `*`, which Windows doesn't allow in names.
        fs::write(root.join("Agenda.md"), "notes").unwrap();
        git(root, &["add", "--all"]).unwrap();
        let tops = BTreeSet::from([
            "AGENTS.md".to_owned(),
            ".claude/skills/review".to_owned(),
            "A*".to_owned(),
        ]);
        git(root, &["config", "core.ignorecase", "true"]).unwrap();
        assert_eq!(
            tracked(root, &tops).unwrap(),
            BTreeSet::from([
                "AGENTS.md".to_owned(),
                ".claude/skills/review/SKILL.md".to_owned(),
            ])
        );
        git(root, &["config", "core.ignorecase", "false"]).unwrap();
        assert!(tracked(root, &tops).unwrap().is_empty());
    }

    /// `core.sharedRepository` read as Git reads it.
    #[test]
    fn repositories_shared_with_a_group_are_told_apart() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        git(root, &["init", "--quiet"]).unwrap();
        assert!(!shared_with_group(root));
        for (value, shared) in [
            ("group", true),
            ("true", true),
            ("all", true),
            ("everybody", true),
            ("1", true),
            ("2", true),
            ("0660", true),
            ("0664", true),
            ("umask", false),
            ("false", false),
            ("0", false),
            ("0640", false),
            ("0600", false),
        ] {
            git(root, &["config", "core.sharedRepository", value]).unwrap();
            assert_eq!(shared_with_group(root), shared, "{value}");
        }
    }

    /// A file that `.gitignore` takes back with `!` can be committed.
    #[test]
    fn negated_ignore_rules_leave_a_file_shareable() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        git(root, &["init", "--quiet"]).unwrap();
        fs::write(root.join(".gitignore"), "*.md\n!CLAUDE.md\n").unwrap();
        fs::write(root.join("CLAUDE.md"), "rules").unwrap();
        fs::write(root.join("notes.md"), "notes").unwrap();
        assert!(not_ignored(root, "CLAUDE.md").unwrap());
        assert!(!not_ignored(root, "notes.md").unwrap());
    }
}
