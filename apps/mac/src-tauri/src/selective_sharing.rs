use crate::{
    db::{self, Result},
    governance, indexer, projects, sources, sync,
    sync_queue::{Priority, SyncQueue},
};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use uuid::Uuid;

pub const QUEUE_PATH: &str = db::SELECTED_SHARE_PATH;
const SELECTED_SHARING_UPGRADE: &str =
    "Update the Thencee service to support one-off sharing. The selected snapshot is queued on this Mac.";
pub(crate) const LEGACY_UNGOVERNED: &str =
    "409: This project does not use approvals. Review the snapshot again to confirm a direct share.";
const PRE_RENAME_LEGACY_CHANGED: &str =
    "409: The shared item changed before Orka confirmed the earlier share. Check the shared version and review the snapshot again.";
const LEGACY_CHANGED: &str =
    "409: The shared item changed before Thencee confirmed the earlier share. Check the shared version and review the snapshot again.";

pub(crate) const OWNER_DECISION_PENDING: &str =
    "503: Memory consolidation pending: owner_decision_pending";

fn awaiting_owner(receipt: &Value) -> bool {
    receipt["status"] == "approval_required"
        && receipt["requireApproval"] != true
        && receipt["result"]["request"]["decisionKind"] == "memory_conflict"
}

pub(crate) fn context(db: &Connection, input: &Value) -> Result<Value> {
    let user = db::get(db, "user")?;
    let config = db::get(db, "config")?;
    if !user.is_string() || input["accountId"] != user {
        return Err("Connect the same Thencee account in the plugin and desktop app".into());
    }
    let origin = input["serviceOrigin"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("Choose the Thencee service")?;
    if Some(origin.trim_end_matches('/'))
        != config["apiUrl"].as_str().map(|s| s.trim_end_matches('/'))
    {
        return Err("The plugin and desktop app must use the same Thencee service".into());
    }
    let id = input["projectId"].as_str().ok_or("Choose a project")?;
    Uuid::parse_str(id).map_err(|_| "Invalid project")?;
    governance::project(db, id)
}

pub fn catalog(db: &Connection, project: &Value, input: &Value) -> Result<Value> {
    let kind = input["kind"].as_str().ok_or("Choose a resource category")?;
    let items = indexer::discover(db, project, kind)?;
    let query = input["query"].as_str().unwrap_or("").to_lowercase();
    let offset = input["offset"].as_u64().unwrap_or(0) as usize;
    let items: Vec<_> = items
        .into_iter()
        .filter(|item| {
            (input["sourceId"].is_null() || item["resource"]["sourceId"] == input["sourceId"])
                && (input["nativeId"].is_null() || item["nativeId"] == input["nativeId"])
                && format!(
                    "{} {}",
                    item["resource"]["title"], item["resource"]["logicalPath"]
                )
                .to_lowercase()
                .contains(&query)
        })
        .collect();
    let page: Vec<_> = items.iter().skip(offset).take(50).map(|item| {
        let r = &item["resource"];
        json!({"resourceId":r["resourceId"],"sourceId":r["sourceId"],"kind":r["kind"],"provider":r["source"],"title":r["title"],"logicalPath":r["logicalPath"],"nativeId":item["nativeId"],"snapshotHash":indexer::manifest_hash(&r["files"])})
    }).collect();
    Ok(
        json!({"items":page,"nextOffset":if offset.saturating_add(50)<items.len(){Some(offset+50)}else{None},"automaticSharingChanged":false}),
    )
}

pub(crate) async fn configure_team_preview(input: &mut Value) {
    if input["kind"] != "session" {
        return;
    }
    input["sessionFiles"] = json!(false);
    let (Some(owner), Some(origin)) = (
        input["accountId"].as_str().map(str::to_owned),
        input["serviceOrigin"].as_str().map(str::to_owned),
    ) else {
        return;
    };
    let (owner, origin) = (owner.as_str(), origin.as_str());
    let Ok(caps) = sync::api_at(owner, origin, "GET", "/v2/projects/capabilities", None).await
    else {
        return; // An offline preview cannot bypass the later capability check.
    };
    if caps["teamCompactSessions"] != 1 {
        // A compact request cannot fall back to sharing the full session.
        return;
    }
    input["compactSession"] = json!(true);
    input["sessionFiles"] = json!(caps["sessionFiles"] == 1);
    if !input["includeToolCalls"].is_boolean() {
        let preferences =
            super::private_cloud::preferences("cloud-session-preferences", owner, origin, None)
                .await;
        input["includeToolCalls"] =
            json!(preferences.is_ok_and(|prefs| prefs["includeToolCalls"] == true));
    }
}

pub fn preview(db: &Connection, project: &Value, input: &Value) -> Result<Value> {
    let kind = input["kind"].as_str().ok_or("Choose a resource category")?;
    let local = indexer::discover(db, project, kind)?
        .into_iter()
        .find(|item| item["resource"]["resourceId"] == input["resourceId"])
        .ok_or_else(|| {
            if kind == "session"
                && input["resourceId"].as_str().is_some_and(|id| {
                    crate::local_resources::resource(db, id).is_ok_and(|resource| {
                        resource["projectId"] == project["id"]
                            && resource["oversizedLocalSession"].is_object()
                    })
                })
            {
                crate::history::SESSION_SIZE_ERROR
            } else {
                "Local resource unavailable; list this category again"
            }
        })?;
    preview_from_local(db, project, input, &local)
}

pub(crate) fn preview_from_local(
    db: &Connection,
    project: &Value,
    input: &Value,
    local: &Value,
) -> Result<Value> {
    preview_from_local_with_progress(db, project, input, local, || {})
}

fn pi_preview_scope(records: &[Value]) -> Result<Value> {
    let branch = crate::pi_sessions::branch(records)?;
    let entries = records.len() - 1;
    Ok(json!({"entries":entries,"offBranchEntries":entries - branch.len()}))
}

pub(crate) fn preview_from_local_with_progress(
    db: &Connection,
    project: &Value,
    input: &Value,
    local: &Value,
    prepared: impl FnOnce(),
) -> Result<Value> {
    if local["resource"]["projectId"]
        .as_str()
        .is_some_and(|id| project["id"].as_str() != Some(id))
        || local["resource"]["resourceId"] != input["resourceId"]
        || local["resource"]["kind"] != input["kind"]
    {
        return Err("Local resource no longer matches the selected item".into());
    }
    let mut resource = local["resource"].clone();
    if resource["oversizedLocalSession"].is_object() {
        return Err(crate::history::SESSION_SIZE_ERROR.into());
    }
    let scoped = sources::for_resource(project, &resource)
        .ok_or("Connect this resource's repository on this Mac")?;
    sources::validate(&scoped)?;
    let is_pi = resource["source"] == "pi";
    let governed_session = scoped["governed"] == true && resource["kind"] == "session";
    let compact = resource["kind"] == "session" && input["compactSession"] == true;
    let include_tools = compact && input["includeToolCalls"] == true;
    let file_source = (compact && input["sessionFiles"] == true).then_some((db, &scoped));
    let pi_scope = if resource["nativeSession"] == true {
        let snapshot = crate::local_resources::live_session(db, project, local)?;
        if resource["files"] != json!(snapshot.content.manifest()) {
            return Err(
                "This session changed while preparing the preview. Open the preview again.".into(),
            );
        }
        if compact {
            crate::team_compact_session::prepare(
                &mut resource,
                &snapshot.redacted_records,
                include_tools,
                file_source,
            )?;
        } else {
            resource["files"] = json!(snapshot.content.persist()?);
        }
        resource
            .as_object_mut()
            .ok_or("Invalid resource")?
            .remove("nativeSession");
        if governed_session {
            crate::session_forks::inherit_handoff_sources(
                db,
                &scoped,
                &mut resource,
                &snapshot.redacted_records,
            )?;
        }
        (is_pi && !compact)
            .then(|| pi_preview_scope(&snapshot.redacted_records))
            .transpose()?
    } else if compact || is_pi || governed_session {
        let records = crate::history::resource_records(&resource)?;
        if governed_session {
            crate::session_forks::inherit_handoff_sources(db, &scoped, &mut resource, &records)?;
        }
        if compact {
            crate::team_compact_session::prepare(
                &mut resource,
                &records,
                include_tools,
                file_source,
            )?;
            None
        } else {
            is_pi.then(|| pi_preview_scope(&records)).transpose()?
        }
    } else {
        None
    };
    prepared();
    resource = crate::context_sharing::publication_resource(
        db,
        project["id"].as_str().ok_or("Missing project")?,
        &resource,
    )?;
    let base = db::rows(
        db,
        "SELECT value FROM resources WHERE id=? AND project=?",
        &[
            &resource["resourceId"].as_str().ok_or("Missing resource")?,
            &project["id"].as_str().ok_or("Missing project")?,
        ],
    )?
    .first()
    .map(|r| r["revision"].clone())
    .unwrap_or(json!(0));
    let publication_mode = if project["governed"] != true {
        None
    } else if project["role"] == "owner" {
        Some("publish".into())
    } else {
        crate::context_sharing::known_publication_mode(
            db,
            project["id"].as_str().ok_or("Missing project")?,
            &resource,
        )?
    };
    let token = Uuid::new_v4().to_string();
    let change_id = Uuid::new_v5(&Uuid::NAMESPACE_URL, json!({"account":input["accountId"],"service":input["serviceOrigin"],"project":project["id"],"resource":resource,"base":base}).to_string().as_bytes()).to_string();
    let change = json!({"version":2,"id":change_id,"projectId":project["id"],"deviceId":db::device(db)?,"baseRevision":base,"resource":resource});
    let edited_at =
        crate::memory_upload_review::edit_time_from_paths(&local["resource"], &local["paths"]);
    // The shared files of a compact or redacted snapshot differ from the
    // agent's own session, so the preview keeps the manifest it was made from.
    let native_manifest = (local["resource"]["nativeSession"] == true)
        .then(|| indexer::manifest_hash(&local["resource"]["files"]));
    let expires = chrono::Utc::now().timestamp() + 600;
    db::set(
        db,
        &format!("share-preview:{token}"),
        &json!({"accountId":input["accountId"],"serviceOrigin":input["serviceOrigin"],"projectId":project["id"],"sourceId":resource["sourceId"],"path":scoped["path"],"folderIdentity":scoped["folderIdentity"],"paths":local["paths"],"nativeId":local["nativeId"],"nativeManifest":native_manifest,"localResourceId":local["resource"]["resourceId"],"expires":expires,"requireApproval":publication_mode.as_deref() == Some("suggest"),"memoryEditedAtMs":edited_at,"change":change}),
    )?;
    let bytes: u64 = resource["files"]
        .as_array()
        .ok_or("Missing files")?
        .iter()
        .filter_map(|file| file["size"].as_u64())
        .sum();
    let note = if file_source.is_some() {
        "Team members can see this conversation and any project-relative file paths it touched."
    } else if compact {
        "Team members can read this compressed conversation and use it to start a continuation."
    } else if is_pi {
        "This snapshot includes all saved branches, including abandoned branches, tool records and reasoning omitted from the reader. Later edits and future turns stay private unless you share again."
    } else if resource["source"] == "opencode" {
        "This snapshot includes reasoning, tool records and OpenCode prompts not shown in the reader. Future turns stay private unless you share again."
    } else if resource["source"] == "antigravity" {
        "This snapshot includes your messages, replies, reasoning and tool calls Thencee could read from the conversation. Browser state, checkpoints and file previews are not included. Future turns stay private unless you share again."
    } else {
        "This exact snapshot will be shared. Later edits and future turns remain private unless automatic sharing is enabled or you explicitly share again."
    };
    let mut preview = json!({"previewToken":token,"expiresAt":expires,"baseRevision":base,"publicationMode":publication_mode,"title":resource["title"],"kind":resource["kind"],"sourceId":resource["sourceId"],"files":resource["files"],"totalBytes":bytes,"snapshotHash":indexer::manifest_hash(&resource["files"]),"automaticSharingChanged":false,"note":note});
    if compact {
        preview["compactSession"] = json!(true);
    }
    if let Some(scope) = pi_scope {
        preview["piScope"] = scope;
    }
    Ok(preview)
}

pub fn queue(db: &Connection, project: &Value, input: &Value) -> Result<Value> {
    let token = input["previewToken"]
        .as_str()
        .ok_or("Preview this item before sharing it")?;
    let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
    let preview = db::get(&tx, &format!("share-preview:{token}"))?;
    if preview.is_null() {
        return Err("Prepare a fresh share preview before sending this item.".into());
    }
    for key in ["accountId", "serviceOrigin", "projectId"] {
        if preview[key] != input[key] {
            return Err("Share preview belongs to another account, service, or project".into());
        }
    }
    if preview["expires"].as_i64().unwrap_or(0) < chrono::Utc::now().timestamp() {
        return Err("Share preview expired; preview this item again".into());
    }
    if preview["change"]["resource"]["source"] == "pi"
        && !crate::team_compact_session::compact(&preview["change"]["resource"])
        && input["acknowledgedPiPreviewToken"].as_str() != Some(token)
    {
        return Err("Confirm sharing the complete Pi session in this preview.".into());
    }
    let scoped = sources::for_resource(project, &preview["change"]["resource"])
        .ok_or("Connect this resource's repository")?;
    sources::validate(&scoped)?;
    if scoped["path"] != preview["path"] || scoped["folderIdentity"] != preview["folderIdentity"] {
        return Err("Connected repository changed; preview this item again".into());
    }
    let change = &preview["change"];
    let id = change["id"].as_str().ok_or("Missing share request")?;
    let key = format!("selected-share:{id}");
    let prior = db::get(&tx, &key)?;
    if prior.is_null() && change["resource"]["kind"] == "session" {
        let current = preview["localResourceId"]
            .as_str()
            .and_then(|id| crate::local_resources::resource(&tx, id).ok());
        if let Some(resource) = current {
            if crate::local_resources::has_oversized_native_session(&tx, &resource)? {
                return Err(crate::history::SESSION_SIZE_ERROR.into());
            }
        }
    }
    let was_approval_only = prior["requireApproval"] == true;
    let legacy_review = matches!(prior["status"].as_str(), Some("queued" | "superseded"))
        && prior.get("requireApproval").is_none()
        && project["governed"] != false;
    let mut require_approval = was_approval_only
        || legacy_review
        || preview["requireApproval"] == true
        || input["requireApproval"] == true;
    let mut legacy_consent = prior["legacyReview"]
        .as_str()
        .or(legacy_review.then_some("inferred"));
    if !prior.is_null() {
        if prior["payloadHash"]
            != db::payload_hash(change, was_approval_only, prior["legacyReview"].as_str())
        {
            return Err("Share request no longer matches the preview".into());
        }
        if awaiting_owner(&prior) {
            // A renewed preview may only resume the original authorized bytes.
            tx.execute(
                "INSERT OR IGNORE INTO outbox VALUES(?,?,?,?,?)",
                params![
                    id,
                    project["id"].as_str(),
                    QUEUE_PATH,
                    change.to_string(),
                    OWNER_DECISION_PENDING
                ],
            )
            .map_err(|error| error.to_string())?;
            tx.commit().map_err(|error| error.to_string())?;
            return Ok(prior);
        }
        if !matches!(prior["status"].as_str(), Some("queued" | "superseded")) {
            return Ok(prior);
        }
        let pending: Option<Option<String>> = tx
            .query_row("SELECT error FROM outbox WHERE id=?", [id], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some(error) = pending {
            if !error.as_deref().is_some_and(refused) {
                if require_approval && !was_approval_only {
                    return Err(
                        "A share of this snapshot is already queued. Check its status in Sync."
                            .into(),
                    );
                }
                return Ok(prior);
            }
            if legacy_consent.is_some()
                && matches!(
                    error.as_deref(),
                    Some(LEGACY_CHANGED | PRE_RENAME_LEGACY_CHANGED)
                )
            {
                return Err(LEGACY_CHANGED.into());
            }
            if legacy_consent == Some("inferred")
                && error.as_deref() == Some(LEGACY_UNGOVERNED)
                && project["governed"] == false
            {
                require_approval =
                    preview["requireApproval"] == true || input["requireApproval"] == true;
                legacy_consent = None;
            } else if legacy_consent.is_some()
                && (preview["requireApproval"] == true || input["requireApproval"] == true)
            {
                legacy_consent = Some("confirmed");
            }
            tx.execute("DELETE FROM outbox WHERE id=?", [id])
                .map_err(|e| e.to_string())?;
        }
    }
    let hash = db::payload_hash(change, require_approval, legacy_consent);
    let mut receipt = json!({"requestId":id,"projectId":project["id"],"accountId":input["accountId"],"serviceOrigin":input["serviceOrigin"],"payloadHash":hash,"requireApproval":require_approval,"status":"queued","automaticSharingChanged":false,"paths":preview["paths"],"nativeId":preview["nativeId"],"localResourceId":preview["localResourceId"],"path":preview["path"],"folderIdentity":preview["folderIdentity"]});
    if preview["nativeManifest"].is_string() {
        receipt["nativeManifest"] = preview["nativeManifest"].clone();
    }
    let edited_at = if prior.is_null() {
        &preview["memoryEditedAtMs"]
    } else {
        &prior["memoryEditedAtMs"]
    };
    if edited_at.is_number() {
        receipt["memoryEditedAtMs"] = edited_at.clone();
    }
    if let Some(consent) = legacy_consent {
        receipt["legacyReview"] = json!(consent);
    }
    db::set(&tx, &key, &receipt)?;
    tx.execute(
        "INSERT INTO outbox VALUES(?,?,?,?,NULL)",
        params![id, project["id"].as_str(), QUEUE_PATH, change.to_string()],
    )
    .map_err(|e| e.to_string())?;
    SyncQueue::request(
        &tx,
        project["id"].as_str().ok_or("Missing project")?,
        Priority::User,
        "share",
    )?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(receipt)
}

pub(crate) fn published_receipt_key(key: &str, receipt: &Value) -> bool {
    key.starts_with("selected-share:")
        && receipt["status"] == "published"
        && receipt["result"]["status"] == "published"
}

pub fn authorized_origin(db: &Connection, queued: &Value) -> Result<Option<String>> {
    Ok(authorization(db, queued)?.map(|(origin, _receipt)| origin))
}

fn authorization(db: &Connection, queued: &Value) -> Result<Option<(String, Value)>> {
    if queued["path"] != QUEUE_PATH {
        return Ok(None);
    }
    let id = queued["id"].as_str().ok_or("Missing request")?;
    let receipt = db::get(db, &format!("selected-share:{id}"))?;
    let config = db::get(db, "config")?;
    let Some(origin) = config["apiUrl"].as_str() else {
        return Ok(None);
    };
    let Some(require_approval) = receipt["requireApproval"].as_bool() else {
        return Ok(None);
    };
    let authorized = (receipt["legacyReview"].is_null() || require_approval)
        && (receipt["status"] == "queued" || awaiting_owner(&receipt))
        && receipt["requestId"] == id
        && queued["value"]["id"] == id
        && receipt["accountId"] == db::get(db, "user")?
        && receipt["serviceOrigin"]
            .as_str()
            .map(|s| s.trim_end_matches('/'))
            == Some(origin.trim_end_matches('/'))
        && receipt["projectId"] == queued["project"]
        && queued["value"]["projectId"] == queued["project"]
        && receipt["payloadHash"]
            == db::payload_hash(
                &queued["value"],
                require_approval,
                receipt["legacyReview"].as_str(),
            );
    Ok(authorized.then(|| (origin.to_owned(), receipt)))
}

pub(crate) async fn replay_owner_decision(
    db: &Connection,
    owner: &str,
    queued: &Value,
    mode: crate::memory_upload_review::MemoryPush,
) -> Result<Value> {
    let (origin, receipt) = authorization(db, queued)?
        .filter(|(_, receipt)| awaiting_owner(receipt))
        .ok_or("Selected share authorization no longer matches this owner review")?;
    let change = &queued["value"];
    let path = mode.selected_path(db, change, receipt["memoryEditedAtMs"].as_i64())?;
    sync::api_at(owner, &origin, "POST", &path, Some(change)).await
}

fn matching_review<'a>(
    requests: &'a Value,
    change: &Value,
    owner: &str,
) -> Result<Option<&'a Value>> {
    Ok(requests
        .as_array()
        .ok_or("Missing project reviews")?
        .iter()
        .find(|r| {
            r["id"] == change["id"]
                && r["author"] == owner
                && r["projectId"] == change["projectId"]
                && r["resourceId"] == change["resource"]["resourceId"]
        }))
}

