use crate::{
    codex_trust,
    db::{self, Result},
    sync,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) const SESSION_FILES_NOTICE: &str = "automaticSessionFilesNotice";
/// The most changes the service reverts in one request.
const CONNECTION_REVERT_LIMIT: usize = 100;
/// The highest revision the service accepts, JavaScript's largest exact integer.
const LARGEST_REVISION: u64 = 9_007_199_254_740_991;

pub(crate) const OPT_OUT: &str = "analyticsOptOut";
pub(crate) const DEVICE_OPT_OUT: &str = "preAuthAnalyticsOptOut";
const PREFERENCES: &str = "/v2/account/preferences";

/// Keeps the account's analytics choice and a device copy for signed-out events.
/// Counts choices made in Settings, so a pull that started before one never overwrites it.
static CHOICES: AtomicU64 = AtomicU64::new(0);

pub(crate) fn remember_opt_out(db: &rusqlite::Connection, opted_out: bool) -> db::Result<()> {
    CHOICES.fetch_add(1, Ordering::SeqCst);
    mirror_opt_out(db, opted_out)
}

fn mirror_opt_out(db: &rusqlite::Connection, opted_out: bool) -> db::Result<()> {
    db::set(db, OPT_OUT, &json!(opted_out))?;
    db::set(db, DEVICE_OPT_OUT, &json!(opted_out))
}

pub(crate) async fn preference(
    action: &str,
    owner: &str,
    origin: &str,
    input: Option<&Value>,
) -> db::Result<Value> {
    let body = if action == "set-analytics-preference" {
        let opted_out = input
            .and_then(|value| value[OPT_OUT].as_bool())
            .ok_or("Choose whether to share usage analytics.")?;
        Some(json!({ OPT_OUT: opted_out }))
    } else {
        None
    };
    let method = if body.is_some() { "PATCH" } else { "GET" };
    let value = sync::api_at(owner, origin, method, PREFERENCES, body.as_ref()).await?;
    let opted_out = value[OPT_OUT]
        .as_bool()
        .ok_or("Thencee could not read the analytics setting.")?;
    Ok(json!({ OPT_OUT: opted_out }))
}

/// Mirrors the signed-in account's choice. An API without account preferences, or one that cannot be
/// reached, leaves the mirror as it was.
pub(crate) async fn pull_opt_out() {
    let choices = CHOICES.load(Ordering::SeqCst);
    let Ok(db) = db::open() else {
        return;
    };
    let (Ok(Value::String(account)), Ok(config)) = (db::get(&db, "user"), db::get(&db, "config"))
    else {
        return;
    };
    let Some(origin) = config["apiUrl"].as_str().map(str::to_owned) else {
        return;
    };
    drop(db);
    let Ok(value) = preference("analytics-preference", &account, &origin, None).await else {
        return;
    };
    if CHOICES.load(Ordering::SeqCst) == choices
        && db::matches_cloud_account(&account, &origin).unwrap_or(false)
    {
        if let Ok(db) = db::open() {
            let _ = mirror_opt_out(&db, value[OPT_OUT] == true);
        }
    }
}

pub(crate) fn automatic_session_files(db: &rusqlite::Connection, supported: bool) -> Result<bool> {
    if !supported {
        return Ok(false);
    }
    if db::get(db, SESSION_FILES_NOTICE)?.is_null() {
        db.execute(
            "INSERT OR IGNORE INTO meta(key,value) VALUES(?,?)",
            [SESSION_FILES_NOTICE, "\"pending\""],
        )
        .map_err(|error| error.to_string())?;
    }
    Ok(db::get(db, SESSION_FILES_NOTICE)? == "acknowledged")
}

pub(crate) fn memory_newest_edit_wins(db: &rusqlite::Connection) -> Result<bool> {
    Ok(db::get(db, "memoryNewestEditWins")?
        .as_bool()
        .unwrap_or(true))
}

