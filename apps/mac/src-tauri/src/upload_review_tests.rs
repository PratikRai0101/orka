use super::knowledge_role_tests::{governance_catalog, loopback, role_catalog, CATALOG_ROUTE};
use super::*;
use crate::test_http::{read_request, respond, serve};
use crate::upload_review;

fn prepare() -> (Fixture, Value, Value, Value, PathBuf) {
    let f = Fixture::new();
    db::set(
        &f.db,
        "config",
        &json!({"apiUrl":"https://plan-review.example"}),
    )
    .unwrap();
    queued_plan(f)
}

/// A plan upload queued for the configured service, which refused it because
/// the shared plan changed.
fn queued_plan(mut f: Fixture) -> (Fixture, Value, Value, Value, PathBuf) {
    f.project["role"] = json!("owner");
    f.project["governed"] = json!(true);
    f.project["folderIdentity"] = json!(indexer::folder_identity(&f.root).unwrap());
    db::upsert(
        &f.db,
        "projects",
        f.project["id"].as_str().unwrap(),
        "",
        &f.project,
    )
    .unwrap();
    drop(db::open().unwrap());
    let origin = db::get(&f.db, "config").unwrap()["apiUrl"].clone();
    let resource_id = uuid::Uuid::new_v4().to_string();
    let upload_id = uuid::Uuid::new_v4().to_string();
    let file = |text: &[u8]| json!({"path":"content.md","hash":db::blob(text).unwrap(),"size":text.len(),"executable":false});
    let selected = json!({"resourceId":resource_id,"kind":"plan","source":"codex","logicalPath":"codex/files/release.md","title":"Release plan","files":[file(b"# Frozen queued plan\n")],"deleted":false});
    let request = json!({"version":2,"id":upload_id,"projectId":f.project["id"],"deviceId":uuid::Uuid::new_v4().to_string(),"baseRevision":2,"resource":selected});
    f.db.execute(
        "INSERT INTO outbox VALUES(?,?,?,?,?)",
        rusqlite::params![
            upload_id,
            f.project["id"].as_str(),
            "/v2/sync/push",
            request.to_string(),
            "409: Resource changed; refresh and review the exact version again"
        ],
    )
    .unwrap();
    let mut current = selected;
    current["projectId"] = f.project["id"].clone();
    current["revision"] = json!(3);
    current["files"] = json!([file(b"# Current shared plan\n")]);
    current["access"] = json!({"mode":"publish"});
    let input = json!({"accountId":db::get(&f.db,"user").unwrap(),"serviceOrigin":origin,"projectId":f.project["id"],"resourceId":resource_id,"uploadId":upload_id});
    let path = f.root.join(".codex/plans/release.md");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "# Newer private local edits\n").unwrap();
    (f, input, current, request, path)
}

fn review_input(f: &Fixture, input: &Value, current: &Value) -> Value {
    let preview = upload_review::preview_with_current(&f.db, input, current).unwrap();
    let mut input = input.clone();
    input["previewToken"] = preview["previewToken"].clone();
    input
}

#[test]
fn upload_review_reads_frozen_queue_and_current_shared_version_without_touching_local_files() {
    let (f, input, current, request, path) = prepare();
    let preview = upload_review::preview_with_current(&f.db, &input, &current).unwrap();
    assert_eq!(preview["before"]["content.md"], "# Current shared plan\n");
    assert_eq!(preview["files"]["content.md"], "# Frozen queued plan\n");
    assert_eq!(preview["revision"], 3);
    assert_eq!(
        preview["afterManifest"][0]["hash"],
        request["resource"]["files"][0]["hash"]
    );
    assert_eq!(f.outbox(), vec![request]);
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "# Newer private local edits\n"
    );
}