fn legacy_base_changed(snapshot: &Value, change: &Value, owner: &str) -> Result<bool> {
    if snapshot["governed"] == false {
        return Err(LEGACY_UNGOVERNED.into());
    }
    if snapshot["governed"] != true || snapshot["reset"] != true || snapshot["hasMore"] != false {
        return Err("Could not refresh the shared version before retrying this share".into());
    }
    if matching_review(&snapshot["requests"], change, owner)?.is_some() {
        return Ok(false);
    }
    let events = snapshot["events"]
        .as_array()
        .ok_or("Missing project versions")?;
    let current = events.iter().find(|e| {
        let r = &e["resource"];
        r["projectId"] == change["projectId"] && r["resourceId"] == change["resource"]["resourceId"]
    });
    let revision = current
        .map_or(Some(0), |e| e["resource"]["revision"].as_u64())
        .ok_or("Missing shared revision")?;
    Ok(Some(revision) != change["baseRevision"].as_u64())
}

async fn recover_legacy_share(
    owner: &str,
    origin: &str,
    change: &Value,
    can_recover_session: bool,
) -> Result<Option<Value>> {
    let project = change["projectId"].as_str().ok_or("Missing project")?;
    let snapshot = sync::api_at(
        owner,
        origin,
        "GET",
        &format!("/v2/sync/pull?projectId={project}&governance=1&policyRevision=-1"),
        None,
    )
    .await?;
    if legacy_base_changed(&snapshot, change, owner)? {
        if change["resource"]["kind"] == "session" && can_recover_session {
            let outcome = sync::api_at(
                owner,
                origin,
                "POST",
                "/v2/sessions/reconcile",
                Some(&json!({"projectId":project,"deviceId":change["deviceId"],"id":change["id"]})),
            )
            .await?;
            match outcome["status"].as_str() {
                Some("accepted") => {
                    let receipt = &outcome["receipt"];
                    let status = if receipt["conflict"] == true {
                        "conflict"
                    } else {
                        "published"
                    };
                    return Ok(Some(json!({"status":status,"receipt":receipt})));
                }
                Some("cancelled") => {}
                _ => return Err("Invalid session reconciliation response".into()),
            }
        }
        return Err(LEGACY_CHANGED.into());
    }
    Ok(None)
}

