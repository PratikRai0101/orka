use crate::{context_sharing, db, memory_upload, selective_sharing, sync};
use rusqlite::{params, Connection, Transaction, TransactionBehavior};
use serde_json::{json, Value};
use std::path::Path;

pub(crate) const CONTEXT_LIMIT: &str = "503: Memory consolidation pending: jev_context_limit";
pub(crate) const LOCAL_REVIEW: &str =
    "409: This memory exceeds the service's consolidation limit. Review the queued snapshot.";

pub(crate) fn learned(path: &str, resource: &Value) -> bool {
    matches!(
        path,
        "/v2/sync/push" | context_sharing::QUEUE_PATH | selective_sharing::QUEUE_PATH
    ) && memory_upload::learned(resource)
        && resource["deleted"] != true
}

/// Confirm the file timestamp belongs to the exact bytes in the prepared memory.
pub(crate) fn verified_edit_time(resource: &Value, path: &Path) -> Option<i64> {
    if !learned("/v2/sync/push", resource)
        || resource["logicalPath"]
            .as_str()
            .is_some_and(|path| path.starts_with("codex/entries/"))
    {
        return None;
    }
    let [file] = resource["files"].as_array()?.as_slice() else {
        return None;
    };
    if file["path"] != "content.md" {
        return None;
    }
    let stamp =
        crate::scan_cache::verified_stamp(path, file["hash"].as_str()?, file["size"].as_u64()?)?;
    i64::try_from(stamp.modified / 1_000_000)
        .ok()
        .filter(|time| *time > 0)
}

pub(crate) fn edit_time_from_paths(resource: &Value, paths: &Value) -> Option<i64> {
    let [path] = paths.as_array()?.as_slice() else {
        return None;
    };
    verified_edit_time(resource, Path::new(path.as_str()?))
}

// Keep local-only data outside the frozen v2 payload, including on desktop rollback.
fn edit_time_key(id: &str) -> String {
    format!("memory-edit-time:{id}")
}