#[test]
fn upload_review_retry_changes_only_request_identity_and_reviewed_base_and_replays_once() {
    let (f, input, current, original, path) = prepare();
    let input = review_input(&f, &input, &current);
    let result = upload_review::retry_with_current(&f.db, &input, &current).unwrap();
    assert_eq!(result["status"], "queued");
    assert_ne!(result["requestId"], original["id"]);
    let mut expected = original.clone();
    expected["id"] = result["requestId"].clone();
    expected["baseRevision"] = json!(3);
    assert_eq!(f.outbox(), vec![expected]);
    assert_eq!(
        f.db.query_row("SELECT count(*) FROM sync_queue", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        upload_review::retry_with_current(&f.db, &input, &json!({})).unwrap(),
        result
    );
    assert_eq!(f.outbox().len(), 1);
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "# Newer private local edits\n"
    );
    let retained = db::get(
        &f.db,
        &format!("upload-preview:{}", input["previewToken"].as_str().unwrap()),
    )
    .unwrap();
    assert_eq!(retained["queue"]["value"], original);
    assert!(db::blob_read(original["resource"]["files"][0]["hash"].as_str().unwrap()).is_ok());
}

/// A reviewed upload by a consumer, against a loopback service. It was queued
/// and reviewed while this user still contributed.
async fn consumer_review() -> (Fixture, Value, Value, Value, tokio::net::TcpListener) {
    let mut f = Fixture::new();
    let listener = loopback(&f).await;
    // Signing in moves the cache to this account's database.
    f.db = db::open().unwrap();
    let (mut f, input, current, original, _) = queued_plan(f);
    let input = review_input(&f, &input, &current);
    f.project["role"] = json!("member");
    f.project["knowledgeRoles"] = json!(true);
    f.project["knowledgeRole"] = json!("consumer");
    db::upsert(
        &f.db,
        "projects",
        f.project["id"].as_str().unwrap(),
        "",
        &f.project,
    )
    .unwrap();
    (f, input, current, original, listener)
}

#[tokio::test]
async fn a_consumer_cannot_queue_a_reviewed_upload_again() {
    let (f, input, _, original, listener) = consumer_review().await;
    let server = tokio::spawn(serve(
        listener,
        vec![(
            CATALOG_ROUTE,
            Value::Null,
            200,
            role_catalog(&f, "member", "consumer"),
        )],
    ));
    assert_eq!(
        upload_review::retry(&f.db, &input).await.unwrap_err(),
        "You’re a consumer in this project. You can read and post in the Inbox, but not publish. Ask the project’s Owner or an Admin to make you a contributor."
    );
    tokio::time::timeout(std::time::Duration::from_secs(10), server)
        .await
        .expect("The service is still waiting for a request")
        .unwrap();
    assert_eq!(f.outbox(), vec![original]);
}

#[tokio::test]
async fn a_consumer_made_a_contributor_since_the_last_sync_can_queue_a_reviewed_upload_again() {
    let (f, input, current, original, listener) = consumer_review().await;
    let id = f.project["id"].as_str().unwrap();
    // The new role makes the cached permissions stale, so they're read again.
    let exchanges = [
        (
            CATALOG_ROUTE.to_owned(),
            Value::Null,
            role_catalog(&f, "member", "contributor"),
        ),
        (
            "POST /v2/governance/action".to_owned(),
            json!({"action":"catalog","input":{"projectId":id}}),
            governance_catalog("contributor"),
        ),
        (
            format!("GET /v2/sync/pull?projectId={id}&cursor=0&governance=1&policyRevision=-1"),
            Value::Null,
            json!({"events":[{"resource":current}],"hasMore":false}),
        ),
    ];
    let server = tokio::spawn(async move {
        for (route, body, response) in exchanges {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = tokio::io::BufReader::new(socket);
            assert_eq!(read_request(&mut socket).await, (route, body));
            respond(socket, 200, &response).await;
        }
    });
    let result = upload_review::retry(&f.db, &input).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), server)
        .await
        .expect("The service is still waiting for a request")
        .unwrap();
    assert_eq!(result["status"], "queued");
    let mut expected = original;
    expected["id"] = result["requestId"].clone();
    expected["baseRevision"] = json!(3);
    assert_eq!(f.outbox(), vec![expected]);
}

