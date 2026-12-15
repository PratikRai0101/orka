//! MCP `outputSchema` contracts for the desktop-local plugin tools.
//!
//! MCP 2025-06-18 requires `structuredContent` to conform when a tool declares
//! `outputSchema`, so every schema here is derived from the values the Rust
//! handlers return and is checked by [`check`] before a result leaves the
//! desktop. Shared connector tools get their contracts from the service catalog
//! (`connector-tools.json`) and are intentionally absent here.

use super::{
    handoff_tools,
    inbox_tools::{image_content_type_schema, source_agent_schema},
};
use crate::db::Result;
use serde_json::{json, Value};

fn nullable(kind: &str) -> Value {
    json!({"type":[kind,"null"]})
}

fn strings() -> Value {
    json!({"type":"array","items":{"type":"string"}})
}

fn objects() -> Value {
    json!({"type":"array","items":{"type":"object"}})
}

fn unchanged_sharing() -> Value {
    json!({"type":"boolean","enum":[false],"description":"Always false; tools never change automatic-sharing settings."})
}

fn closed(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}

fn connection() -> Value {
    json!({"type":"object","properties":{
        "id":{},"client":{},"scopes":{},"connectedAt":{},
        "state":{"type":"string"},
        "sessionCount":{"type":"integer","minimum":0},
        "remembered":{"type":"boolean"},
        "requestId":{}
    },"required":["state","sessionCount"]})
}

fn sync_status() -> Value {
    let count = json!({"type":"integer","minimum":0});
    closed(
        json!({
            "projectId":{"type":"string"},
            "health":{"type":"string","enum":["needs_review","conflict","error","offline","pending","idle"]},
            "accountSync":{},
            "projectSync":{},
            "lastAttemptScope":{"type":"string","enum":["project","account"]},
            "progress":nullable("object"),
            "progressScope":{"type":"string","enum":["account"]},
            "workerRunning":{"type":"boolean"},
            "queuedCount":count,"blockedCount":count,"conflictCount":count,"errorCount":count,
            "recoveryCount":count,"sourceRemovalCount":count,"installationRecoveryCount":count,
            "recoveries":objects(),"queued":objects(),"conflicts":objects(),"errors":objects(),
            "nextOffset":nullable("integer"),
            "folders":{"type":"array","items":{"type":"object","properties":{"sourceId":{},"state":{}},"required":["sourceId","state"],"additionalProperties":false}}
        }),
        &[
            "projectId",
            "health",
            "accountSync",
            "projectSync",
            "lastAttemptScope",
            "progress",
            "progressScope",
            "workerRunning",
            "queuedCount",
            "blockedCount",
            "conflictCount",
            "errorCount",
            "recoveryCount",
            "sourceRemovalCount",
            "installationRecoveryCount",
            "recoveries",
            "queued",
            "conflicts",
            "errors",
            "nextOffset",
            "folders",
        ],
    )
}

fn sync_run(repair: bool) -> Value {
    let mut properties = json!({
        "before":sync_status(),
        "after":sync_status(),
        "accountScope":{"type":"string"},
        "retry":closed(json!({
            "eligibleCount":{"type":"integer","minimum":0},
            "blockedCount":{"type":"integer","minimum":0},
            "pendingChangesPreserved":{"type":"boolean","enum":[true]},
            "note":{"type":"string"}
        }), &["eligibleCount","blockedCount","pendingChangesPreserved","note"]),
        "status":{"type":"string","enum":["needs_review","pending","completed"]},
        "error":{"type":"string","description":"Present when the project sync cycle could not run."}
    });
    let mut required = vec!["before", "after", "accountScope", "retry", "status"];
    if repair {
        properties["repair"] = closed(
            json!({"pendingChangesPreserved":{"type":"boolean","enum":[true]},"note":{"type":"string"}}),
            &["pendingChangesPreserved", "note"],
        );
        required.push("repair");
    }
    closed(properties, &required)
}

fn inbox_images() -> Value {
    json!({"type":"array","items":closed(
        json!({"id":{"type":"string","format":"uuid"},"name":{"type":"string"},"contentType":image_content_type_schema()}),
        &["id", "name", "contentType"]
    )})
}

