use crate::{
    agent_sessions,
    db::{self, Result},
    handoffs, local_resources, packages, projects, resource_commands,
    session_redaction::SessionRedactor,
    sync,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};
use uuid::Uuid;

#[path = "private_capture.rs"]
pub(crate) mod capture;
#[path = "private_delivery.rs"]
pub(crate) mod delivery;

const ITEMS: &str = "/v2/cloud/private-items";
const FILED: &str = "/v2/cloud/private-items/projects";
const FILED_LIMIT: usize = 500;
const PREFERENCES: &str = "/v2/cloud/session-preferences";
const SNAPSHOT_CHANGED: &str = "This item changed. Review the updated copy before saving.";
const TEAM_ITEM: &str = "The team already has this item.";
/// A skill Orka installed from Only me items stays theirs: saving it here would
/// copy it into whichever account is signed in.
const DELIVERED: &str =
    "Thencee installed this skill from Only me items saved on another Mac, so it isn’t saved again from here.";
/// The next sync publishes the item for the first time, and the team's copy
/// then replaces an Only me copy saved now.
const WAITING: &str =
    "This item is waiting to be shared with your team. Once it’s shared, you can save a private copy.";
/// The account's Only me items as the service last listed them.
const LISTING: &str = "privateItems";
const LISTING_MINUTES: i64 = 15;

pub(crate) fn transcript(records: &[Value], provider: &str, include_tools: bool) -> Result<Value> {
    let mut turns = handoffs::transcript(records, include_tools)?;
    if !turns.iter().any(|turn| !turn.text.is_empty()) {
        return Err("This session has no readable conversation to save.".into());
    }
    for turn in &mut turns {
        turn.text = SessionRedactor::text(&turn.text);
        for tool in &mut turn.tools {
            tool.name = SessionRedactor::text(&tool.name);
            let input = SessionRedactor::text(&tool.input);
            let output = SessionRedactor::text(&tool.output);
            tool.input = SessionRedactor::text(
                &handoffs::cap(&input, handoffs::TOOL_INPUT_LIMIT, input.len()).0,
            );
            tool.output = SessionRedactor::text(
                &handoffs::cap(&output, handoffs::TOOL_OUTPUT_LIMIT, output.len()).0,
            );
        }
    }

    let turns: Vec<Value> = turns
        .into_iter()
        .map(|turn| {
            let mut value = json!({"role":turn.role,"text":turn.text});
            if !turn.tools.is_empty() {
                value["tools"] = json!(turn.tools.into_iter().map(|tool| {
                    json!({"name":tool.name,"input":tool.input,"output":tool.output,"isError":tool.is_error})
                }).collect::<Vec<_>>());
            }
            value
        })
        .collect();

    Ok(json!({
        "format":"orka-transcript-v1",
        "provider":provider,
        "turns":turns,
        "includeToolCalls":include_tools
    }))
}

/// The IDs an item can be shared under: its own and, for a memory, the one
/// Share with team… and governed projects publish it as.
fn team_ids(db: &Connection, project: &str, resource: &Value) -> Result<String> {
    let id = resource["resourceId"].as_str().ok_or("Missing item")?;
    let published = crate::context_sharing::publication_id(db, project, resource)?;
    Ok(json!([id, published]).to_string())
}

/// Whether the team holds the signed-in account's own copy of an item under the
/// ID automatic sharing updates: a memory's publication ID in a governed
/// project, and the item's own ID otherwise. A teammate's item under the same ID
/// doesn't count.
pub(crate) fn team_has(db: &Connection, project: &Value, resource: &Value) -> Result<bool> {
    let user = db::get(db, "user")?;
    let Some(user) = user.as_str() else {
        return Ok(false);
    };
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    let id = if project["governed"] == true {
        crate::context_sharing::publication_id(db, project_id, resource)?
    } else {
        resource["resourceId"]
            .as_str()
            .ok_or("Missing item")?
            .to_owned()
    };
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM resources WHERE project=?1 AND id=?2
            AND coalesce(json_extract(value,'$.revision'),0)>0
            AND coalesce(json_extract(value,'$.deleted'),0)=0 AND json_extract(value,'$.owner')=?3)",
        rusqlite::params![project_id, id, user],
        |row| row.get(0),
    )
    .map_err(|error| error.to_string())
}

