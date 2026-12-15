//! Writes planned units into a checkout without losing local work, and keeps
//! the record of what the last pull wrote in the checkout's own Git folder.
//!
//! A unit is written when it is missing, or when it still matches what the
//! last pull wrote. Otherwise the local copy is kept and the incoming version
//! is staged beside it: when someone changed it since the last pull, when
//! thencee has no record of writing it, when Git tracks it, or when it needs
//! review.
//!
//! A file is thencee's only once thencee wrote it, whatever it holds: one
//! that already has the team's version, such as a file you shared, stays
//! yours. Files of an item that this pull leaves out stay; only an upstream
//! deletion, or a move to another destination, removes them, and only when
//! nobody changed them.
//!
//! A pull decides what it writes before it writes anything (`decide`), and
//! saves that in its record as pending, so a pull that stops before it saves
//! its record again still knows which files it wrote (`load`).

use crate::error::{Error, Result};
use crate::exclude::Lock;
use crate::files::{self, digest};
use crate::git;
use crate::layout::{Target, Unit, INCOMING_SKILLS};
use crate::paths::{self, display};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs, io,
    path::{Path, PathBuf},
};

/// What the last pull wrote, by path relative to the checkout.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub root: String,
    /// The ID in the checkout's `CHECKOUT_ID` file.
    #[serde(default)]
    pub checkout: Option<String>,
    pub project_id: String,
    #[serde(default)]
    pub source_id: Option<String>,
    pub pulled_at: String,
    /// The files thencee wrote, with the hash it wrote.
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    /// The incoming versions it staged, with their hashes.
    #[serde(default)]
    pub staged: BTreeMap<String, String>,
    /// The shared item behind each file in `staged`: its path and the item's
    /// resource ID.
    #[serde(default)]
    pub staged_items: BTreeMap<String, String>,
    /// The shared item behind each file or skill folder in `files`, and
    /// behind each staged copy you took, which stays yours: its path and the
    /// item's resource ID.
    #[serde(default)]
    pub items: BTreeMap<String, String>,
    /// The files and skill folders that already had the team version, but
    /// that thencee has no record of writing. The summary names each once,
    /// at the pull that finds it.
    #[serde(default)]
    pub yours: BTreeSet<String>,
    /// What a pull was about to write when it saved this record, before it
    /// wrote anything. A pull that saved its record again since has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<Pending>,
    /// Whether the pull couldn't give the checkout an ID, as when its
    /// `CHECKOUT_ID` file holds none. The summary says so once.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unmarked: bool,
    /// The project of each item in `items` and `staged_items`, by resource
    /// ID, that another project's pull put there than `project_id`'s. A pull
    /// leaves another project's items as they are, as the app keeps the items
    /// it showed an assistant for each project.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub projects: BTreeMap<String, String>,
}

fn is_false(value: &bool) -> bool {
    !value
}

/// What a pull is about to write, by path relative to the checkout.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    /// The files it writes, with their hashes.
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    /// The incoming versions it stages, with their hashes.
    #[serde(default)]
    pub staged: BTreeMap<String, String>,
    /// The shared item behind each file or skill folder it writes.
    #[serde(default)]
    pub items: BTreeMap<String, String>,
    /// The shared item behind each file in `staged`.
    #[serde(default)]
    pub staged_items: BTreeMap<String, String>,
    /// The files in `staged` that it writes only if you change the file it
    /// writes in their place while it runs.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub instead: BTreeSet<String>,
    /// The places that hold the copy the last pull staged there, which you
    /// took, where it stages a newer version: their items, which they stay.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub taken: BTreeMap<String, String>,
}

impl State {
    /// The project whose pull put the item `id` here.
    pub fn project_of(&self, id: &str) -> &str {
        self.projects.get(id).unwrap_or(&self.project_id)
    }

    fn belongs_to_other_project(&self, id: &str) -> bool {
        self.project_of(id) != self.project_id
    }

    fn other_project_at(&self, path: &str) -> bool {
        self.items
            .get(path)
            .is_some_and(|id| self.belongs_to_other_project(id))
    }

    fn other_project_staged_at(&self, path: &str) -> bool {
        let prefix = format!("{path}/");
        self.staged_items.iter().any(|(file, id)| {
            (file == path || file.starts_with(&prefix)) && self.belongs_to_other_project(id)
        })
    }

    /// The record as a pull for `project` starts from: each item in it keeps
    /// the project it came from.
    pub fn for_project(mut self, project: &str) -> State {
        if self.project_id != project {
            let before = std::mem::replace(&mut self.project_id, project.to_owned());
            for id in self.items.values().chain(self.staged_items.values()) {
                self.projects
                    .entry(id.clone())
                    .or_insert_with(|| before.clone());
            }
            self.projects.retain(|_, from| from != project);
        }
        self
    }

    /// The record once the pull that saved it made its pending writes, as
    /// far as `found` says what a file holds: one that holds the hash the
    /// pull was writing is thencee's. Any other file stays as the record had
    /// it: one you deleted, or one that holds anything else, whoever wrote
    /// it, is never taken as thencee's. Where one is there, though, its place
    /// is the item, as `share` counts it, also when you changed it, as a file
    /// a pull wrote stays the item once you change it. A staged copy counts
    /// whole, a skill's being a folder: one that holds what the pull was
    /// staging takes the place of the one the record had, and so does one
    /// that is gone, as one you took or deleted, which `share` goes by, but
    /// for one the pull would write only if you changed a file meanwhile.
    pub fn settled(mut self, found: impl Fn(&str, &str) -> Found) -> State {
        let Some(pending) = self.pending.take() else {
            return self;
        };
        let (mut written, mut there) = (BTreeSet::new(), BTreeSet::new());
        for (path, hash) in pending.files {
            match found(&path, &hash) {
                Found::Same => {
                    written.insert(path.clone());
                    self.files.insert(path, hash);
                }
                Found::Different => {
                    there.insert(path);
                }
                Found::Missing => {}
            }
        }
        for (path, id) in pending.items {
            let prefix = format!("{path}/");
            let under = |file: &String| *file == path || file.starts_with(&prefix);
            if written.iter().any(under) {
                self.items.insert(path, id);
            } else if there.iter().any(under) {
                self.items.entry(path).or_insert(id);
            }
        }
        self.items.extend(pending.taken);
        let mut copies: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        for (path, hash) in pending.staged {
            copies
                .entry(shown_staged(&path))
                .or_default()
                .push((path, hash));
        }
        for (copy, files) in copies {
            let found: Vec<Found> = files.iter().map(|(path, hash)| found(path, hash)).collect();
            let made = found.iter().all(|found| *found == Found::Same);
            let gone = found.iter().all(|found| *found == Found::Missing)
                && !files.iter().any(|(path, _)| pending.instead.contains(path));
            if !made && !gone {
                continue;
            }
            let within =
                |path: &String| *path == copy || copy.ends_with('/') && path.starts_with(&copy);
            self.staged.retain(|path, _| !within(path));
            self.staged_items.retain(|path, _| !within(path));
            for (path, hash) in files {
                if let Some(id) = pending.staged_items.get(&path) {
                    self.staged_items.insert(path.clone(), id.clone());
                }
                self.staged.insert(path, hash);
            }
        }
        self
    }
}

/// The folder that holds the record of the last pull in the checkout at
/// `root`: in the checkout's own Git folder, `.git/thencee/` in a main
/// checkout and `.git/worktrees/<name>/thencee/` in a linked worktree. So the
/// record moves with the checkout, through `git worktree move`, a move by
/// hand and `git worktree repair`, or a renamed folder, whatever home folder
/// thencee runs with, and Git removes it with the worktree.
pub fn record_folder(root: &Path) -> Result<PathBuf> {
    let folder = git::git_dir(root).ok_or("Can't find this checkout's Git folder")?;
    Ok(folder.join("thencee"))
}

fn record(root: &Path) -> Result<PathBuf> {
    Ok(record_folder(root)?.join("state.json"))
}

/// The file that holds a checkout's ID, which its record names too, so the
/// record stays the checkout's when the checkout moves. It is in thencee's
/// own folder, which Git never sees.
pub const CHECKOUT_ID: &str = ".thencee/checkout-id";

/// The ID of the checkout at `root`, if it has one. As `mark` never writes
/// it through a link, it is never read through one: a `.thencee` folder or
/// ID file that is a link may be another checkout's.
pub fn checkout_id(root: &Path) -> Option<String> {
    let path = root.join(CHECKOUT_ID);
    files::check_existing_directory(root, path.parent()?).ok()?;
    if !fs::symlink_metadata(&path).ok()?.is_file() {
        return None;
    }
    let text = fs::read_to_string(&path).ok()?;
    let id = uuid::Uuid::parse_str(text.trim()).ok()?;
    Some(id.to_string())
}

/// Gives the checkout at `root`, which has no ID, the ID `id`, as `open`
/// saves a handoff: never through a link, and never in place of anything,
/// such as a file that holds no ID. `false` says something was there.
pub fn mark(root: &Path, id: &str) -> Result<bool> {
    let path = root.join(CHECKOUT_ID);
    files::safe_directory(root, path.parent().ok_or("Missing parent folder")?)?;
    files::create_own(root, &path, format!("{id}\n").as_bytes())
}

/// Holds the checkout at `root` for one pull, so a second one there waits
/// for it: an OS lock on a file beside the record. `None` where the file
/// system can't lock files.
pub struct CheckoutLock {
    _binding: Option<Lock>,
    _primary: Lock,
    _companion: Option<Lock>,
}

pub fn hold(root: &Path) -> Result<Option<CheckoutLock>> {
    hold_record(root, hold_binding(root)?)
}

fn hold_record(root: &Path, binding: Option<Lock>) -> Result<Option<CheckoutLock>> {
    let Some(primary) = hold_primary(root)? else {
        return Ok(None);
    };
    Ok(Some(CheckoutLock {
        _binding: binding,
        _primary: primary,
        _companion: Some(hold_companion(root)?),
    }))
}

pub struct LinkLock {
    _binding: Option<Lock>,
    pub has_record_lock: bool,
    _record: Option<CheckoutLock>,
}

