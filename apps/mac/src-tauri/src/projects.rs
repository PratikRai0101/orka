use crate::{
    db::{self, Result},
    governance::DetachProject,
    host::Progress,
    sync,
    sync_queue::{Priority, SyncQueue},
};
use fs2::FileExt;
use rusqlite::{Connection, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs::{File, OpenOptions},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

pub const ACTIVE: &str = "coalesce(json_extract(value,'$.revoked'),0)=0 AND coalesce(json_extract(value,'$.hidden'),0)=0 AND json_extract(value,'$.archivedAt') IS NULL AND json_extract(value,'$.deletedAt') IS NULL";
pub const CAPTURE_ONLY: &str = "coalesce(json_extract(value,'$.revoked'),0)=0 AND coalesce(json_extract(value,'$.hidden'),0)=0 AND json_extract(value,'$.detachedAt') IS NULL AND coalesce(json_extract(value,'$.purged'),0)=0 AND json_extract(value,'$.deletedAt') IS NOT NULL AND julianday(json_extract(value,'$.purgeAfter')) IS NOT NULL";
pub static CAPTURABLE: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| format!("(({ACTIVE}) OR ({CAPTURE_ONLY}))"));
pub const CATALOG_PATH: &str = "/v2/projects?includeArchived=true&projectLifecycle=1";

pub(crate) fn require_soft_delete(capabilities: &Value) -> Result<()> {
    if capabilities["softDelete"] != 1 {
        return Err("This service does not support recoverable project deletion. Update the server and try again.".into());
    }
    Ok(())
}

pub fn display_name(project: &Value) -> Option<&str> {
    if project["role"] == "owner" {
        return project["name"].as_str();
    }
    project["localName"].as_str().or(project["name"].as_str())
}

fn set_local_name(db: &Connection, id: &str, name: &Value) -> Result<()> {
    let name = if name.is_null() {
        Value::Null
    } else {
        let name = name.as_str().ok_or("Enter a project name")?.trim();
        if name.is_empty() || name.encode_utf16().count() > 100 {
            return Err("Enter a project name from 1 to 100 characters".into());
        }
        json!(name)
    };
    let changed = db.execute(
        &format!("UPDATE projects SET value=json_set(value,'$.localName',json(?)) WHERE id=? AND {ACTIVE}"),
        rusqlite::params![name.to_string(), id],
    ).map_err(|e| e.to_string())?;
    if changed == 0 {
        return Err("Project is removed, archived, or unavailable".into());
    }
    Ok(())
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Sharing {
    memory: bool,
    skill: bool,
    session: bool,
    plan: bool,
    #[serde(default, rename = "env", skip_serializing)]
    _retired_env: bool,
}

impl Sharing {
    pub fn new_project() -> Self {
        Self {
            memory: true,
            skill: true,
            ..Self::default()
        }
    }
}

pub fn sharing_allowed(project: &Value, kind: &str) -> bool {
    if !matches!(kind, "memory" | "skill" | "session" | "plan") {
        return false;
    }
    project["sharing"].is_null() || project["sharing"][kind] == true
}

pub fn require_sharing(db: &Connection, id: &str, kind: &str) -> Result<()> {
    active(db, id)?;
    let project = db::rows(db, "SELECT value FROM projects WHERE id=?", &[&id])?
        .into_iter()
        .next()
        .ok_or("Project not found")?;
    if !sharing_allowed(&project, kind) {
        return Err(format!(
            "Sharing for {kind} is off on this Mac. Enable it in Settings → Project sharing."
        ));
    }
    Ok(())
}

pub fn require_capture(db: &Connection, id: &str, kind: &str) -> Result<()> {
    let project = db::rows(
        db,
        &format!("SELECT value FROM projects WHERE id=? AND {CAPTURE_ONLY}"),
        &[&id],
    )?
    .into_iter()
    .next()
    .ok_or("Project can no longer be restored; local changes are not captured")?;
    if !sharing_allowed(&project, kind) {
        return Err(format!(
            "Sharing for {kind} is off on this Mac. Enable it in Settings → Project sharing."
        ));
    }
    Ok(())
}

pub(crate) trait ProjectLifecycle {
    fn require_no_pending_work(&self, project: &str, purging: bool, action: &str) -> Result<()>;
    fn mark_deleted(&self, project: &str, receipt: &Value) -> Result<()>;
    fn purge_local(&self, project: &str) -> Result<()>;
    fn leave(&self, project: &str) -> Result<()>;
}

impl ProjectLifecycle for Connection {
    fn require_no_pending_work(&self, project: &str, purging: bool, action: &str) -> Result<()> {
        let (queued, retained): (bool, bool) = self.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM outbox WHERE project=?1 AND NOT (
                    ?2 AND path='/v2/sync/push' AND error IS NULL AND EXISTS (
                        SELECT 1 FROM meta marker JOIN projects ON projects.id=outbox.project
                        WHERE marker.key='heldCapture:'||outbox.id
                        AND json_extract(marker.value,'$.projectId')=outbox.project
                        AND json_extract(marker.value,'$.heldCapture')=1
                        AND json_extract(marker.value,'$.deletedAt')=json_extract(projects.value,'$.deletedAt')
                        AND NOT EXISTS (SELECT 1 FROM meta WHERE key='sessionOutboxRedaction:'||outbox.id)
                    )
                )
            ), EXISTS(
                SELECT 1 FROM meta WHERE key LIKE 'env:%:pending:%'
                AND json_extract(value,'$.header.manifest.projectId')=?1
                AND json_extract(value,'$.sourceRemoval') IS NULL
            )",
            rusqlite::params![project, purging],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|e| e.to_string())?;
        if retained {
            return Err("To preserve encrypted publications from an older version, Thencee has blocked this action. The encrypted data remains on this device.".into());
        }
        if queued {
            return Err(format!("Sync queued changes before {action}."));
        }
        Ok(())
    }

    fn mark_deleted(&self, project: &str, receipt: &Value) -> Result<()> {
        let Some(mut saved) = db::rows(self, "SELECT value FROM projects WHERE id=?", &[&project])?
            .into_iter()
            .next()
        else {
            return Ok(());
        };
        saved["deletedAt"] = receipt["deletedAt"]
            .as_str()
            .map_or_else(|| json!(db::now()), |at| json!(at));
        saved["archivedAt"] = receipt["archivedAt"]
            .as_str()
            .map_or_else(|| saved["deletedAt"].clone(), |at| json!(at));
        if receipt["purgeAfter"].is_string() {
            saved["purgeAfter"] = receipt["purgeAfter"].clone();
        }
        saved["lifecycleRevision"] = receipt["lifecycleRevision"].clone();
        db::upsert(self, "projects", project, project, &saved)
    }

    fn purge_local(&self, project: &str) -> Result<()> {
        self.detach_project(project)?;
        let has_local_work: bool = self
            .query_row(
                &format!("SELECT EXISTS(
                SELECT 1 FROM projects WHERE projects.id=?1 AND json_extract(projects.value,'$.purgeAfter') IS NOT NULL
                AND (EXISTS(SELECT 1 FROM drafts WHERE drafts.project=projects.id AND json_extract(drafts.value,'$.status')='local')
                    OR EXISTS(SELECT 1 FROM bindings WHERE bindings.project=projects.id AND json_extract(value,'$.base.source')='pi'{}))
            )", crate::pi_sessions::COPY_BINDING),
                [project],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if has_local_work {
            self.execute(
                "UPDATE projects SET value=json_set(value,'$.purged',json('true'),'$.purgeAfter',NULL) WHERE id=?",
                [project],
            ).map_err(|error| error.to_string())?;
            return Ok(());
        }
        remove_local(self, project)
    }

    fn leave(&self, project: &str) -> Result<()> {
        self.detach_project(project)
    }
}