/// Whether an item the team doesn't hold is on its way to it: an upload sync
/// still sends, a draft waiting for automatic sharing or a memory review, or
/// this account's request waiting for the Owner's approval. A request from
/// Share with team… leaves the outbox once sent, so the requests the last sync
/// listed show it.
pub(crate) fn waiting_to_share(db: &Connection, project: &Value, resource: &Value) -> Result<bool> {
    // Uploads of an item the team doesn't hold carry it in `resource`.
    if team_has(db, project, resource)? {
        return Ok(false);
    }
    let user = db::get(db, "user")?;
    let project = project["id"].as_str().ok_or("Missing project")?;
    let id = resource["resourceId"].as_str().ok_or("Missing item")?;
    db.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM outbox o WHERE o.project=?1
                AND json_extract(o.value,'$.resource.resourceId') IN (SELECT value FROM json_each(?3))
                AND {})
             OR EXISTS(SELECT 1 FROM drafts WHERE project=?1 AND json_extract(value,'$.resource.resourceId')=?4
                AND (json_extract(value,'$.status')='proposed'
                  OR (json_extract(value,'$.status')='local' AND json_extract(value,'$.submission') IS NULL
                    AND (json_extract(value,'$.automaticSharing')=1
                      OR json_extract(value,'$.memoryUploadReview')=1))))
             OR EXISTS(SELECT 1 FROM meta m, json_each(m.value) r WHERE m.key='requests:'||?1
                AND json_extract(r.value,'$.status')='pending' AND json_extract(r.value,'$.author')=?5
                AND json_extract(r.value,'$.resourceId') IN (SELECT value FROM json_each(?3)))",
            sync::UNSENT
        ),
        rusqlite::params![
            project,
            crate::memory_upload_review::LOCAL_REVIEW,
            team_ids(db, project, resource)?,
            id,
            user.as_str()
        ],
        |row| row.get(0),
    )
    .map_err(|error| error.to_string())
}