/// Serialize the link change with a first pull or engine launch without
/// allocating a pull record for an untouched checkout.
pub fn hold_for_link(root: &Path) -> Result<LinkLock> {
    let binding = hold_binding(root)?;
    let record = if record_folder(root)?.exists() {
        hold_record(root, None)?
    } else {
        None
    };
    Ok(LinkLock {
        _binding: binding,
        has_record_lock: record.is_some(),
        _record: record,
    })
}

/// Keep the primary lock in the CLI while the child owns the companion lock.
pub fn hold_for_engine(root: &Path) -> Result<CheckoutLock> {
    let binding =
        hold_binding(root)?.ok_or("The standalone engine needs a checkout with file locking.")?;
    let primary =
        hold_primary(root)?.ok_or("The standalone engine needs a checkout with file locking.")?;
    // An earlier child can survive a stopped launcher. Wait for its actual
    // native lifetime before starting a fresh claim.
    drop(hold_companion(root)?);
    Ok(CheckoutLock {
        _binding: Some(binding),
        _primary: primary,
        _companion: None,
    })
}

fn hold_binding(root: &Path) -> Result<Option<Lock>> {
    let git = git::git_dir(root).ok_or("Can't find this checkout's Git folder")?;
    let path = git.join("thencee-link.lock");
    if fs::symlink_metadata(&path).is_ok_and(|metadata| !metadata.is_file()) {
        return Err("The thencee link lock must be a local file.".into());
    }
    Lock::on(
        &path,
        crate::exclude::WAIT,
        git::shared_with_group(root),
        "Another thencee checkout operation is still running",
    )
}

fn hold_companion(root: &Path) -> Result<Lock> {
    Lock::on(
        &record_folder(root)?.join("engine-process.lock"),
        crate::exclude::WAIT,
        git::shared_with_group(root),
        "The standalone engine is still running in this checkout",
    )?
    .ok_or_else(|| {
        Error::failed("The checkout operation needs a file system that supports locking.")
    })
}

fn hold_primary(root: &Path) -> Result<Option<Lock>> {
    let folder = record_folder(root)?;
    fs::create_dir_all(&folder)
        .map_err(|error| Error::failed(format!("Can't create {}: {error}", display(&folder))))?;
    let busy = "Another thencee pull is running in this checkout, so this one changed nothing. Pull again once it is done.";
    Lock::on(
        &folder.join("pull.lock"),
        crate::exclude::WAIT,
        git::shared_with_group(root),
        busy,
    )
    .map_err(|error| {
        if error.message == busy {
            return error;
        }
        Error::failed(format!(
            "{}. A pull holds that lock while it changes the checkout, so this one changed nothing.",
            error.message.trim_end_matches('.')
        ))
    })
}

/// Readies thencee's own folder in the checkout at `root` for a pull, which
/// writes every file through it (`files::TEMP`). One that is a link or a
/// file stops the pull before it changes anything, and what a pull that
/// stopped on the way left in `files::TEMP` goes.
pub fn ready_own_folder(root: &Path) -> Result<()> {
    let own = root.join(".thencee");
    if fs::symlink_metadata(&own).is_err() {
        return Ok(());
    }
    files::check_existing_directory(root, &own).map_err(|error| {
        Error::failed(format!(
            "{}. A pull writes every file through that folder, so this one changed nothing: move it aside, then pull again.",
            error.message.trim_end_matches('.')
        ))
    })?;
    let temp = root.join(files::TEMP);
    let removed = match fs::symlink_metadata(&temp) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(&temp),
        Ok(_) => fs::remove_file(&temp),
        Err(_) => Ok(()),
    };
    removed.map_err(|error| {
        Error::failed(format!(
            "Can't empty {}: {error}. A pull writes every file through it, so this one changed nothing.",
            display(&temp)
        ))
    })
}

/// The record of the last pull in the checkout at `root`, if there is one
/// and it is this checkout's: one that names its folder, or its ID, which
/// moves with it. A `.git` folder copied under another work tree brings the
/// record of the checkout it came from, which says nothing about the files
/// here. A pull that stopped before it saved its record again left what it
/// was about to write, so each of those files that holds what it was
/// writing is thencee's.
pub fn load(root: &Path) -> Result<Option<State>> {
    let Some(state) = paths::read_json::<State>(&record(root)?)? else {
        return Ok(None);
    };
    let own = state.root == root.to_string_lossy()
        || state.checkout.is_some() && state.checkout == checkout_id(root);
    Ok(own
        .then(|| state.settled(|path, hash| compare(root, path, hash).unwrap_or(Found::Different))))
}

/// Keeps the record of the pull just made in the checkout at `root`. Pulls
/// in other worktrees read it, also those of other users in a repository
/// shared with a group, so it is not private.
pub fn save(root: &Path, state: &State) -> Result<()> {
    let path = record(root)?;
    let folder = path.parent().ok_or("Missing parent folder")?;
    fs::create_dir_all(folder)
        .map_err(|error| Error::failed(format!("Can't create {}: {error}", display(folder))))?;
    let mut bytes = serde_json::to_vec_pretty(state).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    files::atomic(&path, &bytes)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// Changed locally since the last pull.
    Changed,
    /// Already there, and thencee has no record of writing it.
    Unrecorded,
    /// Tracked by Git.
    Tracked,
    /// The project reviews instruction changes first.
    Review,
    /// Another project supplied the existing copy.
    OtherProject,
}

impl Reason {
    pub fn key(self) -> &'static str {
        match self {
            Reason::Changed => "changed",
            Reason::Unrecorded => "unrecorded",
            Reason::Tracked => "tracked",
            Reason::Review => "review",
            Reason::OtherProject => "other_project",
        }
    }

    pub fn describe(self) -> &'static str {
        match self {
            Reason::Changed => "changed since the last pull",
            Reason::Unrecorded => "already there, and thencee has no record of writing it",
            Reason::Tracked => "tracked by Git",
            Reason::Review => "the project reviews instruction changes first",
            Reason::OtherProject => "pulled from another project",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Added,
    Updated,
    Unchanged,
    Staged(Staging),
    Failed(String),
}

/// An incoming version waiting at `Unit::incoming`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Staging {
    pub reason: Reason,
    /// Whether it waits beside a local copy, rather than where the file goes.
    pub beside: bool,
    /// Whether this same version was there before this pull: as an earlier
    /// pull staged it, or in a copy of yours.
    pub again: bool,
    /// Whether it is in a copy of yours, which stays as it is: one you made,
    /// or that Git tracks, that already has the team's text.
    pub yours: bool,
}

impl Staging {
    /// For `reason`, beside a local copy or not, before staging finds what
    /// is there.
    fn new(reason: Reason, beside: bool) -> Self {
        Staging {
            reason,
            beside,
            again: false,
            yours: false,
        }
    }
}

pub struct Report {
    pub state: State,
    /// One outcome per unit, in unit order.
    pub outcomes: Vec<Outcome>,
    /// Files removed because their item was deleted upstream or moved.
    pub removed: Vec<String>,
    /// Items deleted upstream or moved whose old files stay. Those kept
    /// because you added files to them are yours from then on.
    pub kept: Vec<Kept>,
    /// Files and skill folders of items this pull left out. They stay, and
    /// stay recorded, as the app keeps files when access is hidden.
    pub absent: Vec<String>,
    /// Files and skill folders that already have the team version, but that
    /// thencee has no record of writing and Git doesn't track, folders
    /// ending in `/`. They stay yours. Those in thencee's own folder, which
    /// stays hidden whatever it holds, aren't among them.
    pub yours: Vec<String>,
    /// Those of `yours` that the last pull named already.
    pub yours_before: BTreeSet<String>,
}

/// The old files of a deleted or moved item, kept together because one of
/// them changed or is tracked by Git.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    /// The files and skill folders, folders ending in `/`.
    pub paths: Vec<String>,
    /// The file that kept them.
    pub file: String,
    pub reason: Reason,
}

#[derive(PartialEq, Eq)]
enum Local {
    Missing,
    Files(BTreeMap<String, String>),
}

/// What a pull does with each unit, decided before it writes anything.
pub struct Decisions {
    /// One per unit, in unit order, with what the last pull wrote for it.
    steps: Vec<(Step, BTreeMap<String, String>)>,
    /// What the steps write.
    pub pending: Pending,
}

/// What a pull does with one unit.
enum Step {
    /// Writes the unit, with this outcome, over the files of the version
    /// there now.
    Write(Outcome, BTreeMap<String, String>),
    /// Writes the incoming version where `Unit::incoming` says.
    Stage(Staging, Local),
    /// Writes nothing.
    Leave(Outcome),
}

