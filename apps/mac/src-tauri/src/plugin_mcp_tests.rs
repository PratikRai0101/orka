use crate::plugin_mcp;
use serde_json::Value;
use std::collections::HashSet;

const HINTS: [&str; 4] = [
    "readOnlyHint",
    "destructiveHint",
    "idempotentHint",
    "openWorldHint",
];

const EXPECTED: [(&str, &str, &str); 37] = [
    ("get_connection_status", "Check connection status", "TFTF"),
    ("list_local_resources", "List local resources", "TFTF"),
    ("preview_share", "Preview a share", "FFFF"),
    ("share_selected", "Share selected snapshot", "FTTF"),
    ("list_local_skills", "List local skills", "TFTF"),
    ("install_skill", "Install skill", "FTFT"),
    ("open_session", "Open session", "FFFT"),
    ("get_sync_status", "Get sync status", "TFTF"),
    ("retry_sync", "Retry sync", "FTFT"),
    ("repair_sync", "Repair sync", "FTFT"),
    ("list_inbox_messages", "List inbox messages", "TFTF"),
    ("read_inbox_message", "Read inbox message", "TFTF"),
    ("list_inbox_replies", "List inbox replies", "TFTF"),
    ("send_inbox_message", "Send inbox message", "FFTF"),
    ("update_inbox_message", "Update inbox message", "FFFF"),
    ("reply_to_inbox_message", "Reply to inbox message", "FFTF"),
    ("list_handoffs", "List browser handoffs", "TFTF"),
    ("create_handoff", "Create browser handoff", "FFFT"),
    ("get_profile", "Get profile", "TFTF"),
    ("list_projects", "List projects", "TFTF"),
    ("get_project_context", "Get project context", "TFTF"),
    ("list_team_members", "List team members", "TFTF"),
    ("list_sessions", "List sessions", "TFTF"),
    ("fetch_resource", "Fetch resource", "TFTF"),
    ("prepare_claude_handoff", "Prepare Claude handoff", "TFTF"),
    ("search_resources", "Search resources", "TFTF"),
    ("get_resource_history", "Get resource history", "TFTF"),
    ("compare_revisions", "Compare revisions", "TFTF"),
    ("list_skills", "List shared skills", "TFTF"),
    ("get-feedback", "Send Orka feedback", "FFFF"),
    ("create_memory", "Create memory", "FFTF"),
    ("update_plan", "Update plan", "FTTF"),
    ("get_permissions", "Get permissions", "TFTF"),
    ("update_permissions", "Update permissions", "FTTF"),
    ("list_requests", "List requests", "TFTF"),
    ("review_request", "Review request", "FTTF"),
    ("resolve_conflict", "Resolve conflict", "FTTF"),
];

#[test]
fn plugin_tools_publish_titles_and_exact_annotations() {
    let tools = plugin_mcp::tools();
    let tools = tools.as_array().unwrap();
    assert_eq!(tools.len(), EXPECTED.len());
    let names: HashSet<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names.len(), tools.len());
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        let title = tool["title"].as_str().unwrap();
        assert!(!title.is_empty(), "{name}");
        assert_eq!(tool["annotations"]["title"], title, "{name}");
        for hint in HINTS {
            assert!(tool["annotations"][hint].is_boolean(), "{name} {hint}");
        }
        assert!(
            !(tool["annotations"]["readOnlyHint"] == true
                && tool["annotations"]["destructiveHint"] == true),
            "{name}"
        );
    }
    for (name, title, flags) in EXPECTED {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        assert_eq!(tool["title"], title, "{name}");
        let hints: String = HINTS
            .iter()
            .map(|hint| {
                if tool["annotations"][hint] == true {
                    'T'
                } else {
                    'F'
                }
            })
            .collect();
        assert_eq!(hints, flags, "{name}");
    }
}

#[test]
fn shared_tool_read_only_hints_follow_catalog_scope() {
    let catalog: Vec<Value> = serde_json::from_str(include_str!("connector-tools.json")).unwrap();
    for tool in catalog {
        let name = tool["name"].as_str().unwrap();
        assert_eq!(
            plugin_mcp::tool_annotations(name)["readOnlyHint"],
            tool["scope"] == "orka.read",
            "{name}"
        );
    }
}

#[test]
#[should_panic(expected = "missing MCP annotations for unknown_tool")]
fn unknown_tool_annotations_panic() {
    plugin_mcp::tool_annotations("unknown_tool");
}