fn file_bytes(file: &Value) -> Result<Vec<u8>> {
    packages::safe_relative(file["path"].as_str().ok_or("Missing item path")?)?;
    db::blob_read(file["hash"].as_str().ok_or("Missing item contents")?)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SnapshotMode {
    Selected,
    Bulk,
    Automatic,
}

fn snapshot(input: &Value, mode: SnapshotMode) -> Result<Value> {
    let bulk = mode != SnapshotMode::Selected;
    let _guard = projects::lock()?;
    let db = db::open()?;
    let project = resource_commands::context(&db, input)?;
    if mode == SnapshotMode::Automatic && project["privateSaving"] == false {
        return Err(SAVING_OFF.into());
    }
    let id = input["resourceId"].as_str().ok_or("Choose an item")?;
    let id = Uuid::parse_str(id).map_err(|_| "Invalid item")?.to_string();
    let discovered_skill = if bulk {
        local_resources::discovered_skill(&db, &project, &id)?
    } else {
        None
    };
    let resource = match discovered_skill {
        Some(skill) => skill,
        None => local_resources::resource(&db, &id)?,
    };
    if bulk && resource["local"] != true
        || (mode == SnapshotMode::Automatic && team_has(&db, &project, &resource)?)
    {
        return Err(TEAM_ITEM.into());
    }
    let folders: Vec<PathBuf> = resource["paths"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|path| path.as_str().map(PathBuf::from))
        .collect();
    if resource["kind"] == "skill" && delivery::delivered_copy(&id, &folders)? {
        return Err(DELIVERED.into());
    }
    if resource["projectId"] != project["id"]
        || resource["owner"] != input["accountId"]
        || resource["access"]["mode"] == "hidden"
        || resource["deleted"] == true
        || resource["oversizedLocalSession"].is_object()
    {
        return Err("This item can’t be saved as Only me.".into());
    }
    if waiting_to_share(&db, &project, &resource)? {
        return Err(WAITING.into());
    }
    if bulk {
        let source = crate::sources::for_resource(&project, &resource)
            .ok_or("Connect this item's source folder to this Mac.")?;
        crate::sources::validate(&source)?;
    }
    let kind = resource["kind"].as_str().ok_or("Missing item category")?;
    let kind = if kind == "memory"
        && resource["logicalPath"]
            .as_str()
            .is_some_and(|path| path.starts_with("instructions/"))
    {
        "instructions"
    } else {
        kind
    };
    let include_tools = mode != SnapshotMode::Automatic
        && kind == "session"
        && input["includeToolCalls"] == true
        && resource["source"]
            .as_str()
            .is_some_and(agent_sessions::reads_tool_calls);
    let content = match kind {
        "session" => {
            let provider = match resource["source"].as_str() {
                Some(provider @ ("codex" | "claude" | "pi" | "opencode" | "antigravity")) => {
                    provider
                }
                _ => return Err("Unsupported session provider".into()),
            };
            let read = crate::session_forks::reading_resource(&db, &resource)?;
            transcript(&read.records()?, provider, include_tools)?
        }
        "skill" => {
            let files = resource["files"].as_array().ok_or("Missing skill files")?;
            let files: Vec<Value> = files
                .iter()
                .map(|file| {
                    let bytes = file_bytes(file)?;
                    if mode == SnapshotMode::Automatic {
                        SessionRedactor::check_upload(
                            file["path"].as_str().unwrap_or_default().as_bytes(),
                        )?;
                        // Also check readable credential tokens inside binary files.
                        SessionRedactor::check_upload(String::from_utf8_lossy(&bytes).as_bytes())?;
                    }
                    let (content, encoding) = match String::from_utf8(bytes) {
                        Ok(text) => {
                            if mode == SnapshotMode::Bulk {
                                SessionRedactor::check_upload(text.as_bytes())?;
                            }
                            (text, "utf8")
                        }
                        Err(error) => (STANDARD.encode(error.as_bytes()), "base64"),
                    };
                    Ok(json!({
                        "path":file["path"],"content":content,"encoding":encoding,
                        "executable":file["executable"] == true,
                    }))
                })
                .collect::<Result<_>>()?;
            json!({ "files": files })
        }
        "memory" | "instructions" | "plan" => {
            let files = resource["files"]
                .as_array()
                .ok_or("Missing item contents")?;
            let [file] = files.as_slice() else {
                return Err("Choose an item with one text file.".into());
            };
            let text = String::from_utf8(file_bytes(file)?).map_err(|_| "Item is not UTF-8")?;
            if bulk {
                SessionRedactor::check_upload(text.as_bytes())?;
            }
            json!({"text":text})
        }
        _ => return Err("This category can’t be saved as Only me.".into()),
    };
    let title = resource["title"]
        .as_str()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or("Untitled");
    let title: String = if kind == "session" {
        SessionRedactor::text(title)
    } else {
        title.to_owned()
    }
    .chars()
    .take(300)
    .collect();
    if mode == SnapshotMode::Automatic {
        SessionRedactor::check_upload(title.as_bytes())?;
        if kind == "session" {
            for turn in content["turns"].as_array().into_iter().flatten() {
                SessionRedactor::check_upload(
                    turn["text"].as_str().unwrap_or_default().as_bytes(),
                )?;
            }
        }
    }
    let id = if bulk {
        resource["resourceId"].as_str().ok_or("Missing item ID")?
    } else {
        id.as_str()
    };
    let mut body = json!({"id":id,"kind":kind,"title":title,"content":content});
    if include_tools && !bulk {
        body["toolDetailsConsent"] = json!("selected");
    }
    Ok(body)
}

/// The session source of a copy that only a newer service accepts. Services
/// accept OpenCode and Antigravity copies from the release that advertises
/// their snapshot capability.
fn needs_capability(body: &Value) -> Option<&str> {
    body["content"]["provider"]
        .as_str()
        .filter(|provider| matches!(*provider, "opencode" | "antigravity"))
}

/// What the service offers. A failed read stops the save: an item sent without
/// its project would skip the project's Owner switch.
async fn capabilities(owner: &str, origin: &str) -> Result<Value> {
    sync::api_at(owner, origin, "GET", "/v2/projects/capabilities", None).await
}

/// Whether the service files Only me items under a project. An earlier service
/// rejects the field.
fn one_space(capabilities: &Value) -> bool {
    capabilities["oneSpace"] == 1
}

fn outdated(sources: &str) -> String {
    format!(
        "This Thencee service doesn’t support Only me copies of {sources} sessions yet. Update the service and try again."
    )
}

pub(crate) async fn run(action: &str, input: &Value) -> Result<Value> {
    let owner = input["accountId"].as_str().ok_or("Sign in first")?;
    let origin = input["serviceOrigin"].as_str().ok_or("Choose a service")?;
    let mut body = snapshot(input, SnapshotMode::Selected)?;
    let needs = needs_capability(&body);
    // A preview asks only when the copy needs a newer service.
    let service = if action == "save-private-cloud" || needs.is_some() {
        match capabilities(owner, origin).await {
            // A service without the endpoint predates these sources too.
            Err(error) if needs.is_some() && error.starts_with("404:") => Value::Null,
            service => service?,
        }
    } else {
        Value::Null
    };
    if let Some(provider) = needs {
        if !agent_sessions::supported(provider, &service) {
            return Err(outdated(agent_sessions::name(provider)));
        }
    }
    let bytes = serde_json::to_vec(&body).map_err(|error| error.to_string())?;
    let digest = db::digest(&bytes);
    let id = body["id"].as_str().ok_or("Missing item")?.to_owned();
    if action == "preview-private-cloud" {
        let path = format!("{ITEMS}/{id}?metadata=1");
        let (revision, saved) = match sync::api_at(owner, origin, "GET", &path, None).await {
            Ok(record) if record["id"] == id => (
                record["revision"]
                    .as_u64()
                    .ok_or("Invalid cloud item revision")?,
                record["deleted"] != true,
            ),
            Ok(_) => return Err("Invalid cloud item response".into()),
            Err(error) if error.starts_with("404:") => (0, false),
            Err(error) => return Err(error),
        };
        resource_commands::context(&db::open()?, input)?;
        let file_names: Vec<_> = body["content"]["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|file| file["path"].as_str())
            .collect();
        return Ok(json!({
            "title":body["title"],"snapshotHash":digest,"expectedRevision":revision,
            "saved":saved,"bytes":bytes.len(),"files":file_names,
        }));
    }
    if input["snapshotHash"] != digest {
        return Err(SNAPSHOT_CHANGED.into());
    }
    body["expectedRevision"] = json!(input["expectedRevision"].as_u64().ok_or(SNAPSHOT_CHANGED)?);
    if one_space(&service) {
        body["projectId"] = input["projectId"].clone();
    }
    resource_commands::context(&db::open()?, input)?;
    let saved = sync::api_at(
        owner,
        origin,
        "POST",
        &format!("{ITEMS}?metadata=1"),
        Some(&body),
    )
    .await;
    let db = db::open()?;
    resource_commands::context(&db, input)?;
    if saved.as_ref().is_err_and(|error| error == SAVING_OFF) {
        let project = input["projectId"].as_str().ok_or("Choose a project")?;
        let _ = crate::governance::set_private_saving(&db, project, false);
    }
    let record = saved.map_err(refusal)?;
    remember(&db, owner, origin, &id)?;
    Ok(json!({"id":record["id"],"revision":record["revision"]}))
}

/// The refusal of a save into a project whose Owner turned Only me saving off.
/// This Mac learns of the switch from it before the next sync.
const SAVING_OFF: &str = "403: The project owner turned off Only me saving for this project";

/// A refused save in plain words. The service adds a code to access refusals.
fn refusal(error: String) -> String {
    let Some(reason) = error.strip_prefix("403: ") else {
        return error;
    };
    match reason.split_once(": ").map(|(code, _)| code) {
        Some("not_member") => "You’re no longer a member of this project.".into(),
        Some("project_archived") => "This project was archived.".into(),
        Some("project_deleted") => "This project was deleted.".into(),
        _ => reason.to_owned(),
    }
}

fn listing(db: &Connection, owner: &str, origin: &str) -> Result<Value> {
    let scope = json!([owner, origin.trim_end_matches('/')]);
    let listing = db::get(db, LISTING)?;
    Ok(if listing["scope"] == scope {
        listing
    } else {
        json!({"scope":scope,"ids":[]})
    })
}

/// Whether the signed-in account keeps an item as Only me, as the service last
/// listed its items or this Mac saved one since. Until a service that keeps
/// Only me items has listed them once, any item may be one of them. A skill
/// copy that delivery placed here, under the item's ID or in one of its
/// `folders`, stays Only me too, for whichever account or profile scans it.
pub(crate) fn kept_only_me(db: &Connection, id: &str, folders: &[PathBuf]) -> Result<bool> {
    if delivery::delivered_copy(id, folders)? {
        return Ok(true);
    }
    let (owner, config) = (db::get(db, "user")?, db::get(db, "config")?);
    let (Some(owner), Some(origin)) = (owner.as_str(), config["apiUrl"].as_str()) else {
        return Ok(false);
    };
    let listing = listing(db, owner, origin)?;
    if listing["oneSpace"] == true && listing["complete"] != true {
        return Ok(true);
    }
    Ok(listing["ids"]
        .as_array()
        .is_some_and(|ids| ids.iter().any(|known| known == id)))
}

/// Adds a saved item to the list, and notes when, so a listing that started
/// before the save keeps it.
fn remember(db: &Connection, owner: &str, origin: &str, id: &str) -> Result<()> {
    let mut listing = listing(db, owner, origin)?;
    let ids = listing["ids"]
        .as_array_mut()
        .ok_or("Invalid Only me list")?;
    if !ids.iter().any(|known| known == id) {
        ids.push(json!(id));
    }
    listing["savedAt"][id] = json!(db::now());
    db::set(db, LISTING, &listing)
}

/// IDs of the signed-in account's Only me items, for the Library.
pub(crate) fn saved(db: &Connection) -> Result<Value> {
    let (user, config) = (db::get(db, "user")?, db::get(db, "config")?);
    let (Some(owner), Some(origin)) = (user.as_str(), config["apiUrl"].as_str()) else {
        return Ok(json!([]));
    };
    Ok(listing(db, owner, origin)?["ids"].take())
}

/// Items saved before projects, grouped under the project that holds them on
/// this Mac. An item that no project or several projects hold stays unfiled.
fn unfiled(db: &Connection, items: &[Value]) -> Result<BTreeMap<String, Vec<String>>> {
    let ids: Vec<_> = items
        .iter()
        .filter(|item| item["projectId"].is_null())
        .filter_map(|item| item["id"].as_str())
        .collect();
    let mut holders: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for row in db::rows(
        db,
        &format!(
            "SELECT json_array(item, project) FROM (
               SELECT id AS item, project FROM local_resources
               UNION SELECT id, project FROM resources
               UNION SELECT json_extract(value,'$.resource.resourceId'), project FROM drafts)
             WHERE item IN (SELECT value FROM json_each(?1))
               AND project IN (SELECT id FROM projects WHERE {})",
            projects::ACTIVE
        ),
        &[&json!(ids).to_string()],
    )? {
        if let (Some(id), Some(project)) = (row[0].as_str(), row[1].as_str()) {
            holders
                .entry(id.to_owned())
                .or_default()
                .insert(project.to_owned());
        }
    }
    let mut projects: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (id, holders) in holders {
        let mut holders = holders.into_iter();
        if let (Some(project), None) = (holders.next(), holders.next()) {
            projects.entry(project).or_default().push(id);
        }
    }
    Ok(projects)
}

/// Refreshes this Mac's list of the account's Only me items, files the ones
/// saved before projects, on a service that files them, and delivers them. The
/// list is reused for a while between syncs. It also notes whether the service
/// keeps Only me items, so automatic sharing waits for their first listing.
pub(crate) async fn reconcile(
    db: &Connection,
    capabilities: &Value,
    owner: &str,
    origin: &str,
) -> Result<()> {
    let mut listing = listing(db, owner, origin)?;
    let one_space = capabilities["oneSpace"] == 1;
    if listing["oneSpace"] != one_space {
        listing["oneSpace"] = json!(one_space);
        db::set(db, LISTING, &listing)?;
    }
    if !one_space {
        return delivery::withdraw(owner, origin);
    }
    let last = listing["listedAt"]
        .as_str()
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok());
    // Automatic sharing waits for the first listing, so each sync tries until
    // one succeeds. After that, a failed listing waits as long as a successful
    // one before the next try, unless the connected folders changed since.
    let folders = delivery::folders(db)?;
    if listing["complete"] == true
        && listing["folders"] == folders
        && last.is_some_and(|at| {
            chrono::Utc::now().signed_duration_since(at)
                < chrono::Duration::minutes(LISTING_MINUTES)
        })
    {
        return Ok(());
    }
    let started = db::now();
    listing["listedAt"] = json!(started);
    listing["folders"] = folders;
    db::set(db, LISTING, &listing)?;
    let items = match saved_items(owner, origin).await {
        Ok(items) => items,
        Err(error) => {
            if delivery::refused(&error) {
                delivery::withdraw(owner, origin)?;
            }
            return Err(error);
        }
    };
    if crate::host::get().standalone_project().is_none() {
        for (project, ids) in unfiled(db, &items)? {
            for ids in ids.chunks(FILED_LIMIT) {
                // A project that refuses leaves its items in the personal space.
                let _ = sync::api_at(
                    owner,
                    origin,
                    "POST",
                    FILED,
                    Some(&json!({"projectId":project,"ids":ids})),
                )
                .await;
            }
        }
    }
    record_listing(db, owner, origin, &ids(&items), &started)?;
    let delivered = delivery::deliver(owner, origin, &items).await;
    if let Err(error) = &delivered {
        // The listing counts once its items are delivered, so the next sync
        // tries again when the service or the sign-in failed. A failure on
        // this Mac waits for the next listing, which listing sooner can't
        // fix. Automatic sharing knows the items meanwhile.
        if sync::temporary_service_failure(error)
            || sync::signed_out(error)
            || error == ACCOUNT_CHANGED
            || error == crate::host::CHECKOUT_CHANGED
        {
            relist(db)?;
        }
    }
    delivered
}

