use crate::{
    db::{self, Result},
    governance,
    host::Progress,
    indexer, packages, projects, sources, sync,
    sync_queue::{Priority, SyncQueue},
};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub(crate) fn context(db: &Connection, input: &Value) -> Result<Value> {
    let user = db::get(db, "user")?;
    let config = db::get(db, "config")?;
    let origin = input["serviceOrigin"]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or("Account or service changed. Reopen the item actions.")?;
    if !user.is_string()
        || input["accountId"] != user
        || Some(origin.trim_end_matches('/'))
            != config["apiUrl"].as_str().map(|v| v.trim_end_matches('/'))
    {
        return Err("Account or service changed. Reopen the item actions.".into());
    }
    let id = input["projectId"].as_str().ok_or("Choose a project")?;
    Uuid::parse_str(id).map_err(|_| "Invalid project")?;
    governance::project(db, id)
}

fn reading_resource(db: &Connection, project: &Value, input: &Value) -> Result<Value> {
    let id = input["resourceId"].as_str().ok_or("Choose an item")?;
    let resource = match crate::global_skills::local_skill(db, id)? {
        Some(resource) => resource,
        None => crate::local_resources::resource(db, id)?,
    };
    if resource["projectId"] != project["id"] || resource["deleted"] == true {
        return Err("This item is no longer available in this project.".into());
    }
    if resource["access"]["mode"] == "hidden" {
        return Err("This item is no longer available to you.".into());
    }
    Ok(resource)
}

fn source(project: &Value, resource: &Value) -> Result<Value> {
    let source = sources::registered(project, resource["sourceId"].as_str())?;
    if source["sourceId"] != resource["sourceId"] {
        return Err("The item's repository changed. Reopen the item actions.".into());
    }
    if source["path"].is_string() {
        sources::validate(&source)?;
    }
    Ok(source)
}

pub(crate) fn canonical_path(base: &Path, path: &Path) -> Result<PathBuf> {
    let relative = path
        .strip_prefix(base)
        .map_err(|_| "Item path is outside its source")?;
    if !relative.as_os_str().is_empty() {
        #[cfg(windows)]
        packages::portable_relative(relative)?;
        #[cfg(not(windows))]
        packages::safe_relative(&relative.to_string_lossy())?;
    }
    if fs::symlink_metadata(base)
        .map_err(|e| e.to_string())?
        .file_type()
        .is_symlink()
    {
        return Err("Symlinked item locations are unavailable".into());
    }
    let root = base.canonicalize().map_err(|e| e.to_string())?;
    let actual = path
        .canonicalize()
        .map_err(|_| "Item is not available on this Mac")?;
    if actual != root.join(relative) {
        return Err("Symlinked item locations are unavailable".into());
    }
    Ok(actual)
}

fn checked_paths(resource: &Value, source: &Value, binding: &Value) -> Result<Vec<PathBuf>> {
    let Some(root) = source["path"].as_str().map(Path::new) else {
        return Ok(vec![]);
    };
    if crate::pi_sessions::is_private_copy(binding) {
        let path = crate::pi_sessions::copy_location(binding)?;
        return canonical_path(&crate::pi_sessions::copy_directory()?, &path)
            .map(|path| vec![path]);
    }
    let raw = if resource["paths"].is_array() {
        &resource["paths"]
    } else {
        &binding["paths"]
    };
    let mut paths = Vec::new();
    for raw in raw.as_array().into_iter().flatten() {
        let mut path = PathBuf::from(raw.as_str().ok_or("Invalid item path")?);
        let base = match resource["kind"].as_str() {
            Some("session") => {
                if resource["source"] == "codex" {
                    if let Some(id) = binding["nativeId"]
                        .as_str()
                        .or(resource["nativeId"].as_str())
                    {
                        path = crate::history::current_path(&path, id)?;
                    }
                    crate::native::codex_home()?
                } else if resource["source"] == "pi" {
                    crate::pi_sessions::directory()?
                } else if resource["source"] == "opencode" {
                    crate::opencode_sessions::directory()?
                } else if resource["source"] == "antigravity" {
                    crate::antigravity_sessions::directory()?
                } else {
                    crate::native::claude_home()?
                }
            }
            Some("plan") => crate::plans::path_base(
                root,
                resource["source"].as_str().ok_or("Missing plan provider")?,
                &path,
            )?,
            Some("memory") if !path.starts_with(root) && resource["source"] == "claude" => {
                indexer::claude_memory_read_base(root, &path)?
            }
            Some("memory") if !path.starts_with(root) && resource["source"] == "codex" => {
                crate::native::codex_memory_stores(&crate::native::codex_home()?)
                    .into_iter()
                    .find(|store| path.starts_with(store))
                    .ok_or("Item path is outside its source")?
            }
            Some("memory" | "skill") => root.to_path_buf(),
            _ => return Err("This item has no supported local location".into()),
        };
        paths.push(canonical_path(&base, &path)?);
    }
    Ok(paths)
}