pub fn queued_kind<'a>(path: &str, input: &'a Value) -> &'a str {
    queued_resource_kind(path, &input["resource"])
}

pub(crate) fn queued_resource_kind<'a>(path: &str, resource: &'a Value) -> &'a str {
    if matches!(path, "/v2/sessions/copy" | "/v2/sessions/resolve") {
        "session"
    } else {
        resource["kind"].as_str().unwrap_or("")
    }
}

// Orka's file locks, in the order an operation takes them. Nothing waits for a
// lock while it holds one later in this list, so the app, the sync worker and
// assistants' tools can't deadlock. Each is in the profile's data folder,
// except the sync slot, which all profiles share.
//
// 1. `sync-slot.lock`: the one sync that runs at a time, across profiles.
// 2. `workspace-waiters.lock`: held shared by one of the app's own operations
//    while it waits for the whole workspace, by [`wait_for_lock`], so that
//    syncs yield to it. Assistants' tools and connector registrations wait
//    without it, so a running sync doesn't stop for them.
// 3. `workspace.lock`: exclusive for work on the whole workspace, such as an
//    account-wide sync or an account or service change. Shared for work that
//    needs the account and service to stay the same, such as one project's
//    sync or a connector registration.
// 4. `project-<digest>.lock`: one project's sync or local work, taken only
//    with the workspace held shared, by [`try_lock_scope`].
// 5. `auth-refresh.lock`: a token refresh, and the Keychain session changes
//    that must not land in the middle of one.
// 6. `plugin-connection.lock`: connector sessions and approvals.
//
// SQLite's write lock comes last. Work that holds only its project keeps its
// write transactions short, since other projects' syncs wait for them.
//
// Outside syncs, an operation holds no lock across a request to the service
// when it can read what it needs first and check the binding or account again
// afterwards. Work that records what the service answers keeps its lock while
// it waits. A share, for one, keeps its project, or the sync it requested
// could send the same item too.
fn lock_file(name: &str) -> Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(db::root()?.join(name))
        .map_err(|e| e.to_string())
}

const LOCK_BUSY: &str =
    "A sync or project operation is in progress. Wait for it to finish and try again.";

pub fn lock() -> Result<File> {
    try_lock()?.ok_or_else(|| LOCK_BUSY.into())
}

pub fn try_lock() -> Result<Option<File>> {
    try_lock_file("workspace.lock", false)
}

pub(crate) struct OperationLock {
    _project: Option<File>,
    _workspace: File,
}

pub(crate) fn try_lock_scope(project: Option<&str>) -> Result<Option<OperationLock>> {
    let Some(workspace) = try_lock_file("workspace.lock", project.is_some())? else {
        return Ok(None);
    };
    let project = if let Some(id) = project {
        let key = uuid::Uuid::parse_str(id).map_or_else(
            |_| db::digest(id.as_bytes()),
            |id| db::digest(id.as_bytes()),
        );
        let name = format!("project-{key}.lock");
        let Some(project) = try_lock_file(&name, false)? else {
            return Ok(None);
        };
        Some(project)
    } else {
        None
    };
    Ok(Some(OperationLock {
        _project: project,
        _workspace: workspace,
    }))
}

fn try_lock_file(name: &str, shared: bool) -> Result<Option<File>> {
    let file = lock_file(name)?;
    let result = if shared {
        FileExt::try_lock_shared(&file)
    } else {
        FileExt::try_lock_exclusive(&file)
    };
    match result {
        Ok(()) => Ok(Some(file)),
        Err(error) if crate::compat::lock_is_contended(&error) => Ok(None),
        Err(error) => Err(format!("Cannot access the project lock: {error}")),
    }
}

pub fn launch_lock() -> Result<File> {
    let file = lock_file("session-launch.lock")?;
    file.try_lock_exclusive().map_err(|_| {
        "A session launch is already in progress. Check that attempt before trying again."
    })?;
    Ok(file)
}

pub fn wait_for_lock(timeout: Duration) -> Result<File> {
    wait_for_lock_unless(timeout, || false)
}

pub const FOREGROUND_LOCK_WAIT: Duration = Duration::from_secs(30);

