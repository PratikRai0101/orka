//! Assistants' tools while Orka syncs: each takes only the lock its local
//! work needs and waits a few seconds for it. It holds no lock while it waits
//! for the service, unless it records the answer, as a share does.
use super::handoff_tests::{signed_in, Hook, Service};
use super::*;
use crate::plugin_connection::{self, HANDOFF_READ_SCOPE};
use crate::plugin_process::{Peer, ProcessIdentity};
use crate::projects::{try_lock_scope, OperationLock};
use crate::sync_queue::{Outcome, SyncQueue};
use crate::sync_schedule::Interval;
use crate::test_http::{read_request, respond};
use crate::{plugin_operations, selective_sharing};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};
use tokio::io::BufReader;
use uuid::Uuid;

const CAPABILITIES_ROUTE: &str = "GET /v2/projects/capabilities";

/// What a sync holds: the workspace shared and its project, or for an
/// account-wide sync the whole workspace.
fn sync(project: Option<&str>) -> OperationLock {
    try_lock_scope(project).unwrap().unwrap()
}

/// Runs a local tool on a thread and runtime of its own, as the broker runs
/// each request, so this test's runtime stays free to answer as the service.
fn tool(action: &'static str, request: &Value) -> std::thread::JoinHandle<db::Result<Value>> {
    let request = request.clone();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(async move {
                if matches!(action, "list_skills" | "install_skill") {
                    plugin_operations::command(action, &request, None).await
                } else {
                    selective_sharing::command(action, &request).await
                }
            })
    })
}

