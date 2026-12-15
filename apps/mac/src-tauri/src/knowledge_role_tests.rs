//! Knowledge roles on this Mac: a new project asks for them when the service
//! offers them, and a consumer's work is never shared automatically.
use super::sharing_tests::seed;
use super::*;
use crate::test_http::serve;

/// Signs this Mac in to a loopback service.
pub(super) async fn loopback(f: &Fixture) -> tokio::net::TcpListener {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    db::set(
        &f.db,
        "config",
        &json!({"apiUrl": format!("http://{}", listener.local_addr().unwrap())}),
    )
    .unwrap();
    crate::test_support::install_memory_keychain();
    let owner = db::get(&f.db, "user").unwrap();
    crate::auth::test_session(
        &json!({"user":{"id":owner},"access_token":"fixture","refresh_token":"fixture"}),
    )
    .unwrap();
    listener
}

/// The request for the project list that sync reads.
pub(super) const CATALOG_ROUTE: &str = "GET /v2/projects?includeArchived=true&projectLifecycle=1";

/// The service's project list, which gives this user these roles in the
/// fixture's project.
pub(super) fn role_catalog(f: &Fixture, role: &str, knowledge_role: &str) -> Value {
    let mut project = f.project.clone();
    project["role"] = json!(role);
    project["knowledgeRoles"] = json!(true);
    project["knowledgeRole"] = json!(knowledge_role);
    json!([project])
}

/// The governance catalog the service gives a member with this knowledge role:
/// a consumer reads, a contributor publishes.
pub(super) fn governance_catalog(knowledge_role: &str) -> Value {
    let access = if knowledge_role == "consumer" {
        json!({"mode":"read","create":"hidden"})
    } else {
        json!({"mode":"publish","create":"publish"})
    };
    let access: serde_json::Map<String, Value> =
        ["instructions", "memory", "skill", "session", "plan"]
            .into_iter()
            .map(|category| (category.to_owned(), access.clone()))
            .collect();
    json!({"owner":false,"role":"member","governed":true,"knowledgeRoles":true,"knowledgeRole":knowledge_role,"access":access})
}

