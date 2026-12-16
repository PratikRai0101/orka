use crate::{
    db::{self, Result},
    host::TokenSource,
    indexer, native, packages,
    sync_queue::{Outcome, Priority, SyncQueue, WORKSPACE},
    sync_schedule::Interval,
};
use fs2::FileExt;
use rusqlite::{params, Transaction, TransactionBehavior};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    fs,
    ops::ControlFlow::{self, Break, Continue},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[cfg(test)]
thread_local! {
    static PULL_APPLIED_RESOURCES: std::cell::RefCell<std::collections::BTreeMap<String, usize>> = Default::default();
}

#[cfg(test)]
pub(crate) fn pull_applied_resources(project: &str) -> usize {
    PULL_APPLIED_RESOURCES.with_borrow(|counts| counts.get(project).copied().unwrap_or(0))
}

/// One pass over a project's queued uploads, for tests whose rows are queued by
/// another module. Returns whether a row is left for the next pass.
#[cfg(test)]
pub(crate) async fn drain_outbox_once(owner: &str, project: &Value) -> Result<bool> {
    let mut db = db::open()?;
    let mut pass = SyncPass::new(&mut db, owner, None);
    let flow = pass.drain_outbox(project).await?;
    Ok(flow.is_break() || !pass.deferred.is_empty())
}

/// How many uploads one pass over a project's queued uploads counts as pushed,
/// as a headless sync counts them.
#[cfg(all(test, unix))]
pub(crate) async fn pushed_once(owner: &str, project: &Value) -> Result<usize> {
    let mut db = db::open()?;
    let mut moved = HashMap::new();
    let mut pass = SyncPass::new(&mut db, owner, None);
    pass.moved = Some(&mut moved);
    let _ = pass.drain_outbox(project).await?;
    Ok(moved.values().map(|moved| moved.pushed).sum())
}

pub(crate) const SESSION_CONFLICT_CHANGED: &str = "409: Conflict changed; refresh before resolving";
pub(crate) const PUBLISH_DENIED: &str =
    "403: Publishing requires permission; save a draft or submit a suggestion";
/// The same refusal for a consumer, who only reads in this project.
pub(crate) const CONSUMER_PUBLISH_DENIED: &str = "403: knowledge_role_consumer: Publishing requires permission; save a draft or submit a suggestion";
/// Why a consumer can't publish. The app shows the same notice.
pub(crate) const CONSUMER_NOTICE: &str =
    "You’re a consumer in this project. You can read and post in the Inbox, but not publish.";

/// Whom a consumer asks for the contributor role, as Hosted MCP says. Only the
/// Owner changes an Admin's knowledge role.
pub(crate) fn contributor_approver(project: &Value) -> &'static str {
    if project["role"] == "admin" {
        "the project’s Owner"
    } else {
        "the project’s Owner or an Admin"
    }
}

/// Why this Mac refuses a consumer's share before asking the service, and whom
/// to ask for the contributor role.
pub(crate) fn consumer_refusal(project: &Value) -> String {
    format!(
        "{CONSUMER_NOTICE} Ask {} to make you a contributor.",
        contributor_approver(project)
    )
}
pub(crate) const EXACT_REVISION_CONFLICT: &str =
    "409: Resource changed; refresh and review the exact version again";
const PLAN_REVIEW_PENDING: &str = "Queued plan upload needs review";
pub(crate) const DESKTOP_VERSION_HEADER: &str = "X-Orka-Desktop-Version";

pub async fn api(method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
    let owner = db::get(&db::open()?, "user")?;
    api_as(
        owner.as_str().ok_or("Sign in required")?,
        method,
        path,
        body,
    )
    .await
}
async fn request(owner: &str, method: &str, path: &str) -> Result<reqwest::RequestBuilder> {
    let cfg = db::get(&db::open()?, "config")?;
    let base = cfg["apiUrl"].as_str().ok_or("Configure the service")?;
    request_at(owner, base, method, path).await
}
pub(crate) async fn request_at(
    owner: &str,
    base: &str,
    method: &str,
    path: &str,
) -> Result<reqwest::RequestBuilder> {
    let host = crate::host::get();
    let request = request_with(host.tokens(), owner, base, method, path).await?;
    if !matches!(method, "GET" | "HEAD") {
        host.check_checkout()?;
    }
    Ok(request)
}
async fn request_with(
    tokens: &dyn TokenSource,
    owner: &str,
    base: &str,
    method: &str,
    path: &str,
) -> Result<reqwest::RequestBuilder> {
    db::validate_url(base)?;
    Ok(reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?
        .request(
            method
                .parse::<reqwest::Method>()
                .map_err(|e| e.to_string())?,
            format!("{}{}", base.trim_end_matches('/'), path),
        )
        .header("X-Orka-Governance", "1")
        .bearer_auth(
            tokens
                .token(owner, base)
                .await
                .map_err(|e| format!("Sync authentication: {e}"))?,
        ))
}
pub(crate) async fn api_as(
    owner: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Result<Value> {
    let config = db::get(&db::open()?, "config")?;
    api_at(
        owner,
        config["apiUrl"].as_str().ok_or("Configure the service")?,
        method,
        path,
        body,
    )
    .await
}
pub(crate) async fn api_at(
    owner: &str,
    origin: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Result<Value> {
    api_at_with_header(owner, origin, method, path, body, None).await
}

pub(crate) async fn api_at_with_header(
    owner: &str,
    origin: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
    header: Option<(&'static str, &str)>,
) -> Result<Value> {
    let mut request = request_at(owner, origin, method, path).await?;
    if let Some((name, value)) = header {
        request = request.header(name, value);
    }
    send_api_request(request, path, body).await
}

/// The outcome of a request whose exact body bytes and error codes the caller owns.
pub(crate) enum Sent {
    /// The request never left this Mac.
    Unsent(String),
    /// The request may have reached the service, but no response was read.
    Unconfirmed,
    /// The service answered; an unreadable body is `Value::Null`.
    Response(u16, Value),
}

pub(crate) async fn send_json_bytes_at(
    owner: &str,
    origin: &str,
    method: &str,
    path: &str,
    body: Vec<u8>,
) -> Sent {
    let request = match request_at(owner, origin, method, path).await {
        Ok(request) => request,
        Err(error) => return Sent::Unsent(error),
    };
    let response = match request
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body)
        .send()
        .await
    {
        Ok(response) => response,
        // A refused connection cannot have delivered the body.
        Err(error) if error.is_connect() => {
            return Sent::Unsent("Cloud unavailable; local work stays queued".into())
        }
        Err(_) => return Sent::Unconfirmed,
    };
    let status = response.status().as_u16();
    match response.bytes().await {
        Ok(bytes) => {
            let mut body: Value = serde_json::from_slice(&bytes).unwrap_or_default();
            if !(200..300).contains(&status) {
                if let Some(error) = body.get_mut("error") {
                    if let Some(message) = error.as_str() {
                        *error = json!(crate::host::get().service_error_text(message));
                    }
                }
            }
            Sent::Response(status, body)
        }
        Err(_) => Sent::Unconfirmed,
    }
}

async fn send_api_request(
    mut request: reqwest::RequestBuilder,
    path: &str,
    body: Option<&Value>,
) -> Result<Value> {
    if let Some(body) = body {
        request = request.json(body);
    }
    let response = request
        .send()
        .await
        .map_err(|_| "Cloud unavailable; local work stays queued")?;
    let status = response.status();
    let value: Value = response.json().await.map_err(|_| {
        format!(
            "{}: Sync service returned an unreadable response",
            status.as_u16()
        )
    })?;
    if !status.is_success() {
        crate::host::get().observe_service_refusal(path, status.as_u16(), &value);
        return Err(SyncError::message(
            status.as_u16(),
            &value,
            "Service unavailable",
        ));
    }
    Ok(value)
}

pub(crate) async fn register_device(owner: &str, origin: &str, device: &str) -> Result<Value> {
    let capabilities = api_at(owner, origin, "GET", "/v2/projects/capabilities", None)
        .await
        .unwrap_or(Value::Null);
    if crate::host::get().standalone_project().is_some() {
        let registration =
            json!({"id":device,"name":"thencee engine","platform":std::env::consts::OS});
        post_device_registration(owner, origin, registration, false).await?;
        return Ok(capabilities);
    }
    let mut registration = crate::device_metadata::registration(device, &capabilities);
    if capabilities["deviceHardware"] == 1 {
        registration["hardwareFamily"] = json!(crate::device_metadata::local_family(&db::open()?)?);
    }
    post_device_registration(
        owner,
        origin,
        registration,
        capabilities["desktopAnalytics"] == 1,
    )
    .await?;
    Ok(capabilities)
}

pub(crate) async fn post_device_registration(
    owner: &str,
    origin: &str,
    registration: Value,
    report_desktop_version: bool,
) -> Result<()> {
    send_registration(registration, async |body| {
        let request = request_at(owner, origin, "POST", "/v2/devices").await?;
        let request = with_desktop_version(request, report_desktop_version);
        send_api_request(request, "/v2/devices", Some(body)).await?;
        Ok(())
    })
    .await
}

fn with_desktop_version(
    request: reqwest::RequestBuilder,
    report_desktop_version: bool,
) -> reqwest::RequestBuilder {
    if report_desktop_version {
        request.header(DESKTOP_VERSION_HEADER, env!("CARGO_PKG_VERSION"))
    } else {
        request
    }
}

async fn send_registration(
    mut registration: Value,
    mut post: impl AsyncFnMut(&Value) -> Result<()>,
) -> Result<()> {
    let Err(error) = post(&registration).await else {
        return Ok(());
    };
    if error != "400: Invalid request" {
        return Err(error);
    }
    match registration
        .as_object_mut()
        .and_then(|fields| fields.remove("privateName"))
    {
        Some(_) => post(&registration).await,
        None => Err(error),
    }
}
pub(crate) async fn upload(owner: &str, project: &str, resource: &Value) -> Result<()> {
    use crate::session_redaction::SessionRedactor;

    let session = resource["kind"] == "session";
    if let Some(title) = resource["title"].as_str().filter(|_| session) {
        SessionRedactor::check_upload(title.as_bytes())?;
    }
    let files = resource["files"]
        .as_array()
        .ok_or("Local upload: missing files")?;
    packages::reject_env_files(files).map_err(|e| format!("Local upload: {e}"))?;
    for f in files {
        let hash = f["hash"].as_str().ok_or("Local upload: missing hash")?;
        let bytes = db::blob_read(hash).map_err(|e| format!("Local upload: {e}"))?;
        if session {
            SessionRedactor::check_upload(&bytes)?;
        }
        let response = request(owner, "PUT", &format!("/v2/blobs/{project}/{hash}"))
            .await?
            .body(bytes)
            .send()
            .await
            .map_err(|_| "Blob upload failed; retry retained")?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let body = response.json().await.unwrap_or(Value::Null);
            return Err(SyncError::message(status, &body, "Blob upload rejected"));
        }
    }
    Ok(())
}
pub(crate) async fn download(owner: &str, resource: &Value) -> Result<()> {
    if resource["kind"] == "skill" {
        packages::reject_env_files(resource["files"].as_array().ok_or("Missing files")?)?;
    }
    let project = resource["projectId"].as_str().ok_or("Missing project")?;
    for f in resource["files"].as_array().ok_or("Missing files")? {
        let hash = f["hash"].as_str().ok_or("Missing hash")?;
        if db::blob_read(hash).is_ok() {
            continue;
        }
        let request = request(owner, "GET", &format!("/v2/blobs/{project}/{hash}")).await?;
        fetched_blob(
            request,
            hash,
            f["size"].as_u64().ok_or("Missing size")?,
            |bytes| {
                crate::host::get().check_checkout()?;
                db::blob(bytes).map_err(|error| format!("Local download: {error}"))
            },
        )
        .await?;
    }
    Ok(())
}

async fn fetched_blob<T>(
    request: reqwest::RequestBuilder,
    hash: &str,
    size: u64,
    consume: impl FnOnce(&[u8]) -> Result<T>,
) -> Result<T> {
    let response = request.send().await.map_err(|_| "Blob download failed")?;
    if !response.status().is_success() {
        return Err(format!(
            "{}: Blob download rejected",
            response.status().as_u16()
        ));
    }
    let bytes = response.bytes().await.map_err(|_| "Blob download failed")?;
    if !orka_sync::blob_matches(&bytes, hash, size) {
        return Err(orka_sync::BLOB_VERIFICATION_ERROR.into());
    }
    consume(&bytes)
}

pub(crate) async fn read_preview_blob<T>(
    owner: &str,
    origin: &str,
    project: &str,
    file: &Value,
    cached: &impl Fn(&str) -> Result<Vec<u8>>,
    consume: impl FnOnce(&[u8]) -> Result<T>,
) -> Result<T> {
    let hash = file["hash"].as_str().ok_or("Missing hash")?;
    let size = file["size"].as_u64().ok_or("Missing size")?;
    if let Some(bytes) = cached(hash).ok().filter(|bytes| bytes.len() as u64 == size) {
        return consume(&bytes);
    }
    let request = request_at(owner, origin, "GET", &format!("/v2/blobs/{project}/{hash}")).await?;
    fetched_blob(request, hash, size, consume).await
}
pub fn apply_event(db: &rusqlite::Connection, event: &Value) -> Result<()> {
    apply_resource_event(db, event, false)
}

pub(crate) fn apply_receipt_event(db: &rusqlite::Connection, event: &Value) -> Result<()> {
    apply_resource_event(db, event, true)
}

fn apply_resource_event(db: &rusqlite::Connection, event: &Value, receipt: bool) -> Result<()> {
    let r = &event["resource"];
    let project = r["projectId"].as_str().ok_or("Missing project")?;
    let id = r["resourceId"].as_str().ok_or("Missing resource")?;
    let current = db::rows(
        db,
        "SELECT value FROM resources WHERE id=? AND project=?",
        &[&id, &project],
    )?
    .into_iter()
    .next();
    if current
        .as_ref()
        .is_none_or(|c| c["revision"].as_u64().unwrap_or(0) <= r["revision"].as_u64().unwrap_or(0))
    {
        let mut next = r.clone();
        // A write receipt omits the viewer's access. A pull carries the
        // authoritative view, including any change in effective permission.
        if let Some(access) = current
            .as_ref()
            .and_then(|current| current.get("access"))
            .filter(|access| receipt && next["access"].is_null() && access.is_object())
        {
            next["access"] = access.clone();
        }
        db::upsert(db, "resources", id, project, &next)?;
        if r["source"] == "pi" && r["deleted"] == true {
            crate::pi_sessions::detach_copies(db, project, id)?;
        }
        db.execute(
            "DELETE FROM conflicts WHERE project=? AND json_extract(value,'$.resourceId')=?",
            params![project, id],
        )
        .map_err(|e| e.to_string())?;
        for c in event["conflicts"]
            .as_array()
            .ok_or("Missing conflict list")?
        {
            db::upsert(
                db,
                "conflicts",
                c["id"].as_str().ok_or("Missing conflict")?,
                project,
                c,
            )?;
        }
    }
    if let Some(related) = event["related"].as_array() {
        for e in related {
            let e = json!({"resource":e["resource"],"conflicts":e["conflicts"]});
            apply_resource_event(db, &e, receipt)?;
        }
    }
    if !event["activity"].is_null() {
        let a = &event["activity"];
        db.execute(
            "INSERT OR IGNORE INTO activity VALUES(?,?)",
            params![a["id"].as_str(), a.to_string()],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn copy_state_key(id: &str) -> String {
    format!("sessionCopy:{id}")
}

fn outbox_redaction_key(id: &str) -> String {
    format!("sessionOutboxRedaction:{id}")
}

fn unsent_session_key(id: &str) -> String {
    format!("sessionAutomaticUnsent:{id}")
}

fn session_outbox_rows(
    db: &rusqlite::Connection,
    project: &str,
    resource: &str,
) -> Result<Vec<Value>> {
    db::rows(
        db,
        "SELECT json_object('id',id,'path',path,'value',value,'error',error,'conflicted',EXISTS(
           SELECT 1 FROM conflicts WHERE project=?1 AND json_extract(value,'$.resourceId')=?2
         )) FROM outbox
         WHERE project=?1 AND (json_extract(value,'$.resource.resourceId')=?2
           OR json_extract(value,'$.resourceId')=?2) LIMIT 2",
        &[&project, &resource],
    )
}

fn replaceable_session_row(
    db: &rusqlite::Connection,
    rows: &[Value],
    base_revision: u64,
) -> Result<Option<(String, Value)>> {
    let [row] = rows else { return Ok(None) };
    if row["path"] != "/v2/sync/push" || !row["error"].is_null() || row["conflicted"] != 0 {
        return Ok(None);
    }
    let id = row["id"].as_str().ok_or("Missing request ID")?;
    let original = row["value"].as_str().ok_or("Missing queued change")?;
    let change: Value = serde_json::from_str(original).map_err(|error| error.to_string())?;
    if change["baseRevision"].as_u64() != Some(base_revision)
        || change["resource"]["kind"] != "session"
        || change["resource"]["deleted"] != false
        || db::get(db, &unsent_session_key(id))? != db::digest(original.as_bytes())
        || !db::get(db, &outbox_redaction_key(id))?.is_null()
        || !db::get(db, &indexer::held_capture_key(id))?.is_null()
    {
        return Ok(None);
    }
    Ok(Some((id.to_owned(), change)))
}

pub(crate) fn replaceable_automatic_session(
    db: &rusqlite::Connection,
    project: &str,
    resource: &str,
    base_revision: u64,
) -> Result<Option<String>> {
    let rows = session_outbox_rows(db, project, resource)?;
    Ok(replaceable_session_row(db, &rows, base_revision)?.map(|(id, _)| id))
}

pub(crate) fn queue_automatic_session(
    db: &rusqlite::Connection,
    project: &str,
    change: &Value,
    replaces: Option<&str>,
) -> Result<()> {
    let current = &change["resource"];
    let resource = current["resourceId"]
        .as_str()
        .ok_or("Missing resource ID")?;
    let id = change["id"].as_str().ok_or("Missing request ID")?;
    let base_revision = change["baseRevision"]
        .as_u64()
        .ok_or("Missing base revision")?;
    if change["projectId"] != project || current["kind"] != "session" || current["deleted"] != false
    {
        return Err("Invalid automatic session upload".into());
    }
    let path = "/v2/sync/push";
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)
        .map_err(|error| error.to_string())?;
    let rows = session_outbox_rows(&tx, project, resource)?;
    let encoded = change.to_string();
    if let Some(expected) = replaces {
        let (old, staged) = replaceable_session_row(&tx, &rows, base_revision)?
            .filter(|(old, staged)| {
                old == expected && old != id && staged["deviceId"] == change["deviceId"]
            })
            .ok_or("A queued session may already have been sent; local work was preserved")?;
        if staged["resource"]["sourceId"] != current["sourceId"]
            || staged["resource"]["source"] != current["source"]
            || staged["resource"]["logicalPath"] != current["logicalPath"]
            || staged["projectId"] != project
        {
            return Err(
                "The source of the queued session changed; local work was preserved".into(),
            );
        }
        crate::projects::require_sharing(&tx, project, "session")?;
        tx.execute(
            "UPDATE outbox SET id=?,value=? WHERE project=? AND path=? AND id=?",
            params![id, encoded, project, path, old],
        )
        .map_err(|error| error.to_string())?;
        release_automatic_session(&tx, &old)?;
    } else {
        if !rows.is_empty() {
            return Err("A session is already queued; local work was preserved".into());
        }
        indexer::queue(&tx, project, path, change)?;
    }
    db::set(
        &tx,
        &unsent_session_key(id),
        &json!(db::digest(encoded.as_bytes())),
    )?;
    tx.commit().map_err(|error| error.to_string())
}

fn release_automatic_session(db: &rusqlite::Connection, id: &str) -> Result<()> {
    db.execute("DELETE FROM meta WHERE key=?", [unsent_session_key(id)])
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn copy_source_snapshot(base: &Value) -> Result<Value> {
    if base["kind"] != "session"
        || base["deleted"] == true
        || base["files"].as_array().is_none_or(Vec::is_empty)
    {
        return Err("The cached session snapshot is unavailable; local work was preserved".into());
    }
    let mut snapshot = serde_json::Map::new();
    for field in [
        "resourceId",
        "sourceId",
        "kind",
        "source",
        "logicalPath",
        "title",
        "files",
        "deleted",
        "contextSources",
    ] {
        if let Some(value) = base.get(field).filter(|value| !value.is_null()) {
            snapshot.insert(field.into(), value.clone());
        }
    }
    Ok(Value::Object(snapshot))
}

fn store_session_snapshot(
    db: &rusqlite::Connection,
    source: &Value,
    device: &str,
    negotiate: bool,
) -> Result<Value> {
    let project = source["projectId"].as_str().ok_or("Missing project")?;
    let resource = source["resourceId"].as_str().ok_or("Missing resource")?;
    if source["revision"]
        .as_u64()
        .is_none_or(|revision| revision == 0)
    {
        return Err("The cached session revision is unavailable; local work was preserved".into());
    }
    let id = uuid::Uuid::new_v4().to_string();
    let request = json!({"version":2,"id":id,"projectId":project,"resourceId":resource,"deviceId":device,"expectedRevision":source["revision"],"sourceSnapshot":copy_source_snapshot(source)?});
    indexer::queue(db, project, "/v2/sessions/copy", &request)?;
    db::set(
        db,
        &copy_state_key(&id),
        &json!({"source":source,"negotiate":negotiate}),
    )?;
    Ok(request)
}

pub(crate) fn queue_session_snapshot(
    db: &rusqlite::Connection,
    source: &Value,
    device: &str,
) -> Result<Value> {
    let tx = db
        .unchecked_transaction()
        .map_err(|error| error.to_string())?;
    let request = store_session_snapshot(&tx, source, device, true)?;
    tx.commit().map_err(|error| error.to_string())?;
    Ok(request)
}

pub(crate) fn queue_session_copy(
    db: &rusqlite::Connection,
    binding: &Value,
    device: &str,
) -> Result<Value> {
    let tx = db
        .unchecked_transaction()
        .map_err(|error| error.to_string())?;
    let request = store_session_snapshot(&tx, &binding["base"], device, true)?;
    let mut binding = binding.clone();
    binding["copyRequest"] = request["id"].clone();
    db::upsert(
        &tx,
        "bindings",
        request["resourceId"].as_str().ok_or("Missing resource")?,
        request["projectId"].as_str().ok_or("Missing project")?,
        &binding,
    )?;
    tx.commit().map_err(|error| error.to_string())?;
    Ok(request)
}

fn selected_resolution_snapshot(db: &rusqlite::Connection, input: &Value) -> Result<Option<Value>> {
    let source = if input["selected"] == "candidate" {
        db::rows(db,"SELECT json_extract(value,'$.candidate') FROM conflicts WHERE id=? AND project=? AND json_extract(value,'$.resourceId')=?",&[&input["conflictId"].as_str(),&input["projectId"].as_str(),&input["resourceId"].as_str()])?
            .into_iter()
            .next()
    } else if input["selected"] == "current" {
        db::rows(db,"SELECT value FROM resources WHERE id=? AND project=? AND json_extract(value,'$.revision')=?",&[&input["resourceId"].as_str(),&input["projectId"].as_str(),&input["expectedRevision"].as_i64()])?
            .into_iter()
            .next()
    } else {
        None
    };
    Ok(source.filter(|source| {
        source["kind"] == "session"
            && source["resourceId"] == input["resourceId"]
            && source["projectId"] == input["projectId"]
    }))
}

pub(crate) fn queue_session_resolution(db: &rusqlite::Connection, input: &Value) -> Result<()> {
    let tx = db
        .unchecked_transaction()
        .map_err(|error| error.to_string())?;
    store_session_resolution(&tx, input, false)?;
    tx.commit().map_err(|error| error.to_string())
}

pub(crate) fn store_recovery_resolution(db: &rusqlite::Connection, input: &Value) -> Result<()> {
    store_session_resolution(db, input, true)
}

fn recovery_bytes_available(snapshot: &Value) -> Result<bool> {
    let store = db::BlobStore::current()?;
    Ok(snapshot["files"]
        .as_array()
        .is_some_and(|files| !files.is_empty() && store.all_present(files)))
}

/// A definitive refusal and the accepted resource together tell us whether a
/// queued choice can be retired. A candidate that still exists requires a new
/// individual decision. Transport errors and inaccessible receipts stay frozen.
pub(crate) fn retire_rejected_session_choices(
    tx: &Transaction<'_>,
    project: &str,
    reviewed_session: Option<&str>,
) -> Result<()> {
    let rows = db::rows(tx,
        "SELECT json_object('request',json(o.value),'current',json(r.value),'open',
            EXISTS(SELECT 1 FROM conflicts c WHERE c.project=o.project
                AND c.id=json_extract(o.value,'$.conflictId')
                AND json_extract(c.value,'$.resourceId')=r.id))
         FROM outbox o JOIN resources r ON r.project=o.project AND r.id=json_extract(o.value,'$.resourceId')
         WHERE o.project=?1 AND o.path='/v2/sessions/resolve' AND o.error IN (?2,?3,?5)
           AND json_extract(o.value,'$.projectId')=o.project AND json_extract(o.value,'$.id')=o.id
           AND json_extract(r.value,'$.kind')='session' AND json_type(o.value,'$.conflictId')='text'
           AND (?4 IS NULL OR r.id=?4)
           AND (json_extract(r.value,'$.revision') > json_extract(o.value,'$.expectedRevision')
                OR (?4 IS NOT NULL AND o.error IN (?3,?5)
                    AND json_extract(r.value,'$.revision')=json_extract(o.value,'$.expectedRevision')))",
        &[&project, &SESSION_CONFLICT_CHANGED, &PUBLISH_DENIED, &reviewed_session, &CONSUMER_PUBLISH_DENIED])?;
    for row in rows {
        let still_open = row["open"] == 1;
        if still_open && reviewed_session.is_none() {
            continue;
        }
        let request = &row["request"];
        let id = request["id"]
            .as_str()
            .ok_or("Missing rejected request ID")?;
        if !still_open {
            let selected = queued_session_snapshot(tx, request)?;
            if selected.is_none() && !db::get(tx, &copy_state_key(id))?.is_null() {
                // An unrecognized frozen record may still contain local work.
                // Older ID-only requests have no such record to preserve.
                continue;
            }
            let current = &row["current"];
            if let Some(selected) = selected.filter(|snapshot| {
                snapshot["deleted"] == false
                    && (request["action"] == "copy"
                        || current["deleted"] == true
                        || snapshot["files"] != current["files"])
            }) {
                // Keep an explicit copy or displaced candidate privately,
                // without binding the cloud snapshot to native history.
                if selected["owner"] != db::get(tx, "user")?
                    || !recovery_bytes_available(&selected)?
                {
                    // An older client could freeze the manifest before downloading the bytes.
                    continue;
                }
                let saved: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM drafts WHERE project=?1
                       AND json_extract(value,'$.resource.resourceId')=?2
                       AND json_extract(value,'$.resource.files')=?3
                       AND json_extract(value,'$.resource.owner')=?4
                       AND json_extract(value,'$.paths')='[]'
                       AND json_extract(value,'$.status')='local'
                       AND json_extract(value,'$.submission') IS NULL)",
                        params![
                            project,
                            selected["resourceId"].as_str(),
                            selected["files"].to_string(),
                            selected["owner"].as_str()
                        ],
                        |r| r.get(0),
                    )
                    .map_err(|e| e.to_string())?;
                if !saved {
                    let project = crate::governance::project(tx, project)?;
                    let source =
                        crate::sources::for_resource(&project, &selected).unwrap_or(project);
                    // This private copy belongs to this decision. A submitted or dismissed
                    // draft with the same content keeps its identity and history.
                    crate::governance::capture_as(
                        tx,
                        &source,
                        &selected,
                        &json!([]),
                        uuid::Uuid::new_v4().to_string(),
                    )?;
                }
            }
        }
        tx.execute("DELETE FROM outbox WHERE id=?", [id])
            .map_err(|error| error.to_string())?;
        clear_session_copy(tx, id)?;
    }
    Ok(())
}

fn store_session_resolution(
    db: &rusqlite::Connection,
    input: &Value,
    recovery: bool,
) -> Result<()> {
    let source = selected_resolution_snapshot(db, input)?
        .ok_or("The selected session version is unavailable; refresh before resolving")?;
    if recovery && source["deleted"] == false && !recovery_bytes_available(&source)? {
        return Err("Sync to download the incoming session, then choose again.".into());
    }
    indexer::queue(
        db,
        input["projectId"].as_str().ok_or("Missing project")?,
        "/v2/sessions/resolve",
        input,
    )?;
    let mut state = json!({"source":source,"resolution":input});
    if recovery && input["action"] == "copy" {
        // A recovered cloud copy has no claim on this Mac's original transcript.
        state["preserveOriginalBinding"] = json!(true);
    }
    db::set(
        db,
        &copy_state_key(input["id"].as_str().ok_or("Missing request ID")?),
        &state,
    )
}