/// Has the next sync list the account's Only me items again.
fn relist(db: &Connection) -> Result<()> {
    let mut listing = db::get(db, LISTING)?;
    if listing["listedAt"].is_null() {
        return Ok(());
    }
    listing["listedAt"] = Value::Null;
    db::set(db, LISTING, &listing)
}

fn ids(items: &[Value]) -> BTreeSet<String> {
    items
        .iter()
        .filter_map(|item| item["id"].as_str().map(str::to_owned))
        .collect()
}

/// Records a complete listing that started at `started`. Items saved since
/// then stay listed.
fn record_listing(
    db: &Connection,
    owner: &str,
    origin: &str,
    ids: &BTreeSet<String>,
    started: &str,
) -> Result<()> {
    let mut listing = listing(db, owner, origin)?;
    let since = |at: &Value| at.as_str().is_some_and(|at| at >= started);
    let saved: serde_json::Map<String, Value> = listing["savedAt"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, at)| since(at))
        .map(|(id, at)| (id.clone(), at.clone()))
        .collect();
    let mut ids = ids.clone();
    ids.extend(saved.keys().cloned());
    listing["ids"] = json!(ids);
    listing["savedAt"] = json!(saved);
    listing["listedAt"] = json!(started);
    listing["complete"] = json!(true);
    db::set(db, LISTING, &listing)
}