pub(crate) fn paths(db: &Connection, project: &Value, input: &Value) -> Result<Vec<PathBuf>> {
    if !input["resourceId"].is_string() {
        let source = sources::select(project, input["sourceId"].as_str())?;
        sources::validate(&source)?;
        let root = Path::new(
            source["path"]
                .as_str()
                .ok_or("Connect this source folder")?,
        );
        return Ok(vec![canonical_path(root, root)?]);
    }
    let resource = reading_resource(db, project, input)?;
    let source = source(project, &resource)?;
    let binding = indexer::binding(db, input["resourceId"].as_str().ok_or("Choose an item")?)?;
    let paths = checked_paths(&resource, &source, &binding)?;
    if paths.is_empty() {
        return Err("This item has no local file on this Mac.".into());
    }
    Ok(paths)
}

fn scope_identity(source: &Value) -> Value {
    json!({"sourceId":source["sourceId"],"path":source["path"],"folderIdentity":source["folderIdentity"],"repository":source["repository"],"repositoryRevision":source["repositoryRevision"]})
}

pub(crate) fn requires_delete_capability(project: &Value, resource: &Value) -> bool {
    resource["kind"] == "memory" || (resource["kind"] != "session" && project["governed"] != true)
}

pub(crate) fn check_delete_capability(
    project: &Value,
    resource: &Value,
    capabilities: &Value,
) -> Result<()> {
    if requires_delete_capability(project, resource) && capabilities["resourceDeletion"] != 1 {
        return Err("Update your Thencee service before deleting this shared item. This service cannot safely check the reviewed version yet.".into());
    }
    Ok(())
}

async fn require_delete_service(db: &Connection, project: &Value, input: &Value) -> Result<()> {
    let resource = governance::resource(db, input["resourceId"].as_str().ok_or("Choose an item")?)?;
    require_delete(db, project, &resource)?;
    if requires_delete_capability(project, &resource) {
        let config = db::get(db, "config")?;
        let capabilities = sync::api_at(
            input["accountId"].as_str().ok_or("Sign in required")?,
            config["apiUrl"].as_str().ok_or("Choose a service")?,
            "GET",
            "/v2/projects/capabilities",
            None,
        )
        .await
        .map_err(|error| {
            if error == "Cloud unavailable; local work stays queued" {
                "Connect to your Thencee service to review this deletion. Nothing has been queued."
                    .into()
            } else {
                error
            }
        })?;
        context(db, input)?;
        check_delete_capability(project, &resource, &capabilities)?;
    }
    Ok(())
}