pub(crate) fn prepare_session_copy(
    db: &rusqlite::Connection,
    input: &Value,
    latest_only: bool,
) -> Result<Value> {
    let id = input["id"].as_str().ok_or("Missing request ID")?;
    let key = copy_state_key(id);
    let mut state = db::get(db, &key)?;
    if state["negotiate"] != true {
        return Ok(input.clone());
    }
    let mut request = input.clone();
    if !latest_only {
        request
            .as_object_mut()
            .ok_or("Invalid session copy request")?
            .remove("sourceSnapshot");
    }
    let tx = db
        .unchecked_transaction()
        .map_err(|error| error.to_string())?;
    if tx
        .execute(
            "UPDATE outbox SET value=? WHERE id=? AND value=?",
            params![request.to_string(), id, input.to_string()],
        )
        .map_err(|error| error.to_string())?
        != 1
    {
        return Err("The queued session copy changed; retry was preserved".into());
    }
    state["negotiate"] = json!(false);
    db::set(&tx, &key, &state)?;
    tx.commit().map_err(|error| error.to_string())?;
    Ok(request)
}

pub(crate) fn queued_session_snapshot(
    db: &rusqlite::Connection,
    input: &Value,
) -> Result<Option<Value>> {
    let Some(id) = input["resourceId"].as_str() else {
        return Ok(None);
    };
    let state = match input["id"].as_str() {
        Some(request) => db::get(db, &copy_state_key(request))?,
        None => Value::Null,
    };
    if input["conflictId"].is_string() {
        if state["resolution"] == *input
            && state["source"]["kind"] == "session"
            && state["source"]["resourceId"] == input["resourceId"]
            && state["source"]["projectId"] == input["projectId"]
        {
            return Ok(Some(state["source"].clone()));
        }
        return selected_resolution_snapshot(db, input);
    }
    let mut wire = input["sourceSnapshot"].clone();
    if wire.is_object() {
        wire["projectId"] = input["projectId"].clone();
        wire["revision"] = input["expectedRevision"].clone();
    }
    let binding = indexer::binding(db, id)?;
    let current = db::rows(db, "SELECT value FROM resources WHERE id=?", &[&id])?
        .into_iter()
        .next()
        .unwrap_or(Value::Null);
    for source in [&state["source"], &wire, &binding["base"], &current] {
        if source["kind"] == "session"
            && source["resourceId"] == input["resourceId"]
            && source["projectId"] == input["projectId"]
            && source["revision"] == input["expectedRevision"]
        {
            return Ok(Some(source.clone()));
        }
    }
    Ok(None)
}

pub(crate) fn clear_session_copy(db: &rusqlite::Connection, id: &str) -> Result<()> {
    db.execute(
        "DELETE FROM meta WHERE key IN (?,?,?)",
        params![
            copy_state_key(id),
            outbox_redaction_key(id),
            unsent_session_key(id)
        ],
    )
    .map_err(|error| error.to_string())?;
    Ok(())
}

pub(crate) fn replace_unavailable_session_copy(
    db: &rusqlite::Connection,
    input: &Value,
    device: &str,
) -> Result<bool> {
    if input["sourceSnapshot"].is_object() {
        return Ok(false);
    }
    let Some(source) = queued_session_snapshot(db, input)? else {
        return Ok(false);
    };
    let resource = input["resourceId"].as_str().ok_or("Missing resource")?;
    let mut binding = indexer::binding(db, resource)?;
    let rebind = binding["needsCopy"] == true && binding["copyRequest"] == input["id"];
    if rebind
        && (binding["base"]["resourceId"] != input["resourceId"]
            || binding["base"]["projectId"] != input["projectId"]
            || binding["base"]["revision"] != input["expectedRevision"])
    {
        return Ok(false);
    }
    let tx = db
        .unchecked_transaction()
        .map_err(|error| error.to_string())?;
    let replacement = store_session_snapshot(&tx, &source, device, false)?;
    if rebind {
        binding["copyRequest"] = replacement["id"].clone();
        db::upsert(
            &tx,
            "bindings",
            resource,
            input["projectId"].as_str().ok_or("Missing project")?,
            &binding,
        )?;
    }
    if tx
        .execute("DELETE FROM outbox WHERE id=?", [input["id"].as_str()])
        .map_err(|error| error.to_string())?
        != 1
    {
        return Err("The queued session copy changed; local work was preserved".into());
    }
    clear_session_copy(&tx, input["id"].as_str().ok_or("Missing request ID")?)?;
    tx.commit().map_err(|error| error.to_string())?;
    Ok(true)
}

const OUTBOX_REDACTION_KEY: &str = "sessionOutboxRedactionPrepared";

fn redact_session_snapshot(snapshot: &mut Value) -> Result<()> {
    if snapshot["kind"] != "session" || crate::team_compact_session::compact(snapshot) {
        return Ok(());
    }
    if let Some(title) = snapshot["title"].as_str() {
        snapshot["title"] = json!(crate::session_redaction::SessionRedactor::text(title));
    }
    if snapshot["files"]
        .as_array()
        .is_some_and(|files| !files.is_empty())
    {
        snapshot["files"] = json!(crate::history::redacted_files(
            &snapshot["source"],
            &snapshot["files"]
        )?);
    }
    Ok(())
}

pub(crate) fn rebuild_unredacted_outbox(db: &rusqlite::Connection) -> Result<()> {
    rebuild_unredacted_outbox_for(db, None)
}

fn project_redaction_key(project: &str) -> String {
    format!("{OUTBOX_REDACTION_KEY}:{project}")
}

fn rebuild_unredacted_outbox_for(db: &rusqlite::Connection, project: Option<&str>) -> Result<()> {
    if db::get(db, OUTBOX_REDACTION_KEY)? == true {
        return Ok(());
    }
    let key = project.map_or_else(|| OUTBOX_REDACTION_KEY.to_string(), project_redaction_key);
    if db::get(db, &key)? == true {
        return Ok(());
    }
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Deferred)
        .map_err(|error| error.to_string())?;
    let previously_rebuilt = db::get(&tx, "sessionOutboxRedacted")? == true;
    let rows = db::rows(
        &tx,
        "SELECT json_object('id',id,'project',project,'path',path,'value',json(value),'error',error) FROM outbox WHERE (?1 IS NULL OR project=?1) AND (path='/v2/sessions/copy' OR (path='/v2/sync/push' AND json_extract(value,'$.resource.kind')='session')) ORDER BY rowid",
        &[&project],
    )?;
    let mut replacements = Vec::new();
    for row in rows {
        let project_id = row["project"].as_str().ok_or("Missing project")?;
        if project.is_none() && db::get(&tx, &project_redaction_key(project_id))? == true {
            continue;
        }
        let id = row["id"].as_str().ok_or("Missing request ID")?;
        let mut value = row["value"].clone();
        let mut state = db::get(&tx, &copy_state_key(id))?;
        let rebuilt = if row["path"] == "/v2/sessions/copy" {
            (|| {
                let mut source = queued_session_snapshot(&tx, &value)?
                    .ok_or("The selected session snapshot is unavailable")?;
                redact_session_snapshot(&mut source)?;
                value["sourceSnapshot"] = copy_source_snapshot(&source)?;
                state["source"] = source;
                Ok::<_, String>(())
            })()
        } else {
            redact_session_snapshot(&mut value["resource"])
        };
        let replacement = match rebuilt {
            Ok(())
                if previously_rebuilt
                    || value != row["value"]
                    || row["error"] == "409: Retry ID reused with different content" =>
            {
                json!({"value":value,"state":state})
            }
            Ok(()) => continue,
            Err(_) => json!({"drop":true}),
        };
        replacements.push((outbox_redaction_key(id), replacement));
    }
    tx.commit().map_err(|error| error.to_string())?;
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)
        .map_err(|error| error.to_string())?;
    for (key, replacement) in replacements {
        db::set(&tx, &key, &replacement)?;
    }
    db::set(&tx, &key, &json!(true))?;
    tx.commit().map_err(|error| error.to_string())?;
    Ok(())
}

pub(crate) fn replace_redacted_outbox(
    db: &rusqlite::Connection,
    queued: &mut Value,
) -> Result<bool> {
    let id = queued["id"].as_str().ok_or("Missing request ID")?;
    let project = queued["project"].as_str().ok_or("Missing project")?;
    let replacement = db::get(db, &outbox_redaction_key(id))?;
    if !replacement.is_object() {
        return Err("The queued session replacement is unavailable".into());
    }
    let tx = db
        .unchecked_transaction()
        .map_err(|error| error.to_string())?;
    if db::rows(&tx, "SELECT value FROM outbox WHERE id=?", &[&id])?.first()
        != Some(&queued["value"])
    {
        return Err("The queued session changed; retry was preserved".into());
    }
    if replacement["drop"] == true {
        tx.execute("DELETE FROM outbox WHERE id=?", [id])
            .map_err(|error| error.to_string())?;
        let push = queued["path"] == "/v2/sync/push";
        let resource = if push {
            queued["value"]["resource"]["resourceId"].as_str()
        } else {
            queued["value"]["resourceId"].as_str()
        };
        if let Some(resource) = resource {
            let mut binding = indexer::binding(&tx, resource)?;
            let rebind = if push {
                binding["lastSeenHash"].is_string()
            } else {
                binding["copyRequest"] == id
            };
            if rebind {
                if push {
                    binding["lastSeenHash"] = json!("");
                } else {
                    binding["copyRequest"] = Value::Null;
                }
                db::upsert(&tx, "bindings", resource, project, &binding)?;
            }
        }
        clear_session_copy(&tx, id)?;
        tx.commit().map_err(|error| error.to_string())?;
        return Ok(false);
    }
    let new_id = uuid::Uuid::new_v4().to_string();
    let mut value = replacement["value"].clone();
    value["id"] = json!(new_id);
    if tx
        .execute(
            "UPDATE outbox SET id=?,value=?,error=NULL WHERE id=?",
            params![new_id, value.to_string(), id],
        )
        .map_err(|error| error.to_string())?
        != 1
    {
        return Err("The queued session changed; retry was preserved".into());
    }
    if queued["path"] == "/v2/sessions/copy" {
        let mut state = replacement["state"].clone();
        state["negotiate"] = json!(false);
        db::set(&tx, &copy_state_key(&new_id), &state)?;
        let resource = value["resourceId"]
            .as_str()
            .ok_or("Missing copied resource")?;
        let mut binding = indexer::binding(&tx, resource)?;
        if binding["copyRequest"] == id {
            binding["copyRequest"] = json!(new_id);
            db::upsert(&tx, "bindings", resource, project, &binding)?;
        }
    }
    clear_session_copy(&tx, id)?;
    tx.commit().map_err(|error| error.to_string())?;
    queued["id"] = json!(new_id);
    queued["value"] = value;
    queued["error"] = Value::Null;
    Ok(true)
}

fn automatic_team_session(queued: &Value) -> bool {
    queued["path"] == "/v2/sync/push"
        && queued["value"]["resource"]["kind"] == "session"
        && queued["value"]["resource"]["deleted"] != true
}

async fn prepare_automatic_team_session(
    db: &rusqlite::Connection,
    owner: &str,
    origin: &str,
    project: &Value,
    queued: &mut Value,
    caps: &Value,
) -> Result<Option<Value>> {
    if caps["teamCompactSessions"] != 1 {
        if crate::team_compact_session::compact(&queued["value"]["resource"]) {
            return Err("409: The service does not accept compact team sessions.".into());
        }
        return Ok(None);
    }
    let include_tools = if crate::host::get().standalone_project().is_some() {
        false
    } else {
        let preference =
            crate::private_cloud::preferences("cloud-session-preferences", owner, origin, None)
                .await?;
        preference["includeToolCalls"] == true
    };
    let include_files = crate::settings::automatic_session_files(db, caps["sessionFiles"] == 1)?;
    if !crate::team_compact_session::needs_replacement(
        &queued["value"]["resource"],
        include_tools,
        include_files,
    )? {
        return Ok(None);
    }
    if caps["sessionUploadReconcile"] != 1 {
        return Err("409: The service cannot reconcile queued team sessions.".into());
    }
    let value = &queued["value"];
    let id = value["id"].as_str().ok_or("Missing request ID")?;
    let mut replacement = value.clone();
    let records = crate::history::resource_records(&replacement["resource"])?;
    let source = if include_files {
        crate::sources::for_resource(project, &replacement["resource"])
    } else {
        None
    };
    crate::team_compact_session::prepare(
        &mut replacement["resource"],
        &records,
        include_tools,
        source.as_ref().map(|source| (db, source)),
    )?;

    // Reconcile the old bytes before replacing their immutable request ID.
    // A lost response to the reconcile call can be retried with the same ID.
    let outcome = api_at(
        owner,
        origin,
        "POST",
        "/v2/sessions/reconcile",
        Some(&json!({"projectId":value["projectId"],"deviceId":value["deviceId"],"id":id})),
    )
    .await?;
    match outcome["status"].as_str() {
        Some("accepted") => Ok(Some(outcome["receipt"].clone())),
        Some("cancelled") => {
            db::set(db, &outbox_redaction_key(id), &json!({"value":replacement}))?;
            if replace_redacted_outbox(db, queued)? {
                Ok(None)
            } else {
                Err("The queued team session changed; retry was preserved.".into())
            }
        }
        _ => Err("The service returned an invalid session reconciliation".into()),
    }
}

pub(crate) fn acknowledge_session(
    db: &rusqlite::Connection,
    project: &str,
    path: &str,
    input: &Value,
    receipt: &Value,
) -> Result<()> {
    if input["resource"]["kind"] == "session"
        && input["resource"]["deleted"] != true
        && receipt["conflict"] == false
    {
        let id = input["resource"]["resourceId"]
            .as_str()
            .ok_or("Missing resource")?;
        let mut binding = indexer::binding(db, id)?;
        if !binding["nativeId"].is_null() {
            let shared = &receipt["event"]["resource"];
            let agent = crate::agent_sessions::snapshot_source(&input["resource"]["source"]);
            // As after a selected share, an OpenCode copy keeps the base it was
            // opened with: earlier versions delete that base once its mirror
            // is gone.
            if !agent || binding["paths"].as_array().is_none_or(Vec::is_empty) {
                binding["previous"] = binding["base"].clone();
                binding["base"] = shared.clone();
            }
            if agent {
                // A compact snapshot differs from the agent's own session.
                binding["writeGuard"] = json!(indexer::manifest_hash(&shared["files"]));
            }
            db::upsert(db, "bindings", id, project, &binding)?;
        }
    }
    let resolution_copy = path == "/v2/sessions/resolve" && input["action"] == "copy";
    if path == "/v2/sessions/copy" || resolution_copy {
        if resolution_copy {
            let id = input["id"].as_str().ok_or("Missing request ID")?;
            if db::get(db, &copy_state_key(id))?["preserveOriginalBinding"] == true {
                return clear_session_copy(db, id);
            }
        }
        let old = input["resourceId"]
            .as_str()
            .ok_or("Missing copied resource")?;
        let mut binding = indexer::binding(db, old)?;
        if (binding["needsCopy"] == true && binding["copyRequest"] == input["id"])
            || input["action"] == "copy"
        {
            let resource = &receipt["event"]["resource"];
            binding["base"] = resource.clone();
            binding["needsCopy"] = json!(false);
            binding["copyRequest"] = Value::Null;
            db.execute("DELETE FROM bindings WHERE id=?", [old])
                .map_err(|error| error.to_string())?;
            db::upsert(
                db,
                "bindings",
                resource["resourceId"].as_str().ok_or("Missing copy")?,
                project,
                &binding,
            )?;
        }
    }
    if matches!(path, "/v2/sessions/copy" | "/v2/sessions/resolve") {
        clear_session_copy(db, input["id"].as_str().ok_or("Missing request ID")?)?;
    }
    Ok(())
}

pub fn live_hash(binding: &Value, kind: &str, root: &Path) -> Result<Vec<String>> {
    let mut hashes = Vec::new();
    for path in binding["paths"].as_array().ok_or("Missing binding paths")? {
        let path = Path::new(path.as_str().ok_or("Invalid native path")?);
        let resolved;
        let path = if kind == "session" && binding["base"]["source"] == "codex" {
            resolved = crate::history::current_path(
                path,
                binding["nativeId"]
                    .as_str()
                    .ok_or("Missing native identity")?,
            )?;
            if resolved.starts_with(native::codex_home()?.join("archived_sessions")) {
                hashes.push(indexer::manifest_hash(&json!([])));
                continue;
            }
            resolved.as_path()
        } else {
            path
        };
        if !path.try_exists().map_err(|e| e.to_string())? {
            hashes.push(indexer::manifest_hash(&json!([])));
            continue;
        }
        let files = if kind == "skill" {
            json!(packages::directory(path)?)
        } else if kind == "session" {
            json!(crate::history::session_content(
                binding["base"]["source"]
                    .as_str()
                    .ok_or("Missing session source")?,
                path,
                Some(root)
            )?
            .manifest())
        } else if kind == "plan" {
            let source = binding["base"]["source"]
                .as_str()
                .ok_or("Missing plan source")?;
            crate::plans::path_base(root, source, path)?;
            json!([crate::plans::file(path)?.0])
        } else {
            json!([packages::file(path, "content.md")?])
        };
        hashes.push(indexer::manifest_hash(&files));
    }
    Ok(hashes)
}
fn project_memory(project: &Value, resource: &Value) -> Result<(PathBuf, PathBuf)> {
    let root = PathBuf::from(project["path"].as_str().ok_or("Connect a folder")?);
    let logical = resource["logicalPath"]
        .as_str()
        .ok_or("Missing logical path")?;
    if project["governed"] == true && !crate::governance::protected(resource) {
        return Ok((
            root.clone(),
            root.join(".orka/memory/resources")
                .join(resource["resourceId"].as_str().ok_or("Missing resource")?)
                .join("content.md"),
        ));
    }
    let path = if resource["source"] == "shared" {
        root.join(packages::safe_relative(
            logical
                .strip_prefix("instructions/")
                .ok_or("Invalid instruction path")?,
        )?)
    } else if resource["source"] == "claude" {
        let memory = indexer::claude_memory_target(&root)?;
        return Ok((
            memory.clone(),
            memory.join(packages::safe_relative(
                logical
                    .strip_prefix("claude/")
                    .ok_or("Invalid memory path")?,
            )?),
        ));
    } else {
        root.join(".orka/memory")
            .join(packages::safe_relative(logical)?)
    };
    Ok((root, path))
}
fn automatic_skill_binding(
    db: &rusqlite::Connection,
    project: &Value,
    resource: &Value,
    mut binding: Value,
) -> Result<Option<Value>> {
    let root = Path::new(project["path"].as_str().ok_or("Connect a folder")?);
    if !root.is_dir()
        || project["folderIdentity"].as_str().is_some_and(|identity| {
            !indexer::folder_identity_matches(root, identity).unwrap_or(false)
        })
    {
        return Err("Connected folder changed or unavailable; reconnect it in Settings".into());
    }
    let name = packages::safe_relative(
        resource["logicalPath"]
            .as_str()
            .ok_or("Missing skill path")?,
    )?;
    if name.components().count() != 1 {
        return Err("Skill must have a single folder name".into());
    }
    let paths = [
        root.join(".agents/skills").join(&name),
        root.join(".claude/skills").join(&name),
    ];
    let canonical_root = root.canonicalize().map_err(|error| error.to_string())?;
    let canonical_paths = [
        canonical_root.join(".agents/skills").join(&name),
        canonical_root.join(".claude/skills").join(&name),
    ];
    if binding["paths"].as_array().is_some_and(|mapped| {
        mapped.iter().any(|value| {
            let Some(path) = value.as_str().map(PathBuf::from) else {
                return true;
            };
            !paths.contains(&path)
                && !canonical_paths.contains(&path)
                && !path
                    .canonicalize()
                    .is_ok_and(|path| canonical_paths.contains(&path))
        })
    }) {
        return Err("Skill binding no longer matches the connected folder".into());
    }
    for folder in [root.join(".agents"), root.join(".claude")] {
        for path in [&folder, &folder.join("skills")] {
            if fs::symlink_metadata(path)
                .is_ok_and(|meta| meta.file_type().is_symlink() || !meta.is_dir())
            {
                return Err(
                    "Skill destination contains a symlink or file; local files preserved".into(),
                );
            }
        }
    }
    let copies = paths
        .iter()
        .map(|path| {
            let files = if path.try_exists().map_err(|error| error.to_string())? {
                packages::directory(path)?
            } else {
                Vec::new()
            };
            Ok((path, json!(files)))
        })
        .collect::<Result<Vec<_>>>()?;
    if crate::skill_reconciliation::kept(&binding, resource, &copies) {
        return Ok(None);
    }
    binding["paths"] = json!(paths);
    let guards: Vec<_> = copies
        .iter()
        .map(|(_, files)| indexer::manifest_hash(files))
        .collect();
    let empty = indexer::manifest_hash(&json!([]));
    let base = indexer::local_manifest_hash("skill", &binding["base"]["files"]);
    let incoming = indexer::local_manifest_hash("skill", &resource["files"]);
    if guards
        .iter()
        .any(|hash| hash != &empty && hash != &base && hash != &incoming)
    {
        use crate::skill_reconciliation::{reconcile, Outcome};
        match reconcile(db, project, resource, &mut binding, &copies)? {
            Outcome::Install => {}
            Outcome::Queued | Outcome::Retained => return Ok(None),
            Outcome::Review => return Err(crate::skill_reconciliation::LOCAL_EDITS.into()),
        }
    }
    binding["reviewedRevision"] = resource["revision"].clone();
    binding["guards"] = json!(guards);
    binding["installationState"] = json!("current");
    Ok(Some(binding))
}

fn guard_unbound_destinations(
    binding: &Value,
    resource: &Value,
    root: &Path,
    paths: &[PathBuf],
) -> Result<()> {
    let unbound: Vec<_> = paths
        .iter()
        .filter(|path| {
            !binding["paths"]
                .as_array()
                .is_some_and(|mapped| mapped.contains(&json!(path)))
        })
        .collect();
    if unbound.is_empty() {
        return Ok(());
    }
    let kind = resource["kind"].as_str().ok_or("Missing kind")?;
    let incoming = indexer::local_manifest_hash(kind, &resource["files"]);
    let empty = indexer::manifest_hash(&json!([]));
    let current = live_hash(&json!({"paths":unbound,"base":resource}), kind, root)?;
    if current
        .iter()
        .any(|hash| hash != &empty && hash != &incoming)
    {
        return Err("Unindexed local files preserved; incoming version staged. Review or index the local files in Thencee before applying this update.".into());
    }
    Ok(())
}

fn check_claude_memory_claim(
    db: &rusqlite::Connection,
    project_id: &str,
    id: &str,
    path: &Path,
) -> Result<()> {
    let claimed: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM bindings, json_each(bindings.value,'$.paths') AS paths WHERE bindings.project=?1 AND bindings.id<>?2 AND paths.value=?3 AND coalesce(json_extract(bindings.value,'$.base.deleted'),0)=0)",
        params![project_id, id, path.to_str().ok_or("Invalid memory path")?],
        |row| row.get(0),
    ).map_err(|e| e.to_string())?;
    if claimed {
        return Err(
            "Claude memory path belongs to another synced item; local file preserved".into(),
        );
    }
    Ok(())
}

pub(crate) fn local_sync_kind(kind: &str) -> bool {
    matches!(kind, "memory" | "skill" | "session" | "plan")
}

pub fn materialize(db: &rusqlite::Connection, project: &Value, resource: &Value) -> Result<()> {
    materialize_install(db, project, resource, false)
}

pub(crate) fn materialize_reviewed(
    db: &rusqlite::Connection,
    project: &Value,
    resource: &Value,
) -> Result<()> {
    materialize_install(db, project, resource, true)
}