/// Decides what a pull does with `units` in `root`, and what that writes,
/// before it writes anything. `content` maps a hash to its verified bytes,
/// and `tracked` lists the paths Git tracks, relative to the checkout.
pub fn decide(
    root: &Path,
    units: &[Unit],
    content: &HashMap<String, Vec<u8>>,
    previous: &State,
    tracked: &BTreeSet<String>,
) -> Decisions {
    // The items whose skill folder another item now takes and you added a
    // file to. That folder is yours, as a deleted skill's is: the item
    // planned there is staged beside it, and nothing in it is recorded.
    let taken: BTreeSet<&str> = units
        .iter()
        .filter_map(|unit| {
            let before = previous.items.get(&unit.path)?;
            (unit.resource_id.as_ref() != Some(before)).then_some(before.as_str())
        })
        .collect();
    let yours: BTreeSet<&str> = previous
        .items
        .iter()
        .filter(|(path, id)| {
            taken.contains(id.as_str())
                && shown(&previous.files, path).ends_with('/')
                && matches!(
                    added(root, path, &recorded(&previous.files, path)),
                    Some((_, Reason::Unrecorded))
                )
        })
        .map(|(_, id)| id.as_str())
        .collect();
    let mut steps = Vec::new();
    let mut pending = Pending::default();
    // Where a unit it writes would be staged instead, if you change it while
    // the pull runs.
    let mut instead = Pending::default();
    for unit in units {
        let recorded = match previous.items.get(&unit.path) {
            Some(id) if yours.contains(id.as_str()) => BTreeMap::new(),
            _ => recorded(&previous.files, &unit.path),
        };
        let step = decide_unit(
            root,
            unit,
            content,
            &recorded,
            tracked,
            previous,
            &pending.staged,
        )
        .unwrap_or_else(|error| Step::Leave(Outcome::Failed(error.message)));
        // A staged copy you took stays the item where a newer version goes
        // beside it, as `apply` records it, also in a skill's other folder,
        // whose copy the first one stages.
        if let (Step::Stage(staging, _) | Step::Leave(Outcome::Staged(staging)), Some(id)) =
            (&step, &unit.resource_id)
        {
            if staging.beside
                && !previous.other_project_at(&unit.path)
                && holds_staged(root, unit, previous)
            {
                pending.taken.insert(unit.path.clone(), id.clone());
            }
        }
        let staged = match &step {
            Step::Write(_, current) => {
                pending.files.extend(
                    unit.files
                        .iter()
                        .filter(|file| current.get(&file.path) != Some(&file.hash))
                        .map(|file| (file.path.clone(), file.hash.clone())),
                );
                if let Some(id) = &unit.resource_id {
                    pending.items.insert(unit.path.clone(), id.clone());
                }
                // Only where staging would write it: a copy of yours there
                // stays as it is, so it never becomes thencee's.
                let writes = matches!(
                    stage(root, unit, previous, &pending.staged, tracked),
                    Ok(Staged::Write(_) | Staged::Already)
                );
                writes.then_some(&mut instead)
            }
            Step::Stage(..) => Some(&mut pending),
            Step::Leave(_) => None,
        };
        if let Some(staged) = staged {
            let incoming = targets(&unit.incoming_files());
            if let Some(id) = &unit.resource_id {
                staged
                    .staged_items
                    .extend(incoming.keys().map(|path| (path.clone(), id.clone())));
            }
            staged.staged.extend(incoming);
        }
        steps.push((step, recorded));
    }
    // Only now: `stage` takes what `pending` stages for what this pull
    // stages already.
    for (path, hash) in instead.staged {
        if !pending.staged.contains_key(&path) {
            pending.instead.insert(path.clone());
        }
        pending.staged.entry(path).or_insert(hash);
    }
    for (path, id) in instead.staged_items {
        pending.staged_items.entry(path).or_insert(id);
    }
    Decisions { steps, pending }
}

/// Carries out `decisions` for `units` in `root`. `content` maps a hash to
/// its verified bytes, `tracked` lists the paths Git tracks, relative to the
/// checkout, and `deleted` holds the resource IDs of items deleted upstream.
pub fn apply(
    root: &Path,
    units: &[Unit],
    content: &HashMap<String, Vec<u8>>,
    previous: &State,
    decisions: Decisions,
    tracked: &BTreeSet<String>,
    deleted: &BTreeSet<String>,
) -> Result<Report> {
    let mut files = BTreeMap::new();
    let mut staged = BTreeMap::new();
    let mut staged_items = BTreeMap::new();
    let mut items = BTreeMap::new();
    let mut outcomes = Vec::new();
    let mut identical = BTreeSet::new();
    let Decisions { steps, pending } = decisions;
    for (unit, (step, recorded)) in units.iter().zip(steps) {
        let incoming = unit.incoming();
        let other_project = previous.other_project_at(&unit.path);
        // Whether the pull set out to write the unit's files, or its staged
        // copy: a write that fails part way leaves some of them written.
        let (mut wrote_files, mut wrote_staged) = (false, false);
        let outcome = match step {
            Step::Write(outcome, current) => {
                wrote_files = true;
                match write(root, unit, content, &current) {
                    Ok(true) => Ok(outcome),
                    // You changed it while the pull ran, so the incoming
                    // version goes beside it, or where it was, if you
                    // deleted it.
                    Ok(false) => {
                        wrote_staged = true;
                        let reason = match recorded.is_empty() {
                            true => Reason::Unrecorded,
                            false => Reason::Changed,
                        };
                        let beside =
                            !matches!(local(root, &unit.path, unit.folder), Ok(Local::Missing));
                        let staging = Staging::new(reason, beside);
                        let now = (&staged, &pending.staged);
                        stage_now(root, unit, content, staging, tracked, previous, now)
                    }
                    Err(error) => Err(error),
                }
            }
            Step::Stage(staging, _) => {
                wrote_staged = true;
                let now = (&staged, &pending.staged);
                stage_now(root, unit, content, staging, tracked, previous, now)
            }
            Step::Leave(outcome) => Ok(outcome),
        }
        .unwrap_or_else(|error| Outcome::Failed(error.message));
        // Each file that holds what the pull was writing is thencee's, as
        // when a pull that stopped on the way settles its record. It removes
        // only the files the new version no longer has.
        let recorded = match &outcome {
            Outcome::Added | Outcome::Updated => recorded,
            _ if wrote_files => {
                let planned = targets(&unit.files);
                partly(root, recorded, &planned, |path| !planned.contains_key(path))
            }
            _ => recorded,
        };
        let written = match &outcome {
            Outcome::Added | Outcome::Updated => targets(&unit.files),
            Outcome::Unchanged if other_project => recorded,
            // A file that already matched is thencee's only if thencee wrote
            // it: the last pull did, or it was thencee's, a pull staged this
            // version beside your changes, and you took it. The staged version
            // of a file thencee never wrote stays yours once you take it.
            Outcome::Unchanged if !recorded.is_empty() && took_staged(unit, previous) => {
                targets(&unit.files)
            }
            Outcome::Unchanged => unit
                .files
                .iter()
                .filter(|file| recorded.get(&file.path) == Some(&file.hash))
                .map(|file| (file.path.clone(), file.hash.clone()))
                .collect(),
            Outcome::Staged(staging) if staging.yours => recorded,
            Outcome::Staged(_) => {
                let incoming = targets(&unit.incoming_files());
                if let Some(id) = &unit.resource_id {
                    staged_items.extend(incoming.keys().map(|path| (path.clone(), id.clone())));
                }
                staged.extend(incoming);
                recorded
            }
            // What the last pull wrote and staged stays as it recorded it,
            // so a staged copy with your edits stays one, whole, but for
            // what this pull wrote before it failed.
            Outcome::Failed(_) => {
                let mut before = self::recorded(&previous.staged, &incoming);
                if wrote_staged && !previous.other_project_staged_at(&incoming) {
                    // It removes a staged copy before it writes it again.
                    before = partly(root, before, &targets(&unit.incoming_files()), |_| true);
                }
                for path in before.keys() {
                    let original = previous.staged_items.get(path);
                    let owner = original
                        .filter(|id| previous.belongs_to_other_project(id))
                        .or(unit.resource_id.as_ref());
                    if let Some(owner) = owner {
                        staged_items.insert(path.clone(), owner.clone());
                    }
                }
                staged.extend(before);
                recorded
            }
        };
        // A staged copy you took is still the item, as `share` counts it,
        // until a pull finds it gone: a governed project's instruction files
        // only ever arrive that way. It is one a pull recorded as the item,
        // or one that holds what the last pull staged, also when a newer
        // version waits beside it now.
        let id = unit.resource_id.as_ref();
        let before = previous.items.get(&unit.path);
        let took = || holds_staged(root, unit, previous);
        let taken = !other_project
            && match &outcome {
                Outcome::Unchanged => before == id || staged_before(unit, previous),
                Outcome::Staged(staging) => staging.beside && (before == id || took()),
                // A pull that fails the item leaves such a copy as it was.
                Outcome::Failed(_) => {
                    fs::symlink_metadata(root.join(&unit.path)).is_ok() && (before == id || took())
                }
                _ => false,
            };
        // Where only staging wrote, the place still holds the item that a
        // pull recorded there, also another than this one, such as another
        // project's.
        let holder = match &outcome {
            Outcome::Unchanged if other_project => before,
            Outcome::Staged(staging) if other_project && staging.beside => before,
            Outcome::Failed(_) if other_project && !wrote_files => {
                before.filter(|_| fs::symlink_metadata(root.join(&unit.path)).is_ok())
            }
            _ if taken => id,
            _ if written.is_empty() => None,
            Outcome::Staged(_) | Outcome::Failed(_) => before.or(id),
            _ => id,
        };
        if let Some(holder) = holder {
            items.insert(unit.path.clone(), holder.clone());
        }
        // A shared item's file or skill folder that already has the team
        // version, but that nothing here records, because thencee has no
        // record of writing it and you didn't take it from a staged copy,
        // such as one you shared, stays yours, and the summary says so. One
        // Git tracks is yours as plainly, so it isn't named, nor is one in
        // thencee's own folder, which Git never sees.
        if id.is_some()
            && outcome == Outcome::Unchanged
            && !items.contains_key(&unit.path)
            && !tracks(tracked, unit)
            && !unit.path.starts_with(crate::exclude::OWN)
        {
            identical.insert(if unit.folder {
                format!("{}/", unit.path)
            } else {
                unit.path.clone()
            });
        }
        // So is a copy of yours where the incoming version goes that already
        // has it, also one Git tracks.
        if matches!(outcome, Outcome::Staged(Staging { yours: true, .. }))
            && !incoming.starts_with(crate::exclude::OWN)
        {
            identical.insert(if unit.folder {
                format!("{incoming}/")
            } else {
                incoming
            });
        }
        files.extend(written);
        outcomes.push(outcome);
    }

    // What the last pull wrote that this one didn't write or keep again, and
    // that is still there: a file that is gone has nothing left to keep.
    let left = |path: &str| -> BTreeMap<String, String> {
        recorded(&previous.files, path)
            .into_iter()
            .filter(|(file, _)| {
                !files.contains_key(file)
                    && !staged.contains_key(file)
                    && fs::symlink_metadata(root.join(file)).is_ok()
            })
            .collect()
    };
    let mut planned: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    // Items with a place this pull didn't write.
    let mut unwritten = BTreeSet::new();
    for (unit, outcome) in units.iter().zip(&outcomes) {
        if let Some(id) = &unit.resource_id {
            planned.entry(id).or_default().insert(&unit.path);
            if matches!(outcome, Outcome::Staged(_) | Outcome::Failed(_)) {
                unwritten.insert(id.as_str());
            }
        }
    }
    let mut gone: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut absent = Vec::new();
    let mut carried = BTreeMap::new();
    for (path, id) in &previous.items {
        let destinations = planned.get(id.as_str());
        // Planned at the same place again: the unit's outcome decided.
        if destinations.is_some_and(|paths| paths.contains(path.as_str())) {
            continue;
        }
        let left = left(path);
        if left.is_empty() {
            // A staged copy you took, which records no file of thencee's, is
            // still the item, as `share` counts it, until a pull finds it
            // gone, also once this pull leaves the item out.
            if recorded(&previous.files, path).is_empty()
                && fs::symlink_metadata(root.join(path)).is_ok()
            {
                items.entry(path.clone()).or_insert_with(|| id.clone());
            }
            continue;
        }
        // An old copy that stays recorded below never takes a place this
        // pull recorded for another item, such as a new skill of the same
        // name.
        if deleted.contains(id) || destinations.is_some() && !unwritten.contains(id.as_str()) {
            gone.entry(id).or_default().push(path);
        } else if destinations.is_some() {
            // Moved, but not yet written at its new place: the old copy
            // stays, and stays recorded, until it is.
            items.entry(path.clone()).or_insert_with(|| id.clone());
            carried.extend(left);
        } else {
            absent.push(shown(&previous.files, path));
            items.entry(path.clone()).or_insert_with(|| id.clone());
            carried.extend(left);
        }
    }

    // A deleted or moved item goes as a whole, or stays as a whole when one
    // of its files changed or is tracked, as the app removes a skill folder.
    let mut removed = Vec::new();
    let mut kept = Vec::new();
    for (id, paths) in gone {
        let left: BTreeMap<String, String> = paths.iter().flat_map(|path| left(path)).collect();
        let mut present = Vec::new();
        let mut blocker = None;
        for (path, hash) in &left {
            let found = compare(root, path, hash)?;
            if tracked.contains(path) && found != Found::Missing {
                blocker = Some((path.clone(), Reason::Tracked));
            } else if found == Found::Different {
                blocker = Some((path.clone(), Reason::Changed));
            } else if found == Found::Same {
                present.push(path);
            }
            if blocker.is_some() {
                break;
            }
        }
        // The app compares a skill folder whole (`sync::live_hash`), so a
        // file you added to it keeps the folder too, also when another item,
        // such as a new skill of the same name, is planned there now.
        if blocker.is_none() {
            blocker = paths
                .iter()
                .filter(|path| shown(&previous.files, path).ends_with('/'))
                .find_map(|folder| added(root, folder, &left));
        }
        match blocker {
            Some((file, reason)) => {
                kept.push(Kept {
                    paths: paths
                        .iter()
                        .map(|path| shown(&previous.files, path))
                        .collect(),
                    file,
                    reason,
                });
                // It stays the item, as `share` counts it, while it is here.
                for path in paths {
                    items
                        .entry(path.to_owned())
                        .or_insert_with(|| id.to_owned());
                }
                // A folder you added files to is yours from now on, so its
                // files are no longer recorded: Git shows it and no pull
                // removes it.
                if reason != Reason::Unrecorded {
                    carried.extend(left);
                }
            }
            None => {
                for path in present {
                    remove(root, path)?;
                    removed.push(path.clone());
                }
            }
        }
    }
    files.extend(carried);

    for (path, hash) in &previous.staged {
        if staged.contains_key(path) {
            continue;
        }
        // A staged copy of an item this pull left out stays, as its files do.
        let left_out = previous
            .staged_items
            .get(path)
            .filter(|id| !planned.contains_key(id.as_str()) && !deleted.contains(id.as_str()));
        if let Some(id) = left_out {
            staged.insert(path.clone(), hash.clone());
            staged_items.insert(path.clone(), id.clone());
            let shown = shown_staged(path);
            if !absent.contains(&shown) {
                absent.push(shown);
            }
            continue;
        }
        if !files.contains_key(path)
            && !tracked.contains(path)
            && compare(root, path, hash)? == Found::Same
        {
            remove(root, path)?;
        }
    }
    // A copy you took of a deleted item's staged version stays the item, as
    // `share` counts it, while it is there, as one a pull recorded does.
    for (place, id) in taken(root, previous, |id| deleted.contains(id)) {
        items.entry(place).or_insert(id);
    }
    // The items that another project's pull put here keep their project.
    let projects = previous
        .projects
        .iter()
        .filter(|(id, _)| {
            items
                .values()
                .chain(staged_items.values())
                .any(|kept| kept == *id)
                && !planned.contains_key(id.as_str())
        })
        .map(|(id, project)| (id.clone(), project.clone()))
        .collect();
    Ok(Report {
        state: State {
            root: previous.root.clone(),
            checkout: previous.checkout.clone(),
            project_id: previous.project_id.clone(),
            source_id: previous.source_id.clone(),
            pulled_at: previous.pulled_at.clone(),
            files,
            staged,
            staged_items,
            items,
            yours: identical.clone(),
            pending: None,
            unmarked: previous.unmarked,
            projects,
        },
        outcomes,
        removed,
        kept,
        absent,
        yours: identical.into_iter().collect(),
        yours_before: previous.yours.clone(),
    })
}

