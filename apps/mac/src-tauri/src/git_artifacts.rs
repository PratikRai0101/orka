use crate::db::{self, Result};
use fs2::FileExt;
use icu_normalizer::ComposingNormalizerBorrowed;
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const BEGIN: &str = "# BEGIN Orka integration";
const END: &str = "# END Orka integration";
const SOURCE: &str = "# Orka source hook (retained)";

#[derive(Debug)]
pub(crate) enum ProtectionError {
    Refused(&'static str),
    Failed(String),
}

impl From<String> for ProtectionError {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

impl From<&str> for ProtectionError {
    fn from(error: &str) -> Self {
        Self::Failed(error.into())
    }
}

impl From<ProtectionError> for String {
    fn from(error: ProtectionError) -> Self {
        match error {
            ProtectionError::Refused(reason) => reason.into(),
            ProtectionError::Failed(error) => error,
        }
    }
}

fn git_command(checkout: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("/usr/bin/git");
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_PREFIX",
        "GIT_LITERAL_PATHSPECS",
        "GIT_GLOB_PATHSPECS",
        "GIT_NOGLOB_PATHSPECS",
        "GIT_ICASE_PATHSPECS",
    ] {
        command.env_remove(key);
    }
    command
        .current_dir(checkout)
        .arg("--no-optional-locks")
        .args(args);
    command
}

fn git(checkout: &Path, args: &[&str], path: &Path) -> Result<Output> {
    git_command(checkout, args)
        .arg("--")
        .arg(path)
        .output()
        .map_err(|e| e.to_string())
}

/// Whether Git ignores `path`, as the repository enclosing `directory` sees it.
pub(crate) fn ignored(directory: &Path, path: &Path) -> Result<bool> {
    let output = git(directory, &["check-ignore", "--quiet"], path)?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(format!(
            "Cannot verify Git ignore rules for {}",
            path.display()
        )),
    }
}

/// The files at `relative` that Git doesn't track, ignored ones too, as paths
/// relative to `directory` in the repository enclosing it.
pub(crate) fn untracked_files(directory: &Path, relative: &Path) -> Result<Vec<PathBuf>> {
    let output = git(
        directory,
        &["--literal-pathspecs", "ls-files", "-z", "--others"],
        relative,
    )?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| {
            std::str::from_utf8(path)
                .map(PathBuf::from)
                .map_err(|_| "Git listed a path that isn't UTF-8".to_owned())
        })
        .collect()
}

pub(crate) fn untracked(
    checkout: &Path,
    relative: &Path,
) -> std::result::Result<(), ProtectionError> {
    let output = git(
        checkout,
        &["--literal-pathspecs", "ls-files", "-z", "--cached"],
        relative,
    )?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr)
            .trim()
            .to_owned()
            .into());
    }
    if !output.stdout.is_empty() {
        return Err(ProtectionError::Refused("Destination is tracked by Git"));
    }
    Ok(())
}

pub(crate) fn check_hook_ownership(
    checkout: &Path,
    relative: &Path,
) -> std::result::Result<(), ProtectionError> {
    untracked(checkout, relative)?;
    let mut child = git_command(
        checkout,
        &["check-ignore", "--no-index", "-v", "-z", "--stdin"],
    )
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .map_err(|error| error.to_string())?;
    let mut input = child.stdin.take().expect("piped Git stdin");
    let write = input
        .write_all(relative.as_os_str().as_encoded_bytes())
        .and_then(|()| input.write_all(&[0]));
    drop(input);
    let output = child
        .wait_with_output()
        .map_err(|error| error.to_string())?;
    if !matches!(output.status.code(), Some(0 | 1)) {
        return Err(String::from_utf8_lossy(&output.stderr)
            .trim()
            .to_owned()
            .into());
    }
    write.map_err(|error| error.to_string())?;
    if output
        .stdout
        .split(|byte| *byte == 0)
        .nth(2)
        .is_some_and(|pattern| pattern.starts_with(b"!"))
    {
        return Err(ProtectionError::Refused(
            "Destination is explicitly included by Git",
        ));
    }
    Ok(())
}

fn rule(relative: &Path) -> Result<String> {
    let relative = relative
        .to_str()
        .ok_or("Git exclusion requires a UTF-8 path")?;
    crate::packages::safe_relative(relative)?;
    let mut rule = String::from("/");
    for c in relative.chars() {
        if matches!(c, '*' | '?' | '[' | ']' | ' ' | '\\') {
            rule.push('\\');
        }
        rule.push(c);
    }
    Ok(rule)
}

/// The rules for `relative`: as written, and with its accents composed when
/// that spells it another way. Git on macOS composes the names it reads, but
/// not its rules, so there only the composed rule matches, and elsewhere only
/// the one as written.
fn rules(relative: &Path) -> Result<Vec<String>> {
    let written = rule(relative)?;
    let path = relative.to_string_lossy();
    let composed = rule(Path::new(
        &*ComposingNormalizerBorrowed::new_nfc().normalize(&path),
    ))?;
    Ok(if composed == written {
        vec![written]
    } else {
        vec![written, composed]
    })
}