#[tokio::test]
async fn a_consumers_review_of_a_queued_plan_loads_when_tried_again_after_a_service_failure() {
    let (f, input, mut current, original, listener) = consumer_review().await;
    current["access"] = json!({"mode":"read"});
    let route = format!(
        "GET /v2/sync/pull?projectId={}&cursor=0&governance=1&policyRevision=-1",
        f.project["id"].as_str().unwrap()
    );
    let exchanges = [
        (503, json!({"error":"Service unavailable"})),
        (
            200,
            json!({"events":[{"resource":current}],"hasMore":false}),
        ),
    ];
    let server = tokio::spawn(async move {
        for (status, response) in exchanges {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = tokio::io::BufReader::new(socket);
            assert_eq!(
                read_request(&mut socket).await,
                (route.clone(), Value::Null)
            );
            respond(socket, status, &response).await;
        }
    });
    assert_eq!(
        upload_review::preview(&f.db, &input).await.unwrap_err(),
        "503: Service unavailable"
    );
    let preview = upload_review::preview(&f.db, &input).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), server)
        .await
        .expect("The service is still waiting for a request")
        .unwrap();
    assert_eq!(preview["note"], CONSUMER_PLAN_NOTE);
    assert_eq!(preview["files"]["content.md"], "# Frozen queued plan\n");
    assert_eq!(f.outbox(), vec![original]);
}

#[tokio::test]
async fn offline_a_consumer_cannot_queue_a_reviewed_upload_again_and_is_told_to_sync() {
    let (f, input, _, original, listener) = consumer_review().await;
    drop(listener);
    assert_eq!(
        upload_review::retry(&f.db, &input).await.unwrap_err(),
        "You’re a consumer in this project. You can read and post in the Inbox, but not publish. Ask the project’s Owner or an Admin to make you a contributor. If your role just changed, sync and try again."
    );
    assert_eq!(f.outbox(), vec![original]);
}

#[test]
fn upload_review_rejects_remote_changes_and_invalidates_the_preview_without_losing_queue() {
    let (f, input, current, original, path) = prepare();
    let input = review_input(&f, &input, &current);
    let mut changed = current.clone();
    changed["revision"] = json!(4);
    assert!(upload_review::retry_with_current(&f.db, &input, &changed).is_err());
    assert!(upload_review::retry_with_current(&f.db, &input, &current).is_err());
    assert_eq!(f.outbox(), vec![original]);
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "# Newer private local edits\n"
    );
}

#[test]
fn upload_review_rejects_changed_queued_bytes_and_new_source_bindings() {
    let (f, input, current, mut request, _) = prepare();
    let reviewed = review_input(&f, &input, &current);
    request["resource"]["title"] = json!("A later queued snapshot");
    f.db.execute(
        "UPDATE outbox SET value=? WHERE id=?",
        rusqlite::params![request.to_string(), input["uploadId"].as_str()],
    )
    .unwrap();
    assert!(upload_review::retry_with_current(&f.db, &reviewed, &current).is_err());
    assert_eq!(f.outbox(), vec![request]);
    let reviewed = review_input(&f, &input, &current);
    let mut project = f.project.clone();
    project["repositoryRevision"] = json!(2);
    db::upsert(
        &f.db,
        "projects",
        project["id"].as_str().unwrap(),
        "",
        &project,
    )
    .unwrap();
    assert!(upload_review::retry_with_current(&f.db, &reviewed, &current).is_err());
    assert_eq!(f.outbox().len(), 1);
}