fn targets(files: &[Target]) -> BTreeMap<String, String> {
    files
        .iter()
        .map(|file| (file.path.clone(), file.hash.clone()))
        .collect()
}

/// Whether the last pull staged exactly this version.
fn staged_before(unit: &Unit, previous: &State) -> bool {
    !previous.other_project_staged_at(&unit.incoming())
        && unit
            .files
            .iter()
            .zip(unit.incoming_files())
            .all(|(file, incoming)| previous.staged.get(&incoming.path) == Some(&file.hash))
}

/// The places that hold every file of a staged copy that `state` records,
/// of the items that `of` picks, with their item: where you took the copy,
/// `X` for `X.incoming`, or a skill folder of its name for a skill's copy.
pub fn taken(root: &Path, state: &State, of: impl Fn(&str) -> bool) -> BTreeMap<String, String> {
    let mut copies: BTreeMap<(String, &str), Vec<(String, &str)>> = BTreeMap::new();
    for (path, id) in &state.staged_items {
        let Some(hash) = state.staged.get(path).filter(|_| of(id)) else {
            continue;
        };
        for (place, file) in crate::layout::taken_places(path) {
            copies.entry((place, id)).or_default().push((file, hash));
        }
    }
    copies
        .into_iter()
        .filter(|(_, files)| {
            files.iter().all(|(file, hash)| {
                files::safe_relative(file).is_ok()
                    && matches!(compare(root, file, hash), Ok(Found::Same))
            })
        })
        .map(|((place, id), _)| (place, id.to_owned()))
        .collect()
}

/// Whether the unit's place holds every file that the last pull staged for
/// it, as `staged` says: a staged copy you took, whatever version the unit
/// has now.
fn holds_staged(root: &Path, unit: &Unit, previous: &State) -> bool {
    let incoming = unit.incoming();
    let copy = recorded(&previous.staged, &incoming);
    !previous.other_project_staged_at(&incoming)
        && !copy.is_empty()
        && copy.iter().all(|(path, hash)| {
            let place = format!("{}{}", unit.path, &path[incoming.len()..]);
            matches!(compare(root, &place, hash), Ok(Found::Same))
        })
}

/// Whether a local copy that matches this version is the staged copy,
/// taken. A reviewed unit is never thencee's.
fn took_staged(unit: &Unit, previous: &State) -> bool {
    !unit.review && staged_before(unit, previous)
}

/// Whether Git tracks the unit's file, or a file in its folder.
fn tracks(tracked: &BTreeSet<String>, unit: &Unit) -> bool {
    tracked_at(tracked, &unit.path, unit.folder)
}

/// Whether Git tracks `path`, or, for a folder, a file in it.
fn tracked_at(tracked: &BTreeSet<String>, path: &str, folder: bool) -> bool {
    let prefix = format!("{path}/");
    tracked
        .iter()
        .any(|file| file == path || (folder && file.starts_with(&prefix)))
}

/// The recorded files at `path`: the file itself, or the files in the folder.
/// An earlier thencee wrote and recorded the operating-system metadata that
/// an older app shared with a skill. It is no part of the skill, so it is no
/// recorded file of it, and the next record leaves it out.
fn recorded(previous: &BTreeMap<String, String>, path: &str) -> BTreeMap<String, String> {
    let prefix = format!("{path}/");
    previous
        .iter()
        .filter(|(file, _)| {
            *file == path
                || file
                    .strip_prefix(&prefix)
                    .is_some_and(|relative| !files::is_os_metadata(relative))
        })
        .map(|(file, hash)| (file.clone(), hash.clone()))
        .collect()
}

/// A file in a folder thencee wrote that isn't one of its `recorded` files,
/// or the folder itself when it can't be read whole.
fn added(
    root: &Path,
    folder: &str,
    recorded: &BTreeMap<String, String>,
) -> Option<(String, Reason)> {
    match local(root, folder, true) {
        Ok(Local::Files(current)) => current
            .into_keys()
            .find(|file| !recorded.contains_key(file))
            .map(|file| (file, Reason::Unrecorded)),
        Ok(Local::Missing) => None,
        Err(_) => Some((format!("{folder}/"), Reason::Changed)),
    }
}

/// A staged path as the summary shows it: a skill's staged copy as its folder.
fn shown_staged(path: &str) -> String {
    match path
        .strip_prefix(&format!("{INCOMING_SKILLS}/"))
        .and_then(|rest| rest.split_once('/'))
    {
        Some((name, _)) => format!("{INCOMING_SKILLS}/{name}/"),
        None => path.to_owned(),
    }
}

/// A recorded path as the summary shows it: folders end in `/`.
fn shown(files: &BTreeMap<String, String>, path: &str) -> String {
    let prefix = format!("{path}/");
    if files.keys().any(|file| file.starts_with(&prefix)) {
        prefix
    } else {
        path.to_owned()
    }
}

