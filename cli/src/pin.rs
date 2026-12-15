//! The pinned copy of thencee in `~/.thencee/bin`. Prompt hooks and
//! background sync run it rather than the copy npm ran, so they start without
//! the network and keep working when npm moves or removes its copy.
//!
//! `thencee install`, `hook install` and `daemon enable` pin the running
//! thencee, with its engine when it has one. A newer thencee that npm starts
//! replaces a pinned copy; an older one never does, unless `thencee install
//! --force`. The same version replaces a copy that is missing or damaged.
//! Each file is written beside its place, flushed and renamed over it, so it
//! goes in whole. Windows can't replace a program that is running, so there
//! the running copy moves aside first, and for that moment there is none.
//! `version.json`, written last, records what is there. One thencee changes
//! the folder at a time, through a lock on `~/.thencee/bin.lock`.

use crate::{
    error::{Error, Result},
    exclude, files, paths,
};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

/// Set to `npm` by the npm launcher, so the binary it starts updates the
/// pinned copy.
pub const LAUNCHER: &str = "THENCEE_LAUNCHER";
/// The lock file beside `~/.thencee/bin`.
pub const LOCK: &str = "bin.lock";
const BINARY: &str = if cfg!(windows) {
    "thencee.exe"
} else {
    "thencee"
};
const ENGINE: &str = if cfg!(windows) {
    "thencee-engine.exe"
} else {
    "thencee-engine"
};
const RECORD: &str = "version.json";
const BUSY: &str = "Another thencee is updating the pinned copy in ~/.thencee/bin. Try again.";
/// How long a thencee that npm started waits for another one to finish
/// changing the pinned copy. That one leaves it current.
const NPM_WAIT: Duration = Duration::from_millis(500);
const FROM_NPM: &str = "Pin thencee again from npm: npx thencee install.";

/// One pinned file: the version it came with, and what it holds. The engine
/// has no version of its own: it ships in `@thencee/full` under the version
/// of the thencee release it belongs to, which is the one recorded here.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Entry {
    pub version: String,
    pub sha256: String,
    pub size: u64,
}

/// What `version.json` records.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Record {
    pub thencee: Entry,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<Entry>,
}

/// What pinning did to one file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Nothing was pinned.
    Installed,
    /// A newer version replaced it.
    Updated,
    /// The same version replaced a missing or damaged copy, or `thencee
    /// install` replaced one whose record was missing.
    Repaired,
    /// `--force` replaced it, whatever its version.
    Replaced,
}

impl Change {
    pub fn key(self) -> &'static str {
        match self {
            Self::Installed => "installed",
            Self::Updated => "updated",
            Self::Repaired => "repaired",
            Self::Replaced => "replaced",
        }
    }
}

/// How closely pinning checks the pinned files, and what may replace them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// `thencee install`, `hook install` and `daemon enable` check each
    /// file's checksum, and replace a copy whose record is missing.
    Install { force: bool },
    /// A thencee that npm started checks sizes only, and replaces a copy only
    /// when its record says it is older, or the same version and damaged.
    Npm,
}

/// The pinned copy after pinning.
pub struct Pinned {
    /// The pinned thencee, as hooks and the scheduler name it.
    pub binary: PathBuf,
    /// The pinned engine, when there is one.
    pub engine: Option<PathBuf>,
    pub record: Record,
    pub change: Option<Change>,
    pub engine_change: Option<Change>,
    /// The version pinned before.
    pub previous: Option<String>,
    /// The pinned copy is damaged, and only the same version or a newer one
    /// replaces it without `--force`.
    pub damaged: bool,
    /// The running thencee is the pinned copy, which can't replace itself.
    pub itself: bool,
}

impl Pinned {
    /// What is wrong with a damaged copy, and how to replace it.
    pub fn damage(&self) -> String {
        let version = &self.record.thencee.version;
        let path = paths::display(&self.binary);
        if self.itself {
            format!("The pinned thencee {version} at {path} is damaged, and it can't replace itself. {FROM_NPM}")
        } else {
            format!("The pinned thencee {version} at {path} is damaged. Run `thencee install` with thencee {version} or later, or `thencee install --force`.")
        }
    }
}

/// A thencee to pin.
pub struct Source {
    pub version: String,
    /// The file to copy.
    pub binary: PathBuf,
    pub engine: Option<PathBuf>,
}

impl Source {
    /// The running thencee, and the engine beside it.
    fn running() -> Result<Self> {
        let path = std::env::current_exe()
            .and_then(|path| paths::canonical(&path))
            .map_err(|error| Error::failed(format!("Can't find this thencee: {error}")))?;
        let engine = path.with_file_name(ENGINE);
        // Linux reads the running program itself, which an npm update can't
        // change under it.
        let image = Path::new("/proc/self/exe");
        let binary = if cfg!(target_os = "linux") && fs::File::open(image).is_ok() {
            image.to_owned()
        } else {
            path
        };
        Ok(Self {
            version: version(),
            binary,
            engine: engine.is_file().then_some(engine),
        })
    }
}

/// This thencee's version. Debug builds use `THENCEE_TEST_VERSION` when it
/// holds one, so tests can play an older or newer release.
pub fn version() -> String {
    #[cfg(any(debug_assertions, test))]
    if let Some(version) = std::env::var("THENCEE_TEST_VERSION")
        .ok()
        .filter(|version| parse(version).is_some())
    {
        return version;
    }
    env!("CARGO_PKG_VERSION").to_owned()
}

/// `~/.thencee/bin`.
pub fn folder() -> Result<PathBuf> {
    Ok(paths::state_root()?.join("bin"))
}

