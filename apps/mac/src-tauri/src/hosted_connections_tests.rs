//! Settings lists the account's Hosted MCP connections, read-only, through the
//! service's desktop read of `GET /v2/hosted-mcp/connections`.
use super::knowledge_role_tests::loopback;
use super::*;
use crate::test_http::serve;

const INSTANCE: &str = "GET /v2/instance";
const LIST: &str = "GET /v2/hosted-mcp/connections";

fn context(f: &Fixture) -> Value {
    json!({
        "user": db::get(&f.db, "user").unwrap(),
        "service": db::get(&f.db, "config").unwrap()["apiUrl"],
    })
}

async fn hosted_connections(f: &Fixture) -> db::Result<Value> {
    crate::settings::settings_command("hosted-connections".into(), context(f), None).await
}

/// `GET /v2/instance` for a service in `mode`, with or without Hosted MCP.
fn instance(mode: &str, browser_origin: Option<&str>, hosted: bool) -> Value {
    let mut instance = json!({"version": 1, "mode": mode, "auth": {"password": true}});
    if let Some(origin) = browser_origin {
        instance["auth"]["browserOrigin"] = json!(origin);
    }
    if hosted {
        instance["hostedMcp"] = json!(1);
        instance["hostedMcpServer"] =
            json!({"url": "https://mcp.example.test/mcp", "cliLogin": true});
    }
    instance
}

/// The list as the service sends it, with the fields Settings doesn't show.
fn listed() -> Value {
    json!({
        "items": [
            {
                "id": "connection-1", "clientName": "Claude Code", "redirectHost": "127.0.0.1",
                "projectIds": ["project-1"], "dataTypes": ["memories"], "personalCloud": true,
                "createdAt": "2026-12-01T10:00:00Z", "expiresAt": "2026-12-31T10:00:00Z",
                "lastUsedAt": "2026-12-14T09:00:00Z", "mcpExpired": false,
                "resource": "https://mcp.example.test/mcp", "writeGranted": true, "writeAllowed": true,
                "cliLogins": [],
            },
            {
                "id": "connection-2", "clientName": "Codex", "redirectHost": "127.0.0.1",
                "projectIds": [], "dataTypes": ["memories"], "personalCloud": false,
                "createdAt": "2026-10-01T10:00:00Z", "expiresAt": "2026-10-31T10:00:00Z",
                "lastUsedAt": null, "mcpExpired": true,
                "resource": "https://mcp.example.test/mcp", "writeGranted": false, "writeAllowed": false,
                "cliLogins": [{
                    "id": "login-1", "label": "Work laptop", "platform": "darwin", "write": false,
                    "createdAt": "2026-10-01T10:00:00Z", "expiresAt": "2027-01-01T10:00:00Z",
                    "lastUsedAt": null,
                }],
            },
        ],
        "serverUrl": "https://mcp.example.test/mcp",
        "cliLoginAvailable": true,
        "ownedProjects": [
            {"id": "project-1", "name": "Launch", "enabled": true},
            {"id": "project-2", "name": "Research", "enabled": false},
        ],
    })
}

async fn finished(server: tokio::task::JoinHandle<()>) {
    tokio::time::timeout(std::time::Duration::from_secs(10), server)
        .await
        .expect("The service is still waiting for a request")
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_lists_hosted_connections_with_only_what_it_shows() {
    let f = Fixture::new();
    let listener = loopback(&f).await;
    let cloud = instance("cloud", Some("https://dashboard.example.test"), true);
    let server = tokio::spawn(serve(
        listener,
        vec![
            (INSTANCE, Value::Null, 200, cloud),
            (LIST, Value::Null, 200, listed()),
        ],
    ));
    assert_eq!(
        hosted_connections(&f).await.unwrap(),
        json!({
            "hostedMcp": true,
            // Orka Cloud manages connections in the Dashboard.
            "manageUrl": "https://dashboard.example.test/connections",
            "connections": [
                {
                    "id": "connection-1", "clientName": "Claude Code",
                    "expiresAt": "2026-12-31T10:00:00Z",
                    "lastUsedAt": "2026-12-14T09:00:00Z", "expired": false,
                },
                {
                    "id": "connection-2", "clientName": "Codex",
                    "expiresAt": "2026-10-31T10:00:00Z",
                    "lastUsedAt": null, "expired": true,
                },
            ],
            "projectsWithHostedMcpOff": ["Research"],
        })
    );
    finished(server).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn connections_are_managed_where_the_service_serves_its_connections_page() {
    let f = Fixture::new();
    let listener = loopback(&f).await;
    let origin = db::get(&f.db, "config").unwrap()["apiUrl"]
        .as_str()
        .unwrap()
        .to_owned();
    let own_page = format!("{origin}/hosted-mcp/connections");
    let cases = [
        // A self-hosted service serves its own page, with or without a Dashboard.
        (
            instance("self-hosted", Some("https://dashboard.example.test"), true),
            json!(own_page),
        ),
        (instance("self-hosted", None, true), json!(own_page)),
        // Without a Dashboard, Orka Cloud serves the same page.
        (instance("cloud", None, true), json!(own_page)),
        // A Dashboard address that isn't an origin can't be linked to.
        (
            instance("cloud", Some("https://dashboard.example.test/app"), true),
            Value::Null,
        ),
    ];
    let mut expected = Vec::new();
    for (described, _) in &cases {
        expected.push((INSTANCE, Value::Null, 200, described.clone()));
        expected.push((LIST, Value::Null, 200, listed()));
    }
    let server = tokio::spawn(serve(listener, expected));
    for (described, manage) in cases {
        let listed = hosted_connections(&f).await.unwrap();
        assert_eq!(listed["manageUrl"], manage, "{described}");
        assert_eq!(listed["connections"].as_array().unwrap().len(), 2);
    }
    finished(server).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_service_without_hosted_mcp_for_desktops_has_nothing_to_list() {
    let f = Fixture::new();
    let listener = loopback(&f).await;
    let server = tokio::spawn(serve(
        listener,
        vec![
            // Hosted MCP is off, so Orka doesn't ask for the list.
            (INSTANCE, Value::Null, 200, instance("cloud", None, false)),
            // A service that turned Hosted MCP off since it described itself.
            (INSTANCE, Value::Null, 200, instance("cloud", None, true)),
            (LIST, Value::Null, 404, json!({"error": "Not found"})),
        ],
    ));
    for _ in 0..2 {
        assert_eq!(
            hosted_connections(&f).await.unwrap(),
            json!({"hostedMcp": false})
        );
    }
    finished(server).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_list_reports_the_service_error() {
    let f = Fixture::new();
    let listener = loopback(&f).await;
    let server = tokio::spawn(serve(
        listener,
        vec![
            (INSTANCE, Value::Null, 200, instance("cloud", None, true)),
            (
                LIST,
                Value::Null,
                503,
                json!({"error": "Hosted MCP is temporarily unavailable"}),
            ),
        ],
    ));
    let error = hosted_connections(&f).await.unwrap_err();
    assert!(
        error.contains("Hosted MCP is temporarily unavailable"),
        "{error}"
    );
    finished(server).await;
}
