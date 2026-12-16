pub(crate) mod discovery;
mod install;
mod invites;
use crate::{
    db::{self, Result},
    host::{Background, Completion},
    projects, sync,
};
use fs2::FileExt;
use serde_json::{json, Value};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};
fn draft_path() -> Result<PathBuf> {
    Ok(db::root()?.join("onboarding.json"))
}
fn read_json(path: PathBuf) -> Result<Value> {
    match fs::read(path) {
        Ok(v) => {
            let value: Value =
                serde_json::from_slice(&v).map_err(|_| "Could not read onboarding progress")?;
            Ok(value)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Value::Null),
        Err(e) => Err(e.to_string()),
    }
}
fn scoped_path(user: &Value, service: &Value) -> Result<PathBuf> {
    Ok(db::root()?.join("onboarding-drafts").join(format!(
        "{}.json",
        db::digest(format!("{}:{}", service, user).as_bytes())
    )))
}
fn read_draft() -> Result<Value> {
    let db = db::open()?;
    let user = db::get(&db, "user")?;
    let service = db::get(&db, "config")?["apiUrl"].clone();
    if user.is_string() {
        let saved = read_json(scoped_path(&user, &service)?)?;
        if !saved.is_null() {
            return Ok(saved);
        }
    }
    let saved = read_json(draft_path()?)?;
    if saved["owner"].is_null()
        || user.is_null()
        || (saved["owner"] == user && saved["service"] == service)
    {
        Ok(saved)
    } else {
        Ok(Value::Null)
    }
}
fn ensure_scope(db: &rusqlite::Connection, (owner, service): (&str, &str)) -> Result<()> {
    if db::get(db, "user")? != owner || db::get(db, "config")?["apiUrl"] != service {
        return Err("Account or service changed. Reopen onboarding.".into());
    }
    Ok(())
}
fn scoped_draft(scope: (&str, &str)) -> Result<Value> {
    let saved = read_draft()?;
    if saved["owner"] != scope.0 || saved["service"] != scope.1 {
        return Err("Account or service changed. Reopen onboarding.".into());
    }
    Ok(saved)
}
fn state_lock() -> Result<fs::File> {
    let root = db::root()?;
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("onboarding-state.lock"))
        .map_err(|e| e.to_string())?;
    lock.lock_exclusive().map_err(|e| e.to_string())?;
    Ok(lock)
}
fn write_draft(value: &Value) -> Result<()> {
    write_draft_in(&db::open()?, value)
}
fn write_draft_in(db: &rusqlite::Connection, value: &Value) -> Result<()> {
    let path = draft_path()?;
    fs::create_dir_all(path.parent().ok_or("Missing onboarding directory")?)
        .map_err(|e| e.to_string())?;
    db::atomic(&path, value.to_string().as_bytes())?;
    if value["owner"].is_string() {
        let scoped = scoped_path(&value["owner"], &value["service"])?;
        fs::create_dir_all(scoped.parent().ok_or("Missing draft directory")?)
            .map_err(|e| e.to_string())?;
        db::atomic(&scoped, value.to_string().as_bytes())?;
    }
    db::set(db, "onboarding", value)
}
pub fn snapshot(db: &rusqlite::Connection) -> Result<Value> {
    let user = db::get(db, "user")?;
    let config = db::get(db, "config")?;
    let saved = read_draft()?;
    let matches = (saved["owner"].is_null() || saved["owner"] == user)
        && (saved["service"].is_null() || saved["service"] == config["apiUrl"]);
    let has_projects = !db::rows(db, "SELECT value FROM projects LIMIT 1", &[])?.is_empty();
    let reopened = matches && saved["draft"]["deferred"] == true && !has_projects;
    let completed = !reopened
        && (db::get(db, "onboardingComplete")? == true
            || ((matches || user.is_null()) && !saved["draft"]["completedAt"].is_null()));
    let eligible = crate::host::get().profile() == "default"
        || (cfg!(debug_assertions) && saved["active"] == true);
    let active = eligible && !completed && (matches && saved["active"] == true || !has_projects);
    let first = db::get(db, "firstLaunchAt")?;
    let first = if first.is_null() {
        let now = json!(db::now());
        db::set(db, "firstLaunchAt", &now)?;
        now
    } else {
        first
    };
    let draft = &saved["draft"];
    let setup = if matches
        && completed
        && draft["deferred"] != true
        && ["syncing", "retrying", "offline", "sync-error"]
            .contains(&draft["step"].as_str().unwrap_or(""))
    {
        draft.clone()
    } else {
        Value::Null
    };
    let home = if matches && completed && draft["at"].is_string() && draft["deferred"] != true {
        draft.clone()
    } else {
        Value::Null
    };
    Ok(
        json!({"active":active,"draft":if active && matches {draft.clone()} else {Value::Null},"setup":setup,"home":home,"firstLaunchAt":first,"location":install::location()?,"auth":Value::Null}),
    )
}
/// Invites waiting for the signed-in address. A server that cannot look them up reports none.
async fn pending_invites() -> Result<Value> {
    let service = db::get(&db::open()?, "config")?["apiUrl"]
        .as_str()
        .ok_or("Sign in first")?
        .to_string();
    if crate::host::get().capabilities(service).await?["invites"]["pending"] != 1 {
        return Ok(json!({"supported":false,"invites":[]}));
    }
    let found = sync::api("GET", "/v2/invites/pending", None).await?;
    let invites = found["invites"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter(|row| row["projectId"].is_string() && row["projectName"].is_string())
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(json!({"supported":true,"invites":invites}))
}
fn background_result(outcome: Background) -> Value {
    match outcome {
        Background::Set => json!({"on":true}),
        Background::NeedsLoginItem => json!({"on":false,"problem":"login-item"}),
    }
}
fn checkpoint(mut input: Value) -> Result<Value> {
    let _state_lock = state_lock()?;
    let step = input["step"].as_str().ok_or("Missing onboarding step")?;
    if ![
        "location",
        "profile",
        "setup",
        "discover",
        "scanning",
        "empty",
        "access-error",
        "partial-access",
        "select",
        "sharing",
        "syncing",
        "retrying",
        "ready",
        "offline",
        "sync-error",
    ]
    .contains(&step)
        || input.to_string().len() > 1_000_000
    {
        return Err("Invalid onboarding progress".into());
    }
    let db = db::open()?;
    let user = db::get(&db, "user")?;
    let config = db::get(&db, "config")?;
    let saved = read_draft()?;
    if !saved["owner"].is_null() && saved["owner"] != user {
        return Err("Account changed. Reopen onboarding for this account.".into());
    }
    if input["startedAt"].is_null() {
        input["startedAt"] = json!(db::now());
    }
    let reopened = saved["draft"]["deferred"] == true;
    let completed = !reopened && !saved["draft"]["completedAt"].is_null();
    if let Some(fields) = input.as_object_mut() {
        fields.remove("deferred");
        fields.remove("completedAt");
    }
    if completed {
        input["completedAt"] = saved["draft"]["completedAt"].clone();
    }
    if reopened {
        db::set(&db, "onboardingComplete", &json!(false))?;
    }
    let same_scope = saved["owner"] == user && saved["service"] == config["apiUrl"];
    let receipts = if same_scope {
        saved["connected"].clone()
    } else {
        json!({})
    };
    let creating = if same_scope {
        saved["creating"].clone()
    } else {
        json!({})
    };
    write_draft(
        &json!({"active":!completed,"owner":user,"service":config["apiUrl"],"draft":input,"connected":receipts,"creating":creating}),
    )?;
    Ok(json!({"ok":true}))
}
fn matching_source(project: &Value, path: &str) -> Option<String> {
    let sources = project["sources"].as_array()?;
    let path = Path::new(path);
    let remotes = discovery::remote_keys(path);
    let source = match crate::sources::checkout_source_index(sources, path, &remotes).ok()? {
        Some(index) => &sources[index],
        None => {
            let mut active = sources
                .iter()
                .filter(|source| source["removedAt"].is_null());
            let source = active.next()?;
            if active.next().is_some()
                || !source["remoteKey"].is_null()
                || !source["repository"].is_null()
            {
                return None;
            }
            source
        }
    };
    source["id"].as_str().map(str::to_string)
}
async fn review(input: Value) -> Result<Value> {
    let paths = input["paths"].as_array().ok_or("Select projects first")?;
    let db = db::open()?;
    let user = db::get(&db, "user")?;
    let config = db::get(&db, "config")?;
    let owner = user.as_str().ok_or("Sign in first")?;
    let service = config["apiUrl"]
        .as_str()
        .ok_or("Configure a service first")?;
    let capabilities = crate::host::get().capabilities(service.into()).await?;
    let supported = capabilities["onboarding"] == 1;
    let catalog = sync::api_at(owner, service, "GET", crate::projects::CATALOG_PATH, None).await?;
    let _lock = crate::projects::wait_for_lock(std::time::Duration::from_secs(5))?;
    ensure_scope(&db, (owner, service))?;
    crate::projects::merge_catalog(&db, &catalog)?;
    let local = db::rows(
        &db,
        &format!(
            "SELECT value FROM projects WHERE {}",
            crate::projects::ACTIVE
        ),
        &[],
    )?;
    let mut review = project_review(
        paths,
        catalog.as_array().map(Vec::as_slice).unwrap_or_default(),
        &local,
        supported,
    )?;
    review["privateCloud"] = json!(capabilities["privateCloud"] == 1);
    Ok(review)
}

/// What the Sharing step chose for one folder: what its project shares with
/// the team, and the kinds it keeps in the private cloud instead.
fn chosen_sharing(draft: &Value, path: &str) -> Option<(Value, Vec<&'static str>)> {
    let choice_for = |folder: &str| {
        let each = &draft["shareEach"][folder];
        if draft["perProject"] == true && each.is_object() {
            each
        } else {
            &draft["share"]
        }
    };
    let choice = choice_for(path);
    if !choice.is_object() {
        return None;
    }
    let destination = |folder: &str| {
        if let Some(id) = draft["choices"][folder]
            .as_str()
            .filter(|id| !id.is_empty())
        {
            return (id != "new").then_some(id);
        }
        draft["projects"]
            .as_array()?
            .iter()
            .find(|project| project["path"] == folder)?["projectId"]
            .as_str()
    };
    let mut choices = vec![choice];
    if draft["perProject"] == true {
        if let Some(project) = destination(path) {
            choices.extend(
                draft["selected"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .filter(|folder| *folder != path && destination(folder) == Some(project))
                    .map(choice_for),
            );
        }
    }
    let mut sharing = json!({"plan":false,"env":false});
    let mut private = vec![];
    for kind in ["session", "skill", "memory"] {
        let on = choices.iter().all(|choice| choice[kind]["on"] == true);
        let team = choices.iter().all(|choice| choice[kind]["to"] == "team");
        sharing[kind] = json!(on && team);
        if on && !team && draft["privateCloud"] != false {
            private.push(kind);
        }
    }
    Some((sharing, private))
}

fn apply_share(draft: &Value, path: &str, id: &str) -> Result<()> {
    let Some((sharing, private)) = chosen_sharing(draft, path) else {
        return Ok(());
    };
    let db = db::open()?;
    if let Some(mut project) = db::rows(&db, "SELECT value FROM projects WHERE id=?", &[&id])?
        .into_iter()
        .next()
    {
        let mut next = project["sharing"].clone();
        for kind in ["session", "skill", "memory"] {
            next[kind] = sharing[kind].clone();
        }
        if next != project["sharing"] {
            project["sharing"] = next;
            db::upsert(&db, "projects", id, id, &project)?;
        }
    }
    crate::private_cloud::choose(&db, id, &private)
}

fn adjust(scope: (&str, &str), input: &Value) -> Result<Value> {
    let mut change = json!({});
    if let Some(at) = input["at"].as_str() {
        if !["sharing", "agents", "prompt", "invite", "welcome"].contains(&at) {
            return Err("Invalid onboarding progress".into());
        }
        change["at"] = json!(at);
    }
    let mut shared = false;
    for key in ["share", "shareEach"] {
        if input[key].is_object() {
            change[key] = input[key].clone();
            shared = true;
        }
    }
    if input["perProject"].is_boolean() {
        change["perProject"] = input["perProject"].clone();
        shared = true;
    }
    for key in ["agentsSkipped", "backgroundAsked"] {
        if input[key].is_boolean() {
            change[key] = input[key].clone();
        }
    }
    let draft = patch_job(scope, &change)?;
    if shared {
        for project in draft["projects"].as_array().into_iter().flatten() {
            if let (Some(path), Some(id)) =
                (project["path"].as_str(), project["projectId"].as_str())
            {
                apply_share(&draft, path, id)?;
            }
        }
    }
    Ok(draft)
}

const AGENT_SETUP_PATH: &str = "/v2/agents/activity/setup";
const AGENT_SETUP_MINUTES: i64 = 15;

async fn begin_agent_setup(scope: (&str, &str), input: &Value) -> Result<Value> {
    static BEGIN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _begin = BEGIN.lock().await;
    let kind = input["kind"].as_str().ok_or("Missing prompt kind")?;
    if !matches!(kind, "call" | "read" | "write") {
        return Err("Unknown prompt kind".into());
    }
    let draft = scoped_draft(scope)?["draft"].clone();
    let project = input["projectId"].as_str();
    if kind == "write"
        && !draft["projects"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|row| {
                project.is_some()
                    && row["projectId"].as_str() == project
                    && draft["selected"]
                        .as_array()
                        .is_some_and(|p| p.contains(&row["path"]))
            })
    {
        return Ok(Value::Null);
    }
    let prior = &draft["agentSetup"];
    let current = prior["kind"] == kind && prior["projectId"].as_str() == project;
    let expired = prior["startedAt"]
        .as_str()
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .is_none_or(|start| {
            chrono::Utc::now().signed_duration_since(start)
                >= chrono::Duration::minutes(AGENT_SETUP_MINUTES)
        });
    if current && (prior["worked"] == true || !expired) {
        return Ok(Value::Null);
    }

    let id = uuid::Uuid::new_v4().to_string();
    let started = db::now();
    let instance = crate::host::get().capabilities(scope.1.into()).await?;
    let hosted = instance["agentActivity"]["setup"] == 1;
    if hosted {
        let mut request = json!({"id":id});
        if let Some(project) = project {
            request["projectId"] = json!(project);
        }
        sync::api_at(scope.0, scope.1, "POST", AGENT_SETUP_PATH, Some(&request)).await?;
    }
    patch_job(
        scope,
        &json!({"agentSetup":{
            "id":id,"projectId":project,"kind":kind,"startedAt":started,"hosted":hosted
        }}),
    )?;
    Ok(Value::Null)
}

async fn agents(scope: Option<(&str, &str)>, expected: &Value) -> Result<Value> {
    let store = db::open()?;
    let config = db::get(&store, "config")?;
    let service = config["apiUrl"]
        .as_str()
        .ok_or("Configure a service first")?;
    let instance = crate::host::get()
        .capabilities(service.into())
        .await
        .unwrap_or(Value::Null);
    let address = instance["hostedMcpServer"]["url"].as_str();
    let offered: Vec<&str> = instance["agentActivity"]["hosted"]
        .as_array()
        .filter(|_| address.is_some())
        .map(|kinds| kinds.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let found = if instance["agentActivity"]["version"] == 1 {
        sync::api("GET", "/v2/agents/activity", None)
            .await
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let kinds = |expired: bool| -> Vec<&str> {
        ["claude", "codex"]
            .into_iter()
            .filter(|kind| {
                found["hosted"].as_array().is_some_and(|rows| {
                    rows.iter()
                        .any(|row| row["kind"] == *kind && (row["expired"] == true) == expired)
                })
            })
            .collect()
    };
    let connected = kinds(false);
    let expired: Vec<&str> = kinds(true)
        .into_iter()
        .filter(|kind| !connected.contains(kind))
        .collect();
    let mut activity = json!({"call":false,"read":false,"write":false});
    if let Some(scope) = scope.filter(|_| expected["kind"].is_string()) {
        let setup = scoped_draft(scope)?["draft"]["agentSetup"].clone();
        let since = setup["startedAt"].as_str().filter(|_| {
            expected["kind"] == setup["kind"] && expected["projectId"] == setup["projectId"]
        });
        if let (Some(since), Some(kind)) = (since, setup["kind"].as_str()) {
            if setup["worked"] == true {
                activity[kind] = json!(true);
            } else {
                let mut remote = Value::Null;
                if setup["hosted"] == true {
                    if let Some(id) = setup["id"].as_str() {
                        let path = format!("{AGENT_SETUP_PATH}?id={id}");
                        remote = sync::api_at(scope.0, scope.1, "GET", &path, None)
                            .await
                            .unwrap_or(Value::Null);
                    }
                }
                let local = db::get(&store, AGENT_CALLS)?;
                let active = chrono::DateTime::parse_from_rfc3339(since).is_ok_and(|at| {
                    chrono::Utc::now().signed_duration_since(at)
                        < chrono::Duration::minutes(AGENT_SETUP_MINUTES)
                });
                let local_seen =
                    |key: &str| active && local[key].as_str().is_some_and(|at| at >= since);
                activity = json!({
                    "call":local_seen("call") || remote["call"] == true,
                    "read":local_seen("read") || remote["read"] == true,
                    "write":setup["projectId"].is_string()
                        && remote["projectId"] == setup["projectId"] && remote["write"] == true
                });
                if activity[kind] == true {
                    let _lock = state_lock()?;
                    let mut saved = scoped_draft(scope)?;
                    if saved["draft"]["agentSetup"]["id"] == setup["id"] {
                        saved["draft"]["agentSetup"]["worked"] = json!(true);
                        write_draft(&saved)?;
                    }
                }
            }
        }
    }
    Ok(json!({
        "hosted":{"offered":offered,"address":address,"connected":connected,"expired":expired},
        "activity":activity,
    }))
}

const AGENT_CALLS: &str = "agentCalls";

pub(crate) fn agent_called(name: &str, write: bool) {
    let record = || -> Result<()> {
        let store = db::open()?;
        let mut calls = db::get(&store, AGENT_CALLS)?;
        if !calls.is_object() {
            calls = json!({});
        }
        let now = db::now();
        calls["call"] = json!(now);
        if !matches!(name, "get_connection_status" | "get_profile") {
            calls[if write { "write" } else { "read" }] = json!(now);
        }
        db::set(&store, AGENT_CALLS, &calls)
    };
    let _ = record();
}

fn project_review(
    paths: &[Value],
    candidates: &[Value],
    local: &[Value],
    supported: bool,
) -> Result<Value> {
    let available = |p: &&Value| {
        p["archivedAt"].is_null()
            && p["deletedAt"].is_null()
            && p["purged"] != true
            && p["revoked"] != true
            && p["detachedAt"].is_null()
    };
    let mut catalog: Vec<_> = candidates
        .iter()
        .filter(available)
        .map(|p| json!({"id":p["id"],"name":p["name"],"role":p["role"],"sources":p["sources"].as_array().map(|sources| sources.iter().filter(|source| source["removedAt"].is_null()).collect::<Vec<_>>())}))
        .collect();
    catalog.sort_by_key(|p| p["name"].as_str().unwrap_or("").to_lowercase());
    let mut matches = serde_json::Map::new();
    for path in paths.iter().filter_map(Value::as_str) {
        let key = if supported {
            discovery::remote_key(path)?
        } else {
            None
        };
        let mut suggested = candidates
            .iter()
            .filter(available)
            .filter(|p| key.is_some() && p["remoteKey"].as_str() == key.as_deref());
        let suggested_id = suggested
            .next()
            .filter(|_| suggested.next().is_none())
            .map(|p| &p["id"]);
        let connected = local.iter().find(|p| {
            crate::sources::views(p)
                .iter()
                .any(|view| view["path"].as_str() == Some(path))
        });
        matches.insert(path.into(), json!({
            "remoteKey":key,"suggestedId":suggested_id,"requiresChoice":true,
            "connectedId":connected.map(|p| &p["id"]),"connectedName":connected.map(|p| &p["name"])
        }));
    }
    Ok(json!({"matches":matches,"catalog":catalog,"supported":supported}))
}

const DESTINATION_CHANGED: &str =
    "This folder’s connection changed. Review the destination before syncing.";

fn reviewed_destination<'a>(
    db: &rusqlite::Connection,
    path: &std::path::Path,
    reviewed_id: Option<&'a str>,
    create_receipt: Option<&'a str>,
) -> Result<Option<&'a str>> {
    let destination = reviewed_id.or(create_receipt);
    for project in db::rows(db, "SELECT value FROM projects", &[])? {
        if crate::sources::views(&project)
            .iter()
            .any(|view| view["path"].as_str() == path.to_str())
            && project["id"].as_str() != destination
        {
            return Err(DESTINATION_CHANGED.into());
        }
    }
    Ok(destination)
}

async fn connect(input: Value, expected: Option<(&str, &str)>) -> Result<Value> {
    let db = db::open()?;
    let user = db::get(&db, "user")?;
    let config = db::get(&db, "config")?;
    let owner = user.as_str().ok_or("Sign in before connecting projects")?;
    let service = config["apiUrl"]
        .as_str()
        .ok_or("Configure a service first")?;
    let scope = expected.unwrap_or((owner, service));
    ensure_scope(&db, scope)?;
    let path = fs::canonicalize(input["path"].as_str().ok_or("Choose a project folder")?)
        .map_err(|_| "Project folder is unavailable")?;
    let mut saved = scoped_draft(scope)?;
    if !saved["draft"]["selected"]
        .as_array()
        .is_some_and(|s| s.iter().any(|p| p.as_str() == path.to_str()))
        || !["syncing", "retrying"].contains(&saved["draft"]["step"].as_str().unwrap_or(""))
    {
        return Err("Review this project before connecting it".into());
    }
    let name = input["name"].as_str().unwrap_or("").trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err("Enter a project name of up to 100 characters".into());
    }
    let consent = serde_json::from_value::<crate::projects::Sharing>(input["sharing"].clone())
        .map_err(|_| "Review what to share first")?;
    let key = db::digest(path.to_string_lossy().as_bytes());
    let id = if let Some(id) = reviewed_destination(
        &db,
        &path,
        input["existingId"].as_str(),
        saved["connected"][&key].as_str(),
    )? {
        id.to_string()
    } else {
        let mut request = json!({"name":name,"sharing":consent});
        if let Some(key) = input["remoteKey"].as_str() {
            request["remoteKey"] = json!(key);
        }
        let supports_receipts =
            crate::host::get().capabilities(service.into()).await?["onboarding"] == 1;
        if supports_receipts {
            let _state_lock = state_lock()?;
            saved = scoped_draft(scope)?;
            let request_id = saved["creating"][&key]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            if !saved["creating"].is_object() {
                saved["creating"] = json!({});
            }
            saved["creating"][&key] = json!(request_id);
            write_draft(&saved)?;
            request["requestId"] = json!(request_id);
        }
        let result =
            projects::cloud_action_scoped("create".into(), request, Some(scope), None).await?;
        let id = result["id"]
            .as_str()
            .ok_or("The service did not return a project")?
            .to_string();
        let _state_lock = state_lock()?;
        saved = scoped_draft(scope)?;
        if !saved["connected"].is_object() {
            saved["connected"] = json!({});
        }
        saved["connected"][&key] = json!(id);
        write_draft(&saved)?;
        id
    };
    if input["existingId"].is_string() {
        let catalog =
            sync::api_at(owner, service, "GET", crate::projects::CATALOG_PATH, None).await?;
        let _lock = crate::projects::lock()?;
        ensure_scope(&db, scope)?;
        crate::projects::merge_catalog(&db, &catalog)?;
    }
    let project = crate::governance::project(&db, &id)?;
    let mut source_id = input["sourceId"]
        .as_str()
        .map(str::to_string)
        .or_else(|| matching_source(&project, &path.to_string_lossy()));
    if source_id.is_none()
        && project["sources"].as_array().is_some_and(|sources| {
            sources.iter().any(|source| {
                source["removedAt"].is_null() && source["repository"]["id"].is_string()
            })
        })
    {
        source_id = crate::repositories::recovery::matching_source(scope, &id, &path)
            .await
            .ok()
            .flatten();
    }
    if project["sources"]
        .as_array()
        .is_some_and(|sources| sources.iter().any(|source| source["removedAt"].is_null()))
        && source_id.is_none()
    {
        return Err("Choose which repository this folder should connect to before syncing".into());
    }
    let newly_connected = crate::sources::connect_sources(
        id.clone(),
        vec![path.to_string_lossy().into()],
        source_id,
        Some(scope),
        Some(consent),
        crate::sources::FirstSync::Now,
    )
    .await?;
    if project["role"] == "owner"
        && project["remoteKey"].is_null()
        && input["remoteKey"].is_string()
    {
        let _lock = crate::projects::lock()?;
        ensure_scope(&db, scope)?;
        let result = sync::api_at(
            owner,
            service,
            "POST",
            "/v2/projects/action",
            Some(&json!({"action":"set-remote","projectId":id,"remoteKey":input["remoteKey"]})),
        )
        .await;
        if let Err(error) = result {
            if !error.starts_with("409:") {
                return Err(error);
            }
        }
    }
    Ok(json!({"id":id,"newlyConnected":newly_connected}))
}
pub(crate) fn project_sync_status(
    db: &rusqlite::Connection,
    id: &str,
    sync_error: Option<&str>,
) -> Result<Value> {
    let mut issues = db::rows(
        db,
        "SELECT json_object('error', errors.error, 'item', coalesce(json_extract(resources.value,'$.title'), errors.source))
         FROM errors LEFT JOIN resources ON resources.id=errors.source
         WHERE errors.source=? OR substr(errors.source,1,length(?)+1)=?||':' OR resources.project=?
         ORDER BY errors.source",
        &[&id, &id, &id, &id],
    )?;
    for issue in &mut issues {
        if let Some(skill) = issue["item"]
            .as_str()
            .and_then(crate::private_cloud::delivery::failed_skill)
        {
            issue["item"] = json!(skill);
        }
    }
    let pending = db::rows(
        db,
        "SELECT json_object('error',error,'item',coalesce(json_extract(value,'$.resource.title'),json_extract(value,'$.resource.logicalPath'))) FROM outbox WHERE project=?",
        &[&id],
    )?;
    let scanned = db::get(db, &format!("firstScan:{id}"))?.is_string();
    let waiting = match db::rows(db, "SELECT value FROM projects WHERE id=?", &[&id])?.first() {
        Some(project) => crate::sources::without_waiting(db, project)?.1,
        None => None,
    };
    issues.extend(
        pending
            .iter()
            .filter(|row| row["error"].as_str().is_some_and(|error| !error.is_empty()))
            .cloned(),
    );
    let issue = issues.first().and_then(|row| row["error"].as_str());
    let status = if issue.is_some() {
        "error"
    } else if waiting.is_some() {
        "scheduled"
    } else if scanned && pending.is_empty() && sync_error.is_none() {
        "synced"
    } else {
        "syncing"
    };
    let conflicts = db::rows(db, "SELECT value FROM conflicts WHERE project=?", &[&id])?.len();
    let review_pending = db::rows(db, "SELECT value FROM drafts WHERE project=? AND json_extract(value,'$.status') IN ('local','proposed')", &[&id])?.len();
    let items = db::rows(db, "SELECT value FROM resources WHERE project=? AND coalesce(json_extract(value,'$.deleted'),0)=0", &[&id])?.len()
        + review_pending;
    Ok(
        json!({"id":id,"status":status,"syncStartsAt":waiting,"error":issue,"issues":issues,"conflicts":conflicts,"pending":pending.len(),"items":items,"reviewPending":review_pending}),
    )
}
fn offline_error(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    error.contains("cloud unavailable")
        || error.contains("cannot reach")
        || error == "blob download failed"
        || error == "blob upload failed; retry retained"
        || ["408:", "502:", "503:", "504:"]
            .iter()
            .any(|prefix| error.starts_with(prefix))
}
fn failed_sync_step(draft: &Value) -> &'static str {
    let offline = draft["projects"].as_array().into_iter().flatten().any(|p| {
        draft["selected"]
            .as_array()
            .is_some_and(|selected| selected.contains(&p["path"]))
            && p["status"] == "error"
            && p["error"].as_str().is_some_and(offline_error)
    });
    if offline {
        "offline"
    } else {
        "sync-error"
    }
}
async fn synchronize(input: Value, scope: Option<(&str, &str)>) -> Result<Value> {
    let ids = input["projectIds"]
        .as_array()
        .ok_or("Select projects to sync")?;
    if ids.is_empty() {
        return Err("No projects are connected yet".into());
    }
    let error = sync::onboarding_once(scope).await.err();
    if error
        .as_deref()
        .is_some_and(|e| e.contains("operation is in progress"))
    {
        return Err(error.unwrap());
    }
    let db = db::open()?;
    if let Some(scope) = scope {
        ensure_scope(&db, scope)?;
    }
    let projects = ids
        .iter()
        .filter_map(Value::as_str)
        .map(|id| project_sync_status(&db, id, error.as_deref()))
        .collect::<Result<Vec<_>>>()?;
    Ok(
        json!({"projects":projects,"error":error,"offline":error.as_deref().is_some_and(offline_error)}),
    )
}
fn patch_job(scope: (&str, &str), change: &Value) -> Result<Value> {
    let _state_lock = state_lock()?;
    let mut saved = scoped_draft(scope)?;
    if let Some(fields) = change.as_object() {
        for (key, value) in fields {
            saved["draft"][key] = value.clone();
        }
    }
    write_draft(&saved)?;
    Ok(saved["draft"].clone())
}
fn patch_project(scope: (&str, &str), path: &str, change: Value) -> Result<()> {
    let _state_lock = state_lock()?;
    let mut saved = scoped_draft(scope)?;
    if let Some(projects) = saved["draft"]["projects"].as_array_mut() {
        if let Some(project) = projects.iter_mut().find(|p| p["path"] == path) {
            for (key, value) in change.as_object().ok_or("Invalid progress")? {
                project[key] = value.clone();
            }
        }
    }
    write_draft(&saved)
}
async fn busy_retry<F, Fut>(mut task: F) -> Result<Value>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<Value>>,
{
    for attempt in 0..=5 {
        match task().await {
            Err(e) if attempt < 5 && e.contains("operation is in progress") => {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await
            }
            result => return result,
        }
    }
    Err("A sync or project operation is in progress".into())
}
fn sync_lock() -> Result<fs::File> {
    let lock_path = db::root()?.join("onboarding-sync.lock");
    fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock_path)
        .map_err(|e| e.to_string())
}
pub fn sync_running() -> Result<bool> {
    let lock = sync_lock()?;
    match lock.try_lock_exclusive() {
        Ok(()) => Ok(false),
        Err(error) if crate::compat::lock_is_contended(&error) => Ok(true),
        Err(error) => Err(error.to_string()),
    }
}
fn folder_bound(db: &rusqlite::Connection, id: &str, path: &Value) -> Result<bool> {
    let projects = db::rows(
        db,
        &format!(
            "SELECT value FROM projects WHERE id=? AND ({})",
            crate::projects::ACTIVE
        ),
        &[&id],
    )?;
    Ok(projects.first().is_some_and(|project| {
        crate::sources::views(project)
            .iter()
            .any(|view| &view["path"] == path)
    }))
}
async fn batch_sync(
    retry: bool,
    connections_only: bool,
    expected: Option<(&str, &str)>,
    mut completion: Option<Completion>,
) -> Result<Value> {
    let lock = sync_lock()?;
    lock.try_lock_exclusive()
        .map_err(|_| "A sync or project operation is in progress")?;
    let owner = db::get(&db::open()?, "user")?;
    let service = db::get(&db::open()?, "config")?["apiUrl"].clone();
    let scope = expected.unwrap_or((
        owner.as_str().ok_or("Sign in first")?,
        service.as_str().ok_or("Configure a service first")?,
    ));
    ensure_scope(&db::open()?, scope)?;
    let saved = scoped_draft(scope)?;
    if saved["draft"]["reviewed"] != true {
        return Err("Review what will sync before connecting projects".into());
    }
    let selected = saved["draft"]["selected"]
        .as_array()
        .ok_or("Review your selected projects")?;
    let projects = saved["draft"]["projects"]
        .as_array()
        .ok_or("Review your selected projects")?;
    if selected.is_empty()
        || selected
            .iter()
            .any(|path| !path.is_string() || !projects.iter().any(|p| &p["path"] == path))
    {
        return Err("Choose at least one of your discovered projects".into());
    }
    for project in projects.iter().filter(|p| selected.contains(&p["path"])) {
        let path = project["path"].as_str().ok_or("Missing project folder")?;
        let matches = &saved["draft"]["matches"][path];
        let candidates = matches["projects"]
            .as_array()
            .or_else(|| saved["draft"]["catalog"].as_array());
        if candidates.is_some_and(|projects| {
            !projects.is_empty() && (matches["requiresChoice"] == true || projects.len() > 1)
        }) && !saved["draft"]["choices"][path]
            .as_str()
            .is_some_and(|choice| !choice.is_empty())
        {
            return Err(
                "Choose which existing Thencee project this folder should connect to".into(),
            );
        }
    }
    if !db::daemon_running()? {
        db::set(&db::open()?, "syncProgress", &Value::Null)?;
    }
    if connections_only {
        patch_job(scope, &json!({"step":"retrying"}))?;
    } else {
        patch_job(
            scope,
            &json!({
                "step":if retry{"retrying"}else{"syncing"},
                "privateCopyPending":true,
                "error":null
            }),
        )?;
    }
    for project in projects.iter().filter(|p| {
        selected.contains(&p["path"])
            && (!connections_only
                || (!p["projectId"].is_string() && p["error"] != DESTINATION_CHANGED))
            && !["synced", "skipped"].contains(&p["status"].as_str().unwrap_or(""))
    }) {
        ensure_scope(&db::open()?, scope)?;
        let path = project["path"].as_str().ok_or("Missing project folder")?;
        if let Some(id) = project["projectId"].as_str().filter(|_| retry) {
            let change = if folder_bound(&db::open()?, id, &project["path"])? {
                match apply_share(&scoped_draft(scope)?["draft"], path, id) {
                    Ok(()) => {
                        json!({"status":"scanning","error":null,"issues":[],"syncStartedAt":chrono::Utc::now().timestamp_millis()})
                    }
                    Err(error) => json!({"status":"error","error":error,"issues":[]}),
                }
            } else {
                json!({"projectId":null,"status":"error","error":DESTINATION_CHANGED,"issues":[]})
            };
            patch_project(scope, path, change)?;
            continue;
        }
        patch_project(
            scope,
            path,
            json!({"status":if project["projectId"].is_string(){"connecting"}else{"creating"},"error":null,"issues":[] ,"syncStartedAt":chrono::Utc::now().timestamp_millis()}),
        )?;
        let latest = scoped_draft(scope)?;
        let d = &latest["draft"];
        let chosen = chosen_sharing(d, path);
        let sharing = if let Some((sharing, _)) = &chosen {
            sharing.clone()
        } else if d["overrides"][path].is_object() {
            d["overrides"][path].clone()
        } else if d["sharing"].is_object() {
            d["sharing"].clone()
        } else {
            json!({"skill":true,"memory":true,"plan":true,"session":false})
        };
        let mut input = json!({"path":path,"name":d["names"][path].as_str().or(project["name"].as_str()).unwrap_or(""),"sharing":sharing});
        if let Some(key) = d["matches"][path]["remoteKey"].as_str() {
            input["remoteKey"] = json!(key);
        }
        if let Some(id) = d["choices"][path]
            .as_str()
            .filter(|s| !s.is_empty() && *s != "new")
        {
            input["existingId"] = json!(id);
        }
        if let Some(source) = d["sourceChoices"][path]
            .as_str()
            .filter(|id| !id.is_empty())
        {
            input["sourceId"] = json!(source);
        }
        match busy_retry(|| connect(input.clone(), Some(scope))).await {
            Ok(result) => {
                patch_project(
                    scope,
                    path,
                    json!({"projectId":result["id"],"status":"scanning"}),
                )?;
                if let Some(id) = result["id"].as_str() {
                    if let Err(error) = apply_share(&scoped_draft(scope)?["draft"], path, id) {
                        patch_project(scope, path, json!({"status":"error","error":error}))?;
                        continue;
                    }
                }
                if result["newlyConnected"] == true {
                    if let Some(completion) = completion.take() {
                        completion();
                    }
                }
            }
            Err(e) => patch_project(scope, path, json!({"status":"error","error":e}))?,
        }
    }
    if connections_only {
        let draft = scoped_draft(scope)?["draft"].clone();
        if draft["projects"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|project| {
                selected.contains(&project["path"])
                    && !project["projectId"].is_string()
                    && project["status"] != "skipped"
            })
        {
            patch_job(scope, &json!({"step":failed_sync_step(&draft)}))?;
            if let Some(error) = draft["projects"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|row| selected.contains(&row["path"]) && row["status"] == "error")
                .filter_map(|row| row["error"].as_str())
                .find(|error| sync::service_error(error))
            {
                return Err(error.into());
            }
            return Ok(scoped_draft(scope)?["draft"].clone());
        }
        return Ok(draft);
    }
    loop {
        ensure_scope(&db::open()?, scope)?;
        let d = scoped_draft(scope)?["draft"].clone();
        let mut ids = vec![];
        for p in d["projects"].as_array().into_iter().flatten().filter(|p| {
            d["selected"]
                .as_array()
                .is_some_and(|s| s.contains(&p["path"]))
                && p["projectId"].is_string()
                && !["error", "skipped", "synced"].contains(&p["status"].as_str().unwrap_or(""))
        }) {
            if !ids.contains(&p["projectId"]) {
                ids.push(p["projectId"].clone());
            }
        }
        if ids.is_empty() {
            return finish_first_sync(scope, &d).await;
        }
        let result = busy_retry(|| synchronize(json!({"projectIds":ids}), Some(scope))).await?;
        for row in result["projects"].as_array().into_iter().flatten() {
            for p in d["projects"].as_array().into_iter().flatten().filter(|p| {
                p["projectId"] == row["id"]
                    && d["selected"]
                        .as_array()
                        .is_some_and(|selected| selected.contains(&p["path"]))
                    && !["error", "skipped", "synced"].contains(&p["status"].as_str().unwrap_or(""))
            }) {
                let mut row = row.clone();
                row["durationMs"] = json!(
                    chrono::Utc::now().timestamp_millis()
                        - p["syncStartedAt"]
                            .as_i64()
                            .unwrap_or(chrono::Utc::now().timestamp_millis())
                );
                patch_project(scope, p["path"].as_str().unwrap_or(""), row)?;
            }
        }
        if result["offline"] == true {
            return patch_job(scope, &json!({"step":"offline"}));
        }
        if result["error"].is_string() {
            return patch_job(scope, &json!({"step":"sync-error","error":result["error"]}));
        }
        if result["projects"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|p| p["status"] == "syncing")
        {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            continue;
        }
        if let Some(at) = result["projects"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|project| project["status"] == "scheduled")
            .filter_map(|project| project["syncStartsAt"].as_i64())
            .min()
        {
            FileExt::unlock(&lock).map_err(|e| e.to_string())?;
            let delay = (at - chrono::Utc::now().timestamp_millis()).max(0);
            tokio::time::sleep(std::time::Duration::from_millis(delay as u64)).await;
            let saved = scoped_draft(scope)?;
            if saved["draft"]["completedAt"].is_string() || lock.try_lock_exclusive().is_err() {
                return Ok(saved["draft"].clone());
            }
            continue;
        }
        let draft = scoped_draft(scope)?["draft"].clone();
        return finish_first_sync(scope, &draft).await;
    }
}