/// Where the pinned thencee is, as hooks and the scheduler name it.
pub fn binary() -> Result<PathBuf> {
    let folder = folder()?;
    Ok(paths::canonical(&folder).unwrap_or(folder).join(BINARY))
}

/// As `binary`, unless `~/.thencee/bin` is a link, which thencee won't
/// change.
pub fn own_binary() -> Result<PathBuf> {
    own_folder(&folder()?)?;
    binary()
}

fn lock_file() -> Result<PathBuf> {
    Ok(paths::state_root()?.join(LOCK))
}

/// Whether the npm launcher started this thencee.
pub fn launched_by_npm() -> bool {
    std::env::var_os(LAUNCHER).is_some_and(|launcher| launcher == "npm")
}

/// Pins the running thencee for `thencee install`, `hook install` and
/// `daemon enable`, checking the pinned files' checksums.
pub fn install(force: bool) -> Result<Pinned> {
    let source = Source::running()?;
    let folder = folder()?;
    let itself = paths::canonical(&source.binary)
        .ok()
        .is_some_and(|running| paths::canonical(&folder.join(BINARY)).ok() == Some(running));
    // The pinned copy has nothing to copy: it reads what is pinned.
    place(
        &folder,
        &lock_file()?,
        (!itself).then_some(&source),
        Mode::Install { force },
        exclude::WAIT,
    )?
    .ok_or_else(|| Error::failed(BUSY))
}

/// Pins the running thencee, as `install` does without `--force`, for a
/// prompt hook or background sync to run. Fails while the pinned copy is
/// damaged and only a newer thencee or `--force` replaces it.
pub fn ensure() -> Result<Pinned> {
    let pinned = install(false)?;
    if pinned.damaged {
        return Err(Error::failed(pinned.damage()));
    }
    Ok(pinned)
}

/// For the binary that npm started: updates the pinned copy, if there is
/// one, when this thencee is newer, or repairs it when it is missing or the
/// wrong size. Says on stderr what it did, or what it couldn't; never stops
/// the command.
pub fn refresh_from_npm() {
    if !launched_by_npm() {
        return;
    }
    let note = Source::running()
        .and_then(|source| refresh_in(&folder()?, &lock_file()?, &source))
        .unwrap_or_else(|error| {
            Some(format!(
                "couldn't update the copy in ~/.thencee/bin that prompt hooks and background sync run: {}",
                error.message
            ))
        });
    if let Some(note) = note {
        eprintln!("thencee: {note}");
    }
}

/// Pins `source`, a thencee npm started, in `folder` when the copy there
/// needs it, and says what to tell its user. It reads before it writes: a
/// copy that needs nothing, as in an assistant's sandbox where `~/.thencee`
/// can't be written, gets nothing written and nothing said.
fn refresh_in(folder: &Path, lock: &Path, source: &Source) -> Result<Option<String>> {
    let found = look(folder, false);
    let path = paths::display(&folder.join(BINARY));
    let users = "that prompt hooks and background sync run";
    let Some(record) = &found.record else {
        // npm never pins a copy that isn't there, and without its record
        // nothing tells the version of one that is.
        return Ok(found.binary.then(|| {
            format!("the copy in {path} {users} has no record of its version. Run thencee install to pin this thencee there.")
        }));
    };
    let (change, engine_change) = decide(source, &found, Mode::Npm);
    if change.is_none() && engine_change.is_none() {
        // Only a newer thencee or `--force` replaces a damaged copy.
        return Ok(if !found.intact_binary {
            let version = &record.thencee.version;
            Some(format!("the copy in {path} {users} is damaged. Run thencee install with thencee {version} or later, or thencee install --force."))
        } else if record.engine.as_ref().is_some_and(|_| !found.intact_engine) {
            Some(format!("the engine beside the copy in {path} {users} is damaged. Run thencee-full install with the thencee release it came with or a later one, or thencee-full install --force."))
        } else {
            None
        });
    }
    // `None` while another thencee changes it, which leaves it current.
    let Some(pinned) = place(folder, lock, Some(source), Mode::Npm, NPM_WAIT)? else {
        return Ok(None);
    };
    Ok(
        (pinned.change.is_some() || pinned.engine_change.is_some()).then(|| {
            format!(
                "the copy in {} {users} is now {}.",
                paths::display(&pinned.binary),
                pinned.record.thencee.version
            )
        }),
    )
}

/// Refuses a `~/.thencee/bin` that is a symbolic link: pinning would change
/// the folder it points to, and clear files there that look like its own.
fn own_folder(folder: &Path) -> Result<()> {
    match fs::symlink_metadata(folder) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(Error::failed(format!(
            "{} is a symbolic link. thencee keeps its pinned copy only in a folder of its own: remove the link, then run thencee install.",
            paths::display(folder)
        ))),
        _ => Ok(()),
    }
}

/// Takes the lock on `lock`, waiting up to `wait`. `None` when another
/// thencee held it all that time.
fn hold(lock: &Path, wait: Duration) -> Result<Option<exclude::Lock>> {
    match exclude::Lock::on(lock, wait, false, BUSY) {
        Ok(Some(lock)) => Ok(Some(lock)),
        // Two thencees could otherwise leave one's copy with the other's
        // record. Prompt hooks need a lock as well.
        Ok(None) => Err(Error::failed(
            "The pinned copy in ~/.thencee/bin needs a file system that supports locking.",
        )),
        Err(error) if error.message == BUSY => Ok(None),
        Err(error) => Err(error),
    }
}

/// What is pinned in a folder, read without changing anything.
struct Found {
    record: Option<Record>,
    /// Whether a pinned thencee is there, recorded or not.
    binary: bool,
    intact_binary: bool,
    intact_engine: bool,
}

