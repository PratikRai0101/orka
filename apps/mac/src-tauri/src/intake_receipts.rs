use crate::db::{self, Result};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::HashSet;
use uuid::Uuid;

const SERVICE: &str = "intakeService";
const QUEUE_SERVICE: &str = "intakeQueueService";
const MAX_ACKS: usize = 200;
const RETENTION_SECONDS: i64 = 90 * 24 * 60 * 60;
const RECENT: usize = 20;
/// The most receipts read to find the latest upload of `RECENT` items. A few
/// sessions that upload all day can hold hundreds of the newest receipts, and
/// the list still fills from the items behind them.
const RECENT_WALK: usize = 2000;
/// When the service decided a receipt, in microseconds, or the second this Mac
/// saw a summary. `intake_receipts_decided` indexes this expression.
const DECIDED: &str = "coalesce(decided_at,seen_at*1000000)";

/// Remember support only for the service that supplied the capability.
pub(crate) fn remember_service(db: &Connection, origin: &str, enabled: bool) -> Result<()> {
    remember_capability(db, SERVICE, origin, enabled)
}

pub(crate) fn remember_queue(db: &Connection, origin: &str, enabled: bool) -> Result<()> {
    remember_capability(db, QUEUE_SERVICE, origin, enabled)
}

fn remember_capability(db: &Connection, key: &str, origin: &str, enabled: bool) -> Result<()> {
    let service = json!({"origin": origin.trim_end_matches('/'), "enabled": enabled});
    if db::get(db, key)? != service {
        db::set(db, key, &service)?;
    }
    Ok(())
}

pub(crate) fn supported(db: &Connection, origin: &str) -> Result<bool> {
    capability(db, SERVICE, origin)
}

pub(crate) fn queue_supported(db: &Connection, origin: &str) -> Result<bool> {
    capability(db, QUEUE_SERVICE, origin)
}

fn capability(db: &Connection, key: &str, origin: &str) -> Result<bool> {
    let service = db::get(db, key)?;
    Ok(service["origin"] == origin.trim_end_matches('/') && service["enabled"] == true)
}

/// Keep the route stored in the outbox unchanged. Negotiate on dispatch.
pub(crate) fn path(path: &str, enabled: bool) -> Cow<'_, str> {
    if enabled {
        with_version(path, 1).into()
    } else {
        path.into()
    }
}

fn with_version(path: &str, version: u8) -> String {
    let separator = if path.contains('?') { '&' } else { '?' };
    format!("{path}{separator}intake={version}")
}

/// The immutable request which may already be running in the intake worker.
/// Keep it until the matching outbox row is removed, including on a lost reply.
#[derive(Deserialize, Serialize)]
pub(crate) struct Dispatch {
    path: String,
    pub(crate) change: Value,
}

impl Dispatch {
    pub(crate) fn freeze(db: &Connection, path: String, change: &Value) -> Result<Self> {
        let request = change["id"].as_str().ok_or("Missing request ID")?;
        let dispatch = Self {
            path,
            change: change.clone(),
        };
        db::set(db, &dispatch_key(request), &json!(dispatch))?;
        Ok(dispatch)
    }

    pub(crate) fn load(db: &Connection, project: &str, request: &str) -> Result<Option<Self>> {
        let value = db::get(db, &dispatch_key(request))?;
        if value.is_null() {
            return Ok(None);
        }
        let dispatch: Self = serde_json::from_value(value)
            .map_err(|_| "Could not read the queued intake request")?;
        if dispatch.change["projectId"] != project || dispatch.change["id"] != request {
            return Err("The queued intake request belongs to a different upload".into());
        }
        Ok(Some(dispatch))
    }

    pub(crate) fn enqueue_path(&self) -> String {
        with_version(&self.path, 2)
    }

    pub(crate) fn replay_path(&self) -> String {
        with_version(&self.path, 1)
    }
}

fn dispatch_key(request: &str) -> String {
    format!("intake-dispatch:{request}")
}

fn uuid(value: &Value) -> Option<String> {
    Uuid::parse_str(value.as_str()?)
        .ok()
        .map(|id| id.to_string())
}

