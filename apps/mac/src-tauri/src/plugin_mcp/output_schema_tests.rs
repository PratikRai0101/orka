use super::output_schema::{conforms, for_tool};
use super::*;

const LOCAL: [&str; 18] = [
    "get_connection_status",
    "list_local_resources",
    "preview_share",
    "share_selected",
    "list_local_skills",
    "install_skill",
    "open_session",
    "get_sync_status",
    "retry_sync",
    "repair_sync",
    "list_inbox_messages",
    "read_inbox_message",
    "list_inbox_replies",
    "send_inbox_message",
    "update_inbox_message",
    "reply_to_inbox_message",
    "list_handoffs",
    "create_handoff",
];

fn declared(schema: &Value, path: &str) {
    if let Some(properties) = schema["properties"].as_object() {
        for key in schema["required"].as_array().into_iter().flatten() {
            assert!(
                properties.contains_key(key.as_str().unwrap()),
                "{path}: required {key} is not a property"
            );
        }
        for (key, rule) in properties {
            declared(rule, &format!("{path}.{key}"));
        }
    }
    if let Some(items) = schema.get("items") {
        declared(items, &format!("{path}[]"));
    }
}

#[test]
fn local_tools_advertise_object_output_schemas_and_shared_tools_do_not() {
    let definitions = tools();
    let definitions = definitions.as_array().unwrap();
    assert_eq!(definitions.len(), 37);
    for tool in definitions {
        let name = tool["name"].as_str().unwrap();
        if LOCAL.contains(&name) {
            let schema = &tool["outputSchema"];
            assert_eq!(schema["type"], "object", "{name}");
            assert!(
                schema["properties"]
                    .as_object()
                    .is_some_and(|properties| !properties.is_empty()),
                "{name}"
            );
            assert_eq!(*schema, for_tool(name).unwrap(), "{name}");
            declared(schema, name);
        } else {
            assert!(tool.get("outputSchema").is_none(), "{name}");
            assert!(for_tool(name).is_none(), "{name}");
        }
    }
    assert_eq!(
        definitions
            .iter()
            .filter(|tool| tool.get("outputSchema").is_some())
            .count(),
        LOCAL.len()
    );
}

#[test]
fn install_skill_accepts_and_reports_the_same_targets_and_names_each_assistant() {
    let definitions = tools();
    let tool = definitions
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "install_skill")
        .unwrap();
    let targets = json!([
        "project",
        "codex",
        "claude",
        "opencode",
        "pi",
        "antigravity"
    ]);
    assert_eq!(tool["inputSchema"]["properties"]["target"]["enum"], targets);
    assert_eq!(
        tool["outputSchema"]["properties"]["target"]["enum"],
        targets
    );
    let description = tool["description"].as_str().unwrap();
    for assistant in ["Codex", "Claude", "OpenCode", "Pi", "Antigravity"] {
        assert!(
            description.contains(assistant),
            "{assistant}: {description}"
        );
    }
}

#[test]
fn list_local_skills_describes_which_assistants_a_global_skill_names() {
    let schema = for_tool("list_local_skills").unwrap();
    let providers = &schema["properties"]["items"]["items"]["properties"]["providers"];
    let description = providers["description"].as_str().unwrap();
    for fact in [
        "codex, claude, opencode, pi or antigravity",
        "names only that assistant, even when another assistant also loads it",
        "names whichever of codex, opencode, pi and antigravity are installed on this machine, or codex when none is found",
        "antigravity is left out when ~/.gemini/config/skills holds a skill with the same name (the name in its SKILL.md, or its folder name when that is missing)",
    ] {
        assert!(description.contains(fact), "{fact}: {description}");
    }
}

#[test]
fn helper_fallback_statuses_conform() {
    for value in [
        local_status("busy", BUSY.into()),
        local_status("unavailable", plugin_broker::UNAVAILABLE.into()),
    ] {
        assert_eq!(
            value["content"][0]["text"],
            value["structuredContent"].to_string()
        );
        check_output("get_connection_status", &value["structuredContent"]).unwrap();
        // The tool's contract documents that these states have no connection.
        assert!(value["structuredContent"].get("connection").is_none());
    }
}

#[test]
fn connection_status_accepts_the_session_and_desktop_shapes() {
    let account = json!({"id":"user","email":"user@example.com","displayName":null});
    let connection = json!({"id":"session","client":"Codex","scopes":["orka.read"],"connectedAt":1,"state":"approved","sessionCount":1,"remembered":true});
    let session = json!({"state":"approved","account":account,"serviceOrigin":"https://orka.example","pendingCount":0,"reconnectRequired":false,"reason":null,"connection":connection});
    check_output("get_connection_status", &session).unwrap();
    let mut desktop = session.clone();
    desktop.as_object_mut().unwrap().remove("connection");
    desktop["state"] = json!("linked");
    desktop["connections"] = json!([connection]);
    check_output("get_connection_status", &desktop).unwrap();
    let signed_out = json!({"state":"signed_out","account":null,"serviceOrigin":null,"connections":[],"pendingCount":0,"reconnectRequired":true,"reason":"Sign in"});
    check_output("get_connection_status", &signed_out).unwrap();
}