/// Reads what is pinned in `folder`. `thorough` checks each pinned file's
/// checksum, not only its size.
fn look(folder: &Path, thorough: bool) -> Found {
    let record = read_record(folder);
    let binary = folder.join(BINARY);
    Found {
        binary: fs::symlink_metadata(&binary).is_ok(),
        intact_binary: record
            .as_ref()
            .is_some_and(|record| intact(&binary, &record.thencee, thorough)),
        intact_engine: record
            .as_ref()
            .and_then(|record| record.engine.as_ref())
            .is_some_and(|entry| intact(&folder.join(ENGINE), entry, thorough)),
        record,
    }
}

/// Pins `source` in `folder`, or with no source reads what is pinned. `None`
/// when another thencee held `lock` for all of `wait`, or when npm started
/// `source` and nothing is pinned.
fn place(
    folder: &Path,
    lock: &Path,
    source: Option<&Source>,
    mode: Mode,
    wait: Duration,
) -> Result<Option<Pinned>> {
    own_folder(folder)?;
    paths::private_dir(folder)?;
    let Some(_lock) = hold(lock, wait)? else {
        return Ok(None);
    };
    clean(folder, read_record(folder).as_ref());
    let found = look(folder, matches!(mode, Mode::Install { .. }));
    let (change, engine_change) = match source {
        Some(source) => decide(source, &found, mode),
        None => (None, None),
    };
    let previous = found
        .record
        .as_ref()
        .map(|record| record.thencee.version.clone());
    let mut next = found.record.clone();
    if let (Some(_), Some(source)) = (change, source) {
        let entry = put(folder, BINARY, &source.binary, &source.version)?;
        next = Some(Record {
            thencee: entry,
            engine: next.and_then(|record| record.engine),
        });
    }
    let Some(mut next) = next else {
        return match source {
            // npm's runs never pin a first copy.
            Some(_) => Ok(None),
            None => Err(Error::failed(format!(
                "{}, the record of the pinned thencee, is missing, and the pinned copy can't vouch for itself. {FROM_NPM}",
                paths::display(&folder.join(RECORD))
            ))),
        };
    };
    if let (Some(_), Some(source)) = (engine_change, source) {
        if let Some(engine) = &source.engine {
            next.engine = Some(put(folder, ENGINE, engine, &source.version)?);
        }
    }
    if change.is_some() || engine_change.is_some() {
        let mut bytes = serde_json::to_vec_pretty(&next).map_err(|error| error.to_string())?;
        bytes.push(b'\n');
        paths::write_private(&folder.join(RECORD), &bytes)?;
        sync_folder(folder);
    }
    let folder = paths::canonical(folder).unwrap_or_else(|_| folder.to_owned());
    Ok(Some(Pinned {
        binary: folder.join(BINARY),
        engine: next.engine.as_ref().map(|_| folder.join(ENGINE)),
        damaged: change.is_none() && !found.intact_binary,
        itself: source.is_none(),
        record: next,
        change,
        engine_change,
        previous,
    }))
}

/// What pinning `source` does to the pinned thencee and to its engine.
fn decide(source: &Source, found: &Found, mode: Mode) -> (Option<Change>, Option<Change>) {
    let recorded = found.record.as_ref();
    let change = match recorded {
        Some(record) => replace(&source.version, &record.thencee, found.intact_binary, mode),
        // npm leaves a copy without its record to `thencee install`: nothing
        // tells its version, so it may be newer.
        None if mode == Mode::Npm => None,
        None if found.binary => Some(Change::Repaired),
        None => Some(Change::Installed),
    };
    let engine_change = source.engine.as_ref().and_then(|_| {
        match recorded.and_then(|record| record.engine.as_ref()) {
            Some(engine) => replace(&source.version, engine, found.intact_engine, mode),
            // An engine goes in beside a pinned thencee.
            None => (recorded.is_some() || change.is_some()).then_some(Change::Installed),
        }
    });
    (change, engine_change)
}

/// What to do with a pinned file that `pinned` records, given the version on
/// offer.
fn replace(offered: &str, pinned: &Entry, intact: bool, mode: Mode) -> Option<Change> {
    if mode == (Mode::Install { force: true }) {
        return Some(Change::Replaced);
    }
    match compare(offered, &pinned.version) {
        Some(Ordering::Greater) => Some(Change::Updated),
        Some(Ordering::Equal) if !intact => Some(Change::Repaired),
        // A version the record can't tell is a damaged record, which only
        // `thencee install` replaces.
        None if mode != Mode::Npm => Some(Change::Repaired),
        _ => None,
    }
}

/// Whether the file at `path` is what `entry` records: its size, and with
/// `thorough` its checksum. A link to a file isn't the file.
fn intact(path: &Path, entry: &Entry, thorough: bool) -> bool {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && metadata.len() == entry.size => {
            !thorough || fs::read(path).is_ok_and(|bytes| files::digest(&bytes) == entry.sha256)
        }
        _ => false,
    }
}