fn outcome(value: &Value) -> Option<&str> {
    value.as_str().filter(|value| {
        matches!(
            *value,
            "queued" | "kept" | "merged" | "held" | "dropped" | "rejected"
        )
    })
}

pub(crate) fn queue_outcome(reply: &Value) -> Option<&str> {
    if reply["event"].is_null() && uuid(&reply["id"]).is_some() {
        outcome(&reply["outcome"])
    } else {
        None
    }
}

/// The only successful push reply without a resource event. The service
/// verified that this upload left the existing revision and its metadata intact.
pub(crate) fn unchanged(reply: &Value) -> bool {
    reply["event"].is_null()
        && reply["conflict"] == false
        && reply["outcome"] == "dropped"
        && reply["reason"] == "unchanged"
        && uuid(&reply["id"]).is_some()
}

/// Remember just the intake summary when the upload succeeds. A full heartbeat
/// decision, even one recorded while the upload was still finishing, takes precedence.
pub(crate) fn record_summary(db: &Connection, change: &Value, reply: &Value) -> Result<()> {
    let (Some(id), Some(project), Some(request), Some(resource), Some(outcome)) = (
        uuid(&reply["id"]),
        uuid(&change["projectId"]),
        uuid(&change["id"]),
        uuid(&change["resource"]["resourceId"]),
        outcome(&reply["outcome"]),
    ) else {
        return Ok(());
    };
    let value = json!({
        "id": id,
        "projectId": project,
        "requestId": request,
        "resourceId": resource,
        "audience": "team",
        "kind": change["resource"]["kind"],
        "outcome": outcome,
        "reason": reply["reason"],
    });
    db.execute(
        "INSERT INTO intake_receipts(id,project,request,value,seen_at) VALUES(?1,?2,?3,?4,?5)
         ON CONFLICT(id) DO UPDATE SET value=excluded.value,seen_at=excluded.seen_at
         WHERE intake_receipts.project=excluded.project AND intake_receipts.request=excluded.request
            AND intake_receipts.decided_at IS NULL
            AND json_extract(intake_receipts.value,'$.outcome')='queued'
            AND json_extract(excluded.value,'$.outcome')<>'queued'",
        params![
            id,
            project,
            request,
            value.to_string(),
            chrono::Utc::now().timestamp()
        ],
    )
    .map(drop)
    .map_err(|error| error.to_string())
}

/// The latest decided upload of each item in `projects`, a query of project
/// IDs, newest first. Null while the configured service doesn't record receipts.
pub(crate) fn recent(db: &Connection, origin: &str, projects: &str) -> Result<Value> {
    if !supported(db, origin)? {
        return Ok(Value::Null);
    }
    let mut walk = db
        .prepare(&recent_walk(projects))
        .map_err(|error| error.to_string())?;
    let mut receipts = walk.query([]).map_err(|error| error.to_string())?;
    let (mut items, mut latest) = (HashSet::new(), Vec::new());
    while latest.len() < RECENT {
        let Some(receipt) = receipts.next().map_err(|error| error.to_string())? else {
            break;
        };
        let item: (String, Option<String>) = (
            receipt.get(1).map_err(|error| error.to_string())?,
            receipt.get(2).map_err(|error| error.to_string())?,
        );
        if items.insert(item) {
            latest.push(
                receipt
                    .get::<_, i64>(0)
                    .map_err(|error| error.to_string())?,
            );
        }
    }
    let rowids = latest
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    Ok(db::rows(
        db,
        &format!(
            "SELECT json_object('id',id,'projectId',project,
                'resourceId',json_extract(value,'$.resourceId'),'kind',json_extract(value,'$.kind'),
                'outcome',json_extract(value,'$.outcome'),'reason',json_extract(value,'$.reason'),
                'decidedAt',strftime('%Y-%m-%dT%H:%M:%SZ',{DECIDED}/1000000,'unixepoch'))
             FROM intake_receipts WHERE rowid IN ({rowids})
             ORDER BY {DECIDED} DESC,project DESC,rowid DESC"
        ),
        &[],
    )?
    .into())
}