pub async fn wait_for_lock_async(timeout: Duration) -> Result<File> {
    tokio::task::spawn_blocking(move || wait_for_lock(timeout))
        .await
        .map_err(|error| error.to_string())?
}

pub const LOCK_WAIT_CANCELLED: &str = "Cancelled while waiting for sync to finish.";

pub fn wait_for_lock_unless(timeout: Duration, cancelled: impl Fn() -> bool) -> Result<File> {
    let waiting = lock_file("workspace-waiters.lock")?;
    FileExt::lock_shared(&waiting).map_err(|e| e.to_string())?;
    let file = lock_file("workspace.lock")?;
    let start = Instant::now();
    loop {
        if cancelled() {
            return Err(LOCK_WAIT_CANCELLED.into());
        }
        match file.try_lock_exclusive() {
            Ok(()) => return Ok(file),
            Err(error) if crate::compat::lock_is_contended(&error) => {
                let remaining = timeout.saturating_sub(start.elapsed());
                if remaining.is_zero() {
                    return Err("Sync or another project operation is still running. Try again after it finishes.".into());
                }
                std::thread::sleep(remaining.min(Duration::from_millis(50)));
            }
            Err(error) => return Err(format!("Cannot access the project lock: {error}")),
        }
    }
}

/// Waits up to `timeout` to hold the workspace lock shared. That keeps the
/// account and service from changing, and runs alongside project syncs and
/// other shared holders. `None` when a workspace sync or another exclusive
/// operation still holds it. Unlike [`wait_for_lock`], it doesn't ask syncs
/// to yield.
pub(crate) fn wait_for_shared_lock(timeout: Duration) -> Result<Option<File>> {
    let file = lock_file("workspace.lock")?;
    let start = Instant::now();
    loop {
        match FileExt::try_lock_shared(&file) {
            Ok(()) => return Ok(Some(file)),
            Err(error) if crate::compat::lock_is_contended(&error) => {
                let remaining = timeout.saturating_sub(start.elapsed());
                if remaining.is_zero() {
                    return Ok(None);
                }
                std::thread::sleep(remaining.min(Duration::from_millis(50)));
            }
            Err(error) => return Err(format!("Cannot access the project lock: {error}")),
        }
    }
}

/// [`wait_for_shared_lock`] off the async runtime, and busy when it gives up.
pub(crate) async fn wait_for_shared_lock_async(timeout: Duration) -> Result<File> {
    tokio::task::spawn_blocking(move || wait_for_shared_lock(timeout))
        .await
        .map_err(|error| error.to_string())??
        .ok_or_else(|| LOCK_BUSY.into())
}

/// How long an assistant's local tool waits for the locks its work needs
/// before it answers busy.
pub(crate) const TOOL_WAIT: Duration = Duration::from_secs(5);

/// Waits up to `timeout` for [`try_lock_scope`]: one project's lock, or the
/// whole workspace without a project. `None` when a sync or another operation
/// still holds it. Like [`wait_for_shared_lock`], it doesn't ask syncs to
/// yield.
pub(crate) fn wait_for_scope(
    project: Option<&str>,
    timeout: Duration,
) -> Result<Option<OperationLock>> {
    let start = Instant::now();
    loop {
        if let Some(lock) = try_lock_scope(project)? {
            return Ok(Some(lock));
        }
        let remaining = timeout.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return Ok(None);
        }
        std::thread::sleep(remaining.min(Duration::from_millis(50)));
    }
}

/// [`wait_for_scope`] off the async runtime, and busy when it gives up.
pub(crate) async fn wait_for_scope_async(
    project: Option<String>,
    timeout: Duration,
) -> Result<OperationLock> {
    tokio::task::spawn_blocking(move || wait_for_scope(project.as_deref(), timeout))
        .await
        .map_err(|error| error.to_string())??
        .ok_or_else(|| LOCK_BUSY.into())
}

pub fn foreground_waiting() -> Result<bool> {
    let waiting = lock_file("workspace-waiters.lock")?;
    match waiting.try_lock_exclusive() {
        Ok(()) => Ok(false),
        Err(error) if crate::compat::lock_is_contended(&error) => Ok(true),
        Err(error) => Err(error.to_string()),
    }
}

pub(crate) fn is_active(db: &Connection, id: &str) -> Result<bool> {
    db.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM projects WHERE id=? AND {ACTIVE})"),
        [id],
        |row| row.get(0),
    )
    .map_err(|e| e.to_string())
}

pub fn active(db: &Connection, id: &str) -> Result<()> {
    if !is_active(db, id)? {
        return Err(
            "Project is removed, archived, or unavailable. Restore it in Settings → Projects first."
                .into(),
        );
    }
    Ok(())
}

fn lifecycle_paused(project: &Value) -> bool {
    !project["deletedAt"].is_null() || !project["archivedAt"].is_null()
}

fn wake_restored_project(db: &Connection, id: &str, priority: Priority) -> Result<()> {
    if !is_active(db, id)? {
        return Ok(());
    }
    db.execute(
        "UPDATE outbox SET error=NULL WHERE project=? AND error LIKE '403:%' AND (path!=? OR error GLOB '403: project_archived:*' OR error GLOB '403: project_deleted:*')",
        [id, crate::selective_sharing::QUEUE_PATH],
    )
    .map_err(|e| e.to_string())?;
    SyncQueue::request(db, id, priority, "restore")
}

pub(crate) fn apply_restore_receipt(db: &Connection, id: &str, receipt: &Value) -> Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    if let Some(mut project) = db::rows(&tx, "SELECT value FROM projects WHERE id=?", &[&id])?
        .into_iter()
        .next()
    {
        let current = project["lifecycleRevision"].as_u64().unwrap_or(0);
        let restored = receipt["lifecycleRevision"].as_u64();
        if project["purged"] == true || restored.is_some_and(|revision| revision < current) {
            return Ok(());
        }
        let resumed =
            lifecycle_paused(&project) || restored.is_some_and(|revision| revision > current);
        project["archivedAt"] = receipt["archivedAt"].clone();
        project["deletedAt"] = Value::Null;
        project["purgeAfter"] = Value::Null;
        project["hidden"] = json!(false);
        project["revoked"] = json!(false);
        project["detachedAt"] = Value::Null;
        project["lifecycleRevision"] = receipt["lifecycleRevision"].clone();
        db::upsert(&tx, "projects", id, id, &project)?;
        if resumed {
            wake_restored_project(&tx, id, Priority::User)?;
            return tx.commit().map_err(|e| e.to_string());
        }
    }
    SyncQueue::request(&tx, id, Priority::User, "project")?;
    tx.commit().map_err(|e| e.to_string())
}