/// Decides what to do with one unit. `before` is what the last pull staged,
/// and `now` what this one stages so far.
fn decide_unit(
    root: &Path,
    unit: &Unit,
    content: &HashMap<String, Vec<u8>>,
    recorded: &BTreeMap<String, String>,
    tracked: &BTreeSet<String>,
    previous: &State,
    now: &BTreeMap<String, String>,
) -> Result<Step> {
    let staged = |reason, beside| {
        staging(
            root,
            unit,
            content,
            Staging::new(reason, beside),
            tracked,
            previous,
            now,
        )
    };
    let Local::Files(current) = local(root, &unit.path, unit.folder)? else {
        if unit.review {
            return staged(Reason::Review, false);
        }
        // Git still has a file you deleted without `git rm`, though nothing
        // is left here to stage it beside.
        if tracks(tracked, unit) {
            return staged(Reason::Tracked, false);
        }
        available(unit, content)?;
        return Ok(Step::Write(Outcome::Added, BTreeMap::new()));
    };
    if current == targets(&unit.files) {
        return Ok(Step::Leave(Outcome::Unchanged));
    }
    let reason = if previous.other_project_at(&unit.path) {
        Some(Reason::OtherProject)
    } else if unit.review {
        Some(Reason::Review)
    } else if tracks(tracked, unit) {
        Some(Reason::Tracked)
    } else if recorded.is_empty() {
        Some(Reason::Unrecorded)
    } else if current != *recorded {
        Some(Reason::Changed)
    } else {
        None
    };
    if let Some(reason) = reason {
        return staged(reason, true);
    }
    available(unit, content)?;
    Ok(Step::Write(Outcome::Updated, current))
}

/// Whether every file of the unit has its bytes, so a missing one writes
/// nothing.
fn available(unit: &Unit, content: &HashMap<String, Vec<u8>>) -> Result<()> {
    unit.files
        .iter()
        .try_for_each(|file| bytes(content, file).map(|_| ()))
}

/// What staging the unit's incoming version comes to, as `staging` says
/// why and where, after `stage` looks at what is there: `before` is what
/// the last pull staged, and `now` what this one stages so far.
fn staging(
    root: &Path,
    unit: &Unit,
    content: &HashMap<String, Vec<u8>>,
    staging: Staging,
    tracked: &BTreeSet<String>,
    previous: &State,
    now: &BTreeMap<String, String>,
) -> Result<Step> {
    let with = |again, yours| Staging {
        again,
        yours,
        ..staging
    };
    Ok(match stage(root, unit, previous, now, tracked)? {
        Staged::Write(found) => {
            available(unit, content)?;
            Step::Stage(with(false, false), found)
        }
        Staged::Already => Step::Leave(Outcome::Staged(with(staged_before(unit, previous), false))),
        Staged::Yours => Step::Leave(Outcome::Staged(with(true, true))),
        // Nothing new since the last pull: your edits to its copy stay.
        Staged::Kept(_) if staged_before(unit, previous) => {
            Step::Leave(Outcome::Staged(with(true, false)))
        }
        Staged::Kept(why) => Step::Leave(Outcome::Failed(not_staged(unit, why))),
    })
}

/// Stages the unit's incoming version as `staging` says, after `stage`
/// looks again at what is there just before, as you may change it while
/// the pull runs. `now` is what this pull staged so far, and what its
/// record names as staged, which it saved before it wrote anything.
fn stage_now(
    root: &Path,
    unit: &Unit,
    content: &HashMap<String, Vec<u8>>,
    staging: Staging,
    tracked: &BTreeSet<String>,
    previous: &State,
    (now, named): (&BTreeMap<String, String>, &BTreeMap<String, String>),
) -> Result<Outcome> {
    let step = self::staging(root, unit, content, staging, tracked, previous, now)?;
    match step {
        // Only a copy that the record names, so a pull killed after it
        // writes it leaves nothing that Git can commit. One it doesn't name
        // was in the way when the pull began, as a copy of yours.
        Step::Stage(..)
            if !unit
                .incoming_files()
                .iter()
                .all(|file| named.get(&file.path) == Some(&file.hash)) =>
        {
            Ok(Outcome::Failed(format!(
                "{} changed while thencee pulled, and {} held a copy of yours when the pull began, so thencee didn't stage the new team version. Pull again.",
                unit.path,
                unit.incoming()
            )))
        }
        Step::Stage(staging, found) => Ok(match write_staged(root, unit, content, &found)? {
            true => Outcome::Staged(staging),
            // Changed while it was written, as you may meanwhile.
            false => Outcome::Failed(not_staged(
                unit,
                match recorded(&previous.staged, &unit.incoming()).is_empty() {
                    true => Reason::Unrecorded,
                    false => Reason::Changed,
                },
            )),
        }),
        // Staging never writes the unit itself.
        Step::Leave(outcome) | Step::Write(outcome, _) => Ok(outcome),
    }
}

/// What a write that failed part way, or found a change on the way, left
/// of `recorded`: each of the `planned` files that holds what the pull was
/// writing is thencee's, and one the pull `removed` that is gone counts for
/// nothing, as when a pull that stopped on the way settles its record
/// (`State::settled`). Any other stays as recorded, also one you deleted.
fn partly(
    root: &Path,
    recorded: BTreeMap<String, String>,
    planned: &BTreeMap<String, String>,
    removed: impl Fn(&str) -> bool,
) -> BTreeMap<String, String> {
    let found = |path: &str, hash: &str| compare(root, path, hash).unwrap_or(Found::Different);
    let mut files: BTreeMap<String, String> = recorded
        .into_iter()
        .filter(|(path, hash)| !removed(path) || found(path, hash) != Found::Missing)
        .collect();
    for (path, hash) in planned {
        if found(path, hash) == Found::Same {
            files.insert(path.clone(), hash.clone());
        }
    }
    files
}

/// The local copy of a file, or of a folder's files, at `relative`. A folder
/// with no files in it, such as one a pull made before it was killed, holds
/// nothing of yours, so it counts as missing.
fn local(root: &Path, relative: &str, folder: bool) -> Result<Local> {
    let path = root.join(relative);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Local::Missing),
        Err(error) => {
            return Err(Error::failed(format!(
                "Can't read {}: {error}",
                display(&path)
            )))
        }
    };
    let blocked = || {
        Error::failed(format!(
            "{relative} is a symlink or not a {}, so thencee left it alone",
            if folder { "folder" } else { "file" }
        ))
    };
    if metadata.file_type().is_symlink() {
        return Err(blocked());
    }
    if folder {
        if !metadata.is_dir() {
            return Err(blocked());
        }
        let hashes = files::folder_hashes(&path)?;
        if hashes.is_empty() {
            return Ok(Local::Missing);
        }
        return Ok(Local::Files(
            hashes
                .into_iter()
                .map(|(file, hash)| (format!("{relative}/{file}"), hash))
                .collect(),
        ));
    }
    if !metadata.is_file() {
        return Err(blocked());
    }
    let bytes = fs::read(&path)
        .map_err(|error| Error::failed(format!("Can't read {}: {error}", display(&path))))?;
    Ok(Local::Files(BTreeMap::from([(
        relative.to_owned(),
        digest(&bytes),
    )])))
}

fn bytes<'a>(content: &'a HashMap<String, Vec<u8>>, file: &Target) -> Result<&'a [u8]> {
    content
        .get(&file.hash)
        .map(Vec::as_slice)
        .ok_or_else(|| Error::failed(format!("Missing content for {}", file.path)))
}

/// Writes the unit. For a folder, files the last pull wrote that the new
/// version no longer has are removed; `current` holds exactly those, as the
/// pull found them. Each file it replaces or removes is read again just
/// before, as you may change it while the pull runs; for one it replaces,
/// once the new version is on disk. `false` says one changed, and stops
/// there.
fn write(
    root: &Path,
    unit: &Unit,
    content: &HashMap<String, Vec<u8>>,
    current: &BTreeMap<String, String>,
) -> Result<bool> {
    // Every file's bytes first, so a missing one changes nothing.
    let bytes = unit
        .files
        .iter()
        .map(|file| bytes(content, file))
        .collect::<Result<Vec<_>>>()?;
    let unchanged = |path: &str| -> Result<bool> {
        Ok(match local(root, path, false)? {
            Local::Missing => !current.contains_key(path),
            Local::Files(found) => found.get(path) == current.get(path),
        })
    };
    for (file, bytes) in unit.files.iter().zip(bytes) {
        if current.get(&file.path) != Some(&file.hash)
            && !files::write_file(
                root,
                &root.join(&file.path),
                bytes,
                file.executable,
                &|| unchanged(&file.path),
            )?
        {
            return Ok(false);
        }
    }
    for path in current.keys() {
        if !unit.files.iter().any(|file| file.path == *path) {
            if !unchanged(path)? {
                return Ok(false);
            }
            let path = root.join(path);
            files::check_existing_directory(root, path.parent().ok_or("Missing parent folder")?)?;
            fs::remove_file(&path).map_err(|error| {
                Error::failed(format!("Can't remove {}: {error}", display(&path)))
            })?;
            prune(root, &path);
        }
    }
    Ok(true)
}

/// What staging finds where `Unit::incoming` says.
enum Staged {
    /// Nothing, or a copy an earlier pull staged and nobody changed since:
    /// the incoming version goes there.
    Write(Local),
    /// The incoming version, as an earlier pull staged it, or as this one
    /// stages it for a skill's other copy.
    Already,
    /// The incoming version, in a copy of yours: one you made, or that Git
    /// tracks, so it stays as it is.
    Yours,
    /// A copy that is tracked by Git, isn't one thencee staged, or changed
    /// since it did, so it stays as it is.
    Kept(Reason),
}