fn materialize_install(
    db: &rusqlite::Connection,
    project: &Value,
    resource: &Value,
    reviewed: bool,
) -> Result<()> {
    let scoped;
    let project = if project["sources"].is_array() && !project["sourceId"].is_string() {
        let Some(source) = crate::sources::for_resource(project, resource) else {
            return Ok(());
        };
        scoped = source;
        &scoped
    } else {
        project
    };
    if !crate::sources::matches(project, resource) {
        return Err("Resource belongs to another repository".into());
    }
    crate::sources::validate(project)?;
    let kind = resource["kind"].as_str().unwrap_or("");
    if !local_sync_kind(kind) || (kind == "plan" && crate::plans::unknown_source(resource)) {
        return Ok(());
    }
    if resource["access"]["mode"] == "hidden" {
        return Err("Resource access denied; local files preserved".into());
    }
    let id = resource["resourceId"].as_str().ok_or("Missing resource")?;
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    if resource["kind"] == "skill" && !db::get(db, &format!("installation:{id}"))?.is_null() {
        return Err("Skill installation recovery pending; local copies preserved".into());
    }
    let mut b = crate::repair::binding(db, resource, indexer::binding(db, id)?)?;
    let original_binding = b.clone();
    if kind == "skill" {
        let scripts = orka_sync::skill_scripts::resource_manifest(resource);
        if resource["deleted"] != true && !scripts.is_empty() {
            let fingerprint = orka_sync::skill_scripts::fingerprint(&scripts);
            let previously_approved = b["approvedSkillScripts"]["projectId"] == project_id
                && b["approvedSkillScripts"]["fingerprint"] == fingerprint;
            if !reviewed
                && !previously_approved
                && !shared_script_approval(db, project_id, id, &fingerprint)?
            {
                b["availableRevision"] = resource["revision"].clone();
                b["pendingSkillScripts"] = json!({
                    "resourceId": id,
                    "title": resource["logicalPath"],
                    "revision": resource["revision"],
                    "fingerprint": fingerprint,
                    "scripts": scripts.keys().collect::<Vec<_>>(),
                });
                b["installationState"] = json!(if b["base"]["revision"].is_null() {
                    "review_pending"
                } else {
                    "update_available"
                });
                if b != original_binding {
                    db::upsert(db, "bindings", id, project_id, &b)?;
                }
                return Ok(());
            }
            if reviewed {
                b["approvedSkillScripts"] =
                    json!({"projectId":project_id,"fingerprint":fingerprint});
            }
        }
        if let Some(fields) = b.as_object_mut() {
            fields.remove("pendingSkillScripts");
        }
    }
    if kind == "skill" && resource["deleted"] == true && b["base"]["deleted"] == true {
        // A later deletion notice cannot claim a new private import of the same name.
        b["paths"] = json!([]);
        b["reviewedRevision"] = resource["revision"].clone();
        b["installationState"] = json!("current");
        crate::codex_skills::queue(db, project, false)?;
        return crate::repair::settle_deletion(db, project, resource, b);
    }
    if resource["kind"] == "skill" && b["mirrorReview"] == true {
        return Err(indexer::SKILL_MIRROR_REVIEW.into());
    }
    if project["governed"] == true
        && resource["kind"] == "skill"
        && resource["revision"].as_u64().unwrap_or(0) > 0
        && b["reviewedRevision"] != resource["revision"]
    {
        let Some(binding) = automatic_skill_binding(db, project, resource, b)? else {
            return Ok(());
        };
        b = binding;
    }
    if project["governed"] == true
        && crate::governance::protected(resource)
        && b["reviewedRevision"] != resource["revision"]
    {
        if let Some(current) = crate::attention::matching_instruction(db, project, resource, &b)? {
            if current != original_binding {
                db::upsert(db, "bindings", id, project_id, &current)?;
            }
            return Ok(());
        }
        b["availableRevision"] = resource["revision"].clone();
        b["installationState"] = json!(if b["base"]["revision"].is_null() {
            "review_pending"
        } else {
            "update_available"
        });
        if b != original_binding {
            db::upsert(
                db,
                "bindings",
                id,
                project["id"].as_str().ok_or("Missing project")?,
                &b,
            )?;
        }
        return Ok(());
    }
    if project["governed"] == true
        && resource["kind"] == "memory"
        && !crate::governance::protected(resource)
    {
        let destination = project_memory(project, resource)?.1;
        if b["paths"][0].as_str() != destination.to_str() {
            b["paths"] = Value::Null;
            b["writeGuard"] = Value::Null;
            b["guards"] = Value::Null;
            b["base"]["revision"] = json!(0);
        }
    }

    if kind == "plan" {
        crate::plans::validate(resource)?;
    }
    if kind == "skill" {
        packages::reject_env_files(resource["files"].as_array().ok_or("Missing files")?)?;
        if let Some(paths) = b["paths"].as_array() {
            for path in paths {
                let path = Path::new(path.as_str().ok_or("Invalid skill path")?);
                if path.exists() {
                    packages::check_skill_directory(path)?;
                }
            }
        }
    }
    if b["base"]["revision"] == resource["revision"]
        && b["base"]["deleted"] == resource["deleted"]
        && !(reviewed && kind == "skill")
    {
        if kind == "skill" {
            crate::codex_skills::queue(db, project, false)?;
        }
        if b != original_binding {
            db::upsert(db, "bindings", id, project_id, &b)?;
        }
        return Ok(());
    }
    let pending:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM outbox WHERE json_extract(value,'$.resource.resourceId')=? OR json_extract(value,'$.resourceId')=?)",params![id,id],|r|r.get(0)).map_err(|e|e.to_string())?;
    if kind == "plan" && pending && plan_upload_needs_review(db, project_id, id)? {
        return Err(PLAN_REVIEW_PENDING.into());
    }
    if pending || b["needsCopy"] == true {
        return Err("Local changes are queued; incoming version staged".into());
    }
    let has_conflict: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM conflicts WHERE json_extract(value,'$.resourceId')=?)",
            [id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if has_conflict {
        return Err("Session conflict: choose Keep, Override, or Create copy".into());
    }
    if crate::repair::deletion_complete(resource, &b)? {
        return crate::repair::settle_deletion(db, project, resource, b);
    }
    if kind == "session" && resource["deleted"] != true {
        // Sync keeps snapshots in Orka. Only an explicit launch creates native history.
        match resource["source"].as_str() {
            Some("claude") => {
                let records = crate::history::resource_records(resource)?;
                native::validate_session_import("claude", &records)?;
            }
            Some("codex") if !b["nativeId"].is_string() => {
                crate::history::History::resource(resource)?;
            }
            Some(source)
                if crate::agent_sessions::snapshot_source(source) && !b["nativeId"].is_string() =>
            {
                crate::history::resource_records(resource)?;
            }
            Some("codex") => (),
            Some(source) if crate::agent_sessions::snapshot_source(source) => (),
            _ => return Err("Unknown session tool".into()),
        }
        if b["nativeId"].is_string() {
            b["availableRevision"] = resource["revision"].clone();
            b["availableManifest"] = json!(indexer::manifest_hash(&resource["files"]));
        } else {
            b["previous"] = b["base"].clone();
            b["base"] = resource.clone();
            b["paths"] = json!([]);
            b["guards"] = json!([]);
            b["managed"] = json!(true);
            b["installationState"] = json!("current");
            b["lastSeenHash"] = json!(indexer::manifest_hash(&resource["files"]));
            b["writeGuard"] = b["lastSeenHash"].clone();
        }
        return db::upsert(db, "bindings", id, project_id, &b);
    }
    if kind == "session" {
        if let Some(n) = b["nativeId"].as_str() {
            if native::active(db, n, resource["source"].as_str().ok_or("Missing tool")?) {
                return Err("Open session: incoming version staged".into());
            }
        }
    }
    if b["paths"].is_array() && !(kind == "memory" && resource["source"] == "codex") {
        let expected = b["writeGuard"].as_str().unwrap_or("");
        let base = indexer::local_manifest_hash(kind, &b["base"]["files"]);
        if live_hash(
            &b,
            kind,
            Path::new(project["path"].as_str().ok_or("Connect a folder")?),
        )?
        .iter()
        .enumerate()
        .any(|(i, h)| h != b["guards"][i].as_str().unwrap_or(expected) && h != &base)
        {
            return Err("Files changed during sync; incoming version staged".into());
        }
    }
    let root = PathBuf::from(project["path"].as_str().ok_or("Connect a folder")?);
    if !root.is_dir() {
        return Err("Connected folder unavailable".into());
    }
    let previous = b["base"].clone();
    if resource["deleted"] == true {
        if kind == "skill" && project["governed"] == true {
            let paths = b["paths"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|p| {
                    p.as_str()
                        .map(PathBuf::from)
                        .ok_or("Invalid path".to_string())
                })
                .collect::<Result<Vec<_>>>()?;
            packages::install_mirrors(db, project, id, &paths, &[])?;
            for path in paths {
                fs::remove_dir(path).map_err(|e| e.to_string())?;
            }
        } else if kind == "session" && resource["source"] == "codex" {
            if let Some(n) = b["nativeId"].as_str() {
                native::Rpc::connect()?.call("thread/archive", json!({"threadId":n}))?;
            }
        } else if kind == "memory" && resource["source"] == "claude" {
            for path in b["paths"].as_array().into_iter().flatten() {
                let path = Path::new(path.as_str().ok_or("Invalid memory path")?);
                let (base, expected) =
                    if project["governed"] == true && !crate::governance::protected(resource) {
                        project_memory(project, resource)?
                    } else {
                        let base = indexer::claude_memory_base(&root, path)?;
                        let relative = resource["logicalPath"]
                            .as_str()
                            .and_then(|p| p.strip_prefix("claude/"))
                            .ok_or("Invalid Claude memory path")?;
                        let expected = base.join(packages::safe_relative(relative)?);
                        (base, expected)
                    };
                if path != expected {
                    return Err("Unexpected Claude memory deletion path".into());
                }
                check_claude_memory_claim(db, project_id, id, path)?;
                match fs::symlink_metadata(path) {
                    Ok(meta) if meta.is_file() => {
                        packages::safe_directory(&base, path.parent().ok_or("Missing parent")?)?;
                        fs::remove_file(path).map_err(|e| e.to_string())?;
                    }
                    Ok(_) => return Err("Claude memory deletion requires a regular file".into()),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(e) => return Err(e.to_string()),
                }
            }
        } else if let Some(paths) = b["paths"].as_array() {
            for p in paths {
                let p = Path::new(p.as_str().ok_or("Invalid path")?);
                let base = if kind == "plan" {
                    crate::plans::path_base(
                        &root,
                        resource["source"].as_str().ok_or("Missing plan source")?,
                        p,
                    )?
                } else if p.starts_with(&root) {
                    root.clone()
                } else {
                    native::claude_home()?
                };
                packages::safe_directory(&base, p.parent().ok_or("Missing parent")?)?;
                if fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()) {
                    return Err("Deletion target is a symlink".into());
                }
                if p.is_dir() {
                    fs::remove_dir_all(p).map_err(|e| e.to_string())?;
                } else if p.exists() {
                    fs::remove_file(p).map_err(|e| e.to_string())?;
                }
            }
        }
        b["base"] = resource.clone();
        b["lastSeenHash"] = json!(indexer::manifest_hash(&json!([])));
        b["writeGuard"] = b["lastSeenHash"].clone();
    } else {
        let files = resource["files"].as_array().ok_or("Missing files")?;
        let paths = if kind == "skill" {
            let name =
                packages::safe_relative(resource["logicalPath"].as_str().ok_or("Missing path")?)?;
            if name.components().count() != 1 {
                return Err("Skill must have a single folder name".into());
            }
            let paths = vec![
                root.join(".agents/skills").join(&name),
                root.join(".claude/skills").join(&name),
            ];
            // A Team skill takes the place of an Only me copy delivered there.
            crate::private_cloud::delivery::yield_to_team(db, &paths)?;
            guard_unbound_destinations(&b, resource, &root, &paths)?;
            packages::install_mirrors(db, project, id, &paths, files)?;
            paths
        } else if kind == "plan" {
            let path = b["paths"][0]
                .as_str()
                .map(PathBuf::from)
                .unwrap_or(crate::plans::destination(&root, resource)?);
            let base = crate::plans::path_base(
                &root,
                resource["source"].as_str().ok_or("Missing plan source")?,
                &path,
            )?;
            guard_unbound_destinations(&b, resource, &root, std::slice::from_ref(&path))?;
            let accepted_file = files.first().ok_or("Missing plan file")?;
            if !crate::plans::file(&path).is_ok_and(|(local_file, _)| &local_file == accepted_file)
            {
                fs::create_dir_all(&base).map_err(|e| e.to_string())?;
                packages::write_file(&base, &path, accepted_file)?;
            }
            vec![path]
        } else {
            let (base, path) = if project["governed"] != true
                && b["paths"].is_array()
                && resource["source"] == "claude"
            {
                let path = PathBuf::from(b["paths"][0].as_str().ok_or("Invalid memory path")?);
                let base = indexer::claude_memory_base(&root, &path)?;
                let relative = resource["logicalPath"]
                    .as_str()
                    .and_then(|p| p.strip_prefix("claude/"))
                    .ok_or("Invalid Claude memory path")?;
                if path != base.join(packages::safe_relative(relative)?) {
                    return Err("Unexpected Claude memory write path".into());
                }
                (base, path)
            } else {
                project_memory(project, resource)?
            };
            if resource["source"] == "claude" {
                check_claude_memory_claim(db, project_id, id, &path)?;
            }
            guard_unbound_destinations(&b, resource, &root, std::slice::from_ref(&path))?;
            let accepted_file = files.first().ok_or("Missing memory file")?;
            let blobs = db::BlobStore::current()?;
            let already_matches = fs::symlink_metadata(&path)
                .is_ok_and(|meta| meta.is_file() && !meta.file_type().is_symlink())
                && path
                    .parent()
                    .is_some_and(|parent| packages::safe_directory(&base, parent).is_ok())
                && blobs.all_present(std::slice::from_ref(accepted_file))
                && crate::scan_cache::package_file(db, &blobs, &path, "content.md").is_ok_and(
                    |local| {
                        local["hash"] == accepted_file["hash"]
                            && local["size"] == accepted_file["size"]
                            && local["executable"] == accepted_file["executable"]
                    },
                );
            if !already_matches {
                fs::create_dir_all(&base).map_err(|e| e.to_string())?;
                packages::write_file(&base, &path, accepted_file)?;
            }
            vec![path]
        };
        b["paths"] = json!(paths);
        b["base"] = resource.clone();
        b["writeGuard"] = json!(indexer::manifest_hash(&resource["files"]));
        if kind == "plan" || resource["source"] != "codex" || b["lastSeenHash"].is_null() {
            b["lastSeenHash"] = b["writeGuard"].clone();
        }
    }
    b["previous"] = previous;
    b["managed"] = json!(true);
    b["installationState"] = json!("current");
    if kind == "skill" {
        b["skillReviewFingerprint"] = Value::Null;
        b["keptLocalSkill"] = Value::Null;
        crate::codex_skills::queue(db, project, true)?;
    }
    b["guards"] = json!(live_hash(
        &b,
        kind,
        Path::new(project["path"].as_str().ok_or("Connect a folder")?)
    )?);
    db::upsert(db, "bindings", id, project_id, &b)?;
    if kind == "session" && resource["source"] == "codex" {
        if let Some(native_id) = b["nativeId"].as_str() {
            crate::codex_import::finish(db, native_id)?;
        }
    }
    Ok(())
}

pub(crate) fn shared_script_approval(
    db: &rusqlite::Connection,
    project: &str,
    resource: &str,
    fingerprint: &str,
) -> Result<bool> {
    let owner = db::get(db, "user")?;
    let config = db::get(db, "config")?;
    let (Some(owner), Some(service)) = (owner.as_str(), config["apiUrl"].as_str()) else {
        return Ok(false);
    };
    let Ok(service) = db::validate_url(service.trim()) else {
        return Ok(false);
    };
    let path = orka_sync::skill_scripts::marker(
        &db::home()?,
        [
            service.as_str().trim_end_matches('/'),
            owner,
            project,
            resource,
        ],
        fingerprint,
        "approved",
    );
    Ok(orka_sync::skill_scripts::approved(&path))
}
pub(crate) fn progress(
    db: &rusqlite::Connection,
    label: &str,
    detail: Option<&str>,
    completed: usize,
    total: Option<usize>,
) -> Result<()> {
    set_progress(
        db,
        json!({"label":label,"detail":detail,"completed":completed,"total":total}),
    )
}

#[derive(Clone, Copy)]
enum Direction {
    Upload,
    Download,
}

fn transfer_progress(
    db: &rusqlite::Connection,
    direction: Direction,
    label: &str,
    detail: Option<&str>,
    completed: usize,
    total: Option<usize>,
) -> Result<()> {
    let direction = match direction {
        Direction::Upload => "upload",
        Direction::Download => "download",
    };
    set_progress(
        db,
        json!({"label":label,"detail":detail,"completed":completed,"total":total,"direction":direction}),
    )
}

fn set_progress(db: &rusqlite::Connection, mut value: Value) -> Result<()> {
    if let Some(project) = SyncQueue::progress_project(db)? {
        value["projectId"] = json!(project);
    }
    db::set(db, "syncProgress", &value)
}

pub struct Summary {
    pub status: Value,
    pub progress: Value,
    pub project_count: usize,
    pub pending: u64,
    pub issues: u64,
}
impl Summary {
    pub fn read(db: &rusqlite::Connection, running: bool) -> Result<Self> {
        let projects = db::rows(
            db,
            &format!(
                "SELECT json_object('pending',(SELECT count(*) FROM outbox WHERE project=p.id),\
                 'issues',(SELECT count(*) FROM outbox WHERE project=p.id AND error IS NOT NULL AND error<>?1)+(SELECT count(*) FROM conflicts WHERE project=p.id)+(SELECT count(*) FROM errors WHERE source=p.id OR substr(source,1,length(p.id)+1)=p.id||':' OR source IN (SELECT id FROM resources WHERE project=p.id)))\
                 FROM projects p WHERE {} AND json_extract(p.value,'$.removedAt') IS NULL AND CASE WHEN json_type(p.value,'$.sources')='array' THEN EXISTS(SELECT 1 FROM json_each(p.value,'$.sources') WHERE json_extract(json_each.value,'$.removedAt') IS NULL AND coalesce(json_extract(json_each.value,'$.path'),'')<>'') ELSE coalesce(json_extract(p.value,'$.path'),'')<>'' END",
                crate::projects::ACTIVE
            ),
            &[&crate::selective_sharing::OWNER_DECISION_PENDING],
        )?;
        let pending = projects
            .iter()
            .filter_map(|project| project["pending"].as_u64())
            .sum();
        let project_issues: u64 = projects
            .iter()
            .filter_map(|project| project["issues"].as_u64())
            .sum();
        let account_issues: u64 = db
            .query_row(
                "SELECT count(*) FROM errors WHERE source LIKE 'history:unattributed:%'",
                [],
                |row| row.get::<_, i64>(0).map(|count| count as u64),
            )
            .map_err(|error| error.to_string())?;
        let status = db::get(db, "sync")?;
        let issues = (project_issues + account_issues).max(u64::from(
            status["error"]
                .as_str()
                .is_some_and(|error| !error.is_empty()),
        ));
        Ok(Self {
            status,
            progress: current_progress(db, running)?,
            project_count: projects.len(),
            pending,
            issues,
        })
    }
}

pub fn current_progress(db: &rusqlite::Connection, running: bool) -> Result<Value> {
    if !running || !db::get(db, "user")?.is_string() {
        return Ok(Value::Null);
    }
    let current = db::get(db, "syncProgress")?;
    if !current.is_null() {
        return Ok(current);
    }
    let request = db::get(db, "syncRequest")?;
    if request.is_string() && request != db::get(db, "syncHandledRequest")? {
        return Ok(json!({"label":"Waiting for sync to start…"}));
    }
    Ok(Value::Null)
}

struct PullPosition {
    cursor: i64,
    policy_revision: Value,
}

impl PullPosition {
    fn save(&self, db: &rusqlite::Connection, project: &str) -> Result<()> {
        db::set(
            db,
            &format!("policyRevision:{project}"),
            &self.policy_revision,
        )?;
        db.execute("INSERT INTO cursors VALUES(?,?) ON CONFLICT(project) DO UPDATE SET cursor=excluded.cursor", params![project, self.cursor]).map_err(|e| e.to_string())?;
        Ok(())
    }
}

async fn pull(
    owner: &str,
    db: &mut rusqlite::Connection,
    project: &str,
    name: &str,
) -> Result<Option<PullPosition>> {
    let host = crate::host::get();
    let standalone = host.standalone_project().is_some();
    let mut position = PullPosition {
        cursor: db
            .query_row(
                "SELECT cursor FROM cursors WHERE project=?",
                [project],
                |row| row.get(0),
            )
            .unwrap_or(0),
        policy_revision: db::get(db, &format!("policyRevision:{project}"))?,
    };
    let mut downloaded = 0;
    loop {
        transfer_progress(
            db,
            Direction::Download,
            "Downloading updates",
            Some(&format!("{name} · {downloaded} updates received")),
            downloaded,
            None,
        )?;
        let response = api_as(
            owner,
            "GET",
            &format!(
                "/v2/sync/pull?projectId={project}&cursor={}&governance=1&policyRevision={}",
                position.cursor,
                position.policy_revision.as_i64().unwrap_or(-1)
            ),
            None,
        )
        .await?;
        host.check_checkout()?;
        if response["reset"] == true {
            crate::governance::reset(db, project, &response["events"])?;
        }
        downloaded += response["events"]
            .as_array()
            .ok_or("Invalid event feed")?
            .len();
        let tx = db.transaction().map_err(|e| e.to_string())?;
        position = PullPosition {
            cursor: response["cursor"].as_i64().ok_or("Invalid sync cursor")?,
            policy_revision: response["policyRevision"].clone(),
        };
        if !standalone {
            position.save(&tx, project)?;
        }
        let requests = response
            .get("requests")
            .filter(|requests| !requests.is_null())
            .cloned()
            .unwrap_or_else(|| json!([]));
        db::set(&tx, &format!("requests:{project}"), &requests)?;
        if let Some(held) = response.get("heldMemoryIds") {
            let ids: Vec<String> =
                serde_json::from_value(held.clone()).map_err(|_| "Invalid held memory IDs")?;
            db::set(&tx, &format!("held-memory-ids:{project}"), &json!(ids))?;
        }
        crate::governance::reconcile_request_page(
            &tx,
            project,
            &requests,
            response["hasMore"] != true,
        )?;
        for e in response["events"].as_array().ok_or("Invalid events")? {
            apply_event(&tx, e)?;
        }
        if response["hasMore"] != true {
            retire_rejected_session_choices(&tx, project, None)?;
        }
        db::set(&tx, &format!("presence:{project}"), &response["presence"])?;
        tx.commit().map_err(|e| e.to_string())?;
        if response["hasMore"] != true {
            break;
        }
    }
    // The standalone pass must finish using its verified checkout before
    // acknowledging the feed. An interrupted apply replays the same cursor.
    Ok(standalone.then_some(position))
}
pub async fn once() -> Result<()> {
    cycle().await.map(|_| ())
}
pub(crate) async fn onboarding_once(scope: Option<(&str, &str)>) -> Result<()> {
    match workspace_cycle(Ok(()), scope, None, None, None).await? {
        WorkspaceSync::Complete(_) => Ok(()),
        WorkspaceSync::Yielded => Err("A sync or project operation is in progress".into()),
    }
}

/// The error of a pass whose account or service is no longer the selected one.
pub(crate) const SCOPE_CHANGED: &str = "Account or service changed. Reopen onboarding.";

/// What one project moved in a headless pass: updates the pull brought and
/// this machine applied, and uploads the service accepted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Moved {
    pub(crate) pulled: usize,
    pub(crate) pushed: usize,
}

/// The error of a headless pass that other syncs or project operations kept
/// waiting longer than it may wait.
pub(crate) const SYNC_BUSY: &str =
    "Thencee is still busy with another sync or project operation. Try again after it finishes.";

/// The error of a headless pass that stopped waiting because an app update
/// started to install. The installer waits for this process to exit.
pub(crate) const UPDATE_PENDING: &str = "Thencee is installing an update. Try again in a minute.";

/// Waits a moment for another sync or project operation, out of the time
/// `left` that a headless pass may still wait: not while an app update
/// installs, and not once that time is spent.
async fn keep_waiting(left: &mut Duration) -> Result<()> {
    if crate::host::get().update_pending() {
        return Err(UPDATE_PENDING.into());
    }
    if left.is_zero() {
        return Err(SYNC_BUSY.into());
    }
    let started = Instant::now();
    tokio::time::sleep(Duration::from_millis(250).min(*left)).await;
    *left = left.saturating_sub(started.elapsed());
    Ok(())
}

/// What a headless pass (`--orka-sync` with flags) tracks beyond a normal one.
pub(crate) struct Headless {
    /// How much longer the pass may wait for other syncs and project
    /// operations. Only waiting spends it, not the pass's own work.
    wait: Duration,
    /// Whether an attempt registered the device and refreshed the project
    /// list. An attempt after yielding doesn't do either again.
    connected: bool,
    /// What the pass moved, by project.
    pub(crate) moved: HashMap<String, Moved>,
    /// Whether a scoped pass read its current project feed.
    pub(crate) project_feed_read: bool,
}

impl Headless {
    pub(crate) fn waiting(wait: Duration) -> Self {
        Self {
            wait,
            connected: false,
            moved: HashMap::new(),
            project_feed_read: false,
        }
    }
}

/// One pass for `--orka-sync` with flags, for the account and service in
/// `scope` only. With `project`, it covers that project the way the daemon's
/// project job does, after refreshing the project list. If the account or
/// service changes before the pass starts, it fails with [`SCOPE_CHANGED`].
/// It waits for other syncs and project operations for as long as it may
/// wait in all, then fails with [`SYNC_BUSY`].
pub(crate) async fn headless_once(
    scope: (&str, &str),
    project: Option<&str>,
    headless: &mut Headless,
) -> Result<()> {
    // Like the daemon's project job, a one-project pass leaves onboarding's
    // pending folders to the next full one.
    let preparation = match project {
        Some(_) => Ok(()),
        None => prepare_connections().await,
    };
    loop {
        let outcome = workspace_cycle(
            preparation.clone(),
            Some(scope),
            project,
            None,
            Some(&mut *headless),
        )
        .await?;
        match outcome {
            WorkspaceSync::Complete(_) => return Ok(()),
            // A project operation asked for the workspace: let it finish first.
            WorkspaceSync::Yielded => keep_waiting(&mut headless.wait).await?,
        }
    }
}

enum WorkspaceSync {
    Complete(bool),
    Yielded,
}

/// Connects the folders that onboarding left pending. Only a service error
/// stops the pass that follows; onboarding keeps any other failure.
async fn prepare_connections() -> Result<()> {
    crate::onboarding::resume_pending_connections()
        .await
        .or_else(|error| {
            if service_error(&error) {
                Err(error)
            } else {
                Ok(())
            }
        })
}

async fn cycle() -> Result<bool> {
    workspace_cycle(prepare_connections().await, None, None, None, None)
        .await
        .map(|outcome| match outcome {
            WorkspaceSync::Complete(deferred) => deferred,
            WorkspaceSync::Yielded => true,
        })
}
struct SyncSlot {
    _file: fs::File,
}

impl SyncSlot {
    async fn acquire(base: &Path) -> Result<Self> {
        Self::acquire_within(base, None).await
    }

    /// Waits for the slot. With the time `left` that a headless pass may still
    /// wait, it waits as [`keep_waiting`] allows.
    async fn acquire_within(base: &Path, mut left: Option<&mut Duration>) -> Result<Self> {
        fs::create_dir_all(base).map_err(|e| e.to_string())?;
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(base.join("sync-slot.lock"))
            .map_err(|e| e.to_string())?;
        loop {
            match FileExt::try_lock_exclusive(&file) {
                Ok(()) => return Ok(Self { _file: file }),
                Err(e) if crate::compat::lock_is_contended(&e) => match left.as_deref_mut() {
                    Some(left) => keep_waiting(left).await?,
                    None => tokio::time::sleep(Duration::from_millis(250)).await,
                },
                Err(e) => return Err(e.to_string()),
            }
        }
    }
}

/// Takes the sync slot and the workspace lock for a headless pass, waiting
/// for another sync or project operation as [`keep_waiting`] allows. It
/// waits for the workspace without the slot, which other profiles share.
async fn claim_within(base: &Path, left: &mut Duration) -> Result<(SyncSlot, fs::File)> {
    loop {
        let slot = SyncSlot::acquire_within(base, Some(&mut *left)).await?;
        if let Some(lock) = crate::projects::try_lock()? {
            return Ok((slot, lock));
        }
        drop(slot);
        keep_waiting(left).await?;
    }
}

async fn workspace_cycle(
    preparation: Result<()>,
    scope: Option<(&str, &str)>,
    project_filter: Option<&str>,
    connection: Option<&dyn crate::host::AssistantConnection>,
    mut headless: Option<&mut Headless>,
) -> Result<WorkspaceSync> {
    let base = db::base_root()?;
    let (_slot, _lock) = match headless.as_deref_mut() {
        Some(headless) => claim_within(&base, &mut headless.wait).await?,
        None => (SyncSlot::acquire(&base).await?, crate::projects::lock()?),
    };
    if let Some(connection) = connection {
        connection.check_current()?;
    }
    let mut db = db::open()?;
    SyncQueue::clear_progress_scope(&db)?;
    let user = db::get(&db, "user")?;
    let owner = user.as_str().ok_or("Sign in required")?.to_string();
    if let Some((expected, service)) = scope {
        if owner != expected || db::get(&db, "config")?["apiUrl"] != service {
            return Err(SCOPE_CHANGED.into());
        }
    }
    // A job keeps its claim and any cancel of it only while it holds this
    // lock, so a claim or a cancel left now is one a crash left. Either would
    // stop a headless pass at each stage, so it clears them as the app's sync
    // worker does before each round.
    if headless.is_some() {
        SyncQueue::recover(&db, SyncQueue::now())?;
    }
    // A headless pass over one project checks the project once it has
    // refreshed the project list, so it finds one joined since the last pass.
    if let (Some(project), None) = (project_filter, &headless) {
        crate::projects::active(&db, project)?;
    }
    if project_filter.is_none() {
        db::set(&db, "syncHandledRequest", &db::get(&db, "syncRequest")?)?;
        let _ = crate::account_profile::flush_pending().await;
    }
    progress(&db, "Preparing sync", None, 0, None)?;
    let result = match (preparation, headless, project_filter) {
        (Ok(()), Some(headless), Some(project)) => {
            sync_one_project(&mut db, &owner, project, headless).await
        }
        (Ok(()), headless, _) => sync_workspace(&mut db, &owner, project_filter, headless).await,
        (Err(error), ..) => Err(error),
    };
    let status_key = project_filter
        .map(|id| format!("plugin-sync:{id}"))
        .unwrap_or_else(|| "sync".into());
    let previous = db::get(&db, &status_key)?;
    let status = match &result {
        Ok(WorkspaceSync::Complete(_)) => {
            json!({"online":true,"lastSync":db::now(),"updatedAt":db::now()})
        }
        Ok(WorkspaceSync::Yielded) => previous.clone(),
        Err(error) => failed_status(&previous, error),
    };
    let tx = db.transaction().map_err(|e| e.to_string())?;
    db::set(&tx, &status_key, &status)?;
    db::set(&tx, "syncProgress", &Value::Null)?;
    tx.commit().map_err(|e| e.to_string())?;
    if project_filter.is_none() && !matches!(&result, Ok(WorkspaceSync::Yielded)) {
        let _ = crate::onboarding::reconcile_workspace_sync(
            &db,
            result.as_ref().err().map(String::as_str),
        );
    }
    result
}

pub(crate) async fn plugin_once(owner: &str, origin: &str, project: &str) -> Result<()> {
    plugin_once_bound(owner, origin, project, None).await
}

pub(crate) async fn plugin_once_bound(
    owner: &str,
    origin: &str,
    project: &str,
    binding: Option<&dyn crate::host::AssistantConnection>,
) -> Result<()> {
    match workspace_cycle(Ok(()), Some((owner, origin)), Some(project), binding, None).await? {
        WorkspaceSync::Complete(_) => Ok(()),
        WorkspaceSync::Yielded => {
            Err("A foreground project operation is in progress; retry retained".into())
        }
    }
}

pub(crate) fn settle_retry_error(
    db: &rusqlite::Connection,
    owner: &str,
    origin: &str,
    previous: &Value,
    retried_errors: &[String],
) -> Result<bool> {
    let Some(error) = previous["error"].as_str() else {
        return Ok(false);
    };
    if !retried_errors.iter().any(|retried| retried == error)
        || db::get(db, "user")? != owner
        || db::get(db, "config")?["apiUrl"] != origin
    {
        return Ok(false);
    }
    let mut current = previous.clone();
    current["online"] = json!(true);
    let fields = current.as_object_mut().ok_or("Invalid sync status")?;
    fields.remove("error");
    fields.remove("reason");
    db.execute(
        "UPDATE meta SET value=?1 WHERE key='sync' AND value=?2",
        params![current.to_string(), previous.to_string()],
    )
    .map(|changed| changed > 0)
    .map_err(|error| error.to_string())
}