pub(crate) async fn project_reviews(owner: &str, origin: &str, project: &Value) -> Result<Value> {
    sync::api_at(
        owner,
        origin,
        "POST",
        "/v2/governance/action",
        Some(&json!({"action":"requests","input":{"projectId":project}})),
    )
    .await
}

fn apply_review_outcome(result: &mut Value, request: &Value) -> Result<()> {
    result["status"] = match request["status"].as_str() {
        Some("pending") => json!("approval_required"),
        Some("stale" | "approved" | "rejected") => json!("review_closed"),
        _ => return Err("Unrecognized review status".into()),
    };
    result["request"] = request.clone();
    Ok(())
}

async fn replay_review(db: &Connection, input: &Value, mut receipt: Value) -> Result<Value> {
    for key in ["accountId", "serviceOrigin", "projectId"] {
        if receipt[key] != input[key] {
            return Err("Share receipt belongs to another account, service, or project".into());
        }
    }
    let owner = input["accountId"].as_str().ok_or("Sign in required")?;
    let origin = input["serviceOrigin"]
        .as_str()
        .ok_or("Choose the Thencee service")?;
    let project = input["projectId"].as_str().ok_or("Choose a project")?;
    let token = input["previewToken"]
        .as_str()
        .ok_or("Review this snapshot first")?;
    let preview = db::get(db, &format!("share-preview:{token}"))?;
    let change = &preview["change"];
    let submitted = &receipt["result"]["request"];
    if receipt["requestId"] != change["id"]
        || submitted["id"] != change["id"]
        || submitted["projectId"] != change["projectId"]
        || submitted["resourceId"] != change["resource"]["resourceId"]
        || submitted["author"]
            .as_str()
            .is_some_and(|author| author != owner)
    {
        return Err("Share receipt differs from the selected resource".into());
    }
    let cached = db::get(db, &format!("requests:{project}"))?;
    let known = if cached.is_array() {
        matching_review(&cached, change, owner)?
    } else {
        None
    };
    let rows;
    let request =
        match known.filter(|r| matches!(r["status"].as_str(), Some("approved" | "rejected"))) {
            Some(decided) => decided,
            None => match project_reviews(owner, origin, &input["projectId"]).await {
                Ok(live) => {
                    rows = live;
                    matching_review(&rows, change, owner)?
                        .ok_or("Could not confirm the current review status")?
                }
                Err(error) if sync::terminal_error(&error) || error.starts_with("401:") => {
                    return Err(error)
                }
                Err(_) => match known.filter(|r| r["status"] == "stale") {
                    Some(stale) => stale,
                    None => return Ok(public_receipt(&receipt)),
                },
            },
        };
    apply_review_outcome(&mut receipt["result"], request)?;
    receipt["status"] = receipt["result"]["status"].clone();
    let id = change["id"].as_str().ok_or("Missing share request")?;
    db::set(db, &format!("selected-share:{id}"), &receipt)?;
    Ok(public_receipt(&receipt))
}