fn inbox_message(detail: bool) -> Value {
    let mut properties = json!({
        "id":{"type":"string","format":"uuid"},
        "projectId":nullable("string"),"projectName":nullable("string"),
        "title":{"type":"string"},"preview":{"type":"string"},
        "createdAt":{"type":"string"},
        "lastActivityAt":{"type":"string"},
        "replyCount":{"type":"integer","minimum":0},
        "status":{"type":"string","enum":["open","claimed","done"]},
        "revision":{"type":"integer","minimum":1},
        "author":nullable("string"),"authorName":{"type":"string"},"claimedByName":nullable("string"),
        "sourceAgent":source_agent_schema(),
        "sourceAgentFromConnection":{"type":"boolean","enum":[true]},
        "assignedAgentName":{"type":"string"},
        "claimedByYou":{"type":"boolean"}
    });
    let mut required = vec![
        "id",
        "projectId",
        "projectName",
        "title",
        "preview",
        "createdAt",
        "status",
        "revision",
        "authorName",
        "claimedByName",
        "claimedByYou",
    ];
    if detail {
        properties["body"] = json!({"type":"string"});
        properties["metadata"] = json!({"type":"object"});
        properties["images"] = inbox_images();
        properties["assignableAgents"] = json!({"type":"array","items":closed(
            json!({"id":{"type":"string","format":"uuid"},"name":{"type":"string"},"createdAt":{"type":"string"}}),
            &["id", "name", "createdAt"]
        )});
        required.push("body");
    }
    closed(properties, &required)
}

fn inbox_reply() -> Value {
    closed(
        json!({
            "id":{"type":"string","format":"uuid"},
            "messageId":{"type":"string","format":"uuid"},
            "body":{"type":"string"},
            "authorName":{"type":"string"},
            "sourceAgent":source_agent_schema(),
            "sourceAgentFromConnection":{"type":"boolean","enum":[true]},
            "createdAt":{"type":"string"},
            "images":inbox_images()
        }),
        &["id", "messageId", "body", "authorName", "createdAt"],
    )
}

