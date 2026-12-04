use crate::{
    db::{self, Result},
    handoffs, local_resources, packages, projects, resource_commands,
    session_redaction::SessionRedactor,
    sync,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use uuid::Uuid;

const ITEMS: &str = "/v2/cloud/private-items";
const PREFERENCES: &str = "/v2/cloud/session-preferences";
const SNAPSHOT_CHANGED: &str = "This item changed. Review the updated copy before saving.";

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

fn file_bytes(file: &Value) -> Result<Vec<u8>> {
    packages::safe_relative(file["path"].as_str().ok_or("Missing item path")?)?;
    db::blob_read(file["hash"].as_str().ok_or("Missing item contents")?)
}

fn snapshot(input: &Value, bulk: bool) -> Result<Value> {
    let _guard = projects::lock()?;
    let db = db::open()?;
    let project = resource_commands::context(&db, input)?;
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
    if resource["projectId"] != project["id"]
        || resource["owner"] != input["accountId"]
        || resource["access"]["mode"] == "hidden"
        || resource["deleted"] == true
        || resource["oversizedLocalSession"].is_object()
    {
        return Err("This item is unavailable for Private Cloud.".into());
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
    let include_tools = kind == "session" && input["includeToolCalls"] == true;
    let content = match kind {
        "session" => {
            let provider = match resource["source"].as_str() {
                Some(provider @ ("codex" | "claude" | "pi")) => provider,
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
                    let (content, encoding) = match String::from_utf8(bytes) {
                        Ok(text) => {
                            if bulk {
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
        _ => return Err("This category is unavailable for Private Cloud.".into()),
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

pub(crate) async fn run(action: &str, input: &Value) -> Result<Value> {
    let owner = input["accountId"].as_str().ok_or("Sign in first")?;
    let origin = input["serviceOrigin"].as_str().ok_or("Choose a service")?;
    let mut body = snapshot(input, false)?;
    let bytes = serde_json::to_vec(&body).map_err(|error| error.to_string())?;
    let digest = db::digest(&bytes);
    let id = body["id"].as_str().ok_or("Missing item")?;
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
    resource_commands::context(&db::open()?, input)?;
    let saved = sync::api_at(
        owner,
        origin,
        "POST",
        &format!("{ITEMS}?metadata=1"),
        Some(&body),
    )
    .await;
    resource_commands::context(&db::open()?, input)?;
    saved.map(|record| json!({"id":record["id"],"revision":record["revision"]}))
}

const SETTINGS: &str = "/v2/cloud/private-cloud-settings";
const ACCOUNT_CHANGED: &str = "Account or service changed. Reopen Settings.";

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

fn discover_bulk_items(owner: &str, origin: &str) -> Result<(BTreeSet<(String, String)>, usize)> {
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
        for kind in ["memory", "plan", "session", "skill"] {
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

async fn saved_private_ids(owner: &str, origin: &str) -> Result<BTreeSet<String>> {
    let mut saved = BTreeSet::new();
    let mut cursor = String::new();
    loop {
        check_account(owner, origin)?;
        let query = reqwest::Url::parse_with_params(
            "https://localhost/",
            [("limit", "100"), ("cursor", cursor.as_str())],
        )
        .map_err(|_| "Invalid Private Cloud cursor")?
        .query()
        .unwrap_or_default()
        .to_owned();
        let page = sync::api_at(owner, origin, "GET", &format!("{ITEMS}?{query}"), None).await?;
        for item in page["items"]
            .as_array()
            .ok_or("Invalid Private Cloud list")?
        {
            if let Some(id) = item["id"].as_str() {
                saved.insert(id.to_owned());
            }
        }
        match page["nextCursor"].as_str() {
            Some(next) if !next.is_empty() && next != cursor => cursor = next.to_owned(),
            Some(_) => return Err("Invalid Private Cloud cursor".into()),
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
            sync::api_at(
                owner,
                origin,
                "PUT",
                SETTINGS,
                Some(&json!({"allowMcpRead": allow})),
            )
            .await
        } else {
            sync::api_at(owner, origin, "GET", SETTINGS, None).await
        };
        check_account(owner, origin)?;
        return result;
    }

    static BULK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = BULK
        .try_lock()
        .map_err(|_| "A Private Cloud save is already running.")?;
    let mut saved_ids = saved_private_ids(owner, origin).await?;
    let include_tools = preferences("cloud-session-preferences", owner, origin, None).await?
        ["includeToolCalls"]
        == true;
    let owner_scope = owner.to_owned();
    let origin_scope = origin.to_owned();
    let (items, scan_errors) = tauri::async_runtime::spawn_blocking(move || {
        discover_bulk_items(&owner_scope, &origin_scope)
    })
    .await
    .map_err(|error| error.to_string())??;
    let (mut saved, mut skipped, mut failed) = (0, 0, 0);
    for (project_id, id) in items {
        check_account(owner, origin)?;
        if saved_ids.contains(&id) {
            skipped += 1;
            continue;
        }
        let selection = json!({"accountId":owner,"serviceOrigin":origin,"projectId":project_id,"resourceId":id,"includeToolCalls":include_tools});
        let snapshot = tauri::async_runtime::spawn_blocking(move || snapshot(&selection, true))
            .await
            .map_err(|error| error.to_string())?;
        let Ok(snapshot) = snapshot else {
            failed += 1;
            continue;
        };
        let snapshot_id = snapshot["id"]
            .as_str()
            .ok_or("Missing Private Cloud item ID")?;
        if saved_ids.contains(snapshot_id) {
            skipped += 1;
            continue;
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
                saved_ids.insert(snapshot_id.to_owned());
                saved += 1;
            }
            // An existing copy, including a removed copy, wins over bulk creation.
            Err(error) if error.starts_with("409: Private cloud item changed") => skipped += 1,
            _ => failed += 1,
        }
    }
    check_account(owner, origin)?;
    Ok(json!({"saved":saved,"skipped":skipped,"failed":failed,"scanErrors":scan_errors}))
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