fn require_delete(db: &Connection, project: &Value, resource: &Value) -> Result<()> {
    if resource["projectId"] != project["id"]
        || resource["deleted"] == true
        || resource["local"] == true
        || resource["localChanges"] == true
        || resource["revision"].as_u64().unwrap_or(0) == 0
    {
        return Err(
            "Only an accepted shared item can be deleted here. Review local changes first.".into(),
        );
    }
    if !matches!(
        resource["kind"].as_str(),
        Some("memory" | "skill" | "plan" | "session")
    ) {
        return Err("This item cannot be deleted here.".into());
    }
    if resource["kind"] == "memory"
        && (project["governed"] != true
            || resource["source"] != "shared"
            || governance::protected(resource))
    {
        return Err(
            "Remove project instructions or native memory through their reviewed source workflow."
                .into(),
        );
    }
    if project["rolePolicies"].is_object() {
        if project["role"] != "owner"
            && !(project["role"] == "admin" && resource["access"]["mode"] == "publish")
        {
            return Err(
                "Only the Owner or an Admin with write access can delete shared content.".into(),
            );
        }
    } else if (project["role"] != "owner" && resource["access"]["mode"] != "publish")
        || (resource["kind"] == "session" && resource["owner"] != db::get(db, "user")?)
    {
        return Err("You do not have permission to delete this shared item.".into());
    }
    Ok(())
}

fn deletion_state(db: &Connection, project: &Value, resource: &Value) -> Result<Value> {
    require_delete(db, project, resource)?;
    let reading = reading_resource(db, project, &json!({"resourceId":resource["resourceId"]}))?;
    let agent_snapshot = resource["kind"] == "session"
        && crate::agent_sessions::snapshot_source(&resource["source"]);
    if !agent_snapshot && (reading["local"] == true || reading["localChanges"] == true) {
        return Err(
            "This item has local changes. Review them before deleting the shared version.".into(),
        );
    }
    let source = source(project, resource)?;
    let id = resource["resourceId"].as_str().ok_or("Missing item")?;
    let mut binding = indexer::binding(db, id)?;
    if resource["kind"] == "session" && !agent_snapshot && reading["nativeId"].is_string() {
        if let Some(native) = crate::local_resources::native_binding(db, &reading)? {
            binding = native;
        }
    }
    let pending: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM outbox WHERE project=?1 AND (json_extract(value,'$.resource.resourceId')=?2 OR json_extract(value,'$.resourceId')=?2)) OR EXISTS(SELECT 1 FROM conflicts WHERE project=?1 AND json_extract(value,'$.resourceId')=?2) OR EXISTS(SELECT 1 FROM drafts WHERE project=?1 AND json_extract(value,'$.status') IN ('local','proposed') AND (json_extract(value,'$.resource.resourceId')=?2 OR json_extract(value,'$.submission.resource.resourceId')=?2))",rusqlite::params![project["id"].as_str(),id],|row|row.get(0)).map_err(|e|e.to_string())?;
    if pending
        || binding["needsCopy"] == true
        || binding["mirrorReview"] == true
        || !db::get(db, &format!("installation:{id}"))?.is_null()
    {
        return Err("Review this item's pending changes or conflicts before deleting it.".into());
    }
    let paths = if agent_snapshot {
        Vec::new()
    } else {
        checked_paths(resource, &source, &binding)?
    };
    if resource["kind"] == "memory" {
        let root = source["path"].as_str().map(Path::new);
        if paths.iter().any(|path| {
            root.is_none_or(|root| {
                path != &root
                    .join(".orka/memory/resources")
                    .join(id)
                    .join("content.md")
            })
        }) {
            return Err("Refresh this memory's shared installation before deleting it. Personal memory is kept.".into());
        }
    }
    if resource["kind"] == "session" && !agent_snapshot {
        if let Some(native_id) = binding["nativeId"].as_str() {
            if crate::native::active(
                db,
                native_id,
                resource["source"]
                    .as_str()
                    .ok_or("Missing session provider")?,
            ) {
                return Err("Close the native session before deleting it.".into());
            }
        }
    }
    let guards = if let Some(root) = source["path"]
        .as_str()
        .map(Path::new)
        .filter(|_| !paths.is_empty())
    {
        let guards = sync::live_hash(
            &binding,
            resource["kind"].as_str().ok_or("Missing category")?,
            root,
        )?;
        let base = indexer::local_manifest_hash(
            resource["kind"].as_str().unwrap_or_default(),
            &binding["base"]["files"],
        );
        if guards.iter().enumerate().any(|(i, hash)| {
            hash != &base
                && Some(hash.as_str())
                    != binding["guards"][i]
                        .as_str()
                        .or(binding["writeGuard"].as_str())
        }) {
            return Err(
                "This item has local changes. Review them before deleting the shared version."
                    .into(),
            );
        }
        guards
    } else {
        vec![]
    };
    Ok(json!({"source":scope_identity(&source),"paths":paths,"guards":guards,"binding":binding}))
}