const LEGACY_DENIED: &str = "403: Project access denied";
const LEGACY_DENIED_CLEANUP: &str = "legacyDeniedRetry";

fn retry_legacy_denials(db: &Connection) -> Result<()> {
    if !db::get(db, LEGACY_DENIED_CLEANUP)?.is_null() {
        return Ok(());
    }
    let eligible = format!("project IN (SELECT id FROM projects WHERE {ACTIVE}) AND path != ?2");
    for id in db::rows(
        db,
        &format!("SELECT DISTINCT json_quote(project) FROM outbox WHERE error=? AND {eligible}"),
        &[&LEGACY_DENIED, &crate::selective_sharing::QUEUE_PATH],
    )? {
        if let Some(id) = id.as_str() {
            SyncQueue::request(db, id, Priority::Local, "retry")?;
        }
    }
    db.execute(
        &format!("UPDATE outbox SET error=NULL WHERE error=? AND {eligible}"),
        [LEGACY_DENIED, crate::selective_sharing::QUEUE_PATH],
    )
    .map_err(|e| e.to_string())?;
    db::set(db, LEGACY_DENIED_CLEANUP, &json!(true))
}

pub fn merge_catalog(db: &Connection, remote: &Value) -> Result<()> {
    let remote = remote.as_array().ok_or("Invalid project list")?;
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let mut detached = Vec::new();
    for item in remote {
        let id = item["id"].as_str().ok_or("Missing project")?;
        let old = db::rows(&tx, "SELECT value FROM projects WHERE id=?", &[&id])?
            .into_iter()
            .next()
            .unwrap_or(json!({}));
        if old["purged"] == true && item["purged"] != true {
            continue;
        }
        if item["purged"] != true
            && item["lifecycleRevision"]
                .as_u64()
                .is_some_and(|revision| revision < old["lifecycleRevision"].as_u64().unwrap_or(0))
        {
            continue;
        }
        if !item["deletedAt"].is_null() && item["role"] != "owner" {
            let mut project = old.clone();
            project["id"] = item["id"].clone();
            for key in [
                "name",
                "deletedAt",
                "purgeAfter",
                "purged",
                "role",
                "lifecycleRevision",
            ] {
                if !item[key].is_null() {
                    project[key] = item[key].clone();
                }
            }
            if item["purged"] != true {
                project["revoked"] = Value::Null;
                project["detachedAt"] = Value::Null;
                if project["role"].is_null() || project["role"] == "owner" {
                    project["role"] = json!("member");
                }
            }
            if old["id"].is_null() {
                project["sharing"] = json!(Sharing::default());
            }
            db::upsert(&tx, "projects", id, id, &project)?;
            if item["purged"] == true {
                detached.push(id.to_string());
            }
            continue;
        }
        let mut project = item.clone();
        if let Some(sources) = project["sources"].as_array_mut() {
            for source in sources {
                if let Some(local) = old["sources"].as_array().and_then(|items| {
                    items
                        .iter()
                        .find(|local| local["id"] == source["id"] && !local["removedAt"].is_null())
                }) {
                    source["removedAt"] = local["removedAt"].clone();
                    source["repository"] = Value::Null;
                }
                if !source["removedAt"].is_null() {
                    crate::sources::preserve_removed_queue(&tx, id, source)?;
                    source["path"] = Value::Null;
                    source["folderIdentity"] = Value::Null;
                    tx.execute(&format!("DELETE FROM bindings WHERE project=? AND json_extract(value,'$.base.sourceId')=?{}", crate::pi_sessions::KEEP_COPY_BINDINGS), [id, source["id"].as_str().ok_or("Missing source")?]).map_err(|e| e.to_string())?;
                    continue;
                }
                if let Some(local) = old["sources"]
                    .as_array()
                    .and_then(|items| items.iter().find(|local| local["id"] == source["id"]))
                {
                    source["path"] = local["path"].clone();
                    source["folderIdentity"] = local["folderIdentity"].clone();
                    if source["mergedIntoSourceId"].is_null()
                        && local["mergedIntoSourceId"].is_string()
                    {
                        source["mergedIntoSourceId"] = local["mergedIntoSourceId"].clone();
                    }
                    if source["repository"]["id"] == local["repository"]["id"]
                        && source["repositoryRevision"] == local["repositoryRevision"]
                        && source["remoteKey"] == local["remoteKey"]
                    {
                        if let Some(verified) = local.get("verifiedRepositoryCheckout") {
                            source["verifiedRepositoryCheckout"] = verified.clone();
                        }
                        if let Some(mismatch) = local.get("acknowledgedRemoteMismatch") {
                            source["acknowledgedRemoteMismatch"] = mismatch.clone();
                        }
                    }
                    crate::sources::upgrade_identity(source);
                    crate::sources::refresh_pin_verification(source, &local["verifiedRemoteKey"]);
                }
            }
        }
        for key in ["path", "folderIdentity", "hidden", "sharing", "localName"] {
            project[key] = old[key].clone();
        }
        crate::sources::upgrade_identity(&mut project);
        if old["id"].is_null() {
            project["sharing"] = json!(Sharing::default());
        }
        db::upsert(&tx, "projects", id, id, &project)?;
        if lifecycle_paused(&old) && !lifecycle_paused(&project) {
            wake_restored_project(&tx, id, Priority::Local)?;
        }
    }
    for mut project in db::rows(&tx, "SELECT value FROM projects", &[])? {
        if !remote.iter().any(|p| p["id"] == project["id"]) {
            let id = project["id"].as_str().ok_or("Missing project")?.to_string();
            if project["detachedAt"].is_null() {
                detached.push(id.clone());
            }
            project["revoked"] = json!(true);
            db::upsert(&tx, "projects", &id, "", &project)?;
        }
    }
    retry_legacy_denials(&tx)?;
    tx.commit().map_err(|e| e.to_string())?;
    for id in detached {
        db.detach_project(&id)?;
    }
    Ok(())
}