#[test]
fn drifted_results_fail_with_a_tool_error_instead_of_shipping() {
    let receipt = json!({"requestId":"request","status":"queued","error":"offline","automaticSharingChanged":false});
    check_output("share_selected", &receipt).unwrap();
    let structured_ok = structured("share_selected", receipt.clone()).unwrap();
    assert_eq!(structured_ok["structuredContent"], receipt);

    let mut extra = receipt.clone();
    extra["payloadHash"] = json!("private");
    let error = structured("share_selected", extra).unwrap_err();
    assert!(
        error.contains("structuredContent.payloadHash is not declared"),
        "{error}"
    );
    assert!(error.contains("may already have run"), "{error}");

    let mut missing = receipt.clone();
    missing.as_object_mut().unwrap().remove("requestId");
    assert!(check_output("share_selected", &missing)
        .unwrap_err()
        .contains("requestId is required"));

    let mut changed = receipt.clone();
    changed["automaticSharingChanged"] = json!(true);
    assert!(check_output("share_selected", &changed).is_err());

    let mut wrong = receipt;
    wrong["status"] = json!(1);
    assert!(check_output("share_selected", &wrong)
        .unwrap_err()
        .contains("status must be string"));

    let install = json!({"status":"installed","target":"codex","paths":["/tmp/a"],"files":2,"snapshotHash":"h","automaticSharingChanged":false,"note":"n"});
    check_output("install_skill", &install).unwrap();
    let mut nested = install;
    nested["paths"] = json!(["/tmp/a", 3]);
    assert!(check_output("install_skill", &nested)
        .unwrap_err()
        .contains("paths[1] must be string"));
}

#[test]
fn every_share_receipt_variant_conforms() {
    let request = json!({"id":"request","projectId":"project","resourceId":"resource"});
    for receipt in [
        json!({"requestId":"request","status":"published","automaticSharingChanged":false,"result":{"status":"published","receipt":{"event":{"resource":{},"conflicts":[]}}}}),
        json!({"requestId":"request","status":"conflict","automaticSharingChanged":false,"result":{"status":"conflict","receipt":{"conflict":true}}}),
        json!({"requestId":"request","status":"approval_required","automaticSharingChanged":false,"result":{"status":"approval_required","request":request}}),
        json!({"requestId":"request","status":"review_closed","automaticSharingChanged":false,"result":{"status":"review_closed","request":request}}),
        json!({"requestId":"request","status":"queued","automaticSharingChanged":false}),
        json!({"requestId":"request","status":"queued","error":null,"automaticSharingChanged":false}),
        crate::selective_sharing::queued_receipt("request", "503: offline"),
    ] {
        check_output("share_selected", &receipt).unwrap();
    }
}

#[test]
fn inbox_accepts_assignment_fields_without_opening_the_result_schema() {
    let row = json!({"id":"10000000-0000-4000-8000-000000000001","projectId":null,
        "projectName":null,"title":"Review deployment","preview":"Review the changes.",
        "createdAt":"2026-11-20T10:30:00Z","status":"open","revision":1,
        "authorName":"Avery Patel","sourceAgent":"codex","claimedByName":null,"claimedByYou":false});
    let mut detail = row.clone();
    detail["body"] = json!("Review the changes.");
    check_output("read_inbox_message", &detail).unwrap();
    detail["assignableAgents"] = json!([{"id":"10000000-0000-4000-8000-000000000002",
        "name":"Claude","createdAt":"2026-11-20T10:00:00Z"}]);
    check_output("read_inbox_message", &detail).unwrap();
    detail["assignableAgents"][0]["secret"] = json!("unexpected");
    assert!(check_output("read_inbox_message", &detail).is_err());

    let mut assigned = row;
    assigned["status"] = json!("claimed");
    assigned["assignedAgentName"] = json!("Claude");
    check_output(
        "list_inbox_messages",
        &json!({"items":[assigned],"nextCursor":null,
        "projects":[],"privateAvailable":true}),
    )
    .unwrap();
    assigned["body"] = json!("Review the changes.");
    check_output("update_inbox_message", &assigned).unwrap();
}

#[test]
fn shared_tools_and_non_objects_are_handled() {
    check_output("list_projects", &json!({"anything":true})).unwrap();
    assert!(check_output("get_sync_status", &json!([])).is_err());
    assert!(conforms(&json!({"type":"integer","minimum":0}), &json!(-1), "n").is_err());
    assert!(conforms(&json!({"type":["integer","null"]}), &json!(null), "n").is_ok());
    assert!(conforms(&json!({"type":"integer"}), &json!(1.5), "n").is_err());
}