pub(crate) fn freeze_edit_time(
    db: &Connection,
    change: &Value,
    time: Option<i64>,
) -> db::Result<()> {
    if let Some(time) = time {
        let id = change["id"].as_str().ok_or("Missing memory request")?;
        db.execute(
            "INSERT OR IGNORE INTO meta(key,value) VALUES(?,?)",
            params![edit_time_key(id), time.to_string()],
        )
        .map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub(crate) fn request_edit_time(db: &Connection, id: &str) -> db::Result<Option<i64>> {
    Ok(db::get(db, &edit_time_key(id))?.as_i64())
}

pub(crate) fn queued_edit_time(db: &Connection, queued: &Value) -> db::Result<Option<i64>> {
    let id = queued["id"].as_str().ok_or("Missing memory request")?;
    if queued["path"] == selective_sharing::QUEUE_PATH {
        return Ok(db::get(db, &format!("selected-share:{id}"))?["memoryEditedAtMs"].as_i64());
    }
    request_edit_time(db, id)
}

pub(crate) fn held(queued: &Value) -> bool {
    learned(
        queued["path"].as_str().unwrap_or(""),
        &queued["value"]["resource"],
    ) && matches!(
        queued["error"].as_str(),
        Some(CONTEXT_LIMIT | LOCAL_REVIEW | selective_sharing::OWNER_DECISION_PENDING)
    )
}

/// Governance migrations must not replace a direct request after the user has
/// retried its frozen snapshot, or after its first opted-in dispatch might have committed.
pub(crate) fn preserve_direct(db: &Connection, row: &Value) -> db::Result<()> {
    if row["path"] == "/v2/sync/push" && learned("/v2/sync/push", &row["value"]["resource"]) {
        let id = row["id"].as_str().ok_or("Missing memory request")?;
        db::set(db, &format!("reviewed-memory-push:{id}"), &json!(true))?;
    }
    Ok(())
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum MemoryPush {
    #[default]
    Legacy,
    OwnerReview,
    QuietHold,
}

impl MemoryPush {
    pub(crate) fn from_capabilities(capabilities: &Value) -> Self {
        if capabilities["memoryHold"] == 1 {
            Self::QuietHold
        } else if capabilities["memoryDecisionPush"] == 1 {
            Self::OwnerReview
        } else {
            Self::Legacy
        }
    }

    pub(crate) fn selected_path(
        self,
        db: &Connection,
        change: &Value,
        edited_at: Option<i64>,
    ) -> db::Result<String> {
        let path = match self {
            Self::QuietHold => "/v2/sharing/selected?memoryDecision=2",
            _ => "/v2/sharing/selected?memoryDecision=1",
        };
        self.with_edit_time(db, path, change, edited_at)
    }

    fn with_edit_time(
        self,
        db: &Connection,
        path: &str,
        change: &Value,
        edited_at: Option<i64>,
    ) -> db::Result<String> {
        let mut path = path.to_owned();
        let Some(edited_at) = edited_at.filter(|time| *time > 0) else {
            return Ok(path);
        };
        if self != Self::QuietHold || !learned("/v2/sync/push", &change["resource"]) {
            return Ok(path);
        }
        if crate::settings::memory_newest_edit_wins(db)? {
            path.push_str("&memoryConflict=newest");
        }
        path.push_str(&format!("&memoryEditedAtMs={edited_at}"));
        Ok(path)
    }

    pub(crate) fn push_path(self, db: &Connection, change: &Value) -> db::Result<String> {
        let path = "/v2/sync/push";
        if !learned(path, &change["resource"]) {
            return Ok(path.to_owned());
        }
        let path = match self {
            Self::Legacy => path,
            Self::OwnerReview => "/v2/sync/push?memoryDecision=1",
            Self::QuietHold => "/v2/sync/push?memoryDecision=2",
        };
        if self != Self::QuietHold {
            return Ok(path.to_owned());
        }
        let edited_at =
            request_edit_time(db, change["id"].as_str().ok_or("Missing memory request")?)?;
        self.with_edit_time(db, path, change, edited_at)
    }
}

pub(crate) async fn supported(owner: &str, origin: &str) -> db::Result<MemoryPush> {
    match sync::api_at(owner, origin, "GET", "/v2/projects/capabilities", None).await {
        Ok(capabilities) => Ok(MemoryPush::from_capabilities(&capabilities)),
        Err(error) if error.starts_with("404:") => Ok(MemoryPush::Legacy),
        Err(error) => Err(error),
    }
}

pub(crate) async fn push(
    db: &Connection,
    owner: &str,
    origin: &str,
    change: &Value,
    mode: MemoryPush,
) -> db::Result<Value> {
    let path = mode.push_path(db, change)?;
    sync::api_at(owner, origin, "POST", &path, Some(change)).await
}

/// A verified held receipt can arrive before the next pull refreshes the full hold list.
pub(crate) fn apply_memory_event(
    db: &Connection,
    receipt: &Value,
    outcome: Option<&str>,
) -> db::Result<()> {
    let event = &receipt["event"];
    sync::apply_receipt_event(db, event)?;
    if outcome == Some("held") && receipt["memoryDecision"]["withholdContext"] == true {
        let resource = &event["resource"];
        let project = resource["projectId"].as_str().ok_or("Missing project")?;
        let id = resource["resourceId"].as_str().ok_or("Missing resource")?;
        let request = receipt["memoryDecision"]["requestId"]
            .as_str()
            .ok_or("Missing request")?;
        let applied = format!("acknowledged-memory-hold:{project}:{request}");
        // A pull can already have resolved this dispute. Retried ACKs are
        // immutable, so neither an older event nor a duplicate may hide it again.
        if db::get(db, &applied)? == true ||
            db.query_row(
                "SELECT json_extract(value, '$.revision') FROM resources WHERE project=? AND id=?",
                params![project, id], |row| row.get::<_, i64>(0),
            ).map_err(|err| err.to_string())? > resource["revision"].as_i64().ok_or("Missing revision")? {
            return Ok(());
        }
        let key = format!("held-memory-ids:{project}");
        let ids = db::get(db, &key)?;
        // A local derivative can repeat the held fact before the next server pull.
        let withheld = db::rows(
            db,
            "WITH RECURSIVE held(id) AS (
            SELECT ?1 UNION SELECT value FROM json_each(?2) WHERE type='text'
            UNION SELECT r.id FROM resources r, json_each(r.value,'$.contextSources') ref
            JOIN held h ON ref.value=h.id WHERE r.project=?3
        ) SELECT json_quote(id) FROM held ORDER BY id",
            &[&id, &ids.to_string(), &project],
        )?;
        db::set(db, &key, &json!(withheld))?;
        db::set(db, &applied, &json!(true))?;
    }
    Ok(())
}

fn same_request(queued: &Value, request: &Value) -> bool {
    let change = &queued["value"];
    queued["id"].is_string()
        && queued["id"] == change["id"]
        && change["projectId"].is_string()
        && queued["project"] == change["projectId"]
        && change["resource"]["resourceId"].is_string()
        && learned(queued["path"].as_str().unwrap_or(""), &change["resource"])
        && request["decisionKind"] == "memory_conflict"
        && request["id"] == change["id"]
        && request["projectId"] == change["projectId"]
        && request["resourceId"] == change["resource"]["resourceId"]
}

pub(crate) fn record_pending(db: &Connection, queued: &Value, result: &Value) -> db::Result<()> {
    if result["status"] != "approval_required"
        || result["request"]["status"] != "pending"
        || !same_request(queued, &result["request"])
    {
        return Err(
            "The owner review differs from the queued memory. The original edit is preserved."
                .into(),
        );
    }
    let id = queued["id"].as_str().ok_or("Missing request")?;
    let project = queued["project"].as_str().ok_or("Missing project")?;
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    // JSON key order and whitespace vary among desktop versions and SQLite JSON updates.
    // Inspect the current frozen value under the writer lock before marking it acknowledged.
    let active=db::rows(&tx,"SELECT json_object('project',project,'path',path,'change',json(value)) FROM outbox WHERE id=?", &[&id])?;
    if let Some(active) = active.first() {
        if active["project"] != queued["project"]
            || active["path"] != queued["path"]
            || active["change"] != queued["value"]
        {
            return Err("The owner review differs from the current queued memory.".into());
        }
        tx.execute(
            "UPDATE outbox SET error=? WHERE id=?",
            params![selective_sharing::OWNER_DECISION_PENDING, id],
        )
        .map_err(|e| e.to_string())?;
    } else if memory_upload::applies(queued) {
        // Capture can retire the in-flight change before its committed response arrives.
        let draft_id = queued["value"]["contextDraft"]
            .as_str()
            .ok_or("Missing draft")?;
        let drafts = db::rows(
            &tx,
            "SELECT value FROM drafts WHERE project=? AND id=?",
            &[&project, &draft_id],
        )?;
        if let Some(mut draft) = drafts.into_iter().next() {
            let entry = &mut draft["retiredMemoryUploads"][id];
            if entry["change"] == queued["value"]
                && matches!(entry["status"].as_str(), Some("unknown" | "checked"))
            {
                entry["status"] = json!("pending");
                db::upsert(&tx, "drafts", draft_id, project, &draft)?;
            }
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) fn terminal_status<'a>(queued: &Value, requests: &'a Value) -> Option<&'a str> {
    let request = requests
        .as_array()?
        .iter()
        .find(|request| same_request(queued, request))?;
    if request["retained"] == true && request["status"] == "rejected" {
        return Some("held");
    }
    match request["status"].as_str()? {
        status @ ("approved" | "rejected") => Some(status),
        _ => None,
    }
}

pub(crate) fn check_terminal(queued: &Value, result: &Value, status: &str) -> db::Result<()> {
    let receipt = if queued["path"] == selective_sharing::QUEUE_PATH {
        &result["receipt"]
    } else {
        result
    };
    if context_sharing::memory_outcome(queued, receipt)?.is_none()
        || receipt["memoryDecision"]["status"] != status
    {
        return Err(
            "The service has not confirmed the reviewed memory. The original edit is preserved."
                .into(),
        );
    }
    Ok(())
}

/// Keep held rows as ordering barriers, without consuming a send slot or uploading blobs.
pub(crate) async fn refresh_waiting(
    db: &Connection,
    owner: &str,
    project: &Value,
    queue: &mut [Value],
) -> db::Result<Option<MemoryPush>> {
    let id = project["id"].as_str().ok_or("Missing project")?;
    let pending = queue
        .iter()
        .any(|row| held(row) && row["error"] == selective_sharing::OWNER_DECISION_PENDING);
    let archived = db::rows(db, "SELECT json_object('id',id) FROM drafts WHERE project=? AND EXISTS (SELECT 1 FROM json_each(drafts.value,'$.retiredMemoryUploads') h WHERE json_extract(h.value,'$.status') IN ('unknown','checked','pending'))", &[&id])?;
    let requests = if !pending && archived.is_empty() {
        Value::Null
    } else if project["governed"] == true {
        db::get(db, &format!("governance:{id}"))?["requests"].clone()
    } else {
        // Ungoverned pulls omit requests. Refresh only while a frozen submission needs a decision.
        let origin = db::get(db, "config")?;
        match selective_sharing::project_reviews(
            owner,
            origin["apiUrl"].as_str().ok_or("Choose a service")?,
            &project["id"],
        )
        .await
        {
            Ok(requests) => requests,
            Err(error) if error.starts_with("403:") || error.starts_with("404:") => Value::Null,
            Err(error) => return Err(error),
        }
    };
    if let Some(requests) = requests.as_array().filter(|_| !archived.is_empty()) {
        let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        for item in archived {
            let draft_id = item["id"].as_str().ok_or("Missing draft")?;
            // Re-read after the network call, preserving captures and edits that happened meanwhile.
            let drafts = db::rows(
                &tx,
                "SELECT value FROM drafts WHERE project=? AND id=?",
                &[&id, &draft_id],
            )?;
            if let Some(mut draft) = drafts.into_iter().next() {
                if memory_upload::refresh(&mut draft, requests, false, Some(owner)) {
                    db::upsert(&tx, "drafts", draft_id, id, &draft)?;
                }
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
    }
    // A definitive size refusal is retryable once the service can retain the frozen edit.
    let mut mode = None;
    if queue
        .iter()
        .any(|row| held(row) && matches!(row["error"].as_str(), Some(CONTEXT_LIMIT | LOCAL_REVIEW)))
    {
        let config = db::get(db, "config")?;
        if let Some(origin) = config["apiUrl"].as_str() {
            mode = supported(owner, origin).await.ok();
        }
    }
    for row in queue.iter_mut().filter(|row| held(row)) {
        if mode == Some(MemoryPush::QuietHold)
            && matches!(row["error"].as_str(), Some(CONTEXT_LIMIT | LOCAL_REVIEW))
        {
            let changed = db
                .execute(
                    "UPDATE outbox SET error=NULL WHERE id=? AND project=? AND error=?",
                    params![row["id"].as_str(), id, row["error"].as_str()],
                )
                .map_err(|e| e.to_string())?;
            if changed == 1 {
                row["error"] = Value::Null;
                continue;
            }
        }
        if row["error"] == CONTEXT_LIMIT {
            // A previous desktop already received the definitive refusal.
            db.execute(
                "UPDATE outbox SET error=? WHERE id=? AND project=? AND error=?",
                params![LOCAL_REVIEW, row["id"].as_str(), id, CONTEXT_LIMIT],
            )
            .map_err(|e| e.to_string())?;
            row["error"] = json!(LOCAL_REVIEW);
        }
        if row["error"] == selective_sharing::OWNER_DECISION_PENDING {
            row["memoryDecisionStatus"] = json!(terminal_status(row, &requests));
        }
        row["waitForMemoryReview"] = json!(row["memoryDecisionStatus"].is_null());
    }
    Ok(mode)
}

/// Recover the original receipt only. Re-uploading blobs or falling back to a new
/// suggestion would be incorrect after an owner settled the frozen request.
pub(crate) async fn replay(
    db: &Connection,
    owner: &str,
    origin: &str,
    queued: &Value,
) -> db::Result<Value> {
    let mode = supported(owner, origin).await?;
    if queued["path"] == selective_sharing::QUEUE_PATH {
        return selective_sharing::replay_owner_decision(db, owner, queued, mode).await;
    }
    if mode == MemoryPush::Legacy {
        return Err("Update the Thencee service to recover the original owner decision.".into());
    }
    let change = context_sharing::wire_change(queued)?;
    push(db, owner, origin, &change, mode).await
}

/// Preserve the submitted manifests independently of subsequent source-file edits. A
/// matching context draft retains its native-source metadata and remains manually reviewable.
pub(crate) fn keep_private(db: &Connection, queued: &Value) -> db::Result<String> {
    let project = queued["project"].as_str().ok_or("Missing project")?;
    let id = queued["id"].as_str().ok_or("Missing request")?;
    let resource = &queued["value"]["resource"];
    let existing = if let Some(id) = queued["value"]["contextDraft"].as_str() {
        db::rows(
            db,
            "SELECT value FROM drafts WHERE id=? AND project=?",
            &[&id, &project],
        )?
        .into_iter()
        .find(|d| {
            d["requestId"] == queued["id"]
                && d["submission"]["resource"] == *resource
                && d["status"] == "local"
        })
    } else {
        None
    };
    let mut draft = existing.unwrap_or_else(|| json!({"id":uuid::Uuid::new_v4().to_string(),"projectId":project,
        "createdAt":db::now(),"baseRevision":queued["value"]["baseRevision"],"resource":resource,"paths":[]}));
    if let Some(edited_at) = queued_edit_time(db, queued)? {
        draft["memoryEditedAtMs"] = json!(edited_at);
    }
    draft["status"] = json!("local");
    draft["automaticSharing"] = json!(false);
    draft["conflictReview"] = json!(true);
    for key in ["requestId", "submission", "request"] {
        draft.as_object_mut().unwrap().remove(key);
    }
    let draft_id = draft["id"].as_str().ok_or("Missing draft")?;
    db::upsert(db, "drafts", draft_id, project, &draft)?;
    if queued["path"] == selective_sharing::QUEUE_PATH {
        let key = format!("selected-share:{id}");
        let mut receipt = db::get(db, &key)?;
        if selective_sharing::authorized_origin(db, queued)?.is_none() {
            return Err("Selected share differs from the queued memory.".into());
        }
        receipt["status"] = json!("kept_local");
        receipt["result"] = json!({"status":"kept_local","draftId":draft_id});
        db::set(db, &key, &receipt)?;
    }
    Ok(draft_id.to_owned())
}