/// How long a role check waits for the service in all. It holds the workspace
/// lock.
const ROLE_CHECK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Refuses a consumer's share or upload, and returns the project otherwise.
/// The local role changes only when sync connects, so a consumer's role is
/// read again from the project list sync reads before refusing. When the
/// service doesn't confirm a role, the local role decides.
pub(crate) async fn refuse_consumer(db: &Connection, owner: &str, project: Value) -> Result<Value> {
    if project["knowledgeRole"] != "consumer" {
        return Ok(project);
    }
    let deadline = tokio::time::Instant::now() + ROLE_CHECK_TIMEOUT;
    let id = project["id"].as_str().ok_or("Missing project")?;
    let answer = tokio::time::timeout_at(deadline, sync::api_as(owner, "GET", CATALOG_PATH, None))
        .await
        .unwrap_or_else(|_| Err("Cloud unavailable; local work stays queued".into()));
    let catalog = answer.map_err(|error| {
        let refusal = sync::consumer_refusal(&project);
        if sync::temporary_service_failure(&error) {
            format!("{refusal} If your role just changed, sync and try again.")
        } else if sync::signed_out(&error) {
            format!("{refusal} If your role just changed, sign in again, then try again.")
        } else {
            format!("{refusal} Thencee couldn’t check for a role change: {error}")
        }
    })?;
    // The service's answer decides; sync saves the rest of the list later.
    let listed = catalog
        .as_array()
        .and_then(|projects| projects.iter().find(|listed| listed["id"] == id));
    if let Some(listed) = listed.filter(|listed| listed["knowledgeRole"] == "consumer") {
        return Err(sync::consumer_refusal(listed));
    }
    merge_catalog(db, &catalog)?;
    let project = crate::governance::project(db, id)?;
    if project["knowledgeRole"] == "consumer" {
        return Err(sync::consumer_refusal(&project));
    }
    refresh_permissions(db, owner, &project, deadline).await?;
    Ok(project)
}

/// The permissions this Mac cached for a consumer are stale once the service
/// gives another role. The governance catalog is read again, by the role
/// check's deadline, and each shared item's access is unknown until the next
/// sync reads it again.
async fn refresh_permissions(
    db: &Connection,
    owner: &str,
    project: &Value,
    deadline: tokio::time::Instant,
) -> Result<()> {
    if project["governed"] != true {
        return Ok(());
    }
    let id = project["id"].as_str().ok_or("Missing project")?;
    let key = format!("governance:{id}");
    let answer = tokio::time::timeout_at(
        deadline,
        sync::api_as(
            owner,
            "POST",
            "/v2/governance/action",
            Some(&json!({"action":"catalog","input":{"projectId":id}})),
        ),
    )
    .await;
    match answer {
        Ok(Ok(catalog)) => db::set(db, &key, &catalog)?,
        // Without a catalog, what this user may publish is unknown until sync.
        _ => {
            db.execute("DELETE FROM meta WHERE key=?", [&key])
                .map_err(|e| e.to_string())?;
        }
    }
    db::set(
        db,
        &format!("policyRevision:{id}"),
        &json!(crate::context_sharing::STALE_POLICY_REVISION),
    )
}