pub(crate) struct Excludes {
    _lock: fs::File,
    path: PathBuf,
    before: String,
    after: String,
    rules: BTreeMap<String, bool>,
}

impl Excludes {
    pub(crate) fn open(common: &Path) -> Result<Self> {
        let info = common.join("info");
        crate::packages::safe_directory(common, &info)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(info.join("orka-integration.lock"))
            .map_err(|e| e.to_string())?;
        FileExt::lock_exclusive(&lock).map_err(|e| e.to_string())?;
        let path = info.join("exclude");
        let content = match fs::read_to_string(&path) {
            Ok(content) => content,
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error.to_string()),
        };
        let mut rules = BTreeMap::new();
        let (before, after) =
            if let Some((before, rest)) = content.split_once(&format!("{BEGIN}\n")) {
                let (block, after) = rest
                    .split_once(&format!("{END}\n"))
                    .ok_or("Incomplete Orka Git exclude block")?;
                let mut source = false;
                for line in block.lines() {
                    if line == SOURCE {
                        source = true;
                    } else if line.starts_with('/') {
                        rules.insert(line.to_owned(), source);
                        source = false;
                    } else {
                        return Err("Unrecognized rule in Orka Git exclude block".into());
                    }
                }
                (before.to_owned(), after.to_owned())
            } else {
                (content, String::new())
            };
        Ok(Self {
            _lock: lock,
            path,
            before,
            after,
            rules,
        })
    }

    fn write(&self) -> Result<()> {
        let mut content = self.before.clone();
        if !self.rules.is_empty() {
            if !content.is_empty() && !content.ends_with('\n') {
                content.push('\n');
            }
            content.push_str(BEGIN);
            content.push('\n');
            for (rule, retain) in &self.rules {
                if *retain {
                    content.push_str(SOURCE);
                    content.push('\n');
                }
                content.push_str(rule);
                content.push('\n');
            }
            content.push_str(END);
            content.push('\n');
        }
        content.push_str(&self.after);
        db::atomic(&self.path, content.as_bytes())
    }

    pub(crate) fn protect(
        &mut self,
        checkout: &Path,
        relative: &Path,
        retain: bool,
    ) -> std::result::Result<(), ProtectionError> {
        untracked(checkout, relative)?;
        let rules = rules(relative)?;
        let previous: Vec<_> = rules
            .iter()
            .map(|rule| self.rules.get(rule).copied())
            .collect();
        let retain = retain || previous.contains(&Some(true));
        let changed = previous.iter().any(|previous| *previous != Some(retain));
        if changed {
            for rule in &rules {
                self.rules.insert(rule.clone(), retain);
            }
            self.write()?;
        }
        let output = git(checkout, &["check-ignore", "--no-index", "-q"], relative);
        if output.as_ref().is_ok_and(|output| output.status.success()) {
            return Ok(());
        }
        if changed {
            for (rule, previous) in rules.into_iter().zip(previous) {
                match previous {
                    Some(retain) => {
                        self.rules.insert(rule, retain);
                    }
                    None => {
                        self.rules.remove(&rule);
                    }
                }
            }
            self.write()?;
        }
        let output = output?;
        if output.status.code() == Some(1) {
            Err(ProtectionError::Refused(
                "Destination is not ignored by Git",
            ))
        } else {
            Err(String::from_utf8_lossy(&output.stderr)
                .trim()
                .to_owned()
                .into())
        }
    }

    /// Whether the block has the rules for `relative`.
    pub(crate) fn has(&self, relative: &Path) -> Result<bool> {
        Ok(rules(relative)?
            .iter()
            .all(|rule| self.rules.contains_key(rule)))
    }

    pub(crate) fn release(&mut self, relative: &Path) -> Result<()> {
        let mut released = false;
        for rule in rules(relative)? {
            if self.rules.get(&rule) == Some(&false) {
                self.rules.remove(&rule);
                released = true;
            }
        }
        if released {
            self.write()?;
        }
        Ok(())
    }
}

pub(crate) fn scratch(relative: &Path) -> PathBuf {
    relative.with_file_name(format!(
        ".orka-{}.pending",
        db::digest(relative.as_os_str().as_encoded_bytes())
    ))
}

pub(crate) fn publish(
    path: &Path,
    scratch: &Path,
    bytes: &[u8],
    mode: u32,
    replacing: bool,
) -> Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(mode);
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
    }
    let mut tmp = options.open(scratch).map_err(|e| e.to_string())?;
    let result = (|| -> io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            tmp.set_permissions(fs::Permissions::from_mode(mode))?;
        }
        tmp.write_all(bytes)?;
        tmp.sync_all()?;
        if replacing {
            fs::rename(scratch, path)
        } else {
            fs::hard_link(scratch, path)
        }
    })();
    if let Err(error) = fs::remove_file(scratch) {
        if error.kind() != io::ErrorKind::NotFound {
            return Err(error.to_string());
        }
    }
    result
        .and_then(|()| {
            fs::File::open(path.parent().ok_or(io::ErrorKind::InvalidInput)?)
                .and_then(|parent| parent.sync_all())
        })
        .map_err(|e| e.to_string())
}
