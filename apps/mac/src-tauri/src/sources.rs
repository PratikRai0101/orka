use crate::{
    db::{self, Result},
    indexer, native,
    onboarding::discovery::{github_checkout_identity, key_for_remote, remote_keys},
    projects,
    repositories::recovery,
    sync,
    sync_queue::{Priority, SyncQueue},
};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub fn views(project: &Value) -> Vec<Value> {
    registered_views(project)
        .into_iter()
        .filter(|source| source["mergedIntoSourceId"].is_null())
        .collect()
}

// Merged sources keep their original checkout and resource bindings for
// historical item actions. Only active sources take part in new folder work.
pub(crate) fn registered_views(project: &Value) -> Vec<Value> {
    if !project["removedAt"].is_null() {
        return Vec::new();
    }
    if project["sourceId"].is_string() || !project["sources"].is_array() {
        return vec![project.clone()];
    }
    project["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|source| source["removedAt"].is_null())
        .map(|source| source_view(project, source))
        .collect()
}

fn source_view(project: &Value, source: &Value) -> Value {
    let mut view = project.clone();
    view["sourceId"] = source["id"].clone();
    for key in [
        "path",
        "folderIdentity",
        "repository",
        "repositoryRevision",
        "mergedIntoSourceId",
    ] {
        view[key] = source[key].clone();
    }
    view["firstSyncWaiting"] = source["firstSyncWaiting"].clone();
    view["sourceRemoteKey"] = source["remoteKey"].clone();
    view["verifiedRemoteKey"] = source["verifiedRemoteKey"].clone();
    view["verifiedRepositoryCheckout"] = source["verifiedRepositoryCheckout"].clone();
    view["acknowledgedRemoteMismatch"] = source["acknowledgedRemoteMismatch"].clone();
    view
}

pub fn for_resource(project: &Value, resource: &Value) -> Option<Value> {
    registered_views(project)
        .into_iter()
        .find(|view| view["path"].is_string() && view["sourceId"] == resource["sourceId"])
}

pub fn select(project: &Value, source_id: Option<&str>) -> Result<Value> {
    let candidates: Vec<_> = views(project)
        .into_iter()
        .filter(|view| {
            view["path"].is_string() && source_id.is_none_or(|id| view["sourceId"] == id)
        })
        .collect();
    match candidates.as_slice() {
        [source] => Ok(source.clone()),
        [] => Err("Connect this repository's folder on this Mac".into()),
        _ => Err("Choose a repository for this action".into()),
    }
}

pub fn registered(project: &Value, source_id: Option<&str>) -> Result<Value> {
    let candidates: Vec<_> = match source_id {
        Some(id) => registered_views(project)
            .into_iter()
            .filter(|view| view["sourceId"] == id)
            .collect(),
        None => views(project),
    };
    match candidates.as_slice() {
        [source] => Ok(source.clone()),
        [] => Err("Add a source folder to this project first".into()),
        _ => Err("Choose a repository for this action".into()),
    }
}

pub fn matches(project: &Value, resource: &Value) -> bool {
    project["sourceId"] == resource["sourceId"]
}

pub fn meta_key(project: &Value, name: &str) -> Result<String> {
    let id = project["id"].as_str().ok_or("Missing project")?;
    Ok(match project["sourceId"].as_str() {
        Some(source) => format!("{name}:{id}:{source}"),
        None => format!("{name}:{id}"),
    })
}

pub fn scope(project: &Value, resource: &mut Value) {
    if project["sourceId"].is_string() {
        resource["sourceId"] = project["sourceId"].clone();
    }
}

pub const NEW_FOLDER_DELAY_MS: i64 = 3 * 60 * 1000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum FirstSync {
    Now,
    AfterDelay,
}

fn sync_after_key(project: &str, source: &str) -> String {
    format!("source-sync-after:{project}:{source}")
}

pub fn sync_after(db: &rusqlite::Connection, project: &str, source: &str) -> Result<Option<i64>> {
    let key = sync_after_key(project, source);
    Ok(db::get(db, &key)?
        .as_i64()
        .filter(|at| *at > chrono::Utc::now().timestamp_millis()))
}

pub(crate) fn clear_sync_after(
    db: &rusqlite::Connection,
    project: &str,
    source: &str,
) -> Result<()> {
    db::set(db, &sync_after_key(project, source), &Value::Null)
}

pub(crate) fn without_waiting(
    db: &rusqlite::Connection,
    project: &Value,
) -> Result<(Value, Option<i64>)> {
    let mut view = project.clone();
    let mut earliest: Option<i64> = None;
    let id = project["id"].as_str().unwrap_or_default();
    if let Some(sources) = view["sources"].as_array_mut() {
        for source in sources {
            let Some(source_id) = source["id"].as_str() else {
                continue;
            };
            if source["path"].is_string() && source["removedAt"].is_null() {
                if let Some(at) = sync_after(db, id, source_id)? {
                    source["path"] = Value::Null;
                    source["firstSyncWaiting"] = json!(true);
                    earliest = Some(earliest.map_or(at, |e| e.min(at)));
                }
            }
        }
    }
    Ok((view, earliest))
}

pub(crate) fn waiting_to_sync(db: &rusqlite::Connection, source: &Value) -> Result<bool> {
    match (source["id"].as_str(), source["sourceId"].as_str()) {
        (Some(id), Some(source_id)) => Ok(sync_after(db, id, source_id)?.is_some()),
        _ => Ok(false),
    }
}

pub fn start_source_sync(id: String, source_id: String) -> Result<()> {
    let db = db::open()?;
    clear_sync_after(&db, &id, &source_id)?;
    SyncQueue::request(&db, &id, Priority::User, "folder")
}

const PIN_MISMATCH: &str = "This folder does not match the source's saved Git repository. Choose the matching checkout, or ask a project owner to use Reset Git repository in Settings → Source folders.";

pub(crate) use orka_core::sources::is_active_source;
use orka_core::sources::{has_repository, linked_keys, matches_pin};

fn check_pin(source: &Value, remotes: &Result<Vec<String>>) -> Result<()> {
    let Some(pinned) = source["remoteKey"].as_str() else {
        return Ok(());
    };
    match remotes {
        Ok(keys) if matches_pin(pinned, &source["repository"], keys) => Ok(()),
        Ok(keys) if keys.is_empty() => Err("This source is linked to a Git repository, but this folder has no Git remote to compare. Choose a checkout of that repository.".into()),
        Ok(_) => Err(PIN_MISMATCH.into()),
        Err(_) => Err("Thencee can't read this folder's Git settings to confirm it is this source's repository. Check the folder's permissions, then try again.".into()),
    }
}

pub(crate) const SOURCE_UNAVAILABLE: &str =
    "Connected source folder changed or is unavailable; local writes and deletions paused. Reconnect it in Settings → Source folders.";

fn checked_root(project: &Value) -> Result<&Path> {
    if !project["removedAt"].is_null() {
        return Err("This source folder was removed from the project".into());
    }
    let raw = project["path"]
        .as_str()
        .ok_or("Connect this repository's folder")?;
    let root = Path::new(raw);
    if !root.is_dir()
        || project["folderIdentity"].as_str().is_some_and(|identity| {
            !indexer::folder_identity_matches(root, identity).unwrap_or(false)
        })
    {
        return Err(SOURCE_UNAVAILABLE.into());
    }
    Ok(root)
}

fn check_link(repository: &Value, remotes: &Result<Vec<String>>) -> Result<()> {
    let Some(url) = repository["cloneUrl"].as_str() else {
        return Ok(());
    };
    let keys = remotes.as_ref().map_err(Clone::clone)?;
    if key_for_remote(url).is_none() {
        return Err("Invalid repository URL".into());
    }
    if linked_keys(repository).iter().any(|key| keys.contains(key)) {
        Ok(())
    } else if keys.is_empty() {
        Err("This folder has no Git remote, so Thencee can't confirm it is the linked repository. Choose the checkout cloned from GitHub, or add its remote.".into())
    } else {
        Err("This folder's Git remote does not match the linked repository. Choose the correct checkout in Source folders.".into())
    }
}

fn verified_repository_checkout(
    source: &Value,
    root: &Path,
    remotes: &Result<Vec<String>>,
) -> Option<bool> {
    let proof = source["verifiedRepositoryCheckout"].as_object()?;
    Some(
        source["repository"]["id"].is_string()
            && proof
                .get("remoteKey")
                .and_then(Value::as_str)
                .is_some_and(|key| {
                    remotes
                        .as_ref()
                        .is_ok_and(|keys| keys.iter().any(|remote| remote == key))
                })
            && proof
                .get("gitIdentity")
                .and_then(Value::as_str)
                .is_some_and(|identity| {
                    github_checkout_identity(root).is_ok_and(|current| current == identity)
                }),
    )
}

pub(crate) fn remember_verified_checkout(
    source: &mut Value,
    root: &Path,
    remote_key: &str,
    git_identity: &str,
) -> Result<()> {
    source["verifiedRepositoryCheckout"] =
        json!({"remoteKey":remote_key,"gitIdentity":git_identity});
    if github_checkout_identity(root)? != git_identity {
        return Err("This Git checkout changed. Choose the folder again.".into());
    }
    Ok(())
}

fn current_repository_remote(source: &Value, remotes: &Result<Vec<String>>) -> bool {
    remotes.as_ref().is_ok_and(|keys| {
        source["repository"]["cloneUrl"]
            .as_str()
            .and_then(key_for_remote)
            .or_else(|| source["remoteKey"].as_str().map(str::to_owned))
            .is_some_and(|key| keys.contains(&key))
    })
}

pub(crate) fn matches_current_remote(source: &Value, root: &Path) -> bool {
    current_repository_remote(source, &remote_keys(root))
}

fn same_repository(source: &Value, remotes: &Result<Vec<String>>) -> bool {
    has_repository(source)
        && check_pin(source, remotes).is_ok()
        && check_link(&source["repository"], remotes).is_ok()
}

enum CheckoutSourceMatch {
    Existing(usize),
    New,
    DifferentNamedRepository(String),
}

fn checkout_source_match(
    sources: &[Value],
    root: &Path,
    remotes: &Result<Vec<String>>,
) -> Result<CheckoutSourceMatch> {
    let name = root
        .file_name()
        .ok_or("Choose a named folder")?
        .to_string_lossy();
    let active = || {
        sources
            .iter()
            .enumerate()
            .filter(|(_, source)| is_active_source(source))
    };
    if let Some((index, _)) = active().find(|(_, source)| {
        source["path"]
            .as_str()
            .is_some_and(|path| Path::new(path) == root)
    }) {
        return Ok(CheckoutSourceMatch::Existing(index));
    }
    let mut repository = active().filter(|(_, source)| same_repository(source, remotes));
    if let Some((index, _)) = repository.next() {
        return if repository.next().is_some() {
            Err("Several sources match this repository. Use Choose folder beside the intended source.".into())
        } else {
            Ok(CheckoutSourceMatch::Existing(index))
        };
    }
    let mut named =
        active().filter(|(_, source)| source["name"] == name.as_ref() && source["path"].is_null());
    match named.next() {
        Some(_) if named.next().is_some() => Err(
            "Several sources have this name. Use Choose folder beside the intended source.".into(),
        ),
        Some((_, source)) if has_repository(source) => {
            let message = format!("“{name}” points to a different Git repository. Choose the intended source in Source folders.");
            if remotes.as_ref().is_ok_and(|keys| !keys.is_empty()) {
                Ok(CheckoutSourceMatch::DifferentNamedRepository(format!(
                    "{message} A project owner can add this as a separate source."
                )))
            } else {
                Err(message)
            }
        }
        Some((index, _)) => Ok(CheckoutSourceMatch::Existing(index)),
        None => Ok(CheckoutSourceMatch::New),
    }
}

pub(crate) fn checkout_source_index(
    sources: &[Value],
    root: &Path,
    remotes: &Result<Vec<String>>,
) -> Result<Option<usize>> {
    match checkout_source_match(sources, root, remotes)? {
        CheckoutSourceMatch::Existing(index) => Ok(Some(index)),
        CheckoutSourceMatch::New => Ok(None),
        CheckoutSourceMatch::DifferentNamedRepository(message) => Err(message),
    }
}

/// Bind an existing source to a standalone checkout without changing the
/// remote project or installing desktop hooks.
pub(crate) fn attach_standalone(
    project: &mut Value,
    source_id: Option<&str>,
    root: &Path,
    identity: &str,
) -> Result<()> {
    if source_id.is_none() && project["sources"].as_array().is_some_and(Vec::is_empty) {
        project["sources"] = Value::Null;
    }
    if let Some(entries) = project["sources"].as_array() {
        let source_id = source_id.ok_or("Link an existing project source to this checkout.")?;
        let index = checkout_source_index(entries, root, &remote_keys(root))?
            .filter(|&index| entries[index]["id"] == source_id)
            .ok_or("The linked source no longer matches this checkout's repository.")?;
        let source = &mut project["sources"][index];
        source["path"] = json!(root);
        source["folderIdentity"] = json!(identity);
        refresh_pin_verification(source, &Value::Null);
        return validate(&source_view(project, &project["sources"][index]));
    }
    if source_id.is_some() {
        return Err("The linked source is no longer available.".into());
    }
    project["path"] = json!(root);
    project["folderIdentity"] = json!(identity);
    validate(project)
}

pub(crate) fn alternate_checkout_source(
    project: &Value,
    source_id: &str,
    root: &Path,
) -> Option<Value> {
    let remotes = remote_keys(root);
    let mut matches = project["sources"].as_array()?.iter().filter(|source| {
        is_active_source(source)
            && source["repository"]["id"].is_null()
            && same_repository(source, &remotes)
    });
    let matched = matches.next()?;
    (matched["id"] != source_id && matches.next().is_none())
        .then(|| json!({"id":matched["id"],"name":matched["name"]}))
}

fn acknowledged_remote_mismatch(source: &Value, remotes: &Result<Vec<String>>) -> bool {
    let Some(ack) = source["acknowledgedRemoteMismatch"].as_object() else {
        return false;
    };
    let Ok(keys) = remotes else {
        return false;
    };
    match ack.get("remoteKey").and_then(Value::as_str) {
        Some(key) => keys.iter().any(|remote| remote == key),
        None => keys.is_empty(),
    }
}

fn record_remote_mismatch(
    source: &mut Value,
    root: &Path,
    remotes: &[String],
    checkout_remote: Option<&str>,
) {
    let primary_key = root
        .to_str()
        .and_then(|path| {
            crate::onboarding::discovery::remote_key(path)
                .ok()
                .flatten()
        })
        .or_else(|| remotes.first().cloned());
    let remote_label = checkout_remote.map(str::to_owned).or_else(|| {
        crate::onboarding::discovery::github_source_remotes(root)
            .ok()
            .and_then(|mut names| names.drain(..).next())
    });
    source["acknowledgedRemoteMismatch"] = json!({
        "remoteKey": primary_key,
        "checkoutRemote": remote_label,
    });
}

pub fn source_remote_mismatch(source: &Value) -> Option<Value> {
    let mut view = source.clone();
    view["sourceRemoteKey"] = source["remoteKey"].clone();
    let root = checked_root(&view).ok()?;
    if !view["sourceRemoteKey"].is_string() && !view["repository"]["cloneUrl"].is_string() {
        return None;
    }
    let remotes = remote_keys(root);
    if verified_repository_checkout(&view, root, &remotes) == Some(true) {
        return None;
    }
    let mismatch =
        pin_conflict(&view, &remotes) || check_link(&view["repository"], &remotes).is_err();
    if mismatch && acknowledged_remote_mismatch(&view, &remotes) {
        Some(view["acknowledgedRemoteMismatch"].clone())
    } else {
        None
    }
}

fn pin_conflict(view: &Value, remotes: &Result<Vec<String>>) -> bool {
    view["sourceRemoteKey"]
        .as_str()
        .is_some_and(|pinned| match remotes {
            Ok(keys) if !keys.is_empty() => !matches_pin(pinned, &view["repository"], keys),
            _ => view["verifiedRemoteKey"] != pinned,
        })
}

pub(crate) fn refresh_pin_verification(source: &mut Value, previous: &Value) {
    if let Some(pinned) = source["remoteKey"].as_str() {
        if checked_root(source).is_ok_and(|root| {
            let remotes = remote_keys(root);
            verified_repository_checkout(source, root, &remotes) == Some(true)
                || match remotes {
                    Ok(keys) if !keys.is_empty() => {
                        matches_pin(pinned, &source["repository"], &keys)
                    }
                    _ => previous == pinned,
                }
        }) {
            source["verifiedRemoteKey"] = json!(pinned);
            source["acknowledgedRemoteMismatch"] = Value::Null;
        } else {
            source["verifiedRemoteKey"] = Value::Null;
        }
    } else if source["repository"]["cloneUrl"].is_string()
        && checked_root(source).is_ok_and(|root| {
            let remotes = remote_keys(root);
            verified_repository_checkout(source, root, &remotes) == Some(true)
                || check_link(&source["repository"], &remotes).is_ok()
        })
    {
        source["acknowledgedRemoteMismatch"] = Value::Null;
    }
}

pub fn validate(project: &Value) -> Result<()> {
    let root = checked_root(project)?;
    if project["sourceRemoteKey"].is_string() || project["repository"]["cloneUrl"].is_string() {
        let remotes = remote_keys(root);
        if acknowledged_remote_mismatch(project, &remotes) {
            return Ok(());
        }
        match verified_repository_checkout(project, root, &remotes) {
            Some(true) => return Ok(()),
            Some(false) => return Err(PIN_MISMATCH.into()),
            None if pin_conflict(project, &remotes) => return Err(PIN_MISMATCH.into()),
            None => {}
        }
        check_link(&project["repository"], &remotes)?;
    }
    Ok(())
}

pub(crate) struct UploadHolds {
    source_ids: BTreeSet<String>,
    project_wide: bool,
}

impl UploadHolds {
    pub(crate) fn contains(&self, source_id: &Value) -> bool {
        source_id
            .as_str()
            .map_or(self.project_wide, |id| self.source_ids.contains(id))
    }
}

pub(crate) fn paused_upload_sources(project: &Value) -> UploadHolds {
    let mut holds = UploadHolds {
        source_ids: BTreeSet::new(),
        project_wide: false,
    };
    for source in registered_views(project).into_iter().filter(|source| {
        source["firstSyncWaiting"] == true
            || (source["path"].is_string()
                && (source["sourceRemoteKey"].is_string()
                    || source["repository"]["cloneUrl"].is_string())
                && validate(source).is_err())
    }) {
        if let Some(id) = source["sourceId"].as_str() {
            holds.source_ids.insert(id.to_owned());
            holds.project_wide |= source["mergedIntoSourceId"].is_null();
        }
    }
    holds
}

pub fn source_folder_state(source: &Value) -> &'static str {
    let mut view = source.clone();
    view["sourceRemoteKey"] = source["remoteKey"].clone();
    folder_state(&view)
}