const SETTINGS: &str = "/v2/cloud/private-cloud-settings";
const ACCOUNT_CHANGED: &str = "Account or service changed. Reopen Settings.";
static BULK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn check_account(owner: &str, origin: &str) -> Result<rusqlite::Connection> {
    let db = db::open()?;
    if db::get(&db, "user")? != owner
        || db::get(&db, "config")?["apiUrl"]
            .as_str()
            .map(|value| value.trim_end_matches('/'))
            != Some(origin.trim_end_matches('/'))
    {
        return Err(ACCOUNT_CHANGED.into());
    }
    Ok(db)
}

/// The kinds each project keeps in the private cloud without being asked.
const CHOSEN: &str = "privateKinds";

pub(crate) fn choose(db: &Connection, project: &str, kinds: &[&str]) -> Result<()> {
    let mut chosen = db::get(db, CHOSEN)?;
    if !chosen.is_object() {
        chosen = json!({});
    }
    if let Some(projects) = chosen.as_object_mut() {
        projects.insert(project.into(), json!(kinds));
    }
    db::set(db, CHOSEN, &chosen)
}

/// A project with a saved onboarding choice can further narrow what the
/// account's automatic capture settings allow.
pub(crate) fn onboarding_kinds(db: &Connection) -> Result<Value> {
    db::get(db, CHOSEN)
}