pub(crate) fn preview_delete(db: &Connection, project: &Value, input: &Value) -> Result<Value> {
    let resource = governance::resource(db, input["resourceId"].as_str().ok_or("Choose an item")?)?;
    let state = deletion_state(db, project, &resource)?;
    let note = match resource["kind"].as_str() {
        Some("memory") => "Removes this memory from shared project context and its installed shared copies. Personal learned memory is kept. Previously exported copies are not recalled.",
        Some("skill") => "Removes this skill from shared project context and installed project skill folders on Macs that sync skills. The original global skill is kept. Local edits need review before removal.",
        Some("plan") => "Removes this plan from shared project context and materialized plan files on Macs that sync plans. An extracted plan's original session remains intact.",
        Some("session") if resource["source"] == "pi" => "Removes this snapshot from shared history. The original Pi session stays on its Mac.",
        Some("session") if resource["source"] == "opencode" => "Removes this snapshot from shared history. The original OpenCode session stays on its Mac.",
        Some("session") if resource["source"] == "antigravity" => "Removes this snapshot from shared history. The original Antigravity conversation stays on its Mac.",
        Some("session") => "Removes this session from shared history. Synced native copies may be archived in Codex or removed from Claude history. Active or locally changed sessions are preserved until reviewed.",
        _ => unreachable!(),
    };
    let token = Uuid::new_v4().to_string();
    let mut wire = json!({});
    for key in [
        "resourceId",
        "sourceId",
        "kind",
        "source",
        "logicalPath",
        "title",
        "memory",
        "contextSources",
    ] {
        if !resource[key].is_null() {
            wire[key] = resource[key].clone();
        }
    }
    wire["deleted"] = json!(true);
    wire["files"] = json!([]);
    let request = json!({"version":2,"id":Uuid::new_v4().to_string(),"projectId":project["id"],"deviceId":db::device(db)?,"baseRevision":resource["revision"],"resource":wire});
    let expires = chrono::Utc::now().timestamp() + 600;
    db::set(
        db,
        &format!("resource-delete:{token}"),
        &json!({"accountId":input["accountId"],"serviceOrigin":input["serviceOrigin"],"projectId":project["id"],"resourceId":resource["resourceId"],"resource":resource,"state":state,"request":request,"expires":expires}),
    )?;
    Ok(
        json!({"previewToken":token,"title":resource["title"],"kind":resource["kind"],"revision":resource["revision"],"snapshotHash":indexer::manifest_hash(&resource["files"]),"paths":state["paths"],"note":note,"expiresAt":expires}),
    )
}