/// What staging finds where `Unit::incoming` says. It replaces only a copy
/// that an earlier pull staged and nobody changed since, the same check that
/// decides whether a staged copy may be removed. `before` is what the last
/// pull staged, and `now` what this one stages so far: a skill's two copies
/// share one.
fn stage(
    root: &Path,
    unit: &Unit,
    previous: &State,
    now: &BTreeMap<String, String>,
    tracked: &BTreeSet<String>,
) -> Result<Staged> {
    let wanted = targets(&unit.incoming_files());
    let incoming_path = unit.incoming();
    if recorded(now, &incoming_path) == wanted {
        return Ok(Staged::Already);
    }
    let tracked = tracked_at(tracked, &incoming_path, true);
    let Local::Files(current) = local(root, &incoming_path, unit.folder)? else {
        // Git still tracks a copy deleted from the working tree.
        return Ok(if tracked {
            Staged::Kept(Reason::Tracked)
        } else {
            Staged::Write(Local::Missing)
        });
    };
    if previous.other_project_staged_at(&incoming_path) {
        return Ok(Staged::Kept(Reason::OtherProject));
    }
    let staged = recorded(&previous.staged, &incoming_path);
    // Only a copy that a pull staged is thencee's, even when it already
    // has the team's text: one you made yourself stays yours.
    if current == wanted && current == staged {
        return Ok(Staged::Already);
    }
    if current == wanted {
        return Ok(Staged::Yours);
    }
    if tracked {
        return Ok(Staged::Kept(Reason::Tracked));
    }
    if staged.is_empty() {
        return Ok(Staged::Kept(Reason::Unrecorded));
    }
    if current != staged {
        return Ok(Staged::Kept(Reason::Changed));
    }
    Ok(Staged::Write(Local::Files(current)))
}

/// Writes the incoming version where `Unit::incoming` says, in place of the
/// copy an earlier pull staged there. It reads what is there again just
/// before it replaces it, once the new version is on disk: `false` says it
/// changed since staging looked, and stays as it is. A skill's copy is
/// written whole in `files::TEMP` first, then takes the old one's place.
fn write_staged(
    root: &Path,
    unit: &Unit,
    content: &HashMap<String, Vec<u8>>,
    expected: &Local,
) -> Result<bool> {
    let wanted = unit.incoming_files();
    let bytes = wanted
        .iter()
        .map(|file| bytes(content, file))
        .collect::<Result<Vec<_>>>()?;
    let relative = unit.incoming();
    let still = || Ok(local(root, &relative, unit.folder)? == *expected);
    if !unit.folder {
        for (file, bytes) in wanted.iter().zip(bytes) {
            let path = root.join(&file.path);
            if !files::write_file(root, &path, bytes, file.executable, &still)? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    let fresh = root
        .join(files::TEMP)
        .join(relative.trim_start_matches(".thencee/"));
    if fs::symlink_metadata(&fresh).is_ok() {
        files::check_existing_directory(root, &fresh)?;
        fs::remove_dir_all(&fresh)
            .map_err(|error| Error::failed(format!("Can't empty {}: {error}", display(&fresh))))?;
    }
    for (file, bytes) in wanted.iter().zip(bytes) {
        let path = fresh.join(&file.path[relative.len() + 1..]);
        files::write_file(root, &path, bytes, file.executable, &|| Ok(true))?;
    }
    // What is left in `files::TEMP` goes at the next pull.
    if !still()? {
        return Ok(false);
    }
    let incoming = root.join(&relative);
    let replace =
        |error: io::Error| Error::failed(format!("Can't replace {}: {error}", display(&incoming)));
    files::safe_directory(root, incoming.parent().ok_or("Missing parent folder")?)?;
    if fs::symlink_metadata(&incoming).is_ok() {
        files::check_existing_directory(root, &incoming)?;
        fs::remove_dir_all(&incoming).map_err(replace)?;
    }
    fs::rename(&fresh, &incoming).map_err(replace)?;
    Ok(true)
}

/// Why a newer incoming version couldn't be staged, and what to do. Moving
/// a file Git tracks aside would delete it in Git, so for one it says how
/// to rename or remove it there.
fn not_staged(unit: &Unit, why: Reason) -> String {
    let incoming = unit.incoming();
    let (found, fix) = match why {
        Reason::Tracked => (
            format!("Git tracks {incoming}"),
            "Rename it with `git mv`, or remove it with `git rm` if Git doesn't need it, then pull again.",
        ),
        Reason::Changed => (
            format!("{incoming} changed since thencee staged it"),
            "Move it aside and pull again.",
        ),
        Reason::OtherProject => (
            format!("Another project supplied {incoming}"),
            "Move it aside and pull again.",
        ),
        _ => (
            format!("{incoming} is already there, and thencee has no record of staging it"),
            "Move it aside and pull again.",
        ),
    };
    format!("{found}, so thencee left it alone and didn't stage the new team version. {fix}")
}

/// What a checkout holds where the record has a file.
#[derive(Debug, PartialEq, Eq)]
pub enum Found {
    Missing,
    Same,
    Different,
}

/// Compares a recorded file with the checkout. Anything but a regular file
/// in real folders counts as different, so it stays.
fn compare(root: &Path, relative: &str, hash: &str) -> Result<Found> {
    let path = root.join(relative);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Ok(Found::Different),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Found::Missing),
        Err(error) => {
            return Err(Error::failed(format!(
                "Can't read {}: {error}",
                display(&path)
            )))
        }
    }
    let parent = path.parent().ok_or("Missing parent folder")?;
    if files::check_existing_directory(root, parent).is_err() {
        return Ok(Found::Different);
    }
    let bytes = fs::read(&path)
        .map_err(|error| Error::failed(format!("Can't read {}: {error}", display(&path))))?;
    Ok(if digest(&bytes) == hash {
        Found::Same
    } else {
        Found::Different
    })
}

fn remove(root: &Path, relative: &str) -> Result<()> {
    let path = root.join(relative);
    fs::remove_file(&path)
        .map_err(|error| Error::failed(format!("Can't remove {}: {error}", display(&path))))?;
    prune(root, &path);
    Ok(())
}