#[test]
fn upload_review_scopes_previews_to_account_service_project_resource_and_upload() {
    let (f, input, current, original, _) = prepare();
    let reviewed = review_input(&f, &input, &current);
    for (key, value) in [
        ("accountId", json!(uuid::Uuid::new_v4().to_string())),
        ("serviceOrigin", json!("https://other.example")),
        ("projectId", json!(uuid::Uuid::new_v4().to_string())),
        ("resourceId", json!(uuid::Uuid::new_v4().to_string())),
        ("uploadId", json!(uuid::Uuid::new_v4().to_string())),
    ] {
        let mut other = reviewed.clone();
        other[key] = value;
        assert!(
            upload_review::retry_with_current(&f.db, &other, &current).is_err(),
            "{key}"
        );
    }
    assert_eq!(f.outbox(), vec![original]);
    assert!(upload_review::retry_with_current(&f.db, &reviewed, &current).is_ok());
}

#[test]
fn upload_review_expiry_lost_access_deleted_resource_and_corrupt_blob_preserve_queue() {
    let (f, input, current, original, _) = prepare();
    for (key, value) in [
        ("access", json!({"mode":"read"})),
        ("deleted", json!(true)),
        ("source", json!("claude")),
        ("kind", json!("session")),
    ] {
        let mut changed = current.clone();
        changed[key] = value;
        assert!(upload_review::preview_with_current(&f.db, &input, &changed).is_err());
    }
    let reviewed = review_input(&f, &input, &current);
    let key = format!(
        "upload-preview:{}",
        reviewed["previewToken"].as_str().unwrap()
    );
    let mut preview = db::get(&f.db, &key).unwrap();
    preview["expires"] = json!(0);
    db::set(&f.db, &key, &preview).unwrap();
    assert!(upload_review::retry_with_current(&f.db, &reviewed, &current).is_err());
    let reviewed = review_input(&f, &input, &current);
    fs::write(
        db::blob_path(original["resource"]["files"][0]["hash"].as_str().unwrap()).unwrap(),
        "corrupted",
    )
    .unwrap();
    assert!(upload_review::retry_with_current(&f.db, &reviewed, &current).is_err());
    assert_eq!(f.outbox(), vec![original]);
}

#[test]
fn upload_review_only_marks_rejected_push_plans_and_snapshot_keeps_wire_body_private() {
    let (f, _, current, original, _) = prepare();
    assert!(upload_review::reviewable(
        "/v2/sync/push",
        Some("409: stale"),
        &original["resource"]
    ));
    for path in [
        "/local/selected-share",
        "/v2/sessions/resolve",
        "/local/context-share",
    ] {
        assert!(!upload_review::reviewable(
            path,
            Some("409: stale"),
            &original["resource"]
        ));
    }
    for error in [None, Some("503: offline"), Some("403: denied")] {
        assert!(!upload_review::reviewable(
            "/v2/sync/push",
            error,
            &original["resource"]
        ));
    }
    for kind in ["memory", "skill", "session"] {
        let mut resource = current.clone();
        resource["kind"] = json!(kind);
        assert!(!upload_review::reviewable(
            "/v2/sync/push",
            Some("409: stale"),
            &resource
        ));
    }
    let snapshot = crate::commands::snapshot().unwrap();
    assert_eq!(snapshot["outbox"][0]["reviewable"], true);
    for field in [
        "value",
        "raw",
        "path",
        "reviewPath",
        "reviewResource",
        "queueSource",
    ] {
        assert!(snapshot["outbox"][0].get(field).is_none(), "{field}");
    }
    f.db.execute("UPDATE outbox SET error=NULL", []).unwrap();
    assert_eq!(
        crate::commands::snapshot().unwrap()["outbox"][0]["reviewable"],
        false
    );
    let mut deletion = original.clone();
    deletion["resource"]["deleted"] = json!(true);
    f.db.execute(
        "UPDATE outbox SET value=?,error='409: stale'",
        [deletion.to_string()],
    )
    .unwrap();
    assert_eq!(
        crate::commands::snapshot().unwrap()["outbox"][0]["reviewable"],
        false
    );
}