/// The record in `folder`, unless it is missing, damaged or a link.
fn read_record(folder: &Path) -> Option<Record> {
    let path = folder.join(RECORD);
    if !fs::symlink_metadata(&path).ok()?.is_file() {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// Copies `from` to `name` in `folder` whole, and says what it holds.
fn put(folder: &Path, name: &str, from: &Path, version: &str) -> Result<Entry> {
    let bytes = fs::read(from).map_err(|error| {
        Error::failed(format!(
            "Can't read {}: {}",
            paths::display(from),
            paths::said(&error)
        ))
    })?;
    let target = folder.join(name);
    let failed = |error: &io::Error| {
        Error::failed(format!(
            "Can't write {}: {}",
            paths::display(&target),
            paths::said(error)
        ))
    };
    let mut staged = tempfile::Builder::new()
        .prefix(".thencee-")
        .suffix(".tmp")
        .tempfile_in(folder)
        .map_err(|error| failed(&error))?;
    io::Write::write_all(&mut staged, &bytes).map_err(|error| failed(&error))?;
    staged
        .as_file()
        .sync_all()
        .map_err(|error| failed(&error))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(staged.path(), fs::Permissions::from_mode(0o755))
            .map_err(|error| failed(&error))?;
    }
    // Closed before it takes the copy's place: Linux won't start a program
    // that is open for writing, and Windows one that is open at all.
    swap(staged.into_temp_path(), &target).map_err(|error| failed(&error))?;
    Ok(Entry {
        version: version.to_owned(),
        sha256: files::digest(&bytes),
        size: bytes.len() as u64,
    })
}

/// Renames `staged` over `target`. A process running the old copy keeps it.
#[cfg(not(windows))]
fn swap(staged: tempfile::TempPath, target: &Path) -> io::Result<()> {
    staged.persist(target).map_err(|error| error.error)
}

/// Renames `staged` over `target`. Windows can't replace a program that is
/// running, but it can rename it: then the old copy moves aside, and goes
/// once nothing runs it.
#[cfg(windows)]
fn swap(staged: tempfile::TempPath, target: &Path) -> io::Result<()> {
    let staged = match staged.persist(target) {
        Ok(()) => return Ok(()),
        Err(error) => error.path,
    };
    let aside = target.with_file_name(format!(
        ".{}.{}.old",
        target
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(BINARY),
        uuid::Uuid::new_v4()
    ));
    let moved = match fs::rename(target, &aside) {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    if let Err(error) = staged.persist_noclobber(target) {
        if moved {
            let _ = fs::rename(&aside, target);
        }
        return Err(error.error);
    }
    if moved {
        let _ = fs::remove_file(&aside);
    }
    Ok(())
}

/// Flushes `folder`'s entries, so a rename survives a crash. Windows has no
/// handle on a folder to flush.
fn sync_folder(folder: &Path) {
    #[cfg(unix)]
    if let Ok(folder) = fs::File::open(folder) {
        let _ = folder.sync_all();
    }
    #[cfg(not(unix))]
    let _ = folder;
}

/// Removes what an interrupted thencee left: staged files, and on Windows
/// copies moved aside that nothing runs any more. A copy moved aside whose
/// place is empty, because putting the new one in failed and so did moving
/// it back, goes back when it is the one `record` names.
fn clean(folder: &Path, record: Option<&Record>) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(".tmp") || (name.starts_with('.') && name.ends_with(".tmp")) {
            let _ = fs::remove_file(entry.path());
            continue;
        }
        let Some(aside) = name
            .strip_prefix('.')
            .and_then(|name| name.strip_suffix(".old"))
        else {
            continue;
        };
        let from = aside.rsplit_once('.').map_or(aside, |(from, _)| from);
        let recorded = record.and_then(|record| match from {
            BINARY => Some(&record.thencee),
            ENGINE => record.engine.as_ref(),
            _ => None,
        });
        let place = folder.join(from);
        if fs::symlink_metadata(&place).is_err()
            && recorded.is_some_and(|recorded| intact(&entry.path(), recorded, true))
            && fs::rename(entry.path(), &place).is_ok()
        {
            continue;
        }
        let _ = fs::remove_file(entry.path());
    }
}

/// What `thencee uninstall` did.
pub struct Removed {
    pub folder: PathBuf,
    /// Whether there was a pinned copy.
    pub found: bool,
    /// Whether the folder went too. It stays while it holds anything else.
    pub folder_removed: bool,
    /// Files that stayed, as a running program on Windows does.
    pub left: Vec<PathBuf>,
}

/// Removes the pinned files and `~/.thencee/bin`, if nothing else is in it.
pub fn remove() -> Result<Removed> {
    remove_in(&folder()?, &lock_file()?)
}

fn remove_in(folder: &Path, lock: &Path) -> Result<Removed> {
    let mut removed = Removed {
        folder: folder.to_owned(),
        found: false,
        folder_removed: false,
        left: Vec::new(),
    };
    own_folder(folder)?;
    if !folder.is_dir() {
        return Ok(removed);
    }
    let _lock = hold(lock, exclude::WAIT)?.ok_or_else(|| Error::failed(BUSY))?;
    for name in [BINARY, ENGINE, RECORD] {
        let path = folder.join(name);
        match fs::remove_file(&path) {
            Ok(()) => removed.found = true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            // A program that is running on Windows can only move aside.
            Err(_) if cfg!(windows) => {
                removed.found = true;
                let aside = folder.join(format!(".{name}.{}.old", uuid::Uuid::new_v4()));
                if fs::rename(&path, &aside).is_err() {
                    removed.left.push(path);
                } else if fs::remove_file(&aside).is_err() {
                    removed.left.push(aside);
                }
            }
            Err(error) => {
                return Err(Error::failed(format!(
                    "Can't remove {}: {}",
                    paths::display(&path),
                    paths::said(&error)
                )))
            }
        }
    }
    clean(folder, None);
    removed.folder_removed = fs::remove_dir(folder).is_ok();
    Ok(removed)
}

/// What `thencee status` shows about the pinned copy.
pub struct Status {
    pub binary: PathBuf,
    /// What `version.json` records, unless it is missing or damaged.
    pub record: Option<Record>,
    /// The pinned thencee matches the record.
    pub intact: bool,
    /// The pinned engine, if there is one, matches the record.
    pub engine_intact: bool,
    /// This thencee's version.
    pub running: String,
    /// This thencee is newer than the pinned one, so `thencee install`
    /// would update it.
    pub outdated: bool,
}