// Copies a user's explicit onboarding selections for these projects.
pub(crate) async fn save_onboarding_choices(
    owner: &str,
    origin: &str,
    projects: &[&str],
) -> Result<()> {
    let mut chosen = onboarding_kinds(&check_account(owner, origin)?)?;
    let Some(selected) = chosen.as_object_mut() else {
        return Ok(());
    };
    selected.retain(|project, kinds| {
        projects.contains(&project.as_str())
            && kinds.as_array().is_some_and(|kinds| !kinds.is_empty())
    });
    if selected.is_empty() {
        return Ok(());
    }
    let summary = save_items(owner, origin, Some(chosen)).await?;
    if summary["failed"].as_u64() != Some(0) || summary["scanErrors"].as_u64() != Some(0) {
        return Err("Some items could not be copied to the private cloud. Retry sync.".into());
    }
    Ok(())
}

fn discover_bulk_items(
    owner: &str,
    origin: &str,
    wanted: impl Fn(&str, &str) -> bool,
) -> Result<(BTreeSet<(String, String)>, usize)> {
    let _guard = projects::lock()?;
    let db = check_account(owner, origin)?;
    let mut items = BTreeSet::new();
    let mut scan_errors = 0;
    for project in db::rows(
        &db,
        &format!("SELECT value FROM projects WHERE {}", projects::ACTIVE),
        &[],
    )? {
        let Some(project_id) = project["id"].as_str() else {
            continue;
        };
        if project["privateSaving"] == false {
            continue;
        }
        for kind in ["memory", "plan", "session", "skill"]
            .into_iter()
            .filter(|kind| wanted(project_id, kind))
        {
            match crate::indexer::discover(&db, &project, kind) {
                Ok(entries) => {
                    for entry in entries {
                        if entry["owner"].is_string() && entry["owner"] != owner {
                            continue;
                        }
                        if let Some(id) = entry["resource"]["resourceId"].as_str() {
                            items.insert((project_id.to_owned(), id.to_owned()));
                        }
                    }
                }
                Err(_) => scan_errors += 1,
            }
        }
        let drafts = db::rows(
            &db,
            "SELECT value FROM drafts WHERE project=? AND json_extract(value,'$.resource.kind') IN ('memory','plan','session') AND json_extract(value,'$.status') IN ('local','proposed')",
            &[&project_id],
        )?;
        for draft in drafts {
            let resource = &draft["resource"];
            if resource["owner"] == owner
                && resource["kind"]
                    .as_str()
                    .is_some_and(|kind| wanted(project_id, kind))
                && crate::sources::for_resource(&project, resource).is_some()
            {
                if let Some(id) = resource["resourceId"].as_str() {
                    items.insert((project_id.to_owned(), id.to_owned()));
                }
            }
        }
    }
    Ok((items, scan_errors))
}