pub(crate) fn connected_checkout_source<'a>(
    project: &'a Value,
    selected: &Value,
    root: &Path,
) -> Option<&'a Value> {
    let saved_conflict = selected["path"].as_str().map(Path::new) == Some(root)
        && source_folder_state(selected) == "repository-conflict";
    let mut candidates = project["sources"].as_array()?.iter().filter(|source| {
        is_active_source(source)
            && source["id"] != selected["id"]
            && source["path"]
                .as_str()
                .is_some_and(|path| saved_conflict || Path::new(path) == root)
            && same_saved_repository(selected, source)
            && source_folder_state(source) == "connected"
    });
    let found = candidates.next()?;
    candidates.next().is_none().then_some(found)
}

fn same_saved_repository(left: &Value, right: &Value) -> bool {
    match (
        left["repository"]["id"].as_str(),
        right["repository"]["id"].as_str(),
    ) {
        (Some(left), Some(right)) => left == right,
        _ => {
            left["remoteKey"].as_str().is_some_and(|pin| {
                right["remoteKey"] == pin
                    || linked_keys(&right["repository"])
                        .iter()
                        .any(|key| key == pin)
            }) || right["remoteKey"].as_str().is_some_and(|pin| {
                linked_keys(&left["repository"])
                    .iter()
                    .any(|key| key == pin)
            })
        }
    }
}

