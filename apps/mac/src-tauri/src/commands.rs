use crate::{
    auth, bundles,
    db::{self, Result},
    host::{Background, Progress},
    indexer, native, packages, projects, sync,
    sync_queue::{Priority, SyncQueue, WORKSPACE},
    transcript::{self, SessionSnapshotSelection},
};
use serde_json::{json, Value};
#[cfg(target_os = "macos")]
use std::{fs, process::Command};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        LazyLock, Mutex,
    },
};
use tauri::ipc::{Channel, JavaScriptChannelId};
use uuid::Uuid;

const PENDING_UPLOADS: &str = "(SELECT count(*) FROM outbox WHERE project=projects.id)";
const LAST_PROJECT_ID: &str = "lastProjectId";
static PROJECT_SELECTION_EPOCH: AtomicU64 = AtomicU64::new(0);
static LAST_PROJECT_SELECTION: Mutex<[u64; 2]> = Mutex::new([0, 0]);
// Kept for inactive-project safeguards while historical encrypted rows are retained.
const LEGACY_PENDING_PUBLICATIONS: &str =
    "(SELECT count(*) FROM meta WHERE key LIKE 'env:%:pending:%'
      AND json_extract(value,'$.sourceRemoval') IS NULL
      AND json_extract(value,'$.header.manifest.projectId')=projects.id)";

#[tauri::command(async)]
pub fn snapshot() -> Result<Value> {
    let db = db::open()?;
    let mut daemon = db::get(&db, "daemon")?;
    daemon["running"] = json!(db::daemon_running()?);
    let visible = format!("SELECT id FROM projects WHERE {}", projects::ACTIVE);
    let scoped = |table: &str| {
        let order = if table == "drafts" {
            "coalesce(json_extract(value,'$.updatedAt'),json_extract(value,'$.createdAt')) DESC, rowid DESC"
        } else {
            "json_extract(value,'$.updatedAt') DESC"
        };
        let value = if table == "bindings" {
            "json_set(value,'$.resourceId',id,'$.projectId',project)"
        } else {
            "value"
        };
        // Private skill alternatives can contain several complete manifests.
        // Fetch these by draft ID when inspected, outside the UI polling path.
        let visible_rows = if table == "drafts" {
            " AND json_extract(value,'$.status') IS NOT 'retained'"
        } else {
            ""
        };
        db::rows(
            &db,
            &format!("SELECT {value} FROM {table} WHERE project IN ({visible}){visible_rows} ORDER BY {order}"),
            &[],
        )
    };
    let mut projects = db::rows(
        &db,
        &format!(
            "SELECT value FROM projects WHERE {} ORDER BY json_extract(value,'$.name')",
            projects::ACTIVE
        ),
        &[],
    )?;
    let mut inactive = db::rows(
        &db,
        &format!(
            "SELECT json_set(value,'$.pendingChanges',{PENDING_UPLOADS},'$.pendingEnvPublications',{LEGACY_PENDING_PUBLICATIONS})
             FROM projects WHERE coalesce(json_extract(value,'$.hidden'),0)=0 AND NOT ({}) ORDER BY json_extract(value,'$.name')",
            projects::ACTIVE
        ),
        &[],
    )?;
    for project in &mut inactive {
        project["pendingChanges"] = json!(
            project["pendingChanges"].as_i64().unwrap_or(0)
                + project["pendingEnvPublications"].as_i64().unwrap_or(0)
        );
        project["heldChanges"] = json!(crate::indexer::held_count(
            &db,
            project["id"].as_str().unwrap_or_default()
        )?);
    }
    for project in &mut projects {
        let project_id = project["id"].as_str().unwrap_or_default().to_owned();
        if let Some(sources) = project["sources"].as_array_mut() {
            for source in sources {
                source["folderState"] = json!(crate::sources::source_folder_state(source));
                if let Some(mismatch) = crate::sources::source_remote_mismatch(source) {
                    source["remoteMismatch"] = json!(true);
                    if let Some(remote) = mismatch["checkoutRemote"].as_str() {
                        source["checkoutRemote"] = json!(remote);
                    }
                } else {
                    source["remoteMismatch"] = json!(false);
                }
                if let Some(id) = source["id"].as_str().map(str::to_owned) {
                    source["queuedChanges"] =
                        json!(crate::sources::queued_for_source(&db, &project_id, &id)?);
                    if let Some(path) = source["path"].as_str() {
                        source["gitRepository"] = json!(crate::indexer::has_git_repository(
                            std::path::Path::new(path)
                        ));
                    }
                    if source["path"].is_string() {
                        if let Some(at) = crate::sources::sync_after(&db, &project_id, &id)? {
                            source["syncStartsAt"] =
                                json!(chrono::DateTime::from_timestamp_millis(at)
                                    .map(|at| at.to_rfc3339()));
                        }
                    }
                }
            }
        } else {
            project["folderState"] = json!(crate::sources::folder_state(project));
        }
    }
    let deleted_projects = db::rows(
        &db,
        "SELECT value FROM projects WHERE coalesce(json_extract(value,'$.revoked'),0)=0 AND json_extract(value,'$.role')='owner' AND json_extract(value,'$.deletedAt') IS NOT NULL AND coalesce(json_extract(value,'$.purged'),0)=0 AND json_extract(value,'$.detachedAt') IS NULL ORDER BY json_extract(value,'$.name')",
        &[],
    )?;
    let archived_projects = db::rows(
        &db,
        "SELECT value FROM projects WHERE coalesce(json_extract(value,'$.revoked'),0)=0 AND json_extract(value,'$.role')='owner' AND json_extract(value,'$.archivedAt') IS NOT NULL AND json_extract(value,'$.deletedAt') IS NULL AND coalesce(json_extract(value,'$.purged'),0)=0 AND json_extract(value,'$.detachedAt') IS NULL ORDER BY json_extract(value,'$.name')",
        &[],
    )?;
    let mut local_skills = Vec::new();
    for project in &projects {
        for source in crate::sources::registered_views(project) {
            local_skills.extend(crate::global_skills::local_skills(&db, &source)?);
        }
    }
    let mut resources = scoped("resources")?;
    let onboarding = crate::onboarding::snapshot(&db)?;
    let background = db::get(&db, "background")?
        .as_bool()
        .unwrap_or(onboarding["active"] != true && crate::sync::background_default());
    for resource in &mut resources {
        if resource["kind"] == "skill" && resource["deleted"] != true {
            resource["global"] = json!(crate::global_skills::global_origin(&db, resource)?);
        }
    }
    crate::session_forks::annotate(&db, &mut resources)?;
    let outbox = snapshot_uploads(&db, &visible, &projects)?;
    let config = db::get(&db, "config")?;
    let receipts = crate::intake_receipts::recent(
        &db,
        config["apiUrl"].as_str().unwrap_or_default(),
        &visible,
    )?;
    Ok(json!({
        "profile":crate::profiles::current(), "onboarding":onboarding, "accountProfile":db::get(&db,"accountProfile")?,
        "platform":std::env::consts::OS,
        "user":db::get(&db,"user")?, "config":config,
        "projects":projects, "lastProjectId":db::get(&db,LAST_PROJECT_ID)?, "inactive":inactive, "deletedProjects":deleted_projects, "archivedProjects":archived_projects, "localSkills":local_skills,
        "privateItems":crate::private_cloud::saved(&db)?,
        "onlyMeHeld":crate::private_cloud::delivery::held(&db)?,
        "projectSelectionEpoch":PROJECT_SELECTION_EPOCH.fetch_add(1, Ordering::Relaxed) + 1,
        "managedProjects":db::rows(&db,&format!("SELECT json_set(value,'$.pendingChanges',{PENDING_UPLOADS}) FROM projects ORDER BY json_extract(value,'$.name')"),&[])?,
        "resources":resources, "bindings":scoped("bindings")?, "conflicts":scoped("conflicts")?,
        "drafts":scoped("drafts")?,
        "governance":db::rows(&db,&format!("SELECT json_object('projectId',substr(key,12),'catalog',json(value)) FROM meta WHERE key LIKE 'governance:%' AND substr(key,12) IN ({visible})"),&[])?,
        "reviewRequests":db::rows(&db,&format!("SELECT json_each.value FROM meta,json_each(meta.value) WHERE meta.key LIKE 'requests:%' AND json_each.type='object' AND substr(meta.key,10) IN ({visible})"),&[])?,
        "activity":db::rows(&db,&format!("SELECT value FROM activity WHERE json_extract(value,'$.resourceId') IN (SELECT id FROM resources WHERE project IN ({visible})) ORDER BY rowid DESC LIMIT 30"),&[])?,
        "outbox":outbox, "receipts":receipts,
        "errors":db::rows(&db,&format!("SELECT json_object('source',source,'error',error) FROM errors WHERE source IN ({visible}) OR source NOT IN (SELECT id FROM projects)"),&[])?,
        "sync":db::get(&db,"sync")?, "syncProgress":sync::current_progress(&db,daemon["running"]==true)?,
        "daemon":daemon, "devices":crate::device_metadata::devices(&db,&db::get(&db,"devices")?)?, "deviceId":db::device(&db)?, "localHardwareFamily":crate::device_metadata::local_family(&db)?, "background":background,
        "memoryNewestEditWins": crate::settings::memory_newest_edit_wins(&db)?,
        "sessionFilesNoticePending": db::get(&db, crate::settings::SESSION_FILES_NOTICE)? == "pending",
        "syncMinutesMigrated": db::get(&db, "config")?[crate::sync_schedule::MIGRATED] == true
    }))
}