pub async fn send(db: &Connection, owner: &str, queued: &Value) -> Result<Value> {
    let (origin, receipt) = authorization(db, queued)?
        .ok_or("Selected share authorization no longer matches this snapshot")?;
    let capabilities =
        sync::api_at(owner, &origin, "GET", "/v2/projects/capabilities", None).await?;
    if capabilities["selectedSharing"] != 1 {
        return Err(SELECTED_SHARING_UPGRADE.into());
    }
    let source = queued["value"]["resource"]["source"].as_str().unwrap_or("");
    if !crate::agent_sessions::accepted(&queued["value"]["resource"], &capabilities) {
        return Err(crate::agent_sessions::service_upgrade(source).unwrap_or_default());
    }
    let device = queued["value"]["deviceId"]
        .as_str()
        .ok_or("Missing device")?;
    let registration = crate::device_metadata::registration(device, &capabilities);
    sync::post_device_registration(owner, &origin, registration, false).await?;
    if receipt["legacyReview"].is_string() {
        if let Some(recovered) = recover_legacy_share(
            owner,
            &origin,
            &queued["value"],
            capabilities["sessionUploadReconcile"] == 1,
        )
        .await?
        {
            return Ok(recovered);
        }
    }
    if crate::team_compact_session::compact(&queued["value"]["resource"]) {
        if capabilities["teamCompactSessions"] != 1 {
            return Err("409: The service does not accept compact team sessions.".into());
        }
        crate::team_compact_session::stage(owner, &origin, &queued["value"], true).await?;
    } else {
        if queued["value"]["resource"]["kind"] == "session"
            && capabilities["teamCompactSessions"] == 1
        {
            return Err("409: Review the session again to share a compact snapshot.".into());
        }
        crate::repair::upload(
            owner,
            queued["project"].as_str().ok_or("Missing project")?,
            &queued["value"]["resource"],
        )
        .await?;
    }
    let mut result = if receipt["requireApproval"] == true {
        let request = sync::api_at(
            owner, &origin, "POST", "/v2/governance/action",
            Some(&json!({"action":"submit","input":{"projectId":queued["project"],"change":queued["value"]}})),
        ).await?;
        json!({"status":"approval_required","request":request})
    } else {
        let change = &queued["value"];
        let path = crate::memory_upload_review::MemoryPush::from_capabilities(&capabilities)
            .selected_path(db, change, receipt["memoryEditedAtMs"].as_i64())?;
        let path = crate::intake_receipts::path(&path, capabilities["intake"] == 1);
        sync::api_at(owner, &origin, "POST", &path, Some(change)).await?
    };
    if result["status"] == "approval_required"
        && (receipt["requireApproval"] == true
            || result["request"]["decisionKind"] != "memory_conflict")
    {
        // A replay returns the stored decision. Reviews also considers later policy
        // and resource revisions, which can make a stored pending request stale.
        let requests = project_reviews(owner, &origin, &queued["project"]).await?;
        let request = matching_review(&requests, &queued["value"], owner)?
            .ok_or("Could not confirm the current review status")?;
        apply_review_outcome(&mut result, request)?;
    }
    Ok(result)
}