pub fn folder_state(source: &Value) -> &'static str {
    if !source["path"].is_string() {
        return "locate";
    }
    let Ok(root) = checked_root(source) else {
        return "reconnect";
    };
    if source["sourceRemoteKey"].is_string() || source["repository"]["cloneUrl"].is_string() {
        let remotes = remote_keys(root);
        if acknowledged_remote_mismatch(source, &remotes) {
            return "connected";
        }
        match verified_repository_checkout(source, root, &remotes) {
            Some(true) => return "connected",
            Some(false) => return "repository-conflict",
            None if pin_conflict(source, &remotes) => return "repository-conflict",
            None => {}
        }
        if check_link(&source["repository"], &remotes).is_err() {
            return "reconnect";
        }
    }
    "connected"
}

pub fn upgrade_identity(source: &mut Value) {
    let (Some(path), Some(expected)) = (source["path"].as_str(), source["folderIdentity"].as_str())
    else {
        return;
    };
    let root = Path::new(path);
    if !expected.starts_with("volume:")
        && indexer::folder_identity_matches(root, expected) == Ok(true)
    {
        if let Ok(identity) = indexer::folder_identity(root) {
            source["folderIdentity"] = json!(identity);
        }
    }
}

pub fn resource_id(project: &Value, kind: &str, path: &str) -> Result<String> {
    let id = project["id"].as_str().ok_or("Missing project")?;
    let namespace = project["sourceId"]
        .as_str()
        .filter(|source| *source != id)
        .map(|source| format!("{id}:{source}"))
        .unwrap_or(id.into());
    Ok(indexer::resource_id(&namespace, kind, path))
}

pub(crate) fn too_broad(root: &Path, home: Option<&Path>) -> Option<&'static str> {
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
    if (root.starts_with("/Volumes") && depth <= 3) || is_mount_root(root) {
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
        ]
        .iter()
        .any(|system| root == Path::new(system))
    {
        return Some("It is a system folder.");
    }
    None
}

#[cfg(target_os = "macos")]
fn is_mount_root(path: &Path) -> bool {
    use std::{
        ffi::{CString, OsStr},
        mem::MaybeUninit,
        os::unix::ffi::OsStrExt,
    };

    let Ok(name) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let mut stats = MaybeUninit::<libc::statfs>::uninit();
    if unsafe { libc::statfs(name.as_ptr(), stats.as_mut_ptr()) } != 0 {
        return false;
    }
    let stats = unsafe { stats.assume_init() };
    let mount: Vec<u8> = stats
        .f_mntonname
        .iter()
        .take_while(|&&byte| byte != 0)
        .map(|&byte| byte as u8)
        .collect();
    let mount = Path::new(OsStr::from_bytes(&mount));
    mount == path || mount.canonicalize().is_ok_and(|resolved| resolved == path)
}