async fn finish_first_sync(scope: (&str, &str), draft: &Value) -> Result<Value> {
    let selected = draft["selected"]
        .as_array()
        .ok_or("Missing project selection")?;
    let projects: Vec<_> = draft["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| selected.contains(&p["path"]))
        .collect();
    if projects.iter().any(|p| p["status"] == "error") {
        return patch_job(scope, &json!({"step":failed_sync_step(draft)}));
    }
    let ids: Vec<_> = projects
        .iter()
        .filter(|p| p["status"] != "skipped")
        .filter_map(|p| p["projectId"].as_str())
        .collect();
    if let Err(error) = crate::private_cloud::save_onboarding_choices(scope.0, scope.1, &ids).await
    {
        let step = if offline_error(&error) {
            "offline"
        } else {
            "sync-error"
        };
        return patch_job(scope, &json!({"step":step,"error":error}));
    }
    patch_job(
        scope,
        &json!({"step":"ready","privateCopyPending":false,"error":null}),
    )
}

fn pending_connections(saved: &Value) -> bool {
    saved["draft"]["completedAt"].is_string()
        && saved["draft"]["reviewed"] == true
        && saved["draft"]["projects"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|project| {
                saved["draft"]["selected"]
                    .as_array()
                    .is_some_and(|selected| selected.contains(&project["path"]))
                    && !project["projectId"].is_string()
                    && project["status"] != "skipped"
                    && project["error"] != DESTINATION_CHANGED
            })
}
pub async fn resume_pending_connections() -> Result<()> {
    let saved = read_draft()?;
    if !pending_connections(&saved) {
        return Ok(());
    }
    let owner = saved["owner"].as_str().ok_or("Sign in first")?;
    let service = saved["service"]
        .as_str()
        .ok_or("Configure a service first")?;
    batch_sync(true, true, Some((owner, service)), None)
        .await
        .map(|_| ())
}
pub(crate) fn reconcile_workspace_sync(
    db: &rusqlite::Connection,
    sync_error: Option<&str>,
) -> Result<()> {
    let lock = sync_lock()?;
    match lock.try_lock_exclusive() {
        Ok(()) => {}
        Err(error) if crate::compat::lock_is_contended(&error) => return Ok(()),
        Err(error) => return Err(error.to_string()),
    }
    let _state_lock = state_lock()?;
    let mut saved = read_draft()?;
    if saved["owner"] != db::get(db, "user")?
        || saved["service"] != db::get(db, "config")?["apiUrl"]
    {
        return Ok(());
    }
    let draft = &mut saved["draft"];
    if !draft["completedAt"].is_string() || draft["reviewed"] != true {
        return Ok(());
    }
    let selected = draft["selected"].as_array().cloned().unwrap_or_default();
    let Some(projects) = draft["projects"].as_array_mut() else {
        return Ok(());
    };
    let mut unfinished = false;
    let mut failed = false;
    for project in projects.iter_mut().filter(|p| {
        selected.contains(&p["path"]) && !matches!(p["status"].as_str(), Some("synced" | "skipped"))
    }) {
        unfinished = true;
        if let Some(id) = project["projectId"].as_str() {
            if !folder_bound(db, id, &project["path"])? {
                project["projectId"] = Value::Null;
                project["status"] = json!("error");
                project["error"] = json!(DESTINATION_CHANGED);
                project["issues"] = json!([]);
                failed = true;
                continue;
            }
            let status = project_sync_status(db, id, sync_error)?;
            for field in [
                "status",
                "syncStartsAt",
                "error",
                "issues",
                "conflicts",
                "pending",
                "items",
                "reviewPending",
            ] {
                project[field] = status[field].clone();
            }
        } else if project["status"] != "error" {
            project["status"] = json!("error");
            project["error"] = json!("Project folder still needs to be connected. Retry setup.");
        }
        failed |= project["status"] == "error";
    }
    if !unfinished {
        return Ok(());
    }
    let pending = projects.iter().any(|p| {
        selected.contains(&p["path"])
            && matches!(p["status"].as_str(), Some("syncing" | "scheduled"))
    });
    draft["step"] = json!(match sync_error {
        Some(error) if offline_error(error) => "offline",
        Some(_) => "sync-error",
        None if pending => "syncing",
        None if failed => failed_sync_step(draft),
        None if draft["privateCopyPending"] == true => "syncing",
        None => "ready",
    });
    draft["error"] = json!(sync_error);
    write_draft_in(db, &saved)
}

pub fn resume_sync() {
    static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let Ok(saved) = read_draft() else {
        return;
    };
    let draft = &saved["draft"];
    let step = draft["step"].as_str().unwrap_or("");
    if draft["reviewed"] != true
        || (draft["completedAt"].is_string()
            && step == "offline"
            && draft["privateCopyPending"] != true)
        || !["syncing", "retrying", "offline"].contains(&step)
        || RUNNING.swap(true, std::sync::atomic::Ordering::SeqCst)
    {
        return;
    }
    std::thread::spawn(move || {
        if let (Some(owner), Some(service), Ok(runtime)) = (
            saved["owner"].as_str(),
            saved["service"].as_str(),
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build(),
        ) {
            let _ = runtime.block_on(batch_sync(true, false, Some((owner, service)), None));
        }
        RUNNING.store(false, std::sync::atomic::Ordering::SeqCst);
    });
}

fn check_discovered_folder(path: &Path) -> Option<bool> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => Some(fs::read_dir(path).is_ok()),
        Err(error)
            if error.kind() == ErrorKind::NotFound
                && fs::symlink_metadata(path)
                    .is_err_and(|error| error.kind() == ErrorKind::NotFound)
                && path.parent().is_some_and(|parent| {
                    parent != Path::new("/Volumes")
                        && fs::read_dir(parent)
                            .and_then(|mut entries| entries.next().transpose())
                            .is_ok()
                }) =>
        {
            None
        }
        _ => Some(false),
    }
}