#[tauri::command]
pub fn remember_project(
    project_id: String,
    account_id: String,
    service_origin: String,
    selection_order: [u64; 2],
) -> Result<()> {
    let scope = db::CacheScope::current()?;
    if !scope.matches_account(&account_id, &service_origin) {
        return Ok(());
    }
    // The snapshot epoch orders selections across renderer reloads. The
    // renderer sequence orders selections made from the same snapshot.
    let mut last = LAST_PROJECT_SELECTION
        .lock()
        .map_err(|error| error.to_string())?;
    if selection_order <= *last {
        return Ok(());
    }
    let db = scope.open()?;
    // Inactive projects are also selectable while they are visible.
    let visible: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id=? AND coalesce(json_extract(value,'$.hidden'),0)=0)",
            [&project_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if visible {
        db::set(&db, LAST_PROJECT_ID, &json!(project_id))?;
        *last = selection_order;
    }
    Ok(())
}

fn snapshot_uploads(
    db: &rusqlite::Connection,
    visible: &str,
    projects: &[Value],
) -> Result<Vec<Value>> {
    let projects: std::collections::HashMap<_, _> = projects
        .iter()
        .filter_map(|project| Some((project["id"].as_str()?, project)))
        .collect();
    let source = crate::sources::OUTBOX_SOURCE;
    let mut rows = db::rows(
        db,
        &format!(
            "SELECT json_object('id',o.id,'project',o.project,'error',o.error,
             'resourceId',coalesce(json_extract(o.value,'$.resource.resourceId'),json_extract(o.value,'$.resourceId')),
             'title',coalesce(json_extract(o.value,'$.resource.title'),json_extract(r.value,'$.title')),
             'kind',coalesce(json_extract(o.value,'$.resource.kind'),json_extract(r.value,'$.kind')),
             'sessionResolution',CASE WHEN o.path='/v2/sessions/resolve' AND o.error IS NULL
                THEN json_object('conflictId',json_extract(o.value,'$.conflictId'),'revision',json_extract(o.value,'$.expectedRevision')) END,
             'reviewPath',o.path,'reviewResource',json_object('kind',json_extract(o.value,'$.resource.kind'),
                 'logicalPath',json_extract(o.value,'$.resource.logicalPath'),
                 'deleted',json(CASE WHEN json_type(o.value,'$.resource.deleted')='true' THEN 'true' ELSE 'false' END)),
             'queueSource',CASE WHEN o.error IS NOT NULL THEN {source} END)
             FROM outbox o LEFT JOIN resources r ON r.project=o.project
             AND r.id=coalesce(json_extract(o.value,'$.resource.resourceId'),json_extract(o.value,'$.resourceId'))
             WHERE o.project IN ({visible})"
        ),
        &[],
    )?;
    for row in &mut rows {
        let path = row["reviewPath"].as_str().unwrap_or("");
        let error = row["error"].as_str();
        let resource = &row["reviewResource"];
        let reviewable = crate::upload_review::reviewable(path, error, resource);
        let awaiting_owner = error == Some(crate::selective_sharing::OWNER_DECISION_PENDING)
            && crate::memory_upload_review::learned(path, resource);
        if awaiting_owner {
            row["waitingForOwner"] = json!(true);
            row["error"] = Value::Null;
        } else if reviewable && error == Some(crate::memory_upload_review::CONTEXT_LIMIT) {
            row["error"] = json!(crate::memory_upload_review::LOCAL_REVIEW);
            row["transientFailure"] = json!(false);
        } else if let Some(error) = error {
            let project = projects.get(row["project"].as_str().unwrap_or(""));
            let transient = sync::transient_upload_error(error)
                && project.is_some_and(|project| {
                    upload_source_ready(project, &row["queueSource"])
                        && if path == crate::selective_sharing::QUEUE_PATH {
                            selected_share_retry(db, row, error)
                        } else {
                            projects::sharing_allowed(
                                project,
                                projects::queued_resource_kind(path, resource),
                            )
                        }
                });
            row["transientFailure"] = json!(transient);
        }
        row["reviewable"] = json!(reviewable);
        if let Some(fields) = row.as_object_mut() {
            fields.remove("reviewPath");
            fields.remove("reviewResource");
            fields.remove("queueSource");
        }
    }
    Ok(rows)
}

fn selected_share_retry(db: &rusqlite::Connection, row: &Value, error: &str) -> bool {
    let selected = db::rows(db,
        "SELECT json_object('id',o.id,'project',o.project,'path',o.path,'value',json(o.value))
         FROM outbox o JOIN sync_queue q ON q.project=o.project
         WHERE o.id=? AND o.error=? AND q.attempts>0 AND q.not_before>?
         AND NOT EXISTS(SELECT 1 FROM meta WHERE key='syncClaim:'||o.project AND json_type(value)='text')",
        &[&row["id"].as_str(), &error, &SyncQueue::now()]);
    selected.is_ok_and(|rows| {
        rows.first().is_some_and(|queued| {
            crate::selective_sharing::authorized_origin(db, queued)
                .is_ok_and(|origin| origin.is_some())
        })
    })
}

fn upload_source_ready(project: &Value, source_id: &Value) -> bool {
    let ready = |source: &Value| {
        source["removedAt"].is_null()
            && source["syncStartsAt"].is_null()
            && !matches!(
                source["folderState"].as_str(),
                Some("reconnect" | "repository-conflict")
            )
    };
    match project["sources"].as_array() {
        Some(sources) if source_id.is_string() => sources
            .iter()
            .find(|source| source["id"] == *source_id)
            .is_some_and(ready),
        Some(sources) => sources
            .iter()
            .filter(|source| crate::sources::is_active_source(source))
            .all(ready),
        None => ready(project),
    }
}