pub fn remove_local(db: &Connection, id: &str) -> Result<()> {
    let mut project = db::rows(db, "SELECT value FROM projects WHERE id=?", &[&id])?
        .into_iter()
        .next()
        .ok_or("Project not found")?;
    let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
    project["hidden"] = json!(true);
    project["path"] = Value::Null;
    project["folderIdentity"] = Value::Null;
    if let Some(sources) = project["sources"].as_array_mut() {
        for source in sources {
            source["path"] = Value::Null;
            source["folderIdentity"] = Value::Null;
        }
    }
    db::upsert(&tx, "projects", id, id, &project)?;
    tx.execute("DELETE FROM activity WHERE json_extract(value,'$.resourceId') IN (SELECT id FROM resources WHERE project=?)",[id]).map_err(|e| e.to_string())?;
    tx.execute(
        "DELETE FROM errors WHERE source IN (SELECT id FROM resources WHERE project=?)",
        [id],
    )
    .map_err(|e| e.to_string())?;
    for request in db::rows(&tx, "SELECT json_quote(id) FROM outbox WHERE project=?1 UNION SELECT json_quote(substr(key,length('sessionCopy:')+1)) FROM meta WHERE key LIKE 'sessionCopy:%' AND json_extract(value,'$.source.projectId')=?1", &[&id])? {
        sync::clear_session_copy(&tx, request.as_str().ok_or("Missing request ID")?)?;
    }
    for table in [
        "resources",
        "bindings",
        "outbox",
        "conflicts",
        "cursors",
        "local_resources",
    ] {
        tx.execute(&format!("DELETE FROM {table} WHERE project=?"), [id])
            .map_err(|e| e.to_string())?;
    }
    tx.execute("DELETE FROM errors WHERE source=?", [id])
        .map_err(|e| e.to_string())?;
    tx.execute(
        "DELETE FROM meta WHERE key GLOB 'heldCapture:*' AND json_extract(value,'$.projectId')=?",
        [id],
    )
    .map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM meta WHERE (key LIKE 'share-preview:%' OR key LIKE 'selected-share:%' OR key LIKE 'resource-delete:%') AND json_extract(value,'$.projectId')=?",[id]).map_err(|e|e.to_string())?;
    crate::scan_cache::clear_project(&tx, id)?;
    crate::sync::clear_reconciliation(&tx, id)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

async fn set_sharing_kind(id: &str, input: &Value) -> Result<Value> {
    let kind = input["kind"]
        .as_str()
        .filter(|kind| matches!(*kind, "memory" | "skill" | "session" | "plan"))
        .ok_or("Choose a sharing category")?;
    let enabled = input["enabled"].as_bool().ok_or("Choose a sharing mode")?;
    let scope = db::CacheScope::current()?;
    let _lock = wait_for_lock_async(FOREGROUND_LOCK_WAIT).await?;
    if db::CacheScope::current()? != scope {
        return Err("Your account or service changed. Reopen Settings and try again.".into());
    }
    let db = scope.open()?;
    db::get(&db, "user")?.as_str().ok_or("Sign in first")?;
    let tx = Transaction::new_unchecked(&db, TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    active(&tx, id)?;
    let legacy = json!({"memory":true,"skill":true,"session":true,"plan":true});
    let sharing: String = tx
        .query_row(
            "UPDATE projects SET value=json_set(value,'$.sharing',
               json_set(coalesce(json_extract(value,'$.sharing'),json(?1)),?2,json(?3)))
             WHERE id=?4 RETURNING json_extract(value,'$.sharing')",
            rusqlite::params![
                legacy.to_string(),
                format!("$.{kind}"),
                enabled.to_string(),
                id
            ],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    let sharing: Value = serde_json::from_str(&sharing).map_err(|e| e.to_string())?;
    SyncQueue::request(&tx, id, Priority::User, "project")?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(sharing)
}

pub async fn project_command(action: String, input: Value) -> Result<Value> {
    if matches!(action.as_str(), "capabilities" | "list") {
        let db = db::open()?;
        let owner = db::get(&db, "user")?;
        let owner = owner.as_str().ok_or("Sign in first")?;
        let capabilities = sync::api_as(owner, "GET", "/v2/projects/capabilities", None).await?;
        if action == "capabilities" {
            return Ok(capabilities);
        }
        let list = sync::api_as(owner, "GET", CATALOG_PATH, None).await?;
        let _lock = lock()?;
        merge_catalog(&db, &list)?;
        return Ok(
            json!({"projects":db::rows(&db,"SELECT value FROM projects ORDER BY json_extract(value,'$.name')",&[])?}),
        );
    }
    let id = input["projectId"].as_str().ok_or("Choose a project")?;
    let uuid = uuid::Uuid::parse_str(id).map_err(|_| "Invalid project")?;
    let canonical = (action == "delete").then(|| uuid.to_string());
    let id = canonical.as_deref().unwrap_or(id);
    if action == "local_name" {
        let db = db::open()?;
        db::get(&db, "user")?.as_str().ok_or("Sign in first")?;
        set_local_name(&db, id, input.get("name").ok_or("Enter a project name")?)?;
        return Ok(json!({"ok":true}));
    }
    if action == "sharing-kind" {
        let sharing = set_sharing_kind(id, &input).await?;
        return Ok(json!({"sharing":sharing}));
    }
    let _lock = try_lock_scope((action == "delete").then_some(id))?.ok_or(LOCK_BUSY)?;
    let db = db::open()?;
    let owner = db::get(&db, "user")?
        .as_str()
        .ok_or("Sign in first")?
        .to_string();
    match action.as_str() {
        "reset-source-remote" => {
            active(&db, id)?;
            let mut project = crate::governance::project(&db, id)?;
            if project["role"] != "owner" {
                return Err("Only project owners can reset a source's Git repository".into());
            }
            let source_id = input["sourceId"].as_str().ok_or("Choose a source folder")?;
            uuid::Uuid::parse_str(source_id).map_err(|_| "Invalid source folder")?;
            let source = project["sources"]
                .as_array_mut()
                .and_then(|items| {
                    items
                        .iter_mut()
                        .find(|source| source["id"] == source_id && source["removedAt"].is_null())
                })
                .ok_or("Source folder not found")?;
            if sync::api_as(&owner, "GET", "/v2/projects/capabilities", None).await?
                ["sourceRemoteKey"]
                != 1
            {
                return Err(
                    "This service does not support resetting a source's Git repository".into(),
                );
            }
            sync::api_as(
                &owner,
                "POST",
                "/v2/projects/action",
                Some(&json!({"action":action,"projectId":id,"sourceId":source_id})),
            )
            .await?;
            source["remoteKey"] = Value::Null;
            source["verifiedRemoteKey"] = Value::Null;
            source["verifiedRepositoryCheckout"] = Value::Null;
            source["acknowledgedRemoteMismatch"] = Value::Null;
            db::upsert(&db, "projects", id, id, &project)?;
            SyncQueue::request(
                &db,
                crate::sync_queue::WORKSPACE,
                Priority::User,
                "repository reset",
            )?;
        }
        "merge-source" => {
            let mut project = crate::governance::project(&db, id)?;
            if project["role"] != "owner" {
                return Err("Only project owners can merge sources".into());
            }
            let source_id = input["sourceId"]
                .as_str()
                .ok_or("Choose a source to merge")?;
            let target_id = input["targetSourceId"]
                .as_str()
                .ok_or("Choose a source to keep")?;
            uuid::Uuid::parse_str(source_id).map_err(|_| "Invalid source to merge")?;
            uuid::Uuid::parse_str(target_id).map_err(|_| "Invalid source to keep")?;
            let source = project["sources"]
                .as_array_mut()
                .and_then(|items| items.iter_mut().find(|source| source["id"] == source_id))
                .ok_or("Source folder not found")?;
            let config = db::get(&db, "config")?;
            let service = config["apiUrl"].as_str().ok_or("Configure the service")?;
            let receipt = sync::api_at(
                &owner,
                service,
                "POST",
                "/v2/projects/sources/merge",
                Some(&json!({"projectId":id,"sourceId":source_id,"targetSourceId":target_id})),
            )
            .await?;
            if receipt["sourceId"] != source_id || receipt["mergedIntoSourceId"] != target_id {
                return Err("Invalid source merge response".into());
            }
            source["mergedIntoSourceId"] = receipt["mergedIntoSourceId"].clone();
            db::upsert(&db, "projects", id, id, &project)?;
        }
        "remove-source" => {
            active(&db, id)?;
            let mut project = crate::governance::project(&db, id)?;
            if project["role"] != "owner" {
                return Err("Only project owners can remove source folders".into());
            }
            let source_id = input["sourceId"].as_str().ok_or("Choose a source folder")?;
            uuid::Uuid::parse_str(source_id).map_err(|_| "Invalid source folder")?;
            db.require_no_pending_work(id, false, "removing a source folder")?;
            if sync::api_as(&owner, "GET", "/v2/projects/capabilities", None).await?
                ["sourcesRemoval"]
                != 1
            {
                return Err("This service does not support removing source folders. Update the server and try again.".into());
            }
            let receipt = sync::api_as(
                &owner,
                "POST",
                "/v2/projects/sources/remove",
                Some(&json!({"projectId":id,"sourceId":source_id})),
            )
            .await?;
            let source = project["sources"]
                .as_array_mut()
                .and_then(|items| items.iter_mut().find(|source| source["id"] == source_id))
                .ok_or("Source folder not found")?;
            source["removedAt"] = json!(receipt["removedAt"]
                .as_str()
                .ok_or("Invalid source removal response")?);
            source["path"] = Value::Null;
            source["folderIdentity"] = Value::Null;
            source["repository"] = Value::Null;
            {
                let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
                db::upsert(&tx, "projects", id, id, &project)?;
                tx.execute(
                    &format!(
                        "DELETE FROM bindings WHERE project=? AND json_extract(value,'$.base.sourceId')=?{}",
                        crate::pi_sessions::KEEP_COPY_BINDINGS
                    ),
                    [id, source_id],
                )
                .map_err(|e| e.to_string())?;
                tx.commit().map_err(|e| e.to_string())?;
            }
            if let Ok(remote) = sync::api_as(&owner, "GET", CATALOG_PATH, None).await {
                merge_catalog(&db, &remote)?;
            }
        }
        "sharing" => {
            active(&db, id)?;
            let sharing: Sharing = serde_json::from_value(input["sharing"].clone())
                .map_err(|_| "Invalid project sharing choices")?;
            let mut project = db::rows(&db, "SELECT value FROM projects WHERE id=?", &[&id])?
                .into_iter()
                .next()
                .ok_or("Project not found")?;
            project["sharing"] = json!(sharing);
            db::upsert(&db, "projects", id, id, &project)?;
        }
        "remove" => remove_local(&db, id)?,
        "show" => {
            let mut project = db::rows(&db, "SELECT value FROM projects WHERE id=?", &[&id])?
                .into_iter()
                .next()
                .ok_or("Project not found")?;
            if project["revoked"] == true || !project["archivedAt"].is_null() {
                return Err("Restore cloud access before adding this project to this Mac".into());
            }
            project["hidden"] = json!(false);
            db::upsert(&db, "projects", id, id, &project)?;
        }
        "leave" => {
            active(&db, id)?;
            db.require_no_pending_work(id, false, "leaving this project")?;
            let expected = input["expectedPolicyRevision"]
                .as_u64()
                .ok_or("Refresh the project's membership and try again")?;
            sync::api_as(
                &owner,
                "POST",
                "/v2/governance/action",
                Some(&json!({"action":"leave-project","input":{"projectId":id,"expectedPolicyRevision":expected}})),
            )
            .await?;
            db.leave(id)?;
        }
        "archive" | "restore" | "delete" | "purge" | "rename" => {
            if action == "rename" {
                active(&db, id)?;
                if sync::api_as(&owner, "GET", "/v2/projects/capabilities", None).await?["rename"]
                    != 1
                {
                    return Err("This service does not support shared project renaming. Update the server and try again.".into());
                }
            }
            if matches!(action.as_str(), "delete" | "purge") {
                db.require_no_pending_work(id, action == "purge", "deleting this project")?;
                require_soft_delete(
                    &sync::api_as(&owner, "GET", "/v2/projects/capabilities", None).await?,
                )?;
            }
            let mut request = input.clone();
            request["action"] = json!(action);
            let receipt =
                sync::api_as(&owner, "POST", "/v2/projects/action", Some(&request)).await?;
            if action == "restore" {
                apply_restore_receipt(&db, id, &receipt)?;
                return Ok(json!({"ok":true}));
            }
            if action == "delete" {
                db.mark_deleted(id, &receipt)?;
            } else if action == "purge" {
                db.purge_local(id)?;
            } else if let Some(mut project) =
                db::rows(&db, "SELECT value FROM projects WHERE id=?", &[&id])?
                    .into_iter()
                    .next()
            {
                if action == "rename"
                    && receipt["lifecycleRevision"].as_u64().unwrap_or(0)
                        < project["lifecycleRevision"].as_u64().unwrap_or(0)
                {
                    return Ok(json!({"ok":true}));
                }
                if action == "rename" {
                    project["name"] = receipt["name"].clone();
                } else {
                    project["archivedAt"] = receipt
                        .get("archivedAt")
                        .cloned()
                        .unwrap_or_else(|| json!(db::now()));
                }
                project["lifecycleRevision"] = receipt["lifecycleRevision"].clone();
                db::upsert(&db, "projects", id, id, &project)?;
            }
        }
        _ => return Err("Unknown project action".into()),
    }
    SyncQueue::request(&db, id, Priority::User, "project")?;
    Ok(json!({"ok":true}))
}

pub(crate) static PROJECT_SETUP_CANCEL: AtomicU64 = AtomicU64::new(0);
const PROJECT_SETUP_WAIT: Duration = Duration::from_secs(10 * 60);

async fn project_setup_lock(progress: Option<&dyn Progress>) -> Result<File> {
    let Some(progress) = progress else {
        return lock();
    };
    let generation = PROJECT_SETUP_CANCEL.load(Ordering::SeqCst);
    if let Some(lock) = try_lock()? {
        return Ok(lock);
    }
    let account = setup_account()?;
    progress.report(json!({"waiting": true}));
    let lock = tokio::task::spawn_blocking(move || {
        wait_for_lock_unless(PROJECT_SETUP_WAIT, || {
            PROJECT_SETUP_CANCEL.load(Ordering::SeqCst) != generation
        })
    })
    .await
    .map_err(|error| error.to_string())??;
    if setup_account()? != account {
        return Err(
            "Your account or service changed while waiting for sync. Nothing was changed.".into(),
        );
    }
    progress.report(json!({"waiting": false}));
    Ok(lock)
}
fn setup_account() -> Result<(Value, Value)> {
    let db = db::open()?;
    Ok((
        db::get(&db, "user")?,
        db::get(&db, "config")?["apiUrl"].clone(),
    ))
}
pub(crate) async fn cloud_action_scoped(
    action: String,
    input: Value,
    scope: Option<(&str, &str)>,
    progress: Option<&dyn Progress>,
) -> Result<Value> {
    let adding = matches!(action.as_str(), "create" | "join" | "accept-invite");
    let sharing = if adding {
        Some(if input.get("sharing").is_some() {
            serde_json::from_value::<Sharing>(input["sharing"].clone())
                .map_err(|_| "Invalid project sharing choices")?
        } else {
            Sharing::new_project()
        })
    } else {
        None
    };
    let _lock = if adding {
        Some(project_setup_lock(progress).await?)
    } else {
        None
    };
    if let Some((owner, service)) = scope {
        let db = db::open()?;
        if db::get(&db, "user")? != owner || db::get(&db, "config")?["apiUrl"] != service {
            return Err("Account or service changed. Reopen onboarding.".into());
        }
    }
    let mut request = input;
    if adding {
        request
            .as_object_mut()
            .ok_or("Invalid project input")?
            .remove("sharing");
    }
    if action == "join" {
        if let Some(service) = request
            .as_object_mut()
            .and_then(|input| input.remove("serviceUrl"))
        {
            let config = db::get(&db::open()?, "config")?;
            validate_invite_service(&service, &config["apiUrl"])?;
        }
    }
    if action == "create" {
        if let Ok(caps) = sync::api("GET", "/v2/projects/capabilities", None).await {
            if caps["governance"] == 1 {
                request["governance"] = json!(1);
            }
            if caps["rolePolicies"] == 1 {
                request["rolePolicies"] = json!(1);
            }
            // The project starts with knowledge roles and its Owner contributes.
            if caps["knowledgeRoles"] == 1 {
                request["knowledgeRoles"] = json!(1);
            }
        }
    }
    let path = project_endpoint(&action)?;
    let mut r = sync::api("POST", path, Some(&request)).await?;
    if let Some(sharing) = sharing {
        let id = r["id"].as_str().ok_or("Missing project")?;
        let db = db::open()?;
        let mut project = db::rows(&db, "SELECT value FROM projects WHERE id=?", &[&id])?
            .into_iter()
            .next()
            .unwrap_or_else(|| json!({"id":id,"name":request["name"].as_str().unwrap_or("Joined project"),"role":if action == "create" {"owner"} else {"member"}}));
        project["sharing"] = json!(sharing);
        if !project["sources"].is_array() {
            project["sources"] = json!([]);
        }
        db::upsert(&db, "projects", id, id, &project)?;
        SyncQueue::request(&db, id, Priority::User, "project")?;
        if let Ok(list) = sync::api("GET", CATALOG_PATH, None).await {
            merge_catalog(&db, &list)?;
        }
        let current = db::rows(&db, "SELECT value FROM projects WHERE id=?", &[&id])?
            .into_iter()
            .next()
            .unwrap_or(Value::Null);
        if (action == "create"
            || current["sources"].as_array().is_some_and(|sources| {
                sources
                    .iter()
                    .any(|source| source["repository"]["id"].is_string())
            }))
            && sync::api("GET", "/v2/instance", None)
                .await
                .is_ok_and(|caps| caps["repositories"]["github"] == 1)
        {
            r["repositorySetup"] = json!(true);
        }
    }
    Ok(r)
}

pub(crate) fn project_endpoint(action: &str) -> Result<&'static str> {
    Ok(match action {
        "create" => "/v2/projects",
        "invite" => "/v2/invites",
        "revoke-invite" => "/v2/invites/revoke",
        "preview-invite" => "/v2/invites/preview",
        "join" => "/v2/join",
        "accept-invite" => "/v2/invites/accept",
        _ => return Err("Unknown project action".into()),
    })
}

fn validate_invite_service(expected: &Value, current: &Value) -> Result<()> {
    let expected = db::validate_url(expected.as_str().ok_or("Invalid invite service")?)?;
    let current = db::validate_url(current.as_str().ok_or("Configure the service")?)?;
    let expected = expected.as_str().trim_end_matches('/');
    let current = current.as_str().trim_end_matches('/');
    if expected != current && !(db::is_managed_origin(expected) && db::is_managed_origin(current)) {
        return Err(
            "Switch to the invite's service and sign in before joining this project".into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod invite_tests {
    use super::*;

    #[test]
    fn invites_are_bound_to_the_selected_service() {
        assert!(validate_invite_service(
            &json!("https://ORKA.example:443/"),
            &json!("https://orka.example")
        )
        .is_ok());
        assert!(validate_invite_service(
            &json!("http://127.0.0.1:8080"),
            &json!("http://127.0.0.1:8080/")
        )
        .is_ok());
        assert!(validate_invite_service(
            &json!("https://api.thencee.com"),
            &json!("https://api.tryorka.ai")
        )
        .is_ok());
        for service in [
            json!(null),
            json!("https://other.example"),
            json!("https://orka.example/path"),
            json!("http://orka.example"),
            json!("https://user:secret@orka.example"),
        ] {
            assert!(validate_invite_service(&service, &json!("https://orka.example")).is_err());
        }
    }
}