#[test]
fn snapshot_separates_held_memory_and_owner_waits_from_transient_uploads() {
    let (f, _, _, mut frozen, _) = prepare();
    frozen["resource"]["kind"] = json!("memory");
    frozen["resource"]["logicalPath"] = json!("knowledge/release.md");
    for (reason, waiting, reviewable) in [
        (crate::memory_upload_review::CONTEXT_LIMIT, false, true),
        (crate::memory_upload_review::LOCAL_REVIEW, false, true),
        (
            crate::selective_sharing::OWNER_DECISION_PENDING,
            true,
            false,
        ),
    ] {
        f.db.execute(
            "UPDATE outbox SET value=?,error=?",
            rusqlite::params![frozen.to_string(), reason],
        )
        .unwrap();
        let snapshot = crate::commands::snapshot().unwrap();
        let item = &snapshot["outbox"][0];
        assert_eq!(item["waitingForOwner"] == true, waiting);
        assert_eq!(item["reviewable"], reviewable);
        assert_ne!(item["transientFailure"], true);
        assert!(item.get("reviewResource").is_none());
        if waiting {
            assert!(item["error"].is_null());
        } else {
            assert_eq!(item["error"], crate::memory_upload_review::LOCAL_REVIEW);
        }
    }
    // Protected instruction memories never inherit the learned-memory route.
    frozen["resource"]["logicalPath"] = json!("instructions/AGENTS.md");
    f.db.execute("UPDATE outbox SET value=?", [frozen.to_string()])
        .unwrap();
    let snapshot = crate::commands::snapshot().unwrap();
    assert_ne!(snapshot["outbox"][0]["waitingForOwner"], true);
    assert_eq!(
        snapshot["outbox"][0]["error"],
        crate::selective_sharing::OWNER_DECISION_PENDING
    );
}

#[test]
fn snapshot_identifies_temporary_upload_errors_only_for_eligible_sharing() {
    let (f, _, _, _, _) = prepare();
    let transient =
        || crate::commands::snapshot().unwrap()["outbox"][0]["transientFailure"].clone();
    for (error, expected) in [
        ("Blob upload failed; retry retained", true),
        (
            "Sync authentication: Cannot reach the sign-in service",
            true,
        ),
        ("408: Request timed out", true),
        ("429: Rate limited", true),
        ("503: Service unavailable", true),
        ("503: Memory consolidation pending: jev_network", true),
        ("503: Memory consolidation pending: jev_missing_key", false),
        ("401: Sign in required", false),
        ("409: Shared version changed", false),
        ("Local upload: missing blob", false),
    ] {
        f.db.execute("UPDATE outbox SET error=?", [error]).unwrap();
        assert_eq!(transient(), expected, "{error}");
    }
    let id = f.project["id"].as_str().unwrap();
    let mut project = f.project.clone();
    project["sharing"] = json!({"plan":false});
    db::upsert(&f.db, "projects", id, "", &project).unwrap();
    f.db.execute("UPDATE outbox SET error='503: Service unavailable'", [])
        .unwrap();
    assert_eq!(transient(), false);
    project["sharing"]["plan"] = json!(true);
    project["sources"] =
        json!([{"id":"broken","path":f.root.join("missing")},{"id":"healthy","path":f.root}]);
    db::upsert(&f.db, "projects", id, "", &project).unwrap();
    assert_eq!(transient(), false);
    project["sources"][0]["removedAt"] = json!("2026-11-29T00:00:00Z");
    db::upsert(&f.db, "projects", id, "", &project).unwrap();
    assert_eq!(transient(), true);
    f.db.execute(
        "UPDATE outbox SET value=json_set(value,'$.resource.sourceId','broken')",
        [],
    )
    .unwrap();
    assert_eq!(transient(), false);
    f.db.execute(
        "UPDATE outbox SET value=json_set(value,'$.resource.sourceId','healthy')",
        [],
    )
    .unwrap();
    assert_eq!(transient(), true);
    f.db.execute("UPDATE outbox SET error=NULL", []).unwrap();
    assert!(transient().is_null());
}