#[tauri::command(async)]
pub fn sync_progress() -> Result<Value> {
    let db = db::open()?;
    let running = db::daemon_running()?;
    Ok(json!({"user":db::get(&db, "user")?,"progress":sync::current_progress(&db, running)?}))
}
fn service_config(config: &Value) -> Result<Value> {
    let raw = config["apiUrl"]
        .as_str()
        .ok_or("Enter the service URL")?
        .trim();
    db::validate_url(raw)?;
    let url = raw.trim_end_matches('/');
    let minutes = config["syncMinutes"]
        .as_u64()
        .ok_or("Sync interval must be a whole number")?;
    if !(1..=1440).contains(&minutes) {
        return Err("Choose an interval between 1 and 1440 minutes".into());
    }
    let old = db::get(&db::open()?, "config")?;
    let mode = config["mode"]
        .as_str()
        .or(old["mode"].as_str())
        .unwrap_or("cloud");
    if !["cloud", "self-hosted"].contains(&mode) {
        return Err("Choose Cloud or Self-hosted".into());
    }
    let mut next = json!({"apiUrl":url,"syncMinutes":minutes,"mode":mode});
    // An interval someone picked in Settings stays picked until it changes,
    // so a new default never replaces it.
    let chosen = config["syncMinutesChosen"]
        .as_bool()
        .unwrap_or(old["syncMinutesChosen"] == true && old["syncMinutes"] == minutes);
    if chosen {
        next["syncMinutesChosen"] = json!(true);
    }
    // The move to the current default interval happened, or didn't, once.
    let migrated = &old[crate::sync_schedule::MIGRATED];
    if migrated.is_boolean() {
        next[crate::sync_schedule::MIGRATED] = migrated.clone();
    }
    for key in ["cloudUrl", "selfHostedUrl"] {
        let saved = config[key].as_str().or(old[key].as_str()).unwrap_or("");
        if !saved.is_empty() {
            db::validate_url(saved)?;
        }
        next[key] = json!(saved.trim_end_matches('/'));
    }
    if old["mode"].is_null() && next["cloudUrl"].as_str().unwrap_or("").is_empty() {
        next["cloudUrl"] = json!(old["apiUrl"].as_str().unwrap_or(""));
    }
    next[if mode == "cloud" {
        "cloudUrl"
    } else {
        "selfHostedUrl"
    }] = json!(url);
    Ok(next)
}
/// Choosing another service while signed out moves the assistants Orka set
/// up to it, as Switch service does: what the new service asks them to
/// connect with is read first, before the lock. Each assistant that moves
/// signs out before its move, under the lock, and again at its new connector
/// once the lock is released.
#[tauri::command]
pub async fn configure(config: Value) -> Result<()> {
    let origin = service_config(&config)?["apiUrl"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    // Signed in, only Switch service changes the service.
    let another = {
        let db = db::open()?;
        !db::get(&db, "user")?.is_string() && db::get(&db, "config")?["apiUrl"] != origin.as_str()
    };
    let assistants = if another && crate::plugin_update::assistants_set_up() {
        crate::plugin_update::advertised_by(&origin).await
    } else {
        None
    };
    tokio::task::spawn_blocking(move || {
        let moved = {
            let _lock = projects::lock()?;
            let next = service_config(&config)?;
            let db = db::open()?;
            let changed = db::get(&db, "config")?["apiUrl"] != next["apiUrl"];
            if db::get(&db, "user")?.is_string() && changed {
                return Err("Use Switch service to change your connection".into());
            }
            if changed {
                auth::cancel()?;
            }
            db::set(&db, "config", &next)?;
            let moved = assistants
                .as_ref()
                .filter(|_| changed)
                .map(crate::plugin_update::move_assistants);
            SyncQueue::request(&db, WORKSPACE, Priority::User, "service")?;
            moved
        };
        if let Some(moved) = moved {
            crate::plugin_update::account_changed(moved, false);
        }
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?
}
/// Signing out waits for a token refresh under way, and moving the assistants
/// to the new service and signing them out run their CLIs, so all of it runs
/// off the async runtime. What the new service asks the assistants to connect
/// with is read first, before the lock. Each assistant that moves signs out
/// before its move, under the lock. Once the lock is released, each one
/// that moved signs out at its new connector, and so does every other one
/// when the account the assistants acted for is left.
#[tauri::command]
pub async fn switch_service(config: Value) -> Result<()> {
    let origin = service_config(&config)?["apiUrl"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let assistants = if crate::plugin_update::assistants_set_up() {
        crate::plugin_update::advertised_by(&origin).await
    } else {
        None
    };
    tokio::task::spawn_blocking(move || {
        let (moved, account_left) = {
            let _lock = projects::lock()?;
            let next = service_config(&config)?;
            let account_left = assistants_account().is_some();
            auth::sign_out()?;
            let db = db::open()?;
            db::set(&db, "config", &next)?;
            let moved = assistants
                .as_ref()
                .map(crate::plugin_update::move_assistants)
                .unwrap_or_default();
            SyncQueue::request(&db, WORKSPACE, Priority::User, "service")?;
            (moved, account_left)
        };
        crate::plugin_update::account_changed(moved, account_left);
        forget_assistants_account();
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?
}
fn legal_link_url(document: &str) -> Option<&'static str> {
    match document {
        "terms" => Some("https://www.thencee.com/docs/terms"),
        "privacy" => Some("https://www.thencee.com/docs/privacy"),
        _ => None,
    }
}

#[tauri::command]
pub fn open_legal_link(document: String) -> Result<()> {
    let url = legal_link_url(&document).ok_or("Unknown legal document")?;
    native::open_default(url).map_err(|_| "Cannot open your browser".into())
}

#[tauri::command]
pub async fn open_web_link(url: String) -> Result<()> {
    let url = reqwest::Url::parse(&url).map_err(|_| "Invalid web link")?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("Only HTTP and HTTPS links can be opened".into());
    }
    tauri::async_runtime::spawn_blocking(move || native::open_default(url.as_str()))
        .await
        .map_err(|_| "Cannot open your browser")?
        .map_err(|_| "Cannot open your browser".into())
}

#[tauri::command]
pub async fn auth_capabilities(api_url: String) -> Result<Value> {
    auth::capabilities(api_url).await
}
#[tauri::command]
pub async fn begin_sign_in(method: String, email: Option<String>) -> Result<Value> {
    auth::begin(method, email).await
}
#[tauri::command]
pub async fn pending_email_sign_in() -> Result<Value> {
    tokio::task::spawn_blocking(auth::pending_email_sign_in)
        .await
        .map_err(|error| error.to_string())?
}
#[tauri::command]
pub async fn complete_sign_in(callback: Option<String>, code: Option<String>) -> Result<Value> {
    let value = auth::complete(callback, code).await?;
    signed_in().await?;
    Ok(value)
}
#[tauri::command]
pub fn cancel_sign_in() -> Result<()> {
    let config = db::open().and_then(|db| db::get(&db, "config")).ok();
    auth::cancel()?;
    if let Some(config) = config {
        crate::desktop_usage::lifecycle(&config, "auth_signin_cancelled");
    }
    Ok(())
}
#[tauri::command]
pub async fn retry_sign_in_storage() -> Result<Value> {
    let value = tokio::task::spawn_blocking(auth::retry_storage)
        .await
        .map_err(|error| error.to_string())??;
    if value["signedIn"] == true {
        signed_in().await?;
    }
    Ok(value)
}
#[tauri::command]
pub fn sign_in_problem(error: String) -> &'static str {
    auth::problem(&error)
}
#[tauri::command]
pub async fn sign_in(email: String, password: String) -> Result<Value> {
    let r = auth::sign_in(email, password).await?;
    if r["signedIn"] == true {
        signed_in().await?;
    }
    Ok(r)
}
/// Signing out waits for a token refresh under way, and signing the
/// assistants out runs their CLIs, so both run off the async runtime, the
/// assistants' once the lock is released. The sync panel's Sign in, after
/// the service ended the session, signs out `sign_in_again`: the assistants
/// keep their sign-in unless another account signs in next.
#[tauri::command]
pub async fn sign_out(sign_in_again: Option<bool>) -> Result<()> {
    tokio::task::spawn_blocking(move || {
        let (config, account) = {
            let _lock = projects::lock()?;
            let config = db::open().ok().and_then(|db| {
                db::get(&db, "user")
                    .ok()?
                    .is_string()
                    .then(|| db::get(&db, "config").ok())
                    .flatten()
            });
            let account = assistants_account();
            auth::sign_out()?;
            (config, account)
        };
        match account {
            Some(account) if sign_in_again == Some(true) => remember_assistants_account(&account),
            Some(_) => {
                crate::plugin_update::account_changed(Default::default(), true);
                forget_assistants_account();
            }
            None => {}
        }
        if let Some(config) = config {
            crate::desktop_usage::lifecycle(&config, "auth_signout_completed");
        }
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?
}
/// The account last signed in on this Mac. It stays while its session
/// lapses, until the person signs out.
fn signed_in_account() -> Option<String> {
    db::CacheScope::current().ok()?.account().map(str::to_owned)
}
/// Where Orka remembers the account the assistants last acted for: the
/// account last signed in, kept through signing out to sign in again, until
/// Sign out or Switch service signs the assistants out.
fn assistants_account_path() -> Option<PathBuf> {
    db::root().ok().map(|root| root.join("assistants-account"))
}
fn remembered_assistants_account() -> Option<String> {
    std::fs::read_to_string(assistants_account_path()?).ok()
}
/// The account the assistants last acted for, or the account signed in, from
/// before Orka remembered one. The remembered account comes first: the
/// account signed in is ahead of it when a sign-in stopped before the
/// assistants followed, and then the next sign-in must still sign them out.
fn assistants_account() -> Option<String> {
    remembered_assistants_account().or_else(signed_in_account)
}
fn remember_assistants_account(account: &str) {
    if let Some(path) = assistants_account_path() {
        if let Err(error) = db::atomic(&path, account.as_bytes()) {
            eprintln!("Thencee couldn’t remember the account the assistants act for: {error}");
        }
    }
}
fn forget_assistants_account() {
    if let Some(path) = assistants_account_path() {
        let _ = std::fs::remove_file(path);
    }
}
/// A sign-in as another account than the assistants last acted for signs
/// them out, so that they don't keep acting for it.
fn assistants_follow_sign_in() {
    let Some(account) = signed_in_account() else {
        return;
    };
    let last = remembered_assistants_account();
    if last.as_ref().is_some_and(|last| *last != account) {
        crate::plugin_update::account_changed(Default::default(), true);
    }
    if last.as_ref() != Some(&account) {
        remember_assistants_account(&account);
    }
}
/// Signs the assistants out when another account signed in, then learns the
/// account's analytics choice before the first sync without holding sign-in
/// long for it. The session is saved by then, so the sign-in stands even if
/// the assistants' sign-out fails.
async fn signed_in() -> Result<()> {
    if let Err(error) = tokio::task::spawn_blocking(assistants_follow_sign_in).await {
        eprintln!("Thencee couldn’t sign the assistants out: {error}");
    }
    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        crate::settings::pull_opt_out(),
    )
    .await;
    sync_now()
}
#[tauri::command(async)]
pub fn sync_now() -> Result<()> {
    SyncQueue::request_all(&db::open()?, Priority::User, "sync now")
}
#[tauri::command(async)]
pub fn rescan_project(project_id: String) -> Result<()> {
    let db = db::open()?;
    projects::active(&db, &project_id)?;
    SyncQueue::request(&db, &project_id, Priority::User, "retry")?;
    if db::daemon_running()? || sync::foreground_enabled(&db)? {
        return Ok(());
    }
    if db::get(&db, "backgroundHandoff")? == true {
        return Err("Scan retry queued. It will run when the sync service starts.".into());
    }
    let started = start_registered_agent();
    if started || db::daemon_running()? {
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    let message = "Scan retry queued. Allow Thencee in macOS Login Items, or turn off background sync in Settings to run it while Thencee is open.";
    #[cfg(not(target_os = "macos"))]
    let message =
        "Scan retry queued. Turn off background sync in Settings to run it while Thencee is open.";
    Err(message.into())
}

#[cfg(target_os = "macos")]
fn start_registered_agent() -> bool {
    #[cfg(debug_assertions)]
    if std::env::var_os("ORKA_TEST_HOME").is_some() {
        return false;
    }
    let target = format!(
        "gui/{}/{}",
        unsafe { libc::geteuid() },
        crate::profiles::label()
    );
    Command::new("/bin/launchctl")
        .args(["kickstart", &target])
        .output()
        .is_ok_and(|output| output.status.success())
}
#[cfg(target_os = "linux")]
fn start_registered_agent() -> bool {
    crate::linux_platform::background::start_registered()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn start_registered_agent() -> bool {
    false
}

#[tauri::command]
pub fn cancel_sync(project_id: String) -> Result<()> {
    SyncQueue::cancel(&db::open()?, &project_id)
}
#[tauri::command(async)]
pub fn sync_queue_state() -> Result<Value> {
    SyncQueue::states(&db::open()?, SyncQueue::now())
}
impl Progress for Channel<Value> {
    fn report(&self, update: Value) {
        let _ = self.send(update);
    }
}

#[tauri::command]
pub async fn cloud_action(
    action: String,
    input: Value,
    on_progress: Option<JavaScriptChannelId>,
    webview: tauri::Webview,
) -> Result<Value> {
    let progress = on_progress.map(|id| id.channel_on::<_, Value>(webview));
    run_cloud_action(
        action,
        input,
        progress.as_ref().map(|channel| channel as &dyn Progress),
    )
    .await
}
pub(crate) async fn run_cloud_action(
    action: String,
    input: Value,
    progress: Option<&dyn Progress>,
) -> Result<Value> {
    if action == "invite-capabilities" {
        let caps = sync::api("GET", "/v2/instance", None).await?;
        return Ok(json!({
            "email": caps["invites"]["email"] == true,
            "knowledgeRoles": caps["invites"]["knowledgeRoles"] == 1,
        }));
    }
    projects::cloud_action_scoped(action, input, None, progress).await
}
#[tauri::command]
pub fn cancel_project_setup() {
    projects::PROJECT_SETUP_CANCEL.fetch_add(1, Ordering::SeqCst);
}
#[derive(serde::Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum InvitePreview {
    Available {
        #[serde(rename = "projectName")]
        project_name: String,
        #[serde(rename = "expiresAt")]
        expires_at: String,
        /// Who sent the invite and how many people the project has, when the server says.
        #[serde(rename = "invitedBy", skip_serializing_if = "Option::is_none")]
        invited_by: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        teammates: Option<u64>,
    },
    Unavailable {
        #[serde(rename = "invitedBy", skip_serializing_if = "Option::is_none")]
        invited_by: Option<String>,
    },
    Unsupported,
}

impl InvitePreview {
    pub async fn fetch(token: &str, service: Option<String>) -> Result<Self> {
        if !INVITE_TOKEN.is_match(token) {
            return Err("Paste a valid Thencee invite link or token.".into());
        }
        let service = match service {
            Some(service) => service,
            None => db::get(&db::open()?, "config")?["apiUrl"]
                .as_str()
                .ok_or("Configure the service")?
                .to_string(),
        };
        let url = db::validate_url(&service)?;
        let sent = {
            reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(15))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|error| error.to_string())?
                .post(format!(
                    "{}{}",
                    url.as_str().trim_end_matches('/'),
                    projects::project_endpoint("preview-invite")?
                ))
                .json(&json!({"token": token}))
                .send()
                .await
        };
        let Ok(response) = sent else {
            return Ok(Self::Unsupported);
        };
        let status = response.status().as_u16();
        let body: Value = response.json().await.unwrap_or(Value::Null);
        let invited_by = body["invitedBy"]
            .as_str()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string);
        Ok(match status {
            200 => Self::Available {
                project_name: body["projectName"]
                    .as_str()
                    .ok_or("Unreadable invite preview")?
                    .into(),
                expires_at: body["expiresAt"]
                    .as_str()
                    .ok_or("Unreadable invite preview")?
                    .into(),
                invited_by,
                teammates: body["teammates"].as_u64(),
            },
            410 => Self::Unavailable { invited_by },
            _ => Self::Unsupported,
        })
    }
}

static INVITE_TOKEN: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^[a-f0-9]{48}$").unwrap());

#[tauri::command]
pub async fn invite_preview(token: String, service_url: Option<String>) -> Result<Value> {
    let preview = InvitePreview::fetch(&token, service_url).await?;
    serde_json::to_value(preview).map_err(|error| error.to_string())
}

#[cfg(test)]
mod invite_tests {
    use super::*;
    use std::io::{Read, Write};

    fn serve(status: u16, body: &'static str) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut request = [0; 4096];
            let _ = stream.read(&mut request);
            let _ = write!(
                stream,
                "HTTP/1.1 {status} Preview\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        });
        format!("http://127.0.0.1:{port}")
    }

    #[test]
    fn preview_reports_the_project_or_one_of_two_fallbacks() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let token = "ab".repeat(24);
        for (status, body, expected) in [
            (
                200,
                r#"{"projectName":"Acme","expiresAt":"2027-01-02T03:04:05.000Z"}"#,
                json!({"status":"available","projectName":"Acme","expiresAt":"2027-01-02T03:04:05.000Z"}),
            ),
            (
                200,
                r#"{"projectName":"Acme","expiresAt":"2027-01-02T03:04:05.000Z","invitedBy":"Maya","teammates":4}"#,
                json!({"status":"available","projectName":"Acme","expiresAt":"2027-01-02T03:04:05.000Z","invitedBy":"Maya","teammates":4}),
            ),
            (
                410,
                r#"{"error":"This invite is no longer valid. Ask the project owner for a new invite."}"#,
                json!({"status":"unavailable"}),
            ),
            (
                410,
                r#"{"error":"Expired","invitedBy":" Maya "}"#,
                json!({"status":"unavailable","invitedBy":"Maya"}),
            ),
            (
                404,
                r#"{"error":"Not found"}"#,
                json!({"status":"unsupported"}),
            ),
        ] {
            let service = serve(status, body);
            let preview = runtime
                .block_on(invite_preview(token.clone(), Some(service)))
                .unwrap();
            assert_eq!(preview, expected);
        }
        assert_eq!(
            runtime
                .block_on(invite_preview(
                    token.clone(),
                    Some("http://127.0.0.1:1".into())
                ))
                .unwrap(),
            json!({"status":"unsupported"})
        );
        assert!(runtime
            .block_on(invite_preview("short".into(), None))
            .is_err());
    }
}
#[tauri::command]
pub fn connect_project(id: String, path: String) -> Result<()> {
    let _lock = projects::lock()?;
    let db = db::open()?;
    projects::active(&db, &id)?;
    let mut p = db::rows(&db, "SELECT value FROM projects WHERE id=?", &[&id])?
        .into_iter()
        .next()
        .ok_or("Project not found; sync first")?;
    if p["sources"].is_array() {
        return Err("Use Add folders or Locate folder to connect a project source".into());
    }
    let root = PathBuf::from(path)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    if !root.is_dir() {
        return Err("Choose a folder".into());
    }
    for other in db::rows(&db, "SELECT value FROM projects WHERE id<>?", &[&id])? {
        if other["path"]
            .as_str()
            .is_some_and(|s| root.starts_with(s) || PathBuf::from(s).starts_with(&root))
        {
            return Err("Another project already covers this folder".into());
        }
    }
    if let Some(old) = p["path"].as_str() {
        if old != root.to_string_lossy() {
            return Err("Disconnect the project before changing its folder".into());
        }
    }
    native::Hooks::install_for_connection(&root)?;
    p["folderIdentity"] = json!(indexer::folder_identity(&root)?);
    p["path"] = json!(root);
    db::upsert(&db, "projects", &id, &id, &p)?;
    SyncQueue::request(&db, &id, Priority::User, "project")?;
    Ok(())
}
#[tauri::command]
pub fn disconnect_project(id: String) -> Result<()> {
    let _lock = projects::lock()?;
    let db = db::open()?;
    let mut p = db::rows(&db, "SELECT value FROM projects WHERE id=?", &[&id])?
        .into_iter()
        .next()
        .ok_or("Project not found")?;
    if p["sources"].is_array() {
        return Err("Choose the source folder to disconnect in Settings".into());
    }
    let root = p["path"].as_str().map(PathBuf::from);
    p["path"] = Value::Null;
    db::upsert(&db, "projects", &id, &id, &p)?;
    db.execute(
        &format!(
            "DELETE FROM bindings WHERE project=?{}",
            crate::pi_sessions::KEEP_COPY_BINDINGS
        ),
        [id],
    )
    .map_err(|e| e.to_string())?;
    if let Some(root) = root {
        crate::sources::remove_unused_hooks(&db, &root, p["folderIdentity"].as_str());
    }
    Ok(())
}
#[tauri::command]
pub async fn session_display_title(id: String) -> Result<Option<String>> {
    tauri::async_runtime::spawn_blocking(move || {
        let db = db::open()?;
        let resource = crate::local_resources::resource(&db, &id)?;
        if resource["kind"] != "session" || resource["deleted"] == true {
            return Err("Session unavailable".into());
        }
        let snapshot = crate::session_forks::reading_resource(&db, &resource)?;
        Ok(crate::session_presentation::title(&snapshot.records()?))
    })
    .await
    .map_err(|error| error.to_string())?
}

fn inspected_resource(
    db: &rusqlite::Connection,
    id: &str,
    conflict_id: Option<&str>,
) -> Result<crate::history::SessionRead> {
    transcript::inspection_source(db, id, conflict_id)?.read(db)
}

#[tauri::command]
pub async fn session_messages(
    id: String,
    conflict_id: Option<String>,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        let scope = db::CacheScope::current()?;
        let db = scope.open()?;
        let source = transcript::inspection_source(&db, &id, conflict_id.as_deref())?;
        let resource = &source.resource;
        if resource["deleted"] == true {
            return Ok(json!({"messages":[],"total":0,"offset":0,"removed":true}));
        }
        if resource["kind"] != "session" {
            return Err("Not a session".into());
        }
        let cached = if !source.stored && resource["nativeSession"] == true {
            transcript::cached_conversation(&scope, &transcript::conversation_key(resource, true), None)?.filter(|_| {
                crate::local_resources::unchanged_session_manifest(&db, resource).unwrap_or(false)
            })
        } else {
            None
        };
        let conversation = match cached {
            Some(turns) => turns,
            None => {
                let snapshot = source.read(&db)?;
                transcript::conversation_turns(&snapshot, scope, conflict_id)?
            }
        };
        let turns = &conversation.turns;
        let total = turns.len();
        let offset = offset.unwrap_or(0).min(total);
        let limit = limit.unwrap_or(40).clamp(1, 200);
        let end = (offset + limit).min(total);
        Ok(json!({"messages":&turns[offset..end],"total":total,"offset":offset,"sessionSnapshot":conversation.session_snapshot}))
    })
    .await
    .map_err(|error| error.to_string())?
}
#[tauri::command]
pub fn inspect_resource(
    id: String,
    file: String,
    conflict_id: Option<String>,
    max_bytes: Option<usize>,
) -> Result<Value> {
    let db = db::open()?;
    let snapshot = inspected_resource(&db, &id, conflict_id.as_deref())?;
    let r = &snapshot.resource;
    if r["deleted"] == true {
        return Ok(
            json!({"content":"This version removes the session from shared history.","previous":null,"paths":null}),
        );
    }
    if crate::team_compact_session::compact(r) {
        let records = snapshot.records()?;
        let transcript = native::transcript(&records);
        if max_bytes.is_some_and(|limit| transcript.len() > limit) {
            let session_snapshot =
                SessionSnapshotSelection::hashed(conflict_id, transcript::session_snapshot_hash(r));
            return Ok(
                json!({"content":null,"previous":null,"paths":null,"tooLarge":true,
                "size":transcript.len(),"sessionSnapshot":session_snapshot}),
            );
        }
        return Ok(json!({"content":transcript,"previous":null,"paths":null,
            "messages":native::transcript_messages(&records),
            "conversation":crate::session_presentation::conversation(&records)}));
    }
    if let Some(limit) = max_bytes.filter(|_| r["kind"] == "session" && file == "session.jsonl") {
        let records = snapshot.records()?;
        let transcript = native::transcript(&records);
        if transcript.len() > limit {
            let session_snapshot =
                SessionSnapshotSelection::hashed(conflict_id, transcript::session_snapshot_hash(r));
            return Ok(
                json!({"content":null,"previous":null,"paths":null,"tooLarge":true,"size":transcript.len(),"sessionSnapshot":session_snapshot}),
            );
        }
        return Ok(json!({"content":transcript,"previous":null,"paths":null}));
    }
    let f = r["files"]
        .as_array()
        .ok_or("Missing files")?
        .iter()
        .find(|f| f["path"] == file)
        .ok_or("File not found")?;
    let bytes = snapshot.read_blob(f["hash"].as_str().ok_or("Missing hash")?)?;
    let binding = indexer::binding(&db, &id)?;
    let previous = binding["previous"]["files"]
        .as_array()
        .and_then(|a| a.iter().find(|f| f["path"] == file))
        .and_then(|f| f["hash"].as_str())
        .and_then(|h| db::blob_read(h).ok())
        .and_then(|b| String::from_utf8(b).ok());
    let (content, messages, conversation) = if r["kind"] == "session" && file == "session.jsonl" {
        let records = snapshot.records()?;
        (
            Some(native::transcript(&records)),
            Some(native::transcript_messages(&records)),
            Some(crate::session_presentation::conversation(&records)),
        )
    } else {
        (String::from_utf8(bytes).ok(), None, None)
    };
    Ok(
        json!({"content":content,"previous":previous,"paths":if r["paths"].is_array() { &r["paths"] } else { &binding["paths"] },"messages":messages,"conversation":conversation}),
    )
}
#[tauri::command]
pub fn open_editor(id: String, file: String) -> Result<()> {
    let db = db::open()?;
    let b = indexer::binding(&db, &id)?;
    let r = inspected_resource(&db, &id, None)?.resource;
    if r["local"] == true || r["localChanges"] == true {
        let project =
            crate::governance::project(&db, r["projectId"].as_str().ok_or("Missing project")?)?;
        crate::sources::validate(
            &crate::sources::for_resource(&project, &r)
                .ok_or("Connect this resource's repository")?,
        )?;
    }
    if r["kind"] == "session" {
        return Err("Use Resume for sessions".into());
    }
    let mut path = PathBuf::from(
        (if r["paths"].is_array() {
            &r["paths"]
        } else {
            &b["paths"]
        })[0]
            .as_str()
            .ok_or("File is not materialized yet")?,
    );
    if r["kind"] == "skill" {
        path = path.join(packages::safe_relative(&file)?);
    }
    if !path.is_file() {
        return Err("File unavailable".into());
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("/usr/bin/open")
            .arg("-t")
            .arg(path)
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    native::open_default(path.as_os_str())
}
#[tauri::command]
pub fn session_action(
    id: String,
    action: String,
    conflict_id: Option<String>,
    selected: Option<String>,
) -> Result<()> {
    let db = db::open()?;
    let r = db::rows(&db, "SELECT value FROM resources WHERE id=?", &[&id])?
        .into_iter()
        .next()
        .ok_or("Session not found")?;
    let project = r["projectId"].as_str().ok_or("Missing project")?;
    projects::active(&db, project)?;
    if action == "delete" {
        let project_state = crate::governance::project(&db, project)?;
        if project_state["rolePolicies"].is_object()
            && project_state["role"] != "owner"
            && !(project_state["role"] == "admin" && r["access"]["mode"] == "publish")
        {
            return Err(
                "Only the Owner or an Admin with write access can delete shared content".into(),
            );
        }
    }
    let input = if let Some(c) = conflict_id {
        if !["keep", "override", "copy"].contains(&action.as_str()) {
            return Err("Invalid conflict action".into());
        }
        let selected = selected.ok_or("Choose a version")?;
        if !["current", "candidate"].contains(&selected.as_str()) {
            return Err("Invalid selection".into());
        }
        json!({"version":2,"id":Uuid::new_v4().to_string(),"projectId":project,"deviceId":db::device(&db)?,"resourceId":id,"expectedRevision":r["revision"],"conflictId":c,"action":action,"selected":selected})
    } else if action == "copy" {
        sync::queue_session_snapshot(&db, &r, &db::device(&db)?)?;
        return SyncQueue::request(&db, project, Priority::User, "session");
    } else if action == "delete" {
        let mut resource = r.clone();
        for key in [
            "projectId",
            "revision",
            "owner",
            "updatedBy",
            "updatedAt",
            "hash",
            "access",
        ] {
            resource
                .as_object_mut()
                .ok_or("Invalid resource")?
                .remove(key);
        }
        resource["deleted"] = json!(true);
        resource["files"] = json!([]);
        json!({"version":2,"id":Uuid::new_v4().to_string(),"projectId":project,"deviceId":db::device(&db)?,"baseRevision":r["revision"],"resource":resource})
    } else {
        return Err("Invalid session action".into());
    };
    if input["conflictId"].is_string() {
        sync::queue_session_resolution(&db, &input)?;
    } else {
        indexer::queue(&db, project, "/v2/sync/push", &input)?;
    }
    SyncQueue::request(&db, project, Priority::User, "session")
}
/// Pin the owner's explicit choice to the deleted revision and incoming version
/// that were actually reviewed. The server checks the same revision on delivery.
#[tauri::command]
pub fn resolve_session_recovery(
    project_id: String,
    id: String,
    expected_revision: i64,
    conflict_id: String,
    choice: String,
    single_candidate: bool,
) -> Result<()> {
    let mut db = db::open()?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    projects::active(&tx, &project_id)?;
    let changed = "The session changed. Review it again before choosing.";
    let current = db::rows(
        &tx,
        "SELECT value FROM resources WHERE project=? AND id=?",
        &[&project_id, &id],
    )?
    .into_iter()
    .next()
    .ok_or(changed)?;
    let conflicts = db::rows(
        &tx,
        "SELECT value FROM conflicts WHERE project=? AND json_extract(value,'$.resourceId')=?",
        &[&project_id, &id],
    )?;
    let conflict = conflicts
        .iter()
        .find(|c| c["id"] == conflict_id)
        .ok_or(changed)?;
    let incoming = &conflict["candidate"];
    if expected_revision <= 0
        || current["revision"] != expected_revision
        || current["kind"] != "session"
        || current["deleted"] != true
        || incoming["deleted"] != false
        || incoming["kind"] != "session"
        || incoming["resourceId"] != id
        || incoming["projectId"] != project_id
        || incoming["files"].as_array().is_none_or(Vec::is_empty)
        || (single_candidate && conflicts.len() != 1)
    {
        return Err(changed.into());
    }
    let user = db::get(&tx, "user")?;
    let (action, selected) = match choice.as_str() {
        "keep" => ("keep", "current"),
        "restore" => ("override", "candidate"),
        "copy" if !single_candidate => ("copy", "candidate"),
        _ => return Err("Invalid recovery choice".into()),
    };
    if user.as_str().is_none_or(str::is_empty)
        || (action == "copy"
            && (incoming["owner"] != user
                || conflict["author"] != user
                || (current["access"].is_object()
                    && (current["access"]["mode"] == "hidden"
                        || current["access"]["create"]
                            .as_str()
                            .is_some_and(|mode| mode != "publish")))))
        || (action != "copy"
            && (current["owner"] != user
                || (current["access"].is_object() && current["access"]["mode"] != "publish")))
    {
        return Err("You do not have permission to queue this choice.".into());
    }
    if single_candidate
        && (conflict["author"] != user
            || incoming["owner"] != user
            || incoming["updatedBy"] != user
            || incoming["source"] != current["source"]
            || incoming["sourceId"] != current["sourceId"]
            || incoming["logicalPath"] != current["logicalPath"]
            || conflict["revision"] != expected_revision
            || incoming["revision"] != expected_revision
            || conflict["deviceId"].as_str().is_none_or(str::is_empty)
            || incoming["updatedAt"]
                .as_str()
                .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                .is_none())
    {
        return Err(changed.into());
    }
    if single_candidate {
        let binding = indexer::binding(&tx, &id)?;
        let has_other_error: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM errors WHERE source=? AND error<>?)",
                rusqlite::params![
                    id,
                    "Session conflict: choose Keep, Override, or Create copy"
                ],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        if binding["needsCopy"] == true
            || matches!(
                binding["installationState"].as_str(),
                Some("update_available" | "review_pending" | "locally_modified")
            )
            || has_other_error
        {
            return Err("Local changes need individual review.".into());
        }
    } else {
        sync::retire_rejected_session_choices(&tx, &project_id, Some(&id))?;
    }
    let pending: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM outbox WHERE project=? AND coalesce(json_extract(value,'$.resourceId'),json_extract(value,'$.resource.resourceId'))=?)",
        rusqlite::params![project_id, id], |row| row.get(0)
    ).map_err(|e| e.to_string())?;
    if pending {
        return Err(
            "A change for this session is already queued. Check Sync before choosing again.".into(),
        );
    }
    let input = json!({"version":2,"id":Uuid::new_v4().to_string(),"projectId":project_id,"deviceId":db::device(&tx)?,"resourceId":id,"expectedRevision":expected_revision,"conflictId":conflict_id,"action":action,"selected":selected});
    sync::store_recovery_resolution(&tx, &input)?;
    SyncQueue::request(&tx, &project_id, Priority::User, "session")?;
    tx.commit().map_err(|e| e.to_string())
}
#[tauri::command]
pub async fn session_launch_options(
    id: String,
) -> Result<Vec<crate::session_launcher::LaunchOption>> {
    tauri::async_runtime::spawn_blocking(move || crate::session_launcher::options(&id))
        .await
        .map_err(|error| error.to_string())?
}
#[tauri::command]
pub async fn set_session_terminal(destination: crate::session_launcher::Destination) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || crate::session_launcher::set_terminal(destination))
        .await
        .map_err(|error| error.to_string())?
}
#[tauri::command]
pub async fn session_handoff_prompt(
    id: String,
    session_snapshot: Option<SessionSnapshotSelection>,
) -> Result<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(selection) = session_snapshot else {
            return crate::session_launcher::handoff_prompt(&id);
        };
        let db = db::open()?;
        let snapshot = transcript::validated_session_snapshot(&db, &id, &selection)?;
        crate::session_launcher::snapshot_handoff_prompt(
            &db,
            &snapshot,
            &snapshot.resource["revision"],
        )
    })
    .await
    .map_err(|error| error.to_string())?
}
#[tauri::command]
pub async fn resume_session(
    id: String,
    tool: String,
    destination: Option<crate::session_launcher::Destination>,
    fork: Option<bool>,
) -> Result<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        let tool = crate::session_launcher::Tool::parse(&tool)?;
        let destination = destination.unwrap_or(crate::session_launcher::Destination::Desktop);
        if fork.unwrap_or(false) {
            crate::session_launcher::launch(&id, tool, destination, true)
        } else {
            crate::session_launcher::resume(&id, tool, destination)
        }
    })
    .await
    .map_err(|error| error.to_string())?
}
#[tauri::command]
pub fn export_bundle(
    id: String,
    path: String,
    session_snapshot: Option<SessionSnapshotSelection>,
) -> Result<()> {
    let db = db::open()?;
    let path = PathBuf::from(path);
    let Some(snapshot) = session_snapshot else {
        return bundles::export(&db, &id, &path);
    };
    let resource = transcript::validated_session_snapshot(&db, &id, &snapshot)?;
    bundles::export_snapshot(&db, &resource, &path)
}
pub(crate) fn export_project_with_capture(
    cache: &db::CacheScope,
    project_id: &str,
    destination: &std::path::Path,
) -> Result<bool> {
    let capture_only: bool = cache
        .open_read_only()?
        .query_row(
            &format!(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=? AND {})",
                projects::CAPTURE_ONLY
            ),
            [project_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    let mut cached_only = false;
    if capture_only {
        if let Some(_workspace) = projects::try_lock()? {
            if db::CacheScope::current()? != *cache {
                return Err("The Thencee account or service changed during export. Export again from the project.".into());
            }
            let db = cache.open()?;
            cached_only = match sync::capture_held(&db, project_id) {
                Ok(complete) => !complete,
                Err(error) => {
                    let _ = sync::record_result(&db, project_id, Err(error));
                    true
                }
            };
        } else {
            cached_only = true;
        }
    }
    bundles::export_project(cache, project_id, destination)?;
    Ok(cached_only)
}

#[tauri::command]
pub async fn export_project(project_id: String, destination: String) -> Result<bool> {
    let cache = db::CacheScope::current()?;
    tauri::async_runtime::spawn_blocking(move || {
        export_project_with_capture(&cache, &project_id, &PathBuf::from(destination))
    })
    .await
    .map_err(|error| error.to_string())?
}
#[tauri::command]
pub fn import_bundle(
    project_id: String,
    path: String,
    source_id: Option<String>,
) -> Result<String> {
    let db = db::open()?;
    if db::rows(&db, "SELECT value FROM projects WHERE id=?", &[&project_id])?.is_empty() {
        return Err("Project not found".into());
    }
    projects::active(&db, &project_id)?;
    bundles::import_into_source(&db, &project_id, &PathBuf::from(path), source_id.as_deref())
}
#[tauri::command]
pub async fn retry_uploads(project_id: Option<String>) -> Result<()> {
    let scope = {
        let _lock = projects::lock()?;
        let db = db::open()?;
        let scope = if let Some(project) = &project_id {
            projects::active(&db, project)?;
            Some((
                db::get(&db, "user")?
                    .as_str()
                    .ok_or("Sign in required")?
                    .to_string(),
                db::get(&db, "config")?["apiUrl"]
                    .as_str()
                    .ok_or("Configure the service")?
                    .to_string(),
                project.clone(),
                db::get(&db, "sync")?,
                db::rows(&db,"SELECT json_object('error',error) FROM outbox WHERE project=? AND error IS NOT NULL AND (error NOT GLOB '4[0-9][0-9]:*' OR substr(error,1,3) IN ('401','408','429'))", &[&project])?
                    .into_iter()
                    .filter_map(|item| item["error"].as_str().map(str::to_string))
                    .collect::<Vec<_>>(),
            ))
        } else {
            None
        };
        // Retire definitive session refusals only after checking the accepted
        // resource. Retrying an uncertain request must keep its frozen ID.
        db.execute(
            "UPDATE outbox SET error=NULL WHERE
                (?1 IS NULL OR project=?1) AND ((?1 IS NULL AND path<>?4) OR error IS NULL OR error NOT GLOB '4[0-9][0-9]:*' OR substr(error,1,3) IN ('401','408','429'))
                AND (path<>'/v2/sessions/resolve' OR error IS NULL OR error NOT IN (?2,?3,?8))
                AND (error IS NULL OR error NOT IN (?5,?6,?7) OR path NOT IN ('/v2/sync/push','/local/context-share',?4)
                  OR json_extract(value,'$.resource.kind') IS NOT 'memory' OR json_extract(value,'$.resource.deleted') IS 1
                  OR json_extract(value,'$.resource.logicalPath') GLOB 'instructions/*')",
            rusqlite::params![project_id, sync::SESSION_CONFLICT_CHANGED, sync::PUBLISH_DENIED, crate::selective_sharing::QUEUE_PATH, crate::memory_upload_review::LOCAL_REVIEW, crate::memory_upload_review::CONTEXT_LIMIT, crate::selective_sharing::OWNER_DECISION_PENDING, sync::CONSUMER_PUBLISH_DENIED],
        ).map_err(|e| e.to_string())?;
        scope
    };
    if let Some((owner, origin, project, previous_sync, retried_errors)) = scope {
        tauri::async_runtime::spawn_blocking(move || {
            tokio::runtime::Runtime::new()
                .map_err(|error| error.to_string())?
                .block_on(sync::plugin_once(&owner, &origin, &project))?;
            let _lock = projects::wait_for_lock(std::time::Duration::from_secs(5))?;
            sync::settle_retry_error(
                &db::open()?,
                &owner,
                &origin,
                &previous_sync,
                &retried_errors,
            )
            .map(|_| ())
        })
        .await
        .map_err(|error| error.to_string())?
    } else {
        SyncQueue::request_all(&db::open()?, Priority::User, "retry")
    }
}
#[tauri::command]
pub fn background_agent(enabled: bool) -> Result<()> {
    match set_background(enabled)? {
        Background::Set => Ok(()),
        Background::NeedsLoginItem => {
            Err("Enable Thencee in macOS Login Items to start the sync service".into())
        }
    }
}
pub(crate) fn set_background(enabled: bool) -> Result<Background> {
    #[cfg(debug_assertions)]
    if std::env::var_os("ORKA_TEST_HOME").is_some() {
        if enabled {
            return Err(
                "Background sync can’t be enabled in this test build. Choose Not now to continue."
                    .into(),
            );
        }
        db::set(&db::open()?, "background", &json!(false))?;
        return Ok(Background::Set);
    }
    configure_background_agent(enabled)
}

#[cfg(target_os = "linux")]
fn configure_background_agent(enabled: bool) -> Result<Background> {
    let db = db::open()?;
    let previous = db::get(&db, "background")?.as_bool().unwrap_or(false);
    db::set(&db, "backgroundHandoff", &json!(enabled))?;
    let result = crate::linux_platform::background::configure(enabled).and_then(|()| {
        let saved = db::set(&db, "background", &json!(enabled));
        if saved.is_err() && previous != enabled {
            let _ = crate::linux_platform::background::configure(previous);
        }
        saved
    });
    db::set(&db, "backgroundHandoff", &json!(false))?;
    result.map(|()| Background::Set)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn configure_background_agent(enabled: bool) -> Result<Background> {
    if enabled {
        return Err("Background sync is unavailable on this platform".into());
    }
    db::set(&db::open()?, "background", &json!(false))?;
    Ok(Background::Set)
}

#[cfg(target_os = "macos")]
fn configure_background_agent(enabled: bool) -> Result<Background> {
    let home = db::home()?;
    let directory = home.join("Library/LaunchAgents");
    fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    let label = crate::profiles::label();
    let path = directory.join(format!("{label}.plist"));
    let uid = Command::new("/usr/bin/id")
        .arg("-u")
        .output()
        .map_err(|e| e.to_string())?;
    let domain = format!("gui/{}", String::from_utf8_lossy(&uid.stdout).trim());
    let db = db::open()?;
    db::set(&db, "backgroundHandoff", &json!(enabled))?;
    let _ = Command::new("/bin/launchctl")
        .args(["bootout", &domain, &path.to_string_lossy()])
        .output();
    let result = (|| -> Result<Background> {
        if enabled {
            let exe = crate::updates::executable()
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            let xml = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd"><plist version="1.0"><dict><key>Label</key><string>{label}</string><key>ProgramArguments</key><array><string>{exe}</string><string>--orka-agent</string><string>--profile</string><string>{profile}</string></array><key>RunAtLoad</key><true/><key>KeepAlive</key><true/><key>ThrottleInterval</key><integer>10</integer></dict></plist>"#,
                profile = crate::profiles::current()
            );
            db::atomic(&path, xml.as_bytes())?;
            let output = Command::new("/bin/launchctl")
                .args(["bootstrap", &domain, &path.to_string_lossy()])
                .output()
                .map_err(|e| e.to_string())?;
            if !output.status.success() {
                return Ok(Background::NeedsLoginItem);
            }
        } else if path.exists() {
            fs::remove_file(path).map_err(|e| e.to_string())?;
        }
        db::set(&db, "background", &json!(enabled))?;
        Ok(Background::Set)
    })();
    db::set(&db, "backgroundHandoff", &json!(false))?;
    result
}
pub fn ensure_agent() -> Result<()> {
    let db = db::open()?;
    db::set(&db, "backgroundHandoff", &json!(false))?;
    if db::get(&db, "background")?.is_null() && crate::onboarding::snapshot(&db)?["active"] == true
    {
        return Ok(());
    }
    if !db::get(&db, "background")?
        .as_bool()
        .unwrap_or(crate::sync::background_default())
    {
        return Ok(());
    }
    let lock = db::daemon_lock()?;
    use fs2::FileExt;
    if lock.try_lock_exclusive().is_err() {
        if db::get(&db, "daemon")?["executableIdentity"] != db::executable_identity()? {
            return background_agent(true);
        }
        return Ok(());
    }
    FileExt::unlock(&lock).map_err(|e| e.to_string())?;
    background_agent(true)
}

#[cfg(test)]
mod legal_link_tests {
    use super::legal_link_url;

    #[test]
    fn legal_links_open_only_the_published_docs() {
        assert_eq!(
            legal_link_url("terms"),
            Some("https://www.thencee.com/docs/terms")
        );
        assert_eq!(
            legal_link_url("privacy"),
            Some("https://www.thencee.com/docs/privacy")
        );
        assert_eq!(legal_link_url("https://example.com"), None);
        assert_eq!(legal_link_url(""), None);
    }
}
