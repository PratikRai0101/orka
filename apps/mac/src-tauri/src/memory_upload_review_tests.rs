use super::*;
use crate::memory_upload_review::{CONTEXT_LIMIT, LOCAL_REVIEW};
use crate::test_http::serve;

#[test]
fn learned_memory_sync_keeps_frozen_request_across_restart_permissions_and_owner_decision() {
    let _serial = crate::tests::SERIAL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(verify_memory_sync());
}

async fn verify_memory_sync() {
    let home = tempfile::tempdir().unwrap();
    std::env::set_var("ORKA_TEST_HOME", home.path());
    crate::test_support::install_memory_keychain();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let owner = uuid::Uuid::new_v4().to_string();
    db::set(&db::open().unwrap(), "config", &json!({"apiUrl":origin})).unwrap();
    crate::auth::test_session(
        &json!({"user":{"id":owner},"access_token":"fixture","refresh_token":"fixture"}),
    )
    .unwrap();
    let db = db::open().unwrap();
    let project = json!({"id":"project","name":"Fixture","governed":false,"path":home.path(),"sharing":{"memory":true}});
    db::upsert(&db, "projects", "project", "", &project).unwrap();
    let change = json!({"version":2,"id":"request","deviceId":db::device(&db).unwrap(),"projectId":"project","baseRevision":2,"resource":{"resourceId":"memory","kind":"memory","files":[],"source":"codex","logicalPath":"knowledge/fixture.md","title":"Fixture"}});
    indexer::queue(&db, "project", "/v2/sync/push", &change).unwrap();
    // Older clients serialize object members in insertion order.
    db.execute("UPDATE outbox SET value=json_set(json_remove(value,'$.baseRevision'),'$.baseRevision',2) WHERE id='request'",[]).unwrap();
    let persisted: String = db
        .query_row("SELECT value FROM outbox WHERE id='request'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_ne!(persisted, change.to_string());
    assert_eq!(serde_json::from_str::<Value>(&persisted).unwrap(), change);

    let mut summary = json!({"id":"request","projectId":"project","resourceId":"memory","decisionKind":"memory_conflict","status":"pending"});
    let capabilities = (
        "GET /v2/projects/capabilities",
        Value::Null,
        200,
        json!({"memoryDecisionPush":1}),
    );
    let list = json!({"action":"requests","input":{"projectId":"project"}});
    let mut calls = vec![
        capabilities.clone(),
        (
            "POST /v2/sync/push?memoryDecision=1",
            change.clone(),
            202,
            json!({"status":"approval_required","request":summary}),
        ),
        (
            "POST /v2/governance/action",
            list.clone(),
            200,
            json!([summary]),
        ),
    ];
    summary["status"] = json!("stale");
    calls.push((
        "POST /v2/governance/action",
        list.clone(),
        200,
        json!([summary]),
    ));
    summary["status"] = json!("rejected");
    let mut unrelated = summary.clone();
    unrelated["resourceId"] = json!("other");
    calls.push((
        "POST /v2/governance/action",
        list.clone(),
        200,
        json!([unrelated]),
    ));
    calls.push((
        "POST /v2/governance/action",
        list.clone(),
        200,
        json!([summary]),
    ));
    calls.push(capabilities);
    let mut accepted = change["resource"].clone();
    accepted["projectId"] = project["id"].clone();
    accepted["revision"] = json!(3);
    accepted["deleted"] = json!(true);
    calls.push(("POST /v2/sync/push?memoryDecision=1",change.clone(),200,json!({"event":{"resource":accepted,"conflicts":[]},"memoryDecision":{"requestId":"request","status":"rejected"}})));
    let mut old = change.clone();
    old["id"] = json!("old-size");
    let mut independent = change.clone();
    independent["id"] = json!("independent");
    independent["resource"]["resourceId"] = json!("second-memory");
    let mut second = independent["resource"].clone();
    second["projectId"] = project["id"].clone();
    second["revision"] = json!(1);
    calls.extend([
        ("GET /v2/projects/capabilities", Value::Null, 200, json!({})),
        (
            "POST /v2/sync/push",
            old.clone(),
            503,
            json!({"error":"Memory consolidation pending: jev_context_limit"}),
        ),
        (
            "POST /v2/sync/push",
            independent.clone(),
            200,
            json!({"event":{"resource":second,"conflicts":[]}}),
        ),
    ]);
    let mut lost = change.clone();
    lost["id"] = json!("lost-response");
    let mut lost_review = summary.clone();
    lost_review["id"] = lost["id"].clone();
    lost_review["status"] = json!("pending");
    calls.push((
        "POST /v2/governance/action",
        list.clone(),
        200,
        json!([lost_review]),
    ));
    calls.push(("GET /v2/projects/capabilities", Value::Null, 200, json!({})));
    calls.extend([
        ("POST /v2/governance/action", list, 200, json!([lost_review])),
        ("GET /v2/projects/capabilities", Value::Null, 200, json!({"memoryHold":1})),
        ("POST /v2/sync/push?memoryDecision=2", old.clone(), 200,
          json!({"event":{"resource":accepted,"conflicts":[]},"memoryDecision":{"requestId":"old-size","status":"held","withholdContext":true}})),
    ]);
    let server = tokio::spawn(serve(listener, calls));
    let drain = |mut db: rusqlite::Connection, p: Value, owner: String| async move {
        assert!(SyncPass::new(&mut db, &owner, None)
            .drain_outbox(&p)
            .await
            .unwrap()
            .is_continue());
    };
    drain(db, project.clone(), owner.clone()).await;
    // Each cycle opens SQLite again. Turning off sharing temporarily must also suppress replay.
    let mut paused = project.clone();
    paused["sharing"]["memory"] = json!(false);
    drain(db::open().unwrap(), paused, owner.clone()).await;
    for _ in 0..3 {
        drain(db::open().unwrap(), project.clone(), owner.clone()).await;
        let db = db::open().unwrap();
        let row = db::rows(
            &db,
            "SELECT json_object('value',json(value),'error',error) FROM outbox",
            &[],
        )
        .unwrap();
        assert_eq!(
            row,
            json!([{"value":change,"error":crate::selective_sharing::OWNER_DECISION_PENDING}])
                .as_array()
                .unwrap()
                .clone()
        );
    }
    drain(db::open().unwrap(), project.clone(), owner.clone()).await;

    let db = db::open().unwrap();
    assert!(db::rows(&db, "SELECT value FROM outbox", &[])
        .unwrap()
        .is_empty());
    assert_eq!(
        crate::governance::resource(&db, "memory").unwrap(),
        accepted
    );

    // A preceding desktop can leave the exact legacy 503 in the persisted queue.
    // Start this independent legacy-server case at the first queued item.
    db::set(&db, "syncUploadCursor:project", &json!(0)).unwrap();
    indexer::queue(&db, "project", "/v2/sync/push", &old).unwrap();
    indexer::queue(&db, "project", "/v2/sync/push", &independent).unwrap();
    drain(db, project.clone(), owner.clone()).await;
    let db = db::open().unwrap();
    assert_eq!(
        crate::governance::resource(&db, "second-memory").unwrap(),
        second
    );
    assert_eq!(
        db.query_row("SELECT error FROM outbox WHERE id='old-size'", [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap(),
        LOCAL_REVIEW
    );
    db.execute(
        "UPDATE outbox SET error=? WHERE id='old-size'",
        [CONTEXT_LIMIT],
    )
    .unwrap();
    // An ungoverned pull omits requests, so a checked archive from a lost 202 must
    // still consult project-scoped summaries before it can be treated as settled.
    let archive = json!({"id":"retired","projectId":"project","retiredMemoryUploads":{"lost-response":{"change":lost,"status":"unknown"}}});
    db::upsert(&db, "drafts", "retired", "project", &archive).unwrap();
    crate::governance::reconcile_request_page(&db, "project", &json!([]), true).unwrap();
    assert_eq!(
        crate::memory_upload::unsettled(&db, "project", &lost["resource"]).unwrap()[0]["status"],
        "checked"
    );
    drain(db, project.clone(), owner.clone()).await;
    assert_eq!(
        crate::memory_upload::unsettled(&db::open().unwrap(), "project", &lost["resource"])
            .unwrap()[0]["status"],
        "pending"
    );
    assert_eq!(
        db::open()
            .unwrap()
            .query_row("SELECT error FROM outbox WHERE id='old-size'", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap(),
        LOCAL_REVIEW
    );
    drain(db::open().unwrap(), project, owner).await;
    server.await.unwrap();
    assert!(db::rows(
        &db::open().unwrap(),
        "SELECT value FROM outbox WHERE id='old-size'",
        &[]
    )
    .unwrap()
    .is_empty());
}

#[test]
fn archived_memory_review_refresh_preserves_sqlite_appended_fields() {
    let home = tempfile::tempdir().unwrap();
    let db = db::open_at(home.path()).unwrap();
    let draft = json!({"id":"draft","projectId":"p","retiredMemoryUploads":{"r":{"change":{"id":"r","projectId":"p","resource":{"resourceId":"m"}},"status":"pending"}}});
    db::upsert(&db, "drafts", "draft", "p", &draft).unwrap();
    db.execute(
        "UPDATE drafts SET value=json_set(value,'$.latestCapture','private') WHERE id='draft'",
        [],
    )
    .unwrap();
    let catalog = json!({"requests":[{"id":"r","projectId":"p","resourceId":"m","decisionKind":"memory_conflict","status":"rejected"}]});
    db::set(&db, "governance:p", &catalog).unwrap();
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(crate::memory_upload_review::refresh_waiting(
            &db,
            "fixture",
            &json!({"id":"p","governed":true}),
            &mut [],
        ))
        .unwrap();
    let current = db::rows(&db, "SELECT value FROM drafts WHERE id='draft'", &[])
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(current["latestCapture"], "private");
    assert_eq!(current["retiredMemoryUploads"]["r"]["status"], "rejected");
}