#[test]
fn upload_review_detects_replaced_legacy_folders_without_a_stored_identity() {
    let (f, input, current, original, _) = prepare();
    let mut legacy = f.project.clone();
    legacy.as_object_mut().unwrap().remove("folderIdentity");
    db::upsert(
        &f.db,
        "projects",
        legacy["id"].as_str().unwrap(),
        "",
        &legacy,
    )
    .unwrap();
    let reviewed = review_input(&f, &input, &current);
    let preserved = f._home.path().join("original-project");
    fs::rename(&f.root, &preserved).unwrap();
    fs::create_dir(&f.root).unwrap();
    assert!(upload_review::retry_with_current(&f.db, &reviewed, &current).is_err());
    assert_eq!(f.outbox(), vec![original]);
    assert_eq!(
        fs::read_to_string(preserved.join(".codex/plans/release.md")).unwrap(),
        "# Newer private local edits\n"
    );
}

#[test]
fn oversized_memory_review_preserves_frozen_bytes_and_rechecks_sharing_before_retry() {
    let (f, mut input, _, mut frozen, path) = prepare();
    frozen["resource"]["kind"] = json!("memory");
    frozen["resource"]["logicalPath"] = json!("knowledge/release.md");
    f.db.execute(
        "UPDATE outbox SET value=?, error=? WHERE id=?",
        rusqlite::params![
            frozen.to_string(),
            crate::memory_upload_review::CONTEXT_LIMIT,
            input["uploadId"].as_str()
        ],
    )
    .unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let preview = rt.block_on(upload_review::preview(&f.db, &input)).unwrap();
    assert_eq!(preview["kind"], "memory");
    assert_eq!(preview["files"]["content.md"], "# Frozen queued plan\n");
    input["previewToken"] = preview["previewToken"].clone();
    let mut paused = f.project.clone();
    paused["sharing"] = json!({"memory":false});
    db::upsert(
        &f.db,
        "projects",
        paused["id"].as_str().unwrap(),
        "",
        &paused,
    )
    .unwrap();
    assert!(upload_review::finish_memory_review(&f.db, &input, false)
        .unwrap_err()
        .contains("Sharing for memory is off"));
    assert_eq!(f.outbox(), vec![frozen.clone()]);
    let result = upload_review::finish_memory_review(&f.db, &input, true).unwrap();
    assert_eq!(result["status"], "kept_local");
    assert_eq!(
        upload_review::finish_memory_review(&f.db, &input, true).unwrap(),
        result
    );
    assert!(rt.block_on(upload_review::retry(&f.db, &input)).is_err());
    assert!(f.outbox().is_empty());
    let draft = db::rows(
        &f.db,
        "SELECT value FROM drafts WHERE id=?",
        &[&result["draftId"].as_str()],
    )
    .unwrap()
    .pop()
    .unwrap();
    assert_eq!(draft["resource"], frozen["resource"]);
    assert_eq!(draft["automaticSharing"], false);
    assert_eq!(draft["conflictReview"], true);
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "# Newer private local edits\n"
    );
}

const CONSUMER_PLAN_NOTE: &str = "This snapshot won’t be sent. Ask the project’s Owner or an Admin to make you a contributor, then open this review again and queue it. Files on this Mac are kept; later local edits are not included.";