pub(crate) fn delete_request(db: &Connection, project: &Value, input: &Value) -> Result<Value> {
    let token = input["previewToken"]
        .as_str()
        .ok_or("Review this deletion first")?;
    let preview = db::get(db, &format!("resource-delete:{token}"))?;
    for key in ["accountId", "serviceOrigin", "projectId", "resourceId"] {
        if preview[key] != input[key] {
            return Err("This deletion preview belongs to another item or account.".into());
        }
    }
    if preview["result"].is_object() {
        return Ok(preview);
    }
    if preview["expires"].as_i64().unwrap_or(0) < chrono::Utc::now().timestamp() {
        return Err("Deletion preview expired. Review the current item again.".into());
    }
    let current = governance::resource(db, input["resourceId"].as_str().ok_or("Choose an item")?)?;
    if current != preview["resource"] || deletion_state(db, project, &current)? != preview["state"]
    {
        return Err("The item or its local files changed. Review the deletion again.".into());
    }
    Ok(preview)
}

pub(crate) fn complete_delete(
    db: &Connection,
    input: &Value,
    preview: &Value,
    receipt: &Value,
) -> Result<Value> {
    let resource = &receipt["event"]["resource"];
    if resource["resourceId"] != input["resourceId"]
        || resource["projectId"] != input["projectId"]
        || resource["kind"] != preview["resource"]["kind"]
        || resource["sourceId"] != preview["resource"]["sourceId"]
        || resource["source"] != preview["resource"]["source"]
        || resource["logicalPath"] != preview["resource"]["logicalPath"]
        || resource["revision"].as_u64().unwrap_or(0)
            <= preview["resource"]["revision"].as_u64().unwrap_or(0)
        || (receipt["conflict"] == true && resource["deleted"] == true)
        || (receipt["conflict"] != true
            && (resource["deleted"] != true
                || !resource["files"].as_array().is_some_and(Vec::is_empty)))
    {
        return Err(
            "The service returned a different deletion result. Refresh the item before retrying."
                .into(),
        );
    }
    let result = json!({"status":if receipt["conflict"] == true {"conflict"} else {"deleted"},"resourceId":resource["resourceId"],"revision":resource["revision"],"requestId":preview["request"]["id"],"localRemoval":"sync_or_review","automaticSharingChanged":false});
    let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
    sync::apply_receipt_event(&tx, &receipt["event"])?;
    let mut saved = preview.clone();
    saved["result"] = result.clone();
    db::set(
        &tx,
        &format!(
            "resource-delete:{}",
            input["previewToken"].as_str().ok_or("Missing preview")?
        ),
        &saved,
    )?;
    SyncQueue::request(
        &tx,
        input["projectId"].as_str().ok_or("Missing project")?,
        Priority::User,
        "delete",
    )?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(result)
}

fn report_progress(progress: Option<&dyn Progress>, value: Value) {
    if let Some(progress) = progress {
        progress.report(value);
    }
}

async fn artifact_link(action: &str, input: &Value) -> Result<Value> {
    let db = db::open()?;
    let project = context(&db, input)?;
    let id = input["resourceId"].as_str().ok_or("Choose an item")?;
    let project_id = project["id"].as_str().ok_or("Choose a project")?;
    Uuid::parse_str(id).map_err(|_| "Invalid item")?;
    let resource = db::rows(
        &db,
        "SELECT value FROM resources WHERE project=? AND id=?",
        &[&project_id, &id],
    )?
    .into_iter()
    .next()
    .ok_or("This item has no shared snapshot.")?;
    let revision = resource["revision"].as_u64().unwrap_or(0);
    if !matches!(
        resource["kind"].as_str(),
        Some("skill" | "plan" | "session")
    ) || resource["deleted"] == true
        || resource["access"]["mode"] == "hidden"
        || revision == 0
        || input["revision"] != revision
    {
        return Err("Open the current shared snapshot before managing its public link.".into());
    }
    let owner = input["accountId"].as_str().ok_or("Sign in required")?;
    let origin = input["serviceOrigin"].as_str().ok_or("Choose a service")?;
    drop(db);
    let result = if action == "public-link-status" {
        let path = format!(
            "/v2/artifact-links?projectId={project_id}&resourceId={id}&revision={revision}"
        );
        sync::api_at(owner, origin, "GET", &path, None).await
    } else {
        let body = json!({
            "projectId":project_id, "resourceId":id, "revision":revision,
            "action":if action == "create-public-link" { "create" } else { "revoke" },
            "linkVersion":input["linkVersion"],
        });
        sync::api_at(owner, origin, "POST", "/v2/artifact-links", Some(&body)).await
    }
    .map_err(|error| {
        if error == "Cloud unavailable; local work stays queued" {
            "Couldn’t confirm the public link status. Reconnect and check again.".to_owned()
        } else {
            error
                .strip_prefix("403: ")
                .or_else(|| error.strip_prefix("404: "))
                .or_else(|| error.strip_prefix("409: "))
                .unwrap_or(&error)
                .to_owned()
        }
    })?;
    context(&db::open()?, input)?;
    Ok(result)
}