/// Creates a project against a loopback service with these capabilities, which
/// expects this `POST /v2/projects` body.
async fn create(capabilities: Value, expected: Value) {
    let f = Fixture::new();
    let listener = loopback(&f).await;
    let id = uuid::Uuid::new_v4().to_string();
    let created = json!({"id":id,"name":"Roles","role":"owner"});
    let server = tokio::spawn(serve(
        listener,
        vec![
            (
                "GET /v2/projects/capabilities",
                Value::Null,
                200,
                capabilities,
            ),
            ("POST /v2/projects", expected, 200, created.clone()),
            (CATALOG_ROUTE, Value::Null, 200, json!([created])),
            ("GET /v2/instance", Value::Null, 200, json!({})),
        ],
    ));
    let project =
        crate::projects::cloud_action_scoped("create".into(), json!({"name":"Roles"}), None, None)
            .await
            .unwrap();
    assert_eq!(project["id"], id);
    tokio::time::timeout(std::time::Duration::from_secs(10), server)
        .await
        .expect("The service is still waiting for a request")
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_project_asks_for_knowledge_roles_only_when_the_service_offers_them() {
    create(
        json!({"governance":1,"rolePolicies":1,"knowledgeRoles":1}),
        json!({"name":"Roles","governance":1,"rolePolicies":1,"knowledgeRoles":1}),
    )
    .await;
    // An older service keeps creating projects as before.
    create(
        json!({"governance":1,"rolePolicies":1}),
        json!({"name":"Roles","governance":1,"rolePolicies":1}),
    )
    .await;
}

#[test]
fn a_consumers_scan_shares_nothing_and_keeps_the_sharing_choices_on_this_mac() {
    for role in ["consumer", "contributor"] {
        let mut f = Fixture::new();
        seed(&f);
        let id = f.project["id"].as_str().unwrap().to_owned();
        f.project["governed"] = json!(true);
        f.project["role"] = json!("member");
        f.project["knowledgeRoles"] = json!(true);
        f.project["knowledgeRole"] = json!(role);
        f.project["sharing"] = json!({"memory":true,"skill":true,"session":true,"plan":true});
        db::upsert(&f.db, "projects", &id, &id, &f.project).unwrap();
        // The catalog the last sync saw.
        db::set(
            &f.db,
            &format!("governance:{id}"),
            &governance_catalog(role),
        )
        .unwrap();

        indexer::scan(&f.db, &f.project).unwrap();

        let kinds: Vec<Value> = f
            .outbox()
            .iter()
            .map(|queued| queued["resource"]["kind"].clone())
            .collect();
        if role == "consumer" {
            assert_eq!(kinds, Vec::<Value>::new());
            // Memories and skills wait on this Mac as unshared drafts.
            let drafts = db::rows(&f.db, "SELECT value FROM drafts", &[]).unwrap();
            assert!(!drafts.is_empty());
            assert!(drafts.iter().all(|draft| draft["status"] == "local"
                && matches!(draft["resource"]["kind"].as_str(), Some("memory" | "skill"))));
        } else {
            assert!(kinds.contains(&json!("session")), "{kinds:?}");
            assert!(kinds.contains(&json!("plan")), "{kinds:?}");
        }
        let stored = db::rows(&f.db, "SELECT value FROM projects WHERE id=?", &[&id]).unwrap();
        assert_eq!(stored[0]["sharing"], f.project["sharing"]);
    }
}

/// The service refuses a consumer's write with its usual 403 message and adds
/// a code. The refusal keeps the code, so the app can say why, and it isn't
/// mistaken for losing the project.
#[tokio::test(flavor = "multi_thread")]
async fn a_consumer_refusal_keeps_the_service_code() {
    let f = Fixture::new();
    let listener = loopback(&f).await;
    let body = json!({"action":"submit","input":{"projectId":"p","id":"draft"}});
    let server = tokio::spawn(serve(
        listener,
        vec![(
            "POST /v2/governance/action",
            body.clone(),
            403,
            json!({"error":"Resource access denied","code":"knowledge_role_consumer"}),
        )],
    ));
    let error = crate::sync::api("POST", "/v2/governance/action", Some(&body))
        .await
        .unwrap_err();
    assert_eq!(
        error,
        "403: knowledge_role_consumer: Resource access denied"
    );
    assert!(crate::sync::terminal_error(&error));
    assert!(!crate::sync::project_held_error(&error));
    tokio::time::timeout(std::time::Duration::from_secs(10), server)
        .await
        .expect("The service is still waiting for a request")
        .unwrap();
}

/// Opening the roles review only reads from the service, so it queues no
/// sync; a role change does.
#[tokio::test(flavor = "multi_thread")]
async fn previewing_roles_queues_no_sync() {
    use crate::sync_queue::SyncQueue;
    let f = Fixture::new();
    let listener = loopback(&f).await;
    let project = f.project["id"].clone();
    // The loopback service has its own profile on this Mac.
    let current = db::open().unwrap();
    db::upsert(
        &current,
        "projects",
        project.as_str().unwrap(),
        "",
        &f.project,
    )
    .unwrap();
    let preview = json!({"action":"knowledge-roles-preview","input":{"projectId":project}});
    let change = json!({"action":"knowledge-role","input":{"projectId":project,"userId":"member","knowledgeRole":"contributor","expectedPolicyRevision":1}});
    let server = tokio::spawn(serve(
        listener,
        vec![
            (
                "POST /v2/governance/action",
                preview.clone(),
                200,
                json!({"seats":[],"pendingInvites":[],"accessRequests":[]}),
            ),
            (
                "POST /v2/governance/action",
                change.clone(),
                200,
                json!({"userId":"member","knowledgeRole":"contributor","policyRevision":2}),
            ),
        ],
    ));
    crate::governance::governance_command(
        preview["action"].as_str().unwrap().into(),
        preview["input"].clone(),
    )
    .await
    .unwrap();
    assert!(SyncQueue::next(&current, i64::MAX - 1).unwrap().is_none());
    crate::governance::governance_command(
        change["action"].as_str().unwrap().into(),
        change["input"].clone(),
    )
    .await
    .unwrap();
    assert!(SyncQueue::next(&current, i64::MAX - 1).unwrap().is_some());
    tokio::time::timeout(std::time::Duration::from_secs(10), server)
        .await
        .expect("The service is still waiting for a request")
        .unwrap();
}