async fn saved_items(owner: &str, origin: &str) -> Result<Vec<Value>> {
    let mut saved = Vec::new();
    let mut cursor = String::new();
    loop {
        check_account(owner, origin)?;
        let query = reqwest::Url::parse_with_params(
            "https://localhost/",
            [("limit", "100"), ("cursor", cursor.as_str())],
        )
        .map_err(|_| "Invalid Only me list cursor")?
        .query()
        .unwrap_or_default()
        .to_owned();
        let mut page =
            sync::api_at(owner, origin, "GET", &format!("{ITEMS}?{query}"), None).await?;
        saved.append(page["items"].as_array_mut().ok_or("Invalid Only me list")?);
        match page["nextCursor"].as_str() {
            Some(next) if !next.is_empty() && next != cursor => cursor = next.to_owned(),
            Some(_) => return Err("Invalid Only me list cursor".into()),
            None => return Ok(saved),
        }
    }
}

pub(crate) async fn bulk_command(
    action: &str,
    owner: &str,
    origin: &str,
    input: Option<&Value>,
) -> Result<Value> {
    check_account(owner, origin)?;
    if action != "save-all-private-cloud" {
        let result = if action == "set-private-mcp-access" {
            let allow = input
                .and_then(|value| value["allowMcpRead"].as_bool())
                .ok_or("Choose whether to allow read-only MCP access")?;
            let result = sync::api_at(
                owner,
                origin,
                "PUT",
                SETTINGS,
                Some(&json!({"allowMcpRead": allow})),
            )
            .await;
            if result.is_ok() {
                let db = check_account(owner, origin)?;
                // A pause takes delivered memories out of prompts on this Mac
                // at once. Either way, the next sync delivers anew.
                delivery::set_paused(&db, !allow)?;
                relist(&db)?;
            }
            result
        } else {
            sync::api_at(owner, origin, "GET", SETTINGS, None).await
        };
        check_account(owner, origin)?;
        return result;
    }

    save_items(owner, origin, None).await
}