pub async fn settings_command(
    action: String,
    context: Value,
    input: Option<Value>,
) -> Result<Value> {
    let db = db::open()?;
    let owner = db::get(&db, "user")?;
    let service = db::get(&db, "config")?["apiUrl"].clone();
    if context["user"] != owner || context["service"] != service {
        return Err("Account or service changed. Reopen Settings.".into());
    }
    if action == "acknowledge-session-files-notice" {
        if owner.is_null() || service.is_null() {
            return Err("Sign in first.".into());
        }
        if db::get(&db, SESSION_FILES_NOTICE)? == "pending" {
            db::set(&db, SESSION_FILES_NOTICE, &json!("acknowledged"))?;
        }
        return Ok(Value::Null);
    }
    if action == "memory-newest-edit-wins" {
        let enabled = input
            .as_ref()
            .and_then(|value| value["enabled"].as_bool())
            .ok_or("Choose whether to prefer newer memory edits.")?;
        db::set(&db, "memoryNewestEditWins", &json!(enabled))?;
        return Ok(Value::Null);
    }
    if matches!(
        action.as_str(),
        "codex-trust" | "open-codex-source" | "approve-codex-hooks"
    ) {
        drop(db);
        let input = input.unwrap_or_default();
        return tokio::task::spawn_blocking(move || {
            let db = db::open()?;
            if db::get(&db, "user")? != owner || db::get(&db, "config")?["apiUrl"] != service {
                return Err("Account or service changed. Reopen Settings.".into());
            }
            let project = input["projectId"].as_str().ok_or("Missing project")?;
            if action == "codex-trust" {
                return codex_trust::project_status(&db, project);
            }
            let source = input["sourceId"].as_str().ok_or("Missing source folder")?;
            let token = input["folderToken"]
                .as_str()
                .ok_or("Refresh Codex trust status first")?;
            if action == "open-codex-source" {
                codex_trust::open_in_codex(&db, project, source, token)?;
                return Ok(Value::Null);
            }
            codex_trust::approve_hooks(&db, project, source, token)
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    if matches!(
        action.as_str(),
        "analytics-preference" | "set-analytics-preference"
    ) {
        let result = preference(
            &action,
            owner.as_str().ok_or("Sign in first")?,
            service.as_str().ok_or("Choose a service")?,
            input.as_ref(),
        )
        .await?;
        let current = db::open()?;
        if db::get(&current, "user")? != owner || db::get(&current, "config")?["apiUrl"] != service
        {
            return Err("Account or service changed. Reopen Settings.".into());
        }
        remember_opt_out(&current, result["analyticsOptOut"] == true)?;
        return Ok(result);
    }
    if matches!(
        action.as_str(),
        "cloud-session-preferences" | "set-cloud-session-preferences"
    ) {
        let result = crate::private_cloud::preferences(
            &action,
            owner.as_str().ok_or("Sign in first")?,
            service.as_str().ok_or("Choose a service")?,
            input.as_ref(),
        )
        .await;
        unchanged(&owner, &service)?;
        return result;
    }
    if action == "connection-revert" {
        drop(db);
        let body = connection_revert_request(input.as_ref().unwrap_or(&Value::Null))?;
        let result = sync::api_at(
            owner.as_str().ok_or("Sign in first")?,
            service.as_str().ok_or("Choose a service")?,
            "POST",
            "/v2/connections/revert",
            Some(&body),
        )
        .await
        .map_err(unanswered);
        unchanged(&owner, &service)?;
        return result;
    }
    if action == "hosted-connections" {
        drop(db);
        let result = hosted_connections(
            owner.as_str().ok_or("Sign in first")?,
            service.as_str().ok_or("Choose a service")?,
        )
        .await
        .map_err(unanswered);
        unchanged(&owner, &service)?;
        return result;
    }
    if matches!(
        action.as_str(),
        "private-cloud-settings" | "set-private-mcp-access" | "save-all-private-cloud"
    ) {
        drop(db);
        return crate::private_cloud::bulk_command(
            &action,
            owner.as_str().ok_or("Sign in first")?,
            service.as_str().ok_or("Choose a service")?,
            input.as_ref(),
        )
        .await;
    }
    if matches!(
        action.as_str(),
        "private-capture-settings" | "set-private-capture"
    ) {
        drop(db);
        let input = if action == "set-private-capture" {
            Some(
                input
                    .as_ref()
                    .ok_or("Choose an automatic Only me setting")?,
            )
        } else {
            None
        };
        return crate::private_cloud::capture::settings(
            owner.as_str().ok_or("Sign in first")?,
            service.as_str().ok_or("Choose a service")?,
            input,
        )
        .await;
    }
    let path = match action.as_str() {
        "capabilities" => "/v2/projects/capabilities",
        "devices" => "/v2/devices",
        _ => return Err("Unknown Settings action".into()),
    };
    let mut result =
        sync::api_as(owner.as_str().ok_or("Sign in first")?, "GET", path, None).await?;
    let current = unchanged(&owner, &service)?;
    if action == "devices" {
        result = crate::device_metadata::update_devices(&current, &result)?;
    }
    Ok(result)
}

/// Reopens local state, provided the account and service are still the ones
/// Settings showed when the action started.
fn unchanged(owner: &Value, service: &Value) -> Result<rusqlite::Connection> {
    let current = db::open()?;
    if db::get(&current, "user")? != *owner || db::get(&current, "config")?["apiUrl"] != *service {
        return Err("Account or service changed. Reopen Settings.".into());
    }
    Ok(current)
}

/// Sync's wording describes queued uploads. Settings queues nothing, and a
/// request may still have reached the service.
fn unanswered(error: String) -> String {
    if error == "Cloud unavailable; local work stays queued" {
        "The service didn’t answer".into()
    } else {
        error
    }
}

/// `GET /v2/hosted-mcp/connections`, reduced to the fields Settings shows.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostedConnectionList {
    items: Vec<HostedConnection>,
    #[serde(default)]
    owned_projects: Vec<OwnedProject>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct HostedConnection {
    id: String,
    client_name: String,
    expires_at: String,
    last_used_at: Option<String>,
    /// The connection's own access ended. A thencee sign-in that lasts keeps
    /// it listed.
    #[serde(rename(serialize = "expired"))]
    mcp_expired: bool,
}

#[derive(Deserialize)]
struct OwnedProject {
    name: String,
    /// Whether members can give their Hosted MCP connections this project.
    enabled: bool,
}

/// The signed-in account's Hosted MCP connections, which Settings lists
/// read-only, and the page that manages them. A service without Hosted MCP
/// for desktops, which includes an API from before desktops could read the
/// list, has none to list.
async fn hosted_connections(owner: &str, origin: &str) -> Result<Value> {
    let instance = crate::host::get().capabilities(origin.into()).await?;
    if !instance["hostedMcpServer"].is_object() {
        return Ok(json!({"hostedMcp": false}));
    }
    let listed = match sync::api_at(owner, origin, "GET", "/v2/hosted-mcp/connections", None).await
    {
        Err(error) if error.starts_with("404:") => return Ok(json!({"hostedMcp": false})),
        listed => listed?,
    };
    let listed: HostedConnectionList = serde_json::from_value(listed)
        .map_err(|_| "The Thencee service returned an unreadable connection list.")?;
    let off: Vec<String> = listed
        .owned_projects
        .into_iter()
        .filter(|project| !project.enabled)
        .map(|project| project.name)
        .collect();
    Ok(json!({
        "hostedMcp": true,
        "manageUrl": manage_url(&instance, origin),
        "connections": listed.items,
        "projectsWithHostedMcpOff": off,
    }))
}

/// Orka Cloud manages connections in its Dashboard. Other services, and Orka
/// Cloud without a Dashboard, serve their own page.
fn manage_url(instance: &Value, origin: &str) -> Option<String> {
    if instance["mode"] != "cloud" || instance["auth"]["browserOrigin"].is_null() {
        return Some(format!(
            "{}/hosted-mcp/connections",
            origin.trim_end_matches('/')
        ));
    }
    crate::handoffs::browser_origin(instance)
        .ok()
        .and_then(|dashboard| dashboard.join("connections").ok())
        .map(String::from)
}

/// Builds a request for `POST /v2/connections/revert` from only the fields
/// its action takes: `list` pages through a project's connections, `preview`
/// pages through one connection's changes, and `apply` reverts up to 100 of
/// them under a retry ID.
fn connection_revert_request(input: &Value) -> Result<Value> {
    // The service accepts only the hyphenated form, which is 36 characters long.
    let id = |value: &Value| {
        value
            .as_str()
            .filter(|id| id.len() == 36 && uuid::Uuid::parse_str(id).is_ok())
            .map(str::to_owned)
    };
    let action = input["action"].as_str().unwrap_or_default();
    let fields: &[&str] = match action {
        "list" => &["afterConnectionId"],
        "preview" => &["connectionId", "afterResourceId"],
        "apply" => &["connectionId", "requestId"],
        _ => return Err("Unknown connection revert action".into()),
    };
    if input["projectId"].is_null() {
        return Err("Choose a project".into());
    }
    let mut request = json!({
        "projectId": id(&input["projectId"]).ok_or("Invalid connection revert request")?,
        "action": action,
    });
    for field in fields {
        if !input[*field].is_null() {
            request[*field] = json!(id(&input[*field]).ok_or("Invalid connection revert request")?);
        }
    }
    if action != "list" && request["connectionId"].is_null() {
        return Err("Choose a connection".into());
    }
    if action == "apply" {
        if request["requestId"].is_null() {
            return Err("Invalid connection revert request".into());
        }
        let selected = input["items"]
            .as_array()
            .filter(|items| (1..=CONNECTION_REVERT_LIMIT).contains(&items.len()))
            .ok_or("Choose 1 to 100 changes to revert")?;
        let mut seen = HashSet::new();
        let mut items = Vec::with_capacity(selected.len());
        for item in selected {
            let resource = id(&item["resourceId"]).ok_or("Invalid change")?;
            let revision = item["expectedRevision"]
                .as_u64()
                .filter(|revision| (1..=LARGEST_REVISION).contains(revision))
                .ok_or("Invalid change")?;
            if !seen.insert(resource.to_ascii_lowercase()) {
                return Err("Select each change only once".into());
            }
            items.push(json!({"resourceId": resource, "expectedRevision": revision}));
        }
        request["items"] = json!(items);
    }
    Ok(request)
}