/// The `outputSchema` advertised for a desktop-local tool, or `None` for tools
/// whose contract comes from the service catalog.
pub(crate) fn for_tool(name: &str) -> Option<Value> {
    Some(match name {
        "get_connection_status" => closed(
            json!({
                "state":{"type":"string","description":"Session state such as approved, idle, pending, denied, reconnect_required, signed_out, busy, or unavailable. busy and unavailable come without a connection: Orka is busy or closed, and the connector registers on a later call."},
                "account":{"type":["object","null"],"properties":{"id":{"type":"string"},"email":nullable("string"),"displayName":nullable("string")}},
                "serviceOrigin":nullable("string"),
                "pendingCount":{"type":"integer","minimum":0},
                "reconnectRequired":{"type":"boolean"},
                "reason":nullable("string"),
                "connection":connection(),
                "connections":{"type":"array","items":connection()}
            }),
            &[
                "state",
                "account",
                "serviceOrigin",
                "reconnectRequired",
                "reason",
            ],
        ),
        "list_local_resources" => closed(
            json!({
                "items":{"type":"array","items":closed(json!({
                    "resourceId":{"type":"string"},
                    "sourceId":nullable("string"),
                    "kind":{"type":"string","enum":["memory","skill","plan","session"]},
                    "provider":nullable("string"),
                    "title":nullable("string"),
                    "logicalPath":nullable("string"),
                    "nativeId":nullable("string"),
                    "snapshotHash":{"type":"string"}
                }), &["resourceId","sourceId","kind","provider","title","logicalPath","nativeId","snapshotHash"])},
                "nextOffset":nullable("integer"),
                "automaticSharingChanged":unchanged_sharing()
            }),
            &["items", "nextOffset", "automaticSharingChanged"],
        ),
        "preview_share" => closed(
            json!({
                "previewToken":{"type":"string","format":"uuid"},
                "expiresAt":{"type":"integer","description":"Unix seconds."},
                "baseRevision":nullable("integer"),
                "publicationMode":nullable("string"),
                "title":nullable("string"),
                "kind":{"type":"string","enum":["memory","skill","plan","session"]},
                "sourceId":nullable("string"),
                "files":objects(),
                "totalBytes":{"type":"integer","minimum":0},
                "snapshotHash":{"type":"string"},
                "automaticSharingChanged":unchanged_sharing(),
                "note":{"type":"string"},
                "compactSession":{"type":"boolean","enum":[true],"description":"Present when the preview contains a compact session snapshot."},
                "piScope":closed(json!({
                    "entries":{"type":"integer","minimum":0},
                    "offBranchEntries":{"type":"integer","minimum":0}
                }), &["entries","offBranchEntries"])
            }),
            &[
                "previewToken",
                "expiresAt",
                "baseRevision",
                "publicationMode",
                "title",
                "kind",
                "sourceId",
                "files",
                "totalBytes",
                "snapshotHash",
                "automaticSharingChanged",
                "note",
            ],
        ),
        "share_selected" => closed(
            json!({
                "requestId":{"type":"string"},
                "status":{"type":"string","description":"Receipt status: published, queued, conflict, approval_required, review_closed, held, or rejected."},
                "error":nullable("string"),
                "reason":{"type":"string","enum":["unsupported","project_inactive","rejected"]},
                "result":{"type":"object","description":"Service outcome. For approval_required and review_closed, request.status is pending, approved, rejected, or stale."},
                "automaticSharingChanged":unchanged_sharing()
            }),
            &["requestId", "status", "automaticSharingChanged"],
        ),
        "list_local_skills" => closed(
            json!({
                "items":{"type":"array","items":closed(json!({
                    "skillId":{"type":"string"},
                    "resourceId":{"type":"string"},
                    "origin":{"type":"string","enum":["local","shared","global"]},
                    "sourceId":nullable("string"),
                    "title":nullable("string"),
                    "logicalPath":nullable("string"),
                    "revision":{},
                    "providers":{"type":"array","items":{"type":"string"},"description":"For a global skill, the assistants that the folders it was found in belong to: codex, claude, opencode, pi or antigravity. An assistant's own folder names only that assistant, even when another assistant also loads it. The shared ~/.agents/skills folder names whichever of codex, opencode, pi and antigravity are installed on this machine, or codex when none is found; antigravity is left out when ~/.gemini/config/skills holds a skill with the same name (the name in its SKILL.md, or its folder name when that is missing), which Antigravity loads instead."},
                    "files":objects(),
                    "snapshotHash":{"type":"string"}
                }), &["skillId","origin","sourceId","title","logicalPath","files","snapshotHash"])},
                "nextOffset":nullable("integer"),
                "errors":{"type":"array"},
                "sharedCacheOnly":{"type":"boolean"},
                "note":{"type":"string"}
            }),
            &["items", "nextOffset", "errors", "sharedCacheOnly", "note"],
        ),
        "install_skill" => closed(
            json!({
                "status":{"type":"string","enum":["installed"]},
                "target":{"type":"string","enum":crate::plugin_operations::install_targets()},
                "paths":strings(),
                "files":{"type":"integer","minimum":1},
                "snapshotHash":{"type":"string"},
                "automaticSharingChanged":unchanged_sharing(),
                "note":{"type":"string"}
            }),
            &[
                "status",
                "target",
                "paths",
                "files",
                "snapshotHash",
                "automaticSharingChanged",
                "note",
            ],
        ),
        "open_session" => closed(
            json!({
                "opened":{"type":"boolean","description":"False when the user must run manualCommand."},
                "manualCommand":nullable("string"),
                "destinationLabel":{"type":"string"},
                "instruction":{"type":"string"},
                "handoff":{"type":"string","description":"Exported transcript path for a cross-provider handoff."},
                "forked":{"type":"boolean"},
                "nativeId":{"type":"string"},
                "resourceId":nullable("string")
            }),
            &["opened"],
        ),
        "list_inbox_messages" => closed(
            json!({
                "items":{"type":"array","items":inbox_message(false)},
                "nextCursor":nullable("string"),
                "projects":{"type":"array","items":closed(
                    json!({"id":{"type":"string","format":"uuid"},"name":{"type":"string"}}),
                    &["id","name"]
                )},
                "privateAvailable":{"type":"boolean"},
                "detailsSupported":{"type":"boolean"},
                "threadsSupported":{"type":"boolean"},
                "imagesSupported":{"type":"boolean"}
            }),
            &["items", "nextCursor", "projects", "privateAvailable"],
        ),
        "read_inbox_message" | "send_inbox_message" | "update_inbox_message" => inbox_message(true),
        "list_inbox_replies" => closed(
            json!({
                "items":{"type":"array","items":inbox_reply()},
                "nextCursor":nullable("string")
            }),
            &["items", "nextCursor"],
        ),
        "reply_to_inbox_message" => inbox_reply(),
        handoff_tools::LIST => closed(
            json!({
                "items":{"type":"array","items":closed(
                    json!({
                        "id":{"type":"string","format":"uuid"},
                        "title":{"type":"string"},"creatorId":{"type":"string","format":"uuid"},
                        "projectId":nullable("string"),"projectName":nullable("string"),
                        "createdAt":{"type":"string"},"url":{"type":"string"}
                    }),
                    &["id", "title", "creatorId", "projectId", "projectName", "createdAt", "url"]
                )},
                "nextCursor":nullable("string")
            }),
            &["items", "nextCursor"],
        ),
        handoff_tools::CREATE => closed(
            json!({
                "id":{"type":"string","format":"uuid"},"url":{"type":"string"},
                "createdAt":{"type":"string"},"expiresAt":{"type":"string"}
            }),
            &["id", "url", "createdAt", "expiresAt"],
        ),
        "get_sync_status" => sync_status(),
        "retry_sync" => sync_run(false),
        "repair_sync" => sync_run(true),
        _ => return None,
    })
}