/// The pinned copy, or `None` when nothing is pinned.
pub fn status() -> Result<Option<Status>> {
    let folder = folder()?;
    own_folder(&folder)?;
    let found = look(&folder, true);
    if found.record.is_none() && !found.binary {
        return Ok(None);
    }
    let running = version();
    Ok(Some(Status {
        binary: paths::canonical(&folder).unwrap_or(folder).join(BINARY),
        intact: found.intact_binary,
        engine_intact: found
            .record
            .as_ref()
            .is_none_or(|record| record.engine.is_none() || found.intact_engine),
        outdated: found.record.as_ref().is_some_and(|record| {
            compare(&running, &record.thencee.version) == Some(Ordering::Greater)
        }),
        record: found.record,
        running,
    }))
}

/// The pinned copy as a process first saw it, to tell when another lands.
pub struct Watch {
    record: Option<PathBuf>,
    seen: Option<Vec<u8>>,
}

impl Watch {
    pub fn start() -> Self {
        let record = folder().ok().map(|folder| folder.join(RECORD));
        let seen = record.as_ref().and_then(|record| fs::read(record).ok());
        Self { record, seen }
    }

    /// Whether thencee pinned another copy since `start`. A copy that was
    /// removed, as `thencee uninstall` removes it, doesn't count: there is no
    /// new one to start.
    pub fn changed(&self) -> bool {
        self.record
            .as_ref()
            .and_then(|record| fs::read(record).ok())
            .is_some_and(|now| self.seen.as_ref() != Some(&now))
    }
}