fn default_folder() -> Result<Value> {
    let home = db::home()?;
    let developer = home.join("Developer");
    let path = if developer.is_dir() { developer } else { home };
    Ok(json!({"path": path}))
}
/// Makes one new folder for a project. A refusal is named, not described, so the
/// screen never has to read an error message.
fn create_folder(input: &Value) -> Result<Value> {
    let problem = |kind: &str| Ok(json!({"problem": kind}));
    let name = input["name"].as_str().unwrap_or("").trim();
    if name.is_empty()
        || name.len() > 255
        || name.starts_with('.')
        || name.contains(['/', ':', '\0'])
    {
        return problem("name");
    }
    let parent = Path::new(input["parent"].as_str().unwrap_or(""));
    if !parent.is_absolute() || !parent.is_dir() {
        return problem("place");
    }
    let path = parent.join(name);
    match fs::create_dir(&path) {
        Ok(()) => Ok(json!({"path": fs::canonicalize(&path).unwrap_or(path)})),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => problem("exists"),
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem
            ) =>
        {
            problem("place")
        }
        Err(_) => problem("other"),
    }
}

#[cfg(any(debug_assertions, test))]
pub(crate) async fn onboarding_command(
    action: String,
    input: Value,
    context: Option<Value>,
) -> Result<Value> {
    run_onboarding_command(action, input, context, None).await
}

