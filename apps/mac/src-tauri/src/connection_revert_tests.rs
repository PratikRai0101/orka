//! Settings reverts the Team changes a cloud connection made, through the
//! service's connection revert route.
use super::knowledge_role_tests::loopback;
use super::*;
use crate::test_http::serve;

const ROUTE: &str = "POST /v2/connections/revert";

fn context(f: &Fixture) -> Value {
    json!({
        "user": db::get(&f.db, "user").unwrap(),
        "service": db::get(&f.db, "config").unwrap()["apiUrl"],
    })
}

async fn revert(f: &Fixture, input: Value) -> db::Result<Value> {
    crate::settings::settings_command("connection-revert".into(), context(f), Some(input)).await
}

async fn finished(server: tokio::task::JoinHandle<()>) {
    tokio::time::timeout(std::time::Duration::from_secs(10), server)
        .await
        .expect("The service is still waiting for a request")
        .unwrap();
}

fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn connection_reverts_send_only_the_fields_each_action_takes() {
    let f = Fixture::new();
    let listener = loopback(&f).await;
    let project = f.project["id"].as_str().unwrap().to_owned();
    let (connection, cursor, request, created, edited) = (id(), id(), id(), id(), id());
    let listed = json!({
        "connections": [{"connectionId": connection, "authorId": "author", "revoked": true, "client": "Cursor"}],
        "nextAfterConnectionId": null,
    });
    let previewed = json!({
        "items": [
            {"resourceId": created, "status": "eligible", "kind": "memory", "title": "Notes",
             "expectedRevision": 2, "targetRevision": 0, "operation": "remove_creation"},
            {"resourceId": edited, "status": "skipped", "reason": "edited_since", "kind": "plan",
             "title": "Launch", "expectedRevision": 5},
        ],
        "nextAfterResourceId": null,
    });
    let applied = json!({"items": [
        {"resourceId": created, "status": "reverted", "operation": "remove_creation", "revision": 7},
        {"resourceId": edited, "status": "skipped", "reason": "edited_since"},
    ]});
    let apply = json!({
        "projectId": project, "action": "apply", "connectionId": connection, "requestId": request,
        "items": [
            {"resourceId": created, "expectedRevision": 2},
            {"resourceId": edited, "expectedRevision": 5},
        ],
    });
    let server = tokio::spawn(serve(
        listener,
        vec![
            (
                ROUTE,
                json!({"projectId": project, "action": "list"}),
                200,
                listed.clone(),
            ),
            (
                ROUTE,
                json!({"projectId": project, "action": "preview", "connectionId": connection,
                       "afterResourceId": cursor}),
                200,
                previewed.clone(),
            ),
            (ROUTE, apply.clone(), 200, applied.clone()),
            // A retry repeats the request exactly, so the service replays its result.
            (ROUTE, apply, 200, applied.clone()),
        ],
    ));

    // Fields another action takes, and fields the service doesn't, stay on this Mac.
    let listing = json!({"action": "list", "projectId": project, "connectionId": connection});
    assert_eq!(revert(&f, listing).await.unwrap(), listed);
    let preview = json!({"action": "preview", "projectId": project, "connectionId": connection,
                         "afterResourceId": cursor, "afterConnectionId": cursor});
    assert_eq!(revert(&f, preview).await.unwrap(), previewed);
    let selection = json!({
        "action": "apply", "projectId": project, "connectionId": connection, "requestId": request,
        "afterResourceId": cursor, "kind": "memory",
        "items": [
            {"resourceId": created, "expectedRevision": 2, "title": "Notes"},
            {"resourceId": edited, "expectedRevision": 5, "status": "eligible"},
        ],
    });
    assert_eq!(revert(&f, selection.clone()).await.unwrap(), applied);
    assert_eq!(revert(&f, selection).await.unwrap(), applied);
    finished(server).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn connection_reverts_refuse_malformed_requests_before_they_reach_the_service() {
    let f = Fixture::new();
    let listener = loopback(&f).await;
    let project = f.project["id"].as_str().unwrap().to_owned();
    let (connection, resource) = (id(), id());
    let apply = |items: Value| {
        json!({"action": "apply", "projectId": project, "connectionId": connection,
               "requestId": id(), "items": items})
    };
    let many: Vec<Value> = (0..101)
        .map(|_| json!({"resourceId": id(), "expectedRevision": 1}))
        .collect();
    // The service accepts only the hyphenated form of an ID.
    let unhyphenated = resource.replace('-', "");
    for (input, error) in [
        (
            json!({"action": "close", "projectId": project}),
            "Unknown connection revert action",
        ),
        (json!({"action": "list"}), "Choose a project"),
        (
            json!({"action": "list", "projectId": "orka"}),
            "Invalid connection revert request",
        ),
        (
            json!({"action": "list", "projectId": project.replace('-', "")}),
            "Invalid connection revert request",
        ),
        (
            json!({"action": "preview", "projectId": project}),
            "Choose a connection",
        ),
        (
            json!({"action": "preview", "projectId": project, "connectionId": connection,
                   "afterResourceId": "next"}),
            "Invalid connection revert request",
        ),
        (
            json!({"action": "apply", "projectId": project, "connectionId": connection,
                   "items": [{"resourceId": resource, "expectedRevision": 1}]}),
            "Invalid connection revert request",
        ),
        (apply(json!([])), "Choose 1 to 100 changes to revert"),
        (apply(json!(many)), "Choose 1 to 100 changes to revert"),
        (
            apply(json!([{"resourceId": resource, "expectedRevision": 0}])),
            "Invalid change",
        ),
        (
            apply(json!([{"resourceId": "notes", "expectedRevision": 1}])),
            "Invalid change",
        ),
        (
            apply(json!([{"resourceId": unhyphenated, "expectedRevision": 1}])),
            "Invalid change",
        ),
        (
            apply(json!([{"resourceId": format!("{{{resource}}}"), "expectedRevision": 1}])),
            "Invalid change",
        ),
        // Past the largest integer JavaScript represents exactly.
        (
            apply(json!([{"resourceId": resource, "expectedRevision": 9_007_199_254_740_992_u64}])),
            "Invalid change",
        ),
        (
            apply(json!([
                {"resourceId": resource, "expectedRevision": 1},
                {"resourceId": resource.to_uppercase(), "expectedRevision": 2},
            ])),
            "Select each change only once",
        ),
    ] {
        assert_eq!(revert(&f, input).await.unwrap_err(), error);
    }
    // Another account's or service's Settings can't act here either.
    let elsewhere = json!({"user": context(&f)["user"], "service": "https://different.example"});
    let listing = json!({"action": "list", "projectId": project});
    assert!(crate::settings::settings_command(
        "connection-revert".into(),
        elsewhere,
        Some(listing.clone())
    )
    .await
    .unwrap_err()
    .contains("Account or service changed"));

    // The first request the service sees is this one, and its refusal keeps
    // its status for Settings to explain.
    let server = tokio::spawn(serve(
        listener,
        vec![(
            ROUTE,
            json!({"projectId": project, "action": "list"}),
            403,
            json!({"error": "Project access denied"}),
        )],
    ));
    assert_eq!(
        revert(&f, listing).await.unwrap_err(),
        "403: Project access denied"
    );
    finished(server).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_for_an_account_that_changed_meanwhile_is_dropped() {
    let f = Fixture::new();
    let listener = loopback(&f).await;
    let project = f.project["id"].as_str().unwrap().to_owned();
    // This Mac signs in to another account while the service is answering.
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = tokio::io::BufReader::new(socket);
        assert_eq!(crate::test_http::read_request(&mut socket).await.0, ROUTE);
        db::set(&db::open().unwrap(), "user", &json!("another-account")).unwrap();
        let listed = json!({"connections": [], "nextAfterConnectionId": null});
        crate::test_http::respond(socket, 200, &listed).await;
    });
    assert_eq!(
        revert(&f, json!({"action": "list", "projectId": project}))
            .await
            .unwrap_err(),
        "Account or service changed. Reopen Settings."
    );
    finished(server).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revert_without_an_answer_says_so_instead_of_queuing_anything() {
    let f = Fixture::new();
    let listener = loopback(&f).await;
    let project = f.project["id"].as_str().unwrap().to_owned();
    let input = json!({
        "action": "apply", "projectId": project, "connectionId": id(), "requestId": id(),
        "items": [{"resourceId": id(), "expectedRevision": 3}],
    });
    // The service reads the request, then closes the connection unanswered.
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = tokio::io::BufReader::new(socket);
        assert_eq!(crate::test_http::read_request(&mut socket).await.0, ROUTE);
    });
    assert_eq!(
        revert(&f, input).await.unwrap_err(),
        "The service didn’t answer"
    );
    finished(server).await;
}
