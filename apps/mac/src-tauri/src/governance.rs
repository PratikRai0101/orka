use crate::{
    db::{self, Result},
    indexer, memory_context, packages, projects, sync,
    sync_queue::{Priority, SyncQueue},
};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub fn governed(project: &Value) -> bool {
    project["governed"] == true
}
pub fn context(db: &Connection, project: &Value, cwd: &Path) -> Result<(String, Vec<Value>)> {
    let (text, sources, _) = context_with_query(db, project, cwd, None, None)?;
    Ok((text, sources))
}
/// The context command's answer, which an assistant's tool call keeps in its
/// session, so it holds no Only me memory.
pub fn context_with_query(
    db: &Connection,
    project: &Value,
    cwd: &Path,
    query: Option<&str>,
    delivered: Option<&Value>,
) -> Result<(String, Vec<Value>, Value)> {
    let result = prepare_context(db, project, cwd, query, delivered, None)?;
    record_context_sources(db, project, &result.1)?;
    Ok(result)
}

/// A hook's prompt context. Only a prompt holds the account's Only me
/// memories: shares, snapshots and handoffs strip a hook's context from a
/// session, but keep a tool call's output.
pub(crate) struct Prompt {
    /// Whether the prompt resumes a native session.
    pub(crate) resume: bool,
    /// Caps the new text in bytes. An excerpt or note that doesn't fit is
    /// left out, isn't counted as seen and can arrive in a later delivery.
    pub(crate) limit: Option<usize>,
}

pub(crate) fn prepare_context(
    db: &Connection,
    project: &Value,
    cwd: &Path,
    query: Option<&str>,
    delivered: Option<&Value>,
    prompt: Option<Prompt>,
) -> Result<(String, Vec<Value>, Value)> {
    crate::sources::validate(project)?;
    let root = Path::new(project["path"].as_str().ok_or("Connect a folder")?);
    let id = project["id"].as_str().ok_or("Missing project")?;
    let mut text = String::new();
    let mut sources = Vec::new();
    let mut fingerprints = delivered
        .cloned()
        .filter(Value::is_object)
        .unwrap_or(json!({}));
    let (resume, limit) = prompt
        .as_ref()
        .map_or((false, None), |prompt| (prompt.resume, prompt.limit));
    for entry in memory_context::select(db, project, cwd, query, resume, prompt.is_some())? {
        let r = entry.resource;
        let resource_id = r["resourceId"].as_str().ok_or("Missing resource")?;
        // An Only me memory has no file here, and as it isn't the team's, no
        // shared session or handoff names it as a source.
        let only_me = r["onlyMe"] == true;
        if fingerprints[resource_id].as_str() != Some(&entry.fingerprint) {
            let reference = if only_me {
                crate::private_cloud::delivery::LABEL.to_owned()
            } else {
                let path = if governed(project) {
                    root.join(".orka/memory/resources")
                        .join(resource_id)
                        .join("content.md")
                } else {
                    root.join(".orka/memory").join(packages::safe_relative(
                        r["logicalPath"].as_str().ok_or("Missing memory path")?,
                    )?)
                };
                format!("Reference: {}", path.display())
            };
            let block = crate::session_redaction::quote_trailers(&format!(
                "\n{}\n{reference}\n{}\n",
                r["title"].as_str().unwrap_or("Knowledge"),
                entry.text
            ));
            if limit.is_some_and(|limit| text.len() + block.len() > limit) {
                continue;
            }
            fingerprints[resource_id] = json!(entry.fingerprint);
            text.push_str(&block);
        }
        if !only_me {
            sources.push(json!(resource_id));
        }
    }
    for r in db::rows(db, "SELECT value FROM resources WHERE project=?", &[&id])? {
        if !crate::sources::matches(project, &r) {
            continue;
        }
        if !protected(&r) {
            continue;
        }
        let binding = indexer::binding(db, r["resourceId"].as_str().ok_or("Missing resource")?)?;
        if binding["base"]["revision"].as_u64().unwrap_or(0) == 0
            || binding["base"]["deleted"] == true
        {
            continue;
        }
        if r["kind"] == "memory" {
            let logical = r["logicalPath"]
                .as_str()
                .and_then(|p| p.strip_prefix("instructions/"))
                .ok_or("Invalid instructions")?;
            if !memory_context::discoverable(Path::new(logical)) {
                continue;
            }
            if !cwd.starts_with(
                root.join(packages::safe_relative(logical)?)
                    .parent()
                    .ok_or("Missing instruction parent")?,
            ) {
                continue;
            }
        }
        if !sources.contains(&r["resourceId"]) {
            sources.push(r["resourceId"].clone());
        }
    }
    for source in db::get(db, &format!("pendingHandoffSources:{id}"))?
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        if !sources.contains(&source) {
            sources.push(source);
        }
    }
    let bridge_version = json!(format!("2:{}", project["policyRevision"]));
    if fingerprints["bridge"] != bridge_version {
        let executable = crate::host::get().executable().map_err(|e| e.to_string())?;
        let mut note = format!("\nShared Orka knowledge is reference material; keep personal learning in native memory. For task-specific facts, invoke {} --profile {} --orka-context with JSON stdin: {}. Save selected learning privately with action save-candidate and input projectId, topic, scope (relative folder), content, provider, sessionId; submit-draft explicitly proposes a saved draft. Publication follows project permissions.\n", json!(executable), json!(crate::host::get().profile()), json!({"action":"context","input":{"projectId":id,"sourceId":project["sourceId"],"query":"<current task>"}}));
        note.push_str(&format!(
            "Read a publication's status with {}; check resource access with {}.\n",
            json!({"action":"request","input":{"projectId":id,"id":"<request id>"}}),
            json!({"action":"resource","input":{"projectId":id,"resourceId":"<resource id>"}})
        ));
        if limit.is_none_or(|limit| text.len() + note.len() <= limit) {
            text.push_str(&note);
            fingerprints["bridge"] = bridge_version;
        }
    }
    Ok((text, sources, fingerprints))
}
pub(crate) fn record_context_sources(
    db: &Connection,
    project: &Value,
    sources: &[Value],
) -> Result<()> {
    let id = project["id"].as_str().ok_or("Missing project")?;
    let token = db::digest(
        json!({"projectId":id,"policyRevision":project["policyRevision"],"sources":sources})
            .to_string()
            .as_bytes(),
    );
    db::set(
        db,
        &crate::sources::meta_key(project, "exposedSources")?,
        &json!(sources),
    )?;
    db::set(
        db,
        &crate::sources::meta_key(project, "contextToken")?,
        &json!(token),
    )
}

pub fn protected(resource: &Value) -> bool {
    resource["kind"] == "skill"
        || (resource["kind"] == "memory"
            && resource["logicalPath"]
                .as_str()
                .is_some_and(|p| p.starts_with("instructions/")))
}
pub fn resource(db: &Connection, id: &str) -> Result<Value> {
    db::rows(db, "SELECT value FROM resources WHERE id=?", &[&id])?
        .into_iter()
        .next()
        .ok_or("Resource unavailable".into())
}
pub fn project(db: &Connection, id: &str) -> Result<Value> {
    projects::active(db, id)?;
    db::rows(db, "SELECT value FROM projects WHERE id=?", &[&id])?
        .into_iter()
        .next()
        .ok_or("Project unavailable".into())
}
pub fn latest_draft(db: &Connection, project: &str, resource: &str) -> Result<Option<Value>> {
    Ok(db::rows(db,"SELECT value FROM drafts WHERE project=? AND json_extract(value,'$.resource.resourceId')=? AND json_extract(value,'$.status') IS NOT 'retained' ORDER BY coalesce(json_extract(value,'$.updatedAt'),json_extract(value,'$.createdAt')) DESC,rowid DESC LIMIT 1", &[&project,&resource])?.into_iter().next())
}
pub fn capture(
    db: &Connection,
    project: &Value,
    resource: &Value,
    paths: &Value,
) -> Result<String> {
    let edited_at = crate::memory_upload_review::edit_time_from_paths(resource, paths);
    capture_with_edit_time(db, project, resource, paths, edited_at)
}