pub(crate) async fn run_onboarding_command(
    action: String,
    input: Value,
    context: Option<Value>,
    completion: Option<Completion>,
) -> Result<Value> {
    tokio::task::spawn_blocking(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let ensure_context = || -> Result<()> {
            if let Some(context) = context.as_ref().filter(|value| !value.is_null()) {
                let db = db::open()?;
                if context["user"] != db::get(&db, "user")?
                    || context["service"] != db::get(&db, "config")?["apiUrl"]
                {
                    return Err("Account or service changed. Reopen onboarding.".into());
                }
            }
            Ok(())
        };
        ensure_context()?;
        let scope = context
            .as_ref()
            .and_then(|context| Some((context["user"].as_str()?, context["service"].as_str()?)));
        match action.as_str() {
            "checkpoint" => {
                let _lock = crate::projects::wait_for_lock(std::time::Duration::from_secs(5))?;
                ensure_context()?;
                checkpoint(input)
            }
            "discover" => discovery::discover(input["path"].as_str()),
            "default-folder" => default_folder(),
            "create-folder" => create_folder(&input),
            "check-discovered-folders" => {
                let paths = input["paths"].as_array().ok_or("Choose a project folder")?;
                let history_paths: Vec<&str> = input["historyPaths"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                let excluded = discovery::excluded_history_folders(&history_paths)?;
                Ok(Value::Object(
                    paths
                        .iter()
                        .filter_map(Value::as_str)
                        .filter(|path| Path::new(path).is_absolute())
                        .map(|path| {
                            (
                                path.to_string(),
                                if excluded.contains(path) {
                                    Value::Null
                                } else {
                                    json!(check_discovered_folder(Path::new(path)))
                                },
                            )
                        })
                        .collect(),
                ))
            }
            "folder-access" => {
                let path = fs::canonicalize(
                    input["path"].as_str().ok_or("Choose the project folder")?,
                )
                .map_err(|_| {
                    "Thencee couldn’t read this folder. Choose it again to give Thencee access."
                })?;
                let expected = fs::canonicalize(
                    input["expectedPath"]
                        .as_str()
                        .ok_or("Missing project folder")?,
                )
                .map_err(|_| "The original project folder is unavailable")?;
                if path != expected {
                    return Err("Choose the folder shown for this project".into());
                }
                fs::read_dir(path).map_err(|_| {
                    "Thencee couldn’t read this folder. Check Files & Folders in System Settings."
                })?;
                Ok(json!({"ok":true}))
            }
            "review" => runtime.block_on(review(input)),
            "connect" => runtime.block_on(connect(input, scope)),
            "sync" => runtime.block_on(synchronize(input, scope)),
            "batch-sync" => {
                runtime.block_on(batch_sync(input["retry"] == true, false, scope, completion))
            }
            "progress" => Ok(read_draft()?["draft"].clone()),
            "begin-agent-setup" => runtime.block_on(begin_agent_setup(
                scope.ok_or("Account or service changed. Reopen onboarding.")?,
                &input,
            )),
            "agents" => runtime.block_on(agents(scope, &input)),
            "invites" => runtime.block_on(invites::status(&input)),
            "invite-send" => runtime.block_on(invites::send(&input)),
            "invite-link" => runtime.block_on(invites::link(&input)),
            "adjust" => adjust(
                scope.ok_or("Account or service changed. Reopen onboarding.")?,
                &input,
            ),
            "save-profile" => {
                let _lock = crate::projects::lock()?;
                runtime.block_on(crate::account_profile::save(input))
            }
            "pending-invites" => runtime.block_on(pending_invites()),
            "accept-invite" => {
                let project = input["projectId"].as_str().ok_or("Choose an invite")?;
                runtime.block_on(projects::cloud_action_scoped(
                    "accept-invite".into(),
                    json!({"projectId": project}),
                    scope,
                    None,
                ))
            }
            "save-settings-profile" => {
                let _lock = crate::projects::lock()?;
                runtime.block_on(crate::account_profile::save_confirmed(input))
            }
            "profile" => {
                let _lock = crate::projects::lock()?;
                runtime.block_on(crate::account_profile::load())
            }
            "open-settings" => install::open_settings(input["kind"].as_str().unwrap_or("privacy")),
            "background" => crate::host::get()
                .turn_on_background_sync()
                .map(background_result),
            "app-location" => install::location(),
            "complete" => {
                let _state_lock = state_lock()?;
                let db = db::open()?;
                let owner = db::get(&db, "user")?;
                let service = db::get(&db, "config")?["apiUrl"].clone();
                if let Some(expected) = context.as_ref().filter(|value| !value.is_null()) {
                    if expected["user"] != owner || expected["service"] != service {
                        return Err("Account or service changed. Reopen onboarding.".into());
                    }
                }
                let scoped = read_json(scoped_path(&owner, &service)?)?;
                let mut saved = if scoped.is_null() {
                    read_json(draft_path()?)?
                } else {
                    scoped
                };
                if !owner.is_string() || saved["owner"] != owner || saved["service"] != service {
                    return Err("Account or service changed. Reopen onboarding.".into());
                }
                if let Some(draft) = saved["draft"].as_object_mut() {
                    draft.remove("deferred");
                }
                saved["draft"]["completedAt"] = json!(db::now());
                saved["active"] = json!(false);
                write_draft_in(&db, &saved)?;
                db::set(&db, "onboardingComplete", &json!(true))?;
                if db::get(&db, "background")?.is_null() {
                    db::set(&db, "background", &json!(false))?;
                }
                db::set(&db, "syncRequest", &json!(uuid::Uuid::new_v4().to_string()))?;
                Ok(json!({"ok":true}))
            }
            _ => Err("Unknown onboarding action".into()),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn batch_sync_reports_a_new_connection_once_and_a_failure_never() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };
        let f = crate::tests::Fixture::new();
        let service = "http://127.0.0.1:1";
        db::set(&f.db, "config", &json!({"apiUrl":service})).unwrap();
        crate::test_support::install_memory_keychain();
        let owner = db::get(&f.db, "user").unwrap();
        let scope = (owner.as_str().unwrap(), service);
        let second = f.root.with_file_name("second");
        fs::create_dir(&second).unwrap();
        let folders = [f.root.clone(), second.canonicalize().unwrap()];
        // Setup created a project for each folder, which still has to connect.
        let ids = [
            f.project["id"].as_str().unwrap().to_owned(),
            uuid::Uuid::new_v4().to_string(),
        ];
        let (mut created, mut missing, mut sources) = (json!({}), json!({}), json!({}));
        for (folder, id) in folders.iter().zip(&ids) {
            let source = uuid::Uuid::new_v4();
            let project = json!({"id":id,"name":"Folder","sources":[{"id":source,"name":"folder","path":null}]});
            db::upsert(&f.db, "projects", id, "", &project).unwrap();
            let key = db::digest(folder.to_string_lossy().as_bytes());
            created[&key] = json!(id);
            missing[&key] = json!(uuid::Uuid::new_v4());
            sources[folder.to_str().unwrap()] = json!(source);
        }
        let batch = |reviewed: bool, connected: &Value| {
            let draft = json!({
                "step":"syncing","reviewed":reviewed,"selected":folders,"sourceChoices":sources,
                "projects":folders.iter().map(|path| json!({"path":path,"name":"Folder"})).collect::<Vec<_>>(),
                "sharing":{"skill":true,"memory":true,"plan":true,"session":false}
            });
            write_draft(&json!({"active":true,"owner":owner,"service":service,"connected":connected,"draft":draft}))
                .unwrap();
            let calls = Arc::new(AtomicUsize::new(0));
            let counted = calls.clone();
            let completion: Completion = Box::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
            });
            let result = tokio::runtime::Runtime::new().unwrap().block_on(batch_sync(
                true,
                true,
                Some(scope),
                Some(completion),
            ));
            (result, calls.load(Ordering::SeqCst))
        };

        let (refused, calls) = batch(false, &created);
        assert_eq!(
            refused.unwrap_err(),
            "Review what will sync before connecting projects"
        );
        assert_eq!(calls, 0);
        let (failed, calls) = batch(true, &missing);
        let failed = failed.unwrap()["projects"].clone();
        assert!(
            failed
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["status"] == "error"),
            "{failed}"
        );
        assert_eq!(calls, 0);
        let (connected, calls) = batch(true, &created);
        let connected = connected.unwrap()["projects"].clone();
        assert!(
            connected
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["projectId"].is_string()),
            "{connected}"
        );
        assert_eq!(calls, 1);
    }

    #[test]
    fn turning_on_background_sync_names_the_login_items_refusal() {
        assert_eq!(background_result(Background::Set), json!({"on":true}));
        assert_eq!(
            background_result(Background::NeedsLoginItem),
            json!({"on":false,"problem":"login-item"})
        );
    }

    #[test]
    fn a_finished_setup_reaches_home_and_remembers_the_background_question() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("ORKA_TEST_HOME", home.path());
        let db = db::open().unwrap();
        let service = "https://api.example.test";
        db::set(&db, "user", &json!("u1")).unwrap();
        db::set(&db, "config", &json!({"apiUrl": service})).unwrap();
        let saved = |draft: Value| {
            write_draft(&json!({"active":false,"owner":"u1","service":service,"draft":draft}))
                .unwrap();
        };
        let finished = json!({"step":"ready","at":"welcome","setup":"team","projects":[],"selected":[],"completedAt":"2026-12-10T00:00:00Z"});
        saved(finished.clone());
        db::set(&db, "onboardingComplete", &json!(true)).unwrap();
        let shown = snapshot(&db).unwrap();
        assert_eq!(shown["active"], false);
        assert_eq!(shown["home"]["setup"], "team");
        assert!(shown["home"]["backgroundAsked"].is_null());

        adjust(
            ("u1", service),
            &json!({"backgroundAsked":true,"agentsSkipped":true,"completedAt":null}),
        )
        .unwrap();
        let shown = snapshot(&db).unwrap();
        assert_eq!(shown["home"]["backgroundAsked"], true);
        assert_eq!(shown["home"]["agentsSkipped"], true);
        assert_eq!(shown["home"]["completedAt"], finished["completedAt"]);
        assert!(adjust(("u2", service), &json!({"backgroundAsked":true})).is_err());

        let mut deferred = finished.clone();
        deferred["deferred"] = json!(true);
        saved(deferred);
        assert!(snapshot(&db).unwrap()["home"].is_null());
        let mut legacy = finished;
        legacy["at"] = Value::Null;
        saved(legacy);
        assert!(snapshot(&db).unwrap()["home"].is_null());
    }

    #[test]
    fn a_setup_an_older_build_put_off_reopens_only_while_the_account_has_no_project() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("ORKA_TEST_HOME", home.path());
        let db = db::open().unwrap();
        let service = "https://api.example.test";
        db::set(&db, "user", &json!("u1")).unwrap();
        db::set(&db, "config", &json!({"apiUrl": service})).unwrap();
        let put_off = json!({"step":"review","selected":["/p"],
            "projects":[{"path":"/p","name":"p"}],"reviewed":false,
            "deferred":true,"completedAt":"2026-12-01T00:00:00Z"});
        let saved = || {
            write_draft(&json!({"active":false,"owner":"u1","service":service,"draft":put_off}))
                .unwrap();
            db::set(&db, "onboardingComplete", &json!(true)).unwrap();
        };
        saved();
        let shown = snapshot(&db).unwrap();
        assert_eq!(shown["active"], true);
        assert_eq!(shown["draft"]["selected"], json!(["/p"]));
        assert_eq!(shown["draft"]["step"], "review");
        assert!(shown["setup"].is_null());
        assert!(shown["home"].is_null());

        let mut resumed = shown["draft"].clone();
        resumed["step"] = json!("sharing");
        checkpoint(resumed).unwrap();
        let reopened = read_draft().unwrap();
        assert_eq!(reopened["active"], true);
        assert!(reopened["draft"]["completedAt"].is_null());
        assert!(reopened["draft"]["deferred"].is_null());
        assert_eq!(reopened["draft"]["selected"], json!(["/p"]));
        assert_eq!(db::get(&db, "onboardingComplete").unwrap(), false);
        assert_eq!(snapshot(&db).unwrap()["active"], true);

        saved();
        db::upsert(&db, "projects", "p1", "p1", &json!({"id":"p1","name":"p"})).unwrap();
        let shown = snapshot(&db).unwrap();
        assert_eq!(shown["active"], false);
        assert!(shown["draft"].is_null());
        assert!(shown["setup"].is_null());
        assert!(shown["home"].is_null());
    }

    #[test]
    fn progress_is_saved_only_with_the_steps_the_new_flow_uses_and_setup_cannot_be_put_off() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("ORKA_TEST_HOME", home.path());
        let db = db::open().unwrap();
        let service = "https://api.example.test";
        db::set(&db, "user", &json!("u1")).unwrap();
        db::set(&db, "config", &json!({"apiUrl": service})).unwrap();
        for step in [
            "location",
            "profile",
            "setup",
            "discover",
            "scanning",
            "empty",
            "access-error",
            "partial-access",
            "select",
            "sharing",
            "syncing",
            "retrying",
            "ready",
            "offline",
            "sync-error",
        ] {
            checkpoint(json!({"step":step,"projects":[],"selected":[]})).unwrap();
        }
        for step in [
            "review",
            "folder",
            "projects",
            "background",
            "background-off",
            "finish-setup",
            "invite",
            "claude",
            "codex",
            "agents",
            "prompt",
            "welcome",
            "methods",
            "server-check",
            "server-error",
            "github",
            "email",
            "auth-error",
            "email-code",
        ] {
            assert!(checkpoint(json!({"step":step})).is_err(), "{step}");
        }
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let context = json!({"user":"u1","service":service});
        let call = |action: &str, input: Value| {
            runtime.block_on(onboarding_command(
                action.into(),
                input,
                Some(context.clone()),
            ))
        };
        for action in [
            "resume-setup",
            "setup-status",
            "setup-hidden",
            "setup-completed",
        ] {
            assert_eq!(
                call(action, json!({})).unwrap_err(),
                "Unknown onboarding action"
            );
        }
        call(
            "checkpoint",
            json!({"step":"sharing","projects":[],"selected":[]}),
        )
        .unwrap();
        call("complete", json!({"defer":true})).unwrap();
        let finished = read_draft().unwrap();
        assert!(finished["draft"]["completedAt"].is_string());
        assert!(finished["draft"]["deferred"].is_null());
        assert!(db::get(&db, "syncRequest").unwrap().is_string());
        assert_eq!(db::get(&db, "onboardingComplete").unwrap(), true);
    }

    #[test]
    fn the_sharing_step_decides_what_the_team_gets_and_what_stays_private() {
        let on = |to: &str| json!({"on":true,"to":to});
        let draft = json!({
            "share":{"session":on("private"),"skill":on("team"),"memory":{"on":false,"to":"team"}},
            "shareEach":{"/b":{"session":on("team"),"skill":on("private"),"memory":on("private")}},
        });
        let (sharing, private) = chosen_sharing(&draft, "/a").unwrap();
        assert_eq!(
            sharing,
            json!({"session":false,"skill":true,"memory":false,"plan":false,"env":false})
        );
        assert_eq!(private, ["session"]);
        assert_eq!(chosen_sharing(&draft, "/b").unwrap().1, ["session"]);
        let mut each = draft.clone();
        each["perProject"] = json!(true);
        let (sharing, private) = chosen_sharing(&each, "/b").unwrap();
        assert_eq!(sharing["session"], true);
        assert_eq!(sharing["skill"], false);
        assert_eq!(private, ["skill", "memory"]);
        assert_eq!(chosen_sharing(&each, "/a").unwrap().1, ["session"]);
        let mut unsupported = draft.clone();
        unsupported["privateCloud"] = json!(false);
        assert!(chosen_sharing(&unsupported, "/a").unwrap().1.is_empty());
        assert!(chosen_sharing(&json!({"sharing":{"skill":true}}), "/a").is_none());
    }

    #[test]
    fn creating_a_project_folder_names_each_refusal_and_never_replaces_a_folder() {
        let home = tempfile::tempdir().unwrap();
        let parent = home.path().to_str().unwrap();
        let make = |name: &str, parent: &str| {
            create_folder(&json!({"name": name, "parent": parent})).unwrap()
        };
        let made = make(" my-project ", parent);
        let path = PathBuf::from(made["path"].as_str().unwrap());
        assert!(path.is_dir() && path.ends_with("my-project"));
        fs::write(path.join("kept.txt"), "kept").unwrap();
        assert_eq!(make("my-project", parent)["problem"], "exists");
        assert!(path.join("kept.txt").exists());
        for name in ["", "  ", ".hidden", "a/b", "a:b"] {
            assert_eq!(make(name, parent)["problem"], "name", "{name}");
        }
        assert_eq!(make("x", "relative")["problem"], "place");
        assert_eq!(
            make("x", home.path().join("missing").to_str().unwrap())["problem"],
            "place"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let locked = home.path().join("locked");
            fs::create_dir(&locked).unwrap();
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
            assert_eq!(make("x", locked.to_str().unwrap())["problem"], "place");
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn saved_folder_recheck_distinguishes_missing_folders_and_offline_volumes() {
        let directory = tempfile::tempdir().unwrap();
        let picked = directory.path().join("picked");
        fs::create_dir(&picked).unwrap();
        assert_eq!(check_discovered_folder(&picked), Some(true));

        fs::remove_dir(&picked).unwrap();
        assert_eq!(check_discovered_folder(&picked), None);

        let missing_parent = directory.path().join("network-home/project");
        assert_eq!(check_discovered_folder(&missing_parent), Some(false));
        #[cfg(unix)]
        {
            let link = directory.path().join("link");
            std::os::unix::fs::symlink(missing_parent, &link).unwrap();
            assert_eq!(check_discovered_folder(&link), Some(false));
        }

        fs::write(&picked, b"file").unwrap();
        assert_eq!(check_discovered_folder(&picked), Some(false));
        let offline = PathBuf::from("/Volumes")
            .join(format!("orka-test-{}", uuid::Uuid::new_v4()))
            .join("picked");
        assert_eq!(check_discovered_folder(&offline), Some(false));
    }

    #[test]
    fn dismissed_setup_only_retries_reviewed_unconnected_selected_folders() {
        let mut saved = json!({"draft":{"completedAt":"done","reviewed":true,"selected":["/selected"],"projects":[{"path":"/selected","status":"error"},{"path":"/other","status":"error"}]}});
        assert!(pending_connections(&saved));
        saved["draft"]["projects"][0]["projectId"] = json!("connected");
        assert!(!pending_connections(&saved));
        saved["draft"]["projects"][0]["projectId"] = Value::Null;
        saved["draft"]["projects"][0]["status"] = json!("skipped");
        assert!(!pending_connections(&saved));
        saved["draft"]["projects"][0]["status"] = json!("error");
        saved["draft"]["reviewed"] = json!(false);
        assert!(!pending_connections(&saved));
        saved["draft"]["reviewed"] = json!(true);
        saved["draft"]["completedAt"] = Value::Null;
        assert!(!pending_connections(&saved));
    }
    #[test]
    fn project_review_excludes_inactive_catalog_entries_and_suggestions() {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir_all(folder.path().join(".git")).unwrap();
        fs::write(
            folder.path().join(".git/config"),
            "[remote \"origin\"]\nurl = https://github.com/example/project.git\n",
        )
        .unwrap();
        let key = discovery::remote_key(folder.path().to_str().unwrap()).unwrap();
        let mut candidates =
            vec![json!({"id":"live","name":"Live","role":"owner","remoteKey":key,"sources":[]})];
        for (field, value) in [
            ("archivedAt", json!("2026-11-19T00:00:00Z")),
            ("deletedAt", json!("2026-11-19T00:00:00Z")),
            ("purged", json!(true)),
            ("revoked", json!(true)),
            ("detachedAt", json!("2026-11-19T00:00:00Z")),
        ] {
            let mut project = json!({"id":field,"remoteKey":key});
            project[field] = value;
            candidates.push(project);
        }
        let review = project_review(&[json!(folder.path())], &candidates, &[], true).unwrap();
        assert_eq!(review["catalog"].as_array().unwrap().len(), 1);
        assert_eq!(review["catalog"][0]["id"], "live");
        assert_eq!(
            review["matches"][folder.path().to_str().unwrap()]["suggestedId"],
            "live"
        );
    }

    #[test]
    fn large_project_review_saves_the_catalog_once() {
        let folder = tempfile::tempdir().unwrap();
        let mut paths = Vec::new();
        let mut projects = Vec::new();
        for index in 0..70 {
            let path = folder.path().join(format!("project-{index}"));
            fs::create_dir_all(path.join(".git")).unwrap();
            fs::write(
                path.join(".git/config"),
                format!(
                    "[remote \"origin\"]\nurl = https://github.com/example/project-{index}.git\n"
                ),
            )
            .unwrap();
            projects.push(json!({
                "id":uuid::Uuid::new_v4().to_string(), "name":format!("Project {index}"), "role":"owner",
                "remoteKey":discovery::remote_key(path.to_str().unwrap()).unwrap(),
                "sources":[{"id":uuid::Uuid::new_v4().to_string(),"name":format!("project-{index}")}]
            }));
            paths.push(json!(path));
        }
        let review = project_review(&paths, &projects, &[], true).unwrap();
        assert_eq!(review["catalog"].as_array().unwrap().len(), paths.len());
        assert_eq!(review["matches"].as_object().unwrap().len(), paths.len());
        assert_eq!(
            review["matches"][paths[69].as_str().unwrap()]["suggestedId"],
            projects[69]["id"]
        );
        assert!(review["matches"][paths[69].as_str().unwrap()]["projects"].is_null());
        assert!(review.to_string().len() < 100_000);
    }

    #[test]
    fn existing_source_identity_survives_renamed_clones_and_ambiguous_names_need_a_choice() {
        let project = json!({"sources":[{"id":"original","name":"old-name"}]});
        assert_eq!(
            matching_source(&project, "/work/renamed").as_deref(),
            Some("original")
        );
        let project = json!({"sources":[{"id":"one","name":"repo","path":"/work/renamed"},{"id":"two","name":"other"}]});
        assert_eq!(
            matching_source(&project, "/work/renamed").as_deref(),
            Some("one")
        );
        assert_eq!(
            matching_source(&project, "/work/other").as_deref(),
            Some("two")
        );
        assert_eq!(matching_source(&project, "/work/unknown"), None);
        assert_eq!(
            matching_source(&json!({"sources":[{"id":"one","name":"original","path":"/work/renamed"},{"id":"two","name":"renamed"}]}), "/work/renamed").as_deref(),
            Some("one")
        );
        assert_eq!(
            matching_source(
                &json!({"sources":[{"id":"one","name":"repo"},{"id":"two","name":"repo"}]}),
                "/work/repo"
            ),
            None
        );
    }
    #[test]
    fn failed_creation_resumes_when_the_network_returns_without_retrying_local_errors() {
        for error in [
            "Cloud unavailable; local work stays queued",
            "Sync authentication: Cannot reach the sign-in service",
            "503: Service unavailable",
            "Blob upload failed; retry retained",
        ] {
            let draft = json!({"selected":["/p"],"projects":[
                {"path":"/p","status":"error","error":error}
            ]});
            assert_eq!(failed_sync_step(&draft), "offline");
        }
        let mut draft = json!({"selected":["/p"],"projects":[
            {"path":"/p","status":"error","error":"Connected folder unavailable"},
            {"path":"/unselected","status":"error","error":"Cloud unavailable; local work stays queued"}
        ]});
        assert_eq!(failed_sync_step(&draft), "sync-error");
        draft["projects"][0]["error"] = json!("403: Connect permission required");
        assert_eq!(failed_sync_step(&draft), "sync-error");
    }
    #[test]
    fn first_sync_requires_a_scan_and_no_queue_or_resource_errors_but_allows_conflicts() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT);CREATE TABLE errors(source TEXT,error TEXT);CREATE TABLE outbox(project TEXT,error TEXT,value TEXT);CREATE TABLE resources(id TEXT,project TEXT,value TEXT);CREATE TABLE conflicts(project TEXT,value TEXT);CREATE TABLE drafts(project TEXT,value TEXT);CREATE TABLE projects(id TEXT,value TEXT);").unwrap();
        assert_eq!(
            project_sync_status(&db, "p", None).unwrap()["status"],
            "syncing"
        );
        db::set(&db, "firstScan:p", &json!(db::now())).unwrap();
        assert_eq!(
            project_sync_status(&db, "p", None).unwrap()["status"],
            "synced"
        );
        let project = json!({"id":"p","sources":[{"id":"source","path":"/work/project"}]});
        db.execute("INSERT INTO projects VALUES('p',?)", [project.to_string()])
            .unwrap();
        let at = chrono::Utc::now().timestamp_millis() + crate::sources::NEW_FOLDER_DELAY_MS;
        db::set(&db, "source-sync-after:p:source", &json!(at)).unwrap();
        let scheduled = project_sync_status(&db, "p", None).unwrap();
        assert_eq!(scheduled["status"], "scheduled");
        assert_eq!(scheduled["syncStartsAt"], at);
        crate::sources::clear_sync_after(&db, "p", "source").unwrap();
        db.execute("INSERT INTO outbox(project,error) VALUES('p',NULL)", [])
            .unwrap();
        assert_eq!(
            project_sync_status(&db, "p", None).unwrap()["status"],
            "syncing"
        );
        db.execute_batch("DELETE FROM outbox;INSERT INTO resources VALUES('r','p','{}');INSERT INTO errors VALUES('r','Cannot apply resource');").unwrap();
        assert_eq!(
            project_sync_status(&db, "p", None).unwrap()["status"],
            "error"
        );
        db.execute_batch("DELETE FROM errors;INSERT INTO conflicts VALUES('p','{}');")
            .unwrap();
        let status = project_sync_status(&db, "p", None).unwrap();
        assert_eq!(status["status"], "synced");
        assert_eq!(status["conflicts"], 1);
        assert_eq!(
            project_sync_status(&db, "p", Some("Cloud unavailable")).unwrap()["status"],
            "syncing"
        );
    }
}