#[cfg(not(target_os = "macos"))]
fn is_mount_root(path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return true;
    };
    fs::metadata(path)
        .and_then(|metadata| {
            let parent_meta = fs::metadata(parent)?;
            let device = crate::compat::path_identity(path, &metadata)?.0;
            let parent_device = crate::compat::path_identity(parent, &parent_meta)?.0;
            Ok(device != parent_device)
        })
        .unwrap_or(false)
}

fn home_folder() -> Option<PathBuf> {
    dirs::home_dir().and_then(|home| home.canonicalize().ok())
}

fn canonical(raw: &str) -> Result<PathBuf> {
    let root = PathBuf::from(raw)
        .canonicalize()
        .map_err(|e| format!("Cannot open folder: {e}"))?;
    if !root.is_dir() {
        return Err("Choose a folder".into());
    }
    Ok(root)
}

pub(crate) fn selectable_root(raw: &str) -> Result<PathBuf> {
    let root = canonical(raw)?;
    if let Some(reason) = too_broad(&root, home_folder().as_deref()) {
        return Err(format!(
            "{} can't be a source folder. {reason} Choose the project's own folder instead.",
            root.display()
        ));
    }
    Ok(root)
}

pub(crate) fn check_checkout_location(
    db: &rusqlite::Connection,
    project_id: &str,
    source_id: Option<&str>,
    root: &Path,
) -> Result<()> {
    let projects = db::rows(db, "SELECT value FROM projects", &[])?;
    match checkout_location_conflict(&projects, project_id, source_id, root) {
        Some(message) => Err(message.into()),
        None => Ok(()),
    }
}

pub(crate) fn checkout_location_conflict(
    projects: &[Value],
    project_id: &str,
    source_id: Option<&str>,
    root: &Path,
) -> Option<&'static str> {
    for project in projects {
        for view in registered_views(project) {
            let Some(path) = view["path"].as_str().map(Path::new) else {
                continue;
            };
            if project["id"] == project_id && path == root {
                if source_id.is_some_and(|id| view["sourceId"] != id) {
                    return Some("This folder is already connected to another source. Choose a different checkout.");
                }
            } else if root.starts_with(path) || path.starts_with(root) {
                return Some("A connected source folder already covers this location");
            }
        }
    }
    None
}

fn registration_id(sources: &[Value], pending: &Value, root: &Path) -> String {
    pending
        .as_array()
        .and_then(|items| {
            items.iter().find(|item| {
                item["path"] == json!(root)
                    && !sources
                        .iter()
                        .any(|source| source["id"] == item["id"] && !is_active_source(source))
            })
        })
        .and_then(|item| item["id"].as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().to_string())
}

pub(crate) fn preserve_removed_queue(
    db: &rusqlite::Connection,
    project: &str,
    source: &Value,
) -> Result<()> {
    let source_id = source["id"].as_str().ok_or("Missing source")?;
    let queued = db::rows(db, "SELECT json_object('id',id,'path',path,'value',json(value),'error',error) FROM outbox WHERE project=?1 AND (json_extract(value,'$.resource.sourceId')=?2 OR json_extract(value,'$.sourceId')=?2 OR EXISTS(SELECT 1 FROM resources r WHERE r.project=outbox.project AND r.id=json_extract(outbox.value,'$.resourceId') AND json_extract(r.value,'$.sourceId')=?2))", &[&project,&source_id])?;
    for entry in queued {
        let request_id = entry["id"].as_str().ok_or("Missing queued request")?;
        let resource = if entry["value"]["resource"].is_object() {
            entry["value"]["resource"].clone()
        } else if matches!(
            entry["path"].as_str(),
            Some("/v2/sessions/copy" | "/v2/sessions/resolve")
        ) {
            sync::queued_session_snapshot(db, &entry["value"])?
                .ok_or("The queued session selection is unavailable; local work was preserved")?
        } else {
            crate::governance::resource(
                db,
                entry["value"]["resourceId"]
                    .as_str()
                    .ok_or("Missing queued resource")?,
            )?
        };
        let binding = indexer::binding(
            db,
            resource["resourceId"].as_str().ok_or("Missing resource")?,
        )?;
        let receipt_key = format!("selected-share:{request_id}");
        let mut receipt = db::get(db, &receipt_key)?;
        let paths = if receipt["paths"].is_array() {
            &receipt["paths"]
        } else {
            &binding["paths"]
        };
        let id = Uuid::new_v5(
            &Uuid::NAMESPACE_URL,
            format!("removed-source:{project}:{source_id}:{request_id}").as_bytes(),
        )
        .to_string();
        let draft = json!({"id":id,"projectId":project,"resource":resource,"paths":paths,"status":"local","createdAt":db::now(),"sourceRemoval":{"sourceId":source_id,"removedAt":source["removedAt"],"queued":entry}});
        db.execute(
            "INSERT OR IGNORE INTO drafts VALUES(?,?,?)",
            rusqlite::params![id, project, draft.to_string()],
        )
        .map_err(|e| e.to_string())?;
        if entry["path"] == crate::selective_sharing::QUEUE_PATH && receipt.is_object() {
            receipt["status"] = json!("conflict");
            receipt["result"] = json!({"status":"conflict","reason":"source_removed","draftId":id,"message":"Source folder removed. The selected snapshot is kept in Changes on this Mac."});
            db::set(db, &receipt_key, &receipt)?;
        }
        db.execute("DELETE FROM outbox WHERE id=?", [request_id])
            .map_err(|e| e.to_string())?;
        sync::clear_session_copy(db, request_id)?;
    }
    for mut pending in db::rows(db, "SELECT json_object('key',key,'value',json(value)) FROM meta WHERE key LIKE 'env:%:pending:%' AND json_extract(value,'$.header.manifest.projectId')=?1 AND coalesce(json_extract(value,'$.header.manifest.sourceId'),?1)=?2", &[&project,&source_id])? {
        pending["value"]["sourceRemoval"] = json!({"sourceId":source_id,"removedAt":source["removedAt"]});
        db::set(db, pending["key"].as_str().ok_or("Missing ENV pending key")?, &pending["value"])?;
    }
    Ok(())
}

pub fn scan_project_folders(path: String) -> Result<Vec<Value>> {
    let parent = canonical(&path)?;
    let mut folders = Vec::new();
    for entry in fs::read_dir(parent).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            continue;
        }
        let root = entry.path();
        if !root.join(".git").exists() {
            continue;
        }
        folders.push(json!({"name":entry.file_name().to_string_lossy(),"path":root}));
        if folders.len() > 100 {
            return Err("More than 100 repositories found; select a smaller parent folder".into());
        }
    }
    folders.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(folders)
}

fn pin_candidate(project: &Value, source: &Value) -> Option<(String, Vec<String>)> {
    if !source["remoteKey"].is_null() || !source["removedAt"].is_null() {
        return None;
    }
    let view = source_view(project, source);
    let remotes = remote_keys(checked_root(&view).ok()?);
    check_link(&view["repository"], &remotes).ok()?;
    let keys = remotes.ok()?;
    let key = if let Some(url) = source["repository"]["cloneUrl"].as_str() {
        key_for_remote(url)?
    } else {
        keys.first()?.clone()
    };
    Some((key, keys))
}