/// Validate `structuredContent` against the tool's advertised `outputSchema`.
/// Tools without one pass unchanged.
pub(crate) fn check(name: &str, value: &Value) -> Result<()> {
    let Some(schema) = for_tool(name) else {
        return Ok(());
    };
    conforms(&schema, value, "structuredContent").map_err(|detail| {
        format!(
            "Orka's {name} result did not match its declared output schema ({detail}). The action may already have run; check its status in Orka before trying again."
        )
    })
}

fn type_matches(kind: &str, value: &Value) -> bool {
    match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        _ => false,
    }
}

/// A focused JSON Schema check covering the keywords these schemas use:
/// `type`, `enum`, `minimum`, `properties`, `required`,
/// `additionalProperties: false`, and `items`.
pub(crate) fn conforms(
    schema: &Value,
    value: &Value,
    path: &str,
) -> std::result::Result<(), String> {
    let kinds: Vec<&str> = match &schema["type"] {
        Value::String(kind) => vec![kind],
        Value::Array(kinds) => kinds.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    if !kinds.is_empty() && !kinds.iter().any(|kind| type_matches(kind, value)) {
        return Err(format!("{path} must be {}", kinds.join(" or ")));
    }
    if let Some(choices) = schema["enum"].as_array() {
        if !choices.contains(value) {
            return Err(format!("{path} has an unexpected value"));
        }
    }
    if let (Some(minimum), Some(number)) = (schema["minimum"].as_f64(), value.as_f64()) {
        if number < minimum {
            return Err(format!("{path} is below {minimum}"));
        }
    }
    if let Some(fields) = value.as_object() {
        for key in schema["required"].as_array().into_iter().flatten() {
            let key = key.as_str().unwrap_or_default();
            if !fields.contains_key(key) {
                return Err(format!("{path}.{key} is required"));
            }
        }
        for (key, field) in fields {
            match schema["properties"].get(key) {
                Some(rule) => conforms(rule, field, &format!("{path}.{key}"))?,
                None if schema["additionalProperties"] == false => {
                    return Err(format!("{path}.{key} is not declared"))
                }
                None => {}
            }
        }
    }
    if let (Some(items), Some(rule)) = (value.as_array(), schema.get("items")) {
        for (index, item) in items.iter().enumerate() {
            conforms(rule, item, &format!("{path}[{index}]"))?;
        }
    }
    Ok(())
}