/// Removes folders left empty above a removed file, up to the checkout.
fn prune(root: &Path, removed: &Path) {
    let mut folder = removed.parent();
    while let Some(current) = folder {
        if current == root || !current.starts_with(root) || fs::remove_dir(current).is_err() {
            break;
        }
        folder = current.parent();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Kind;

    fn file_unit(path: &str, body: &[u8]) -> (Unit, HashMap<String, Vec<u8>>) {
        let hash = digest(body);
        let unit = Unit {
            kind: Kind::Memory,
            resource_id: Some("r".into()),
            title: path.into(),
            path: path.into(),
            folder: false,
            files: vec![Target {
                path: path.into(),
                hash: hash.clone(),
                executable: false,
            }],
            review: false,
        };
        (unit, HashMap::from([(hash, body.to_vec())]))
    }

    #[test]
    fn staging_preserves_a_copy_changed_after_the_replacement_check() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let (unit, content) = file_unit("AGENTS.md", b"new team copy");
        let incoming = unit.incoming();
        let path = root.join(&incoming);
        let old = b"old team copy";
        fs::write(&path, old).unwrap();
        let previous = State {
            staged: BTreeMap::from([(incoming, digest(old))]),
            ..State::default()
        };
        let Staged::Write(expected) =
            stage(root, &unit, &previous, &BTreeMap::new(), &BTreeSet::new()).unwrap()
        else {
            panic!("the previous team copy should allow replacement");
        };

        fs::write(&path, "my edit").unwrap();

        assert!(!write_staged(root, &unit, &content, &expected).unwrap());
        assert_eq!(fs::read_to_string(path).unwrap(), "my edit");
    }

    fn staged(reason: Reason) -> Outcome {
        Outcome::Staged(Staging {
            reason,
            beside: true,
            again: false,
            yours: false,
        })
    }

    fn run(
        root: &Path,
        units: &[Unit],
        content: &HashMap<String, Vec<u8>>,
        previous: &State,
    ) -> Report {
        apply_all(
            root,
            units,
            content,
            previous,
            &BTreeSet::new(),
            &BTreeSet::new(),
        )
        .unwrap()
    }

    /// Decides, then applies, as a pull does.
    fn apply_all(
        root: &Path,
        units: &[Unit],
        content: &HashMap<String, Vec<u8>>,
        previous: &State,
        tracked: &BTreeSet<String>,
        deleted: &BTreeSet<String>,
    ) -> Result<Report> {
        let decisions = decide(root, units, content, previous, tracked);
        apply(root, units, content, previous, decisions, tracked, deleted)
    }

    /// A one-file item with its own resource ID.
    fn item(id: &str, path: &str, body: &[u8]) -> (Unit, HashMap<String, Vec<u8>>) {
        let (mut unit, content) = file_unit(path, body);
        unit.resource_id = Some(id.into());
        (unit, content)
    }

    fn ids(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn writes_updates_and_keeps_local_edits() {
        let root = tempfile::tempdir().unwrap();
        let path = ".thencee/memory/a.md";
        let (first, content) = file_unit(path, b"one");
        let report = run(
            root.path(),
            std::slice::from_ref(&first),
            &content,
            &State::default(),
        );
        assert_eq!(report.outcomes, [Outcome::Added]);
        assert_eq!(fs::read(root.path().join(path)).unwrap(), b"one");

        // An unchanged file takes the new version.
        let (second, content) = file_unit(path, b"two");
        let report = run(
            root.path(),
            std::slice::from_ref(&second),
            &content,
            &report.state,
        );
        assert_eq!(report.outcomes, [Outcome::Updated]);
        assert_eq!(fs::read(root.path().join(path)).unwrap(), b"two");

        // A local edit stays, and the incoming version waits beside it.
        fs::write(root.path().join(path), "mine").unwrap();
        let (third, content) = file_unit(path, b"three");
        let report = run(
            root.path(),
            std::slice::from_ref(&third),
            &content,
            &report.state,
        );
        assert_eq!(report.outcomes, [staged(Reason::Changed)]);
        assert_eq!(fs::read(root.path().join(path)).unwrap(), b"mine");
        assert_eq!(
            fs::read(root.path().join(format!("{path}.incoming"))).unwrap(),
            b"three"
        );
        // The record still holds what thencee wrote, so the edit stays visible next time.
        assert_eq!(report.state.files[path], digest(b"two"));

        // Taking the incoming version settles it: the staged copy goes away,
        // and the file is thencee's again because thencee wrote that version.
        fs::rename(
            root.path().join(format!("{path}.incoming")),
            root.path().join(path),
        )
        .unwrap();
        let report = run(
            root.path(),
            std::slice::from_ref(&third),
            &content,
            &report.state,
        );
        assert_eq!(report.outcomes, [Outcome::Unchanged]);
        assert!(!root.path().join(format!("{path}.incoming")).exists());
        assert_eq!(report.state.files[path], digest(b"three"));
    }

    #[test]
    fn never_overwrites_unrecorded_or_tracked_files() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("AGENTS.md"), "local").unwrap();
        let (unit, content) = file_unit("AGENTS.md", b"shared");
        let report = run(
            root.path(),
            std::slice::from_ref(&unit),
            &content,
            &State::default(),
        );
        assert_eq!(report.outcomes, [staged(Reason::Unrecorded)]);
        assert_eq!(fs::read(root.path().join("AGENTS.md")).unwrap(), b"local");
        assert!(report.state.files.is_empty());

        let previous = State {
            files: BTreeMap::from([("AGENTS.md".to_owned(), digest(b"local"))]),
            // As the first pull recorded the copy it staged.
            staged: report.state.staged.clone(),
            ..State::default()
        };
        let tracked = BTreeSet::from(["AGENTS.md".to_owned()]);
        let report = apply_all(
            root.path(),
            &[unit],
            &content,
            &previous,
            &tracked,
            &BTreeSet::new(),
        )
        .unwrap();
        assert_eq!(
            report.outcomes,
            [Outcome::Staged(Staging {
                reason: Reason::Tracked,
                beside: true,
                again: true,
                yours: false,
            })]
        );
        assert_eq!(fs::read(root.path().join("AGENTS.md")).unwrap(), b"local");
    }

    #[test]
    fn review_units_are_only_staged() {
        let root = tempfile::tempdir().unwrap();
        let (mut unit, content) = file_unit("CLAUDE.md", b"reviewed later");
        unit.review = true;
        let waiting = |again| {
            [Outcome::Staged(Staging {
                reason: Reason::Review,
                beside: false,
                again,
                yours: false,
            })]
        };
        let report = run(
            root.path(),
            std::slice::from_ref(&unit),
            &content,
            &State::default(),
        );
        assert_eq!(report.outcomes, waiting(false));
        assert!(!root.path().join("CLAUDE.md").exists());
        assert!(root.path().join("CLAUDE.md.incoming").exists());
        assert!(report.state.files.is_empty());

        // The same version again leaves the staged copy as it is.
        let report = run(root.path(), &[unit], &content, &report.state);
        assert_eq!(report.outcomes, waiting(true));

        // A newer one replaces it.
        let (mut newer, content) = file_unit("CLAUDE.md", b"newer");
        newer.review = true;
        let report = run(root.path(), &[newer], &content, &report.state);
        assert_eq!(report.outcomes, waiting(false));
        assert_eq!(
            fs::read(root.path().join("CLAUDE.md.incoming")).unwrap(),
            b"newer"
        );
    }

    /// A file that already matches the team version stays yours, whether
    /// thencee holds nothing in the checkout yet or holds other files there:
    /// nothing records it, the report names it, an upstream deletion leaves
    /// it, and a later version waits beside it.
    #[test]
    fn identical_files_stay_yours() {
        let (memory, memory_content) = item("m", ".thencee/memory/m.md", b"m");
        for holding in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let mut content = memory_content.clone();
            let held = if holding {
                run(
                    root.path(),
                    std::slice::from_ref(&memory),
                    &content,
                    &State::default(),
                )
                .state
            } else {
                State::default()
            };
            let others: Vec<Unit> = if holding {
                vec![memory.clone()]
            } else {
                Vec::new()
            };
            fs::write(root.path().join("AGENTS.md"), "shared").unwrap();
            let (unit, more) = item("a", "AGENTS.md", b"shared");
            content.extend(more);
            // A file of thencee's own, such as the memory index, which no
            // shared item stands behind, is never named.
            fs::write(root.path().join("INDEX.md"), "index").unwrap();
            let (mut index, more) = file_unit("INDEX.md", b"index");
            index.resource_id = None;
            content.extend(more);
            let units = [others.clone(), vec![index, unit]].concat();
            let report = run(root.path(), &units, &content, &held);
            assert_eq!(report.outcomes.last(), Some(&Outcome::Unchanged));
            assert!(!report.state.files.contains_key("AGENTS.md"));
            assert!(!report.state.items.contains_key("AGENTS.md"));
            assert_eq!(report.yours, ["AGENTS.md"]);

            let report = apply_all(
                root.path(),
                &others,
                &content,
                &report.state,
                &BTreeSet::new(),
                &ids(&["a"]),
            )
            .unwrap();
            assert!(report.removed.is_empty());
            assert_eq!(fs::read(root.path().join("AGENTS.md")).unwrap(), b"shared");

            let (newer, more) = item("a", "AGENTS.md", b"newer");
            content.extend(more);
            let units = [others, vec![newer]].concat();
            let report = run(root.path(), &units, &content, &report.state);
            assert_eq!(report.outcomes.last(), Some(&staged(Reason::Unrecorded)));
            assert_eq!(fs::read(root.path().join("AGENTS.md")).unwrap(), b"shared");
            // The summary lists it as staged instead.
            assert!(report.yours.is_empty());
        }
    }

    /// The staged version of a file thencee never wrote stays yours once
    /// you take it, also where it is all thencee holds, on every later pull.
    #[test]
    fn a_staged_copy_you_take_stays_yours() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("AGENTS.md"), "mine").unwrap();
        let (unit, content) = item("a", "AGENTS.md", b"shared");
        let mut report = run(
            root.path(),
            std::slice::from_ref(&unit),
            &content,
            &State::default(),
        );
        assert_eq!(report.outcomes, [staged(Reason::Unrecorded)]);
        fs::rename(
            root.path().join("AGENTS.md.incoming"),
            root.path().join("AGENTS.md"),
        )
        .unwrap();
        for _ in 0..2 {
            report = run(
                root.path(),
                std::slice::from_ref(&unit),
                &content,
                &report.state,
            );
            assert_eq!(report.outcomes, [Outcome::Unchanged]);
            assert!(report.state.files.is_empty());
            // You chose it, so the report doesn't name it again.
            assert!(report.yours.is_empty());
        }
    }

    #[test]
    fn items_left_out_of_a_pull_keep_their_files() {
        let root = tempfile::tempdir().unwrap();
        let (a, content) = item("a", ".thencee/memory/a.md", b"a");
        let report = run(root.path(), &[a], &content, &State::default());

        // Hidden, outside a narrowed grant or skipped: absent, but not deleted.
        let report = run(root.path(), &[], &content, &report.state);
        assert!(report.removed.is_empty());
        assert_eq!(report.absent, [".thencee/memory/a.md"]);
        assert!(root.path().join(".thencee/memory/a.md").exists());
        assert_eq!(report.state.items[".thencee/memory/a.md"], "a");

        // It is still thencee's when it comes back.
        let (a, content) = item("a", ".thencee/memory/a.md", b"a2");
        let report = run(root.path(), &[a], &content, &report.state);
        assert_eq!(report.outcomes, [Outcome::Updated]);
        assert!(report.absent.is_empty());
    }

    #[test]
    fn deleted_items_go_unless_changed_or_tracked() {
        let root = tempfile::tempdir().unwrap();
        let (a, content_a) = item("a", ".thencee/memory/x/a.md", b"a");
        let (b, content_b) = item("b", ".thencee/memory/b.md", b"b");
        let (c, content_c) = item("c", ".codex/plans/c.md", b"c");
        let content: HashMap<_, _> = content_a
            .into_iter()
            .chain(content_b)
            .chain(content_c)
            .collect();
        let report = run(root.path(), &[a, b, c], &content, &State::default());
        fs::write(root.path().join(".thencee/memory/b.md"), "edited").unwrap();
        let tracked = BTreeSet::from([".codex/plans/c.md".to_owned()]);
        let report = apply_all(
            root.path(),
            &[],
            &content,
            &report.state,
            &tracked,
            &ids(&["a", "b", "c"]),
        )
        .unwrap();
        assert_eq!(report.removed, [".thencee/memory/x/a.md"]);
        assert!(!root.path().join(".thencee/memory/x").exists());
        assert_eq!(
            report.kept,
            [
                Kept {
                    paths: vec![".thencee/memory/b.md".into()],
                    file: ".thencee/memory/b.md".into(),
                    reason: Reason::Changed
                },
                Kept {
                    paths: vec![".codex/plans/c.md".into()],
                    file: ".codex/plans/c.md".into(),
                    reason: Reason::Tracked
                },
            ]
        );
        assert!(root.path().join(".thencee/memory/b.md").exists());
        assert!(root.path().join(".codex/plans/c.md").exists());
        assert!(report.absent.is_empty());
    }

    #[test]
    fn moved_items_leave_their_old_place() {
        let root = tempfile::tempdir().unwrap();
        let (old, content) = item("p", ".codex/plans/pi.md", b"plan");
        let report = run(root.path(), &[old], &content, &State::default());
        let (new, content) = item("p", ".thencee/plans/pi.md", b"plan");
        let report = run(root.path(), &[new], &content, &report.state);
        assert_eq!(report.outcomes, [Outcome::Added]);
        assert_eq!(report.removed, [".codex/plans/pi.md"]);
        assert!(!root.path().join(".codex").exists());
        assert_eq!(
            report.state.items,
            BTreeMap::from([(".thencee/plans/pi.md".to_owned(), "p".to_owned())])
        );
    }

    #[test]
    fn a_deleted_skill_stays_whole_when_one_file_changed() {
        let root = tempfile::tempdir().unwrap();
        let units: Vec<Unit> = [".agents/skills/review", ".claude/skills/review"]
            .into_iter()
            .map(|folder| Unit {
                kind: Kind::Skill,
                resource_id: Some("s".into()),
                title: "review".into(),
                path: folder.into(),
                folder: true,
                files: [("SKILL.md", b"skill".as_slice()), ("run.sh", b"run")]
                    .iter()
                    .map(|(name, body)| Target {
                        path: format!("{folder}/{name}"),
                        hash: digest(body),
                        executable: false,
                    })
                    .collect(),
                review: false,
            })
            .collect();
        let content = HashMap::from([
            (digest(b"skill"), b"skill".to_vec()),
            (digest(b"run"), b"run".to_vec()),
        ]);
        let report = run(root.path(), &units, &content, &State::default());
        fs::write(root.path().join(".claude/skills/review/run.sh"), "mine").unwrap();
        let deleted = ids(&["s"]);
        let report = apply_all(
            root.path(),
            &[],
            &content,
            &report.state,
            &BTreeSet::new(),
            &deleted,
        )
        .unwrap();
        assert!(report.removed.is_empty());
        assert_eq!(
            report.kept,
            [Kept {
                paths: vec![
                    ".agents/skills/review/".into(),
                    ".claude/skills/review/".into()
                ],
                file: ".claude/skills/review/run.sh".into(),
                reason: Reason::Changed,
            }]
        );
        assert!(root.path().join(".agents/skills/review/run.sh").exists());
        assert!(root.path().join(".claude/skills/review/SKILL.md").exists());
        assert_eq!(report.state.items.len(), 2);

        // Once the change is undone, the whole skill goes.
        fs::write(root.path().join(".claude/skills/review/run.sh"), "run").unwrap();
        let report = apply_all(
            root.path(),
            &[],
            &content,
            &report.state,
            &BTreeSet::new(),
            &deleted,
        )
        .unwrap();
        assert_eq!(report.removed.len(), 4);
        assert!(!root.path().join(".agents").exists());
        assert!(!root.path().join(".claude").exists());
        assert!(report.state.files.is_empty());
    }

    #[test]
    fn folders_update_as_a_unit() {
        let root = tempfile::tempdir().unwrap();
        let unit = |files: &[(&str, &[u8])]| {
            let targets = files
                .iter()
                .map(|(path, body)| Target {
                    path: format!(".claude/skills/review/{path}"),
                    hash: digest(body),
                    executable: false,
                })
                .collect();
            let content = files
                .iter()
                .map(|(_, body)| (digest(body), body.to_vec()))
                .collect::<HashMap<_, _>>();
            (
                Unit {
                    kind: Kind::Skill,
                    resource_id: Some("s".into()),
                    title: "review".into(),
                    path: ".claude/skills/review".into(),
                    folder: true,
                    files: targets,
                    review: false,
                },
                content,
            )
        };
        let (first, content) = unit(&[("SKILL.md", b"v1"), ("old.md", b"old")]);
        let report = run(root.path(), &[first], &content, &State::default());
        assert_eq!(report.outcomes, [Outcome::Added]);

        let (second, content) = unit(&[("SKILL.md", b"v2")]);
        let report = run(
            root.path(),
            std::slice::from_ref(&second),
            &content,
            &report.state,
        );
        assert_eq!(report.outcomes, [Outcome::Updated]);
        assert!(!root.path().join(".claude/skills/review/old.md").exists());

        fs::write(root.path().join(".claude/skills/review/notes.md"), "mine").unwrap();
        let (third, content) = unit(&[("SKILL.md", b"v3")]);
        let report = run(root.path(), &[third], &content, &report.state);
        assert_eq!(report.outcomes, [staged(Reason::Changed)]);
        assert_eq!(
            fs::read(root.path().join(".thencee/incoming/skills/review/SKILL.md")).unwrap(),
            b"v3"
        );
        assert_eq!(
            fs::read(root.path().join(".claude/skills/review/SKILL.md")).unwrap(),
            b"v2"
        );
    }

    /// A pending write counts only where the file holds what it was
    /// writing, and one that holds anything else leaves the record's files
    /// as they were, though its place is the item where none was. A missing
    /// file counts for nothing, but a missing staged copy counts as staged,
    /// as one you took or deleted, which `share` goes by, unless the pull
    /// would stage it only if you changed a file meanwhile. A skill's staged
    /// copy counts whole: one that is all there takes the place of the one
    /// the record had, and one that is partly there leaves the record as it
    /// was. A copy you took stays the item.
    #[test]
    fn pending_writes_count_only_where_they_were_made() {
        let map = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect()
        };
        let skill = |name: &str, file: &str| format!("{INCOMING_SKILLS}/{name}/{file}");
        let (s_skill, s_old, s_new) = (
            skill("s", "SKILL.md"),
            skill("s", "a.sh"),
            skill("s", "b.sh"),
        );
        let (t_skill, t_old) = (skill("t", "SKILL.md"), skill("t", "old.md"));
        let state = State {
            files: map(&[("b", "old"), ("c", "old")]),
            items: map(&[("b", "B")]),
            staged: map(&[
                ("e.incoming", "old"),
                ("f.incoming", "old"),
                (&s_skill, "old"),
                (&s_old, "old"),
                (&t_skill, "old"),
                (&t_old, "old"),
            ]),
            staged_items: map(&[
                ("e.incoming", "E"),
                ("f.incoming", "F"),
                (&s_skill, "S1"),
                (&s_old, "S1"),
                (&t_skill, "T"),
                (&t_old, "T"),
            ]),
            pending: Some(Pending {
                files: map(&[
                    ("a", "1"),
                    ("b", "2"),
                    ("c", "3"),
                    ("skill/x", "4"),
                    ("y", "12"),
                ]),
                staged: map(&[
                    ("d.incoming", "5"),
                    ("e.incoming", "6"),
                    ("f.incoming", "7"),
                    ("g.incoming", "8"),
                    (&s_skill, "9"),
                    (&s_new, "10"),
                    (&t_skill, "11"),
                ]),
                items: map(&[
                    ("a", "A"),
                    ("b", "B2"),
                    ("c", "C"),
                    ("skill", "S"),
                    ("y", "Y"),
                ]),
                staged_items: map(&[
                    ("d.incoming", "D"),
                    ("e.incoming", "E"),
                    ("f.incoming", "F"),
                    ("g.incoming", "G"),
                    (&s_skill, "S1"),
                    (&s_new, "S1"),
                    (&t_skill, "T"),
                ]),
                instead: BTreeSet::from(["g.incoming".to_owned()]),
                taken: map(&[("h", "H")]),
            }),
            ..State::default()
        };
        let made = ["a", "skill/x", "d.incoming", &s_skill, &t_skill];
        let gone = ["c", "f.incoming", "g.incoming", &s_new];
        let settled = state.settled(|path, _| {
            if made.contains(&path) {
                Found::Same
            } else if gone.contains(&path) {
                Found::Missing
            } else {
                Found::Different
            }
        });
        assert_eq!(
            settled.files,
            map(&[("a", "1"), ("b", "old"), ("c", "old"), ("skill/x", "4")])
        );
        assert_eq!(
            settled.items,
            map(&[
                ("a", "A"),
                ("b", "B"),
                ("h", "H"),
                ("skill", "S"),
                ("y", "Y")
            ])
        );
        assert_eq!(
            settled.staged,
            map(&[
                ("d.incoming", "5"),
                ("e.incoming", "old"),
                ("f.incoming", "7"),
                (&s_skill, "old"),
                (&s_old, "old"),
                (&t_skill, "11"),
            ])
        );
        assert_eq!(
            settled.staged_items,
            map(&[
                ("d.incoming", "D"),
                ("e.incoming", "E"),
                ("f.incoming", "F"),
                (&s_skill, "S1"),
                (&s_old, "S1"),
                (&t_skill, "T"),
            ])
        );
        assert!(settled.pending.is_none());
    }

    /// A checkout's ID is never read or written through a link: a folder or
    /// file that is one may be another checkout's.
    #[cfg(unix)]
    #[test]
    fn the_checkout_id_is_never_read_or_written_through_a_link() {
        let checkout = tempfile::tempdir().unwrap();
        let root = paths::canonical(checkout.path()).unwrap();
        let other = tempfile::tempdir().unwrap();
        let other = paths::canonical(other.path()).unwrap();
        let id = "6f1c2b8e-1d2a-4c3b-9e8f-0a1b2c3d4e5f";
        let theirs = other.join("checkout-id");
        fs::write(&theirs, format!("{id}\n")).unwrap();
        let folder = root.join(".thencee");
        std::os::unix::fs::symlink(&other, &folder).unwrap();
        assert_eq!(checkout_id(&root), None);
        assert!(mark(&root, "a3b2c1d0-5e6f-4a7b-8c9d-0e1f2a3b4c5d").is_err());
        fs::remove_file(&folder).unwrap();
        fs::create_dir(&folder).unwrap();
        std::os::unix::fs::symlink(&theirs, root.join(CHECKOUT_ID)).unwrap();
        assert_eq!(checkout_id(&root), None);
        assert!(!mark(&root, "a3b2c1d0-5e6f-4a7b-8c9d-0e1f2a3b4c5d").unwrap());
        assert_eq!(fs::read_to_string(&theirs).unwrap(), format!("{id}\n"));
        fs::remove_file(root.join(CHECKOUT_ID)).unwrap();
        assert!(mark(&root, id).unwrap());
        assert_eq!(checkout_id(&root).as_deref(), Some(id));
    }

    /// The ID goes only where nothing is, as a handoff does: a file that
    /// holds no ID, or a folder, stays as it is.
    #[test]
    fn the_checkout_id_is_never_written_in_place_of_anything() {
        let checkout = tempfile::tempdir().unwrap();
        let root = paths::canonical(checkout.path()).unwrap();
        let id = "6f1c2b8e-1d2a-4c3b-9e8f-0a1b2c3d4e5f";
        let path = root.join(CHECKOUT_ID);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "Mine.\n").unwrap();
        assert_eq!(checkout_id(&root), None);
        assert!(!mark(&root, id).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), "Mine.\n");
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        // Windows may refuse the move outright, rather than find a folder.
        assert!(!matches!(mark(&root, id), Ok(true)));
        assert!(path.is_dir());
        fs::remove_dir(&path).unwrap();
        assert!(mark(&root, id).unwrap());
        assert!(!mark(&root, "a3b2c1d0-5e6f-4a7b-8c9d-0e1f2a3b4c5d").unwrap());
        assert_eq!(checkout_id(&root).as_deref(), Some(id));
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_destinations_are_left_alone() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join(".thencee")).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join(".thencee/memory")).unwrap();
        let (unit, content) = file_unit(".thencee/memory/a.md", b"a");
        let report = run(root.path(), &[unit], &content, &State::default());
        assert!(matches!(report.outcomes[0], Outcome::Failed(_)));
        assert!(fs::read_dir(outside.path()).unwrap().next().is_none());
    }
}