async fn run(action: &str, input: &Value, progress: Option<&dyn Progress>) -> Result<Value> {
    if matches!(action, "preview-private-cloud" | "save-private-cloud") {
        return crate::private_cloud::run(action, input).await;
    }
    if matches!(
        action,
        "public-link-status" | "create-public-link" | "revoke-public-link"
    ) {
        return artifact_link(action, input).await;
    }
    if action == "share" {
        {
            let _lock = projects::lock()?;
            let db = db::open()?;
            context(&db, input)?;
            let token = input["previewToken"]
                .as_str()
                .ok_or("Review this snapshot first")?;
            let preview = db::get(&db, &format!("share-preview:{token}"))?;
            if preview.is_null() {
                return Err("Prepare a fresh share preview before sending this item.".into());
            }
            for key in ["accountId", "serviceOrigin", "projectId"] {
                if preview[key] != input[key] {
                    return Err("This share preview belongs to another item or account.".into());
                }
            }
            if !input["resourceId"].is_string()
                || preview["desktopResourceId"] != input["resourceId"]
            {
                return Err("This share preview belongs to another item.".into());
            }
        }
        report_progress(progress, json!({"label":"Sharing reviewed snapshot"}));
        let receipt = crate::selective_sharing::command("share_selected", input).await?;
        if receipt["reason"] == "rejected" {
            return Err(receipt["error"]
                .as_str()
                .unwrap_or("The service rejected this snapshot.")
                .into());
        }
        return Ok(receipt);
    }
    let _lock = projects::lock()?;
    let db = db::open()?;
    let project = context(&db, input)?;
    match action {
        "preview-upload" => crate::upload_review::preview(&db, input).await,
        "retry-upload" => crate::upload_review::retry(&db, input).await,
        "keep-upload-local" => crate::upload_review::finish_memory_review(&db, input, true),
        "paths" | "reveal" => {
            let paths = paths(&db, &project, input)?;
            if action == "reveal" {
                crate::native::reveal_paths(&paths)?;
            }
            Ok(json!({"paths":paths}))
        }
        "preview-share" => {
            let resource = reading_resource(&db, &project, input)?;
            if resource["owner"] != input["accountId"] && resource["kind"] != "skill" {
                return Err("Copy this teammate's item before sharing a continuation.".into());
            }
            if resource["oversizedLocalSession"].is_object() {
                return Err(crate::history::SESSION_SIZE_ERROR.into());
            }
            let kind = resource["kind"].as_str().ok_or("Missing item category")?;
            report_progress(progress, json!({"label":"Checking local files"}));
            let report = |label: &str, path: Option<&Path>| {
                let detail = path
                    .and_then(|path| path.file_name())
                    .map(|name| name.to_string_lossy());
                report_progress(progress, json!({"label":label,"detail":detail}));
            };
            let discovered = indexer::discover_with_progress(&db, &project, kind, Some(&report))?;
            let local = discovered
                .into_iter()
                .find(|entry| {
                    entry["resource"]["resourceId"] == resource["resourceId"]
                        || (kind == "memory"
                            && crate::context_sharing::publication_id(
                                &db,
                                project["id"].as_str().unwrap_or(""),
                                &entry["resource"],
                            )
                            .is_ok_and(|id| resource["resourceId"] == id))
                })
                .ok_or("The local source is unavailable. Refresh the collection and try again.")?;
            let mut selected = input.clone();
            selected["kind"] = json!(kind);
            selected["resourceId"] = local["resource"]["resourceId"].clone();
            crate::selective_sharing::configure_team_preview(&mut selected).await;
            context(&db::open()?, input)?;
            let preview = crate::selective_sharing::preview_from_local_with_progress(
                &db,
                &project,
                &selected,
                &local,
                || {
                    report_progress(progress, json!({"label":"Preparing snapshot for review"}));
                },
            )?;
            let key = format!(
                "share-preview:{}",
                preview["previewToken"]
                    .as_str()
                    .ok_or("Missing share preview")?
            );
            let mut saved = db::get(&db, &key)?;
            saved["desktopResourceId"] = input["resourceId"].clone();
            db::set(&db, &key, &saved)?;
            let files = preview["files"].as_array().map_or(0, Vec::len);
            report_progress(
                progress,
                json!({"label":"Snapshot ready for review","completed":files,"total":files}),
            );
            Ok(preview)
        }
        "preview-delete" => {
            report_progress(progress, json!({"label":"Checking service permissions"}));
            require_delete_service(&db, &project, input).await?;
            preview_delete(&db, &project, input)
        }
        "delete" => {
            let preview = delete_request(&db, &project, input)?;
            if preview["result"].is_object() {
                return Ok(preview["result"].clone());
            }
            require_delete_service(&db, &project, input).await?;
            let preview = delete_request(&db, &project, input)?;
            let config = db::get(&db, "config")?;
            report_progress(
                progress,
                json!({"label":"Waiting for deletion confirmation"}),
            );
            let receipt = sync::api_at(input["accountId"].as_str().ok_or("Sign in required")?, config["apiUrl"].as_str().ok_or("Choose a service")?, "POST", "/v2/sync/push", Some(&preview["request"])).await.map_err(|error| if error == "Cloud unavailable; local work stays queued" { "The deletion could not be confirmed. Reconnect and retry this reviewed deletion; it has not been queued.".into() } else { error })?;
            context(&db, input)?;
            complete_delete(&db, input, &preview, &receipt)
        }
        _ => Err("Unknown item action".into()),
    }
}