pub(crate) fn settle_sign_in(db: &rusqlite::Connection) -> Result<()> {
    let previous = db::get(db, "sync")?;
    if previous["reason"] != "signedOut" {
        return Ok(());
    }
    let mut current = previous.clone();
    current["online"] = json!(true);
    let fields = current.as_object_mut().ok_or("Invalid sync status")?;
    fields.remove("error");
    fields.remove("reason");
    db.execute(
        "UPDATE meta SET value=?1 WHERE key='sync' AND value=?2",
        params![current.to_string(), previous.to_string()],
    )
    .map(|_| ())
    .map_err(|error| error.to_string())
}

/// Whether the scan of `project`'s files waits for this cache's first pull of
/// it. A scan gives an item the ID of the team's item at its path when this
/// cache knows one, and otherwise an ID its path gives. Before the first pull
/// it knows none, so a governed project would take a checkout's copy of a
/// team item with another ID for a new item, which the service refuses to
/// create. Such a project shares its edits only after a pull anyway. One that
/// isn't governed sends its edits before it pulls, so its scan comes first.
pub(crate) fn scan_awaits_pull(db: &rusqlite::Connection, project: &Value) -> Result<bool> {
    if project["governed"] != true {
        return Ok(false);
    }
    db.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM cursors WHERE project=?)",
        [project["id"].as_str().ok_or("Missing project")?],
        |row| row.get(0),
    )
    .map_err(|error| error.to_string())
}

/// Scans `p` for edits to share, or with `check_only` only checks its
/// folders, and records how that went. Returns whether it finished.
async fn scan_project(
    db: &mut rusqlite::Connection,
    p: &Value,
    check_only: bool,
    reconcile: bool,
) -> Result<bool> {
    let label = if check_only {
        "Checking local files"
    } else {
        "Checking for new local changes"
    };
    progress(db, label, crate::projects::display_name(p), 0, None)?;
    let scan = scan_off_runtime(db, p, move |db, p| {
        run_preflight_scan(db, p, check_only, reconcile)
    })
    .await;
    let scanned = scan.is_ok();
    record_result(db, p["id"].as_str().ok_or("Missing project")?, scan)?;
    Ok(scanned)
}

/// Queues the memories and skills of `p` that a scan marked for sharing.
fn queue_marked(db: &rusqlite::Connection, p: &Value) -> Result<()> {
    let project = p["id"].as_str().ok_or("Missing project")?;
    record_result(
        db,
        &format!("{project}:sharing"),
        crate::context_sharing::queue_waiting(db, p),
    )
}

/// Notes that `project` was scanned in full, which onboarding waits for.
fn note_first_scan(db: &rusqlite::Connection, project: &str) -> Result<()> {
    db::set(db, &format!("firstScan:{project}"), &json!(db::now()))
}

/// Scans `project` for edits to share after the pull, or with `check_only`
/// only checks its folders. A scan first drops the creates of items the team
/// has under another ID, so it takes their files for the team's items.
fn preflight_project(db: &rusqlite::Connection, project: &Value, check_only: bool) -> Result<()> {
    if !check_only {
        crate::governance::retire_shadowed_creates(db, project)?;
        let mut discovery = project.clone();
        discovery["deferAutomaticSharing"] = json!(true);
        return indexer::scan_with_progress(db, &discovery);
    }
    let mut failures = Vec::new();
    for source in crate::sources::views(project) {
        if source["path"].is_null() {
            continue;
        }
        let checked = crate::sources::validate(&source);
        if let Err(error) = &checked {
            failures.push(error.clone());
        }
        record_result(
            db,
            &format!(
                "{}:source:{}",
                project["id"].as_str().unwrap_or(""),
                source["sourceId"].as_str().unwrap_or("default")
            ),
            checked,
        )?;
    }
    if !project["sources"].is_array() && !failures.is_empty() {
        return Err(failures.join("; "));
    }
    Ok(())
}

fn run_preflight_scan(
    db: &rusqlite::Connection,
    project: &Value,
    check_only: bool,
    reconcile: bool,
) -> Result<()> {
    crate::host::get().check_checkout()?;
    let scan = || preflight_project(db, project, check_only);
    if reconcile {
        crate::scan_cache::reconcile(scan)
    } else {
        scan()
    }
}

fn scan_off_runtime<T: Send + 'static>(
    db: &rusqlite::Connection,
    project: &Value,
    scan: impl FnOnce(&rusqlite::Connection, &Value) -> Result<T> + Send + 'static,
) -> impl std::future::Future<Output = Result<T>> + Send + 'static {
    let root = db
        .path()
        .and_then(|path| Path::new(path).parent())
        .filter(|root| !root.as_os_str().is_empty());
    let work = if let Some(root) = root {
        let (root, project) = (root.to_path_buf(), project.clone());
        Ok(tokio::task::spawn_blocking(move || {
            let mut db = db::open_at(&root)?;
            db.set_transaction_behavior(TransactionBehavior::Immediate);
            scan(&db, &project)
        }))
    } else {
        Err(scan(db, project))
    };
    async move {
        match work {
            Ok(worker) => worker.await.map_err(|e| e.to_string())?,
            Err(result) => result,
        }
    }
}

type Stage = Result<ControlFlow<()>>;