/// The snapshot runs this every few seconds, so it walks the
/// `intake_receipts_decided` index newest first instead of sorting the table,
/// and skips other projects' receipts in the index. It reads only what tells
/// the items apart; `recent` builds the JSON for the receipts it keeps.
fn recent_walk(projects: &str) -> String {
    format!(
        "SELECT rowid,project,json_extract(value,'$.resourceId') FROM intake_receipts
         WHERE project IN ({projects}) AND json_extract(value,'$.outcome')<>'queued'
         ORDER BY {DECIDED} DESC,project DESC,rowid DESC LIMIT {RECENT_WALK}"
    )
}

/// The next oldest bounded batch of durable acknowledgements. A server that
/// never answers leaves them pending for the next heartbeat or app launch.
pub(crate) fn pending(db: &Connection) -> Result<Vec<String>> {
    let mut statement = db
        .prepare_cached(
            "SELECT ack_token FROM intake_receipts WHERE ack_token IS NOT NULL
             ORDER BY seen_at,id LIMIT ?1",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([MAX_ACKS as i64], |row| row.get(0))
        .map_err(|error| error.to_string())?;
    rows.collect::<rusqlite::Result<_>>()
        .map_err(|error| error.to_string())
}

/// Run in the heartbeat answer transaction. Clear only the successfully sent
/// tokens, then record any newer decision and its token together. An old token
/// cannot acknowledge a changed outcome.
pub(crate) fn answered(db: &Connection, sent: &Value, answer: &Value) -> Result<Vec<String>> {
    let Some(receipts) = answer["receipts"].as_array() else {
        return Ok(Vec::new());
    };
    if let Some(tokens) = sent["receiptAcks"].as_array() {
        let mut clear = db
            .prepare_cached("UPDATE intake_receipts SET ack_token=NULL WHERE ack_token=?1")
            .map_err(|error| error.to_string())?;
        for token in tokens.iter().filter_map(Value::as_str) {
            clear.execute([token]).map_err(|error| error.to_string())?;
        }
    }
    let now = chrono::Utc::now().timestamp();
    let mut projects = Vec::new();
    for receipt in receipts.iter().take(MAX_ACKS) {
        if let Some(project) = record_decision(db, receipt, now)? {
            projects.push(project);
        }
    }
    db.execute(
        "DELETE FROM intake_receipts WHERE seen_at < ?1",
        [now - RETENTION_SECONDS],
    )
    .map_err(|error| error.to_string())?;
    projects.sort_unstable();
    projects.dedup();
    Ok(projects)
}

fn record_decision(db: &Connection, receipt: &Value, now: i64) -> Result<Option<String>> {
    let (Some(id), Some(project), Some(request), Some(token), Some(decided_at)) = (
        uuid(&receipt["id"]),
        uuid(&receipt["projectId"]),
        uuid(&receipt["requestId"]),
        uuid(&receipt["ackToken"]),
        receipt["decidedAt"]
            .as_str()
            .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok()),
    ) else {
        return Ok(None);
    };
    if receipt["audience"] != "team"
        || uuid(&receipt["resourceId"]).is_none()
        || outcome(&receipt["outcome"]).is_none_or(|status| status == "queued")
    {
        return Ok(None);
    }
    let mut value = receipt.clone();
    if let Some(fields) = value.as_object_mut() {
        fields.remove("ackToken");
    }
    let written = db.execute(
        "INSERT INTO intake_receipts(id,project,request,value,decided_at,seen_at,ack_token)
         VALUES(?1,?2,?3,?4,?5,?6,?7)
         ON CONFLICT(id) DO UPDATE SET value=excluded.value,decided_at=excluded.decided_at,
            seen_at=excluded.seen_at,ack_token=excluded.ack_token
         WHERE intake_receipts.project=excluded.project AND intake_receipts.request=excluded.request
            AND (intake_receipts.decided_at IS NULL OR intake_receipts.decided_at<=excluded.decided_at)",
        params![id, project, request, value.to_string(), decided_at.timestamp_micros(), now, token],
    )
    .map_err(|error| error.to_string())?;
    if written == 0 {
        return Ok(None);
    }
    let dispatch = db::get(db, &dispatch_key(&request))?;
    Ok(
        (dispatch["change"]["projectId"] == project && dispatch["change"]["id"] == request)
            .then_some(project),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receipt() -> Value {
        json!({
            "id": Uuid::new_v4().to_string(),
            "projectId": Uuid::new_v4().to_string(),
            "requestId": Uuid::new_v4().to_string(),
            "resourceId": Uuid::new_v4().to_string(),
            "audience": "team",
            "kind": "session",
            "outcome": "held",
            "reason": "conflict",
            "decidedAt": "2026-12-11T01:00:00Z",
            "ackToken": Uuid::new_v4().to_string(),
        })
    }

    #[test]
    fn intake_summary_preserves_the_later_complete_decision() {
        let root = tempfile::tempdir().unwrap();
        let db = db::open_at(root.path()).unwrap();
        let decision = receipt();
        let change = json!({
            "id": decision["requestId"],
            "projectId": decision["projectId"],
            "resource": {"resourceId": decision["resourceId"], "kind": "session"},
        });
        let summary = json!({
            "id": decision["id"], "outcome": "dropped", "reason": "unchanged", "conflict": false,
        });
        assert_eq!(path("/v2/sync/push", false), "/v2/sync/push");
        assert_eq!(path("/v2/sync/push", true), "/v2/sync/push?intake=1");
        assert_eq!(
            path("/v2/sync/push?memoryDecision=2", true),
            "/v2/sync/push?memoryDecision=2&intake=1",
        );
        assert!(unchanged(&summary));
        assert!(!unchanged(
            &json!({"outcome":"dropped","reason":"unchanged"})
        ));
        record_summary(&db, &change, &summary).unwrap();
        assert!(pending(&db).unwrap().is_empty());

        answered(&db, &Value::Null, &json!({"receipts": [decision]})).unwrap();
        record_summary(&db, &change, &summary).unwrap();
        let stored: String = db
            .query_row("SELECT value FROM intake_receipts", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&stored).unwrap()["outcome"],
            "held"
        );
    }

    #[test]
    fn intake_receipts_isolate_scopes_and_guard_newer_decisions() {
        let root = tempfile::tempdir().unwrap();
        let db = db::open_at(&root.path().join("account-a")).unwrap();
        let other = db::open_at(&root.path().join("account-b")).unwrap();
        remember_service(&db, "https://service.example/", true).unwrap();
        assert!(supported(&db, "https://service.example").unwrap());
        assert!(!supported(&db, "https://other.example").unwrap());
        assert!(!supported(&other, "https://service.example").unwrap());
        let original = receipt();
        let mut latest = original.clone();
        latest["ackToken"] = json!(Uuid::new_v4().to_string());
        latest["decidedAt"] = json!("2026-12-11T01:00:00.000001Z");
        latest["outcome"] = json!("kept");
        latest["reason"] = Value::Null;
        let mut other_project = latest.clone();
        other_project["projectId"] = json!(Uuid::new_v4().to_string());
        other_project["ackToken"] = json!(Uuid::new_v4().to_string());
        other_project["decidedAt"] = json!("2026-12-11T01:00:01Z");
        let mut same_request = other_project.clone();
        same_request["id"] = json!(Uuid::new_v4().to_string());
        answered(&db, &Value::Null, &json!({"receipts": [original]})).unwrap();
        answered(
            &db,
            &json!({"receiptAcks": [original["ackToken"]]}),
            &json!({"receipts": [latest, original, other_project, same_request]}),
        )
        .unwrap();
        let tokens = pending(&db).unwrap();
        assert_eq!(tokens.len(), 2);
        assert!(tokens.contains(&latest["ackToken"].as_str().unwrap().to_owned()));
        assert!(tokens.contains(&same_request["ackToken"].as_str().unwrap().to_owned()));
        assert!(pending(&other).unwrap().is_empty());
    }

    #[test]
    fn intake_receipts_take_only_one_protocol_batch_of_acks() {
        let root = tempfile::tempdir().unwrap();
        let db = db::open_at(root.path()).unwrap();
        let first: Vec<Value> = (0..MAX_ACKS).map(|_| receipt()).collect();
        let extra = receipt();
        answered(&db, &Value::Null, &json!({"receipts": first})).unwrap();
        answered(&db, &Value::Null, &json!({"receipts": [extra]})).unwrap();
        let batch = pending(&db).unwrap();
        assert_eq!(batch.len(), MAX_ACKS);
        answered(
            &db,
            &json!({"receiptAcks": batch}),
            &json!({"receipts": []}),
        )
        .unwrap();
        assert_eq!(pending(&db).unwrap().len(), 1);
    }

    #[test]
    fn terminal_intake_decision_wakes_only_its_frozen_project() {
        let root = tempfile::tempdir().unwrap();
        let db = db::open_at(root.path()).unwrap();
        let original = receipt();
        let mut other = receipt();
        other["requestId"] = original["requestId"].clone();
        let change = json!({"id": original["requestId"], "projectId": original["projectId"]});
        let path = "/v2/sync/push?memoryDecision=2";
        Dispatch::freeze(&db, path.into(), &change).unwrap();
        let stored = Dispatch::load(
            &db,
            change["projectId"].as_str().unwrap(),
            change["id"].as_str().unwrap(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(stored.change, change);
        assert_eq!(stored.enqueue_path(), format!("{path}&intake=2"));
        assert_eq!(stored.replay_path(), format!("{path}&intake=1"));
        assert_eq!(
            answered(&db, &Value::Null, &json!({"receipts": [other, original]})).unwrap(),
            [change["projectId"].as_str().unwrap()],
        );
        assert_eq!(pending(&db).unwrap().len(), 2);
    }

    #[test]
    fn recent_lists_the_latest_decided_uploads_in_visible_projects() {
        let root = tempfile::tempdir().unwrap();
        let db = db::open_at(root.path()).unwrap();
        let origin = "https://service.example";
        let projects = "SELECT id FROM projects WHERE coalesce(json_extract(value,'$.hidden'),0)=0";
        let (visible, hidden) = (Uuid::new_v4().to_string(), Uuid::new_v4().to_string());
        for (id, hide) in [(&visible, false), (&hidden, true)] {
            db::upsert(&db, "projects", id, "", &json!({"id": id, "hidden": hide})).unwrap();
        }
        // A service that doesn't advertise intake shows nothing new.
        assert_eq!(recent(&db, origin, projects).unwrap(), Value::Null);
        remember_service(&db, origin, true).unwrap();
        assert_eq!(recent(&db, origin, projects).unwrap(), json!([]));
        assert_eq!(
            recent(&db, "https://other.example", projects).unwrap(),
            Value::Null
        );

        let decided: Vec<Value> = (0..RECENT + 1)
            .map(|second| {
                let mut decision = receipt();
                decision["projectId"] = json!(visible);
                decision["outcome"] = json!("kept");
                decision["reason"] = Value::Null;
                decision["decidedAt"] = json!(format!("2026-12-11T01:00:{second:02}Z"));
                decision
            })
            .collect();
        let mut elsewhere = receipt();
        elsewhere["projectId"] = json!(hidden);
        elsewhere["decidedAt"] = json!("2026-12-11T02:00:00Z");
        // Delivered newest first, so only the decision time can order them.
        let delivered: Vec<&Value> = decided.iter().rev().collect();
        answered(&db, &Value::Null, &json!({"receipts": delivered})).unwrap();
        answered(&db, &Value::Null, &json!({"receipts": [elsewhere]})).unwrap();
        // Summaries this Mac saw after those decisions: one still queued, one settled.
        let upload = |kind: &str| {
            json!({
                "id": Uuid::new_v4().to_string(),
                "projectId": visible,
                "resource": {"resourceId": Uuid::new_v4().to_string(), "kind": kind},
            })
        };
        let (queued, unchanged) = (upload("plan"), upload("skill"));
        let (queued_id, unchanged_id) = (Uuid::new_v4().to_string(), Uuid::new_v4().to_string());
        record_summary(
            &db,
            &queued,
            &json!({"id": queued_id, "outcome": "queued", "reason": null}),
        )
        .unwrap();
        record_summary(
            &db,
            &unchanged,
            &json!({"id": unchanged_id, "outcome": "dropped", "reason": "unchanged"}),
        )
        .unwrap();

        let listed = recent(&db, origin, projects).unwrap();
        let listed = listed.as_array().unwrap();
        assert_eq!(listed.len(), RECENT);
        // A summary carries the time this Mac saw it.
        let mut summary = listed[0].clone();
        let seen = summary
            .as_object_mut()
            .unwrap()
            .remove("decidedAt")
            .unwrap();
        let seen = chrono::DateTime::parse_from_rfc3339(seen.as_str().unwrap()).unwrap();
        assert!((chrono::Utc::now() - seen.to_utc()).num_seconds() < 60);
        assert_eq!(
            summary,
            json!({
                "id": unchanged_id,
                "projectId": visible,
                "resourceId": unchanged["resource"]["resourceId"],
                "kind": "skill",
                "outcome": "dropped",
                "reason": "unchanged",
            })
        );
        let newest_first: Vec<&Value> = decided.iter().rev().take(RECENT - 1).collect();
        assert_eq!(
            listed[1..].iter().map(|row| &row["id"]).collect::<Vec<_>>(),
            newest_first
                .iter()
                .map(|row| &row["id"])
                .collect::<Vec<_>>()
        );
        assert_eq!(
            listed[1],
            json!({
                "id": decided[RECENT]["id"],
                "projectId": visible,
                "resourceId": decided[RECENT]["resourceId"],
                "kind": "session",
                "outcome": "kept",
                "reason": null,
                "decidedAt": "2026-12-11T01:00:20Z",
            })
        );
    }

    #[test]
    fn recent_shows_each_item_once_at_its_latest_upload() {
        let root = tempfile::tempdir().unwrap();
        let db = db::open_at(root.path()).unwrap();
        let origin = "https://service.example";
        remember_service(&db, origin, true).unwrap();
        let project = Uuid::new_v4().to_string();
        db::upsert(&db, "projects", &project, "", &json!({"id": project})).unwrap();
        let (quiet, busy) = (Uuid::new_v4().to_string(), Uuid::new_v4().to_string());
        let upload = |resource: &str, outcome: &str, reason: Value, decided: String| {
            let mut decision = receipt();
            decision["projectId"] = json!(project);
            decision["resourceId"] = json!(resource);
            decision["kind"] = json!("skill");
            decision["outcome"] = json!(outcome);
            decision["reason"] = reason;
            decision["decidedAt"] = json!(decided);
            decision
        };
        let refused = upload(
            &quiet,
            "rejected",
            json!("skill_merge_conflict"),
            "2026-12-11T01:00:00Z".into(),
        );
        let merged = upload(&quiet, "merged", Value::Null, "2026-12-11T01:00:01Z".into());
        // An item that uploads more often than the list is long.
        let busy_uploads: Vec<Value> = (0..RECENT * 2)
            .map(|minute| {
                upload(
                    &busy,
                    "kept",
                    Value::Null,
                    format!("2026-12-11T02:{minute:02}:00Z"),
                )
            })
            .collect();
        answered(&db, &Value::Null, &json!({"receipts": [refused, merged]})).unwrap();
        answered(&db, &Value::Null, &json!({"receipts": busy_uploads})).unwrap();

        assert_eq!(
            recent(&db, origin, "SELECT id FROM projects").unwrap(),
            json!([
                {
                    "id": busy_uploads[RECENT * 2 - 1]["id"],
                    "projectId": project,
                    "resourceId": busy,
                    "kind": "skill",
                    "outcome": "kept",
                    "reason": null,
                    "decidedAt": "2026-12-11T02:39:00Z",
                },
                {
                    "id": merged["id"],
                    "projectId": project,
                    "resourceId": quiet,
                    "kind": "skill",
                    "outcome": "merged",
                    "reason": null,
                    "decidedAt": "2026-12-11T01:00:01Z",
                },
            ])
        );
    }

    #[test]
    fn recent_fills_the_list_from_items_behind_busy_ones() {
        let root = tempfile::tempdir().unwrap();
        let db = db::open_at(root.path()).unwrap();
        let origin = "https://service.example";
        remember_service(&db, origin, true).unwrap();
        let project = Uuid::new_v4().to_string();
        db::upsert(&db, "projects", &project, "", &json!({"id": project})).unwrap();
        let items = |count: usize| -> Vec<String> {
            (0..count).map(|_| Uuid::new_v4().to_string()).collect()
        };
        let (quiet, busy) = (items(40), items(3));
        let upload = |resource: &str, second: usize| {
            let mut decision = receipt();
            decision["projectId"] = json!(project);
            decision["resourceId"] = json!(resource);
            decision["outcome"] = json!("kept");
            decision["reason"] = Value::Null;
            decision["decidedAt"] = json!(format!(
                "2026-12-11T00:{:02}:{:02}Z",
                second / 60,
                second % 60
            ));
            decision
        };
        // 40 items uploaded once, then three sessions that upload all day.
        let once: Vec<Value> = (0..40).map(|n| upload(&quiet[n], n)).collect();
        let often: Vec<Value> = (0..210).map(|n| upload(&busy[n % 3], 100 + n)).collect();
        for receipts in [&once[..], &often[..100], &often[100..]] {
            answered(&db, &Value::Null, &json!({"receipts": receipts})).unwrap();
        }

        let listed = recent(&db, origin, "SELECT id FROM projects").unwrap();
        let expected: Vec<Value> = busy
            .iter()
            .rev()
            .chain(quiet[23..].iter().rev())
            .map(|item| json!(item))
            .collect();
        assert_eq!(
            listed
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row["resourceId"].clone())
                .collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    fn recent_walks_an_index_instead_of_sorting_every_receipt() {
        let root = tempfile::tempdir().unwrap();
        let db = db::open_at(root.path()).unwrap();
        let mut plan = db
            .prepare(&format!(
                "EXPLAIN QUERY PLAN {}",
                recent_walk("SELECT id FROM projects")
            ))
            .unwrap();
        let steps = plan
            .query_map([], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert!(
            steps
                .iter()
                .any(|step| step == "SCAN intake_receipts USING INDEX intake_receipts_decided"),
            "{steps:?}"
        );
        assert!(
            !steps.iter().any(|step| step.contains("TEMP B-TREE")),
            "{steps:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn snapshot_lists_receipts_only_from_a_service_that_records_them() {
        let f = crate::tests::Fixture::new();
        let origin = "https://receipts.example";
        db::set(&f.db, "config", &json!({"apiUrl": origin})).unwrap();
        let mut decision = receipt();
        decision["projectId"] = f.project["id"].clone();
        answered(&f.db, &Value::Null, &json!({"receipts": [decision]})).unwrap();
        assert!(crate::commands::snapshot().unwrap()["receipts"].is_null());

        remember_service(&f.db, origin, true).unwrap();
        let receipts = crate::commands::snapshot().unwrap()["receipts"].clone();
        assert_eq!(receipts.as_array().map(Vec::len), Some(1));
        assert_eq!(receipts[0]["id"], decision["id"]);
        assert_eq!(receipts[0]["outcome"], "held");
        assert_eq!(receipts[0]["reason"], "conflict");

        // A hidden project's uploads leave the list with the project.
        let mut project = f.project.clone();
        project["hidden"] = json!(true);
        db::upsert(
            &f.db,
            "projects",
            project["id"].as_str().unwrap(),
            "",
            &project,
        )
        .unwrap();
        assert_eq!(crate::commands::snapshot().unwrap()["receipts"], json!([]));
    }

    #[test]
    fn queue_summary_can_reach_a_terminal_outcome_without_a_heartbeat() {
        let root = tempfile::tempdir().unwrap();
        let db = db::open_at(root.path()).unwrap();
        let decision = receipt();
        let change = json!({
            "id": decision["requestId"],
            "projectId": decision["projectId"],
            "resource": {"resourceId": decision["resourceId"], "kind": "session"},
        });
        let queued = json!({"id":decision["id"],"outcome":"queued","reason":null});
        let terminal =
            json!({"id":decision["id"],"outcome":"rejected","reason":"credential_detected"});
        record_summary(&db, &change, &queued).unwrap();
        record_summary(&db, &change, &terminal).unwrap();
        record_summary(&db, &change, &queued).unwrap();
        let saved: String = db
            .query_row("SELECT value FROM intake_receipts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&saved).unwrap()["outcome"],
            "rejected"
        );
        assert!(pending(&db).unwrap().is_empty());
    }
}