pub(crate) async fn backfill_remote_pins<F: std::future::Future<Output = Result<Value>> + Send>(
    db: &mut rusqlite::Connection,
    capabilities: &Value,
    mut post_pin: impl FnMut(Value) -> F + Send,
) -> Result<()> {
    if capabilities["sourceRemoteKey"] != 1 {
        return Ok(());
    }
    let projects = db::rows(
        db,
        &format!("SELECT value FROM projects WHERE {}", projects::ACTIVE),
        &[],
    )?;
    let mut yield_to_foreground = false;
    for mut project in projects {
        let Some(mut sources) = project["sources"].as_array().cloned() else {
            continue;
        };
        for source in &mut sources {
            if projects::foreground_waiting()? {
                yield_to_foreground = true;
                break;
            }
            let Some(id) = source["id"].as_str() else {
                continue;
            };
            let Some((key, _)) = pin_candidate(&project, source) else {
                continue;
            };
            let body = pin_request(&project["id"], id, &key);
            let response =
                tokio::time::timeout(std::time::Duration::from_secs(5), post_pin(body)).await;
            match response {
                Ok(response) => match pin_receipt(response, id) {
                    Ok(pin) => {
                        source["remoteKey"] = json!(pin);
                        refresh_pin_verification(source, &Value::Null);
                    }
                    Err(error) => eprintln!("source repository pin deferred: {error}"),
                },
                Err(_) => {
                    eprintln!("source repository pin deferred: service timed out");
                    yield_to_foreground = true;
                    break;
                }
            }
        }
        if project["sources"].as_array() != Some(&sources) {
            let project_id = project["id"].as_str().ok_or("Missing project")?.to_owned();
            project["sources"] = json!(sources);
            db::upsert(db, "projects", &project_id, &project_id, &project)?;
        }
        if yield_to_foreground {
            break;
        }
    }
    Ok(())
}

pub(crate) async fn post_remote_pin(owner: &str, origin: &str, body: &Value) -> Result<Value> {
    sync::api_at(owner, origin, "POST", "/v2/projects/action", Some(body)).await
}

fn pin_request(project: &Value, source_id: &str, key: &str) -> Value {
    json!({"action":"set-source-remote","projectId":project,"sourceId":source_id,"remoteKey":key})
}

fn pin_receipt(receipt: Result<Value>, source_id: &str) -> Result<String> {
    let receipt = receipt?;
    if receipt["sourceId"] == source_id {
        if let Some(key) = receipt["remoteKey"].as_str() {
            return Ok(key.to_owned());
        }
    }
    Err("Invalid source repository pin response".into())
}

#[derive(Default)]
struct SourceCatalog {
    scope: Option<(String, String)>,
    recovery: bool,
    pinning: bool,
}

async fn refresh_pin_catalog(db: &mut rusqlite::Connection) -> Result<SourceCatalog> {
    let owner = db::get(db, "user")?;
    let config = db::get(db, "config")?;
    let (Some(owner), Some(origin)) = (owner.as_str(), config["apiUrl"].as_str()) else {
        return Ok(SourceCatalog::default());
    };
    let capabilities = sync::api_at(owner, origin, "GET", "/v2/projects/capabilities", None).await;
    let scope = Some((owner.to_owned(), origin.to_owned()));
    let Ok(capabilities) = capabilities else {
        // The capability request can fail even when repository verification
        // and registration are both reachable.
        return Ok(SourceCatalog {
            scope,
            recovery: true,
            pinning: false,
        });
    };
    let catalog = SourceCatalog {
        scope,
        recovery: capabilities["sourceRepositoryRecovery"] == 1,
        pinning: capabilities["sourceRemoteKey"] == 1,
    };
    if !catalog.pinning {
        return Ok(catalog);
    }
    match sync::api_at(owner, origin, "GET", projects::CATALOG_PATH, None).await {
        Ok(catalog) => projects::merge_catalog(db, &catalog)?,
        Err(error) if sync::service_error(&error) => {
            eprintln!("source repository catalog refresh deferred: {error}");
        }
        Err(error) => return Err(error),
    }
    Ok(catalog)
}

pub async fn connect_project_sources(
    id: String,
    paths: Vec<String>,
    source_id: Option<String>,
) -> Result<bool> {
    let result = connect_sources_with_options(
        id,
        paths,
        source_id,
        None,
        None,
        FirstSync::AfterDelay,
        FolderOptions {
            allow_remote_mismatch: true,
            ..FolderOptions::default()
        },
    )
    .await;
    if result.is_ok() {
        crate::onboarding::discovery::invalidate_cache();
    }
    result
}
pub(crate) async fn connect_sources(
    id: String,
    paths: Vec<String>,
    source_id: Option<String>,
    context: Option<(&str, &str)>,
    sharing: Option<projects::Sharing>,
    first_sync: FirstSync,
) -> Result<bool> {
    connect_sources_with_options(
        id,
        paths,
        source_id,
        context,
        sharing,
        first_sync,
        FolderOptions::default(),
    )
    .await
}

#[derive(Default)]
pub(crate) struct FolderOptions {
    pub remember_github: bool,
    pub separate_on_unavailable: bool,
    pub allow_remote_mismatch: bool,
}

pub(crate) async fn connect_sources_with_options(
    id: String,
    paths: Vec<String>,
    source_id: Option<String>,
    context: Option<(&str, &str)>,
    sharing: Option<projects::Sharing>,
    first_sync: FirstSync,
    options: FolderOptions,
) -> Result<bool> {
    if paths.is_empty() || paths.len() > 100 || (source_id.is_some() && paths.len() != 1) {
        return Err("Choose between 1 and 100 source folders".into());
    }
    let lock =
        tokio::task::spawn_blocking(|| projects::wait_for_lock(std::time::Duration::from_secs(30)))
            .await
            .map_err(|error| error.to_string())??;
    connect_sources_locked(
        id, paths, source_id, context, sharing, None, first_sync, lock, options,
    )
    .await
}

fn check_connection_scope(context: Option<(&str, &str)>) -> Result<()> {
    if let Some((user, service)) = context {
        let db = db::open()?;
        if db::get(&db, "user")? != user || db::get(&db, "config")?["apiUrl"] != service {
            return Err("Account or service changed; reopen repository setup".into());
        }
    }
    Ok(())
}