/// Waits for a thread's result without blocking this test's runtime, and
/// fails rather than wait forever.
async fn finished<T>(thread: std::thread::JoinHandle<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !thread.is_finished() {
        assert!(Instant::now() < deadline, "Still running");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    thread.join().unwrap()
}

/// The service's next connection, once it has the request for `route`.
async fn next_request(
    listener: &tokio::net::TcpListener,
    route: &str,
) -> BufReader<tokio::net::TcpStream> {
    let (socket, _) = tokio::time::timeout(Duration::from_secs(10), listener.accept())
        .await
        .unwrap_or_else(|_| panic!("No request for {route}"))
        .unwrap();
    let mut socket = BufReader::new(socket);
    assert_eq!(read_request(&mut socket).await.0, route);
    socket
}

/// Approves a connector session for an assistant Orka can't verify, with read
/// access to shared context and browser handoffs.
async fn approved_session() -> (String, String) {
    let identity = ProcessIdentity::read(std::process::id()).unwrap().0;
    let peer = Peer {
        helper: identity.clone(),
        assistant: identity,
    };
    let (id, secret) = (Uuid::new_v4().to_string(), "b".repeat(64));
    let request =
        plugin_connection::initialize_session(&id, &secret, "Fixture", &peer, None).unwrap();
    plugin_connection::plugin_authorization(
        "approve".into(),
        json!({"requestId":request["requestId"],"scopes":["orka.read",HANDOFF_READ_SCOPE]}),
    )
    .await
    .unwrap();
    (id, secret)
}

/// Signs in to `origin` with the fixture's project and its seeded files.
/// Returns what a local tool for that project receives.
fn local_project(f: &mut Fixture, origin: &str) -> Value {
    let mut request = signed_in(f, origin);
    f.project["sharing"] = json!(crate::projects::Sharing::default());
    let id = f.project["id"].as_str().unwrap().to_owned();
    db::upsert(&f.db, "projects", &id, "", &f.project).unwrap();
    super::sharing_tests::seed(f);
    request["projectId"] = json!(id);
    request["kind"] = json!("skill");
    request
}

/// Lists the project's skill and previews it for sharing.
async fn previewed_skill(mut request: Value) -> Value {
    let listed = selective_sharing::command("list_local_resources", &request)
        .await
        .unwrap();
    request["resourceId"] = listed["items"][0]["resourceId"].clone();
    let preview = selective_sharing::command("preview_share", &request)
        .await
        .unwrap();
    request["previewToken"] = preview["previewToken"].clone();
    request
}

/// The input that installs the project's own skill at `target`.
async fn skill_install(request: &Value, target: &str) -> Value {
    let skills = plugin_operations::command("list_skills", request, None)
        .await
        .unwrap();
    let skill = skills["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["origin"] == "local")
        .unwrap();
    let mut install = request.clone();
    install["skillId"] = skill["skillId"].clone();
    install["snapshotHash"] = skill["snapshotHash"].clone();
    install["origin"] = json!("local");
    install["target"] = json!(target);
    install
}

#[tokio::test]
async fn service_tools_answer_during_any_sync() {
    let mut f = Fixture::new();
    let reconnect = Arc::new(AtomicBool::new(false));
    // Signing out or switching account invalidates the connector's grant.
    let hook: Hook = Box::new({
        let reconnect = reconnect.clone();
        move |route| {
            if route == "POST /v2/connector/tools" && reconnect.load(Ordering::SeqCst) {
                plugin_connection::invalidate("The fixture's account changed.").unwrap();
            }
        }
    });
    let content = json!({"items":[],"nextCursor":null});
    let service = Service::start(
        vec![
            (
                "GET /v2/instance".into(),
                200,
                json!({"version":1,"auth":{"browserOrigin":"http://localhost:3000"},
                    "desktopConnector":1,"browserHandoffProjects":1}),
            ),
            (
                "POST /v2/connector/tools".into(),
                200,
                json!({"structuredContent":content,"content":[{"type":"text","text":content.to_string()}]}),
            ),
        ],
        Some(hook),
    )
    .await;
    signed_in(&mut f, &service.url);
    let (id, secret) = approved_session().await;
    let project = f.project["id"].as_str().unwrap().to_owned();
    for scope in [Some(project.as_str()), None] {
        let _sync = sync(scope);
        for name in ["get_profile", "list_handoffs"] {
            let result = crate::plugin_mcp::call_session(&id, &secret, name, &json!({}))
                .await
                .unwrap();
            assert_eq!(result["structuredContent"], content, "{name}");
        }
    }
    // With no lock, the check after each request is what keeps an answer
    // from reaching an assistant once the account changes.
    reconnect.store(true, Ordering::SeqCst);
    assert_eq!(
        crate::plugin_mcp::call_session(&id, &secret, "get_profile", &json!({}))
            .await
            .unwrap_err(),
        plugin_connection::RECONNECT
    );
}

#[tokio::test]
async fn local_tools_run_beside_other_projects_syncs() {
    let mut f = Fixture::new();
    // A service without one-off sharing keeps a share queued.
    let service = Service::start(vec![(CAPABILITIES_ROUTE.into(), 200, json!({}))], None).await;
    let request = local_project(&mut f, &service.url);
    let _other = sync(Some(&Uuid::new_v4().to_string()));
    let request = previewed_skill(request).await;
    let receipt = selective_sharing::command("share_selected", &request)
        .await
        .unwrap();
    assert_eq!(receipt["status"], "queued");
    assert_eq!(receipt["reason"], "unsupported");
    let install = skill_install(&request, "project").await;
    assert_eq!(
        plugin_operations::command("install_skill", &install, None)
            .await
            .unwrap()["status"],
        "installed"
    );
    assert!(f.root.join(".claude/skills/example/SKILL.md").is_file());
}

#[test]
fn local_tools_wait_for_their_projects_sync() {
    let mut f = Fixture::new();
    let request = local_project(&mut f, "https://plugin.example");
    let project = f.project["id"].as_str().unwrap().to_owned();
    let syncing = sync(Some(&project));
    let tools = [
        tool("list_local_resources", &request),
        tool("list_skills", &request),
    ];
    std::thread::sleep(Duration::from_millis(300));
    assert!(tools.iter().all(|tool| !tool.is_finished()));
    drop(syncing);
    for tool in tools {
        let listed = tool.join().unwrap().unwrap();
        assert_eq!(listed["items"].as_array().unwrap().len(), 1, "{listed}");
    }
}

#[tokio::test]
async fn an_install_for_an_assistant_waits_for_every_sync() {
    let mut f = Fixture::new();
    let request = local_project(&mut f, "https://plugin.example");
    let install = skill_install(&request, "claude").await;
    fs::create_dir_all(native::claude_home().unwrap()).unwrap();
    // Installs from other projects write the same folder, so an install for
    // an assistant holds the whole workspace.
    let other = sync(Some(&Uuid::new_v4().to_string()));
    let installing = tool("install_skill", &install);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!installing.is_finished());
    drop(other);
    assert_eq!(finished(installing).await.unwrap()["target"], "claude");
    assert!(native::claude_home()
        .unwrap()
        .join("skills/example/SKILL.md")
        .is_file());
}

#[tokio::test]
async fn memory_session_and_plan_catalogs_wait_for_every_sync() {
    let mut f = Fixture::new();
    let request = local_project(&mut f, "https://plugin.example");
    // Their scans hold SQLite's write lock while they walk the repository or
    // read the assistants' history, which would stall other projects' syncs.
    let other = sync(Some(&Uuid::new_v4().to_string()));
    let calls: Vec<_> = [
        ("list_local_resources", "memory"),
        ("list_local_resources", "session"),
        ("list_local_resources", "plan"),
        ("preview_share", "memory"),
    ]
    .into_iter()
    .map(|(action, kind)| {
        let mut request = request.clone();
        request["kind"] = json!(kind);
        request["resourceId"] = json!(Uuid::new_v4().to_string());
        (action, tool(action, &request))
    })
    .collect();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(calls.iter().all(|(_, call)| !call.is_finished()));
    drop(other);
    for (action, call) in calls {
        let result = finished(call).await;
        if action == "preview_share" {
            assert_eq!(
                result.unwrap_err(),
                "Local resource unavailable; list this category again"
            );
        } else {
            assert!(result.is_ok(), "{result:?}");
        }
    }
}

#[tokio::test]
async fn a_share_and_its_projects_sync_take_turns() {
    let mut f = Fixture::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let request = previewed_skill(local_project(&mut f, &origin)).await;
    // The account opts out of usage analytics, so the sync's timing signal
    // doesn't probe this service while it answers the share.
    db::set(&f.db, crate::settings::OPT_OUT, &json!(true)).unwrap();
    let project = f.project["id"].as_str().unwrap().to_owned();
    let interval = Interval::from_config(&json!({}));
    let mut queue = SyncQueue::new(0);
    // The share holds its project while it sends what it queued, so the sync
    // it requested can't send the same item.
    let first = tool("share_selected", &request);
    let socket = next_request(&listener, CAPABILITIES_ROUTE).await;
    assert!(!queue
        .run_next(&interval, async |_, _| panic!(
            "The project synced while its share was sending"
        ))
        .await
        .unwrap());
    // A service without one-off sharing keeps the share queued.
    respond(socket, 200, &json!({})).await;
    let receipt = finished(first).await.unwrap();
    assert_eq!(receipt["reason"], "unsupported");
    // The sync then finds what the share recorded. A share sent again during
    // the sync waits for it instead of answering busy.
    let mut second = None;
    assert!(queue
        .run_next(&interval, async |db, job| {
            assert_eq!(job.project, project);
            assert_eq!(
                db::rows(db, "SELECT json_object('error',error) FROM outbox", &[]).unwrap(),
                [json!({"error":receipt["error"]})]
            );
            let retry = tool("share_selected", &request);
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert!(!retry.is_finished());
            second = Some(retry);
            Ok(Outcome::Synced)
        })
        .await
        .unwrap());
    let socket = next_request(&listener, CAPABILITIES_ROUTE).await;
    respond(socket, 200, &json!({})).await;
    assert_eq!(
        finished(second.unwrap()).await.unwrap()["requestId"],
        receipt["requestId"]
    );
    assert_eq!(f.outbox().len(), 1);
}

/// What the sign-in service answers with for `account`.
fn session(account: &str, token: &str) -> Value {
    json!({"user":{"id":account},"access_token":token,"refresh_token":format!("{token} refresh"),"expires_in":3600})
}

/// Starts refreshing `owner`'s expired session, and returns the refresh with
/// the sign-in service's connection, which has its request.
async fn refreshing(
    listener: &tokio::net::TcpListener,
    owner: &str,
    origin: &str,
) -> (
    tokio::task::JoinHandle<db::Result<String>>,
    BufReader<tokio::net::TcpStream>,
) {
    crate::auth::test_session(&json!({
        "user":{"id":owner},"access_token":"expired","refresh_token":"old","expires_at":0
    }))
    .unwrap();
    let refresh = {
        let (owner, origin) = (owner.to_owned(), origin.to_owned());
        tokio::spawn(async move { crate::auth::token_for_service(&owner, &origin).await })
    };
    let socket = next_request(listener, "POST /auth/token?grant_type=refresh_token").await;
    (refresh, socket)
}

#[tokio::test]
async fn signing_in_or_out_waits_for_a_token_refresh_in_flight() {
    let f = Fixture::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    // A password-only self-hosted service, which offers password sign-in.
    db::set(
        &f.db,
        "config",
        &json!({"apiUrl":origin,"mode":"self-hosted"}),
    )
    .unwrap();
    crate::test_support::install_memory_keychain();
    let owner = db::get(&f.db, "user").unwrap().as_str().unwrap().to_owned();
    // Tools refresh the session holding no lock, so a sign-out can come while
    // a refresh waits for the sign-in service. It waits for the refresh to
    // save its session, rather than have the refresh bring the session back.
    let (refresh, socket) = refreshing(&listener, &owner, &origin).await;
    let sign_out = tokio::task::spawn_blocking(crate::auth::sign_out);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!sign_out.is_finished(), "{:?}", sign_out.await);
    respond(socket, 200, &session(&owner, "fresh")).await;
    assert_eq!(refresh.await.unwrap().unwrap(), "fresh");
    sign_out.await.unwrap().unwrap();
    assert_eq!(crate::auth::session().unwrap_err(), "Sign in required");
    // A sign-in waits the same way, so the account it signs in stays.
    let (refresh, socket) = refreshing(&listener, &owner, &origin).await;
    let other = Uuid::new_v4().to_string();
    let sign_in = std::thread::spawn(|| {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(crate::auth::sign_in(
                "other@example.com".into(),
                "fixture".into(),
            ))
    });
    let instance = next_request(&listener, "GET /v2/instance").await;
    respond(
        instance,
        200,
        &json!({"version":1,"auth":{"password":true,"github":false,"emailCode":false}}),
    )
    .await;
    let password = next_request(&listener, "POST /auth/token?grant_type=password").await;
    respond(password, 200, &session(&other, "signed in")).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!sign_in.is_finished());
    respond(socket, 200, &session(&owner, "fresh")).await;
    assert_eq!(refresh.await.unwrap().unwrap(), "fresh");
    finished(sign_in).await.unwrap();
    assert_eq!(crate::auth::session().unwrap()["user"]["id"], other);
}