fn boundary(db: &rusqlite::Connection, project: &str) -> Stage {
    Ok(if SyncQueue::cancelled(db, project)? {
        Break(())
    } else {
        Continue(())
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProjectMode {
    Full,
    RetryOnly,
}

struct PullApplyState {
    blobs: db::BlobStore,
    bindings: HashMap<String, Value>,
    conflicts: HashSet<String>,
    errors: HashSet<String>,
    installations: HashSet<String>,
    codex_skill_refreshed: HashSet<String>,
    valid_sources: HashMap<Option<String>, bool>,
}

impl PullApplyState {
    fn load(db: &rusqlite::Connection, project: &Value) -> Result<Self> {
        let project_id = project["id"].as_str().ok_or("Missing project")?;
        let mut bindings = HashMap::new();
        {
            let mut stmt = db
                .prepare("SELECT id, value FROM bindings WHERE project=?")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([project_id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|e| e.to_string())?;
            for row in rows {
                let (id, raw) = row.map_err(|e| e.to_string())?;
                let value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
                bindings.insert(id, value);
            }
        }
        let mut conflicts = HashSet::new();
        {
            let mut stmt = db
                .prepare("SELECT DISTINCT json_extract(value,'$.resourceId') FROM conflicts WHERE project=?")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([project_id], |row| row.get::<_, Option<String>>(0))
                .map_err(|e| e.to_string())?;
            for row in rows {
                if let Some(id) = row.map_err(|e| e.to_string())? {
                    conflicts.insert(id);
                }
            }
        }
        let mut errors = HashSet::new();
        {
            let mut stmt = db
                .prepare("SELECT source FROM errors")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            for row in rows {
                errors.insert(row.map_err(|e| e.to_string())?);
            }
        }
        let mut installations = HashSet::new();
        {
            let mut stmt = db
                .prepare("SELECT substr(key, 14) FROM meta WHERE key LIKE 'installation:%' AND value <> 'null'")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            for row in rows {
                installations.insert(row.map_err(|e| e.to_string())?);
            }
        }
        let mut codex_skill_refreshed = HashSet::new();
        {
            let prefix = format!("codex-skill-refresh:{project_id}:%");
            let mut stmt = db
                .prepare("SELECT key FROM meta WHERE key LIKE ? AND value <> 'null'")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([&prefix], |row| row.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            for row in rows {
                codex_skill_refreshed.insert(row.map_err(|e| e.to_string())?);
            }
        }
        let mut valid_sources = HashMap::new();
        for view in crate::sources::registered_views(project) {
            let key = view["sourceId"].as_str().map(str::to_owned);
            valid_sources.insert(key, crate::sources::validate(&view).is_ok());
        }
        Ok(Self {
            blobs: db::BlobStore::current()?,
            bindings,
            conflicts,
            errors,
            installations,
            codex_skill_refreshed,
            valid_sources,
        })
    }

    fn is_current(&self, project: &Value, resource: &Value) -> bool {
        let Some(id) = resource["resourceId"].as_str() else {
            return false;
        };
        if self.conflicts.contains(id)
            || self.errors.contains(id)
            || self.installations.contains(id)
        {
            return false;
        }
        let Some(files) = resource["files"].as_array() else {
            return false;
        };
        let kind = resource["kind"].as_str().unwrap_or("");
        let unknown_plan = kind == "plan" && crate::plans::unknown_source(resource);
        if kind == "plan" && !unknown_plan && crate::plans::validate_manifest(resource).is_err() {
            return false;
        }
        if kind == "skill" && packages::reject_env_files(files).is_err() {
            return false;
        }
        if !self.blobs.all_present(files) {
            return false;
        }
        if unknown_plan {
            return true;
        }
        let Some(source) = crate::sources::for_resource(project, resource) else {
            return true;
        };
        let source_key = source["sourceId"].as_str().map(str::to_owned);
        if !self
            .valid_sources
            .get(&source_key)
            .copied()
            .unwrap_or(false)
        {
            return false;
        }
        if !local_sync_kind(kind) {
            return true;
        }
        let Some(b) = self.bindings.get(id) else {
            return false;
        };
        let cached_session_is_current = kind == "session"
            && resource["deleted"] != true
            && b["nativeId"].is_string()
            && b["availableRevision"] == resource["revision"]
            && b["availableManifest"] == indexer::manifest_hash(&resource["files"]);
        if !cached_session_is_current
            && (b["base"]["revision"] != resource["revision"]
                || b["base"]["deleted"] != resource["deleted"]
                || b["base"]["files"] != resource["files"])
        {
            return false;
        }
        if kind == "session" && resource["source"] == "codex" {
            if let (Some(_), Some(path)) = (b["nativeId"].as_str(), b["paths"][0].as_str()) {
                if !Path::new(path).try_exists().unwrap_or(false) {
                    return false;
                }
            }
        }
        if kind == "skill" {
            if b["mirrorReview"] == true {
                return false;
            }
            if source["governed"] == true
                && resource["revision"].as_u64().unwrap_or(0) > 0
                && b["reviewedRevision"] != resource["revision"]
            {
                return false;
            }
            let Ok(refresh_key) = crate::codex_skills::refresh_key(&source) else {
                return false;
            };
            if !self.codex_skill_refreshed.contains(&refresh_key) {
                return false;
            }
            if let Some(paths) = b["paths"].as_array() {
                for path in paths {
                    let Some(path) = path.as_str().map(Path::new) else {
                        return false;
                    };
                    if path.exists() && packages::check_skill_directory(path).is_err() {
                        return false;
                    }
                }
            }
        }
        if source["governed"] == true
            && crate::governance::protected(resource)
            && b["reviewedRevision"] != resource["revision"]
        {
            return false;
        }
        if source["governed"] == true
            && kind == "memory"
            && !crate::governance::protected(resource)
            && !project_memory(&source, resource)
                .ok()
                .is_some_and(|(_, destination)| b["paths"][0].as_str() == destination.to_str())
        {
            return false;
        }
        true
    }
}

fn validate_preflight_folders(project: &Value) -> bool {
    for source in crate::sources::views(project) {
        let Some(raw) = source["path"].as_str() else {
            continue;
        };
        let root = Path::new(raw);
        if !root.is_dir() {
            return false;
        }
        let Ok(root) = root.canonicalize() else {
            return false;
        };
        if let Some(identity) = source["folderIdentity"].as_str() {
            if !indexer::folder_identity_matches(&root, identity).unwrap_or(false) {
                return false;
            }
        }
    }
    true
}

const RECONCILE_AFTER: u64 = 5;

fn reconciliation_key(project: &str) -> String {
    format!("syncReconciliation:{project}")
}

fn syncs_since_reconciliation(db: &rusqlite::Connection, project: &str) -> Result<u64> {
    let value = db::get(db, &reconciliation_key(project))?;
    Ok(value.as_u64().unwrap_or(0).min(RECONCILE_AFTER))
}

pub(crate) fn clear_reconciliation(db: &rusqlite::Connection, project: &str) -> Result<()> {
    db.execute(
        "DELETE FROM meta WHERE key=?",
        [reconciliation_key(project)],
    )
    .map_err(|error| error.to_string())?;
    Ok(())
}

struct SyncPass<'a> {
    db: &'a mut rusqlite::Connection,
    owner: &'a str,
    project_filter: Option<&'a str>,
    mode: ProjectMode,
    device: Option<String>,
    blocked: HashSet<String>,
    held: HashSet<String>,
    deferred: HashSet<Value>,
    preflight_at: HashMap<String, Instant>,
    reconciled_preflight: HashSet<String>,
    reconciliation_progress: HashMap<String, (Value, u64)>,
    /// What a headless pass moved, by project. Only headless passes count.
    moved: Option<&'a mut HashMap<String, Moved>>,
    project_feed_read: bool,
    /// The uploads this pass has tried, by project. A later drain of the
    /// pass leaves them to the next pass, and sends only as many more as the
    /// project's batch has room for.
    tried: HashMap<String, HashSet<Value>>,
    /// The projects this pass scanned after their pull, which the app's pass
    /// drains again too.
    rescanned: HashSet<String>,
    /// The projects whose first scan waits for their first pull in this
    /// pass, which notes the first scan once it ran.
    first_scans: HashSet<String>,
}

/// Counts one change in `project` for a headless pass.
fn count(
    moved: &mut Option<&mut HashMap<String, Moved>>,
    project: &str,
    change: impl FnOnce(&mut Moved),
) {
    if let Some(moved) = moved {
        change(moved.entry(project.to_owned()).or_default());
    }
}

async fn send_intake_dispatch(
    owner: &str,
    origin: &str,
    dispatch: &crate::intake_receipts::Dispatch,
) -> Result<Value> {
    let reply = api_at(
        owner,
        origin,
        "POST",
        &dispatch.enqueue_path(),
        Some(&dispatch.change),
    )
    .await?;
    match crate::intake_receipts::queue_outcome(&reply) {
        Some("kept" | "merged" | "held") => {
            // Intake reports the result, while push replay carries the
            // authoritative resource event for the already executed request.
            let accepted = api_at(
                owner,
                origin,
                "POST",
                &dispatch.replay_path(),
                Some(&dispatch.change),
            )
            .await?;
            let resource = &accepted["event"]["resource"];
            if accepted["id"] != reply["id"]
                || resource["projectId"] != dispatch.change["projectId"]
                || resource["resourceId"] != dispatch.change["resource"]["resourceId"]
            {
                return Err("503: The intake event did not match the queued upload".into());
            }
            Ok(accepted)
        }
        Some("queued" | "dropped" | "rejected") => Ok(reply),
        // A server that accepted the normal push during a rollout can still
        // return its authoritative event or a prior owner review.
        _ if reply["event"].is_object() || reply["status"] == "approval_required" => Ok(reply),
        _ => Err("503: The service returned an invalid intake receipt".into()),
    }
}

/// The revision of each resource in `project`, by resource ID.
fn revisions(db: &rusqlite::Connection, project: &str) -> Result<HashMap<String, Option<i64>>> {
    let mut query = db
        .prepare("SELECT id, json_extract(value,'$.revision') FROM resources WHERE project=?")
        .map_err(|e| e.to_string())?;
    let rows = query
        .query_map([project], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>()
        .map_err(|e| e.to_string())
}

impl<'a> SyncPass<'a> {
    fn new(
        db: &'a mut rusqlite::Connection,
        owner: &'a str,
        project_filter: Option<&'a str>,
    ) -> Self {
        Self {
            db,
            owner,
            project_filter,
            mode: if project_filter.is_some() {
                ProjectMode::RetryOnly
            } else {
                ProjectMode::Full
            },
            device: None,
            blocked: HashSet::new(),
            held: HashSet::new(),
            deferred: HashSet::new(),
            preflight_at: HashMap::new(),
            reconciled_preflight: HashSet::new(),
            reconciliation_progress: HashMap::new(),
            moved: None,
            project_feed_read: false,
            tried: HashMap::new(),
            rescanned: HashSet::new(),
            first_scans: HashSet::new(),
        }
    }

    fn device(&mut self) -> Result<String> {
        if self.device.is_none() {
            self.device = Some(db::device(self.db)?);
        }
        Ok(self.device.clone().unwrap_or_default())
    }

    async fn sync_workspace_global(&mut self) -> Stage {
        if self.prepare().await?.is_break() || self.connect().await?.is_break() {
            return Ok(Break(()));
        }
        self.finish().await.map(Continue)
    }

    async fn sync_project(&mut self, project: &Value) -> Stage {
        let (p, waiting) = sync_ready_view(self.db, project)?;
        let p = &p;
        let project = p["id"].as_str().ok_or("Missing project")?;
        if self.check_files(p, waiting).await?.is_break() {
            return Ok(Break(()));
        }
        self.prepare_copies(Some(project))?;
        if boundary(self.db, project)?.is_break()
            || self.authorize(p).await?.is_break()
            || boundary(self.db, project)?.is_break()
            || self.drain_outbox(p).await?.is_break()
            || self.pull_project(p).await?.is_break()
            || boundary(self.db, project)?.is_break()
            || self.drain_untried(p).await?.is_break()
        {
            return Ok(Break(()));
        }
        crate::codex_skills::retry_project(self.db, project)?;
        self.finish_reconciliation()?;
        Ok(Continue(()))
    }

    /// Checks the files of `p`, a project's sync-ready view, and queues their
    /// edits for upload.
    async fn check_files(&mut self, p: &Value, waiting: Option<i64>) -> Stage {
        let project = p["id"].as_str().ok_or("Missing project")?;
        if boundary(self.db, project)?.is_break()
            || self.prepare_project(p)?.is_break()
            || boundary(self.db, project)?.is_break()
            || self.preflight(p, waiting).await?.is_break()
        {
            return Ok(Break(()));
        }
        boundary(self.db, project)
    }

    fn prepare_project(&mut self, project: &Value) -> Stage {
        if crate::projects::foreground_waiting()? {
            return Ok(Break(()));
        }
        crate::host::get().check_checkout()?;
        let (view, _) = crate::sources::without_waiting(self.db, project)?;
        prepare_local(self.db, &view)?;
        Ok(Continue(()))
    }

    async fn capture_project(&mut self, p: &Value) -> Stage {
        let project = p["id"].as_str().ok_or("Missing project")?;
        if boundary(self.db, project)?.is_break() || self.prepare_project(p)?.is_break() {
            return Ok(Break(()));
        }
        if crate::projects::foreground_waiting()? || boundary(self.db, project)?.is_break() {
            return Ok(Break(()));
        }
        match scan_off_runtime(self.db, p, scan_held).await {
            Ok(_) => {
                self.db
                    .execute("DELETE FROM errors WHERE source=?", [project])
                    .map_err(|e| e.to_string())?;
            }
            Err(error) => {
                self.db.execute("INSERT INTO errors VALUES(?,?) ON CONFLICT(source) DO UPDATE SET error=excluded.error",params![project,error]).map_err(|e|e.to_string())?;
            }
        }
        boundary(self.db, project)
    }

    async fn prepare(&mut self) -> Stage {
        let project_filter = self.project_filter;
        let db = &mut *self.db;
        if crate::projects::foreground_waiting()? {
            return Ok(Break(()));
        }
        if let Some(id) = project_filter {
            let project = crate::governance::project(db, id)?;
            crate::governance::block_legacy_retry(db, &project)?;
            if self.prepare_project(&project)?.is_break() {
                return Ok(Break(()));
            }
        } else {
            crate::repair::workspace(db)?;
            packages::recover_installations(db)?;
            rebuild_unredacted_outbox(db)?;
        }
        self.prepare_copies(project_filter)?;
        if project_filter.is_none() {
            crate::history::clear_missing_session_errors(self.db)?;
        }
        Ok(Continue(()))
    }

    fn prepare_copies(&mut self, project_filter: Option<&str>) -> Result<()> {
        let device = self.device()?;
        let db = &mut *self.db;
        for candidate in db::rows(
            db,
            &format!(
                "SELECT json_object('binding',json(b.value),'project',json(p.value))
                 FROM bindings b JOIN (SELECT id,value FROM projects WHERE {}) p ON p.id=b.project
                 WHERE json_extract(b.value,'$.needsCopy')=1
                 AND json_extract(b.value,'$.copyRequest') IS NULL AND (?1 IS NULL OR b.project=?1)",
                crate::projects::ACTIVE
            ),
            &[&project_filter],
        )? {
            if crate::projects::sharing_allowed(&candidate["project"], "session") {
                queue_session_copy(db, &candidate["binding"], &device)?;
            }
        }
        Ok(())
    }

    async fn preflight(&mut self, p: &Value, waiting: Option<i64>) -> Stage {
        let db = &mut *self.db;
        let retry_only = self.mode == ProjectMode::RetryOnly;
        if crate::projects::foreground_waiting()? {
            return Ok(Break(()));
        }
        progress(
            db,
            "Checking local files",
            crate::projects::display_name(p),
            0,
            None,
        )?;
        let check_only = retry_only || scan_awaits_pull(db, p)?;
        let reconcile = !check_only
            && syncs_since_reconciliation(db, p["id"].as_str().ok_or("Missing project")?)?
                == RECONCILE_AFTER;
        match scan_off_runtime(db, p, move |db, p| {
            run_preflight_scan(db, p, check_only, reconcile)
        })
        .await
        {
            Ok(()) => {
                if !retry_only {
                    if let Some(id) = p["id"].as_str() {
                        let source_error_prefix = format!("{id}:source:%");
                        let has_source_errors: bool = db
                            .query_row(
                                "SELECT EXISTS(SELECT 1 FROM errors WHERE source LIKE ?)",
                                [&source_error_prefix],
                                |row| row.get(0),
                            )
                            .map_err(|e| e.to_string())?;
                        if has_source_errors {
                            self.preflight_at.remove(id);
                        } else {
                            self.preflight_at.insert(id.to_string(), Instant::now());
                            if reconcile {
                                self.reconciled_preflight.insert(id.to_string());
                            }
                        }
                    }
                    // A scan that waits for the first pull follows it, in the
                    // pass that makes it, which notes the first scan then.
                    if waiting.is_none() {
                        let id = p["id"].as_str().unwrap_or("");
                        if check_only {
                            self.first_scans.insert(id.to_owned());
                        } else {
                            note_first_scan(db, id)?;
                        }
                    }
                }
                record_result(db, p["id"].as_str().unwrap_or(""), Ok(()))?;
            }
            Err(error) => {
                if let Some(id) = p["id"].as_str() {
                    self.preflight_at.remove(id);
                }
                record_result(db, p["id"].as_str().unwrap_or(""), Err(error))?;
            }
        }
        Ok(Continue(()))
    }

    async fn connect(&mut self) -> Stage {
        let device = self.device()?;
        let db = &mut *self.db;
        let owner = self.owner;
        if crate::projects::foreground_waiting()? {
            return Ok(Break(()));
        }
        // Before the service, which may be out of reach, and before any scan.
        crate::private_cloud::delivery::protect_copies();
        progress(db, "Connecting to sync service", None, 0, None)?;
        let origin = db::get(db, "config")?["apiUrl"]
            .as_str()
            .ok_or("Configure the service")?
            .to_string();
        let capabilities = register_device(owner, &origin, &device).await?;
        crate::agent_sessions::remember_service(db, &origin, &capabilities)?;
        crate::intake_receipts::remember_service(db, &origin, capabilities["intake"] == 1)?;
        let standalone_project = crate::host::get().standalone_project();
        let standalone = standalone_project.is_some();
        crate::intake_receipts::remember_queue(
            db,
            &origin,
            !standalone && capabilities["intakeQueue"] == 1,
        )?;
        let mut projects = api_as(owner, "GET", crate::projects::CATALOG_PATH, None).await?;
        if let Some(project) = standalone_project {
            let projects = projects.as_array_mut().ok_or("Invalid project list")?;
            projects.retain(|row| row["id"] == project);
            for row in projects {
                if row["sources"].as_array().is_some_and(Vec::is_empty) {
                    row["sources"] = Value::Null;
                }
            }
        }
        crate::projects::merge_catalog(db, &projects)?;
        let origin = origin.as_str();
        // Only me items are listed for the Library and delivered to this
        // machine. A failure leaves the last list, and what was delivered
        // unless the account can no longer read the items.
        let _ = crate::private_cloud::reconcile(db, &capabilities, owner, origin).await;
        if !standalone {
            crate::sources::backfill_remote_pins(db, &capabilities, |body| async move {
                crate::sources::post_remote_pin(owner, origin, &body).await
            })
            .await?;
        }
        Ok(Continue(()))
    }

    /// Connects, unless `connected` says an earlier attempt of the same
    /// headless pass did, and records it when this one does.
    async fn connect_once(&mut self, connected: Option<&mut bool>) -> Stage {
        if connected.as_deref() == Some(&true) {
            return Ok(Continue(()));
        }
        let flow = self.connect().await?;
        if let (Continue(()), Some(connected)) = (flow, connected) {
            *connected = true;
        }
        Ok(flow)
    }

    async fn authorize(&mut self, p: &Value) -> Stage {
        let db = &mut *self.db;
        let owner = self.owner;
        let retry_only = self.mode == ProjectMode::RetryOnly;
        if crate::projects::foreground_waiting()? {
            return Ok(Break(()));
        }
        if p["governed"] == true {
            let id = p["id"].as_str().ok_or("Missing project")?;
            let previous_catalog = db::get(db, &format!("governance:{id}"))?;
            let mut catalog_changed = false;
            let result: Result<()> = async {
                crate::projects::active(db, id)?;
                let catalog = api_as(
                    owner,
                    "POST",
                    "/v2/governance/action",
                    Some(&json!({"action":"catalog","input":{"projectId":id}})),
                )
                .await?;
                if catalog != previous_catalog {
                    catalog_changed = true;
                }
                db::set(db, &format!("governance:{id}"), &catalog)?;
                if !retry_only {
                    crate::governance::localize_outbox(db, p)?;
                } else {
                    crate::governance::block_legacy_retry(db, p)?;
                }
                if !retry_only && crate::host::get().standalone_project().is_none() {
                    crate::context_sharing::approve_own_pending(db, owner, p, &catalog).await?;
                }
                Ok(())
            }
            .await;
            if catalog_changed {
                self.preflight_at.remove(id);
            }
            return self.record_authorization(id, result);
        }
        Ok(Continue(()))
    }

    fn record_authorization(&mut self, project: &str, result: Result<()>) -> Stage {
        if result.as_ref().is_err_and(|e| service_error(e)) {
            return result.map(Continue);
        }
        let result = if result.as_ref().is_err_and(|error| SyncError(error).holds()) {
            self.held.insert(project.to_string());
            Ok(())
        } else {
            if result.is_err() {
                self.blocked.insert(project.to_string());
            }
            result
        };
        record_result(self.db, &format!("{project}:permissions"), result)?;
        Ok(Continue(()))
    }

    async fn drain_outbox(&mut self, p: &Value) -> Stage {
        crate::host::get().check_checkout()?;
        let device = self.device()?;
        let db = &mut *self.db;
        let owner = self.owner;
        let deferred = &mut self.deferred;
        let held = &mut self.held;
        let project = p["id"].as_str().ok_or("Missing project")?;
        if self.blocked.contains(project) || held.contains(project) {
            return Ok(Continue(()));
        }
        let blocked_projects = &mut self.blocked;
        let tried = self.tried.entry(project.to_owned()).or_default();
        let mut outbox = ProjectOutbox::open(db, project)?;
        let mut queued = outbox.eligible(db, p)?;
        let origin = db::get(db, "config")?["apiUrl"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        let intake = crate::intake_receipts::supported(db, &origin)?;
        let queued_intake = intake && crate::intake_receipts::queue_supported(db, &origin)?;
        let mut checked_intake_queue = None;
        let mut memory_decisions =
            crate::memory_upload_review::refresh_waiting(db, owner, p, &mut queued).await?;
        deferred.extend(
            queued
                .iter()
                .filter(|q| {
                    let error = q["error"].as_str().unwrap_or("");
                    !crate::memory_upload_review::held(q) && defer_upload(q, error)
                })
                .map(|q| q["id"].clone()),
        );
        let uploads = outbox.batch(&queued, tried);
        let mut team_session_capabilities = None;
        if !uploads.is_empty() {
            self.preflight_at.remove(project);
        }
        for (index, original) in uploads.iter().enumerate() {
            tried.insert(original["id"].clone());
            let mut q = (*original).clone();
            if crate::projects::foreground_waiting()? || SyncQueue::cancelled(db, project)? {
                return Ok(Break(()));
            }
            crate::host::get().check_checkout()?;
            let project_name = crate::projects::display_name(p);
            let mut input = q["value"].clone();
            let id = q["id"].as_str().ok_or("Missing request ID")?;
            let rebuild = db::get(db, &outbox_redaction_key(id))?.is_object();
            let dispatched = if q["path"] == "/v2/sync/push"
                && !rebuild
                && !q["memoryDecisionStatus"].is_string()
            {
                crate::intake_receipts::Dispatch::load(db, project, id)?
            } else {
                None
            };
            if let Some(dispatch) = &dispatched {
                // A rolled-back service might ignore the query and publish
                // synchronously. Require its current capability before replay.
                if checked_intake_queue.is_none() {
                    checked_intake_queue = Some(
                        match api_at(owner, &origin, "GET", "/v2/projects/capabilities", None).await
                        {
                            Ok(capabilities) => capabilities["intakeQueue"] == 1,
                            Err(error) if error.starts_with("404:") => false,
                            Err(error) => return Err(error),
                        },
                    );
                }
                if checked_intake_queue == Some(false) {
                    deferred.insert(q["id"].clone());
                    outbox.advance(db, &q["sequence"])?;
                    continue;
                }
                input = dispatch.change.clone();
            }
            let mut queue_dispatch = dispatched.is_some();
            let resource_name = input["resource"]["title"]
                .as_str()
                .or(input["resource"]["logicalPath"].as_str());
            let detail = [project_name, resource_name]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");
            transfer_progress(
                db,
                Direction::Upload,
                "Uploading changes",
                Some(&detail),
                index,
                Some(uploads.len()),
            )?;
            // Whether the project's cached catalog answered for the upload, a
            // skill proposal the service already lists, so it wasn't sent.
            let mut cached = false;
            let result = async {
                if let Some(dispatch) = &dispatched {
                    return send_intake_dispatch(owner, &origin, dispatch)
                        .await
                        .map(Some);
                }
                let id = q["id"].as_str().ok_or("Missing request ID")?;
                indexer::release_held_capture(db, id)?;
                if q["path"] == "/v2/sync/push" && input["resource"]["kind"] == "session" {
                    release_automatic_session(db, id)?;
                }
                if rebuild {
                    let capabilities =
                        api_as(owner, "GET", "/v2/projects/capabilities", None).await?;
                    if capabilities["sessionUploadReconcile"] != 1
                        || (q["path"] == "/v2/sessions/copy"
                            && capabilities["sessionLatestOnly"] != 1)
                    {
                        blocked_projects
                            .insert(q["project"].as_str().ok_or("Missing project")?.to_string());
                        return Err(
                            "409: Update the service to safely rebuild queued session uploads"
                                .into(),
                        );
                    }
                    let outcome = api_as(
                        owner,
                        "POST",
                        "/v2/sessions/reconcile",
                        Some(&json!({"projectId":q["project"],"deviceId":device,"id":id})),
                    )
                    .await?;
                    match outcome["status"].as_str() {
                        Some("accepted") => return Ok(Some(outcome["receipt"].clone())),
                        Some("cancelled") => {
                            deferred.remove(&q["id"]);
                            if !replace_redacted_outbox(db, &mut q)? {
                                return Ok(None);
                            }
                            input = q["value"].clone();
                        }
                        _ => {
                            return Err(
                                "The service returned an invalid session reconciliation".into()
                            )
                        }
                    }
                }
                if automatic_team_session(&q) {
                    if team_session_capabilities.is_none() {
                        let capabilities =
                            api_at(owner, &origin, "GET", "/v2/projects/capabilities", None)
                                .await?;
                        crate::agent_sessions::remember_service(db, &origin, &capabilities)?;
                        team_session_capabilities = Some(capabilities);
                    }
                    let capabilities = team_session_capabilities
                        .as_ref()
                        .expect("loaded capabilities");
                    // A Pi, OpenCode or Antigravity session queued while the
                    // service seemed to store it compacted, but no longer does,
                    // is dropped rather than sent: the service would answer with
                    // a server error that holds every project, or store it as a
                    // full snapshot. It stays private until a scan sees a service
                    // that stores it.
                    if !crate::agent_sessions::automatic_accepted(&input["resource"], capabilities)
                    {
                        indexer::unqueue_agent_session(
                            db,
                            q["project"].as_str().ok_or("Missing project")?,
                            &input["resource"],
                        )?;
                        return Ok(None);
                    }
                    let old_id = q["id"].clone();
                    if let Some(receipt) =
                        prepare_automatic_team_session(db, owner, &origin, p, &mut q, capabilities)
                            .await?
                    {
                        return Ok(Some(receipt));
                    }
                    if q["id"] != old_id {
                        deferred.remove(&old_id);
                        input = q["value"].clone();
                    }
                }
                if q["path"] == "/v2/sessions/copy" {
                    let id = input["id"].as_str().ok_or("Missing request ID")?;
                    if db::get(db, &copy_state_key(id))?["negotiate"] == true {
                        let capabilities =
                            api_as(owner, "GET", "/v2/projects/capabilities", None).await?;
                        input = prepare_session_copy(
                            db,
                            &input,
                            capabilities["sessionLatestOnly"] == 1,
                        )?;
                    }
                    if input["sourceSnapshot"].is_object() {
                        crate::repair::upload(
                            owner,
                            q["project"].as_str().ok_or("Missing project")?,
                            &input["sourceSnapshot"],
                        )
                        .await?;
                    }
                }
                if q["memoryDecisionStatus"].is_string() {
                    return crate::memory_upload_review::replay(db, owner, &origin, &q)
                        .await
                        .map(Some);
                }
                if q["path"] == crate::selective_sharing::QUEUE_PATH {
                    return crate::selective_sharing::send(db, owner, &q)
                        .await
                        .map(Some);
                }
                if crate::memory_upload_review::learned(
                    q["path"].as_str().unwrap_or(""),
                    &input["resource"],
                ) && memory_decisions.is_none()
                {
                    memory_decisions =
                        Some(crate::memory_upload_review::supported(owner, &origin).await?);
                }
                if q["path"] == crate::context_sharing::QUEUE_PATH
                    || q["path"] == crate::global_skills::IMPORT_PATH
                {
                    if let Some(receipt) =
                        crate::context_sharing::frozen_skill_proposal(db, &q, owner)?
                    {
                        cached = true;
                        return Ok(Some(receipt));
                    }
                    crate::context_sharing::upload(db, owner, &q).await?;
                } else if automatic_team_session(&q)
                    && crate::team_compact_session::compact(&input["resource"])
                {
                    crate::team_compact_session::stage(owner, &origin, &input, false).await?;
                } else if input["resource"]["files"].is_array() {
                    crate::repair::upload(
                        owner,
                        q["project"].as_str().ok_or("Missing project")?,
                        &input["resource"],
                    )
                    .await?;
                }
                if q["path"] == crate::global_skills::IMPORT_PATH
                    || q["path"] == crate::context_sharing::QUEUE_PATH
                {
                    return crate::context_sharing::share(
                        db,
                        owner,
                        &origin,
                        &q,
                        memory_decisions.unwrap_or_default(),
                    )
                    .await;
                }
                let path = q["path"].as_str().ok_or("Missing upload path")?;
                if path == "/v2/sync/push" {
                    let mode = memory_decisions.unwrap_or_default();
                    if mode != crate::memory_upload_review::MemoryPush::Legacy {
                        crate::memory_upload_review::preserve_direct(db, &q)?;
                    }
                    let path = mode.push_path(db, &input)?;
                    if checked_intake_queue.unwrap_or(queued_intake) {
                        let dispatch = crate::intake_receipts::Dispatch::freeze(db, path, &input)?;
                        queue_dispatch = true;
                        return send_intake_dispatch(owner, &origin, &dispatch)
                            .await
                            .map(Some);
                    }
                    let path = crate::intake_receipts::path(&path, intake);
                    return api_at(owner, &origin, "POST", &path, Some(&input))
                        .await
                        .map(Some);
                }
                api_as(owner, "POST", path, Some(&input)).await.map(Some)
            }
            .await;
            // Sending a session can queue it again under a new ID.
            tried.insert(q["id"].clone());
            crate::host::get().check_checkout()?;
            if let (Ok(Some(receipt)), Some(status)) = (&result, q["memoryDecisionStatus"].as_str())
            {
                crate::memory_upload_review::check_terminal(&q, receipt, status)?;
            }
            // An upload the service answered counts as pushed, also when it
            // waits for an approval or a review. One dropped unsent has no
            // receipt.
            if matches!(result, Ok(Some(_))) && !cached && dispatched.is_none() {
                count(&mut self.moved, project, |moved| moved.pushed += 1);
            }
            match result {
                Ok(Some(receipt))
                    if queue_dispatch
                        && crate::intake_receipts::queue_outcome(&receipt) == Some("queued") =>
                {
                    crate::intake_receipts::record_summary(db, &input, &receipt)?;
                    deferred.insert(q["id"].clone());
                }
                Ok(Some(receipt))
                    if queue_dispatch
                        && crate::intake_receipts::queue_outcome(&receipt) == Some("rejected") =>
                {
                    crate::intake_receipts::record_summary(db, &input, &receipt)?;
                    let reason = receipt["reason"].as_str().unwrap_or("unknown");
                    record_upload_failure(
                        db,
                        &q,
                        &format!("422: The service rejected this queued upload ({reason})."),
                    )?;
                    deferred.remove(&q["id"]);
                }
                Ok(Some(receipt))
                    if receipt["status"] == "approval_required"
                        && q["path"] != crate::selective_sharing::QUEUE_PATH =>
                {
                    crate::memory_upload_review::record_pending(db, &q, &receipt)?;
                    deferred.remove(&q["id"]);
                }
                Ok(Some(receipt)) if q["path"] == crate::selective_sharing::QUEUE_PATH => {
                    let tx = db.transaction().map_err(|e| e.to_string())?;
                    crate::selective_sharing::complete(&tx, &q, &receipt)?;
                    tx.commit().map_err(|e| e.to_string())?;
                    deferred.remove(&q["id"]);
                }
                Ok(receipt) => {
                    let tx = db.transaction().map_err(|e| e.to_string())?;
                    if let Some(receipt) = receipt {
                        let intake_push =
                            (intake || queue_dispatch) && q["path"] == "/v2/sync/push";
                        if intake_push {
                            crate::intake_receipts::record_summary(&tx, &input, &receipt)?;
                        }
                        // A confirmed no-op has no event or new revision to apply.
                        let dropped = (intake_push && crate::intake_receipts::unchanged(&receipt))
                            || (queue_dispatch
                                && crate::intake_receipts::queue_outcome(&receipt)
                                    == Some("dropped"));
                        if !dropped {
                            if q["path"] == crate::global_skills::IMPORT_PATH
                                || q["path"] == crate::context_sharing::QUEUE_PATH
                            {
                                crate::context_sharing::complete(&tx, &q, &receipt)?;
                            } else {
                                let outcome = crate::context_sharing::memory_outcome(&q, &receipt)?;
                                crate::memory_upload_review::apply_memory_event(
                                    &tx, &receipt, outcome,
                                )?;
                            }
                            acknowledge_session(
                                &tx,
                                q["project"].as_str().ok_or("Missing project")?,
                                q["path"].as_str().ok_or("Missing upload path")?,
                                &input,
                                &receipt,
                            )?;
                        }
                    }
                    clear_session_copy(&tx, q["id"].as_str().ok_or("Missing request ID")?)?;
                    tx.execute("DELETE FROM outbox WHERE id=?", [q["id"].as_str()])
                        .map_err(|e| e.to_string())?;
                    tx.commit().map_err(|e| e.to_string())?;
                    deferred.remove(&q["id"]);
                }
                Err(error) => {
                    if q["memoryDecisionStatus"].is_string() {
                        // The request was already committed. Preserve the review identity on
                        // network or access failure, including if the service was downgraded.
                        if service_error(&error) {
                            return Err(error);
                        }
                        outbox.advance(db, &q["sequence"])?;
                        continue;
                    }
                    if error == crate::memory_upload_review::CONTEXT_LIMIT
                        && crate::memory_upload_review::learned(
                            q["path"].as_str().unwrap_or(""),
                            &input["resource"],
                        )
                    {
                        crate::memory_upload::settle_failure(db, &q, &error)?;
                        record_upload_failure(db, &q, crate::memory_upload_review::LOCAL_REVIEW)?;
                        deferred.remove(&q["id"]);
                        outbox.advance(db, &q["sequence"])?;
                        continue;
                    }
                    if q["path"] == "/v2/sessions/copy"
                        && error == "409: Cached session revision unavailable"
                        && api_as(owner, "GET", "/v2/projects/capabilities", None).await?
                            ["sessionLatestOnly"]
                            == 1
                        && replace_unavailable_session_copy(db, &input, &device)?
                    {
                        deferred.remove(&q["id"]);
                        outbox.advance(db, &q["sequence"])?;
                        continue;
                    }
                    if crate::skill_reconciliation::release_stale(db, &q, &error)? {
                        deferred.remove(&q["id"]);
                        outbox.advance(db, &q["sequence"])?;
                        continue;
                    }
                    if record_upload_failure(db, &q, &error)? {
                        held.insert(project.to_string());
                        return Ok(Continue(()));
                    }
                    if defer_upload(&q, &error) {
                        deferred.insert(q["id"].clone());
                    } else if terminal_error(&error) {
                        deferred.remove(&q["id"]);
                    } else {
                        return Err(error);
                    }
                }
            }
            outbox.advance(db, &q["sequence"])?;
            transfer_progress(
                db,
                Direction::Upload,
                "Uploading changes",
                Some(&detail),
                index + 1,
                Some(uploads.len()),
            )?;
        }
        Ok(Continue(()))
    }

    /// Sends the uploads of `p` that a headless pass queued but hasn't tried
    /// once it has pulled, such as the memories and skills that sharing queues
    /// after the pull. The pass may be the last, as a CI job's is. The app's
    /// worker sends them with the project's next job, unless the pass scanned
    /// the project only after its pull, as on its first pull: then a new
    /// session or plan would wait for that job. It drains again only for an
    /// upload the drain would send, within the project's batch.
    async fn drain_untried(&mut self, p: &Value) -> Stage {
        let project = p["id"].as_str().ok_or("Missing project")?;
        if self.moved.is_none() && !self.rescanned.contains(project) {
            return Ok(Continue(()));
        }
        let outbox = ProjectOutbox::open(self.db, project)?;
        // An upload held for a memory review waits, as the drain's check of
        // the reviews leaves it, since no decision came in the first drain.
        let queued: Vec<_> = outbox
            .eligible(self.db, p)?
            .into_iter()
            .map(|mut q| {
                q["waitForMemoryReview"] = json!(crate::memory_upload_review::held(&q));
                q
            })
            .collect();
        let tried = self.tried.get(project).cloned().unwrap_or_default();
        if outbox.batch(&queued, &tried).is_empty() {
            return Ok(Continue(()));
        }
        self.drain_outbox(p).await
    }

    async fn pull_project(&mut self, p: &Value) -> Stage {
        if boundary(&*self.db, p["id"].as_str().unwrap_or(""))?.is_break() {
            return Ok(Break(()));
        }
        let db = &mut *self.db;
        let owner = self.owner;
        let retry_only = self.mode == ProjectMode::RetryOnly;
        if crate::projects::foreground_waiting()? {
            return Ok(Break(()));
        }
        if self.blocked.contains(p["id"].as_str().unwrap_or(""))
            || self.held.contains(p["id"].as_str().unwrap_or(""))
        {
            return Ok(Continue(()));
        }
        let project = p["id"].as_str().ok_or("Missing project")?;
        let scan_after_pull = !retry_only && scan_awaits_pull(db, p)?;
        let completed = if retry_only {
            0
        } else {
            syncs_since_reconciliation(db, project)?
        };
        let reconcile = completed == RECONCILE_AFTER;
        let reconcile_on_pull = reconcile && !self.reconciled_preflight.contains(project);
        let preflight_fresh = !retry_only
            && !reconcile
            && self
                .preflight_at
                .get(project)
                .is_some_and(|at| at.elapsed() < Duration::from_secs(2))
            && validate_preflight_folders(p);
        let scanned = if preflight_fresh {
            record_result(db, project, Ok(()))?;
            true
        } else {
            scan_project(db, p, retry_only || scan_after_pull, reconcile_on_pull).await?
        };
        if !scanned {
            return Ok(Continue(()));
        }
        if crate::projects::foreground_waiting()? {
            return Ok(Break(()));
        }
        let revisions_before = self
            .moved
            .is_some()
            .then(|| revisions(db, project))
            .transpose()?;
        let result = pull(
            owner,
            db,
            project,
            crate::projects::display_name(p).unwrap_or("Project"),
        )
        .await;
        // A headless pass counts what the pull brought, not this machine's own uploads.
        let incoming = match revisions_before {
            Some(before) => revisions(db, project)?
                .into_iter()
                .filter(|(id, revision)| before.get(id) != Some(revision))
                .map(|(id, _)| id)
                .collect(),
            None => HashSet::new(),
        };
        if result.as_ref().is_err_and(|error| SyncError(error).holds()) {
            self.held.insert(project.to_string());
            return Ok(Continue(()));
        }
        let position = match result {
            Ok(position) => {
                record_result(db, &format!("{project}:pull"), Ok(()))?;
                position
            }
            Err(error) if service_error(&error) => return Err(error),
            Err(error) => {
                record_result(db, &format!("{project}:pull"), Err(error))?;
                return Ok(Continue(()));
            }
        };
        crate::host::get().check_checkout()?;
        if crate::projects::foreground_waiting()? || boundary(db, project)?.is_break() {
            return Ok(Break(()));
        }
        // The pull can bring an item the team has at the path of a create a
        // scan made before, which the service would refuse.
        let retired = crate::governance::retire_shadowed_creates(db, p)?;
        if !retry_only {
            queue_marked(db, p)?;
        }
        if db::get(&db::open()?, "user")? != owner {
            return Err("Account changed; sync will restart with its own cache".into());
        }
        reconcile_shared_plan_uploads(db, project)?;
        let resources = db::rows(
            db,
            "SELECT value FROM resources WHERE project=?",
            &[&project],
        )?;
        let apply_state = PullApplyState::load(db, p)?;
        let classify = || {
            resources
                .iter()
                .filter(|r| !apply_state.is_current(p, r))
                .collect::<Vec<_>>()
        };
        let pending = if reconcile {
            crate::scan_cache::reconcile(classify)
        } else {
            classify()
        };
        #[cfg(test)]
        PULL_APPLIED_RESOURCES.with_borrow_mut(|counts| {
            *counts.entry(project.to_owned()).or_default() += pending.len();
        });
        let mut last_progress: Option<Instant> = None;
        for (index, r) in pending.iter().enumerate() {
            if crate::projects::foreground_waiting()? || SyncQueue::cancelled(db, project)? {
                return Ok(Break(()));
            }
            let detail = format!(
                "{} · {}",
                crate::projects::display_name(p).unwrap_or("Project"),
                r["title"]
                    .as_str()
                    .or(r["logicalPath"].as_str())
                    .unwrap_or("Update")
            );
            if last_progress.is_none_or(|at| at.elapsed() >= Duration::from_millis(100)) {
                transfer_progress(
                    db,
                    Direction::Download,
                    "Applying updates on this Mac",
                    Some(&detail),
                    index,
                    Some(pending.len()),
                )?;
                last_progress = Some(Instant::now());
            }
            let id = r["resourceId"].as_str().ok_or("Missing resource")?;
            let result: Result<()> = async {
                download(owner, r).await?;
                for conflict in db::rows(db, "SELECT value FROM conflicts WHERE project=? AND json_extract(value,'$.resourceId')=?", &[&project, &id])? {
                    download(owner, &conflict["candidate"]).await?;
                }
                if crate::sources::for_resource(p, r).is_some() {
                    crate::host::get().check_checkout()?;
                    materialize(db, p, r)?;
                }
                Ok(())
            }.await;
            if result.as_ref().is_err_and(|e| service_error(e)) {
                return result.map(Continue);
            }
            if result.is_ok() && incoming.contains(id) {
                let held = r["kind"] == "skill"
                    && indexer::binding(db, id)?["pendingSkillScripts"]["revision"]
                        == r["revision"];
                if !held {
                    count(&mut self.moved, project, |moved| moved.pulled += 1);
                }
            }
            record_result(db, id, result)?;
            if index + 1 == pending.len()
                || last_progress.is_none_or(|at| at.elapsed() >= Duration::from_millis(100))
            {
                transfer_progress(
                    db,
                    Direction::Download,
                    "Applying updates on this Mac",
                    Some(&detail),
                    index + 1,
                    Some(pending.len()),
                )?;
                last_progress = Some(Instant::now());
            }
        }
        if crate::projects::foreground_waiting()? || boundary(db, project)?.is_break() {
            return Ok(Break(()));
        }
        crate::host::get().check_checkout()?;
        // This cache knows the team's items now, so the scan that waited for
        // the first pull, or one after creates were dropped, takes a
        // checkout's copy of one for that item.
        if !retry_only && (scan_after_pull || retired > 0) {
            let scanned = scan_project(db, p, false, reconcile_on_pull).await?;
            if crate::projects::foreground_waiting()? || boundary(db, project)?.is_break() {
                return Ok(Break(()));
            }
            if scanned {
                queue_marked(db, p)?;
                self.rescanned.insert(project.to_owned());
                if self.first_scans.remove(project) {
                    note_first_scan(db, project)?;
                }
            }
        }
        if !retry_only {
            record_result(
                db,
                &format!("{project}:skill-sharing"),
                crate::skill_reconciliation::queue_verified(db, p),
            )?;
        }
        record_result(
            db,
            &format!("{project}:history"),
            crate::attention::reconcile_project(db, p, true).map(|_| ()),
        )?;
        progress(
            db,
            "Updating memory index",
            crate::projects::display_name(p),
            0,
            None,
        )?;
        let build_index = || indexer::memory_index(db, p);
        let result = if reconcile {
            crate::scan_cache::reconcile(build_index)
        } else {
            build_index()
        };
        record_result(db, &format!("{project}:memory-index"), result)?;
        if !retry_only
            && crate::sources::views(p)
                .iter()
                .any(|source| source["path"].is_string())
        {
            let next = if reconcile { 0 } else { completed + 1 };
            self.reconciliation_progress
                .insert(project.to_owned(), (p.clone(), next));
        }
        if let Some(position) = position {
            crate::host::get().check_checkout()?;
            let tx = db.transaction().map_err(|e| e.to_string())?;
            position.save(&tx, project)?;
            tx.commit().map_err(|e| e.to_string())?;
        }
        self.project_feed_read = true;
        Ok(Continue(()))
    }

    fn finish_reconciliation(&mut self) -> Result<()> {
        for (project, (view, next)) in std::mem::take(&mut self.reconciliation_progress) {
            if crate::projects::foreground_waiting()?
                || project_has_retryable_errors(self.db, &project)?
            {
                continue;
            }
            let outbox = ProjectOutbox::open(self.db, &project)?;
            if !outbox.eligible(self.db, &view)?.is_empty() {
                continue;
            }
            let tx = rusqlite::Transaction::new_unchecked(self.db, TransactionBehavior::Immediate)
                .map_err(|error| error.to_string())?;
            if boundary(&tx, &project)?.is_continue() {
                db::set(&tx, &reconciliation_key(&project), &json!(next))?;
            }
            tx.commit().map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    async fn finish(&mut self) -> Result<()> {
        let db = &mut *self.db;
        let owner = self.owner;
        let project_filter = self.project_filter;
        progress(db, "Finishing sync", None, 0, None)?;
        if let Some(project) = project_filter {
            crate::codex_skills::retry_project(db, project)?;
        } else {
            crate::codex_skills::retry(db)?;
        }
        let devices = api_as(owner, "GET", "/v2/devices", None).await?;
        crate::device_metadata::update_devices(db, &devices)?;
        self.finish_reconciliation()
    }
}

async fn sync_workspace(
    db: &mut rusqlite::Connection,
    owner: &str,
    project_filter: Option<&str>,
    headless: Option<&mut Headless>,
) -> Result<WorkspaceSync> {
    let (moved, connected) = match headless {
        Some(Headless {
            moved, connected, ..
        }) => (Some(moved), Some(connected)),
        None => (None, None),
    };
    let mut pass = SyncPass::new(db, owner, project_filter);
    pass.moved = moved;
    if pass.prepare().await?.is_break() {
        return Ok(WorkspaceSync::Yielded);
    }
    let selected = |project: &Value| project_filter.is_none_or(|id| project["id"] == id);
    let connected = pass.connect_once(connected).await;
    let local = db::rows(
        pass.db,
        &format!(
            "SELECT value FROM projects WHERE {}",
            crate::projects::ACTIVE
        ),
        &[],
    )?
    .into_iter()
    .filter(selected)
    .map(|project| sync_ready_view(pass.db, &project))
    .collect::<Result<Vec<_>>>()?;
    for (p, waiting) in &local {
        if pass.preflight(p, *waiting).await?.is_break() {
            return Ok(WorkspaceSync::Yielded);
        }
    }
    if pass.mode == ProjectMode::Full {
        let held = db::rows(
            pass.db,
            &format!(
                "SELECT value FROM projects WHERE {}",
                crate::projects::CAPTURE_ONLY
            ),
            &[],
        )?;
        for p in &held {
            if pass.capture_project(p).await?.is_break() {
                return Ok(WorkspaceSync::Yielded);
            }
        }
    }
    if connected?.is_break() {
        return Ok(WorkspaceSync::Yielded);
    }
    for (p, _) in &local {
        if pass.authorize(p).await?.is_break() {
            return Ok(WorkspaceSync::Yielded);
        }
    }
    for (p, _) in &local {
        if pass.drain_outbox(p).await?.is_break() {
            return Ok(WorkspaceSync::Yielded);
        }
    }
    for (p, _) in &local {
        if pass.pull_project(p).await?.is_break() {
            return Ok(WorkspaceSync::Yielded);
        }
    }
    for (p, _) in &local {
        if pass.drain_untried(p).await?.is_break() {
            return Ok(WorkspaceSync::Yielded);
        }
    }
    pass.finish().await?;
    let db = pass.db;
    let has_errors: bool = db
        .query_row("SELECT EXISTS(SELECT 1 FROM errors)", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    Ok(WorkspaceSync::Complete(
        !pass.deferred.is_empty() || !pass.held.is_empty() || has_errors,
    ))
}

/// A headless pass over one project, like the daemon's project job: it checks
/// the project's files, sends its queued uploads and pulls its updates, then
/// sends what the pull queued. It registers the device and refreshes the
/// project list first, so it finds a project joined since the last full pass.
async fn sync_one_project(
    db: &mut rusqlite::Connection,
    owner: &str,
    project: &str,
    headless: &mut Headless,
) -> Result<WorkspaceSync> {
    let Headless {
        moved,
        connected,
        project_feed_read,
        ..
    } = headless;
    *project_feed_read = false;
    let mut pass = SyncPass::new(db, owner, None);
    pass.moved = Some(moved);
    let connection = pass.connect_once(Some(connected)).await;
    if matches!(connection, Ok(Break(()))) {
        return Ok(WorkspaceSync::Yielded);
    }
    if let Err(error) = crate::projects::active(pass.db, project) {
        return Err(connection.err().unwrap_or(error));
    }
    let p = db::rows(
        pass.db,
        &format!(
            "SELECT value FROM projects WHERE id=? AND {}",
            crate::projects::ACTIVE
        ),
        &[&project],
    )?
    .into_iter()
    .next()
    .ok_or("Missing project")?;
    if let Err(error) = connection {
        // Unconnected, it still checks the project's files and queues their
        // edits, as the daemon's job does before it reaches the service. A
        // governed project this cache hasn't pulled has its folders checked.
        let (p, waiting) = sync_ready_view(pass.db, &p)?;
        return match pass.check_files(&p, waiting).await? {
            Break(()) => Ok(WorkspaceSync::Yielded),
            Continue(()) => Err(error),
        };
    }
    if pass.sync_project(&p).await?.is_break() {
        return Ok(WorkspaceSync::Yielded);
    }
    *project_feed_read = pass.project_feed_read;
    Ok(WorkspaceSync::Complete(
        !pass.deferred.is_empty()
            || !pass.held.is_empty()
            || project_has_retryable_errors(pass.db, project)?,
    ))
}

/// How long the worker drains the queue at most before it goes on with the
/// rest of its tick, however many jobs stay ready.
const DRAIN: Duration = Duration::from_secs(60);

/// Runs the jobs that are ready until none is, foreground work waits, or
/// `until` passes. Between jobs it also stops for what ends the `run_mode`
/// loop, so jobs that stay ready can't hold that off.
pub(crate) async fn drain_queue(
    queue: &mut SyncQueue,
    interval: &Interval,
    foreground: bool,
    until: Instant,
    run: impl AsyncFn(&mut rusqlite::Connection, &crate::sync_queue::Job) -> Result<Outcome>,
) {
    let Ok(base) = db::base_root() else { return };
    while Instant::now() < until && !stopping(foreground) {
        let next = db::open().and_then(|db| SyncQueue::next(&db, SyncQueue::now()));
        let Ok(Some(job)) = next else { return };
        if job.project == WORKSPACE {
            let _ = crate::onboarding::resume_pending_connections().await;
        }
        let Ok(_slot) = SyncSlot::acquire(&base).await else {
            return;
        };
        if !matches!(queue.run_next(interval, &run).await, Ok(true)) {
            return;
        }
    }
}

/// Whether a worker stops: the background worker while an update waits to
/// install, the foreground worker once the background worker takes over.
fn stopping(foreground: bool) -> bool {
    if foreground {
        !db::open()
            .and_then(|db| foreground_enabled(&db))
            .unwrap_or(false)
    } else {
        crate::host::get().update_pending()
    }
}

/// Whether a sync error means the account has to sign in again.
pub(crate) fn signed_out(error: &str) -> bool {
    SyncError(error).status() == Some(401)
        || matches!(
            error,
            "Sign in required"
                | "Missing sign-in session"
                | "Session is invalid"
                | "Sync authentication: Sign in required"
                | "Sync authentication: Session is invalid"
        )
}

/// A fixed word for a failed sync that is safe to report without its message.
pub(crate) fn error_kind(error: &str) -> &'static str {
    if offline_error(error) {
        return "network";
    }
    if signed_out(error) {
        return "auth";
    }
    match SyncError(error).status() {
        Some(408) => "network",
        Some(403) => "access",
        Some(409 | 412) => "conflict",
        Some(429) => "rate_limited",
        Some(500..=599) => "server",
        _ if SyncError(error).access().is_some() => "access",
        _ => "other",
    }
}

fn failed_status(previous: &Value, error: &str) -> Value {
    let reason = if offline_error(error) {
        "offline"
    } else if signed_out(error) {
        "signedOut"
    } else {
        "service"
    };
    json!({"online":false,"lastSync":previous["lastSync"],"error":error,"reason":reason,"updatedAt":db::now()})
}

pub(crate) async fn run_job(
    db: &mut rusqlite::Connection,
    job: &crate::sync_queue::Job,
) -> Result<Outcome> {
    let result = sync_job(db, job).await;
    let result = if SyncQueue::cancelled(db, &job.project)? {
        Ok(Outcome::Cancelled)
    } else {
        result
    };
    let capture_failed = result.is_err() && SyncQueue::is_capture_only(db, &job.project)?;
    let previous = db::get(db, "sync")?;
    let status = match &result {
        Ok(Outcome::Yielded | Outcome::Cancelled | Outcome::Skipped | Outcome::Captured) => {
            previous
        }
        Ok(_) => json!({"online":true,"lastSync":db::now(),"updatedAt":db::now()}),
        Err(error) if capture_failed => {
            record_result(db, &job.project, Err(error.clone()))?;
            previous
        }
        Err(error) => failed_status(&previous, error),
    };
    db::set(db, "sync", &status)?;
    let more = SyncQueue::next(db, SyncQueue::now())?.is_some();
    if !more || crate::projects::foreground_waiting()? {
        db::set(db, "syncProgress", &Value::Null)?;
    }
    if !capture_failed
        && !matches!(
            result,
            Ok(Outcome::Yielded | Outcome::Cancelled | Outcome::Skipped | Outcome::Captured)
        )
    {
        let error = result.as_ref().err().map(String::as_str);
        let _ = crate::onboarding::reconcile_workspace_sync(db, error);
    }
    result
}

async fn sync_job(db: &mut rusqlite::Connection, job: &crate::sync_queue::Job) -> Result<Outcome> {
    let owner = db::get(db, "user")?
        .as_str()
        .ok_or("Sign in required")?
        .to_string();
    if job.project == WORKSPACE {
        let _ = crate::account_profile::flush_pending().await;
        progress(db, "Preparing sync", None, 0, None)?;
    }
    let project = db::rows(
        db,
        &format!(
            "SELECT value FROM projects WHERE id=? AND {}",
            crate::projects::ACTIVE
        ),
        &[&job.project],
    )?;
    let held = if project.is_empty() && job.project != WORKSPACE {
        db::rows(
            db,
            &format!(
                "SELECT value FROM projects WHERE id=? AND {}",
                crate::projects::CAPTURE_ONLY
            ),
            &[&job.project],
        )?
    } else {
        Vec::new()
    };
    let mut pass = SyncPass::new(db, &owner, None);
    let flow = match (project.first(), held.first()) {
        _ if job.project == WORKSPACE => pass.sync_workspace_global().await?,
        (Some(p), _) => pass.sync_project(p).await?,
        (None, Some(p)) => {
            let flow = pass.capture_project(p).await?;
            return Ok(if SyncQueue::cancelled(pass.db, &job.project)? {
                Outcome::Cancelled
            } else if flow.is_break() {
                Outcome::Yielded
            } else {
                Outcome::Captured
            });
        }
        (None, None) => return Ok(Outcome::Skipped),
    };
    Ok(if SyncQueue::cancelled(pass.db, &job.project)? {
        Outcome::Cancelled
    } else if flow.is_break() {
        Outcome::Yielded
    } else if !pass.deferred.is_empty()
        || !pass.held.is_empty()
        || project_has_retryable_errors(pass.db, &job.project)?
    {
        Outcome::Deferred
    } else {
        Outcome::Synced
    })
}

fn sync_ready_view(db: &rusqlite::Connection, project: &Value) -> Result<(Value, Option<i64>)> {
    let (view, waiting) = crate::sources::without_waiting(db, project)?;
    if let Some(at) = waiting {
        let id = project["id"].as_str().ok_or("Missing project")?;
        SyncQueue::request_at(db, id, Priority::Local, "new folder", at)?;
    }
    Ok((view, waiting))
}

/// One error for each item of `project` that failed: the project, a source
/// of it or a resource, then each upload the service refused. A refused
/// upload keeps its error on its queued row and later passes don't send it
/// again, so it counts in every pass until it's retried or discarded. An
/// item waiting for someone's review isn't a failure: neither the markers of
/// local edits to review, nor an upload the app lists to review rather than
/// as refused. A headless sync reports a pass that left a project with any
/// failure as failed.
pub(crate) fn project_failures(db: &rusqlite::Connection, project: &str) -> Result<Vec<String>> {
    let refused = db::rows(
        db,
        "SELECT json_object('path',path,'error',error,'resource',json_extract(value,'$.resource'))
         FROM outbox WHERE project=? AND error IS NOT NULL ORDER BY rowid",
        &[&project],
    )?;
    let mut failures = project_errors(db, project)?;
    failures.extend(refused.iter().filter_map(|upload| {
        let error = upload["error"].as_str()?;
        let path = upload["path"].as_str().unwrap_or("");
        (terminal_error(error)
            && !crate::upload_review::reviewable(path, Some(error), &upload["resource"]))
        .then(|| error.to_owned())
    }));
    Ok(failures)
}

/// The errors of `project`, its sources and its resources, except the markers
/// of local edits waiting for someone's review, which a retry can't settle.
fn project_errors(db: &rusqlite::Connection, project: &str) -> Result<Vec<String>> {
    Ok(db::rows(
        db,
        "SELECT json_quote(error) FROM errors
         WHERE (source=?1 OR substr(source,1,length(?1)+1)=?1||':'
           OR source IN (SELECT id FROM resources WHERE project=?1))
         AND error NOT IN (?2,?3,?4) ORDER BY source",
        &[
            &project,
            &crate::skill_reconciliation::LOCAL_EDITS,
            &indexer::SKILL_MIRROR_REVIEW,
            &PLAN_REVIEW_PENDING,
        ],
    )?
    .into_iter()
    .filter_map(|error| error.as_str().map(str::to_owned))
    .collect())
}

fn project_has_retryable_errors(db: &rusqlite::Connection, project: &str) -> Result<bool> {
    Ok(!project_errors(db, project)?.is_empty())
}

/// Cuts `text` to at most `limit` UTF-16 code units, the length orka-api's
/// sync bodies count, ending it with "…" if cut.
pub(crate) fn shorten(text: &str, limit: usize) -> String {
    if text.encode_utf16().count() <= limit {
        return text.to_owned();
    }
    let mut units = 1;
    let kept = text
        .chars()
        .take_while(|character| {
            units += character.len_utf16();
            units <= limit
        })
        .collect::<String>();
    format!("{kept}…")
}

fn plan_upload_needs_review(
    db: &rusqlite::Connection,
    project: &str,
    resource: &str,
) -> Result<bool> {
    let uploads = db::rows(
        db,
        "SELECT json_object('path',path,'error',error,'resource',json_extract(value,'$.resource'))
         FROM outbox WHERE project=? AND error IS NOT NULL
           AND json_extract(value,'$.resource.resourceId')=?",
        &[&project, &resource],
    )?;
    Ok(uploads.iter().any(|upload| {
        crate::upload_review::reviewable(
            upload["path"].as_str().unwrap_or(""),
            upload["error"].as_str(),
            &upload["resource"],
        )
    }))
}

fn reconcile_shared_plan_uploads(db: &mut rusqlite::Connection, project: &str) -> Result<()> {
    let tx = db.transaction().map_err(|error| error.to_string())?;
    let stale = db::rows(
        &tx,
        "SELECT json_object('id',o.id,'change',json(o.value),'current',json(r.value))
         FROM outbox o JOIN resources r ON r.project=o.project
           AND r.id=json_extract(o.value,'$.resource.resourceId')
         WHERE o.project=? AND o.path='/v2/sync/push' AND o.error=?
           AND json_extract(o.value,'$.resource.kind')='plan'",
        &[&project, &EXACT_REVISION_CONFLICT],
    )?;
    for row in stale {
        let change = &row["change"];
        let current = &row["current"];
        let Some(input) = change["resource"].as_object() else {
            continue;
        };
        if change["id"] != row["id"]
            || change["projectId"] != project
            || current["projectId"] != project
            || current["access"]["mode"] == "hidden"
            || current["kind"] != "plan"
            || change["resource"]["deleted"] != false
            || ["resourceId", "source", "logicalPath", "title", "files"]
                .iter()
                .any(|key| input.get(*key).is_none_or(Value::is_null))
            || current["revision"]
                .as_u64()
                .zip(change["baseRevision"].as_u64())
                .is_none_or(|(revision, base)| revision <= base)
        {
            continue;
        }
        if input
            .iter()
            .all(|(key, value)| current.get(key) == Some(value))
            && ["sourceId", "memory", "contextSources"]
                .iter()
                .all(|key| current[*key].is_null() || input.contains_key(*key))
        {
            tx.execute(
                "DELETE FROM outbox WHERE project=? AND id=? AND error=?",
                params![project, row["id"].as_str(), EXACT_REVISION_CONFLICT],
            )
            .map_err(|error| error.to_string())?;
        }
    }
    tx.commit().map_err(|error| error.to_string())
}

pub(crate) fn record_result(
    db: &rusqlite::Connection,
    source: &str,
    result: Result<()>,
) -> Result<()> {
    match result {
        Ok(()) => {
            let exists: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM errors WHERE source=?)",
                    [source],
                    |r| r.get(0),
                )
                .map_err(|e| e.to_string())?;
            if exists {
                db.execute("DELETE FROM errors WHERE source=?", [source])
                    .map_err(|e| e.to_string())?;
            }
        }
        Err(error) => {
            db.execute(
                "INSERT INTO errors VALUES(?,?) ON CONFLICT(source) DO UPDATE SET error=excluded.error",
                params![source, error],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub(crate) fn cloud_transport_error(error: &str) -> bool {
    matches!(
        error,
        "Cloud unavailable; local work stays queued"
            | "Blob upload failed; retry retained"
            | "Blob download failed"
    )
}

pub(crate) fn offline_error(error: &str) -> bool {
    cloud_transport_error(error) || error == "Sync authentication: Cannot reach the sign-in service"
}

pub(crate) fn temporary_service_failure(error: &str) -> bool {
    offline_error(error) || matches!(SyncError(error).status(), Some(408 | 429 | 500..=599))
}

pub(crate) fn transient_upload_error(error: &str) -> bool {
    temporary_service_failure(error)
        && !matches!(
            error.strip_prefix(CONSOLIDATION_PENDING),
            Some(
                "jev_disabled"
                    | "jev_missing_key"
                    | "jev_context_limit"
                    | "jev_http_401"
                    | "jev_http_403"
            )
        )
}

pub(crate) fn service_error(error: &str) -> bool {
    temporary_service_failure(error)
        || error == crate::host::CHECKOUT_CHANGED
        || SyncError(error).status() == Some(401)
        || error == "Sign in required"
        || error == "Missing sign-in session"
        || error == "Session is invalid"
        || error.starts_with("Sync authentication: ")
        || error.ends_with(": Sync service returned an unreadable response")
        || error.starts_with("Account ")
        || error.starts_with("Service changed")
}

fn defer_upload(queued: &Value, error: &str) -> bool {
    consolidation_pending(queued, error)
        || error.starts_with("Local upload: ")
        || (queued["path"] == crate::selective_sharing::QUEUE_PATH
            && queued["value"]["resource"]["source"]
                .as_str()
                .and_then(crate::agent_sessions::service_upgrade)
                .is_some_and(|upgrade| {
                    crate::agent_sessions::current_service_upgrade_message(error) == upgrade
                }))
}

const CONSOLIDATION_PENDING: &str = "503: Memory consolidation pending: ";

/// Outbox rows `o` that sync still sends: those with no error or one it retries,
/// a memory held for review and a session copy waiting for redaction. Bind
/// [`crate::memory_upload_review::LOCAL_REVIEW`] as parameter 2.
pub(crate) const UNSENT: &str = "(EXISTS(SELECT 1 FROM meta WHERE key='sessionOutboxRedaction:'||o.id) OR o.error=?2 OR o.error IS NULL OR o.error NOT GLOB '4[0-9][0-9]:*' OR substr(o.error,1,3) IN ('401','408','429'))";

fn consolidation_pending(queued: &Value, error: &str) -> bool {
    if !matches!(
        queued["path"].as_str(),
        Some(
            "/v2/sync/push"
                | crate::context_sharing::QUEUE_PATH
                | crate::selective_sharing::QUEUE_PATH
        )
    ) || queued["value"]["resource"]["kind"] != "memory"
    {
        return false;
    }
    let Some(reason) = error.strip_prefix(CONSOLIDATION_PENDING) else {
        return false;
    };
    matches!(
        reason,
        "owner_decision_pending"
            | "invalid_answers"
            | "jev_disabled"
            | "jev_missing_key"
            | "jev_context_limit"
            | "jev_network"
            | "jev_invalid_response"
            | "jev_invalid_answers"
            | "jev_invalid_probabilities"
            | "jev_uncertain"
    ) || reason
        .strip_prefix("jev_http_")
        .and_then(|code| code.parse::<u16>().ok())
        .is_some_and(|code| (100..=599).contains(&code))
}

struct ProjectOutbox<'p> {
    project: &'p str,
    cursor_key: String,
    cursor: i64,
}

impl<'p> ProjectOutbox<'p> {
    const LEGACY_CURSOR: &'static str = "syncUploadCursor";

    fn open(db: &rusqlite::Connection, project: &'p str) -> Result<Self> {
        Self::migrate(db)?;
        crate::context_sharing::reconcile_skill_requests(db, project)?;
        crate::memory_upload::reconcile(db, project)?;
        let cursor_key = format!("{}:{project}", Self::LEGACY_CURSOR);
        let cursor = db::get(db, &cursor_key)?.as_i64().unwrap_or(0);
        Ok(Self {
            project,
            cursor_key,
            cursor,
        })
    }

    fn migrate(db: &rusqlite::Connection) -> Result<()> {
        let legacy = db::get(db, Self::LEGACY_CURSOR)?;
        if legacy.is_null() {
            return Ok(());
        }
        let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT OR IGNORE INTO meta(key,value) SELECT ?1 || ':' || id, ?2 FROM projects",
            params![Self::LEGACY_CURSOR, legacy.to_string()],
        )
        .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM meta WHERE key=?", [Self::LEGACY_CURSOR])
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    fn queued(&self, db: &rusqlite::Connection) -> Result<Vec<Value>> {
        let source = crate::sources::OUTBOX_SOURCE;
        db::rows(db, &format!("SELECT json_object('sequence',o.rowid,'id',o.id,'project',o.project,'path',o.path,'value',json(o.value),'error',o.error,'sourceId',{source}) FROM outbox o WHERE o.project=? AND {UNSENT} ORDER BY o.rowid"), &[&self.project,&crate::memory_upload_review::LOCAL_REVIEW])
    }

    fn eligible(&self, db: &rusqlite::Connection, p: &Value) -> Result<Vec<Value>> {
        let paused_sources = crate::sources::paused_upload_sources(p);
        Ok(self
            .queued(db)?
            .into_iter()
            .filter(|q| {
                if paused_sources.contains(&q["sourceId"]) {
                    return false;
                }
                if q["path"] == crate::selective_sharing::QUEUE_PATH {
                    crate::selective_sharing::authorized_origin(db, q)
                        .is_ok_and(|origin| origin.is_some())
                } else {
                    crate::projects::sharing_allowed(
                        p,
                        crate::projects::queued_kind(q["path"].as_str().unwrap_or(""), &q["value"]),
                    )
                }
            })
            .collect())
    }

    /// The uploads of `queued` to send next, leaving out those the pass has
    /// `tried`, which count toward its batch.
    fn batch<'q>(&self, queued: &'q [Value], tried: &HashSet<Value>) -> Vec<&'q Value> {
        select_uploads(
            queued,
            self.cursor,
            tried,
            UPLOAD_BATCH.saturating_sub(tried.len()),
        )
    }

    fn advance(&mut self, db: &rusqlite::Connection, sequence: &Value) -> Result<()> {
        self.cursor = sequence.as_i64().unwrap_or(self.cursor);
        db::set(db, &self.cursor_key, sequence)
    }
}

pub(crate) fn record_upload_failure(
    db: &rusqlite::Connection,
    queued: &Value,
    error: &str,
) -> Result<bool> {
    let held = project_held_error(error);
    let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "UPDATE outbox SET error=? WHERE id=?",
        params![(!held).then_some(error), queued["id"].as_str()],
    )
    .map_err(|e| e.to_string())?;
    crate::memory_upload::settle_failure(&tx, queued, error)?;
    if !held && terminal_error(error) && queued["path"] == crate::selective_sharing::QUEUE_PATH {
        tx.execute("DELETE FROM meta WHERE key LIKE 'share-preview:%' AND json_extract(value,'$.change.id')=?", [queued["id"].as_str()])
            .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(held)
}

pub(crate) fn project_held_error(error: &str) -> bool {
    SyncError(error).holds()
}

/// The most uploads of a project that a pass sends.
const UPLOAD_BATCH: usize = 100;

/// At most `limit` uploads of `queued` to send, from the one after `cursor`:
/// the first queued for each item, unless it waits for a memory review or is
/// one of the `tried`.
fn select_uploads<'q>(
    queued: &'q [Value],
    cursor: i64,
    tried: &HashSet<Value>,
    limit: usize,
) -> Vec<&'q Value> {
    let mut resources = HashSet::new();
    let mut uploads: Vec<_> = queued
        .iter()
        .filter(|q| {
            let input = &q["value"];
            let resource = input["resource"]["resourceId"]
                .as_str()
                .or_else(|| input["resourceId"].as_str())
                .or_else(|| q["id"].as_str());
            resources.insert((q["project"].as_str(), resource))
                && q["waitForMemoryReview"] != true
                && !tried.contains(&q["id"])
        })
        .collect();
    let start = uploads.partition_point(|q| q["sequence"].as_i64().unwrap_or(0) <= cursor);
    uploads.rotate_left(start);
    uploads.truncate(limit);
    uploads
}

pub(crate) struct SyncError<'a>(pub(crate) &'a str);

impl<'a> SyncError<'a> {
    const ACCESS: [&'static str; 3] = ["project_archived", "project_deleted", "not_member"];

    fn message(status: u16, body: &Value, fallback: &str) -> String {
        let message = body["error"].as_str().unwrap_or(fallback);
        if status == 409 && body["code"] == "session_tools_disabled" {
            return "503: The session tool preference changed. Sync will rebuild the upload."
                .into();
        }
        if status == 503
            && body["code"] == "owner_decision_pending"
            && message == "Memory consolidation pending: jev_uncertain"
        {
            return crate::selective_sharing::OWNER_DECISION_PENDING.into();
        }
        let message = if crate::host::registered() {
            crate::host::get().service_error_text(message)
        } else {
            message.to_owned()
        };
        match body["code"]
            .as_str()
            .filter(|code| Self::ACCESS.contains(code) || *code == "knowledge_role_consumer")
        {
            Some(code) => format!("{status}: {code}: {message}"),
            None => format!("{status}: {message}"),
        }
    }

    pub(crate) fn status(&self) -> Option<u16> {
        self.0
            .split_once(':')
            .and_then(|(status, _)| status.parse().ok())
    }

    fn access(&self) -> Option<&'a str> {
        let (_, rest) = self.0.split_once(": ")?;
        let (code, _) = rest.split_once(": ")?;
        Self::ACCESS.into_iter().find(|known| *known == code)
    }

    fn holds(&self) -> bool {
        matches!(self.access(), Some("project_archived" | "project_deleted"))
    }

    fn terminal(&self) -> bool {
        matches!(self.status(), Some(400..=499)) && !matches!(self.status(), Some(401 | 408 | 429))
    }
}

pub fn terminal_error(error: &str) -> bool {
    SyncError(error).terminal()
}

struct Presence;

impl Presence {
    fn bodies(db: &rusqlite::Connection) -> Result<Vec<Value>> {
        let device = db::device(db)?;
        let mut bodies = Vec::new();
        for p in db::rows(
            db,
            &format!(
                "SELECT value FROM projects WHERE {}",
                crate::projects::ACTIVE
            ),
            &[],
        )? {
            let project = p["id"].as_str().ok_or("Missing project")?;
            let mut ids = Vec::new();
            if crate::projects::sharing_allowed(&p, "session") {
                for b in db::rows(db,"SELECT value FROM bindings WHERE project=? AND json_extract(value,'$.base.kind')='session'",&[&project])? {if let Some(id) = b["nativeId"].as_str() {if native::active(db,id,b["base"]["source"].as_str().unwrap_or("")){ids.push(b["base"]["resourceId"].clone());}}}
            }
            bodies.push(json!({"projectId":project,"deviceId":device,"sessions":ids}));
        }
        Ok(bodies)
    }

    async fn send(bodies: Vec<Value>, post: impl AsyncFn(Value) -> Result<()>) -> Result<()> {
        for body in bodies {
            let _ = post(body).await;
        }
        Ok(())
    }
}

/// Tells the service which projects and sessions are active on this Mac. It
/// reads them with the workspace held shared, beside project syncs, and
/// sends them holding no lock: each request is for the account and service
/// it read them for, and none is sent once either changes.
async fn heartbeat() -> Result<()> {
    if crate::projects::foreground_waiting()? {
        return Ok(());
    }
    let (owner, origin, bodies) = {
        let _lock = crate::projects::wait_for_shared_lock(Duration::ZERO)?
            .ok_or("A sync or account change is in progress")?;
        let db = db::open()?;
        let owner = db::get(&db, "user")?;
        let owner = owner.as_str().ok_or("Sign in required")?.to_owned();
        let origin = db::get(&db, "config")?["apiUrl"]
            .as_str()
            .ok_or("Configure the service")?
            .to_owned();
        (owner, origin, Presence::bodies(&db)?)
    };
    Presence::send(bodies, async |body| {
        api_at(&owner, &origin, "POST", "/v2/presence", Some(&body))
            .await
            .map(|_| ())
    })
    .await
}
/// Whether background sync is on before the user chooses: only for the
/// default profile on macOS.
pub(crate) fn background_default() -> bool {
    cfg!(target_os = "macos") && crate::host::get().profile() == "default"
}
pub(crate) fn foreground_enabled(db: &rusqlite::Connection) -> Result<bool> {
    let enabled = db::get(db, "background")?.as_bool().unwrap_or_else(|| {
        crate::onboarding::snapshot(db)
            .map(|v| v["active"] != true && background_default())
            .unwrap_or(false)
    });
    Ok(!enabled && db::get(db, "backgroundHandoff")? != true)
}
pub fn start_foreground() {
    std::thread::spawn(|| {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };
        runtime.block_on(async {
            loop {
                if db::open()
                    .and_then(|db| foreground_enabled(&db))
                    .unwrap_or(false)
                {
                    run_mode(true).await;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
    });
}
pub async fn run() {
    run_mode(false).await;
}
/// A digest of this Mac's network interfaces, or nothing where there is no
/// such probe.
fn network_state() -> String {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/sbin/scutil")
            .arg("--nwi")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| db::digest(&o.stdout))
            .unwrap_or_default()
    }
    #[cfg(not(target_os = "macos"))]
    String::new()
}

pub(crate) async fn run_mode(foreground: bool) {
    let Ok(lock) = db::daemon_lock() else { return };
    if lock.try_lock_exclusive().is_err() {
        return;
    }
    let executable_identity = db::executable_identity().unwrap_or_default();
    let mut queue = SyncQueue::new(SyncQueue::now());
    let mut beat = Instant::now();
    let _heartbeats = crate::sync_heartbeat::Heartbeats::start();
    let mut network_poll = Instant::now();
    let _worktrees = crate::worktree_integration::Poll::start();
    let _local_edits = crate::local_edit_watch::Watcher::start();
    let _private_capture = crate::private_cloud::capture::Worker::start();
    let mut network = String::new();
    loop {
        if !foreground && crate::host::get().update_pending() {
            return;
        }
        let Ok(db) = db::open() else {
            tokio::time::sleep(Duration::from_secs(1)).await;
            continue;
        };
        if foreground && !foreground_enabled(&db).unwrap_or(false) {
            return;
        }
        let cfg = db::get(&db, "config").unwrap_or(json!({}));
        let interval = Interval::from_config(&cfg);
        let user = db::get(&db, "user")
            .unwrap_or(Value::Null)
            .as_str()
            .unwrap_or("")
            .to_string();
        let reconnect = if !user.is_empty() && Instant::now() >= network_poll {
            network_poll = Instant::now() + Duration::from_secs(10);
            let state = network_state();
            let changed = !network.is_empty() && !state.is_empty() && network != state;
            network = state;
            changed
        } else {
            false
        };
        db::set(
            &db,
            "daemon",
            &json!({"running":true,"heartbeat":db::now(),"executableIdentity":executable_identity}),
        )
        .ok();
        drop(db);
        let onboarding_active = db::open()
            .and_then(|db| crate::onboarding::snapshot(&db))
            .is_ok_and(|value| value["active"] == true);
        let onboarding_sync = crate::onboarding::sync_running().unwrap_or(false);
        if reconnect && !onboarding_active && !onboarding_sync {
            crate::onboarding::resume_sync();
        }
        if !user.is_empty() && !onboarding_active && !onboarding_sync {
            let queued = db::open().and_then(|db| {
                let now = SyncQueue::now();
                SyncQueue::recover(&db, now)?;
                SyncQueue::accept_request(&db, now)?;
                if reconnect {
                    SyncQueue::enqueue_all(&db, Priority::Local, "network", now)?;
                }
                queue.enqueue_due(&db, now, &interval)
            });
            if queued.is_ok() {
                let until = Instant::now() + DRAIN;
                drain_queue(&mut queue, &interval, foreground, until, run_job).await;
            }
        }
        let due = !onboarding_active && !user.is_empty() && Instant::now() >= beat;
        // A worker that stops, as for an update, leaves without waiting for
        // the service.
        if due && !stopping(foreground) {
            let _ = heartbeat().await;
            beat = Instant::now() + Duration::from_secs(60);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

fn prepare_local(db: &rusqlite::Connection, project: &Value) -> Result<()> {
    for source in crate::sources::views(project) {
        crate::repair::project_state(db, &source)?;
    }
    packages::recover_project_installations(db, project)?;
    rebuild_unredacted_outbox_for(db, Some(project["id"].as_str().ok_or("Missing project")?))
}

fn scan_held(db: &rusqlite::Connection, project: &Value) -> Result<bool> {
    indexer::clear_orphan_held_captures(db)?;
    let (mut capture, _) = crate::sources::without_waiting(db, project)?;
    capture["captureOnly"] = json!(true);
    capture["deferAutomaticSharing"] = json!(true);
    indexer::scan_with_status(db, &capture, false)
}

pub fn capture_held(db: &rusqlite::Connection, project: &str) -> Result<bool> {
    let saved = db::rows(
        db,
        &format!(
            "SELECT value FROM projects WHERE id=? AND {}",
            crate::projects::CAPTURE_ONLY
        ),
        &[&project],
    )?
    .into_iter()
    .next();
    let Some(saved) = saved else {
        return Ok(true);
    };
    prepare_local(db, &saved)?;
    scan_held(db, &saved)
}

#[cfg(test)]
mod request_tests {
    use super::*;
    use crate::{host::TokenFuture, test_http::read_head};
    use tokio::io::{AsyncWriteExt, BufReader};

    struct StaticToken;

    impl TokenSource for StaticToken {
        fn token<'a>(&'a self, _: &'a str, _: &'a str) -> TokenFuture<'a> {
            Box::pin(async { Ok("static-token".to_owned()) })
        }
        fn fresh_token(&self, _: &str, _: &str) -> Result<Option<String>> {
            Ok(Some("static-token".to_owned()))
        }
    }

    #[tokio::test]
    async fn requests_carry_the_token_and_governance_header_and_refuse_redirects() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            let head = read_head(&mut socket).await;
            socket
                .write_all(b"HTTP/1.1 302 Found\r\nLocation: /elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
            head
        });
        let response = request_with(&StaticToken, "owner", &origin, "GET", "/v2/instance")
            .await
            .unwrap()
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::FOUND);
        let (route, headers) = server.await.unwrap();
        assert_eq!(route, "GET /v2/instance");
        for header in [
            ("authorization", "Bearer static-token"),
            ("x-orka-governance", "1"),
        ] {
            assert!(
                headers.contains(&(header.0.to_owned(), header.1.to_owned())),
                "{headers:?}"
            );
        }
    }
}

#[cfg(test)]
#[path = "memory_upload_review_tests.rs"]
mod memory_upload_review_tests;

#[cfg(test)]
mod queue_tests {
    use super::*;

    /// A tick drains the queue a minute at most, so the presence it sends
    /// after, which the service shows for three minutes, goes between drains
    /// however many jobs stay ready.
    #[test]
    fn a_tick_drains_the_queue_a_minute_at_most() {
        assert_eq!(DRAIN, Duration::from_secs(60));
    }

    #[test]
    fn device_registration_only_reports_version_when_advertised() {
        let client = reqwest::Client::new();
        for (capabilities, expected) in [
            (
                json!({ "desktopAnalytics": 1 }),
                Some(env!("CARGO_PKG_VERSION")),
            ),
            (json!({}), None),
            (json!(null), None),
            (json!({ "desktopAnalytics": 2 }), None),
        ] {
            let request = with_desktop_version(
                client.post("http://localhost/v2/devices"),
                capabilities["desktopAnalytics"] == 1,
            )
            .build()
            .unwrap();
            assert_eq!(
                request
                    .headers()
                    .get(DESKTOP_VERSION_HEADER)
                    .map(|version| version.to_str().unwrap()),
                expected,
            );
        }
    }

    #[tokio::test]
    async fn mixed_replica_registration_retries_once_with_only_public_fields() {
        let public = json!({"id":"device","name":"Mac","hardwareFamily":"laptop"});
        let mut private = public.clone();
        private["privateName"] = json!("Studio Mac");
        for second in [Ok(()), Err("400: Invalid request".to_string())] {
            let mut requests = Vec::new();
            let result = send_registration(private.clone(), async |body| {
                requests.push(body.clone());
                match requests.len() {
                    1 => Err("400: Invalid request".into()),
                    2 => second.clone(),
                    _ => panic!("retried a legacy registration"),
                }
            })
            .await;
            assert_eq!(requests, [private.clone(), public.clone()]);
            assert_eq!(result, second);
        }

        for (body, response) in [
            (public, Err("400: Invalid request".to_string())),
            (private.clone(), Err("400: Invalid device".to_string())),
            (private.clone(), Err("403: Forbidden".to_string())),
            (private.clone(), Err("503: Service unavailable".to_string())),
            (private, Ok(())),
        ] {
            let mut requests = Vec::new();
            let result = send_registration(body.clone(), async |sent| {
                requests.push(sent.clone());
                response.clone()
            })
            .await;
            assert_eq!(requests, [body]);
            assert_eq!(result, response);
        }
    }

    #[test]
    fn archived_and_deleted_projects_hold_while_a_member_error_stays_terminal() {
        for code in ["project_archived", "project_deleted"] {
            let error = format!("403: {code}: Project is unavailable");
            assert!(SyncError(&error).holds(), "{error}");
            assert!(terminal_error(&error), "{error}");
        }
        for error in ["403: not_member: Not a member", "403: Forbidden"] {
            assert!(!SyncError(error).holds(), "{error}");
            assert!(terminal_error(error), "{error}");
        }
        assert!(!SyncError("403: Project: deleted").holds());
        let reply = json!({"error":"Project is deleted","code":"project_deleted"});
        let error = SyncError::message(403, &reply, "Service unavailable");
        assert_eq!(error, "403: project_deleted: Project is deleted");
        assert_eq!(SyncError(&error).status(), Some(403));
        assert!(!service_error(&error));
        let older = SyncError::message(403, &json!({"error":"Forbidden"}), "Rejected");
        assert_eq!(older, "403: Forbidden");
        assert!(terminal_error(&older));
        let other = SyncError::message(
            409,
            &json!({"error":"Already invited","code":"already_member"}),
            "Rejected",
        );
        assert_eq!(other, "409: Already invited");
        assert_eq!(SyncError(&other).access(), None);
        assert!(!SyncError(&other).holds());
    }

    #[tokio::test]
    async fn governance_lifecycle_refusals_hold_pending_work_without_permission_errors() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("ORKA_TEST_HOME", home.path());
        db::open().unwrap();
        for code in ["project_archived", "project_deleted"] {
            let (_root, mut db) = outbox_db(&["a"]);
            enqueue(&db, "a", "memory");
            let before = db::rows(&db, "SELECT value FROM outbox", &[]).unwrap();
            record_result(
                &db,
                "a:permissions",
                Err("403: stale permission error".into()),
            )
            .unwrap();
            let mut pass = SyncPass::new(&mut db, "owner", None);
            let error = format!("403: {code}: Project is unavailable");
            assert!(pass
                .record_authorization("a", Err(error))
                .unwrap()
                .is_continue());
            assert!(pass.held.contains("a"));
            assert!(!pass.blocked.contains("a"));
            let project = json!({"id":"a"});
            assert!(pass.drain_outbox(&project).await.unwrap().is_continue());
            assert!(pass.pull_project(&project).await.unwrap().is_continue());
            assert_eq!(
                db::rows(pass.db, "SELECT value FROM outbox", &[]).unwrap(),
                before
            );
            assert!(
                db::rows(pass.db, "SELECT json_quote(error) FROM errors", &[])
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[test]
    fn governance_member_refusals_and_outages_keep_their_existing_behavior() {
        for error in ["403: not_member: Not a member", "403: Forbidden"] {
            let (_root, mut db) = outbox_db(&["a"]);
            let mut pass = SyncPass::new(&mut db, "owner", None);
            assert!(pass
                .record_authorization("a", Err(error.into()))
                .unwrap()
                .is_continue());
            assert!(pass.blocked.contains("a"));
            assert!(!pass.held.contains("a"));
            assert_eq!(
                db::rows(pass.db, "SELECT json_quote(error) FROM errors", &[]).unwrap(),
                [json!(error)]
            );
            assert!(pass
                .record_authorization("a", Ok(()))
                .unwrap()
                .is_continue());
            assert!(
                db::rows(pass.db, "SELECT json_quote(error) FROM errors", &[])
                    .unwrap()
                    .is_empty()
            );
        }
        let (_root, mut db) = outbox_db(&["a"]);
        let mut pass = SyncPass::new(&mut db, "owner", None);
        assert_eq!(
            pass.record_authorization("a", Err("503: Service unavailable".into()))
                .unwrap_err(),
            "503: Service unavailable"
        );
        assert!(pass.held.is_empty());
        assert!(pass.blocked.is_empty());
    }

    #[test]
    fn held_rows_keep_no_error_so_a_restore_sends_them_again() {
        let (_root, db) = outbox_db(&["a"]);
        enqueue(&db, "a", "memory");
        let outbox = ProjectOutbox::open(&db, "a").unwrap();
        let row = outbox.queued(&db).unwrap().remove(0);
        let saved = || {
            db.query_row("SELECT error FROM outbox", [], |r| {
                r.get::<_, Option<String>>(0)
            })
            .unwrap()
        };
        for code in ["project_archived", "project_deleted"] {
            db.execute("UPDATE outbox SET error='403: project_deleted: stale'", [])
                .unwrap();
            let error = format!("403: {code}: Project is unavailable");
            assert!(record_upload_failure(&db, &row, &error).unwrap(), "{error}");
            assert_eq!(saved(), None);
            assert_eq!(outbox.queued(&db).unwrap().len(), 1);
        }
        let error = "403: not_member: Not a member";
        assert!(!record_upload_failure(&db, &row, error).unwrap());
        assert_eq!(saved().as_deref(), Some(error));
        assert!(outbox.queued(&db).unwrap().is_empty());
    }

    #[test]
    fn identical_rejected_plan_upload_is_settled_without_resending_or_dropping_other_edits() {
        let (_root, mut db) = outbox_db(&["a", "b"]);
        let shared_fields = json!({
            "resourceId":"plan","sourceId":"source","kind":"plan","source":"codex",
            "logicalPath":"codex/files/plan.md","title":"Shared plan","deleted":false,
            "files":[{"path":"content.md","hash":"shared","size":10,"executable":false}],
            "contextSources":["related"]
        });
        let mut accepted = shared_fields.clone();
        accepted["projectId"] = json!("a");
        accepted["revision"] = json!(1);
        accepted["owner"] = json!("teammate");
        accepted["access"] = json!({"mode":"publish"});
        db::upsert(&db, "resources", "plan", "a", &accepted).unwrap();
        let put = |id: &str, project: &str, base: u64, resource: Value, error: Option<&str>| {
            let request =
                json!({"id":id,"projectId":project,"baseRevision":base,"resource":resource});
            db.execute(
                "INSERT INTO outbox VALUES(?,?,'/v2/sync/push',?,?)",
                params![id, project, request.to_string(), error],
            )
            .unwrap();
        };
        put(
            "identical",
            "a",
            0,
            shared_fields.clone(),
            Some(EXACT_REVISION_CONFLICT),
        );
        put(
            "another-project",
            "b",
            0,
            shared_fields.clone(),
            Some(EXACT_REVISION_CONFLICT),
        );
        put("newer-request", "a", 1, shared_fields.clone(), None);
        put(
            "different-error",
            "a",
            0,
            shared_fields.clone(),
            Some("403: Forbidden"),
        );
        let mut different_copy = shared_fields.clone();
        different_copy["files"][0]["hash"] = json!("local-only");
        put(
            "different-content",
            "a",
            0,
            different_copy,
            Some(EXACT_REVISION_CONFLICT),
        );
        let mut different_context = shared_fields;
        different_context
            .as_object_mut()
            .unwrap()
            .remove("contextSources");
        put(
            "different-context",
            "a",
            0,
            different_context,
            Some(EXACT_REVISION_CONFLICT),
        );

        reconcile_shared_plan_uploads(&mut db, "a").unwrap();
        reconcile_shared_plan_uploads(&mut db, "a").unwrap();
        assert_eq!(
            db::rows(&db, "SELECT json_quote(id) FROM outbox ORDER BY rowid", &[]).unwrap(),
            [
                json!("another-project"),
                json!("newer-request"),
                json!("different-error"),
                json!("different-content"),
                json!("different-context"),
            ]
        );
        assert_eq!(
            db::rows(&db, "SELECT value FROM resources WHERE id='plan'", &[]).unwrap(),
            [accepted]
        );
        assert!(plan_upload_needs_review(&db, "a", "plan").unwrap());
    }

    #[test]
    fn review_only_items_do_not_schedule_failure_backoff_or_hide_other_errors() {
        let (_root, db) = outbox_db(&["a", "b"]);
        for (source, error) in [
            ("a:skills", crate::skill_reconciliation::LOCAL_EDITS),
            ("a:mirrors", indexer::SKILL_MIRROR_REVIEW),
            ("a:plans", PLAN_REVIEW_PENDING),
            ("b:pull", "Could not download an update"),
        ] {
            record_result(&db, source, Err(error.into())).unwrap();
        }
        assert!(!project_has_retryable_errors(&db, "a").unwrap());
        assert!(project_has_retryable_errors(&db, "b").unwrap());
        record_result(&db, "a:pull", Err("Could not download an update".into())).unwrap();
        assert!(project_has_retryable_errors(&db, "a").unwrap());
        assert_eq!(
            db::rows(&db, "SELECT json_quote(error) FROM errors", &[])
                .unwrap()
                .len(),
            5
        );
    }

    #[test]
    #[cfg(unix)]
    fn reconciled_plan_installs_its_baseline_without_rewriting_an_identical_file() {
        use std::os::unix::fs::MetadataExt;

        let (home, mut db) = outbox_db(&["a"]);
        std::env::set_var("ORKA_TEST_HOME", home.path());
        let root = home.path().join("workspace");
        let path = root.join(".codex/plans/plan.md");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "# Shared plan\n").unwrap();
        let original_inode = fs::metadata(&path).unwrap().ino();
        let project = json!({"id":"a","path":root,"sharing":{"plan":true}});
        let files = json!([crate::plans::content(b"# Shared plan\n").unwrap()]);
        let guard = indexer::manifest_hash(&files);
        let input = json!({"resourceId":"plan","kind":"plan","source":"codex","logicalPath":"codex/files/plan.md","title":"Shared plan","deleted":false,"files":files});
        let mut accepted = input.clone();
        accepted["projectId"] = json!("a");
        accepted["revision"] = json!(1);
        db::upsert(&db, "resources", "plan", "a", &accepted).unwrap();
        db::upsert(
            &db,
            "bindings",
            "plan",
            "a",
            &json!({"paths":[path],"base":{"source":"codex","revision":0,"files":[]},"guards":[guard]}),
        )
        .unwrap();
        let change = json!({"id":"upload","projectId":"a","baseRevision":0,"resource":input});
        db.execute(
            "INSERT INTO outbox VALUES('upload','a','/v2/sync/push',?,?)",
            params![change.to_string(), EXACT_REVISION_CONFLICT],
        )
        .unwrap();

        db.execute(
            "UPDATE outbox SET error='409: Unknown base revision' WHERE id='upload'",
            [],
        )
        .unwrap();
        assert_eq!(
            materialize(&db, &project, &accepted).unwrap_err(),
            PLAN_REVIEW_PENDING
        );
        reconcile_shared_plan_uploads(&mut db, "a").unwrap();
        assert!(plan_upload_needs_review(&db, "a", "plan").unwrap());
        db.execute(
            "UPDATE outbox SET error=? WHERE id='upload'",
            [EXACT_REVISION_CONFLICT],
        )
        .unwrap();
        reconcile_shared_plan_uploads(&mut db, "a").unwrap();
        materialize(&db, &project, &accepted).unwrap();

        assert_eq!(indexer::binding(&db, "plan").unwrap()["base"], accepted);
        assert!(!plan_upload_needs_review(&db, "a", "plan").unwrap());
        assert_eq!(fs::metadata(path).unwrap().ino(), original_inode);
    }

    #[tokio::test]
    async fn the_presence_heartbeat_continues_past_a_project_error() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("ORKA_TEST_HOME", home.path());
        db::open().unwrap();
        let bodies = ["a", "b", "c"]
            .into_iter()
            .map(|id| json!({"projectId":id}))
            .collect();
        let seen = std::sync::Mutex::new(Vec::new());
        Presence::send(bodies, async |body| {
            let id = body["projectId"].as_str().unwrap().to_string();
            seen.lock().unwrap().push(id.clone());
            if id == "a" {
                return Err("403: project_deleted: Project is deleted".into());
            }
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(*seen.lock().unwrap(), ["a", "b", "c"]);
    }

    #[test]
    fn the_presence_heartbeat_runs_beside_syncs_and_holds_no_lock_while_it_posts() {
        let _guard = crate::tests::SERIAL
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(verify_presence_locks());
    }

    async fn verify_presence_locks() {
        use crate::test_http::{read_request, respond};

        let home = tempfile::tempdir().unwrap();
        std::env::set_var("ORKA_TEST_HOME", home.path());
        crate::test_support::install_memory_keychain();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let owner = uuid::Uuid::new_v4().to_string();
        db::set(&db::open().unwrap(), "config", &json!({"apiUrl":origin})).unwrap();
        crate::auth::test_session(
            &json!({"user":{"id":owner},"access_token":"fixture","refresh_token":"fixture"}),
        )
        .unwrap();
        db::upsert(
            &db::open().unwrap(),
            "projects",
            "a",
            "",
            &json!({"id":"a"}),
        )
        .unwrap();
        // A project's sync holds the workspace shared and its project.
        let sync = crate::projects::try_lock_scope(Some("a")).unwrap().unwrap();
        let service = async {
            let (socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .expect("No presence during a project's sync")
                .unwrap();
            drop(sync);
            let mut socket = tokio::io::BufReader::new(socket);
            let (route, body) = read_request(&mut socket).await;
            assert_eq!(route, "POST /v2/presence");
            assert_eq!(body["projectId"], "a");
            // While the service answers, an account-wide sync or an account
            // change can start.
            assert!(crate::projects::try_lock_scope(None).unwrap().is_some());
            respond(socket, 200, &json!({})).await;
        };
        let (beat, ()) = tokio::join!(heartbeat(), service);
        beat.unwrap();
    }

    #[tokio::test]
    async fn project_and_retry_prepare_session_redaction_without_rebuilding_other_projects() {
        for retry_only in [false, true] {
            let home = tempfile::tempdir().unwrap();
            std::env::set_var("ORKA_TEST_HOME", home.path());
            let mut db = db::open().unwrap();
            let owner = uuid::Uuid::new_v4().to_string();
            db::set(&db, "user", &json!(owner)).unwrap();
            db::set(&db, "sessionOutboxRedacted", &json!(true)).unwrap();
            let secret = "sk-abcdefghijklmnopqrstuvwx";
            let bytes = native::encode(&[
                json!({"type":"user","message":{"role":"user","content":format!("Use {secret}")}}),
            ]);
            let hash = db::blob(&bytes).unwrap();
            let mut requests = Vec::new();
            for project in ["a", "b"] {
                db::upsert(&db, "projects", project, "", &json!({"id":project})).unwrap();
                let input = json!({"id":format!("old-{project}"),"projectId":project,"resource":{"resourceId":format!("session-{project}"),"kind":"session","source":"claude","title":format!("Use {secret}"),"files":[{"path":"session.jsonl","hash":hash,"size":bytes.len()}]}});
                indexer::queue(&db, project, "/v2/sync/push", &input).unwrap();
                requests.push(input);
            }
            db.execute("UPDATE outbox SET error='422: Session upload blocked'", [])
                .unwrap();
            let project = json!({"id":"a"});
            let mut pass = SyncPass::new(&mut db, &owner, retry_only.then_some("a"));
            let prepared = if retry_only {
                pass.prepare().await
            } else {
                pass.prepare_project(&project)
            };
            assert!(prepared.unwrap().is_continue());
            assert_eq!(db::get(pass.db, OUTBOX_REDACTION_KEY).unwrap(), Value::Null);
            assert_eq!(db::get(pass.db, &project_redaction_key("a")).unwrap(), true);
            let replacement = db::get(pass.db, &outbox_redaction_key("old-a")).unwrap();
            assert!(!replacement["value"]["resource"]["title"]
                .as_str()
                .unwrap()
                .contains(secret));
            assert_eq!(
                db::get(pass.db, &outbox_redaction_key("old-b")).unwrap(),
                Value::Null
            );
            let a = ProjectOutbox::open(pass.db, "a").unwrap();
            assert_eq!(a.queued(pass.db).unwrap()[0]["value"], requests[0]);
            assert!(ProjectOutbox::open(pass.db, "b")
                .unwrap()
                .queued(pass.db)
                .unwrap()
                .is_empty());

            let fresh = json!({"id":"fresh-a","projectId":"a","resource":{"resourceId":"new-a","kind":"session","source":"claude","title":"Safe new request","files":[]}});
            indexer::queue(pass.db, "a", "/v2/sync/push", &fresh).unwrap();
            rebuild_unredacted_outbox(pass.db).unwrap();
            assert_eq!(db::get(pass.db, OUTBOX_REDACTION_KEY).unwrap(), true);
            assert!(db::get(pass.db, &outbox_redaction_key("old-b"))
                .unwrap()
                .is_object());
            assert_eq!(
                db::get(pass.db, &outbox_redaction_key("fresh-a")).unwrap(),
                Value::Null
            );
            assert_eq!(
                db::rows(pass.db, "SELECT value FROM outbox ORDER BY rowid", &[]).unwrap(),
                vec![requests[0].clone(), requests[1].clone(), fresh]
            );
        }
    }

    #[test]
    fn a_saved_session_settles_only_a_signed_out_failure() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("ORKA_TEST_HOME", home.path());
        let db = db::open().unwrap();
        let offline = json!({"online":false,"lastSync":"2026-11-18T00:00:00Z","error":"Cloud unavailable; local work stays queued","reason":"offline","updatedAt":"2026-11-18T01:00:00Z"});
        db::set(&db, "sync", &offline).unwrap();
        settle_sign_in(&db).unwrap();
        assert_eq!(db::get(&db, "sync").unwrap(), offline);

        let signed_out = json!({"online":false,"lastSync":"2026-11-18T00:00:00Z","error":"401: Sign in required","reason":"signedOut","updatedAt":"2026-11-18T01:00:00Z"});
        db::set(&db, "sync", &signed_out).unwrap();
        settle_sign_in(&db).unwrap();
        assert_eq!(
            db::get(&db, "sync").unwrap(),
            json!({"online":true,"lastSync":"2026-11-18T00:00:00Z","updatedAt":"2026-11-18T01:00:00Z"})
        );
    }

    #[test]
    fn blob_failures_distinguish_transport_authentication_and_service_errors() {
        for (error, expected) in [
            ("Blob upload failed; retry retained", "offline"),
            ("Blob download failed", "offline"),
            ("401: Blob download rejected", "signedOut"),
            ("503: Blob upload rejected", "service"),
        ] {
            assert_eq!(
                failed_status(&Value::Null, error)["reason"],
                expected,
                "{error}"
            );
        }
        assert!(!service_error("Downloaded blob failed verification"));
    }

    #[tokio::test]
    async fn removing_an_inactive_project_does_not_record_a_cloud_sync() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("ORKA_TEST_HOME", home.path());
        let db = db::open().unwrap();
        db::set(&db, "user", &json!(uuid::Uuid::new_v4().to_string())).unwrap();
        let project = uuid::Uuid::new_v4().to_string();
        db::upsert(
            &db,
            "projects",
            &project,
            "",
            &json!({"id":project,"name":"Offline archive","role":"owner","archivedAt":"2026-11-19T00:00:00Z"}),
        )
        .unwrap();
        let previous = json!({"online":false,"error":"503: Service unavailable","lastSync":"2026-11-18T00:00:00Z","updatedAt":"2026-11-18T01:00:00Z"});
        let outage = json!({"notBefore":SyncQueue::now()+60_000,"attempts":3});
        db::set(&db, "sync", &previous).unwrap();
        db::set(&db, "syncOutage", &outage).unwrap();

        crate::projects::project_command("remove".into(), json!({"projectId":project}))
            .await
            .unwrap();
        assert_eq!(db::get(&db, "sync").unwrap(), previous);
        assert_eq!(
            SyncQueue::next(&db, SyncQueue::now())
                .unwrap()
                .unwrap()
                .project,
            project
        );
        let mut queue = SyncQueue::new(SyncQueue::now());
        assert!(queue
            .run_next(&Interval::from_config(&json!({})), run_job)
            .await
            .unwrap());
        assert_eq!(db::get(&db, "sync").unwrap(), previous);
        assert_eq!(db::get(&db, "syncOutage").unwrap(), outage);
        assert!(SyncQueue::states(&db, SyncQueue::now())
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty());
        assert!(db::get(&db, &format!("syncCancelledAt:{project}"))
            .unwrap()
            .is_null());
    }

    #[tokio::test]
    async fn a_cancelled_job_does_not_retry_a_late_job_error() {
        for requested_again in [false, true] {
            let home = tempfile::tempdir().unwrap();
            std::env::set_var("ORKA_TEST_HOME", home.path());
            let db = db::open().unwrap();
            let previous = json!({"online":true,"lastSync":"2026-11-19T00:00:00Z"});
            db::set(&db, "sync", &previous).unwrap();
            let project = uuid::Uuid::new_v4().to_string();
            SyncQueue::request(&db, &project, Priority::User, "sync now").unwrap();
            let app = db::open().unwrap();
            let mut queue = SyncQueue::new(SyncQueue::now());
            assert!(queue
                .run_next(&Interval::from_config(&json!({})), async |db, job| {
                    SyncQueue::cancel(&app, &project)?;
                    if requested_again {
                        SyncQueue::request(&app, &project, Priority::Local, "new change")?;
                    }
                    run_job(db, job).await
                })
                .await
                .unwrap());
            assert_eq!(db::get(&db, "sync").unwrap(), previous);
            let pending = SyncQueue::next(&db, SyncQueue::now()).unwrap();
            assert_eq!(pending.is_some(), requested_again);
            if let Some(job) = pending {
                assert_eq!(job.project, project);
            }
        }
    }

    #[tokio::test]
    async fn another_profile_waits_for_the_shared_sync_slot() {
        let base = tempfile::tempdir().unwrap();
        let first = SyncSlot::acquire(base.path()).await.unwrap();
        let mut second = std::pin::pin!(SyncSlot::acquire(base.path()));
        tokio::select! {
            biased;
            _ = &mut second => panic!("second profile entered an occupied slot"),
            _ = std::future::ready(()) => {}
        }
        drop(first);
        tokio::time::timeout(Duration::from_secs(2), second)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn a_headless_pass_waits_for_the_sync_slot_only_as_long_as_it_may() {
        let base = tempfile::tempdir().unwrap();
        let held = SyncSlot::acquire(base.path()).await.unwrap();
        let started = Instant::now();
        let mut left = Duration::from_millis(600);
        let busy = SyncSlot::acquire_within(base.path(), Some(&mut left))
            .await
            .err();
        assert_eq!(busy.as_deref(), Some(SYNC_BUSY));
        assert_eq!(left, Duration::ZERO);
        assert!(started.elapsed() >= Duration::from_millis(600));
        assert!(started.elapsed() < Duration::from_secs(5));

        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(held);
        });
        let started = Instant::now();
        let mut left = Duration::from_secs(5);
        SyncSlot::acquire_within(base.path(), Some(&mut left))
            .await
            .unwrap();
        assert!(started.elapsed() >= Duration::from_millis(250));
        assert!(
            left <= Duration::from_secs(5) - Duration::from_millis(250),
            "{left:?}"
        );
        release.join().unwrap();
    }

    #[tokio::test]
    async fn project_jobs_prepare_new_session_copies_without_preparing_other_projects() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("ORKA_TEST_HOME", home.path());
        std::env::set_var("CODEX_HOME", home.path().join(".codex"));
        std::env::set_var("CLAUDE_CONFIG_DIR", home.path().join(".claude"));
        let root = home.path().join("project");
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let mut db = db::open().unwrap();
        let owner = uuid::Uuid::new_v4().to_string();
        db::set(&db, "user", &json!(owner)).unwrap();
        let project = json!({"id":uuid::Uuid::new_v4().to_string(),"name":"Project","path":root});
        let project_id = project["id"].as_str().unwrap();
        db::upsert(&db, "projects", project_id, "", &project).unwrap();

        let native_id = uuid::Uuid::new_v4().to_string();
        let resource = uuid::Uuid::new_v4().to_string();
        let directory = native::claude_home().unwrap().join("projects/test");
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join(format!("{native_id}.jsonl"));
        let bytes = native::encode(&[
            json!({"type":"user","cwd":root,"sessionId":native_id,"version":"2.1.286","message":{"role":"user","content":"A teammate session continued here"}}),
        ]);
        fs::write(&path, &bytes).unwrap();
        let base = json!({"resourceId":resource,"projectId":project_id,"owner":uuid::Uuid::new_v4().to_string(),"revision":1,"kind":"session","source":"claude","logicalPath":format!("claude/{native_id}"),"title":"Peer session","deleted":false,"files":[{"path":"session.jsonl","hash":db::blob(&bytes).unwrap(),"size":bytes.len(),"executable":false}]});
        let binding = json!({"nativeId":native_id,"paths":[path],"lastSeenHash":"before-the-local-edit","base":base});
        db::upsert(&db, "bindings", &resource, project_id, &binding).unwrap();

        let other_project = uuid::Uuid::new_v4().to_string();
        let other_resource = uuid::Uuid::new_v4().to_string();
        db::upsert(
            &db,
            "projects",
            &other_project,
            "",
            &json!({"id":other_project}),
        )
        .unwrap();
        let other = json!({"needsCopy":true,"base":{"resourceId":other_resource,"projectId":other_project,"revision":0}});
        db::upsert(&db, "bindings", &other_resource, &other_project, &other).unwrap();

        let mut pass = SyncPass::new(&mut db, &owner, None);
        assert_eq!(
            pass.sync_project(&project).await.unwrap_err(),
            "Configure the service"
        );
        let copy = indexer::binding(pass.db, &resource).unwrap();
        assert_eq!(copy["needsCopy"], true);
        assert!(copy["copyRequest"].is_string());
        let queued = db::rows(
            pass.db,
            "SELECT json_object('project',project,'path',path,'value',json(value)) FROM outbox",
            &[],
        )
        .unwrap();
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0]["project"], project_id);
        assert_eq!(queued[0]["path"], "/v2/sessions/copy");
        assert_eq!(queued[0]["value"]["id"], copy["copyRequest"]);
        assert_eq!(queued[0]["value"]["expectedRevision"], 1);
        assert!(indexer::binding(pass.db, &other_resource).unwrap()["copyRequest"].is_null());

        // The job runs again, in a pass of its own.
        let mut pass = SyncPass::new(&mut db, &owner, None);
        assert_eq!(
            pass.sync_project(&project).await.unwrap_err(),
            "Configure the service"
        );
        assert_eq!(
            indexer::binding(pass.db, &resource).unwrap()["copyRequest"],
            copy["copyRequest"]
        );
        assert_eq!(
            db::rows(pass.db, "SELECT value FROM outbox", &[])
                .unwrap()
                .len(),
            1
        );
    }

    fn queued(sequence: i64, resource: &str) -> Value {
        json!({"sequence":sequence,"id":format!("request-{sequence}"),"project":"project","path":"/v2/sync/push","value":{"resource":{"resourceId":resource,"kind":"memory"}}})
    }

    #[test]
    fn only_selected_pi_shares_defer_when_the_server_needs_an_upgrade() {
        let mut pi = queued(1, "session");
        pi["path"] = json!(crate::selective_sharing::QUEUE_PATH);
        pi["value"]["resource"]["source"] = json!("pi");
        let upgrade = crate::agent_sessions::service_upgrade("pi").unwrap();
        let upgrade = upgrade.as_str();
        let legacy_upgrade = upgrade.replacen("Thencee", "Orka", 1);
        assert!(defer_upload(&pi, upgrade));
        assert!(defer_upload(&pi, &legacy_upgrade));
        pi["value"]["resource"]["source"] = json!("opencode");
        assert!(!defer_upload(&pi, upgrade));
        assert!(!defer_upload(&pi, &legacy_upgrade));
        let opencode = crate::agent_sessions::service_upgrade("opencode").unwrap();
        assert!(defer_upload(&pi, &opencode));
        // A compact snapshot waits on the same message.
        pi["value"]["resource"]["sessionFormat"] = json!("orka-transcript-v1");
        assert!(defer_upload(&pi, &opencode));
        pi["value"]["resource"]["source"] = json!("antigravity");
        assert!(!defer_upload(&pi, &opencode));
        let antigravity = crate::agent_sessions::service_upgrade("antigravity").unwrap();
        assert!(defer_upload(&pi, &antigravity));
        pi["value"]["resource"]["source"] = json!("pi");
        assert!(!defer_upload(&pi, "Service unreachable"));
        pi["path"] = json!("/v2/sync/push");
        assert!(!defer_upload(&pi, upgrade));
        pi["path"] = json!(crate::selective_sharing::QUEUE_PATH);
        pi["value"]["resource"]["source"] = json!("codex");
        assert!(!defer_upload(&pi, upgrade));
    }

    #[test]
    fn only_known_memory_consolidation_failures_are_deferred() {
        let compatible = json!({"error":"Memory consolidation pending: jev_uncertain","code":"owner_decision_pending"});
        assert_eq!(
            SyncError::message(503, &compatible, "Service unavailable"),
            crate::selective_sharing::OWNER_DECISION_PENDING
        );
        let memory = queued(1, "memory");
        for path in [
            "/v2/sync/push",
            crate::context_sharing::QUEUE_PATH,
            crate::selective_sharing::QUEUE_PATH,
        ] {
            let mut shared = memory.clone();
            shared["path"] = json!(path);
            assert!(
                consolidation_pending(
                    &shared,
                    "503: Memory consolidation pending: jev_missing_key"
                ),
                "{path}"
            );
        }
        for reason in [
            "owner_decision_pending",
            "jev_uncertain",
            "jev_http_503",
            "jev_network",
            "invalid_answers",
        ] {
            assert!(consolidation_pending(
                &memory,
                &format!("503: Memory consolidation pending: {reason}")
            ));
        }
        for error in [
            "503: Service unavailable",
            "503: Blob upload rejected",
            "401: Sign in required",
            "429: Rate limited",
            "Cloud unavailable; local work stays queued",
            "503: Memory consolidation pending: unknown_reason",
            "503: Memory consolidation pending: jev_http_invalid",
        ] {
            assert!(!consolidation_pending(&memory, error), "{error}");
        }
        let mut other = memory.clone();
        other["value"]["resource"]["kind"] = json!("skill");
        assert!(!consolidation_pending(
            &other,
            "503: Memory consolidation pending: jev_uncertain"
        ));
        other = memory;
        other["path"] = json!("/v2/sessions/resolve");
        assert!(!consolidation_pending(
            &other,
            "503: Memory consolidation pending: jev_uncertain"
        ));
    }

    #[test]
    fn capped_batches_rotate_past_pending_rows_and_missing_cursor_rows() {
        let mut queue: Vec<_> = (1..=101)
            .map(|sequence| queued(sequence, &format!("memory-{sequence}")))
            .collect();
        fn select(queue: &[Value], cursor: i64) -> Vec<&Value> {
            select_uploads(queue, cursor, &HashSet::new(), UPLOAD_BATCH)
        }
        let first = select(&queue, 0);
        assert_eq!(first.len(), 100);
        let cursor = first.last().unwrap()["sequence"].as_i64().unwrap();
        assert_eq!(cursor, 100);
        assert_eq!(select(&queue, cursor)[0]["sequence"], 101);
        queue.retain(|q| q["sequence"] != cursor);
        let next = select(&queue, cursor);
        assert_eq!(next.len(), 100);
        assert_eq!(next[0]["sequence"], 101);
        assert_eq!(next[1]["sequence"], 1);
        assert_eq!(select(&queue, 1000)[0]["sequence"], 1);
    }

    /// A drain leaves out the uploads its pass tried before it fills the
    /// batch, and a tried upload still claims its item.
    #[test]
    fn batches_leave_out_tried_uploads_before_they_are_capped() {
        let mut queue: Vec<_> = (1..=150)
            .map(|sequence| queued(sequence, &format!("memory-{sequence}")))
            .collect();
        queue.push(queued(151, "memory-1"));
        let tried: HashSet<_> = queue[..100].iter().map(|q| q["id"].clone()).collect();
        let rest = select_uploads(&queue, 100, &tried, 100);
        assert_eq!(rest.len(), 50);
        assert!(rest
            .iter()
            .all(|q| (101..=150).contains(&q["sequence"].as_i64().unwrap())));
        assert_eq!(select_uploads(&queue, 100, &tried, 20).len(), 20);
    }

    fn outbox_db(projects: &[&str]) -> (tempfile::TempDir, rusqlite::Connection) {
        let root = tempfile::tempdir().unwrap();
        let db = db::open_at(root.path()).unwrap();
        for id in projects {
            db.execute(
                "INSERT INTO projects VALUES(?,?)",
                params![id, json!({"id": id}).to_string()],
            )
            .unwrap();
        }
        (root, db)
    }

    #[test]
    fn cached_incoming_skill_is_applied_while_automatic_uploads_are_paused() {
        let (home, db) = outbox_db(&["a"]);
        std::env::set_var("ORKA_TEST_HOME", home.path());
        let root = home.path().canonicalize().unwrap();
        let project =
            json!({"id":"a","governed":true,"sharing":{"memory":false,"skill":false},"path":root});
        db::upsert(&db, "projects", "a", "", &project).unwrap();
        enqueue(&db, "a", "local-memory");
        let bytes = b"# Shared skill\n";
        let resource = json!({
            "resourceId":"shared-skill","projectId":"a","kind":"skill","source":"shared",
            "logicalPath":"example","revision":1,"deleted":false,"access":{"mode":"read"},
            "files":[{"path":"SKILL.md","hash":db::blob(bytes).unwrap(),"size":bytes.len(),"executable":false}]
        });
        db::upsert(&db, "resources", "shared-skill", "a", &resource).unwrap();

        let outbox = ProjectOutbox::open(&db, "a").unwrap();
        assert!(outbox.eligible(&db, &project).unwrap().is_empty());
        assert_eq!(outbox.queued(&db).unwrap().len(), 1);
        assert!(!PullApplyState::load(&db, &project)
            .unwrap()
            .is_current(&project, &resource));

        materialize(&db, &project, &resource).unwrap();
        for folder in [".agents", ".claude"] {
            assert_eq!(
                fs::read(root.join(folder).join("skills/example/SKILL.md")).unwrap(),
                bytes
            );
        }
        assert_eq!(
            indexer::binding(&db, "shared-skill").unwrap()["base"],
            resource
        );
        assert_eq!(outbox.queued(&db).unwrap().len(), 1);
    }

    #[test]
    fn automatic_ungoverned_skill_updates_hold_new_scripts_and_keep_the_previous_copy() {
        let (home, db) = outbox_db(&["a"]);
        std::env::set_var("ORKA_TEST_HOME", home.path());
        let root = home.path().canonicalize().unwrap();
        let service = "https://api.example.test";
        let owner = uuid::Uuid::new_v4().to_string();
        let project_id = uuid::Uuid::new_v4().to_string();
        let project = json!({"id":project_id,"governed":false,"path":root});
        let id = uuid::Uuid::new_v4().to_string();
        db::set(&db, "user", &json!(owner)).unwrap();
        db::set(&db, "config", &json!({"apiUrl":service})).unwrap();
        let bytes = b"# Previously installed skill\n";
        let mut resource = json!({
            "resourceId":id,"projectId":project_id,"kind":"skill","source":"shared",
            "logicalPath":"example","revision":1,"deleted":false,"access":{"mode":"read"},
            "files":[{"path":"SKILL.md","hash":db::blob(bytes).unwrap(),"size":bytes.len(),"executable":false}]
        });
        materialize(&db, &project, &resource).unwrap();
        resource["revision"] = json!(2);
        let updated = b"# Updated skill\n";
        let script = b"#!/bin/sh\necho test\n";
        resource["files"] = json!([
            {"path":"SKILL.md","hash":db::blob(updated).unwrap(),"size":updated.len(),"executable":false},
            {"path":"scripts/check.sh","hash":db::blob(script).unwrap(),"size":script.len(),"executable":true}
        ]);
        materialize(&db, &project, &resource).unwrap();
        for folder in [".agents", ".claude"] {
            let skill = root.join(folder).join("skills/example");
            assert_eq!(fs::read(skill.join("SKILL.md")).unwrap(), bytes);
            assert!(!skill.join("scripts/check.sh").exists());
        }
        assert_eq!(indexer::binding(&db, &id).unwrap()["base"]["revision"], 1);
        let approvals = |resource| {
            orka_sync::skill_scripts::marker(
                &root,
                [service, &owner, &project_id, &id],
                &orka_sync::skill_scripts::fingerprint(
                    &orka_sync::skill_scripts::resource_manifest(resource),
                ),
                "approved",
            )
        };
        let marker = approvals(&resource);
        fs::create_dir_all(marker.parent().unwrap()).unwrap();
        fs::write(&marker, b"yes").unwrap();
        materialize(&db, &project, &resource).unwrap();
        for folder in [".agents", ".claude"] {
            let skill = root.join(folder).join("skills/example");
            assert_eq!(fs::read(skill.join("SKILL.md")).unwrap(), updated);
            assert_eq!(fs::read(skill.join("scripts/check.sh")).unwrap(), script);
        }
        assert_eq!(indexer::binding(&db, &id).unwrap()["base"]["revision"], 2);
    }

    #[test]
    fn preparing_session_copies_preserves_the_marker_while_automatic_sharing_is_paused() {
        let (home, mut db) = outbox_db(&["a"]);
        std::env::set_var("ORKA_TEST_HOME", home.path());
        let mut project = json!({"id":"a","sharing":{"session":false}});
        db::upsert(&db, "projects", "a", "", &project).unwrap();
        let binding = json!({"needsCopy":true,"base":{
            "resourceId":"session","projectId":"a","kind":"session","source":"claude",
            "revision":1,"deleted":false,"files":[{"path":"session.jsonl"}]
        }});
        db::upsert(&db, "bindings", "session", "a", &binding).unwrap();

        for scope in [None, Some("a")] {
            let mut pass = SyncPass::new(&mut db, "owner", scope);
            pass.prepare_copies(scope).unwrap();
            assert_eq!(indexer::binding(pass.db, "session").unwrap(), binding);
            assert!(db::rows(pass.db, "SELECT value FROM outbox", &[])
                .unwrap()
                .is_empty());
        }
        project["sharing"]["session"] = json!(true);
        db::upsert(&db, "projects", "a", "", &project).unwrap();
        let mut pass = SyncPass::new(&mut db, "owner", Some("a"));
        pass.prepare_copies(Some("a")).unwrap();
        assert!(indexer::binding(pass.db, "session").unwrap()["copyRequest"].is_string());
        assert_eq!(
            db::rows(pass.db, "SELECT value FROM outbox", &[])
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn skill_decision_resumes_the_same_request_after_access_or_source_recovery() {
        let (dir, db) = outbox_db(&["a"]);
        let mut project =
            json!({"id":"a","governed":true,"sharing":{"skill":true},"path":dir.path()});
        db::upsert(&db, "projects", "a", "", &project).unwrap();
        let mut skill = json!({"resourceId":"s","projectId":"a","kind":"skill","access":{"mode":"publish"},"revision":2,"deleted":false});
        db::upsert(&db, "resources", "s", "a", &skill).unwrap();
        let frozen = json!({"id":"req","resource":{"resourceId":"s","kind":"skill"},"baseRevision":2,"automaticSkillMerge":true,"skillImport":"d"});
        indexer::queue(&db, "a", crate::global_skills::IMPORT_PATH, &frozen).unwrap();
        let outbox = ProjectOutbox::open(&db, "a").unwrap();
        for paused in ["role", "folder"] {
            if paused == "role" {
                skill["access"]["mode"] = json!("suggest");
                db::upsert(&db, "resources", "s", "a", &skill).unwrap();
            } else {
                project["path"] = Value::Null;
                db::upsert(&db, "projects", "a", "", &project).unwrap();
            }
            let queued = outbox.queued(&db).unwrap().remove(0);
            let error = crate::context_sharing::check_upload_eligibility(&db, &queued).unwrap_err();
            assert!(defer_upload(&queued, &error));
            assert!(!record_upload_failure(&db, &queued, &error).unwrap());
            skill["access"]["mode"] = json!("publish");
            // The formerly lost response can still be fetched by retrying its
            // frozen ID even after the shared feed has already advanced.
            skill["revision"] = json!(3);
            db::upsert(&db, "resources", "s", "a", &skill).unwrap();
            project["path"] = json!(dir.path());
            db::upsert(&db, "projects", "a", "", &project).unwrap();
            let retry = outbox.eligible(&db, &project).unwrap().remove(0);
            assert_eq!(retry["value"], frozen);
            crate::context_sharing::check_upload_eligibility(&db, &retry).unwrap();
        }
        let retry = outbox.eligible(&db, &project).unwrap().remove(0);
        record_upload_failure(&db, &retry, "403: Receipt access denied").unwrap();
        assert!(outbox.eligible(&db, &project).unwrap().is_empty());
    }

    fn automatic_change(id: &str, hash: &str) -> Value {
        json!({
            "id":id,"projectId":"a","deviceId":"device","baseRevision":1,
            "resource":{"resourceId":"session","sourceId":"source","kind":"session",
                "source":"codex","logicalPath":"codex/sessions/local","deleted":false,
                "files":[{"hash":hash}]
            }
        })
    }

    #[test]
    fn automatic_sessions_coalesce_only_before_the_first_attempt() {
        let (root, db) = outbox_db(&["a"]);
        let first = automatic_change("first", "snapshot-1");
        queue_automatic_session(&db, "a", &first, None).unwrap();
        let sequence =
            ProjectOutbox::open(&db, "a").unwrap().queued(&db).unwrap()[0]["sequence"].clone();
        drop(db);

        let db = db::open_at(root.path()).unwrap();
        let latest = automatic_change("latest", "snapshot-2");
        assert_eq!(
            replaceable_automatic_session(&db, "a", "session", 1).unwrap(),
            Some("first".into())
        );
        queue_automatic_session(&db, "a", &latest, Some("first")).unwrap();
        assert!(db::get(&db, &unsent_session_key("first"))
            .unwrap()
            .is_null());
        let rows = ProjectOutbox::open(&db, "a").unwrap().queued(&db).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["sequence"], sequence);
        assert_eq!(rows[0]["value"], latest);

        release_automatic_session(&db, "latest").unwrap();
        drop(db);
        let db = db::open_at(root.path()).unwrap();
        assert!(replaceable_automatic_session(&db, "a", "session", 1)
            .unwrap()
            .is_none());
        assert!(queue_automatic_session(
            &db,
            "a",
            &automatic_change("after-send", "snapshot-3"),
            Some("latest")
        )
        .is_err());
        let rows = ProjectOutbox::open(&db, "a").unwrap().queued(&db).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["value"], latest);
        assert!(rows[0]["error"].is_null());
    }

    #[test]
    fn older_or_uncertain_session_requests_always_block_coalescing() {
        let (_root, db) = outbox_db(&["a"]);
        let first = automatic_change("first", "snapshot-1");
        let path = "/v2/sync/push";
        indexer::queue(&db, "a", path, &first).unwrap();
        assert!(replaceable_automatic_session(&db, "a", "session", 1)
            .unwrap()
            .is_none());
        db.execute("DELETE FROM outbox WHERE id='first'", [])
            .unwrap();

        queue_automatic_session(&db, "a", &first, None).unwrap();
        assert!(replaceable_automatic_session(&db, "a", "session", 2)
            .unwrap()
            .is_none());
        let mut another_source = automatic_change("other-source", "snapshot-2");
        another_source["resource"]["sourceId"] = json!("other");
        assert!(queue_automatic_session(&db, "a", &another_source, Some("first")).is_err());

        let mut selected = automatic_change("selected", "approved");
        selected["resource"]["kind"] = json!("plan");
        indexer::queue(&db, "a", path, &selected).unwrap();
        assert!(replaceable_automatic_session(&db, "a", "session", 1)
            .unwrap()
            .is_none());
        db.execute("DELETE FROM outbox WHERE id='selected'", [])
            .unwrap();

        db::upsert(&db, "conflicts", "c", "a", &json!({"resourceId":"session"})).unwrap();
        assert!(replaceable_automatic_session(&db, "a", "session", 1)
            .unwrap()
            .is_none());
        db.execute("DELETE FROM conflicts WHERE id='c'", [])
            .unwrap();

        db.execute("UPDATE outbox SET value=json_set(value,'$.resource.title','different') WHERE id='first'", []).unwrap();
        assert!(replaceable_automatic_session(&db, "a", "session", 1)
            .unwrap()
            .is_none());
        assert_eq!(
            ProjectOutbox::open(&db, "a")
                .unwrap()
                .queued(&db)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn remote_preview_reads_verified_bytes_without_creating_a_blob() {
        let _guard = crate::tests::SERIAL
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(verify_remote_preview_storage());
    }

    async fn verify_remote_preview_storage() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let home = tempfile::tempdir().unwrap();
        std::env::set_var("ORKA_TEST_HOME", home.path());
        crate::test_support::install_memory_keychain();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let owner = uuid::Uuid::new_v4().to_string();
        db::set(&db::open().unwrap(), "config", &json!({"apiUrl":origin})).unwrap();
        crate::auth::test_session(
            &json!({"user":{"id":owner},"access_token":"fixture","refresh_token":"fixture"}),
        )
        .unwrap();
        let bytes = b"fixture snapshot";
        let hash = db::digest(bytes);
        let manifest = json!({"hash":hash,"size":bytes.len()});
        let expected_path = format!("GET /v2/blobs/fixture-project/{hash} HTTP/1.1\r\n");
        let server = tokio::spawn(async move {
            for body in [
                bytes.as_slice(),
                b"corrupt snapshot".as_slice(),
                b"short".as_slice(),
            ] {
                let (socket, _) = listener.accept().await.unwrap();
                let mut socket = BufReader::new(socket);
                let mut line = String::new();
                socket.read_line(&mut line).await.unwrap();
                assert_eq!(line, expected_path);
                loop {
                    line.clear();
                    assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                }
                socket
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            bytes.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                socket.write_all(body).await.unwrap();
            }
        });
        let cache = db::CacheScope::current().unwrap();
        let reader = cache.blob_reader();
        let result = read_preview_blob(
            &owner,
            &origin,
            "fixture-project",
            &manifest,
            &reader,
            |bytes| Ok(bytes.to_vec()),
        )
        .await
        .unwrap();
        assert_eq!(result, bytes);
        assert!(reader(&hash).is_err());
        let error = read_preview_blob::<()>(
            &owner,
            &origin,
            "fixture-project",
            &manifest,
            &reader,
            |_| panic!("invalid bytes reached the preview"),
        )
        .await
        .unwrap_err();
        assert_eq!(error, "Downloaded blob failed verification");
        let interrupted = read_preview_blob::<()>(
            &owner,
            &origin,
            "fixture-project",
            &manifest,
            &reader,
            |_| panic!("incomplete bytes reached the preview"),
        )
        .await
        .unwrap_err();
        assert_eq!(interrupted, "Blob download failed");
        assert!(reader(&hash).is_err());
        server.await.unwrap();
    }

    fn enqueue(db: &rusqlite::Connection, project: &str, resource: &str) -> i64 {
        let value = json!({"resource":{"resourceId":resource,"kind":"memory"}});
        db.execute(
            "INSERT INTO outbox VALUES(?,?,'/v2/sync/push',?,NULL)",
            params![
                format!("{project}-{resource}-{}", db.last_insert_rowid() + 1),
                project,
                value.to_string()
            ],
        )
        .unwrap();
        db.last_insert_rowid()
    }

    fn batch(db: &rusqlite::Connection, project: &str) -> Vec<i64> {
        let outbox = ProjectOutbox::open(db, project).unwrap();
        let queued = outbox.queued(db).unwrap();
        outbox
            .batch(&queued, &HashSet::new())
            .iter()
            .map(|q| q["sequence"].as_i64().unwrap())
            .collect()
    }

    #[test]
    fn project_upload_cursors_start_from_the_old_global_cursor() {
        let (_root, db) = outbox_db(&["a", "b"]);
        db::set(&db, "syncUploadCursor", &json!(7)).unwrap();
        db::set(&db, "syncUploadCursor:b", &json!(3)).unwrap();
        assert_eq!(ProjectOutbox::open(&db, "a").unwrap().cursor, 7);
        assert!(db::get(&db, "syncUploadCursor").unwrap().is_null());
        assert_eq!(db::get(&db, "syncUploadCursor:b").unwrap(), 3);
        db::set(&db, "syncUploadCursor:a", &json!(9)).unwrap();
        assert_eq!(ProjectOutbox::open(&db, "a").unwrap().cursor, 9);
        assert_eq!(ProjectOutbox::open(&db, "c").unwrap().cursor, 0);
    }

    #[test]
    fn project_batches_reconcile_fenced_terminal_rows_without_overtaking_them() {
        let (_root, db) = outbox_db(&["a", "b"]);
        let fenced = enqueue(&db, "a", "session");
        let later = enqueue(&db, "a", "session");
        let other = enqueue(&db, "a", "independent");
        let terminal = enqueue(&db, "a", "terminal");
        let peer = enqueue(&db, "b", "peer-session");
        for sequence in [fenced, later, peer] {
            db.execute(
                "UPDATE outbox SET value=json_set(value,'$.resource.kind','session') WHERE rowid=?",
                [sequence],
            )
            .unwrap();
        }
        for sequence in [fenced, terminal, peer] {
            db.execute(
                "UPDATE outbox SET error='422: Session upload blocked' WHERE rowid=?",
                [sequence],
            )
            .unwrap();
        }
        for sequence in [fenced, peer] {
            let id: String = db
                .query_row("SELECT id FROM outbox WHERE rowid=?", [sequence], |row| {
                    row.get(0)
                })
                .unwrap();
            db::set(&db, &outbox_redaction_key(&id), &json!({"drop":true})).unwrap();
        }
        assert_eq!(batch(&db, "a"), vec![fenced, other]);
        assert_eq!(batch(&db, "b"), vec![peer]);
        let mut outbox = ProjectOutbox::open(&db, "a").unwrap();
        outbox.advance(&db, &json!(other)).unwrap();
        assert_eq!(batch(&db, "a"), vec![fenced, other]);
        db.execute("DELETE FROM outbox WHERE rowid=?", [fenced])
            .unwrap();
        assert_eq!(batch(&db, "a"), vec![later, other]);
    }

    #[test]
    fn projects_drain_independently_without_overtaking_a_resource() {
        let (_root, db) = outbox_db(&["a", "b"]);
        let a1 = enqueue(&db, "a", "shared");
        let b1 = enqueue(&db, "b", "note");
        let a2 = enqueue(&db, "a", "independent");
        let a3 = enqueue(&db, "a", "shared");
        let b2 = enqueue(&db, "b", "other");
        assert_eq!(batch(&db, "a"), vec![a1, a2]);
        assert_eq!(batch(&db, "b"), vec![b1, b2]);
        let mut a = ProjectOutbox::open(&db, "a").unwrap();
        a.advance(&db, &json!(a1)).unwrap();
        assert_eq!(batch(&db, "a"), vec![a2, a1]);
        assert_eq!(batch(&db, "b"), vec![b1, b2]);
        db.execute("DELETE FROM outbox WHERE rowid=?", [a1])
            .unwrap();
        assert_eq!(batch(&db, "a"), vec![a2, a3]);
        let mut b = ProjectOutbox::open(&db, "b").unwrap();
        b.advance(&db, &json!(b2)).unwrap();
        assert_eq!(batch(&db, "b"), vec![b1, b2]);
        assert_eq!(batch(&db, "a"), vec![a2, a3]);
    }

    #[test]
    fn only_a_cancelled_project_stops_at_a_stage_boundary() {
        let (_root, db) = outbox_db(&[]);
        let project = uuid::Uuid::new_v4().to_string();
        assert!(boundary(&db, &project).unwrap().is_continue());
        SyncQueue::mark_cancelled(&db, &project).unwrap();
        assert!(boundary(&db, &project).unwrap().is_break());
        assert!(boundary(&db, &uuid::Uuid::new_v4().to_string())
            .unwrap()
            .is_continue());
    }

    #[tokio::test]
    async fn a_cancelled_job_stops_before_its_next_request_and_keeps_the_outbox() {
        let (_root, db) = outbox_db(&[]);
        let project = uuid::Uuid::new_v4().to_string();
        db.execute(
            "INSERT INTO projects VALUES(?,?)",
            params![project, json!({"id": project}).to_string()],
        )
        .unwrap();
        db::set(&db, "user", &json!(uuid::Uuid::new_v4().to_string())).unwrap();
        let mut db = db;
        enqueue(&db, &project, "memory");
        enqueue(&db, &project, "skill");
        SyncQueue::request(&db, &project, Priority::User, "sync now").unwrap();
        let job = SyncQueue::next(&db, i64::MAX - 1).unwrap().unwrap();
        SyncQueue::mark_cancelled(&db, &project).unwrap();
        let outcome = sync_job(&mut db, &job).await;
        assert!(matches!(outcome, Ok(Outcome::Cancelled)), "{outcome:?}");
        assert_eq!(
            db::rows(&db, "SELECT value FROM outbox", &[])
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn rotated_batches_do_not_overtake_a_pending_resource() {
        let mut later = queued(3, "blocked");
        later["path"] = json!("/v2/sessions/resolve");
        later["value"] = json!({"resourceId":"blocked"});
        let queue = vec![queued(1, "blocked"), queued(2, "independent"), later];
        let batch = select_uploads(&queue, 1, &HashSet::new(), UPLOAD_BATCH);
        assert_eq!(
            batch
                .iter()
                .map(|q| q["sequence"].as_i64().unwrap())
                .collect::<Vec<_>>(),
            vec![2, 1]
        );
    }
}

#[cfg(test)]
#[path = "capture_tests.rs"]
mod capture_tests;