async fn save_items(owner: &str, origin: &str, chosen: Option<Value>) -> Result<Value> {
    let _guard = BULK.try_lock().map_err(|_| "A save is already running.")?;
    let started = db::now();
    let mut saved_ids = ids(&saved_items(owner, origin).await?);
    let service = capabilities(owner, origin).await?;
    if chosen.is_some() && !one_space(&service) {
        return Err("This server cannot save private items to a selected project. Update the server before retrying.".into());
    }
    let include_tools = preferences("cloud-session-preferences", owner, origin, None).await?
        ["includeToolCalls"]
        == true;
    let owner_scope = owner.to_owned();
    let origin_scope = origin.to_owned();
    let (items, scan_errors) = tokio::task::spawn_blocking(move || {
        discover_bulk_items(&owner_scope, &origin_scope, |project, kind| {
            chosen.as_ref().is_none_or(|projects| {
                projects[project]
                    .as_array()
                    .is_some_and(|kinds| kinds.iter().any(|value| value == kind))
            })
        })
    })
    .await
    .map_err(|error| error.to_string())??;
    let (mut saved, mut skipped, mut failed) = (0, 0, 0);
    let mut switched_off = BTreeSet::new();
    let mut outdated_sources = BTreeSet::new();
    for (project_id, id) in items {
        check_account(owner, origin)?;
        if saved_ids.contains(&id) || switched_off.contains(&project_id) {
            skipped += 1;
            continue;
        }
        let selection = json!({"accountId":owner,"serviceOrigin":origin,"projectId":project_id,"resourceId":id,"includeToolCalls":include_tools});
        let snapshot =
            tokio::task::spawn_blocking(move || snapshot(&selection, SnapshotMode::Bulk))
                .await
                .map_err(|error| error.to_string())?;
        let mut snapshot = match snapshot {
            Ok(snapshot) => snapshot,
            Err(error) => {
                if error == TEAM_ITEM || error == WAITING || error == DELIVERED {
                    skipped += 1;
                } else {
                    failed += 1;
                }
                continue;
            }
        };
        if let Some(provider) = needs_capability(&snapshot) {
            if !agent_sessions::supported(provider, &service) {
                outdated_sources.insert(agent_sessions::name(provider));
                skipped += 1;
                continue;
            }
        }
        let snapshot_id = snapshot["id"].as_str().ok_or("Missing item ID")?.to_owned();
        let snapshot_id = snapshot_id.as_str();
        if saved_ids.contains(snapshot_id) {
            skipped += 1;
            continue;
        }
        if one_space(&service) {
            snapshot["projectId"] = json!(project_id);
        }
        check_account(owner, origin)?;
        match sync::api_at(
            owner,
            origin,
            "POST",
            &format!("{ITEMS}?metadata=1"),
            Some(&snapshot),
        )
        .await
        {
            Ok(result) if result["id"] == snapshot_id => {
                // Listed at once, so a sync during the rest of the run leaves it out.
                remember(&check_account(owner, origin)?, owner, origin, snapshot_id)?;
                saved_ids.insert(snapshot_id.to_owned());
                saved += 1;
            }
            // An existing copy, including a removed copy, wins over bulk creation.
            Err(error) if error.starts_with("409: Private cloud item changed") => skipped += 1,
            // The Owner turned saving off since this Mac last synced. The
            // project's other items are skipped even if the local switch
            // can't be written; the next sync records it.
            Err(error) if error == SAVING_OFF => {
                let db = check_account(owner, origin)?;
                let _ = crate::governance::set_private_saving(&db, &project_id, false);
                switched_off.insert(project_id);
                skipped += 1;
            }
            _ => failed += 1,
        }
    }
    record_listing(
        &check_account(owner, origin)?,
        owner,
        origin,
        &saved_ids,
        &started,
    )?;
    let mut result =
        json!({"saved":saved,"skipped":skipped,"failed":failed,"scanErrors":scan_errors});
    if !outdated_sources.is_empty() {
        let sources = outdated_sources.into_iter().collect::<Vec<_>>();
        result["serviceUpdate"] = json!(outdated(&sources.join(" or ")));
    }
    Ok(result)
}

pub(crate) async fn preferences(
    action: &str,
    owner: &str,
    origin: &str,
    input: Option<&Value>,
) -> Result<Value> {
    let method = if action == "set-cloud-session-preferences" {
        if input
            .and_then(|value| value["includeToolCalls"].as_bool())
            .is_none()
        {
            return Err("Choose whether future cloud sessions include tool details.".into());
        }
        "PUT"
    } else {
        "GET"
    };
    sync::api_at(owner, origin, method, PREFERENCES, input).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_cloud_snapshot_omits_tools_by_default_and_scrubs_opted_in_text() {
        let records = [
            json!({"type":"user","message":{"role":"user","content":"Check the handler"}}),
            json!({"type":"assistant","message":{"role":"assistant","content":[
                {"type":"text","text":"Checking the handler"},
                {"type":"tool_use","id":"call-1","name":"Read","input":{"file":"auth.rs"}},
            ]}}),
            json!({"type":"user","message":{"role":"user","content":[
                {"type":"tool_result","tool_use_id":"call-1","content":"API_KEY=private-tool-secret\nread complete"},
            ]}}),
        ];
        let minimal = transcript(&records, "claude", false).unwrap();
        let complete = transcript(&records, "claude", true).unwrap();
        assert_eq!(minimal["turns"][0]["text"], "Check the handler");
        assert_eq!(minimal["turns"][1]["text"], "Checking the handler");
        assert!(minimal["turns"][1].get("tools").is_none());
        assert!(!minimal.to_string().contains("auth.rs"));
        assert_eq!(complete["turns"][1]["tools"][0]["name"], "Read");
        let joined = complete.to_string();
        assert!(joined.contains("read complete"));
        assert!(!joined.contains("private-tool-secret"));
    }
}