pub(crate) async fn run_command(
    action: String,
    input: Value,
    on_progress: Option<Box<dyn Progress>>,
) -> Result<Value> {
    let label = match action.as_str() {
        "preview-share" => Some("Preparing snapshot review"),
        "preview-upload" => Some("Preparing upload review"),
        "retry-upload" => Some("Queuing reviewed upload"),
        "preview-delete" => Some("Preparing deletion review"),
        "share" => Some("Preparing to share snapshot"),
        "delete" => Some("Preparing reviewed deletion"),
        _ => None,
    };
    if let Some(label) = label {
        report_progress(on_progress.as_deref(), json!({"label":label}));
    }
    tokio::task::spawn_blocking(move || {
        tokio::runtime::Handle::current().block_on(run(&action, &input, on_progress.as_deref()))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_plan_and_resource_paths_use_native_separators() {
        let directory = tempfile::tempdir().unwrap();
        let base = directory.path();
        let nested = base.join("Project Notes");
        fs::create_dir(&nested).unwrap();
        let path = nested.join("Résumé.md");
        fs::write(&path, "# Plan\n").unwrap();

        assert!(crate::plans::check_path(base, &path).is_ok());
        assert_eq!(
            canonical_path(base, &path).unwrap(),
            path.canonicalize().unwrap()
        );
        let traversal = nested.join("..").join("Project Notes").join("Résumé.md");
        assert!(crate::plans::check_path(base, &traversal).is_err());
        assert!(canonical_path(base, &traversal).is_err());
    }
}