#[tokio::test]
async fn a_consumer_reviews_queued_uploads_without_an_offer_to_send_them() {
    let (mut f, input, mut current, mut frozen, _) = prepare();
    f.project["role"] = json!("member");
    f.project["knowledgeRoles"] = json!(true);
    f.project["knowledgeRole"] = json!("consumer");
    db::upsert(
        &f.db,
        "projects",
        f.project["id"].as_str().unwrap(),
        "",
        &f.project,
    )
    .unwrap();
    // The service caps a consumer at read access.
    current["access"] = json!({"mode":"read"});
    let preview = upload_review::preview_with_current(&f.db, &input, &current).unwrap();
    assert_eq!(preview["note"], CONSUMER_PLAN_NOTE);
    assert_eq!(preview["before"]["content.md"], "# Current shared plan\n");
    // Sending still needs publish access.
    let mut reviewed = input.clone();
    reviewed["previewToken"] = preview["previewToken"].clone();
    assert_eq!(
        upload_review::retry_with_current(&f.db, &reviewed, &current).unwrap_err(),
        "You no longer have permission to publish this plan. The queued snapshot was kept."
    );
    assert_eq!(f.outbox(), vec![frozen.clone()]);
    frozen["resource"]["kind"] = json!("memory");
    frozen["resource"]["logicalPath"] = json!("knowledge/release.md");
    f.db.execute(
        "UPDATE outbox SET value=?, error=? WHERE id=?",
        rusqlite::params![
            frozen.to_string(),
            crate::memory_upload_review::CONTEXT_LIMIT,
            input["uploadId"].as_str()
        ],
    )
    .unwrap();
    assert_eq!(
        upload_review::preview(&f.db, &input).await.unwrap()["note"],
        "This service cannot consolidate the queued edit. Keep this snapshot as a private draft to revise it."
    );
}

#[test]
fn a_consumer_cannot_review_a_shared_plan_listed_with_hidden_access() {
    let (mut f, input, mut current, frozen, _) = prepare();
    f.project["role"] = json!("member");
    f.project["knowledgeRoles"] = json!(true);
    f.project["knowledgeRole"] = json!("consumer");
    db::upsert(
        &f.db,
        "projects",
        f.project["id"].as_str().unwrap(),
        "",
        &f.project,
    )
    .unwrap();
    // Today's reset pull leaves out a plan this user can't read, so `preview`
    // refuses it as unavailable before this check. Given a plan listed with
    // hidden access, the review still refuses it.
    current["access"] = json!({"mode":"hidden"});
    assert_eq!(
        upload_review::preview_with_current(&f.db, &input, &current).unwrap_err(),
        "You can no longer read this shared plan. The queued snapshot was kept."
    );
    assert_eq!(f.outbox(), vec![frozen]);
}

#[test]
fn upgraded_memory_retry_retains_original_id_route_and_snapshot() {
    let (f, mut input, _, mut frozen, _) = prepare();
    frozen["resource"]["kind"] = json!("memory");
    frozen["resource"]["logicalPath"] = json!("knowledge/release.md");
    f.db.execute(
        "UPDATE outbox SET value=?, error=? WHERE id=?",
        rusqlite::params![
            frozen.to_string(),
            crate::memory_upload_review::LOCAL_REVIEW,
            input["uploadId"].as_str()
        ],
    )
    .unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let preview = rt.block_on(upload_review::preview(&f.db, &input)).unwrap();
    input["previewToken"] = preview["previewToken"].clone();
    let queued = upload_review::finish_memory_review(&f.db, &input, false).unwrap();
    assert_eq!(queued, json!({"status":"queued","requestId":frozen["id"]}));
    assert_eq!(
        rt.block_on(upload_review::retry(&f.db, &input)).unwrap(),
        queued
    );
    // Governed migration and user-initiated retry must respect the reviewed original route.
    crate::governance::localize_outbox(&f.db, &f.project).unwrap();
    crate::governance::block_legacy_retry(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox(), vec![frozen]);
    assert!(f
        .db
        .query_row("SELECT error IS NULL FROM outbox", [], |r| r
            .get::<_, bool>(0))
        .unwrap());
}