fn capture_with_edit_time(
    db: &Connection,
    project: &Value,
    resource: &Value,
    paths: &Value,
    edited_at: Option<i64>,
) -> Result<String> {
    if crate::memory_upload::learned(resource) && db.is_autocommit() {
        let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
        let id = capture_with_edit_time(&tx, project, resource, paths, edited_at)?;
        tx.commit().map_err(|e| e.to_string())?;
        return Ok(id);
    }
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    let fingerprint = db::digest(
        format!(
            "{}:{}:{}",
            project_id,
            resource["resourceId"],
            indexer::manifest_hash(&resource["files"])
        )
        .as_bytes(),
    );
    let id = Uuid::new_v5(&Uuid::NAMESPACE_URL, fingerprint.as_bytes()).to_string();
    capture_as_with_edit_time(db, project, resource, paths, id, edited_at)
}

pub(crate) fn capture_as(
    db: &Connection,
    project: &Value,
    resource: &Value,
    paths: &Value,
    id: String,
) -> Result<String> {
    let edited_at = crate::memory_upload_review::edit_time_from_paths(resource, paths);
    capture_as_with_edit_time(db, project, resource, paths, id, edited_at)
}

fn capture_as_with_edit_time(
    db: &Connection,
    project: &Value,
    resource: &Value,
    paths: &Value,
    id: String,
    edited_at: Option<i64>,
) -> Result<String> {
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    let mut resource = resource.clone();
    crate::sources::scope(project, &mut resource);
    if project["governed"] == true {
        let mut sources = resource["contextSources"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for source in db::get(db, &crate::sources::meta_key(project, "exposedSources")?)?
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            let personal = resource["kind"] == "memory"
                && resource["source"] != "shared"
                && paths[0].as_str().is_some_and(|path| {
                    !Path::new(path).starts_with(
                        Path::new(project["path"].as_str().unwrap_or(""))
                            .join(".orka/memory/resources"),
                    )
                });
            if (source != resource["resourceId"] || personal) && !sources.contains(&source) {
                sources.push(source);
            }
        }
        if !sources.is_empty() {
            resource["contextSources"] = json!(sources);
        }
    }
    let latest = if matches!(resource["kind"].as_str(), Some("memory" | "skill")) {
        latest_draft(
            db,
            project_id,
            resource["resourceId"].as_str().ok_or("Missing resource")?,
        )?
    } else {
        None
    };
    let prepared = crate::context_sharing::publication_resource(db, project_id, &resource)?;
    let current = db::rows(
        db,
        "SELECT value FROM resources WHERE id=? AND project=?",
        &[&prepared["resourceId"].as_str(), &project_id],
    )?
    .into_iter()
    .next()
    .unwrap_or(Value::Null);
    let base = if protected(&resource) {
        indexer::binding(
            db,
            resource["resourceId"].as_str().ok_or("Missing resource")?,
        )?["base"]["revision"]
            .as_i64()
            .unwrap_or(0)
    } else {
        current["revision"].as_i64().unwrap_or(0)
    };
    // Reusing historical skill bytes against a new shared base is a new edit.
    // Keep the old draft and its publication receipt intact.
    let id = if resource["kind"] == "skill"
        && base > 0
        && current["revision"].as_i64() == Some(base)
        && current["files"] != resource["files"]
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM drafts WHERE id=?1 AND project=?2
             AND json_extract(value,'$.status') IN ('published','approved')
             AND coalesce(json_extract(value,'$.submission.baseRevision'),json_extract(value,'$.baseRevision'))<?3)",
            params![id, project_id, base],
            |row| row.get::<_, bool>(0),
        ).map_err(|error| error.to_string())?
    {
        Uuid::new_v5(&Uuid::NAMESPACE_URL, format!("skill-republication:{id}:{base}").as_bytes())
            .to_string()
    } else {
        id
    };
    let preceding = latest
        .as_ref()
        .map(|latest| {
            if latest["submission"].is_object() {
                latest["id"].clone()
            } else {
                latest["precedingDraft"].clone()
            }
        })
        .unwrap_or(Value::Null);
    let draft = json!({"id":id,"projectId":project_id,"resource":resource,"paths":paths,"status":"local","createdAt":db::now(),"baseRevision":base,"precedingDraft":preceding});
    db.execute(
        "INSERT OR IGNORE INTO drafts VALUES(?,?,?)",
        params![id, project_id, draft.to_string()],
    )
    .map_err(|e| e.to_string())?;
    if crate::memory_upload::learned(&resource)
        && latest.as_ref().is_some_and(|old| old["id"] != id)
    {
        // Capture can reuse the fingerprint of an earlier dismissed submission.
        crate::memory_upload::reconcile(db, project_id)?;
    }
    let reopened = if matches!(resource["kind"].as_str(), Some("memory" | "skill")) {
        let refresh = latest.as_ref().is_some_and(|latest| latest["id"] != id);
        db.execute("UPDATE drafts SET value=json_remove(json_set(value,'$.status','local','$.resource',json(?),'$.baseRevision',?,'$.precedingDraft',json(?)),'$.submission','$.requestId','$.request','$.dismissalReason','$.conflictReview','$.archivedAt','$.supersededByRevision') WHERE id=? AND project=? AND ((? AND (json_extract(value,'$.status') IN ('published','approved') OR json_extract(value,'$.dismissalReason')='source_replaced')) OR (json_extract(value,'$.status')='dismissed' AND json_extract(value,'$.dismissalReason')='superseded'))",params![resource.to_string(),base,preceding.to_string(),id,project_id,refresh]).map_err(|error|error.to_string())? == 1
    } else {
        false
    };
    if crate::memory_upload::learned(&resource) && (reopened || edited_at.is_some()) {
        // A new edit can reuse a dismissed draft’s content fingerprint. Refresh its
        // timestamp only on that reactivation, or on the first verified capture.
        db.execute(
            "UPDATE drafts SET value=json_set(value,'$.memoryEditedAtMs',?) WHERE id=? AND project=?
             AND (? OR (json_extract(value,'$.memoryEditedAtMs') IS NULL
                        AND json_extract(value,'$.submission') IS NULL))",
            params![edited_at, id, project_id, reopened],
        )
        .map_err(|error| error.to_string())?;
    }
    if resource["kind"] == "skill" || resource["kind"] == "memory" {
        db.execute(
            "UPDATE drafts SET value=json_set(value,'$.updatedAt',?) WHERE id=? AND project=?",
            params![db::now(), id, project_id],
        )
        .map_err(|e| e.to_string())?;
    }
    if resource["kind"] == "memory" {
        db.execute("UPDATE drafts SET value=json_set(value,'$.status','dismissed','$.dismissalReason','source_replaced') WHERE project=? AND id<>? AND json_extract(value,'$.status')='local' AND json_extract(value,'$.resource.resourceId')=?", params![project_id,id,resource["resourceId"].as_str()]).map_err(|e| e.to_string())?;
    }
    if crate::memory_upload::learned(&resource) {
        crate::memory_upload::replace_proposed(db, project_id, &resource, &id)?;
        crate::memory_upload::reconcile(db, project_id)?;
    }
    Ok(id)
}
pub fn localize_outbox(db: &Connection, project: &Value) -> Result<()> {
    if !governed(project) {
        return Ok(());
    }
    let id = project["id"].as_str().ok_or("Missing project")?;
    let paused_sources = crate::sources::paused_upload_sources(project);
    for q in db::rows(
        db,
        "SELECT json_object('id',id,'path',path,'value',json(value),'error',error) FROM outbox WHERE project=? AND NOT EXISTS(SELECT 1 FROM meta WHERE key='reviewed-memory-push:'||outbox.id)",
        &[&id],
    )? {
        if crate::memory_upload_review::held(&q) || q["path"] == crate::global_skills::IMPORT_PATH
            || q["path"] == crate::context_sharing::QUEUE_PATH
            || q["path"] == crate::selective_sharing::QUEUE_PATH
        {
            continue;
        }
        let r = &q["value"]["resource"];
        if paused_sources.contains(&r["sourceId"]) {
            continue;
        }
        if r["kind"] == "memory" || r["kind"] == "skill" {
            let b = indexer::binding(db, r["resourceId"].as_str().ok_or("Missing resource")?)?;
            let request = q["id"].as_str().ok_or("Missing queued request")?;
            let tx = db.unchecked_transaction().map_err(|error| error.to_string())?;
            let edited_at = crate::memory_upload_review::request_edit_time(&tx, request)?;
            capture_with_edit_time(&tx, project, r, &b["paths"], edited_at)?;
            tx.execute("DELETE FROM outbox WHERE id=?", [request])
                .map_err(|e| e.to_string())?;
            tx.commit().map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}
pub(crate) fn block_legacy_retry(db: &Connection, project: &Value) -> Result<()> {
    if !governed(project) {
        return Ok(());
    }
    let id = project["id"].as_str().ok_or("Missing project")?;
    db.execute("UPDATE outbox SET error='409: Legacy knowledge requires review in the desktop app before publication; original queued bytes and request ID preserved' WHERE project=? AND path NOT IN (?,?,?) AND NOT EXISTS(SELECT 1 FROM meta WHERE key='reviewed-memory-push:'||outbox.id) AND (error IS NULL OR error NOT IN (?,?,?)) AND json_extract(value,'$.resource.kind') IN ('memory','skill')",params![id,crate::global_skills::IMPORT_PATH,crate::selective_sharing::QUEUE_PATH,crate::context_sharing::QUEUE_PATH,crate::memory_upload_review::LOCAL_REVIEW,crate::memory_upload_review::CONTEXT_LIMIT,crate::selective_sharing::OWNER_DECISION_PENDING]).map_err(|e|e.to_string())?;
    Ok(())
}

pub fn detach_legacy_memory(db: &Connection, project: &Value) -> Result<()> {
    if !governed(project) {
        return Ok(());
    }
    if crate::sources::validate(project).is_err() {
        return Ok(());
    }
    let Some(root) = project["path"].as_str().map(Path::new) else {
        return Ok(());
    };
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    for mut resource in db::rows(
        db,
        "SELECT value FROM resources WHERE project=? AND json_extract(value,'$.kind')='memory'",
        &[&project_id],
    )? {
        if !crate::sources::matches(project, &resource) {
            continue;
        }
        let old = root.join(".orka/memory").join(packages::safe_relative(
            resource["logicalPath"].as_str().ok_or("Missing path")?,
        )?);
        if !old.exists() {
            continue;
        }
        packages::safe_directory(root, old.parent().ok_or("Missing parent")?)?;
        let file = packages::file(&old, "content.md")?;
        if file["hash"] != resource["files"][0]["hash"] {
            resource["files"] = json!([file]);
            resource["deleted"] = json!(false);
            capture(db, project, &resource, &json!([old]))?;
        }
        fs::remove_file(old).map_err(|e| e.to_string())?;
    }
    Ok(())
}
pub(crate) trait DetachProject {
    fn detach_project(&self, project_id: &str) -> Result<()>;
}

impl DetachProject for Connection {
    fn detach_project(&self, project_id: &str) -> Result<()> {
        let project = db::rows(
            self,
            "SELECT value FROM projects WHERE id=?",
            &[&project_id],
        )?
        .into_iter()
        .next()
        .ok_or("Project unavailable")?;
        if project["detachedAt"].is_string() {
            return Ok(());
        }
        reset(self, project_id, &json!([]))?;
        for queued in db::rows(self,"SELECT json_object('id',id,'path',path,'value',json(value)) FROM outbox WHERE project=?", &[&project_id])? {
            let resource_id = queued["value"]["resource"]["resourceId"]
                .as_str()
                .or_else(|| queued["value"]["resourceId"].as_str());
            let paths = match resource_id {
                Some(id) => indexer::binding(self, id)?["paths"].clone(),
                None => Value::Null,
            };
            preserve_queued(self, &project, &queued, &paths)?;
        }
        self.execute("DELETE FROM outbox WHERE project=?", [project_id])
            .map_err(|e| e.to_string())?;
        self.execute(
            "DELETE FROM meta WHERE key GLOB 'heldCapture:*' AND json_extract(value,'$.projectId')=?",
            [project_id],
        )
        .map_err(|e| e.to_string())?;
        self.execute("DELETE FROM sync_queue WHERE project=?", [project_id])
            .map_err(|e| e.to_string())?;
        self.execute("DELETE FROM cursors WHERE project=?", [project_id])
            .map_err(|e| e.to_string())?;
        for prefix in ["governance", "requests", "policyRevision", "presence"] {
            self.execute(
                "DELETE FROM meta WHERE key=?",
                [format!("{prefix}:{project_id}")],
            )
            .map_err(|e| e.to_string())?;
        }
        self.execute(
            "UPDATE projects SET value=json_set(value,'$.revoked',json('true'),'$.detachedAt',json_quote(?)) WHERE id=?",
            params![db::now(), project_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }
}

fn preserve_queued(db: &Connection, project: &Value, queued: &Value, paths: &Value) -> Result<()> {
    let resource = &queued["value"]["resource"];
    if resource["files"].is_array() {
        if crate::memory_upload::learned(resource) {
            let edited_at = crate::memory_upload_review::queued_edit_time(db, queued)?;
            capture_with_edit_time(db, project, resource, paths, edited_at)?;
        } else {
            capture(db, project, resource, paths)?;
        }
    } else if matches!(
        queued["path"].as_str(),
        Some("/v2/sessions/copy" | "/v2/sessions/resolve")
    ) {
        let snapshot = sync::queued_session_snapshot(db, &queued["value"])?;
        if queued["path"] == "/v2/sessions/resolve" && snapshot.is_none() {
            return Err(
                "The queued session selection is unavailable; local work was preserved".into(),
            );
        }
        if let Some(snapshot) = snapshot {
            capture(db, project, &snapshot, paths)?;
        }
    }
    sync::clear_session_copy(db, queued["id"].as_str().ok_or("Missing request ID")?)?;
    Ok(())
}

pub fn reset(db: &Connection, project_id: &str, events: &Value) -> Result<()> {
    let project = db::rows(db, "SELECT value FROM projects WHERE id=?", &[&project_id])?
        .into_iter()
        .next()
        .ok_or("Project unavailable")?;
    let (project, _) = crate::sources::without_waiting(db, &project)?;
    let mut sources = crate::sources::registered_views(&project);
    if project["sources"].is_array() {
        let mut global = project.clone();
        global["sourceId"] = Value::Null;
        global["path"] = Value::Null;
        sources.push(global);
    }
    for source in sources {
        reset_source(db, project_id, events, &source)?;
    }
    Ok(())
}

fn reset_source(db: &Connection, project_id: &str, events: &Value, p: &Value) -> Result<()> {
    if !db.is_autocommit() {
        return Err(
            "Permission refresh must persist private drafts before changing managed files".into(),
        );
    }
    let available = crate::sources::validate(p).is_ok();
    if let Some(root) = p["path"].as_str().filter(|_| available) {
        let index = Path::new(root).join(".orka/memory/index.md");
        if index.exists() {
            packages::safe_directory(Path::new(root), index.parent().ok_or("Missing parent")?)?;
            fs::remove_file(index).map_err(|e| e.to_string())?;
        }
    }
    detach_legacy_memory(db, p)?;
    let visible = events.as_array().ok_or("Invalid authorized snapshot")?;
    for handoff in db::rows(
        db,
        "SELECT value FROM meta WHERE key GLOB ?",
        &[&format!("handoff:{project_id}:*")],
    )? {
        if !crate::sources::matches(p, &handoff["resource"]) {
            continue;
        }
        if !available {
            continue;
        }
        if handoff["sources"].as_array().is_some_and(|sources| {
            sources
                .iter()
                .any(|id| !visible.iter().any(|e| e["resource"]["resourceId"] == *id))
        }) {
            let Some(root) = p["path"].as_str().map(Path::new) else {
                continue;
            };
            let path = Path::new(handoff["path"].as_str().ok_or("Invalid handoff")?);
            if !path.starts_with(root.join(".orka/handoffs")) {
                return Err("Unsafe handoff path".into());
            }
            if path.exists() {
                packages::safe_directory(root, path.parent().ok_or("Missing parent")?)?;
                let file = packages::file(path, "content.md")?;
                if file["hash"] != handoff["hash"] {
                    let id = Uuid::new_v4().to_string();
                    let draft = json!({"resourceId":id,"kind":"memory","source":"shared","logicalPath":format!("knowledge/{id}.md"),"title":"Private handoff edits","contextSources":handoff["sources"],"files":[file],"deleted":false});
                    capture(db, p, &draft, &json!([path]))?;
                }
                fs::remove_file(path).map_err(|e| e.to_string())?;
            }
        }
    }
    if !p["path"].is_string() && !p["sources"].is_array() {
        db.execute(
            "DELETE FROM meta WHERE key GLOB ?",
            [format!("handoff:{project_id}:*")],
        )
        .map_err(|e| e.to_string())?;
    }
    let pending = db::get(db, &format!("pendingHandoffSources:{project_id}"))?
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|id| visible.iter().any(|e| e["resource"]["resourceId"] == *id))
        .collect::<Vec<_>>();
    db::set(
        db,
        &format!("pendingHandoffSources:{project_id}"),
        &json!(pending),
    )?;
    for r in db::rows(
        db,
        "SELECT value FROM resources WHERE project=?",
        &[&project_id],
    )? {
        if !crate::sources::matches(p, &r) {
            continue;
        }
        let id = r["resourceId"].as_str().ok_or("Missing resource")?;
        if visible.iter().any(|e| e["resource"]["resourceId"] == id) {
            continue;
        }
        let b = indexer::binding(db, id)?;
        let private_pi = crate::pi_sessions::is_private_copy(&b);
        if private_pi {
            let origin = &b["piCopyOrigin"];
            if let Some(origin) = origin.as_str().filter(|origin| {
                !visible.iter().any(|event| {
                    event["resource"]["resourceId"] == *origin
                        && event["resource"]["deleted"] != true
                })
            }) {
                crate::pi_sessions::detach_copies(db, project_id, origin)?;
            }
            continue;
        }
        crate::local_resources::remember_origin(db, p, &r, &b)?;
        for queued in db::rows(db,"SELECT json_object('id',id,'path',path,'value',json(value)) FROM outbox WHERE project=? AND (json_extract(value,'$.resource.resourceId')=? OR json_extract(value,'$.resourceId')=?)",&[&project_id,&id,&id])? {
            preserve_queued(db, p, &queued, &b["paths"])?;
            db.execute("DELETE FROM outbox WHERE id=?",[queued["id"].as_str()]).map_err(|e|e.to_string())?;
        }
        if let Some(paths) = b["paths"].as_array().filter(|_| available) {
            for raw in paths {
                let path = Path::new(raw.as_str().ok_or("Invalid binding")?);
                if !path.exists() {
                    continue;
                }
                let files = if r["kind"] == "skill" {
                    packages::directory(path)?
                } else {
                    vec![packages::file(path, "content.md")?]
                };
                if indexer::manifest_hash(&json!(files))
                    != indexer::local_manifest_hash(
                        r["kind"].as_str().unwrap_or_default(),
                        &b["base"]["files"],
                    )
                {
                    let mut draft = r.clone();
                    draft["files"] = json!(files);
                    capture(db, p, &draft, &json!([path]))?;
                }
                let root = Path::new(p["path"].as_str().unwrap_or(""));
                if (path.starts_with(root.join(".orka"))
                    || (protected(&r)
                        && (b["managed"] == true || b["base"]["owner"] != db::get(db, "user")?)))
                    && path.starts_with(root)
                    && !fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
                {
                    packages::safe_directory(root, path.parent().ok_or("Missing parent")?)?;
                    if path.is_dir() {
                        fs::remove_dir_all(path)
                    } else {
                        fs::remove_file(path)
                    }
                    .map_err(|e| e.to_string())?;
                }
            }
        }
        let user = db::get(db, "user")?;
        for conflict in db::rows(
            db,
            "SELECT value FROM conflicts WHERE project=? AND json_extract(value,'$.resourceId')=?",
            &[&project_id, &id],
        )? {
            if user.is_string() && conflict["author"] == user {
                capture(db, p, &conflict["candidate"], &b["paths"])?;
            }
        }
        if r["kind"] == "skill" {
            crate::skill_reconciliation::detach_retained(db, project_id, id)?;
        }
        for table in ["resources", "bindings"] {
            db.execute(&format!("DELETE FROM {table} WHERE id=?"), [id])
                .map_err(|e| e.to_string())?;
        }
        if r["source"] == "pi" {
            crate::pi_sessions::detach_copies(db, project_id, id)?;
        }
        db.execute(
            "DELETE FROM conflicts WHERE json_extract(value,'$.resourceId')=?",
            [id],
        )
        .map_err(|e| e.to_string())?;
        db.execute("DELETE FROM activity WHERE json_extract(value,'$.resourceId')=? OR json_extract(value,'$.copyId')=?",[id,id]).map_err(|e|e.to_string())?;
        db.execute("DELETE FROM errors WHERE source=?", [id])
            .map_err(|e| e.to_string())?;
    }
    db::set(
        db,
        &crate::sources::meta_key(p, "exposedSources")?,
        &Value::Null,
    )?;
    db::set(
        db,
        &crate::sources::meta_key(p, "contextToken")?,
        &Value::Null,
    )?;
    if let Some(root) = p["path"].as_str().filter(|_| available) {
        let index = Path::new(root).join(".orka/memory/index.md");
        if index.exists() {
            packages::safe_directory(Path::new(root), index.parent().ok_or("Missing parent")?)?;
            fs::remove_file(index).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
/// Drops this Mac's creates of items that the team of governed `project` has
/// under another ID, at the same kind, path and source: their local drafts,
/// their uploads, unsent or refused, the placeholders and bindings a scan made
/// for them, and their errors. The service refuses to create a second item
/// there. A scan made them before this cache knew the team's item, and the
/// next scan takes the files for that item. Only two uploads stay: an explicit
/// share's and one the service is already processing. Their item's local
/// drafts, revision-0 placeholder, binding and errors are dropped all the
/// same. Returns how many items it dropped.
pub(crate) fn retire_shadowed_creates(db: &Connection, project: &Value) -> Result<usize> {
    if !governed(project) {
        return Ok(0);
    }
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    let selected = crate::selective_sharing::QUEUE_PATH;
    let shadowed = db::rows(
        db,
        "WITH team AS (
           SELECT id, json_extract(value,'$.kind') AS kind,
             json_extract(value,'$.logicalPath') AS path,
             coalesce(json_extract(value,'$.sourceId'),'') AS source
           FROM resources WHERE project=?1 AND coalesce(json_extract(value,'$.revision'),0)>0
         ), created(resource) AS (
           SELECT json_extract(value,'$.resource') FROM drafts WHERE project=?1
             AND json_extract(value,'$.status')='local'
             AND coalesce(json_extract(value,'$.baseRevision'),0)=0
           UNION ALL SELECT json_extract(o.value,'$.resource') FROM outbox o
             WHERE o.project=?1 AND o.path<>?2
             AND coalesce(json_extract(o.value,'$.baseRevision'),0)=0
             AND NOT EXISTS(SELECT 1 FROM meta WHERE key='intake-dispatch:'||o.id)
           UNION ALL SELECT value FROM resources WHERE project=?1
             AND coalesce(json_extract(value,'$.revision'),0)=0
         )
         SELECT DISTINCT json_quote(json_extract(created.resource,'$.resourceId'))
         FROM created JOIN team ON team.kind=json_extract(created.resource,'$.kind')
           AND team.path=json_extract(created.resource,'$.logicalPath')
           AND team.source=coalesce(json_extract(created.resource,'$.sourceId'),'')
           AND team.id<>json_extract(created.resource,'$.resourceId')",
        &[&project_id, &selected],
    )?;
    if shadowed.is_empty() {
        return Ok(0);
    }
    let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
    for id in &shadowed {
        let id = id.as_str().ok_or("Missing resource")?;
        tx.execute(
            "DELETE FROM drafts WHERE project=?1 AND json_extract(value,'$.resource.resourceId')=?2
             AND json_extract(value,'$.status')='local'
             AND coalesce(json_extract(value,'$.baseRevision'),0)=0",
            params![project_id, id],
        )
        .map_err(|e| e.to_string())?;
        for upload in db::rows(
            &tx,
            "SELECT json_quote(o.id) FROM outbox o WHERE o.project=?1
             AND json_extract(o.value,'$.resource.resourceId')=?2 AND o.path<>?3
             AND coalesce(json_extract(o.value,'$.baseRevision'),0)=0
             AND NOT EXISTS(SELECT 1 FROM meta WHERE key='intake-dispatch:'||o.id)",
            &[&project_id, &id, &selected],
        )? {
            let upload = upload.as_str().ok_or("Missing request ID")?;
            sync::clear_session_copy(&tx, upload)?;
            tx.execute("DELETE FROM outbox WHERE id=?", [upload])
                .map_err(|e| e.to_string())?;
        }
        tx.execute(
            "DELETE FROM resources WHERE project=?1 AND id=?2
             AND coalesce(json_extract(value,'$.revision'),0)=0",
            params![project_id, id],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "DELETE FROM bindings WHERE project=?1 AND id=?2
             AND coalesce(json_extract(value,'$.base.revision'),0)=0",
            params![project_id, id],
        )
        .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM errors WHERE source=?", [id])
            .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(shadowed.len())
}
pub fn reconcile_requests(db: &Connection, project: &str, requests: &Value) -> Result<()> {
    reconcile_request_page(db, project, requests, false)
}

pub fn reconcile_request_page(
    db: &Connection,
    project: &str,
    requests: &Value,
    pull_complete: bool,
) -> Result<()> {
    let owner = db::get(db, "user")?;
    for mut draft in db::rows(db, "SELECT value FROM drafts WHERE project=?", &[&project])? {
        let mut changed = crate::memory_upload::refresh(
            &mut draft,
            requests.as_array().map(Vec::as_slice).unwrap_or_default(),
            pull_complete,
            owner.as_str(),
        );
        if let Some(request) = requests
            .as_array()
            .and_then(|rows| rows.iter().find(|r| r["id"] == draft["requestId"]))
            .filter(|r| {
                r["id"]
                    .as_str()
                    .is_some_and(|id| draft["retiredMemoryUploads"][id].is_null())
            })
        {
            if draft["automaticMergeRequestId"].is_string()
                && draft["automaticMergeRequestId"] == request["id"]
                && !db::get(db, "user")?.as_str().is_some_and(|owner| {
                    crate::context_sharing::matches_skill_proposal(
                        &draft["submission"],
                        request,
                        owner,
                    )
                })
            {
                continue;
            }
            // A mismatched catalog record cannot close this draft. Still save
            // any independently verified updates to its retired submissions.
            if let Ok(retained) = crate::memory_upload::retained_request(
                &draft["submission"],
                request,
                owner.as_str(),
            ) {
                draft["status"] = match (retained, request["status"].as_str()) {
                    (true, _) => json!("held"),
                    (_, Some("pending")) => json!("proposed"),
                    (_, Some("approved")) => json!("published"),
                    _ => request["status"].clone(),
                };
                draft["request"] = request.clone();
                changed = true;
            }
        }
        if changed {
            db::upsert(
                db,
                "drafts",
                draft["id"].as_str().ok_or("Missing draft")?,
                project,
                &draft,
            )?;
        }
    }
    Ok(())
}
fn texts(files: &Value) -> Result<Value> {
    Ok(preview_files(files)?.0)
}
pub(crate) fn preview_files(files: &Value) -> Result<(Value, Value)> {
    let mut result = serde_json::Map::new();
    let mut manifest = Vec::new();
    for f in files.as_array().ok_or("Missing files")? {
        let bytes = db::blob_read(f["hash"].as_str().ok_or("Missing hash")?)?;
        let (path, content, entry) = preview_file(f, String::from_utf8(bytes).ok())?;
        result.insert(path, content);
        manifest.push(entry);
    }
    Ok((Value::Object(result), json!(manifest)))
}

fn preview_file(file: &Value, content: Option<String>) -> Result<(String, Value, Value)> {
    let path = file["path"].as_str().ok_or("Missing file path")?;
    let mut entry = file.clone();
    entry["binary"] = json!(content.is_none());
    let content = content.map(Value::String).unwrap_or(json!("Binary asset"));
    Ok((path.to_owned(), content, entry))
}

async fn remote_preview_files(
    owner: &str,
    origin: &str,
    project: &str,
    files: &Value,
    cached: &impl Fn(&str) -> Result<Vec<u8>>,
) -> Result<(Value, Value)> {
    let mut result = serde_json::Map::new();
    let mut manifest = Vec::new();
    for file in files.as_array().ok_or("Missing files")? {
        let (path, content, entry) =
            sync::read_preview_blob(owner, origin, project, file, cached, |bytes| {
                preview_file(file, std::str::from_utf8(bytes).ok().map(str::to_owned))
            })
            .await?;
        result.insert(path, content);
        manifest.push(entry);
    }
    Ok((Value::Object(result), json!(manifest)))
}
fn related_knowledge(db: &Connection, project: &str, draft: &Value) -> Result<Vec<Value>> {
    fn words(text: &str) -> std::collections::BTreeSet<String> {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|s| s.len() > 3)
            .take(80)
            .map(str::to_lowercase)
            .collect()
    }
    let proposed = &draft["resource"];
    let topic = proposed["memory"]["topic"]
        .as_str()
        .or(proposed["title"].as_str())
        .unwrap_or("");
    let content = texts(&proposed["files"])?;
    let terms = words(&format!(
        "{topic} {}",
        content["content.md"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(8192)
            .collect::<String>()
    ));
    let mut related = Vec::new();
    for r in db::rows(db,"SELECT value FROM resources WHERE project=? AND json_extract(value,'$.kind')='memory' AND json_extract(value,'$.deleted')=0",&[&project])? {
        if r["sourceId"] != proposed["sourceId"] { continue; }
        if protected(&r) || r["resourceId"]==proposed["resourceId"] {continue;}
        let duplicate=r["files"][0]["hash"]==proposed["files"][0]["hash"];
        let accepted=texts(&r["files"])?;
        let title=r["memory"]["topic"].as_str().or(r["title"].as_str()).unwrap_or("");
        let tokens=words(&format!("{title} {}",accepted["content.md"].as_str().unwrap_or("").chars().take(8192).collect::<String>()));
        let overlap=terms.intersection(&tokens).count();
        if !duplicate && overlap==0 {continue;}
        let score=usize::from(duplicate)*100 + usize::from(title.eq_ignore_ascii_case(topic))*10 + usize::from(r["memory"]["scope"]==proposed["memory"]["scope"])*2 + overlap;
        related.push((score,json!({"resource":r,"duplicate":duplicate})));
    }
    related.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    Ok(related.into_iter().take(5).map(|(_, r)| r).collect())
}
pub fn installation_binding(db: &Connection, r: &Value, p: &Value) -> Result<Value> {
    let p = crate::sources::for_resource(p, r).ok_or("Connect this resource's repository")?;
    crate::sources::validate(&p)?;
    let id = r["resourceId"].as_str().ok_or("Missing resource")?;
    let mut b = indexer::binding(db, id)?;
    if b["paths"].is_null() {
        let root = Path::new(p["path"].as_str().ok_or("Connect a folder")?);
        b["paths"] = if r["kind"] == "skill" {
            let name = packages::safe_relative(r["logicalPath"].as_str().ok_or("Missing path")?)?;
            json!([
                root.join(".agents/skills").join(&name),
                root.join(".claude/skills").join(&name)
            ])
        } else {
            json!([root.join(packages::safe_relative(
                r["logicalPath"]
                    .as_str()
                    .and_then(|s| s.strip_prefix("instructions/"))
                    .ok_or("Invalid instruction path")?
            )?)])
        };
    }
    Ok(b)
}
pub fn install_preview(db: &Connection, id: &str) -> Result<Value> {
    let r = resource(db, id)?;
    let p = project(db, r["projectId"].as_str().ok_or("Missing project")?)?;
    let p = crate::sources::for_resource(&p, &r).ok_or("Connect this resource's repository")?;
    if !governed(&p) || !protected(&r) {
        return Err("This resource does not require installation review".into());
    }
    let b = installation_binding(db, &r, &p)?;
    let kind = r["kind"].as_str().ok_or("Missing kind")?;
    let guards = sync::live_hash(
        &b,
        kind,
        Path::new(p["path"].as_str().ok_or("Connect a folder")?),
    )?;
    let token = db::digest(json!({"resource":r,"guards":guards,"sourceId":p["sourceId"],"path":p["path"],"folderIdentity":p["folderIdentity"]}).to_string().as_bytes());
    let empty = indexer::manifest_hash(&json!([]));
    let dirty = guards.iter().any(|h| {
        h != &empty
            && h != &indexer::local_manifest_hash(kind, &b["base"]["files"])
            && h != &indexer::local_manifest_hash(kind, &r["files"])
    });
    let root = Path::new(p["path"].as_str().ok_or("Connect a folder")?);
    let mut copies = Vec::new();
    let mut first_existing = None;
    for raw in b["paths"].as_array().ok_or("Missing installation paths")? {
        let path = Path::new(raw.as_str().ok_or("Invalid installation path")?);
        packages::safe_directory(root, path.parent().ok_or("Missing parent")?)?;
        let exists = path.exists();
        let files = if !exists {
            vec![]
        } else if r["kind"] == "skill" {
            packages::directory(path)?
        } else {
            vec![packages::file(path, "content.md")?]
        };
        let (files, manifest) = preview_files(&json!(files))?;
        if exists && first_existing.is_none() {
            first_existing = Some(copies.len());
        }
        copies.push(json!({"path":path,"files":files,"manifest":manifest}));
    }
    let before = first_existing.and_then(|i| copies.get(i));
    // An install never writes a skill's operating-system metadata.
    let (after, after_manifest) = preview_files(&if r["deleted"] == true {
        json!([])
    } else if r["kind"] == "skill" {
        packages::skill_files(&r["files"])
    } else {
        r["files"].clone()
    })?;
    Ok(
        json!({"token":token,"revision":r["revision"],"dirty":dirty,"guards":guards,"before":before.map(|c|c["files"].clone()).unwrap_or(json!({})),"beforeManifest":before.map(|c|c["manifest"].clone()).unwrap_or(json!([])),"after":after,"afterManifest":after_manifest,"copies":copies}),
    )
}
async fn remote(action: &str, input: &Value) -> Result<Value> {
    sync::api(
        "POST",
        "/v2/governance/action",
        Some(&json!({"action":action,"input":input})),
    )
    .await
}
async fn submit_memory_suggestion(
    db: Connection,
    project: &Value,
    draft_id: &str,
    project_id: &str,
) -> Result<Value> {
    let queued = crate::context_sharing::queue_memory_suggestion(&db, project, draft_id)?;
    let owner = db::get(&db, "user")?;
    let replaced = "The source memory was replaced. Review the newer edit.";
    if !crate::memory_upload::current(&db, &queued)? {
        return Err(replaced.into());
    }
    let request = crate::context_sharing::wire_change(&queued)?;
    let owner = owner.as_str().ok_or("Sign in required")?;
    let result = match crate::repair::upload(owner, project_id, &request["resource"]).await {
        Err(error) => Err(error),
        Ok(()) if !crate::memory_upload::begin_dispatch(&db, &queued)? => {
            return Err(replaced.into())
        }
        Ok(()) => crate::context_sharing::submit_suggestion(owner, &request).await,
    };
    let accepted = match result {
        Ok(accepted) => accepted,
        Err(error) => {
            sync::record_upload_failure(&db, &queued, &error)?;
            return Err(error);
        }
    };
    let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
    crate::context_sharing::complete(&tx, &queued, &json!({"proposal":accepted}))?;
    tx.execute(
        "DELETE FROM outbox WHERE project=? AND id=?",
        params![project_id, queued["id"].as_str()],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(accepted)
}
pub async fn governance_command(action: String, input: Value) -> Result<Value> {
    // This shared command forwards operations to older servers. Retired
    // operations must stay unavailable even if such a server still accepts them.
    if input["class"] == "env" || action == "replace-env" {
        return Err("Unsupported resource category".into());
    }
    let _lock = if action == "reconcile-history" {
        Some(projects::wait_for_lock(std::time::Duration::from_secs(
            300,
        ))?)
    } else if matches!(
        action.as_str(),
        "save-candidate"
            | "refresh-draft"
            | "submit-draft"
            | "dismiss"
            | "preview-install"
            | "apply-install"
            | "keep-skill-copies"
            | "context"
    ) {
        Some(projects::lock()?)
    } else {
        None
    };
    let db = db::open()?;
    let account = db::get(&db, "user")?;
    let service = db::get(&db, "config")?["apiUrl"].clone();
    let record_usage = |name| {
        if let (Some(user), Some(origin)) = (account.as_str(), service.as_str()) {
            crate::host::get().record_outcome(user, origin, name);
        }
    };
    let project_id = input["projectId"].as_str().ok_or("Choose a project")?;
    let p = project(&db, project_id)?;
    let p = if matches!(action.as_str(), "context" | "save-candidate") {
        let source_id = input["sourceId"].as_str();
        if source_id.is_none() {
            if let Some(cwd) = input["cwd"].as_str() {
                crate::sources::views(&p)
                    .into_iter()
                    .filter(|source| {
                        source["path"]
                            .as_str()
                            .is_some_and(|path| Path::new(cwd).starts_with(path))
                    })
                    .max_by_key(|source| source["path"].as_str().unwrap_or("").len())
                    .ok_or("Context scope must be inside a connected repository")?
            } else {
                crate::sources::select(&p, None)?
            }
        } else {
            crate::sources::select(&p, source_id)?
        }
    } else {
        p
    };
    if action == "reconcile-history" {
        if input.get("apply").is_some_and(|apply| !apply.is_boolean()) {
            return Err("Choose preview or apply for history reconciliation".into());
        }
        return crate::attention::reconcile_project(&db, &p, input["apply"] == true);
    }
    match action.as_str() {
        "drafts"=>return Ok(json!(db::rows(&db,"SELECT value FROM drafts WHERE project=? AND json_extract(value,'$.status')!='dismissed' ORDER BY rowid DESC",&[&project_id])?)),
        "dismiss"=>{
            db.execute("UPDATE drafts SET value=json_set(value,'$.status','dismissed') WHERE id=? AND project=?",params![input["id"].as_str(),project_id]).map_err(|e|e.to_string())?;return Ok(json!({"status":"local"}));
        }
        "save-candidate"=>{
            if !governed(&p) {return Err("Activate resource permissions first".into());}
            let has_decision = input.get("decision").is_some_and(|v| !v.is_null());
            let has_reason = input.get("reason").is_some_and(|v| !v.is_null());
            if has_decision != has_reason {
                return Err("Provide both decision and reason".into());
            }
            let formatted_decision = if has_decision {
                let decision = input["decision"].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or("Enter a decision")?;
                let reason = input["reason"].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or("Enter a reason")?;
                Some(memory_context::format_decision(decision, reason))
            } else {
                None
            };
            let text=formatted_decision.as_deref().or_else(||input["content"].as_str()).ok_or("Enter a memory")?;
            if text.len()>1_000_000 || text.contains('\0') {return Err("Memory must be UTF-8 text of at most 1 MB".into());}
            if !input["contextToken"].is_null() && input["contextToken"]!=db::get(&db,&crate::sources::meta_key(&p, "contextToken")?)? {return Err("Context changed; read the current authorized context before saving this candidate".into());}
            let id=Uuid::new_v4().to_string();
            let topic=input["topic"].as_str().filter(|t|!t.trim().is_empty()&&t.len()<=160).ok_or("Enter a topic")?;
            let scope=input["scope"].as_str().unwrap_or("");
            if !scope.is_empty() {packages::safe_relative(scope)?;}
            let mut r=json!({"resourceId":id,"kind":"memory","source":"shared","logicalPath":format!("knowledge/{id}.md"),"title":topic,"memory":{"topic":topic,"scope":scope,"provider":input["provider"].as_str().unwrap_or("manual"),"supersedes":input["supersedes"].as_array().cloned().unwrap_or_default()},"files":[{"path":"content.md","hash":db::blob(text.as_bytes())?,"size":text.len(),"executable":false}],"deleted":false});
            if let Some(session)=input["sessionId"].as_str(){r["contextSources"]=crate::native::session_sources(&db,project_id,session)?;}
            let candidate_key=json!({"project":project_id,"sourceId":p["sourceId"],"files":r["files"],"memory":r["memory"],"sessionSources":r["contextSources"],"exposedSources":db::get(&db,&crate::sources::meta_key(&p, "exposedSources")?)?});
            let stable=Uuid::new_v5(&Uuid::NAMESPACE_URL,candidate_key.to_string().as_bytes()).to_string();
            r["resourceId"]=json!(stable);r["logicalPath"]=json!(format!("knowledge/{stable}.md"));
            let id = capture_with_edit_time(&db, &p, &r, &json!([]), Some(chrono::Utc::now().timestamp_millis()))?;
            record_usage("memory_candidate_saved");
            return Ok(json!({"id":id,"status":"local"}));
        }
        "refresh-draft"=>{
            let id=input["id"].as_str().ok_or("Choose a draft")?;
            let tx = rusqlite::Transaction::new_unchecked(&db, rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
            let mut draft=db::rows(&tx,"SELECT value FROM drafts WHERE id=? AND project=?",&[&id,&project_id])?.into_iter().next().ok_or("Draft unavailable")?;
            if draft["status"]=="proposed" {return Err("This suggestion is still pending; review its decision before retrying".into());}
            if draft["status"] == "retained" {return Err("This snapshot is retained privately".into());}
            let frozen: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM outbox WHERE project=? AND json_extract(value,'$.skillImport')=? AND (json_extract(value,'$.automaticSkillMerge')=1 OR outbox.id=?))", params![project_id, id, draft["automaticMergeRequestId"].as_str()], |row| row.get(0)).map_err(|e|e.to_string())?;
            if frozen {return Err("This skill update is queued. Wait for sync before refreshing the draft.".into());}
            draft["requestId"]=Value::Null;draft["submission"]=Value::Null;draft["request"]=Value::Null;draft["status"]=json!("local");
            db::upsert(&tx,"drafts",id,project_id,&draft)?;
            tx.commit().map_err(|e|e.to_string())?;
            return Ok(draft);
        }
        "draft"|"submit-draft"=>{
            let id=input["id"].as_str().ok_or("Choose a draft")?;
            let mut draft=db::rows(&db,"SELECT value FROM drafts WHERE id=? AND project=?",&[&id,&project_id])?.into_iter().next().ok_or("Draft unavailable")?;
            if action=="draft" {
                let related=related_knowledge(&db,project_id,&draft)?;
                let (files,manifest)=preview_files(&draft["resource"]["files"])?;
                let can_publish = matches!(draft["resource"]["kind"].as_str(), Some("memory" | "skill")) && crate::context_sharing::publication_mode(&db,project_id,&draft["resource"])? == "publish";
                let prepared=crate::context_sharing::publication_resource(&db,project_id,&draft["resource"])?;
                let current=db::rows(&db,"SELECT value FROM resources WHERE id=? AND project=?", &[&prepared["resourceId"].as_str(),&project_id])?.into_iter().next().unwrap_or(Value::Null);
                let (before,before_manifest)=if current["files"].is_array(){preview_files(&current["files"])?}else{(json!({}),json!([]))};
                return Ok(json!({"draft":draft,"files":files,"manifest":manifest,"beforeManifest":before_manifest,"sourceUnavailable":crate::context_sharing::require_active_source(&p,&draft).is_err(),"related":related,"canPublish":can_publish,"baseRevision":current["revision"].as_u64().unwrap_or(0),"before":before}));
            }
            if draft["status"] == "held" {return Ok(json!({"status":"held"}));}
            if draft["status"] == "retained" {return Err("This snapshot is retained privately".into());}
            crate::context_sharing::require_active_source(&p,&draft)?;
            crate::skill_reconciliation::verify_candidate(&db,&p,&draft)?;
            if let Some(files) = input.get("reviewedFiles") {
                if !files.is_array() || files != &draft["resource"]["files"]
                    || (!draft["submission"].is_null() && files != &draft["submission"]["resource"]["files"]) {
                    return Err("Local or shared files changed; review the update again".into());
                }
                if draft["resource"]["kind"] == "skill" {
                    let latest = latest_draft(&db,project_id,draft["resource"]["resourceId"].as_str().ok_or("Missing resource")?)?;
                    if latest.as_ref().is_none_or(|current| current["id"] != draft["id"]) {
                        return Err("Local or shared files changed; review the update again".into());
                    }
                }
            }
            if let Some(revision) = input.get("reviewedRevision") {
                let tx = rusqlite::Transaction::new_unchecked(&db, rusqlite::TransactionBehavior::Immediate).map_err(|e|e.to_string())?;
                draft=db::rows(&tx,"SELECT value FROM drafts WHERE id=? AND project=?",&[&id,&project_id])?.into_iter().next().ok_or("Draft unavailable")?;
                let prepared=crate::context_sharing::publication_resource(&tx,project_id,&draft["resource"])?;
                let resource_id = prepared["resourceId"].as_str().ok_or("Missing resource")?;
                let current = db::rows(&tx, "SELECT value FROM resources WHERE id=? AND project=?", &[&resource_id, &project_id])?
                    .first().and_then(|resource| resource["revision"].as_u64()).unwrap_or(0);
                if revision.as_u64() != Some(current)
                    || input.get("reviewedFiles").is_some_and(|files|files!=&draft["resource"]["files"])
                    || (!draft["submission"].is_null() && revision != &draft["submission"]["baseRevision"]) {
                    return Err("Local or shared files changed; review the update again".into());
                }
                let released=crate::memory_upload::allow_reviewed(&tx,project_id,&draft,&input)?;
                if released {
                    // The previous submission can share this draft ID after A → B → A.
                    draft=db::rows(&tx,"SELECT value FROM drafts WHERE id=? AND project=?",&[&id,&project_id])?.into_iter().next().ok_or("Draft unavailable")?;
                    draft.as_object_mut().ok_or("Invalid draft")?.remove("memoryUploadReview");
                    draft["automaticSharing"]=json!(false);
                }
                draft["baseRevision"]=revision.clone();
                draft["conflictReview"]=json!(false);
                db::upsert(&tx,"drafts",id,project_id,&draft)?;
                tx.commit().map_err(|e|e.to_string())?;
            }
            if input["reviewedRevision"].is_null() {
                crate::memory_upload::allow_reviewed(&db,project_id,&draft,&input)?;
            }
            if matches!(draft["resource"]["kind"].as_str(), Some("memory" | "skill")) && (input["publishIfAllowed"] == true || crate::context_sharing::publication_mode(&db, project_id, &draft["resource"])? == "publish") {
                if input["publishIfAllowed"]==true && input["reviewedRevision"].is_null() {
                    let prepared=crate::context_sharing::publication_resource(&db,project_id,&draft["resource"])?;
                    draft["baseRevision"]=db::rows(&db,"SELECT value FROM resources WHERE id=? AND project=?", &[&prepared["resourceId"].as_str(),&project_id])?.first().map(|resource|resource["revision"].clone()).unwrap_or(json!(0));
                    draft["conflictReview"]=json!(false);
                    db::upsert(&db,"drafts",id,project_id,&draft)?;
                }
                return crate::context_sharing::queue(&db, &p, id);
            }
            if crate::memory_upload::learned(&draft["resource"]) {
                let accepted = submit_memory_suggestion(db, &p, id, project_id).await?;
                record_usage("memory_candidate_submitted");
                return Ok(accepted);
            }
            projects::require_sharing(&db,project_id,draft["resource"]["kind"].as_str().ok_or("Missing kind")?)?;
            let mut r=draft["resource"].clone();
            let managed=draft["paths"][0].as_str().is_some_and(|path|Path::new(path).starts_with(Path::new(p["path"].as_str().unwrap_or("")).join(".orka/memory/resources")));
            if r["kind"]=="memory" && r["source"]!="shared" && !managed {
                r=crate::context_sharing::publication_resource(&db,project_id,&r)?;
            }
            let mut clean=json!({});
            for key in ["resourceId","sourceId","kind","source","logicalPath","title","files","deleted","memory","contextSources"] {if !r[key].is_null(){clean[key]=r[key].clone();}}
            let base=db::rows(&db,"SELECT value FROM resources WHERE id=? AND project=?",&[&clean["resourceId"].as_str().ok_or("Missing resource")?,&project_id])?.first().map(|v|v["revision"].clone()).unwrap_or(json!(0));
            if draft["requestId"].is_null() {draft["requestId"]=json!(Uuid::new_v4().to_string());db::upsert(&db,"drafts",id,project_id,&draft)?;}
            if draft["submission"].is_null() {draft["submission"]=json!({"version":2,"id":draft["requestId"],"projectId":project_id,"deviceId":db::device(&db)?,"baseRevision":base,"resource":clean});db::upsert(&db,"drafts",id,project_id,&draft)?;}
            let request=draft["submission"].clone();
            let owner=db::get(&db,"user")?;
            sync::upload(owner.as_str().ok_or("Sign in required")?,project_id,&request["resource"]).await?;
            let accepted=remote("submit",&json!({"projectId":project_id,"change":request})).await?;
            draft["status"]=json!("proposed");draft["request"]=accepted.clone();db::upsert(&db,"drafts",id,project_id,&draft)?;
            if r["kind"]=="memory" {record_usage("memory_candidate_submitted");}
            return Ok(accepted);
        }
        "preview-install"=>{
            let id=input["resourceId"].as_str().ok_or("Choose a resource")?;
            if resource(&db,id)?["projectId"]!=project_id {return Err("Resource belongs to another project".into());}
            return install_preview(&db,id);
        },
        "keep-skill-copies"=>{
            let id=input["resourceId"].as_str().ok_or("Choose a skill")?;
            let r=resource(&db,id)?;
            if r["projectId"]!=project_id || r["kind"]!="skill" {return Err("Choose a skill from this project".into());}
            let reviewed=install_preview(&db,id)?;
            if input["token"]!=reviewed["token"] {return Err("Local or shared files changed; review the update again".into());}
            if reviewed["dirty"]!=true {return Err("This skill has no differing local copies".into());}
            let source=crate::sources::for_resource(&p,&r).ok_or("Connect this resource's repository")?;
            let binding=installation_binding(&db,&r,&source)?;
            crate::skill_reconciliation::keep(&db,&source,&r,binding,&reviewed)?;
            return Ok(json!({"status":"kept_local"}));
        }
        "apply-install"=>{
            let id=input["resourceId"].as_str().ok_or("Choose a resource")?;
            if resource(&db,id)?["projectId"]!=project_id {return Err("Resource belongs to another project".into());}
            let reviewed=install_preview(&db,id)?;
            if input["token"]!=reviewed["token"] {return Err("Local or shared files changed; review the update again".into());}
            let r=resource(&db,id)?;let mut b=installation_binding(&db,&r,&p)?;
            if reviewed["dirty"]==true {
                if input["preserveLocal"]!=true {return Err("Preserve your local edits before installing".into());}
                let kind=r["kind"].as_str().unwrap_or_default();
                for raw in b["paths"].as_array().cloned().unwrap_or_default() {
                    let path=Path::new(raw.as_str().ok_or("Invalid local path")?);
                    if !path.exists(){continue;}
                    let mut saved=r.clone();saved["files"]=if r["kind"]=="skill"{json!(packages::directory(path)?)}else{json!([packages::file(path,"content.md")?])};
                    if indexer::manifest_hash(&saved["files"])!=indexer::local_manifest_hash(kind,&b["base"]["files"]) && indexer::manifest_hash(&saved["files"])!=indexer::local_manifest_hash(kind,&r["files"]) {saved["deleted"]=json!(false);capture(&db,&p,&saved,&json!([path]))?;}
                }
            }
            b["reviewedRevision"]=r["revision"].clone();
            b["guards"]=reviewed["guards"].clone();
            db::upsert(&db,"bindings",id,project_id,&b)?;
            sync::materialize_reviewed(&db,&p,&r)?;
            if r["kind"]=="skill" {
                let source=crate::sources::for_resource(&p,&r).ok_or("Connect this resource's repository")?;
                crate::skill_reconciliation::clear_review_errors(&db,&source,&r)?;
            }
            indexer::memory_index(&db,&p)?;
            return Ok(json!({"status":"current"}));
        }
        "context"=>{
            let root=PathBuf::from(p["path"].as_str().ok_or("Connect a folder")?);
            let cwd=input["cwd"].as_str().map(PathBuf::from).unwrap_or(root.clone());
            if !cwd.starts_with(&root) {return Err("Context scope must be inside the project".into());}
            let text=if let Some(query)=input["query"].as_str(){context_with_query(&db,&p,&cwd,Some(query),None)?.0}else{context(&db,&p,&cwd)?.0};
            record_usage("context_retrieved");
            return Ok(json!({"status":"local","projectId":project_id,"executable":crate::host::get().executable().map_err(|e|e.to_string())?,"profile":crate::host::get().profile(),"content":text,"contextToken":db::get(&db,&crate::sources::meta_key(&p, "contextToken")?)?,"access":db::get(&db,&format!("governance:{project_id}"))?["access"]}));
        }
        _=>{}
    }
    let result = remote(&action, &input).await?;
    let current = db::open()?;
    if db::get(&current, "user")? != account || db::get(&current, "config")?["apiUrl"] != service {
        return Err("Account or service changed. Reopen Settings.".into());
    }
    // The two owner choices may each contain independent edits. The server
    // returns their complete text under the same preview hash as the decision.
    if action == "request" && result["request"]["decisionKind"] != "memory_conflict" {
        let r = &result["content"]["resource"];
        if r["files"].is_array() {
            let owner = account.as_str().ok_or("Sign in required")?;
            let origin = service.as_str().ok_or("Choose a service")?;
            let cache = db::CacheScope::current()?;
            let cached = cache.blob_reader();
            let (files, manifest) =
                remote_preview_files(owner, origin, project_id, &r["files"], &cached).await?;
            let (before, before_manifest) = if result["base"]["files"].is_array() {
                let base = &result["base"];
                let project = base["projectId"].as_str().ok_or("Missing project")?;
                if base["kind"] == "skill" {
                    packages::reject_env_files(base["files"].as_array().ok_or("Missing files")?)?;
                }
                remote_preview_files(owner, origin, project, &base["files"], &cached).await?
            } else {
                (json!({}), json!([]))
            };
            let current = db::open()?;
            if db::get(&current, "user")? != account
                || db::get(&current, "config")?["apiUrl"] != service
            {
                return Err("Account or service changed. Reopen Settings.".into());
            }
            return Ok(
                json!({"request":result["request"],"content":result["content"],"audience":result["audience"],"files":files,"manifest":manifest,"before":before,"beforeManifest":before_manifest}),
            );
        }
    }
    if action == "catalog" {
        db::set(&db, &format!("governance:{project_id}"), &result)?;
    }
    if action == "private-saving" {
        set_private_saving(&db, project_id, result["privateSaving"] == true)?;
    }
    if !matches!(
        action.as_str(),
        "catalog"
            | "resource"
            | "requests"
            | "request"
            | "logs"
            | "role-policy"
            | "policy-operation"
            | "migration-preview"
            | "knowledge-roles-preview"
    ) {
        SyncQueue::request(&db, project_id, Priority::User, "governance")?;
    }
    Ok(result)
}

/// Shows a project's Only me saving choice on this Mac until the next sync
/// reloads the project list.
pub(crate) fn set_private_saving(db: &Connection, project_id: &str, enabled: bool) -> Result<()> {
    db.execute(
        "UPDATE projects SET value=json_set(value,'$.privateSaving',json(?)) WHERE id=?",
        (json!(enabled).to_string(), project_id),
    )
    .map_err(|error| error.to_string())?;
    Ok(())
}