/// A version as semver orders it: its numbers, then whether it is a
/// prerelease and which. `None` for text that isn't a version.
fn parse(version: &str) -> Option<([u64; 3], Vec<&str>)> {
    let version = version
        .split_once('+')
        .map_or(version, |(version, _)| version);
    let (core, prerelease) = match version.split_once('-') {
        Some((core, prerelease)) => (core, Some(prerelease)),
        None => (version, None),
    };
    let mut numbers = [0; 3];
    let mut parts = core.split('.');
    for number in &mut numbers {
        let part = parts.next()?;
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        *number = part.parse().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    let identifiers: Vec<&str> = prerelease.map_or_else(Vec::new, |text| text.split('.').collect());
    if identifiers.iter().any(|identifier| {
        identifier.is_empty()
            || !identifier
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    }) {
        return None;
    }
    Some((numbers, identifiers))
}

/// Orders two versions as semver does. `None` when either isn't one.
pub fn compare(left: &str, right: &str) -> Option<Ordering> {
    let (left, right) = (parse(left)?, parse(right)?);
    Some(left.0.cmp(&right.0).then_with(|| {
        match (left.1.is_empty(), right.1.is_empty()) {
            (true, true) => Ordering::Equal,
            // A release comes after its prereleases.
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                for (a, b) in left.1.iter().zip(&right.1) {
                    let order = match (a.parse::<u64>(), b.parse::<u64>()) {
                        (Ok(a), Ok(b)) => a.cmp(&b),
                        (Ok(_), Err(_)) => Ordering::Less,
                        (Err(_), Ok(_)) => Ordering::Greater,
                        (Err(_), Err(_)) => a.cmp(b),
                    };
                    if order != Ordering::Equal {
                        return order;
                    }
                }
                left.1.len().cmp(&right.1.len())
            }
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        _folder: tempfile::TempDir,
        root: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let root = paths::canonical(folder.path()).unwrap();
            Self {
                _folder: folder,
                root,
            }
        }

        fn bin(&self) -> PathBuf {
            self.root.join("bin")
        }

        fn lock(&self) -> PathBuf {
            self.root.join(LOCK)
        }

        /// A thencee of `version` whose binary holds `text`.
        fn source(&self, version: &str, text: &str, engine: Option<&str>) -> Source {
            let folder = self
                .root
                .join("npm")
                .join(version)
                .join(&files::digest(text.as_bytes())[..12]);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join(BINARY), text).unwrap();
            if let Some(engine) = engine {
                fs::write(folder.join(ENGINE), engine).unwrap();
            }
            Source {
                version: version.to_owned(),
                binary: folder.join(BINARY),
                engine: engine.map(|_| folder.join(ENGINE)),
            }
        }

        /// Pins `source` as `thencee install` does, with or without
        /// `--force`, or without `thorough` checks as npm's runs do.
        fn try_pin(&self, source: &Source, force: bool, thorough: bool) -> Result<Option<Pinned>> {
            let mode = if thorough {
                Mode::Install { force }
            } else {
                Mode::Npm
            };
            place(
                &self.bin(),
                &self.lock(),
                Some(source),
                mode,
                Duration::ZERO,
            )
        }

        fn pin(&self, source: &Source, force: bool, thorough: bool) -> Pinned {
            self.try_pin(source, force, thorough).unwrap().unwrap()
        }

        fn pinned(&self) -> String {
            fs::read_to_string(self.bin().join(BINARY)).unwrap()
        }

        fn record(&self) -> Record {
            read_record(&self.bin()).unwrap()
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(self.bin())
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }
    }

    #[test]
    fn versions_order_as_semver_does() {
        let ordered = [
            "0.1.0",
            "0.2.0-alpha",
            "0.2.0-alpha.1",
            "0.2.0-alpha.beta",
            "0.2.0-beta.2",
            "0.2.0-beta.11",
            "0.2.0-rc.1",
            "0.2.0",
            "0.10.0",
            "1.0.0",
        ];
        for pair in ordered.windows(2) {
            assert_eq!(compare(pair[0], pair[1]), Some(Ordering::Less), "{pair:?}");
            assert_eq!(
                compare(pair[1], pair[0]),
                Some(Ordering::Greater),
                "{pair:?}"
            );
        }
        assert_eq!(compare("1.2.3+build.5", "1.2.3"), Some(Ordering::Equal));
        for invalid in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "v1.2.3",
            "1.2.x",
            "1.2.3-",
            "1.2.3-a..b",
        ] {
            assert_eq!(compare(invalid, "1.2.3"), None, "{invalid}");
        }
    }

    #[test]
    fn a_newer_version_replaces_the_copy_and_an_older_one_never_does() {
        let fixture = Fixture::new();
        let first = fixture.pin(&fixture.source("0.2.0", "two", None), false, true);
        assert_eq!(first.change, Some(Change::Installed));
        assert_eq!(fixture.pinned(), "two");
        assert_eq!(fixture.record().thencee.version, "0.2.0");
        assert_eq!(fixture.record().thencee.sha256, files::digest(b"two"));

        let same = fixture.pin(&fixture.source("0.2.0", "two", None), false, true);
        assert_eq!(same.change, None);

        let older = fixture.pin(&fixture.source("0.1.0", "one", None), false, true);
        assert_eq!(older.change, None);
        assert!(!older.damaged);
        assert_eq!(fixture.pinned(), "two");

        let newer = fixture.pin(&fixture.source("0.3.0-beta.1", "three", None), false, true);
        assert_eq!(newer.change, Some(Change::Updated));
        assert_eq!(newer.previous.as_deref(), Some("0.2.0"));
        assert_eq!(fixture.pinned(), "three");
        assert_eq!(fixture.record().thencee.version, "0.3.0-beta.1");

        let forced = fixture.pin(&fixture.source("0.1.0", "one", None), true, true);
        assert_eq!(forced.change, Some(Change::Replaced));
        assert_eq!(fixture.pinned(), "one");
        assert_eq!(fixture.record().thencee.version, "0.1.0");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(fixture.bin().join(BINARY))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o755);
            let mode = fs::metadata(fixture.bin()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        // Nothing staged is left behind.
        assert_eq!(fixture.names(), [BINARY, RECORD]);
    }

    #[test]
    fn a_damaged_copy_is_repaired_by_the_same_version_but_not_an_older_one() {
        let fixture = Fixture::new();
        fixture.pin(&fixture.source("0.2.0", "two", None), false, true);
        // The same size, other bytes: only the checksum tells.
        fs::write(fixture.bin().join(BINARY), "TWO").unwrap();
        let quick = fixture.pin(&fixture.source("0.2.0", "two", None), false, false);
        assert_eq!(quick.change, None);
        let checked = fixture.pin(&fixture.source("0.2.0", "two", None), false, true);
        assert_eq!(checked.change, Some(Change::Repaired));
        assert_eq!(fixture.pinned(), "two");

        // A missing copy shows by its size too.
        fs::remove_file(fixture.bin().join(BINARY)).unwrap();
        let older = fixture.pin(&fixture.source("0.1.0", "one", None), false, false);
        assert_eq!(older.change, None);
        assert!(older.damaged);
        let repaired = fixture.pin(&fixture.source("0.2.0", "two", None), false, false);
        assert_eq!(repaired.change, Some(Change::Repaired));
        assert_eq!(fixture.pinned(), "two");

        // A damaged record leaves nothing to tell the copy's version by.
        // npm's runs leave it, and `thencee install` replaces it.
        fs::write(fixture.bin().join(RECORD), "{").unwrap();
        let older = fixture.source("0.1.0", "one", None);
        let note = refresh_in(&fixture.bin(), &fixture.lock(), &older)
            .unwrap()
            .unwrap();
        assert!(
            note.ends_with(
                "has no record of its version. Run thencee install to pin this thencee there."
            ),
            "{note}"
        );
        assert_eq!(fixture.pinned(), "two");
        let rewritten = fixture.pin(&older, false, true);
        assert_eq!(rewritten.change, Some(Change::Repaired));
        assert_eq!(rewritten.previous, None);
        assert_eq!(fixture.record().thencee.version, "0.1.0");
        assert_eq!(fixture.pinned(), "one");
    }

    #[test]
    fn npm_says_what_it_cant_repair_and_writes_nothing_to_a_current_copy() {
        let fixture = Fixture::new();
        fixture.pin(&fixture.source("0.2.0", "two", Some("engine")), false, true);
        fs::remove_file(fixture.lock()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(fixture.bin(), fs::Permissions::from_mode(0o750)).unwrap();
        }
        let current = fixture.source("0.2.0", "two", Some("engine"));
        assert_eq!(
            refresh_in(&fixture.bin(), &fixture.lock(), &current).unwrap(),
            None
        );
        assert!(!fixture.lock().exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(fixture.bin()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o750);
        }

        // An older thencee can't repair a damaged copy, and says so.
        let older = fixture.source("0.1.0", "one", None);
        fs::write(fixture.bin().join(BINARY), "damaged").unwrap();
        let note = refresh_in(&fixture.bin(), &fixture.lock(), &older)
            .unwrap()
            .unwrap();
        assert!(
            note.ends_with("is damaged. Run thencee install with thencee 0.2.0 or later, or thencee install --force."),
            "{note}"
        );
        assert_eq!(fixture.pinned(), "damaged");
        fixture.pin(&current, false, true);
        fs::write(fixture.bin().join(ENGINE), "damaged engine").unwrap();
        let note = refresh_in(&fixture.bin(), &fixture.lock(), &older)
            .unwrap()
            .unwrap();
        assert!(note.starts_with("the engine beside the copy in "), "{note}");
        assert!(note.contains("thencee-full install"), "{note}");
    }

    #[test]
    fn the_engine_is_pinned_beside_thencee_and_kept_by_a_thencee_without_one() {
        let fixture = Fixture::new();
        let full = fixture.pin(
            &fixture.source("0.2.0", "two", Some("engine two")),
            false,
            true,
        );
        assert_eq!(full.engine_change, Some(Change::Installed));
        assert_eq!(full.engine, Some(fixture.bin().join(ENGINE)));
        assert_eq!(
            fs::read_to_string(fixture.bin().join(ENGINE)).unwrap(),
            "engine two"
        );
        let engine = fixture.record().engine.unwrap();
        assert_eq!(engine.version, "0.2.0");
        assert_eq!(engine.sha256, files::digest(b"engine two"));

        // A newer thencee without the engine leaves it.
        let lite = fixture.pin(&fixture.source("0.3.0", "three", None), false, true);
        assert_eq!(lite.change, Some(Change::Updated));
        assert_eq!(lite.engine_change, None);
        assert_eq!(fixture.record().engine.unwrap().version, "0.2.0");

        // The same version with the engine updates only the engine.
        let both = fixture.pin(
            &fixture.source("0.3.0", "three", Some("engine three")),
            false,
            true,
        );
        assert_eq!(both.change, None);
        assert_eq!(both.engine_change, Some(Change::Updated));
        assert_eq!(
            fs::read_to_string(fixture.bin().join(ENGINE)).unwrap(),
            "engine three"
        );
    }

    #[test]
    fn another_thencee_holding_the_lock_leaves_the_copy_alone() {
        let fixture = Fixture::new();
        fs::create_dir_all(fixture.bin()).unwrap();
        let held = exclude::Lock::on(&fixture.lock(), Duration::ZERO, false, BUSY)
            .unwrap()
            .unwrap();
        let source = fixture.source("0.2.0", "two", None);
        let busy = place(
            &fixture.bin(),
            &fixture.lock(),
            Some(&source),
            Mode::Install { force: false },
            Duration::from_millis(50),
        )
        .unwrap();
        assert!(busy.is_none());
        assert!(!fixture.bin().join(BINARY).exists());
        drop(held);
        assert_eq!(
            fixture.pin(&source, false, true).change,
            Some(Change::Installed)
        );
    }

    #[test]
    fn concurrent_pins_leave_a_whole_copy_that_matches_its_record() {
        let fixture = Fixture::new();
        let sources: Vec<_> = (0..8)
            .map(|index| {
                fixture.source(
                    &format!("0.{index}.0"),
                    &format!("binary {index} {}", "x".repeat(index * 1000)),
                    Some(&format!("engine {index}")),
                )
            })
            .collect();
        std::thread::scope(|scope| {
            for source in &sources {
                let fixture = &fixture;
                scope.spawn(move || {
                    place(
                        &fixture.bin(),
                        &fixture.lock(),
                        Some(source),
                        Mode::Install { force: true },
                        Duration::from_secs(30),
                    )
                    .unwrap()
                    .unwrap();
                });
            }
        });
        let record = fixture.record();
        let pinned = fs::read(fixture.bin().join(BINARY)).unwrap();
        assert_eq!(files::digest(&pinned), record.thencee.sha256);
        let engine = fs::read(fixture.bin().join(ENGINE)).unwrap();
        assert_eq!(files::digest(&engine), record.engine.unwrap().sha256);
        assert!(String::from_utf8(pinned)
            .unwrap()
            .starts_with(&format!("binary {}", &record.thencee.version[2..3])));
    }

    /// Whoever sees the record change, such as background sync, which then
    /// stops so the scheduler starts the new copy, must find that copy in
    /// place: the record is written after the files it names.
    #[test]
    fn the_record_names_a_copy_only_once_it_is_in_place() {
        let fixture = Fixture::new();
        fixture.pin(
            &fixture.source("0.1.0", "one", Some("engine one")),
            false,
            true,
        );
        let next = fixture.source(
            "0.2.0",
            &"two".repeat(200_000),
            Some(&"engine two".repeat(200_000)),
        );
        // Reads the record, then the files it names, as such a process would.
        let check = || {
            let Some(record) = read_record(&fixture.bin()) else {
                return;
            };
            // Windows has no copy for the moment it moves one aside.
            let (Ok(binary), Ok(engine)) = (
                fs::read(fixture.bin().join(BINARY)),
                fs::read(fixture.bin().join(ENGINE)),
            ) else {
                return;
            };
            if record.thencee.version == "0.2.0" {
                assert_eq!(files::digest(&binary), record.thencee.sha256);
                assert_eq!(files::digest(&engine), record.engine.unwrap().sha256);
            }
        };
        std::thread::scope(|scope| {
            // A pin that fails ends the test, not just the thread.
            let pinning = scope.spawn(|| fixture.pin(&next, false, true));
            while !pinning.is_finished() {
                check();
            }
            pinning.join().unwrap();
        });
        assert_eq!(fixture.record().thencee.version, "0.2.0");
        check();
    }

    #[test]
    fn leftovers_of_an_interrupted_pin_are_cleared_and_nothing_else() {
        let fixture = Fixture::new();
        let source = fixture.source("0.1.0", "one", None);
        fixture.pin(&source, false, true);
        for name in [
            ".thencee-a1b2.tmp",
            ".tmpA1b2C3",
            ".thencee.00000000-0000-4000-8000-000000000000.old",
            ".version.json.00000000-0000-4000-8000-000000000000.old",
            "notes.txt",
            "notes.old",
        ] {
            fs::write(fixture.bin().join(name), "left").unwrap();
        }
        assert_eq!(fixture.pin(&source, false, true).change, None);
        assert_eq!(fixture.names(), ["notes.old", "notes.txt", BINARY, RECORD]);
    }

    /// Windows moves a running copy aside to put a new one in its place. When
    /// that fails and so does moving the old one back, the old one is all
    /// there is, and it goes back.
    #[test]
    fn a_copy_moved_aside_goes_back_when_its_place_is_empty() {
        let fixture = Fixture::new();
        fixture.pin(&fixture.source("0.2.0", "two", None), false, true);
        let aside = fixture.bin().join(format!(
            ".{BINARY}.00000000-0000-4000-8000-000000000000.old"
        ));
        fs::rename(fixture.bin().join(BINARY), &aside).unwrap();
        let older = fixture.pin(&fixture.source("0.1.0", "one", None), false, true);
        assert_eq!(older.change, None);
        assert!(!older.damaged);
        assert_eq!(fixture.pinned(), "two");
        assert!(!aside.exists());

        // One that isn't the recorded copy goes.
        fs::write(&aside, "stale").unwrap();
        fixture.pin(&fixture.source("0.1.0", "one", None), false, true);
        assert!(!aside.exists());
        assert_eq!(fixture.pinned(), "two");
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_folder_is_refused_and_left_as_it_is() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new();
        let elsewhere = fixture.root.join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        for name in [".tmp-yours", ".yours.old", BINARY] {
            fs::write(elsewhere.join(name), "yours").unwrap();
        }
        fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink(&elsewhere, fixture.bin()).unwrap();

        let refused = fixture
            .try_pin(&fixture.source("0.2.0", "two", None), false, true)
            .err()
            .unwrap();
        assert!(
            refused.message.contains("is a symbolic link"),
            "{}",
            refused.message
        );
        let removed = remove_in(&fixture.bin(), &fixture.lock()).err().unwrap();
        assert!(
            removed.message.contains("is a symbolic link"),
            "{}",
            removed.message
        );
        let mut names: Vec<_> = fs::read_dir(&elsewhere)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, [".tmp-yours", ".yours.old", BINARY]);
        assert_eq!(fs::read_to_string(elsewhere.join(BINARY)).unwrap(), "yours");
        let mode = fs::metadata(&elsewhere).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_place_of_the_copy_is_replaced_by_the_copy() {
        let fixture = Fixture::new();
        let source = fixture.source("0.2.0", "two", None);
        fixture.pin(&source, false, true);
        // A link to the very bytes recorded still isn't the pinned copy.
        let elsewhere = fixture.root.join("two");
        fs::write(&elsewhere, "two").unwrap();
        fs::remove_file(fixture.bin().join(BINARY)).unwrap();
        std::os::unix::fs::symlink(&elsewhere, fixture.bin().join(BINARY)).unwrap();
        let repaired = fixture.pin(&source, false, true);
        assert_eq!(repaired.change, Some(Change::Repaired));
        assert!(fs::symlink_metadata(fixture.bin().join(BINARY))
            .unwrap()
            .is_file());
        assert_eq!(fs::read_to_string(&elsewhere).unwrap(), "two");
    }

    #[test]
    fn removal_takes_the_pinned_files_and_their_folder_only() {
        let fixture = Fixture::new();
        fixture.pin(&fixture.source("0.2.0", "two", Some("engine")), false, true);
        fs::write(fixture.root.join("config.json"), "{}").unwrap();
        let removed = remove_in(&fixture.bin(), &fixture.lock()).unwrap();
        assert!(removed.found);
        assert!(removed.folder_removed);
        assert!(removed.left.is_empty());
        assert!(!fixture.bin().exists());
        assert!(fixture.root.join("config.json").is_file());

        // A file of yours in the folder keeps it.
        fixture.pin(&fixture.source("0.2.0", "two", None), false, true);
        fs::write(fixture.bin().join("notes.txt"), "mine").unwrap();
        let removed = remove_in(&fixture.bin(), &fixture.lock()).unwrap();
        assert!(removed.found);
        assert!(!removed.folder_removed);
        assert!(!fixture.bin().join(BINARY).exists());
        assert!(!fixture.bin().join(RECORD).exists());
        assert!(fixture.bin().join("notes.txt").is_file());
        assert!(
            !remove_in(&fixture.root.join("missing"), &fixture.lock())
                .unwrap()
                .found
        );
    }

    /// Windows can't replace or delete a program that is running. The new
    /// copy still takes its place, and the old one goes once it stops.
    #[cfg(windows)]
    #[test]
    fn a_running_copy_is_replaced_on_windows() {
        let fixture = Fixture::new();
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        // ping.exe runs for as long as it's asked to, and whoami.exe is
        // another program to put in its place.
        let first = fixture.source("0.1.0", "unused", None);
        fs::copy(system.join("PING.EXE"), &first.binary).unwrap();
        fixture.pin(&first, false, true);
        let mut running = std::process::Command::new(fixture.bin().join(BINARY))
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(500));
        assert!(fs::remove_file(fixture.bin().join(BINARY)).is_err());

        let second = fixture.source("0.2.0", "unused", None);
        fs::copy(system.join("whoami.exe"), &second.binary).unwrap();
        let replaced = fixture.pin(&second, false, true);
        assert_eq!(replaced.change, Some(Change::Updated));
        let pinned = fs::read(fixture.bin().join(BINARY)).unwrap();
        assert_eq!(pinned, fs::read(&second.binary).unwrap());
        assert_eq!(fixture.record().thencee.sha256, files::digest(&pinned));
        // The old copy waits aside while it runs.
        let aside = |fixture: &Fixture| {
            fixture
                .names()
                .iter()
                .filter(|name| name.ends_with(".old"))
                .count()
        };
        assert_eq!(aside(&fixture), 1);
        let output = std::process::Command::new(fixture.bin().join(BINARY))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");

        running.kill().unwrap();
        running.wait().unwrap();
        fixture.pin(&fixture.source("0.3.0", "three", None), false, true);
        assert_eq!(aside(&fixture), 0);
    }
}