pub(crate) struct CloneBinding<'a> {
    pub repository_id: &'a str,
    pub revision: u64,
    pub checkout: Option<(&'a str, &'a str)>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn connect_sources_locked(
    id: String,
    paths: Vec<String>,
    source_id: Option<String>,
    context: Option<(&str, &str)>,
    sharing: Option<projects::Sharing>,
    binding: Option<CloneBinding<'_>>,
    first_sync: FirstSync,
    _lock: fs::File,
    options: FolderOptions,
) -> Result<bool> {
    check_connection_scope(context)?;
    let mut db = db::open()?;
    let roots = paths
        .iter()
        .map(|path| selectable_root(path))
        .collect::<Result<Vec<_>>>()?;
    let catalog = refresh_pin_catalog(&mut db).await?;
    let recovery = catalog.recovery;
    let identity_scope = catalog.scope.as_ref();
    let pin_scope = identity_scope.filter(|_| catalog.pinning);
    check_connection_scope(context)?;
    let mut project = crate::governance::project(&db, &id)?;
    let pending_key = format!("source-registration:{id}");
    let pending = db::get(&db, &pending_key)?;
    let mut sources = project["sources"]
        .as_array()
        .cloned()
        .ok_or("Refresh this project or run the project-source migration")?;
    if source_id.as_ref().is_some_and(|id| {
        sources
            .iter()
            .any(|source| source["id"] == *id && !source["removedAt"].is_null())
    }) {
        return Err("This source folder was removed from the project".into());
    }
    if source_id.as_ref().is_some_and(|id| {
        sources
            .iter()
            .any(|source| source["id"] == *id && !source["mergedIntoSourceId"].is_null())
    }) {
        return Err("This source was merged. Connect the surviving source.".into());
    }
    if let Some(binding) = &binding {
        let same_link = sources.iter().any(|source| {
            source["id"].as_str() == source_id.as_deref()
                && crate::repositories::binding_matches(
                    source,
                    binding.repository_id,
                    binding.revision,
                )
        });
        if !same_link {
            return Err("Repository link changed. Review this source before connecting.".into());
        }
    }
    let mut used = BTreeSet::new();
    for root in &roots {
        if !used.insert(root.clone()) {
            return Err("The same folder was selected more than once".into());
        }
        check_checkout_location(&db, &id, source_id.as_deref(), root)?;
        if roots
            .iter()
            .any(|other| other != root && (root.starts_with(other) || other.starts_with(root)))
        {
            return Err("Choose independent folders; selected folders overlap".into());
        }
    }
    let mut additions = Vec::new();
    let mut newly_connected = Vec::new();
    let mut relocated = Vec::new();
    let mut old_roots = Vec::new();
    let mut selected = BTreeSet::new();
    let single_folder = roots.len() == 1;
    for root in roots {
        let name = root
            .file_name()
            .ok_or("Choose a named folder")?
            .to_string_lossy()
            .to_string();
        let mut remote = remote_keys(&root);
        let existing = if let Some(source_id) = source_id.as_deref() {
            Some(
                sources
                    .iter()
                    .position(|source| source["id"] == source_id && is_active_source(source))
                    .ok_or("Repository no longer belongs to this project; refresh and try again")?,
            )
        } else {
            let local = checkout_source_match(&sources, &root, &remote);
            let allow_separate = options.separate_on_unavailable && project["role"] == "owner";
            let matched = if recovery
                && !matches!(local, Ok(CheckoutSourceMatch::Existing(_)))
                && sources.iter().any(|source| {
                    is_active_source(source) && source["repository"]["id"].is_string()
                }) {
                if let Some((owner, origin)) = identity_scope {
                    match recovery::matching_source((owner, origin), &id, &root).await {
                        Ok(Some(matched)) => Some(sources.iter().position(|source| {
                            is_active_source(source)
                                && source["id"] == matched
                                && source["repository"]["id"].is_string()
                        }).ok_or("The matching source changed. Refresh the project before connecting.")?),
                        Ok(None) => None,
                        Err(_) if allow_separate && matches!(local,
                            Ok(CheckoutSourceMatch::New | CheckoutSourceMatch::DifferentNamedRepository(_))) => None,
                        Err(error) => return Err(error),
                    }
                } else {
                    None
                }
            } else {
                None
            };
            match matched {
                Some(index) => Some(index),
                None => match local? {
                    CheckoutSourceMatch::Existing(index) => Some(index),
                    CheckoutSourceMatch::New
                        if single_folder
                            && options.allow_remote_mismatch
                            && project["role"] != "owner" =>
                    {
                        let mut unconnected = sources.iter().enumerate().filter(|(_, source)| {
                            is_active_source(source) && source["path"].is_null()
                        });
                        match (unconnected.next(), unconnected.next()) {
                            (Some((index, _)), None) => Some(index),
                            _ => None,
                        }
                    }
                    CheckoutSourceMatch::New => None,
                    CheckoutSourceMatch::DifferentNamedRepository(_) if allow_separate => None,
                    CheckoutSourceMatch::DifferentNamedRepository(_)
                        if options.allow_remote_mismatch && project["role"] != "owner" =>
                    {
                        sources.iter().position(|source| {
                            is_active_source(source)
                                && source["name"] == name
                                && source["path"].is_null()
                        })
                    }
                    CheckoutSourceMatch::DifferentNamedRepository(message) => return Err(message),
                },
            }
        };
        let index = if let Some(index) = existing {
            index
        } else {
            let source_id = registration_id(&sources, &pending, &root);
            let source = json!({"id":source_id,"name":name});
            additions.push(source.clone());
            sources.push(source);
            sources.len() - 1
        };
        if !selected.insert(index) {
            return Err("Choose one checkout per source on this Mac".into());
        }
        let source = &mut sources[index];
        let identity = indexer::folder_identity(&root)?;
        let unchanged = source["path"]
            .as_str()
            .is_some_and(|path| Path::new(path) == root)
            && source["folderIdentity"] == identity
            && !(binding.is_some() && source["acknowledgedRemoteMismatch"].is_object())
            && validate(&source_view(&project, source)).is_ok();
        let moved = source["path"].as_str().is_some_and(|path| {
            Path::new(path) != root
                || source["folderIdentity"]
                    .as_str()
                    .is_some_and(|old| old != identity)
                || source["verifiedRepositoryCheckout"]["gitIdentity"]
                    .as_str()
                    .is_some_and(|old| {
                        !github_checkout_identity(&root).is_ok_and(|current| current == old)
                    })
        });
        if !unchanged {
            source["verifiedRepositoryCheckout"] = Value::Null;
            source["acknowledgedRemoteMismatch"] = Value::Null;
        }
        let clone_checkout = binding
            .as_ref()
            .and_then(|binding| binding.checkout)
            .filter(|(key, identity)| {
                remote
                    .as_ref()
                    .is_ok_and(|keys| keys.iter().any(|remote| remote == *key))
                    && github_checkout_identity(&root).is_ok_and(|current| current == *identity)
            });
        if recovery && source["repository"]["id"].is_string() && !unchanged {
            if let Some((key, identity)) = clone_checkout {
                remember_verified_checkout(source, &root, key, identity)?;
            } else {
                let unavailable =
                    "Couldn’t verify this checkout yet. Retry, or choose another folder.";
                let (owner, origin) = identity_scope.ok_or(unavailable)?;
                match github_checkout_identity(&root) {
                    Ok(git_identity) => {
                        let verified =
                            recovery::verify((owner, origin), &id, source, &root, None).await?;
                        match verified["state"].as_str() {
                            Some("verified") => {
                                remote = remote_keys(&root);
                                recovery::apply_verified(
                                    source,
                                    &verified,
                                    remote.as_ref().map_err(Clone::clone)?,
                                    &root,
                                    &git_identity,
                                )?;
                                if indexer::folder_identity(&root)? != identity {
                                    return Err(SOURCE_UNAVAILABLE.into());
                                }
                            }
                            Some("different") if options.allow_remote_mismatch => {
                                if let Ok(keys) = remote.as_ref() {
                                    record_remote_mismatch(
                                        source,
                                        &root,
                                        keys,
                                        verified["checkoutRemote"].as_str(),
                                    );
                                }
                            }
                            Some("different") => return Err(PIN_MISMATCH.into()),
                            _ => return Err(unavailable.into()),
                        }
                    }
                    Err(_) if options.allow_remote_mismatch => {
                        if let Ok(keys) = remote.as_ref() {
                            record_remote_mismatch(source, &root, keys, None);
                        }
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        let verified = verified_repository_checkout(source, &root, &remote) == Some(true);
        if !verified && !unchanged {
            let has_remote_binding =
                source["remoteKey"].is_string() || source["repository"]["cloneUrl"].is_string();
            let pin_ok = check_pin(source, &remote);
            let link_ok = check_link(&source["repository"], &remote);
            if pin_ok.is_err() || link_ok.is_err() {
                if options.allow_remote_mismatch && has_remote_binding {
                    if let Ok(keys) = remote.as_ref() {
                        if !acknowledged_remote_mismatch(source, &remote) {
                            record_remote_mismatch(source, &root, keys, None);
                        }
                    } else {
                        pin_ok?;
                        link_ok?;
                    }
                } else {
                    pin_ok?;
                    link_ok?;
                }
            }
            if moved && !current_repository_remote(source, &remote) {
                return Err("Disconnect this folder before moving an unverified source.".into());
            }
        }
        if let Some(path) = source["path"].as_str().filter(|_| moved) {
            old_roots.push((
                PathBuf::from(path),
                source["folderIdentity"].as_str().map(str::to_owned),
            ));
        }
        if let Some(source_id) = source["id"].as_str() {
            if source["path"].is_null() {
                newly_connected.push(source_id.to_owned());
            } else if moved {
                relocated.push(source_id.to_owned());
            }
        }
        source["path"] = json!(root);
        source["folderIdentity"] = json!(identity);
    }
    for source in &sources {
        if source["path"]
            .as_str()
            .is_some_and(|path| used.contains(Path::new(path)))
        {
            validate(&source_view(&project, source))?;
        }
    }
    check_connection_scope(context)?;
    if !additions.is_empty() {
        db::set(
            &db,
            &pending_key,
            &json!(sources
                .iter()
                .filter(|source| additions
                    .iter()
                    .any(|addition| addition["id"] == source["id"]))
                .collect::<Vec<_>>()),
        )?;
        let body = json!({"projectId":id,"sources":additions});
        if let Some((user, service)) = context {
            sync::api_at(user, service, "POST", "/v2/projects/sources", Some(&body)).await?;
        } else {
            sync::api("POST", "/v2/projects/sources", Some(&body)).await?;
        }
        check_connection_scope(context)?;
    }
    for source in &mut sources {
        if source["path"]
            .as_str()
            .is_some_and(|path| used.contains(Path::new(path)))
        {
            refresh_pin_verification(source, &Value::Null);
        }
    }
    for source in &sources {
        if let Some(path) = source["path"]
            .as_str()
            .filter(|path| used.contains(Path::new(path)))
        {
            native::Hooks::install_for_connection(Path::new(path))?;
        }
    }
    project["sources"] = json!(sources);
    let previous_sharing = project["sharing"].clone();
    if let Some(sharing) = sharing {
        project["sharing"] = json!(sharing);
    }
    project
        .as_object_mut()
        .ok_or("Invalid project")?
        .remove("path");
    project
        .as_object_mut()
        .ok_or("Invalid project")?
        .remove("folderIdentity");
    let pin = match (pin_scope, newly_connected.as_slice()) {
        (Some((owner, origin)), [source_id]) if used.len() == 1 => project["sources"]
            .as_array()
            .and_then(|sources| sources.iter().position(|source| source["id"] == *source_id))
            .map(|index| {
                (
                    index,
                    owner,
                    origin,
                    options.remember_github
                        && recovery
                        && project["role"] == "owner"
                        && additions.iter().any(|source| source["id"] == *source_id),
                )
            }),
        _ => None,
    };
    if let Some((index, owner, origin, remember)) = pin.filter(|_| first_sync == FirstSync::Now) {
        // A linked-worktree poll can see the attachment as soon as it is saved.
        verify_connection_pin(
            &mut project,
            index,
            owner,
            origin,
            remember,
            options.allow_remote_mismatch,
        )
        .await?;
        check_connection_scope(context)?;
    }
    {
        let tx = db.transaction().map_err(|error| error.to_string())?;
        db::upsert(&tx, "projects", &id, &id, &project)?;
        db::set(&tx, &pending_key, &Value::Null)?;
        for source in &relocated {
            forget_source_bindings(&tx, &id, source)?;
        }
        if newly_connected.is_empty() {
            SyncQueue::request(&tx, &id, Priority::User, "project")?;
        } else if first_sync == FirstSync::Now {
            db::set(&tx, &format!("firstScan:{id}"), &Value::Null)?;
            for source in &newly_connected {
                clear_sync_after(&tx, &id, source)?;
            }
            SyncQueue::request(&tx, &id, Priority::User, "new folder")?;
        } else {
            let at = chrono::Utc::now().timestamp_millis() + NEW_FOLDER_DELAY_MS;
            db::set(&tx, &format!("firstScan:{id}"), &Value::Null)?;
            for source in &newly_connected {
                db::set(&tx, &sync_after_key(&id, source), &json!(at))?;
            }
            SyncQueue::request_at(&tx, &id, Priority::User, "new folder", at)?;
        }
        if pin_scope.is_some() && !newly_connected.is_empty() {
            SyncQueue::request(
                &tx,
                crate::sync_queue::WORKSPACE,
                Priority::User,
                "source repository pin",
            )?;
        }
        tx.commit().map_err(|error| error.to_string())?;
    }
    for (root, identity) in &old_roots {
        remove_unused_hooks(&db, root, identity.as_deref());
    }

    if let Some((index, owner, origin, remember)) =
        pin.filter(|_| first_sync == FirstSync::AfterDelay)
    {
        finish_connection_pin(
            &mut db,
            &mut project,
            index,
            previous_sharing,
            (owner, origin),
            remember,
            options.allow_remote_mismatch,
        )
        .await?;
    }
    Ok(!newly_connected.is_empty())
}

async fn verify_connection_pin(
    project: &mut Value,
    index: usize,
    owner: &str,
    origin: &str,
    remember: bool,
    allow_remote_mismatch: bool,
) -> Result<bool> {
    let Some((key, keys)) = pin_candidate(project, &project["sources"][index]) else {
        return Ok(false);
    };
    let source_id = project["sources"][index]["id"]
        .as_str()
        .ok_or("Missing source")?;
    let body = pin_request(&project["id"], source_id, &key);
    match pin_receipt(post_remote_pin(owner, origin, &body).await, source_id) {
        Ok(pin) => {
            let project_id = project["id"].as_str().ok_or("Missing project")?.to_owned();
            let source = &mut project["sources"][index];
            let matches = matches_pin(&pin, &source["repository"], &keys);
            source["remoteKey"] = json!(pin);
            if matches {
                if remember && source["repository"].is_null() {
                    let registered = tokio::time::timeout(
                        std::time::Duration::from_secs(5),
                        recovery::remember_new_source((owner, origin), &project_id, source),
                    )
                    .await;
                    if !registered.is_ok_and(|result| result.is_ok()) {
                        eprintln!("GitHub repository identity not yet recorded");
                    }
                }
                refresh_pin_verification(source, &Value::Null);
                Ok(true)
            } else if allow_remote_mismatch {
                if let Some(root) = source["path"].as_str().map(std::path::PathBuf::from) {
                    record_remote_mismatch(source, &root, &keys, None);
                }
                refresh_pin_verification(source, &Value::Null);
                Ok(true)
            } else {
                Err(PIN_MISMATCH.into())
            }
        }
        Err(error) if error.starts_with("409:") || error.starts_with("403:") => Err(error),
        Err(error) => {
            eprintln!("source repository pin deferred: {error}");
            Ok(false)
        }
    }
}

async fn finish_connection_pin(
    db: &mut rusqlite::Connection,
    project: &mut Value,
    index: usize,
    previous_sharing: Value,
    (owner, origin): (&str, &str),
    remember: bool,
    allow_remote_mismatch: bool,
) -> Result<()> {
    let result = verify_connection_pin(
        project,
        index,
        owner,
        origin,
        remember,
        allow_remote_mismatch,
    )
    .await;
    if matches!(result, Ok(false)) {
        return Ok(());
    }
    let project_id = project["id"].as_str().ok_or("Missing project")?.to_owned();
    let tx = db.transaction().map_err(|error| error.to_string())?;
    if result.is_err() {
        let source = &mut project["sources"][index];
        source["path"] = Value::Null;
        source["folderIdentity"] = Value::Null;
        source["verifiedRemoteKey"] = Value::Null;
        clear_sync_after(
            &tx,
            &project_id,
            source["id"].as_str().ok_or("Missing source")?,
        )?;
        project["sharing"] = previous_sharing;
    }
    db::upsert(&tx, "projects", &project_id, &project_id, project)?;
    tx.commit().map_err(|error| error.to_string())?;
    result.map(|_| ())
}

pub(crate) const OUTBOX_SOURCE: &str = "coalesce(
    json_extract(o.value,'$.resource.sourceId'),
    json_extract(o.value,'$.sourceId'),
    json_extract(o.value,'$.sourceSnapshot.sourceId'),
    (SELECT json_extract(r.value,'$.sourceId') FROM resources r WHERE r.project=o.project AND r.id=json_extract(o.value,'$.resourceId')),
    (SELECT json_extract(b.value,'$.base.sourceId') FROM bindings b WHERE b.project=o.project AND b.id=json_extract(o.value,'$.resourceId'))
)";

pub(crate) fn queued_for_source(
    db: &rusqlite::Connection,
    project: &str,
    source: &str,
) -> Result<i64> {
    db.query_row(
        &format!(
            "SELECT count(*) FROM outbox o WHERE o.project=?1 AND coalesce({OUTBOX_SOURCE},?2)=?2"
        ),
        [project, source],
        |row| row.get(0),
    )
    .map_err(|e| e.to_string())
}

fn forget_source_bindings(db: &rusqlite::Connection, project: &str, source: &str) -> Result<()> {
    db.execute(
        &format!(
            "DELETE FROM bindings WHERE project=? AND json_extract(value,'$.base.sourceId')=?{}",
            crate::pi_sessions::KEEP_COPY_BINDINGS
        ),
        [project, source],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Removes Orka's hooks from a folder a source has left, unless a connected source still uses it.
/// The disconnect is already saved, so a failure here is only logged.
pub(crate) fn remove_unused_hooks(db: &rusqlite::Connection, root: &Path, identity: Option<&str>) {
    let cleanup = || -> Result<()> {
        let root = root.canonicalize().map_err(|error| error.to_string())?;
        if let Some(identity) = identity {
            if !indexer::folder_identity_matches(&root, identity)? {
                return Ok(());
            }
        }
        if !folder_in_use(db, &root)? && !db::has_other_connected_cache(db)? {
            native::Hooks::uninstall(&root)?;
        }
        Ok(())
    };
    if let Err(error) = cleanup() {
        eprintln!("Kept hooks in {}: {error}", root.display());
    }
}

fn folder_in_use(db: &rusqlite::Connection, root: &Path) -> Result<bool> {
    let saved = db::rows(db, "SELECT value FROM projects", &[])?
        .iter()
        .flat_map(views)
        .filter_map(|view| {
            view["path"]
                .as_str()
                .and_then(|path| fs::canonicalize(path).ok())
        })
        .any(|path| path == root);
    if saved {
        return Ok(true);
    }
    // A connected main checkout also maintains hooks in its linked worktrees, at the matching
    // folder only. Same rule as worktree reconcile.
    let sources = crate::worktrees::active_sources(db)?;
    let home = crate::worktrees::home()?;
    Ok(crate::worktrees::Resolver::new(&sources, &home)
        .resolve(root)
        .and_then(|route| {
            let source = Path::new(route.source["path"].as_str()?)
                .canonicalize()
                .ok()?;
            Some(route.equivalent == source)
        })
        .unwrap_or(false))
}

pub async fn disconnect_project_source(id: String, source_id: String) -> Result<()> {
    let _lock = projects::wait_for_lock_async(projects::FOREGROUND_LOCK_WAIT).await?;
    let db = db::open()?;
    let mut project = crate::governance::project(&db, &id)?;
    let source = project["sources"]
        .as_array_mut()
        .and_then(|sources| sources.iter_mut().find(|source| source["id"] == source_id))
        .ok_or("Repository not found")?;
    match queued_for_source(&db, &id, &source_id)? {
        0 => {}
        1 => return Err("This folder has 1 change waiting to upload. Let it sync, then disconnect the folder.".into()),
        count => return Err(format!("This folder has {count} changes waiting to upload. Let them sync, then disconnect the folder.")),
    }
    let root = source["path"].as_str().map(PathBuf::from);
    let identity = source["folderIdentity"].as_str().map(str::to_owned);
    source["path"] = Value::Null;
    source["folderIdentity"] = Value::Null;
    source["verifiedRemoteKey"] = Value::Null;
    source["verifiedRepositoryCheckout"] = Value::Null;
    source["acknowledgedRemoteMismatch"] = Value::Null;
    db::upsert(&db, "projects", &id, &id, &project)?;
    clear_sync_after(&db, &id, &source_id)?;
    forget_source_bindings(&db, &id, &source_id)?;
    crate::onboarding::discovery::invalidate_cache();
    if let Some(root) = root {
        remove_unused_hooks(&db, &root, identity.as_deref());
    }
    Ok(())
}

#[cfg(test)]
mod folder_state_tests {
    use super::*;

    #[test]
    fn removed_registration_ids_are_never_reused_for_the_same_folder() {
        let root = Path::new("/fixture/repository");
        let pending = json!([{"id":"removed-id","path":root}]);
        let removed = vec![json!({"id":"removed-id","removedAt":"2026-11-13T00:00:00Z"})];
        let next = registration_id(&removed, &pending, root);
        assert_ne!(next, "removed-id");
        assert!(Uuid::parse_str(&next).is_ok());
        assert_eq!(
            registration_id(&[json!({"id":"removed-id"})], &pending, root),
            "removed-id"
        );
    }

    #[test]
    fn whole_disks_accounts_and_system_areas_are_refused_as_source_folders() {
        let home = Path::new("/Users/alex");
        for broad in [
            "/",
            "/Users",
            "/Users/alex",
            "/Users/alex/Library",
            "/Users/alex/Library/Application Support",
            "/Volumes/Backup",
            "/System/Library",
            "/Library",
            "/Applications",
            "/private",
            "/private/etc",
            "/private/var",
        ] {
            assert!(too_broad(Path::new(broad), Some(home)).is_some(), "{broad}");
        }
        for project in [
            "/Users/alex/code/api",
            "/Users/alex/Documents/notes",
            "/Volumes/Backup/code/api",
            "/private/var/folders/xy/T/fixture",
            "/Users/sam/code/api",
        ] {
            assert_eq!(too_broad(Path::new(project), Some(home)), None, "{project}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn canonical_system_aliases_and_mounts_outside_volumes_are_refused() {
        for alias in ["/etc", "/var", "/dev"] {
            let root = canonical(alias).unwrap();
            assert!(too_broad(&root, None).is_some(), "{alias}: {root:?}");
        }
        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        assert_eq!(too_broad(&root, None), None);
    }

    #[test]
    fn folder_states_follow_native_path_and_identity_validation() {
        let root = std::env::temp_dir().join(format!("orka-folder-state-{}", Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let source = json!({"path":root,"folderIdentity":indexer::folder_identity(&root).unwrap()});
        assert_eq!(folder_state(&json!({"path":null})), "locate");
        assert_eq!(folder_state(&source), "connected");
        let mut replaced = source.clone();
        replaced["folderIdentity"] = json!("unrecognized-folder-identity");
        assert_eq!(folder_state(&replaced), "reconnect");
        fs::remove_dir(&root).unwrap();
        assert_eq!(folder_state(&source), "reconnect");
    }
}