fn refused(error: &str) -> bool {
    error != crate::memory_upload_review::LOCAL_REVIEW
        && sync::terminal_error(error)
        && !sync::project_held_error(error)
}

fn supersede_refused(db: &Connection, receipt: &Value) -> Result<()> {
    let rows = db::rows(
        db,
        "SELECT json_object('id',o.id,'error',o.error)
         FROM outbox o JOIN meta r ON r.key='selected-share:'||o.id
         WHERE o.rowid < (SELECT rowid FROM outbox WHERE id=?1)
           AND o.path=?2 AND o.error IS NOT NULL AND o.project=?3
           AND json_extract(r.value,'$.projectId')=o.project
           AND json_extract(r.value,'$.status')='queued'
           AND json_extract(r.value,'$.accountId')=?4
           AND rtrim(json_extract(r.value,'$.serviceOrigin'),'/')=rtrim(?5,'/')
           AND json_extract(r.value,'$.localResourceId')=?6",
        &[
            &receipt["requestId"].as_str(),
            &QUEUE_PATH,
            &receipt["projectId"].as_str(),
            &receipt["accountId"].as_str(),
            &receipt["serviceOrigin"].as_str(),
            &receipt["localResourceId"].as_str(),
        ],
    )?;
    for row in rows {
        if row["error"].as_str().is_some_and(refused) {
            let id = row["id"].as_str().ok_or("Missing refused share request")?;
            db.execute("DELETE FROM outbox WHERE id=?", [id])
                .map_err(|e| e.to_string())?;
            db.execute("UPDATE meta SET value=json_set(value,'$.status','superseded') WHERE key='selected-share:'||?", [id])
                .map_err(|e| e.to_string())?;
            db.execute("DELETE FROM meta WHERE key LIKE 'share-preview:%' AND json_extract(value,'$.change.id')=?", [id])
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Persist the receipt with its outbox update. An owner decision keeps the
/// original request retryable even after the sender closes the app.
pub fn complete(db: &Connection, queued: &Value, result: &Value) -> Result<bool> {
    let id = queued["id"].as_str().ok_or("Missing share request")?;
    let mut receipt = db::get(db, &format!("selected-share:{id}"))?;
    let outcome = crate::context_sharing::memory_outcome(queued, &result["receipt"])?;
    let status = result["status"]
        .as_str()
        .ok_or("Missing selected share status")?;
    let status = match (status, outcome) {
        ("published", Some(status)) => status,
        ("rejected", Some("rejected")) => "rejected",
        ("held", Some("held")) => "held",
        ("rejected" | "held", _) | (_, Some(_)) => {
            return Err("Invalid selected memory decision".into())
        }
        (status, None) => status,
    };
    match status {
        "published" | "conflict" | "rejected" | "held" => {
            let actual = &result["receipt"]["event"]["resource"];
            let selected = &queued["value"]["resource"];
            if actual["resourceId"] != selected["resourceId"]
                || actual["projectId"] != queued["project"]
                || actual["kind"] != selected["kind"]
                || (status == "published"
                    && selected["kind"] == "session"
                    && actual["files"] != selected["files"])
            {
                return Err("Share receipt differs from the selected resource".into());
            }
            if status == "conflict"
                && !result["receipt"]["event"]["conflicts"]
                    .as_array()
                    .is_some_and(|items| {
                        items.iter().any(|item| {
                            item["id"] == queued["id"]
                                && item["candidate"]["files"] == selected["files"]
                        })
                    })
            {
                return Err("Conflict receipt did not retain the selected snapshot".into());
            }
            crate::memory_upload_review::apply_memory_event(db, &result["receipt"], outcome)?;
            if status == "published"
                && !crate::agent_sessions::snapshot_source(&actual["source"])
                && actual["resourceId"] == receipt["localResourceId"]
                && actual["files"] == selected["files"]
                && receipt["paths"]
                    .as_array()
                    .is_some_and(|paths| !paths.is_empty())
            {
                let project =
                    governance::project(db, queued["project"].as_str().ok_or("Missing project")?)?;
                if sources::for_resource(&project, actual).is_some_and(|source| {
                    source["path"] == receipt["path"]
                        && source["folderIdentity"] == receipt["folderIdentity"]
                }) {
                    let resource_id = actual["resourceId"].as_str().ok_or("Missing resource")?;
                    let mut binding = indexer::binding(db, resource_id)?;
                    let hash = indexer::manifest_hash(&selected["files"]);
                    binding["base"] = actual.clone();
                    binding["paths"] = receipt["paths"].clone();
                    binding["nativeId"] = receipt["nativeId"].clone();
                    binding["lastSeenHash"] = json!(hash);
                    binding["writeGuard"] = json!(hash);
                    binding["guards"] = json!(vec![
                        hash;
                        receipt["paths"]
                            .as_array()
                            .ok_or("Missing paths")?
                            .len()
                    ]);
                    binding["reviewedRevision"] = actual["revision"].clone();
                    binding["installationState"] = json!("current");
                    db::upsert(
                        db,
                        "bindings",
                        resource_id,
                        queued["project"].as_str().ok_or("Missing project")?,
                        &binding,
                    )?;
                }
            }
        }
        "approval_required" | "review_closed" => {
            if result["request"]["id"] != queued["id"]
                || result["request"]["resourceId"] != queued["value"]["resource"]["resourceId"]
                || result["request"]["projectId"] != queued["project"]
                || (result["request"]["decisionKind"] == "memory_conflict"
                    && (queued["value"]["resource"]["kind"] != "memory"
                        || (status == "approval_required"
                            && result["request"]["status"] != "pending")))
            {
                return Err("Approval request differs from the selected resource".into());
            }
        }
        _ => return Err("Invalid selected share receipt".into()),
    }
    if crate::agent_sessions::snapshot_source(&queued["value"]["resource"]["source"]) {
        remember_shared_session(db, queued, &receipt, status, result)?;
    }
    if !matches!(status, "held" | "rejected")
        && (status != "review_closed" || result["request"]["status"] == "approved")
    {
        supersede_refused(db, &receipt)?;
    }
    receipt["status"] = json!(status);
    receipt["result"] = result.clone();
    receipt["result"]["status"] = json!(status);
    crate::intake_receipts::record_summary(db, &queued["value"], &result["receipt"])?;
    db::set(db, &format!("selected-share:{id}"), &receipt)?;
    let waiting = awaiting_owner(&receipt);
    if waiting {
        db.execute(
            "UPDATE outbox SET error=? WHERE id=?",
            params![OWNER_DECISION_PENDING, id],
        )
    } else {
        db.execute("DELETE FROM outbox WHERE id=?", [id])
    }
    .map_err(|error| error.to_string())?;
    Ok(waiting)
}

/// Record which Pi, OpenCode or Antigravity session on this Mac a snapshot was
/// made from: `lastSeenHash` is the session's own manifest and `writeGuard` the
/// snapshot's, which differ for a compact or redacted snapshot. A conflict or a
/// suggestion is recorded too, because the person's version can still become
/// the shared one.
fn remember_shared_session(
    db: &Connection,
    queued: &Value,
    receipt: &Value,
    status: &str,
    result: &Value,
) -> Result<()> {
    let selected = &queued["value"]["resource"];
    // A receipt queued by an earlier version has no session manifest.
    let (Some(native_id), Some(native)) = (
        receipt["nativeId"].as_str(),
        receipt["nativeManifest"].as_str(),
    ) else {
        return Ok(());
    };
    if !matches!(status, "published" | "conflict" | "approval_required")
        || selected["resourceId"] != receipt["localResourceId"]
    {
        return Ok(());
    }
    let project_id = queued["project"].as_str().ok_or("Missing project")?;
    let project = governance::project(db, project_id)?;
    if !sources::for_resource(&project, selected).is_some_and(|source| {
        source["path"] == receipt["path"] && source["folderIdentity"] == receipt["folderIdentity"]
    }) {
        return Ok(());
    }
    let resource_id = selected["resourceId"].as_str().ok_or("Missing resource")?;
    let mut binding = indexer::binding(db, resource_id)?;
    let paths = binding["paths"].as_array().map_or(0, Vec::len);
    // An OpenCode copy's binding keeps its mirror path and the base it was
    // opened with. Once every path of a binding is gone, Orka 0.3.34 and
    // earlier send a deletion at the binding's base, so that base must not
    // follow a share.
    if paths == 0 {
        binding["paths"] = json!([]);
        binding["nativeId"] = json!(native_id);
        if status == "published" {
            let shared = &result["receipt"]["event"]["resource"];
            binding["base"] = shared.clone();
            binding["reviewedRevision"] = shared["revision"].clone();
            binding["installationState"] = json!("current");
        }
    }
    binding["lastSeenHash"] = json!(native);
    binding["writeGuard"] = json!(indexer::manifest_hash(&selected["files"]));
    binding["guards"] = json!(vec![native; paths]);
    db::upsert(db, "bindings", resource_id, project_id, &binding)
}

pub async fn command(action: &str, input: &Value) -> Result<Value> {
    command_bound(action, input, None).await
}

pub(crate) async fn plugin_command(
    action: &str,
    input: &Value,
    binding: &dyn crate::host::AssistantConnection,
) -> Result<Value> {
    command_bound(action, input, Some(binding)).await
}

async fn command_bound(
    action: &str,
    input: &Value,
    binding: Option<&dyn crate::host::AssistantConnection>,
) -> Result<Value> {
    let check = || binding.map_or(Ok(()), |binding| binding.check_current());
    check()?;
    // The service refuses a consumer's share, so nothing is prepared or
    // queued unless the service says this user contributes now. That check
    // can rewrite every project, so it holds the whole workspace.
    let consumer = |project: &Value| {
        matches!(action, "preview_share" | "share_selected")
            && project["knowledgeRole"] == "consumer"
    };
    // Listing and previewing refresh the catalog, which holds SQLite's write
    // lock while it scans. Skills scan only skill folders, so they refresh
    // beside other projects' syncs, as handoff skill discovery does. Memories
    // walk the repository, and sessions and plans read the assistants'
    // history, so, as in the Library, they refresh with the whole workspace.
    let long_scan =
        matches!(action, "list_local_resources" | "preview_share") && input["kind"] != "skill";
    let workspace = |project: &Value| long_scan || consumer(project);
    let project = context(&db::open()?, input)?;
    let mut prepared = input.clone();
    let configured = action == "preview_share" && !consumer(&project);
    if configured {
        // Ask the service what it accepts before waiting for a lock.
        configure_team_preview(&mut prepared).await;
    }
    let (_lock, mut project) = hold(input, project, workspace, check).await?;
    let mut db = db::open()?;
    // A sync of another project can write between this tool's reads and writes.
    db.set_transaction_behavior(rusqlite::TransactionBehavior::Immediate);
    if consumer(&project) {
        let owner = input["accountId"].as_str().ok_or("Sign in required")?;
        project = projects::refuse_consumer(&db, owner, project).await?;
        context(&db::open()?, input)?;
        check()?;
    }
    match action {
        "list_local_resources" => catalog(&db, &project, input),
        "preview_share" => {
            if !configured {
                configure_team_preview(&mut prepared).await;
                context(&db::open()?, input)?;
                check()?;
            }
            preview(&db, &project, &prepared)
        }
        "share_selected" => {
            let receipt = queue(&db, &project, input)?;
            if (receipt["status"] == "approval_required" && !awaiting_owner(&receipt))
                || (receipt["status"] == "review_closed"
                    && receipt["result"]["request"]["status"] == "stale")
            {
                let result = replay_review(&db, input, receipt).await?;
                context(&db::open()?, input)?;
                check()?;
                return Ok(result);
            }
            if receipt["status"] != "queued" {
                return Ok(public_receipt(&receipt));
            }
            let id = receipt["requestId"]
                .as_str()
                .ok_or("Missing share request")?;
            let queued = db::rows(&db,"SELECT json_object('id',id,'project',project,'path',path,'value',json(value),'error',error) FROM outbox WHERE id=?",&[&id])?.into_iter().next().ok_or("Queued share unavailable")?;
            let owner = input["accountId"].as_str().ok_or("Sign in required")?;
            if crate::memory_upload_review::held(&queued) {
                return Ok(
                    json!({"requestId":id,"status":"queued","error":queued["error"],"automaticSharingChanged":false}),
                );
            }
            // Still holding the project, so the sync this share requested
            // can't send the same item.
            let attempt = send(&db, owner, &queued).await;
            match attempt {
                Ok(result) => {
                    let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
                    complete(&tx, &queued, &result)?;
                    tx.commit().map_err(|e| e.to_string())?;
                    Ok(public_receipt(&db::get(
                        &db,
                        &format!("selected-share:{id}"),
                    )?))
                }
                Err(error) => {
                    let error = if error == crate::memory_upload_review::CONTEXT_LIMIT
                        && crate::memory_upload_review::learned(
                            QUEUE_PATH,
                            &queued["value"]["resource"],
                        ) {
                        crate::memory_upload_review::LOCAL_REVIEW.to_owned()
                    } else {
                        error
                    };
                    sync::record_upload_failure(&db, &queued, &error)?;
                    Ok(queued_receipt(id, &error))
                }
            }
        }
        _ => Err("Unknown local sharing operation".into()),
    }
}

/// Waits a few seconds for the project's lock, or for the whole workspace
/// when `workspace` says the work needs it, and returns the project as it is
/// once held.
async fn hold(
    input: &Value,
    mut project: Value,
    workspace: impl Fn(&Value) -> bool,
    check: impl Fn() -> Result<()>,
) -> Result<(projects::OperationLock, Value)> {
    let deadline = std::time::Instant::now() + projects::TOOL_WAIT;
    let mut whole = workspace(&project);
    loop {
        let id = project["id"].as_str().ok_or("Missing project")?;
        let wait = deadline.saturating_duration_since(std::time::Instant::now());
        let lock = projects::wait_for_scope_async((!whole).then(|| id.to_owned()), wait).await?;
        check()?;
        project = context(&db::open()?, input)?;
        if whole || !workspace(&project) {
            return Ok((lock, project));
        }
        // A sync changed the role while this waited.
        drop(lock);
        whole = true;
    }
}

pub(crate) fn queued_receipt(id: &str, error: &str) -> Value {
    let error = crate::agent_sessions::current_service_upgrade_message(error);
    let error = error.as_ref();
    let mut receipt =
        json!({"requestId":id,"status":"queued","error":error,"automaticSharingChanged":false});
    if error == SELECTED_SHARING_UPGRADE || crate::agent_sessions::service_upgrade_error(error) {
        receipt["reason"] = json!("unsupported");
    } else if sync::project_held_error(error) {
        receipt["reason"] = json!("project_inactive");
    } else if sync::terminal_error(error) {
        receipt["reason"] = json!("rejected");
    }
    receipt
}

fn public_receipt(receipt: &Value) -> Value {
    let mut result = json!({"requestId":receipt["requestId"],"status":receipt["status"],"automaticSharingChanged":false});
    if !receipt["result"].is_null() {
        result["result"] = receipt["result"].clone();
    }
    result
}

#[cfg(test)]
mod legacy_tests {
    use super::*;

    #[test]
    fn recovery_uses_current_project_versions_and_the_senders_exact_review() {
        let change = json!({"id":"review","projectId":"project","baseRevision":1,"resource":{"resourceId":"item"}});
        let mut snapshot = json!({"governed":true,"reset":true,"hasMore":false,"requests":[],"events":[{"resource":{"projectId":"project","resourceId":"item","revision":1}}]});
        assert!(!legacy_base_changed(&snapshot, &change, "sender").unwrap());
        snapshot["events"][0]["resource"]["revision"] = json!(2);
        assert!(legacy_base_changed(&snapshot, &change, "sender").unwrap());
        snapshot["requests"] =
            json!([{"id":"review","projectId":"project","resourceId":"item","author":"other"}]);
        assert!(legacy_base_changed(&snapshot, &change, "sender").unwrap());
        snapshot["requests"][0]["author"] = json!("sender");
        assert!(!legacy_base_changed(&snapshot, &change, "sender").unwrap());
        snapshot["reset"] = json!(false);
        assert!(legacy_base_changed(&snapshot, &change, "sender").is_err());
        snapshot["governed"] = json!(false);
        assert_eq!(
            legacy_base_changed(&snapshot, &change, "sender").unwrap_err(),
            LEGACY_UNGOVERNED
        );
    }
}
