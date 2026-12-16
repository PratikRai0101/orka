use super::knowledge_role_tests::{governance_catalog, loopback, role_catalog, CATALOG_ROUTE};
use super::*;
use crate::test_http::{read_request, respond, serve};
use crate::{governance, selective_sharing};

fn input(f: &Fixture) -> Value {
    json!({"accountId":db::get(&f.db,"user").unwrap(),"serviceOrigin":"https://selected.example","projectId":f.project["id"]})
}

pub(super) fn prepare(f: &mut Fixture) {
    f.project["sharing"] = json!(crate::projects::Sharing::default());
    db::upsert(
        &f.db,
        "projects",
        f.project["id"].as_str().unwrap(),
        "",
        &f.project,
    )
    .unwrap();
    db::set(
        &f.db,
        "config",
        &json!({"apiUrl":"https://selected.example"}),
    )
    .unwrap();
    super::sharing_tests::seed(f);
}

#[test]
fn selected_discovery_keeps_all_categories_private_and_excludes_envs() {
    let mut f = Fixture::new();
    prepare(&mut f);
    for kind in ["memory", "skill", "plan", "session"] {
        let items = indexer::discover(&f.db, &f.project, kind).unwrap();
        assert!(!items.is_empty(), "{kind}");
        assert!(items.iter().all(|item| item["resource"]["kind"] == kind));
        assert!(f.outbox().is_empty());
        assert!(f.resources().is_empty());
        assert!(db::rows(&f.db, "SELECT value FROM bindings", &[])
            .unwrap()
            .is_empty());
        assert!(db::rows(&f.db, "SELECT value FROM drafts", &[])
            .unwrap()
            .is_empty());
    }
    assert!(indexer::discover(&f.db, &f.project, "env").is_err());
    assert!(!f.root.join(".orka/plans/codex").exists());
    assert_eq!(
        f.project["sharing"],
        json!(crate::projects::Sharing::default())
    );
}

#[tokio::test]
async fn pi_session_discovery_reads_the_saved_branch_and_queues_only_an_explicit_snapshot() {
    let mut f = Fixture::new();
    prepare(&mut f);
    f.db = db::open().unwrap();
    let directory = crate::pi_sessions::directory().unwrap();
    fs::create_dir_all(&directory).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let path = directory.join(format!("{id}.jsonl"));
    let mut original = native::encode(&[
        json!({"type":"session","version":3,"id":id,"cwd":f.root}),
        json!({"type":"message","id":"root","parentId":null,"message":{"role":"user","content":"Explore Pi"}}),
        json!({"type":"message","id":"old","parentId":"root","message":{"role":"assistant","content":"Abandoned answer"}}),
        json!({"type":"message","id":"saved","parentId":"root","message":{"role":"assistant","content":[{"type":"text","text":"Saved answer"},{"type":"thinking","thinking":"Hidden reasoning"}]}}),
    ]);
    original.extend_from_slice(b"{\"type\":\"message\"");
    fs::write(&path, &original).unwrap();
    let mut unrelated = native::complete_records(&original).unwrap();
    unrelated[0]["id"] = json!(uuid::Uuid::new_v4());
    unrelated[0]["cwd"] = json!(f._home.path().join("different-project"));
    fs::write(
        directory.join("unrelated.jsonl"),
        native::encode(&unrelated),
    )
    .unwrap();

    let pi: Vec<_> = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .into_iter()
        .filter(|item| item["resource"]["source"] == "pi")
        .collect();
    assert_eq!(pi.len(), 1);
    let local = &pi[0];
    let resource = &local["resource"];
    let resource_id = resource["resourceId"].as_str().unwrap();
    let page = crate::commands::session_messages(resource_id.into(), None, None, None)
        .await
        .unwrap();
    assert_eq!(
        page["messages"],
        json!([
            {"index":0,"role":"user","text":"Explore Pi"},
            {"index":1,"role":"assistant","text":"Saved answer"}
        ])
    );
    let prompt = crate::session_launcher::handoff_prompt(resource_id).unwrap();
    let prompt = prompt["text"].as_str().unwrap();
    assert!(prompt.contains("Saved answer") && !prompt.contains("Abandoned answer"));
    let read = crate::session_forks::reading_resource(
        &f.db,
        &crate::local_resources::resource(&f.db, resource_id).unwrap(),
    )
    .unwrap();
    let records = read.records().unwrap();
    assert_eq!(records.len(), 4);
    assert_eq!(records[2]["id"], "old");
    assert_eq!(fs::read(&path).unwrap(), original);
    let mut auto = f.project.clone();
    auto["sharing"]["session"] = json!(true);
    indexer::scan(&f.db, &auto).unwrap();
    assert!(f
        .outbox()
        .iter()
        .all(|entry| entry["resource"]["source"] != "pi"));

    let mut request = input(&f);
    request["kind"] = json!("session");
    request["resourceId"] = json!(resource_id);
    let preview = selective_sharing::preview(&f.db, &f.project, &request).unwrap();
    assert!(preview["note"]
        .as_str()
        .unwrap()
        .contains("abandoned branches"));
    assert!(preview["note"].as_str().unwrap().contains("tool records"));
    assert_eq!(
        preview["piScope"],
        json!({"entries":3,"offBranchEntries":1})
    );
    request["previewToken"] = preview["previewToken"].clone();
    assert!(selective_sharing::queue(&f.db, &f.project, &request)
        .unwrap_err()
        .contains("Confirm sharing the complete Pi session"));
    request["acknowledgedPiPreviewToken"] = json!(uuid::Uuid::new_v4());
    assert!(selective_sharing::queue(&f.db, &f.project, &request)
        .unwrap_err()
        .contains("Confirm sharing the complete Pi session"));
    assert!(f
        .outbox()
        .iter()
        .all(|entry| entry["resource"]["source"] != "pi"));
    request["acknowledgedPiPreviewToken"] = preview["previewToken"].clone();
    let receipt = selective_sharing::queue(&f.db, &f.project, &request).unwrap();
    assert_eq!(receipt["status"], "queued");
    assert_eq!(
        selective_sharing::queue(&f.db, &f.project, &request).unwrap(),
        receipt
    );
    let queued = db::rows(
        &f.db,
        "SELECT value FROM outbox WHERE path=?",
        &[&selective_sharing::QUEUE_PATH],
    )
    .unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0]["resource"]["files"], resource["files"]);
    assert_eq!(queued[0]["resource"]["source"], "pi");

    request["compactSession"] = json!(true);
    request["acknowledgedPiPreviewToken"] = Value::Null;
    let compact = selective_sharing::preview(&f.db, &f.project, &request).unwrap();
    assert_eq!(compact["compactSession"], true);
    assert!(compact["piScope"].is_null());
    crate::plugin_mcp::check_output("preview_share", &compact).unwrap();
    request["previewToken"] = compact["previewToken"].clone();
    let compact_receipt = selective_sharing::queue(&f.db, &f.project, &request).unwrap();
    assert_eq!(compact_receipt["status"], "queued");

    let mut incoming = queued[0]["resource"].clone();
    incoming["resourceId"] = json!(uuid::Uuid::new_v4());
    incoming["revision"] = json!(1);
    sync::materialize(&f.db, &auto, &incoming).unwrap();
    let cached = indexer::binding(&f.db, incoming["resourceId"].as_str().unwrap()).unwrap();
    assert_eq!(cached["base"]["files"], incoming["files"]);
    assert_eq!(cached["paths"], json!([]));
    assert_eq!(fs::read(&path).unwrap(), original);
}

#[test]
fn pi_and_codex_sessions_with_the_same_native_id_keep_separate_identity() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let codex = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .into_iter()
        .find(|r| r["resource"]["source"] == "codex")
        .unwrap();
    let id = codex["nativeId"].as_str().unwrap().to_owned();
    db::upsert(
        &f.db,
        "bindings",
        codex["resource"]["resourceId"].as_str().unwrap(),
        f.project["id"].as_str().unwrap(),
        &json!({"base":codex["resource"],"nativeId":id,"paths":[f.root.join("codex.jsonl")]}),
    )
    .unwrap();
    let folder = crate::pi_sessions::directory().unwrap();
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(format!("{id}.jsonl"));
    fs::write(&path, native::encode(&[
        json!({"type":"session","version":3,"id":id,"cwd":f.root}),
        json!({"type":"message","id":"a","parentId":null,"message":{"role":"user","content":"Different Pi chat"}}),
    ])).unwrap();
    assert_eq!(
        crate::history::session_route_prefix(&path, "pi"),
        Some((Some(id.to_owned()), f.root.clone()))
    );
    let entries = indexer::discover(&f.db, &f.project, "session").unwrap();
    let pi = entries
        .iter()
        .find(|r| r["resource"]["source"] == "pi")
        .unwrap();
    let found = entries
        .iter()
        .find(|r| r["resource"]["source"] == "codex")
        .unwrap();
    assert_eq!(
        found["resource"]["resourceId"],
        codex["resource"]["resourceId"]
    );
    assert_ne!(
        pi["resource"]["resourceId"],
        found["resource"]["resourceId"]
    );
    let legacy = json!({"base":{"resourceId":codex["resource"]["resourceId"],"owner":f.project["id"],"projectId":f.project["id"]},"nativeId":id,"paths":[f.root.join("codex.jsonl")]});
    db::upsert(
        &f.db,
        "bindings",
        codex["resource"]["resourceId"].as_str().unwrap(),
        f.project["id"].as_str().unwrap(),
        &legacy,
    )
    .unwrap();
    let entries = indexer::discover(&f.db, &f.project, "session").unwrap();
    let pi = entries
        .iter()
        .find(|r| r["resource"]["source"] == "pi")
        .unwrap();
    let found = entries
        .iter()
        .find(|r| r["resource"]["source"] == "codex")
        .unwrap();
    assert_eq!(
        found["resource"]["resourceId"],
        codex["resource"]["resourceId"]
    );
    assert_ne!(
        pi["resource"]["resourceId"],
        found["resource"]["resourceId"]
    );
}

#[test]
fn selected_discovery_does_not_reconcile_divergent_or_removed_skill_mirrors() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let original = indexer::discover(&f.db, &f.project, "skill")
        .unwrap()
        .remove(0);
    let id = original["resource"]["resourceId"].as_str().unwrap();
    let other = f.root.join(".claude/skills/example");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("SKILL.md"), "Different private skill").unwrap();
    assert!(indexer::discover(&f.db, &f.project, "skill")
        .unwrap()
        .is_empty());
    assert!(db::rows(&f.db, "SELECT value FROM bindings", &[])
        .unwrap()
        .is_empty());
    assert!(db::rows(&f.db, "SELECT value FROM drafts", &[])
        .unwrap()
        .is_empty());
    fs::remove_dir_all(&other).unwrap();
    let binding = json!({"base":original["resource"],"paths":[original["paths"][0],other],"guards":["old","old"],"mirrorReview":true});
    db::upsert(
        &f.db,
        "bindings",
        id,
        f.project["id"].as_str().unwrap(),
        &binding,
    )
    .unwrap();
    let found = indexer::discover(&f.db, &f.project, "skill").unwrap();
    assert_eq!(found[0]["resource"]["files"], original["resource"]["files"]);
    assert_eq!(indexer::binding(&f.db, id).unwrap(), binding);
    assert!(f.outbox().is_empty());
    assert!(f.resources().is_empty());
}

#[test]
fn selected_share_freezes_one_snapshot_deduplicates_and_never_enables_future_turns() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let local = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .remove(0);
    let mut request = input(&f);
    request["kind"] = json!("session");
    request["resourceId"] = local["resource"]["resourceId"].clone();
    let preview = selective_sharing::preview(&f.db, &f.project, &request).unwrap();
    let source = PathBuf::from(local["paths"][0].as_str().unwrap());
    let mut bytes = fs::read(&source).unwrap();
    bytes.extend_from_slice(b"{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"text\":\"Future private turn\"}]}}\n");
    fs::write(&source, &bytes).unwrap();
    request["previewToken"] = preview["previewToken"].clone();
    let receipt = selective_sharing::queue(&f.db, &f.project, &request).unwrap();
    assert_eq!(receipt["status"], "queued");
    assert_eq!(
        selective_sharing::queue(&f.db, &f.project, &request).unwrap(),
        receipt
    );
    assert_eq!(
        db::rows(
            &f.db,
            "SELECT json_object('project',project,'priority',priority,'reason',reason) FROM sync_queue",
            &[]
        )
        .unwrap(),
        [json!({"project":f.project["id"],"priority":2,"reason":"share"})]
    );
    let queued = db::rows(
        &f.db,
        "SELECT json_object('id',id,'project',project,'path',path,'value',json(value)) FROM outbox",
        &[],
    )
    .unwrap()
    .remove(0);
    assert_eq!(
        queued["value"]["resource"]["files"],
        local["resource"]["files"]
    );
    assert_eq!(
        selective_sharing::authorized_origin(&f.db, &queued)
            .unwrap()
            .as_deref(),
        Some("https://selected.example")
    );
    let mut tampered = queued.clone();
    tampered["value"]["resource"]["title"] = json!("Different snapshot");
    assert!(selective_sharing::authorized_origin(&f.db, &tampered)
        .unwrap()
        .is_none());
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox().len(), 1);
    assert_eq!(
        governance::project(&f.db, f.project["id"].as_str().unwrap()).unwrap()["sharing"],
        f.project["sharing"]
    );
    let next = selective_sharing::preview(&f.db, &f.project, &request).unwrap();
    assert_ne!(next["snapshotHash"], preview["snapshotHash"]);
    request["previewToken"] = next["previewToken"].clone();
    assert_ne!(
        selective_sharing::queue(&f.db, &f.project, &request).unwrap()["requestId"],
        receipt["requestId"]
    );
    crate::projects::remove_local(&f.db, f.project["id"].as_str().unwrap()).unwrap();
    assert!(f.outbox().is_empty());
    assert!(db::rows(&f.db, "SELECT value FROM local_resources", &[])
        .unwrap()
        .is_empty());
    assert!(db::rows(
        &f.db,
        "SELECT value FROM meta WHERE key LIKE 'share-preview:%' OR key LIKE 'selected-share:%'",
        &[]
    )
    .unwrap()
    .is_empty());
    assert_eq!(fs::read(source).unwrap(), bytes);
}

#[test]
fn selected_preview_is_bound_to_account_service_project_expiry_and_folder() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let local = indexer::discover(&f.db, &f.project, "skill")
        .unwrap()
        .remove(0);
    let mut request = input(&f);
    request["kind"] = json!("skill");
    request["resourceId"] = local["resource"]["resourceId"].clone();
    let preview = selective_sharing::preview(&f.db, &f.project, &request).unwrap();
    request["previewToken"] = preview["previewToken"].clone();
    for key in ["accountId", "serviceOrigin", "projectId"] {
        let mut wrong = request.clone();
        wrong[key] = json!("another");
        assert!(selective_sharing::queue(&f.db, &f.project, &wrong).is_err());
    }
    let key = format!(
        "share-preview:{}",
        preview["previewToken"].as_str().unwrap()
    );
    let saved = db::get(&f.db, &key).unwrap();
    let mut expired = saved.clone();
    expired["expires"] = json!(0);
    db::set(&f.db, &key, &expired).unwrap();
    assert!(selective_sharing::queue(&f.db, &f.project, &request)
        .unwrap_err()
        .contains("expired"));
    db::set(&f.db, &key, &saved).unwrap();
    let mut moved = f.project.clone();
    moved["folderIdentity"] = json!("different-folder");
    assert!(selective_sharing::queue(&f.db, &moved, &request).is_err());
    assert!(f.outbox().is_empty());
}

#[test]
fn selected_preview_from_discovery_rejects_mismatched_identity() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let local = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .remove(0);
    let mut request = input(&f);
    request["kind"] = json!("session");
    request["resourceId"] = local["resource"]["resourceId"].clone();
    for key in ["kind", "resourceId"] {
        let mut wrong = request.clone();
        wrong[key] = json!("another");
        assert!(selective_sharing::preview_from_local(&f.db, &f.project, &wrong, &local).is_err());
    }
    let mut wrong = local.clone();
    wrong["resource"]["projectId"] = json!(uuid::Uuid::new_v4().to_string());
    assert!(selective_sharing::preview_from_local(&f.db, &f.project, &request, &wrong).is_err());
    assert!(db::rows(
        &f.db,
        "SELECT value FROM meta WHERE key LIKE 'share-preview:%'",
        &[]
    )
    .unwrap()
    .is_empty());
    assert!(f.outbox().is_empty());
    assert!(f.resources().is_empty());
}

#[test]
fn selected_requests_survive_governance_localization_and_respect_account_changes() {
    let mut f = Fixture::new();
    prepare(&mut f);
    f.project["governed"] = json!(true);
    let local = indexer::discover(&f.db, &f.project, "memory")
        .unwrap()
        .remove(0);
    let mut request = input(&f);
    request["kind"] = json!("memory");
    request["resourceId"] = local["resource"]["resourceId"].clone();
    request["previewToken"] =
        selective_sharing::preview(&f.db, &f.project, &request).unwrap()["previewToken"].clone();
    selective_sharing::queue(&f.db, &f.project, &request).unwrap();
    governance::localize_outbox(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox().len(), 1);
    let queued = db::rows(
        &f.db,
        "SELECT json_object('id',id,'project',project,'path',path,'value',json(value)) FROM outbox",
        &[],
    )
    .unwrap()
    .remove(0);
    let config = db::get(&f.db, "config").unwrap();
    db::set(
        &f.db,
        "config",
        &json!({"apiUrl":"https://another.example"}),
    )
    .unwrap();
    assert!(selective_sharing::authorized_origin(&f.db, &queued)
        .unwrap()
        .is_none());
    db::set(&f.db, "config", &config).unwrap();
    db::set(&f.db, "user", &json!(uuid::Uuid::new_v4().to_string())).unwrap();
    assert!(selective_sharing::authorized_origin(&f.db, &queued)
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn selected_tools_check_local_account_before_discovering_private_items() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let mut request = input(&f);
    request["kind"] = json!("session");
    request["accountId"] = json!(uuid::Uuid::new_v4().to_string());
    assert!(selective_sharing::command("list_local_resources", &request)
        .await
        .unwrap_err()
        .contains("same Thencee account"));
    request = input(&f);
    request["kind"] = json!("session");
    request["serviceOrigin"] = json!("https://another.example");
    assert!(selective_sharing::command("list_local_resources", &request)
        .await
        .unwrap_err()
        .contains("same Thencee service"));
    assert!(db::rows(&f.db, "SELECT value FROM local_resources", &[])
        .unwrap()
        .is_empty());
}

/// A session share by a consumer, against a loopback service. Its preview was
/// made while this user still contributed.
async fn consumer_share(f: &mut Fixture) -> (Value, tokio::net::TcpListener) {
    prepare(f);
    let listener = loopback(f).await;
    // Signing in moves the cache to this account's database.
    f.db = db::open().unwrap();
    let save = |f: &Fixture| {
        db::upsert(
            &f.db,
            "projects",
            f.project["id"].as_str().unwrap(),
            "",
            &f.project,
        )
        .unwrap()
    };
    save(f);
    let local = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .remove(0);
    let mut request = input(f);
    request["serviceOrigin"] = db::get(&f.db, "config").unwrap()["apiUrl"].clone();
    request["kind"] = json!("session");
    request["resourceId"] = local["resource"]["resourceId"].clone();
    let preview = selective_sharing::preview(&f.db, &f.project, &request).unwrap();
    request["previewToken"] = preview["previewToken"].clone();
    f.project["role"] = json!("member");
    f.project["knowledgeRoles"] = json!(true);
    f.project["knowledgeRole"] = json!("consumer");
    save(f);
    (request, listener)
}

#[tokio::test]
async fn a_consumer_is_refused_before_a_selected_share_is_previewed_or_queued() {
    let mut f = Fixture::new();
    let (request, listener) = consumer_share(&mut f).await;
    let consumer = role_catalog(&f, "member", "consumer");
    // Each refusal reads the role again, and the service still says consumer.
    let server = tokio::spawn(serve(
        listener,
        vec![
            (CATALOG_ROUTE, Value::Null, 200, consumer.clone()),
            (CATALOG_ROUTE, Value::Null, 200, consumer),
            (
                CATALOG_ROUTE,
                Value::Null,
                200,
                role_catalog(&f, "admin", "consumer"),
            ),
        ],
    ));
    for action in ["preview_share", "share_selected"] {
        assert_eq!(
            selective_sharing::command(action, &request)
                .await
                .unwrap_err(),
            "You’re a consumer in this project. You can read and post in the Inbox, but not publish. Ask the project’s Owner or an Admin to make you a contributor."
        );
    }
    // Only the Owner changes an Admin's knowledge role.
    assert_eq!(
        selective_sharing::command("share_selected", &request)
            .await
            .unwrap_err(),
        "You’re a consumer in this project. You can read and post in the Inbox, but not publish. Ask the project’s Owner to make you a contributor."
    );
    tokio::time::timeout(std::time::Duration::from_secs(10), server)
        .await
        .expect("The service is still waiting for a request")
        .unwrap();
    assert!(f.outbox().is_empty());
}

#[tokio::test]
async fn a_consumers_share_waits_for_other_projects_syncs() {
    let mut f = Fixture::new();
    let (request, listener) = consumer_share(&mut f).await;
    let server = tokio::spawn(serve(
        listener,
        vec![(
            CATALOG_ROUTE,
            Value::Null,
            200,
            role_catalog(&f, "member", "consumer"),
        )],
    ));
    // The role check can rewrite every project, so it waits for the whole
    // workspace rather than for this project alone.
    let other = uuid::Uuid::new_v4().to_string();
    let sync = crate::projects::try_lock_scope(Some(&other))
        .unwrap()
        .unwrap();
    let share = std::thread::spawn(move || {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(selective_sharing::command("share_selected", &request))
    });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!share.is_finished());
    drop(sync);
    let refused = tokio::task::spawn_blocking(move || share.join().unwrap())
        .await
        .unwrap();
    assert_eq!(refused.unwrap_err(), CONSUMER_REFUSAL);
    tokio::time::timeout(std::time::Duration::from_secs(10), server)
        .await
        .expect("The service is still waiting for a request")
        .unwrap();
    assert!(f.outbox().is_empty());
}

#[tokio::test]
async fn a_share_waits_for_the_whole_workspace_once_its_projects_sync_makes_the_user_a_consumer() {
    let mut f = Fixture::new();
    let (request, listener) = consumer_share(&mut f).await;
    let id = f.project["id"].as_str().unwrap().to_owned();
    let save = |f: &Fixture| db::upsert(&f.db, "projects", &id, "", &f.project).unwrap();
    f.project["knowledgeRole"] = json!("contributor");
    save(&f);
    let server = tokio::spawn(serve(
        listener,
        vec![(
            CATALOG_ROUTE,
            Value::Null,
            200,
            role_catalog(&f, "member", "consumer"),
        )],
    ));
    let other_sync = crate::projects::try_lock_scope(Some(&uuid::Uuid::new_v4().to_string()))
        .unwrap()
        .unwrap();
    let project_sync = crate::projects::try_lock_scope(Some(&id)).unwrap().unwrap();
    // A contributor's share waits only for its project.
    let share = std::thread::spawn(move || {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(selective_sharing::command("share_selected", &request))
    });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!share.is_finished());
    // The project's sync finds the user is now a consumer. The role check can
    // rewrite every project, so the share now waits for the other sync too.
    f.project["knowledgeRole"] = json!("consumer");
    save(&f);
    drop(project_sync);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!share.is_finished());
    drop(other_sync);
    let refused = tokio::task::spawn_blocking(move || share.join().unwrap())
        .await
        .unwrap();
    assert_eq!(refused.unwrap_err(), CONSUMER_REFUSAL);
    tokio::time::timeout(std::time::Duration::from_secs(10), server)
        .await
        .expect("The service is still waiting for a request")
        .unwrap();
    assert!(f.outbox().is_empty());
}

#[tokio::test]
async fn a_consumer_made_a_contributor_since_the_last_sync_can_share() {
    let mut f = Fixture::new();
    let (request, listener) = consumer_share(&mut f).await;
    let server = tokio::spawn(serve(
        listener,
        vec![
            (
                CATALOG_ROUTE,
                Value::Null,
                200,
                role_catalog(&f, "member", "contributor"),
            ),
            ("GET /v2/projects/capabilities", Value::Null, 200, json!({})),
        ],
    ));
    let preview = selective_sharing::command("preview_share", &request)
        .await
        .unwrap();
    assert!(preview["previewToken"].is_string());
    tokio::time::timeout(std::time::Duration::from_secs(10), server)
        .await
        .expect("The service is still waiting for a request")
        .unwrap();
    assert_eq!(
        governance::project(&f.db, f.project["id"].as_str().unwrap()).unwrap()["knowledgeRole"],
        "contributor"
    );
}

#[tokio::test]
async fn a_consumer_made_a_contributor_since_the_last_sync_previews_with_the_new_permissions() {
    let mut f = Fixture::new();
    let (request, listener) = consumer_share(&mut f).await;
    let id = f.project["id"].as_str().unwrap().to_owned();
    f.project["governed"] = json!(true);
    db::upsert(&f.db, "projects", &id, "", &f.project).unwrap();
    // What the last sync saw while this user was a consumer.
    db::set(
        &f.db,
        &format!("governance:{id}"),
        &governance_catalog("consumer"),
    )
    .unwrap();
    db::set(&f.db, &format!("policyRevision:{id}"), &json!(4)).unwrap();
    let server = tokio::spawn(serve(
        listener,
        vec![
            (
                CATALOG_ROUTE,
                Value::Null,
                200,
                role_catalog(&f, "member", "contributor"),
            ),
            (
                "POST /v2/governance/action",
                json!({"action":"catalog","input":{"projectId":id}}),
                200,
                governance_catalog("contributor"),
            ),
            ("GET /v2/projects/capabilities", Value::Null, 200, json!({})),
            ("GET /v2/projects/capabilities", Value::Null, 200, json!({})),
        ],
    ));
    // A new item follows the catalog the service gives a contributor.
    let preview = selective_sharing::command("preview_share", &request)
        .await
        .unwrap();
    assert_eq!(preview["publicationMode"], "publish");
    // A shared item's access came from the last sync, so it's unknown until
    // the next sync reads every item's access again.
    db::upsert(
        &f.db,
        "resources",
        request["resourceId"].as_str().unwrap(),
        &id,
        &json!({"resourceId":request["resourceId"],"projectId":id,"kind":"session","revision":2,"access":{"mode":"read"}}),
    )
    .unwrap();
    let preview = selective_sharing::command("preview_share", &request)
        .await
        .unwrap();
    assert_eq!(preview["baseRevision"], 2);
    assert_eq!(preview["publicationMode"], Value::Null);
    assert_eq!(
        db::get(&f.db, &format!("policyRevision:{id}")).unwrap(),
        json!(-1)
    );
    tokio::time::timeout(std::time::Duration::from_secs(10), server)
        .await
        .expect("The service is still waiting for a request")
        .unwrap();
}

#[tokio::test]
async fn offline_a_consumer_is_refused_and_told_to_sync_after_a_role_change() {
    let mut f = Fixture::new();
    let (request, listener) = consumer_share(&mut f).await;
    drop(listener);
    for action in ["preview_share", "share_selected"] {
        assert_eq!(
            selective_sharing::command(action, &request)
                .await
                .unwrap_err(),
            format!("{CONSUMER_REFUSAL} If your role just changed, sync and try again.")
        );
    }
    assert!(f.outbox().is_empty());
}

const CONSUMER_REFUSAL: &str = "You’re a consumer in this project. You can read and post in the Inbox, but not publish. Ask the project’s Owner or an Admin to make you a contributor.";

#[tokio::test]
async fn a_consumer_is_told_what_stopped_the_role_check() {
    let mut f = Fixture::new();
    let (request, listener) = consumer_share(&mut f).await;
    let server = tokio::spawn(serve(
        listener,
        vec![
            (
                CATALOG_ROUTE,
                Value::Null,
                401,
                json!({"error":"Session expired"}),
            ),
            (
                CATALOG_ROUTE,
                Value::Null,
                403,
                json!({"error":"Project access denied"}),
            ),
            (
                CATALOG_ROUTE,
                Value::Null,
                503,
                json!({"error":"Service unavailable"}),
            ),
        ],
    ));
    for hint in [
        "If your role just changed, sign in again, then try again.",
        "Thencee couldn’t check for a role change: 403: Project access denied",
        "If your role just changed, sync and try again.",
    ] {
        assert_eq!(
            selective_sharing::command("share_selected", &request)
                .await
                .unwrap_err(),
            format!("{CONSUMER_REFUSAL} {hint}")
        );
    }
    tokio::time::timeout(std::time::Duration::from_secs(10), server)
        .await
        .expect("The service is still waiting for a request")
        .unwrap();
    assert!(f.outbox().is_empty());
}

#[tokio::test]
async fn a_consumers_role_check_waits_at_most_ten_seconds_for_the_service() {
    let mut f = Fixture::new();
    // The service takes the request and never answers. It holds the workspace
    // lock, so the check gives up well before the 30 second request timeout.
    let (request, _listener) = consumer_share(&mut f).await;
    let started = std::time::Instant::now();
    assert_eq!(
        selective_sharing::command("share_selected", &request)
            .await
            .unwrap_err(),
        format!("{CONSUMER_REFUSAL} If your role just changed, sync and try again.")
    );
    let waited = started.elapsed().as_secs();
    assert!((10..15).contains(&waited), "waited {waited} seconds");
}

#[tokio::test]
async fn a_role_check_that_finds_a_new_role_waits_at_most_ten_seconds_in_all() {
    let mut f = Fixture::new();
    let (_, listener) = consumer_share(&mut f).await;
    let id = f.project["id"].as_str().unwrap().to_owned();
    f.project["governed"] = json!(true);
    db::upsert(&f.db, "projects", &id, "", &f.project).unwrap();
    db::set(
        &f.db,
        &format!("governance:{id}"),
        &governance_catalog("consumer"),
    )
    .unwrap();
    let contributor = role_catalog(&f, "member", "contributor");
    // The project list comes after seven seconds and the permissions catalog
    // never does. Both waits hold the workspace lock, so they share 10 seconds.
    let service = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = tokio::io::BufReader::new(socket);
        assert_eq!(read_request(&mut socket).await.0, CATALOG_ROUTE);
        tokio::time::sleep(std::time::Duration::from_secs(7)).await;
        respond(socket, 200, &contributor).await;
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = tokio::io::BufReader::new(socket);
        assert_eq!(
            read_request(&mut socket).await.0,
            "POST /v2/governance/action"
        );
        std::future::pending::<()>().await;
    });
    let owner = db::get(&f.db, "user").unwrap();
    let started = std::time::Instant::now();
    let project =
        crate::projects::refuse_consumer(&f.db, owner.as_str().unwrap(), f.project.clone())
            .await
            .unwrap();
    let waited = started.elapsed().as_secs();
    service.abort();
    assert!((10..14).contains(&waited), "waited {waited} seconds");
    assert_eq!(project["knowledgeRole"], "contributor");
    // Without the catalog, what this user may publish is unknown until sync.
    assert_eq!(
        db::get(&f.db, &format!("governance:{id}")).unwrap(),
        Value::Null
    );
    assert_eq!(
        db::get(&f.db, &format!("policyRevision:{id}")).unwrap(),
        json!(-1)
    );
}

#[tokio::test]
async fn a_consumer_the_service_still_refuses_is_told_so_while_this_mac_is_busy() {
    let mut f = Fixture::new();
    let (_, listener) = consumer_share(&mut f).await;
    let server = tokio::spawn(serve(
        listener,
        vec![(
            CATALOG_ROUTE,
            Value::Null,
            200,
            role_catalog(&f, "member", "consumer"),
        )],
    ));
    // Another connection is writing, so this Mac can't save the project list.
    let busy = db::open().unwrap();
    busy.execute_batch("BEGIN IMMEDIATE").unwrap();
    let owner = db::get(&f.db, "user").unwrap();
    assert_eq!(
        crate::projects::refuse_consumer(&f.db, owner.as_str().unwrap(), f.project.clone())
            .await
            .unwrap_err(),
        CONSUMER_REFUSAL
    );
    busy.execute_batch("ROLLBACK").unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), server)
        .await
        .expect("The service is still waiting for a request")
        .unwrap();
}

#[test]
fn a_review_only_share_keeps_its_destination_across_retries() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let mut input = input(&f);
    input["kind"] = json!("session");
    let local = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .remove(0);
    input["resourceId"] = local["resource"]["resourceId"].clone();
    let preview = selective_sharing::preview(&f.db, &f.project, &input).unwrap();
    input["previewToken"] = preview["previewToken"].clone();
    input["requireApproval"] = json!(true);
    let receipt = selective_sharing::queue(&f.db, &f.project, &input).unwrap();
    let id = receipt["requestId"].as_str().unwrap();
    let queued = db::rows(&f.db,
        "SELECT json_object('id',id,'project',project,'path',path,'value',json(value)) FROM outbox WHERE id=?",
        &[&id]).unwrap().remove(0);
    assert!(selective_sharing::authorized_origin(&f.db, &queued)
        .unwrap()
        .is_some());
    assert_ne!(
        receipt["payloadHash"],
        db::digest(queued["value"].to_string().as_bytes())
    );
    input.as_object_mut().unwrap().remove("requireApproval");
    assert_eq!(
        selective_sharing::queue(&f.db, &f.project, &input).unwrap(),
        receipt
    );
    f.db.execute("DELETE FROM outbox WHERE id=?", [id]).unwrap();
    assert_eq!(
        selective_sharing::queue(&f.db, &f.project, &input).unwrap(),
        receipt
    );
}

#[test]
fn a_suggest_only_preview_keeps_approval_after_promotion_without_a_client_hint() {
    let mut f = Fixture::new();
    prepare(&mut f);
    f.project["governed"] = json!(true);
    let mut request = input(&f);
    let catalog = format!("governance:{}", f.project["id"].as_str().unwrap());
    db::set(
        &f.db,
        &catalog,
        &json!({"access":{"session":{"create":"suggest"}}}),
    )
    .unwrap();
    let local = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .remove(0);
    request["kind"] = json!("session");
    request["resourceId"] = local["resource"]["resourceId"].clone();
    let preview = selective_sharing::preview(&f.db, &f.project, &request).unwrap();
    assert_eq!(preview["publicationMode"], "suggest");
    db::set(
        &f.db,
        &catalog,
        &json!({"access":{"session":{"create":"publish"}}}),
    )
    .unwrap();
    request["previewToken"] = preview["previewToken"].clone();
    let receipt = selective_sharing::queue(&f.db, &f.project, &request).unwrap();
    assert_eq!(receipt["requireApproval"], true);
}

#[test]
fn upgrade_routes_only_intact_legacy_shares_and_keeps_the_frozen_change() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let mut request = input(&f);
    request["kind"] = json!("session");
    let local = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .remove(0);
    request["resourceId"] = local["resource"]["resourceId"].clone();
    request["previewToken"] =
        selective_sharing::preview(&f.db, &f.project, &request).unwrap()["previewToken"].clone();
    let direct = selective_sharing::queue(&f.db, &f.project, &request).unwrap();
    assert_eq!(direct["requireApproval"], false);
    let key = format!("selected-share:{}", direct["requestId"].as_str().unwrap());
    let queued = db::rows(
        &f.db,
        "SELECT json_object('id',id,'project',project,'path',path,'value',json(value)) FROM outbox",
        &[],
    )
    .unwrap()
    .remove(0);
    let mut legacy = direct.clone();
    legacy.as_object_mut().unwrap().remove("requireApproval");

    for (governed, review) in [
        (json!(false), false),
        (json!(true), true),
        (Value::Null, true),
    ] {
        f.project["governed"] = governed;
        db::upsert(
            &f.db,
            "projects",
            f.project["id"].as_str().unwrap(),
            "",
            &f.project,
        )
        .unwrap();
        db::set(&f.db, &key, &legacy).unwrap();
        assert_eq!(
            selective_sharing::authorized_origin(&f.db, &queued).unwrap(),
            None
        );
        let upgraded = db::open().unwrap();
        let receipt = db::get(&upgraded, &key).unwrap();
        assert_eq!(receipt["requireApproval"], review);
        if review {
            assert_eq!(receipt["legacyReview"], "inferred");
            let old_approval_digest = db::digest(
                json!(["submit-for-approval", queued["value"]])
                    .to_string()
                    .as_bytes(),
            );
            assert_ne!(receipt["payloadHash"], old_approval_digest);
        }
        assert_eq!(receipt["requestId"], legacy["requestId"]);
        assert_eq!(receipt["payloadHash"] == direct["payloadHash"], !review);
        assert_eq!(
            selective_sharing::authorized_origin(&upgraded, &queued)
                .unwrap()
                .as_deref(),
            Some("https://selected.example")
        );
        assert_eq!(f.outbox(), vec![queued["value"].clone()]);
        assert_eq!(db::get(&db::open().unwrap(), &key).unwrap(), receipt);
    }

    let mut damaged = legacy.clone();
    damaged["payloadHash"] = json!("invalid digest");
    db::set(&f.db, &key, &damaged).unwrap();
    let upgraded = db::open().unwrap();
    assert_eq!(db::get(&upgraded, &key).unwrap(), damaged);
    assert_eq!(
        selective_sharing::authorized_origin(&upgraded, &queued).unwrap(),
        None
    );

    db::set(&f.db, &key, &legacy).unwrap();
    f.db.execute("DELETE FROM outbox", []).unwrap();
    assert_eq!(db::get(&db::open().unwrap(), &key).unwrap(), legacy);
    request["previewToken"] =
        selective_sharing::preview(&f.db, &f.project, &request).unwrap()["previewToken"].clone();
    let restored = selective_sharing::queue(&f.db, &f.project, &request).unwrap();
    assert_eq!(restored["requireApproval"], true);
    assert_eq!(restored["requestId"], legacy["requestId"]);
    assert_eq!(f.outbox(), vec![queued["value"].clone()]);

    sync::record_upload_failure(&f.db, &queued, selective_sharing::LEGACY_UNGOVERNED).unwrap();
    f.project["governed"] = json!(false);
    assert!(selective_sharing::queue(&f.db, &f.project, &request).is_err());
    request["previewToken"] =
        selective_sharing::preview(&f.db, &f.project, &request).unwrap()["previewToken"].clone();
    let confirmed = selective_sharing::queue(&f.db, &f.project, &request).unwrap();
    assert_eq!(confirmed["requireApproval"], false);
    assert_eq!(confirmed["payloadHash"], direct["payloadHash"]);

    db::set(&f.db, &key, &restored).unwrap();
    sync::record_upload_failure(&f.db, &queued, "403: Temporarily denied").unwrap();
    request["previewToken"] =
        selective_sharing::preview(&f.db, &f.project, &request).unwrap()["previewToken"].clone();
    request["requireApproval"] = json!(true);
    let strict = selective_sharing::queue(&f.db, &f.project, &request).unwrap();
    assert_eq!(strict["legacyReview"], "confirmed");
    assert_ne!(strict["payloadHash"], restored["payloadHash"]);
    sync::record_upload_failure(&f.db, &queued, selective_sharing::LEGACY_UNGOVERNED).unwrap();
    request["previewToken"] =
        selective_sharing::preview(&f.db, &f.project, &request).unwrap()["previewToken"].clone();
    request["requireApproval"] = json!(false);
    let retry = selective_sharing::queue(&f.db, &f.project, &request).unwrap();
    assert_eq!(retry["requireApproval"], true);
    assert_eq!(retry["legacyReview"], "confirmed");
}

#[test]
fn selected_conflict_receipt_preserves_current_and_candidate_snapshots() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let local = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .remove(0);
    let mut request = input(&f);
    request["kind"] = json!("session");
    request["resourceId"] = local["resource"]["resourceId"].clone();
    request["previewToken"] =
        selective_sharing::preview(&f.db, &f.project, &request).unwrap()["previewToken"].clone();
    selective_sharing::queue(&f.db, &f.project, &request).unwrap();
    let queued = db::rows(
        &f.db,
        "SELECT json_object('id',id,'project',project,'path',path,'value',json(value)) FROM outbox",
        &[],
    )
    .unwrap()
    .remove(0);
    let selected = queued["value"]["resource"].clone();
    let mut current = selected.clone();
    current["projectId"] = f.project["id"].clone();
    current["revision"] = json!(2);
    current["files"] =
        json!([{"path":"session.jsonl","hash":"0".repeat(64),"size":0,"executable":false}]);
    let result = json!({"status":"conflict","receipt":{"conflict":true,"event":{"resource":current,"conflicts":[{"id":queued["id"],"resourceId":selected["resourceId"],"candidate":selected,"revision":2}]}}});
    selective_sharing::complete(&f.db, &queued, &result).unwrap();
    assert_eq!(f.resources()[0]["files"], current["files"]);
    assert_eq!(
        db::rows(&f.db, "SELECT value FROM conflicts", &[]).unwrap()[0]["candidate"]["files"],
        selected["files"]
    );
    assert_eq!(
        db::get(
            &f.db,
            &format!("selected-share:{}", queued["id"].as_str().unwrap())
        )
        .unwrap()["status"],
        "conflict"
    );
}

#[test]
fn selected_memory_decision_retries_frozen_bytes_and_settles_after_restart() {
    for (decision, reported, expected) in [
        ("approved", "published", "published"),
        ("rejected", "rejected", "rejected"),
        ("rejected", "published", "rejected"),
    ] {
        let mut f = Fixture::new();
        prepare(&mut f);
        let local = indexer::discover(&f.db, &f.project, "memory")
            .unwrap()
            .remove(0);
        let mut input = input(&f);
        input["kind"] = json!("memory");
        input["resourceId"] = local["resource"]["resourceId"].clone();
        input["previewToken"] =
            selective_sharing::preview(&f.db, &f.project, &input).unwrap()["previewToken"].clone();
        let id = selective_sharing::queue(&f.db, &f.project, &input).unwrap()["requestId"].clone();
        let queued = db::rows(&f.db,"SELECT json_object('id',id,'project',project,'path',path,'value',json(value)) FROM outbox",&[]).unwrap().remove(0);
        let pending = json!({"status":"approval_required","request":{"id":id,"status":"pending","decisionKind":"memory_conflict","projectId":f.project["id"],"resourceId":queued["value"]["resource"]["resourceId"]}});
        assert!(selective_sharing::complete(&f.db, &queued, &pending).unwrap());
        let location = f.db.path().unwrap().to_string();
        f.db = rusqlite::Connection::open(location).unwrap();
        assert_eq!(
            selective_sharing::queue(&f.db, &f.project, &input).unwrap()["status"],
            "approval_required"
        );
        assert_eq!(
            selective_sharing::authorized_origin(&f.db, &queued)
                .unwrap()
                .as_deref(),
            Some("https://selected.example")
        );
        assert_eq!(f.outbox(), [queued["value"].clone()]);
        let mut current = queued["value"]["resource"].clone();
        current["projectId"] = f.project["id"].clone();
        current["revision"] = json!(3);
        let result = json!({"status":reported,"receipt":{"memoryDecision":{"requestId":id,"status":decision},"event":{"resource":current,"conflicts":[]}}});
        let mut invalid = result.clone();
        invalid["receipt"]["memoryDecision"]["requestId"] = json!("not-the-sent-request");
        assert!(selective_sharing::complete(&f.db, &queued, &invalid).is_err());
        assert_eq!(f.outbox(), [queued["value"].clone()]);
        // Losing the acknowledgement before commit leaves the original request available.
        {
            let tx = f.db.transaction().unwrap();
            assert!(!selective_sharing::complete(&tx, &queued, &result).unwrap());
            tx.rollback().unwrap();
        }
        assert_eq!(f.outbox(), [queued["value"].clone()]);
        assert!(!selective_sharing::complete(&f.db, &queued, &result).unwrap());
        assert!(f.outbox().is_empty());
        assert_eq!(
            selective_sharing::queue(&f.db, &f.project, &input).unwrap()["status"],
            expected
        );
        assert_eq!(f.resources()[0], current);
    }
}

#[test]
fn selected_publication_continues_from_its_revision_when_automation_is_later_enabled() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let local = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .remove(0);
    let mut request = input(&f);
    request["kind"] = json!("session");
    request["resourceId"] = local["resource"]["resourceId"].clone();
    request["previewToken"] =
        selective_sharing::preview(&f.db, &f.project, &request).unwrap()["previewToken"].clone();
    let receipt = selective_sharing::queue(&f.db, &f.project, &request).unwrap();
    f.db.execute("DELETE FROM outbox", []).unwrap();
    assert_eq!(
        selective_sharing::queue(&f.db, &f.project, &request).unwrap(),
        receipt
    );
    let queued = db::rows(
        &f.db,
        "SELECT json_object('id',id,'project',project,'path',path,'value',json(value)) FROM outbox",
        &[],
    )
    .unwrap()
    .remove(0);
    let mut resource = queued["value"]["resource"].clone();
    resource["projectId"] = f.project["id"].clone();
    resource["revision"] = json!(1);
    resource["owner"] = db::get(&f.db, "user").unwrap();
    selective_sharing::complete(
        &f.db,
        &queued,
        &json!({"status":"published","receipt":{"event":{"resource":resource,"conflicts":[]}}}),
    )
    .unwrap();
    f.db.execute("DELETE FROM outbox", []).unwrap();
    let source = PathBuf::from(local["paths"][0].as_str().unwrap());
    let mut bytes = fs::read(&source).unwrap();
    bytes.extend_from_slice(b"{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"text\":\"New turn\"}]}}\n");
    fs::write(&source, &bytes).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
    f.project["sharing"]["session"] = json!(true);
    db::upsert(
        &f.db,
        "projects",
        f.project["id"].as_str().unwrap(),
        "",
        &f.project,
    )
    .unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let change = f
        .outbox()
        .into_iter()
        .find(|change| change["resource"]["resourceId"] == resource["resourceId"])
        .unwrap();
    assert_eq!(change["baseRevision"], 1);
    assert_ne!(change["resource"]["files"], resource["files"]);
    assert_eq!(fs::read(source).unwrap(), bytes);
}

#[test]
fn discovers_pi_session_when_its_cwd_is_a_symlink_to_the_project() {
    let mut f = Fixture::new();
    prepare(&mut f);
    f.db = db::open().unwrap();
    let link = f._home.path().join("linked-project");
    std::os::unix::fs::symlink(&f.root, &link).unwrap();
    let directory = crate::pi_sessions::directory().unwrap();
    fs::create_dir_all(&directory).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    fs::write(
        directory.join(format!("{id}.jsonl")),
        native::encode(&[
            json!({"type":"session","version":3,"id":id,"cwd":link}),
            json!({"type":"message","id":"a","parentId":null,"message":{"role":"user","content":"Symlinked project"}}),
        ]),
    )
    .unwrap();
    let pi: Vec<_> = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .into_iter()
        .filter(|item| item["resource"]["source"] == "pi")
        .collect();
    assert_eq!(pi.len(), 1);
    assert_eq!(pi[0]["nativeId"], id);
}

#[test]
fn queued_shares_name_a_service_update_only_when_one_is_needed() {
    for error in [
        "Update the Orka service to support one-off sharing. The selected snapshot is queued on this Mac.",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain(
        crate::agent_sessions::SOURCES
            .iter()
            .filter_map(|source| crate::agent_sessions::service_upgrade(source)),
    ) {
        let receipt = selective_sharing::queued_receipt("request", &error);
        assert_eq!(receipt["status"], "queued");
        assert_eq!(receipt["reason"], "unsupported");
    }
    for error in [
        "403: Permission denied",
        "409: Stale resource",
        "422: Invalid item",
    ] {
        assert_eq!(
            selective_sharing::queued_receipt("request", error)["reason"],
            "rejected"
        );
    }
    assert_eq!(
        selective_sharing::queued_receipt("request", "403: project_archived: Restore the project")
            ["reason"],
        "project_inactive"
    );
    for transient in [
        "401: Sign in required",
        "408: Timeout",
        "429: Busy",
        "503: Service unavailable",
    ] {
        assert!(selective_sharing::queued_receipt("request", transient)
            .get("reason")
            .is_none());
    }
    let offline =
        selective_sharing::queued_receipt("request", "Cloud unavailable; local work stays queued");
    assert_eq!(offline["status"], "queued");
    assert!(offline.get("reason").is_none());
}

#[test]
fn refused_selected_snapshot_keeps_its_frozen_bytes_and_requires_a_new_preview() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let resource = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .remove(0);
    let mut request = input(&f);
    request["kind"] = json!("session");
    request["resourceId"] = resource["resource"]["resourceId"].clone();
    let preview = selective_sharing::preview(&f.db, &f.project, &request).unwrap();
    request["previewToken"] = preview["previewToken"].clone();
    let first = selective_sharing::queue(&f.db, &f.project, &request).unwrap();
    let id = first["requestId"].as_str().unwrap();
    request["requireApproval"] = json!(true);
    assert!(selective_sharing::queue(&f.db, &f.project, &request)
        .unwrap_err()
        .contains("already queued"));
    let row = json!({"id":id, "path":selective_sharing::QUEUE_PATH});
    let error = "409: Resource path already exists; edit the accepted resource";
    assert!(!sync::record_upload_failure(&f.db, &row, error).unwrap());
    assert_eq!(f.outbox()[0]["resource"]["files"], preview["files"]);
    let saved: String =
        f.db.query_row("SELECT error FROM outbox WHERE id=?", [id], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(saved, error);
    assert!(selective_sharing::queue(&f.db, &f.project, &request)
        .unwrap_err()
        .contains("fresh share preview"));
    let next = selective_sharing::preview(&f.db, &f.project, &request).unwrap();
    assert_ne!(next["previewToken"], preview["previewToken"]);
    request["previewToken"] = next["previewToken"].clone();
    let reviewed = selective_sharing::queue(&f.db, &f.project, &request).unwrap();
    assert_eq!(reviewed["requestId"], id);
    assert_eq!(reviewed["requireApproval"], true);
    assert_ne!(reviewed["payloadHash"], first["payloadHash"]);
    assert_eq!(f.outbox().len(), 1);
}

#[test]
fn new_snapshots_use_creation_access_and_distinguish_an_unknown_rule() {
    let mut f = Fixture::new();
    prepare(&mut f);
    f.project["governed"] = json!(true);
    f.project["role"] = json!("member");
    let mut request = input(&f);
    let local = indexer::discover(&f.db, &f.project, "skill")
        .unwrap()
        .remove(0);
    request["kind"] = json!("skill");
    request["resourceId"] = local["resource"]["resourceId"].clone();
    let preview = || selective_sharing::preview(&f.db, &f.project, &request).unwrap();
    assert_eq!(preview()["publicationMode"], Value::Null);
    db::set(
        &f.db,
        &format!("governance:{}", f.project["id"].as_str().unwrap()),
        &json!({"access":{"skill":{"mode":"hidden","create":"publish"}}}),
    )
    .unwrap();
    let snapshot = preview();
    assert_eq!(snapshot["baseRevision"], 0);
    assert_eq!(snapshot["publicationMode"], "publish");
}

fn preview_memory(f: &Fixture, contents: &str, mut request: Value) -> Value {
    let dir = indexer::claude_memory(&f.root).unwrap();
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("MEMORY.md"), contents).unwrap();
    let local = indexer::discover(&f.db, &f.project, "memory")
        .unwrap()
        .into_iter()
        .find(|item| item["resource"]["source"] == "claude")
        .unwrap();
    request["kind"] = json!("memory");
    request["resourceId"] = local["resource"]["resourceId"].clone();
    request["previewToken"] =
        selective_sharing::preview_from_local(&f.db, &f.project, &request, &local).unwrap()
            ["previewToken"]
            .clone();
    request
}

fn enqueue_reviewed(f: &Fixture, request: &Value) -> Value {
    let receipt = selective_sharing::queue(&f.db, &f.project, request).unwrap();
    db::rows(&f.db, "SELECT json_object('id',id,'project',project,'path',path,'value',json(value)) FROM outbox WHERE id=?", &[&receipt["requestId"].as_str()]).unwrap().remove(0)
}

#[test]
fn selected_memory_retries_with_the_timestamp_captured_in_its_preview() {
    use crate::memory_upload_review::MemoryPush;
    use std::time::{Duration, UNIX_EPOCH};

    let mut f = Fixture::new();
    prepare(&mut f);
    let directory = indexer::claude_memory(&f.root).unwrap();
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join("MEMORY.md");
    fs::write(&path, "Share this exact memory.\n").unwrap();
    fs::File::open(&path)
        .unwrap()
        .set_times(
            fs::FileTimes::new()
                .set_modified(UNIX_EPOCH + Duration::from_millis(1_790_000_003_456)),
        )
        .unwrap();
    let local = indexer::discover(&f.db, &f.project, "memory")
        .unwrap()
        .into_iter()
        .find(|item| item["resource"]["source"] == "claude")
        .unwrap();
    let mut request = input(&f);
    request["kind"] = json!("memory");
    request["resourceId"] = local["resource"]["resourceId"].clone();
    request["previewToken"] =
        selective_sharing::preview_from_local(&f.db, &f.project, &request, &local).unwrap()
            ["previewToken"]
            .clone();

    fs::write(&path, "This edit is newer than the selected snapshot.\n").unwrap();
    let queued = enqueue_reviewed(&f, &request);
    let receipt = selective_sharing::queue(&f.db, &f.project, &request).unwrap();
    assert_eq!(receipt["memoryEditedAtMs"], 1_790_000_003_456_u64);
    assert_eq!(queued["value"]["memoryEditedAtMs"], Value::Null);
    assert_eq!(queued["value"]["resource"]["memoryEditedAtMs"], Value::Null);
    assert!(selective_sharing::authorized_origin(&f.db, &queued)
        .unwrap()
        .is_some());
    let selected_path = || {
        MemoryPush::QuietHold
            .selected_path(
                &f.db,
                &queued["value"],
                receipt["memoryEditedAtMs"].as_i64(),
            )
            .unwrap()
    };
    assert_eq!(
        selected_path(),
        "/v2/sharing/selected?memoryDecision=2&memoryConflict=newest&memoryEditedAtMs=1790000003456"
    );
    db::set(&f.db, "memoryNewestEditWins", &json!(false)).unwrap();
    assert_eq!(
        selected_path(),
        "/v2/sharing/selected?memoryDecision=2&memoryEditedAtMs=1790000003456"
    );
}

#[test]
fn snapshot_identifies_a_backed_off_one_off_share_only_with_its_original_consent() {
    let mut f = Fixture::new();
    prepare(&mut f);
    f.db = db::open().unwrap();
    let request = preview_memory(&f, "Reviewed memory", input(&f));
    let queued = enqueue_reviewed(&f, &request);
    f.db.execute(
        "UPDATE outbox SET error='429: Rate limited' WHERE id=?",
        [queued["id"].as_str()],
    )
    .unwrap();
    let transient =
        || crate::commands::snapshot().unwrap()["outbox"][0]["transientFailure"].clone();
    assert_eq!(transient(), false);
    f.db.execute(
        "UPDATE sync_queue SET attempts=1,not_before=? WHERE project=?",
        rusqlite::params![
            crate::sync_queue::SyncQueue::now() + 60_000,
            f.project["id"].as_str()
        ],
    )
    .unwrap();
    assert_eq!(transient(), true);
    f.db.execute(
        "UPDATE outbox SET value=json_set(value,'$.resource.title','changed') WHERE id=?",
        [queued["id"].as_str()],
    )
    .unwrap();
    assert_eq!(transient(), false);
}

#[tokio::test]
async fn sharing_unchanged_bytes_after_a_synced_rejection_returns_the_closed_review() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let contents = "Reviewed memory";
    let input = input(&f);
    let first = preview_memory(&f, contents, input.clone());
    let queued = enqueue_reviewed(&f, &first);
    let mut review = json!({
        "id": queued["id"], "projectId": f.project["id"],
        "resourceId": queued["value"]["resource"]["resourceId"],
        "author": input["accountId"], "status": "pending"
    });
    selective_sharing::complete(
        &f.db,
        &queued,
        &json!({"status":"approval_required","request":review}),
    )
    .unwrap();
    f.db.execute("DELETE FROM outbox WHERE id=?", [queued["id"].as_str()])
        .unwrap();
    crate::local_resources::catalog(&f.db, &f.project, "memory").unwrap();
    let mut second = input;
    second["resourceId"] = first["resourceId"].clone();
    let preview =
        crate::resource_commands::run_command("preview-share".into(), second.clone(), None)
            .await
            .unwrap();
    second["previewToken"] = preview["previewToken"].clone();
    assert_ne!(first["previewToken"], second["previewToken"]);
    let key = format!("requests:{}", f.project["id"].as_str().unwrap());
    let mut unrelated = review.clone();
    unrelated["status"] = json!("approved");
    unrelated["author"] = json!("another author");
    db::set(&f.db, &key, &json!([unrelated])).unwrap();
    let pending = crate::resource_commands::run_command("share".into(), second.clone(), None)
        .await
        .unwrap();
    assert_eq!(pending["status"], "approval_required");
    assert_eq!(pending["result"]["request"]["status"], "pending");
    crate::plugin_mcp::check_output("share_selected", &pending).unwrap();
    review["status"] = json!("stale");
    db::set(&f.db, &key, &json!([review])).unwrap();
    let stale = crate::resource_commands::run_command("share".into(), second.clone(), None)
        .await
        .unwrap();
    assert_eq!(stale["status"], "review_closed");
    assert_eq!(stale["result"]["request"]["status"], "stale");
    crate::plugin_mcp::check_output("share_selected", &stale).unwrap();
    review["status"] = json!("rejected");
    db::set(&f.db, &key, &json!([review])).unwrap();

    let receipt = crate::resource_commands::run_command("share".into(), second.clone(), None)
        .await
        .unwrap();
    assert_eq!(receipt["requestId"], queued["id"]);
    assert_eq!(receipt["status"], "review_closed");
    assert_eq!(receipt["result"]["request"]["status"], "rejected");
    crate::plugin_mcp::check_output("share_selected", &receipt).unwrap();
    db::set(&f.db, &key, &json!([])).unwrap();
    assert_eq!(
        crate::resource_commands::run_command("share".into(), second, None)
            .await
            .unwrap(),
        receipt
    );
    assert!(f.outbox().is_empty());
}

#[test]
fn corrected_share_retires_the_refusal_and_prevents_replay_of_an_obsolete_review() {
    for status in ["published", "approval_required", "conflict"] {
        let mut f = Fixture::new();
        prepare(&mut f);
        let mut initial = preview_memory(&f, "Original instructions", input(&f));
        initial["requireApproval"] = json!(true);
        let rejected = enqueue_reviewed(&f, &initial);
        assert_ne!(
            initial["resourceId"],
            rejected["value"]["resource"]["resourceId"]
        );
        sync::record_upload_failure(&f.db, &rejected, "409: Stale revision").unwrap();
        let obsolete = preview_memory(&f, "Original instructions", input(&f));

        db::upsert(&f.db, "drafts", "promotion", f.project["id"].as_str().unwrap(),
            &json!({"resource":{"resourceId":initial["resourceId"]},"submission":{"resource":{"resourceId":uuid::Uuid::new_v4()}}})).unwrap();
        let mut revised = preview_memory(&f, "Corrected instructions", input(&f));
        revised["requireApproval"] = json!(status == "approval_required");
        let queued = enqueue_reviewed(&f, &revised);
        assert_ne!(
            queued["value"]["resource"]["resourceId"],
            rejected["value"]["resource"]["resourceId"]
        );
        assert_eq!(f.outbox().len(), 2);
        let mut resource = queued["value"]["resource"].clone();
        resource["projectId"] = f.project["id"].clone();
        resource["revision"] = json!(1);
        let result = match status {
            "approval_required" => {
                json!({"status":status,"request":{"id":queued["id"],"resourceId":resource["resourceId"],"projectId":resource["projectId"]}})
            }
            "conflict" => {
                let mut accepted = resource.clone();
                accepted["files"] = rejected["value"]["resource"]["files"].clone();
                json!({"status":status,"receipt":{"event":{"resource":accepted,"conflicts":[{"id":queued["id"],"resourceId":resource["resourceId"],"candidate":resource,"revision":1}]}}})
            }
            _ => json!({"status":status,"receipt":{"event":{"resource":resource,"conflicts":[]}}}),
        };
        let tx = f.db.unchecked_transaction().unwrap();
        selective_sharing::complete(&tx, &queued, &result).unwrap();
        tx.execute("DELETE FROM outbox WHERE id=?", [queued["id"].as_str()])
            .unwrap();
        tx.commit().unwrap();

        assert!(
            f.outbox().is_empty(),
            "the earlier refusal still blocks Sync"
        );
        assert!(selective_sharing::authorized_origin(&f.db, &rejected)
            .unwrap()
            .is_none());
        assert!(selective_sharing::queue(&f.db, &f.project, &obsolete)
            .unwrap_err()
            .contains("fresh share preview"));
        f.db.execute("DELETE FROM drafts WHERE id='promotion'", [])
            .unwrap();
        let restored = preview_memory(&f, "Original instructions", input(&f));
        let replay = selective_sharing::queue(&f.db, &f.project, &restored).unwrap();
        assert_eq!(replay["requestId"], rejected["id"]);
        assert_eq!(replay["requireApproval"], true);
    }
}

#[test]
fn corrected_share_preserves_unrelated_waiting_held_and_more_recent_attempts() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let fixed = "Snapshot eventually accepted";
    let refuse = |queued: &Value| {
        sync::record_upload_failure(&f.db, queued, "403: Permission denied").unwrap();
    };
    let first = enqueue_reviewed(&f, &preview_memory(&f, fixed, input(&f)));
    refuse(&first);
    let obsolete = enqueue_reviewed(&f, &preview_memory(&f, "Rejected edit", input(&f)));
    refuse(&obsolete);
    let mut keep = Vec::new();
    for (contents, error) in [
        (
            "Offline",
            Some("Cloud unavailable; local work stays queued"),
        ),
        ("Still queued", None),
        (
            "Waiting for restore",
            Some("403: project_archived: Restore the project"),
        ),
    ] {
        let pending = enqueue_reviewed(&f, &preview_memory(&f, contents, input(&f)));
        if let Some(error) = error {
            sync::record_upload_failure(&f.db, &pending, error).unwrap();
        }
        keep.push(pending["id"].clone());
    }
    for (key, other) in [
        ("accountId", "another-account"),
        ("serviceOrigin", "https://another.example"),
    ] {
        let mut scope = input(&f);
        scope[key] = json!(other);
        let pending = enqueue_reviewed(&f, &preview_memory(&f, "Another scope", scope));
        refuse(&pending);
        keep.push(pending["id"].clone());
    }
    let skill = indexer::discover(&f.db, &f.project, "skill")
        .unwrap()
        .remove(0);
    let mut request = input(&f);
    request["kind"] = json!("skill");
    request["resourceId"] = skill["resource"]["resourceId"].clone();
    request["previewToken"] =
        selective_sharing::preview_from_local(&f.db, &f.project, &request, &skill).unwrap()
            ["previewToken"]
            .clone();
    let other_item = enqueue_reviewed(&f, &request);
    refuse(&other_item);
    keep.push(other_item["id"].clone());

    let fresh = preview_memory(&f, fixed, input(&f));
    let retry = enqueue_reviewed(&f, &fresh);
    assert_eq!(retry["id"], first["id"]);
    let later = enqueue_reviewed(&f, &preview_memory(&f, "Later review", input(&f)));
    refuse(&later);
    keep.push(later["id"].clone());
    let count = f.outbox().len();
    let result = json!({"status":"approval_required","request":{"id":retry["id"],"resourceId":retry["value"]["resource"]["resourceId"],"projectId":retry["project"]}});
    let tx = f.db.unchecked_transaction().unwrap();
    selective_sharing::complete(&tx, &retry, &result).unwrap();
    tx.rollback().unwrap();
    assert_eq!(f.outbox().len(), count);
    let tx = f.db.unchecked_transaction().unwrap();
    selective_sharing::complete(&tx, &retry, &result).unwrap();
    tx.execute("DELETE FROM outbox WHERE id=?", [retry["id"].as_str()])
        .unwrap();
    tx.commit().unwrap();
    let pending = db::rows(
        &f.db,
        "SELECT json_quote(id) FROM outbox ORDER BY rowid",
        &[],
    )
    .unwrap();
    assert_eq!(pending, keep);
}

/// A stand-in `opencode` that answers `session list` and `session export`
/// from fixture files, so the test never reads the developer's history. Each
/// call is logged to `calls.log`. A `fail` file fails every call, and
/// `<id>.fail` or `<id>.sleep` (seconds) fails or delays that session's export.
fn fake_opencode(home: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let fixtures = home.join("opencode-fixtures");
    fs::create_dir_all(&fixtures).unwrap();
    let script = fixtures.join("opencode");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nset -e\ncd '{0}'\necho \"$2 $4\" >> calls.log\n[ -f fail ] && exit 1\nif [ \"$2\" = list ]; then cat list.json; exit 0; fi\n[ -f \"$4.fail\" ] && exit 1\nif [ -f \"$4.sleep\" ]; then sleep \"$(cat \"$4.sleep\")\" & echo $! > \"$4.sleeping\"; wait $!; fi\ncat \"$4.json\"\n",
            fixtures.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    script
}

struct OpenCodeOverride;
impl Drop for OpenCodeOverride {
    fn drop(&mut self) {
        std::env::remove_var("ORKA_TEST_OPENCODE");
    }
}

#[tokio::test]
async fn opencode_session_discovery_mirrors_exports_and_queues_only_an_explicit_snapshot() {
    let mut f = Fixture::new();
    prepare(&mut f);
    f.db = db::open().unwrap();
    let home = f._home.path().to_path_buf();
    let fixtures = home.join("opencode-fixtures");
    std::env::set_var("ORKA_TEST_OPENCODE", fake_opencode(&home));
    let _restore = OpenCodeOverride;
    let database = home.join(".local/share/opencode/opencode.db");
    fs::create_dir_all(database.parent().unwrap()).unwrap();
    fs::write(&database, "1").unwrap();
    let root = f.root.canonicalize().unwrap();
    let elsewhere = home.join("different-project");
    let list = |sessions: &[(&str, &Path, u64)]| {
        let listed: Vec<_> = sessions
            .iter()
            .map(|(id, cwd, updated)| json!({"id":id,"title":"Listed","updated":updated,"directory":cwd}))
            .collect();
        fs::write(fixtures.join("list.json"), json!(listed).to_string()).unwrap();
    };
    let export = |id: &str, cwd: &Path, updated: u64, reply: &str| {
        fs::write(
            fixtures.join(format!("{id}.json")),
            json!({
                "info": {"id": id, "title": "Fix login", "location": {"directory": cwd}, "time": {"updated": updated}},
                "messages": [
                    {"id": "msg_1", "type": "synthetic", "text": "A goal is now active"},
                    {"id": "msg_2", "type": "user", "text": "Fix the login form"},
                    {"id": "msg_3", "type": "assistant", "content": [{"type": "reasoning", "text": "Hidden reasoning"}, {"type": "text", "text": reply}]},
                    {"id": "msg_4", "type": "idle", "outcome": "succeeded"}
                ]
            })
            .to_string(),
        )
        .unwrap();
    };
    list(&[("ses_here1", &root, 1), ("ses_away1", &elsewhere, 1)]);
    export("ses_here1", &root, 1, "Fixed it");
    export("ses_away1", &elsewhere, 1, "Elsewhere");
    let opencode = |f: &Fixture| -> Vec<Value> {
        indexer::discover(&f.db, &f.project, "session")
            .unwrap()
            .into_iter()
            .filter(|item| item["resource"]["source"] == "opencode")
            .collect()
    };

    let found = opencode(&f);
    assert_eq!(found.len(), 1);
    let mirror = crate::opencode_sessions::directory()
        .unwrap()
        .join("ses_here1.jsonl");
    assert!(mirror.is_file());
    assert!(!mirror.with_file_name("ses_away1.jsonl").exists());
    let resource = found[0]["resource"].clone();
    assert_eq!(resource["title"], "Fix login");
    assert_eq!(found[0]["nativeId"], "ses_here1");
    let resource_id = resource["resourceId"].as_str().unwrap();
    let page = crate::commands::session_messages(resource_id.into(), None, None, None)
        .await
        .unwrap();
    assert_eq!(
        page["messages"],
        json!([
            {"index":0,"role":"user","text":"Fix the login form"},
            {"index":1,"role":"assistant","text":"Fixed it"}
        ])
    );
    let prompt = crate::session_launcher::handoff_prompt(resource_id).unwrap();
    assert!(prompt["text"].as_str().unwrap().contains("Fixed it"));

    // Only when asked, a scan queues nothing for the session.
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f
        .outbox()
        .iter()
        .all(|entry| entry["resource"]["source"] != "opencode"));
    let mut auto = f.project.clone();
    auto["sharing"]["session"] = json!(true);

    let mut request = input(&f);
    request["kind"] = json!("session");
    request["resourceId"] = json!(resource_id);
    let preview = selective_sharing::preview(&f.db, &f.project, &request).unwrap();
    assert!(preview["note"].as_str().unwrap().contains("reasoning"));
    request["previewToken"] = preview["previewToken"].clone();
    assert_eq!(
        selective_sharing::queue(&f.db, &f.project, &request).unwrap()["status"],
        "queued"
    );
    let queued = db::rows(
        &f.db,
        "SELECT value FROM outbox WHERE path=?",
        &[&selective_sharing::QUEUE_PATH],
    )
    .unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0]["resource"]["source"], "opencode");
    let records = crate::history::resource_records(&queued[0]["resource"]).unwrap();
    assert_eq!(records[0]["type"], "opencode.session");
    assert_eq!(records.len(), 5);

    let mut incoming = queued[0]["resource"].clone();
    incoming["resourceId"] = json!(uuid::Uuid::new_v4());
    incoming["revision"] = json!(1);
    sync::materialize(&f.db, &auto, &incoming).unwrap();
    let cached = indexer::binding(&f.db, incoming["resourceId"].as_str().unwrap()).unwrap();
    assert_eq!(cached["paths"], json!([]));

    // Unchanged OpenCode data is not exported again.
    export("ses_here1", &root, 2, "Changed without a database write");
    opencode(&f);
    assert!(!fs::read_to_string(&mirror).unwrap().contains("Changed"));
    // A new turn reaches the mirror once OpenCode writes its database.
    list(&[("ses_here1", &root, 2)]);
    fs::write(&database, "22").unwrap();
    let found = opencode(&f);
    assert_eq!(found.len(), 1);
    assert!(fs::read_to_string(&mirror).unwrap().contains("Changed"));

    // OpenCode failures preserve that provider's last snapshot and still let
    // a successful Pi scan remove a deleted local session.
    let pi_directory = crate::pi_sessions::directory().unwrap();
    fs::create_dir_all(&pi_directory).unwrap();
    let pi_id = uuid::Uuid::new_v4().to_string();
    let pi_file = pi_directory.join(format!("{pi_id}.jsonl"));
    fs::write(
        &pi_file,
        native::encode(&[
            json!({"type":"session","version":3,"id":pi_id,"cwd":root}),
            json!({"type":"message","id":"root","parentId":null,"message":{"role":"user","content":"Explore Pi"}}),
        ]),
    )
    .unwrap();
    let discover = || indexer::discover(&f.db, &f.project, "session").unwrap();
    let pi_resource = discover()
        .into_iter()
        .find(|item| item["nativeId"] == pi_id)
        .unwrap();
    let pi_resource_id = pi_resource["resource"]["resourceId"].as_str().unwrap();
    fs::remove_file(pi_file).unwrap();
    fs::write(fixtures.join("fail"), "").unwrap();
    fs::write(&database, "333").unwrap();
    let found = discover();
    assert!(found.iter().any(|item| item["nativeId"] == "ses_here1"));
    assert!(db::rows(
        &f.db,
        "SELECT value FROM local_resources WHERE id=?",
        &[&pi_resource_id]
    )
    .unwrap()
    .is_empty());
    fs::remove_file(fixtures.join("fail")).unwrap();

    // A malformed list entry and an export that moved between listing and
    // export must leave the last good in-scope snapshot available.
    let previous = fs::read(&mirror).unwrap();
    fs::write(fixtures.join("list.json"), r#"[{"id":"ses_here1"}]"#).unwrap();
    assert_eq!(opencode(&f).len(), 1);
    assert_eq!(fs::read(&mirror).unwrap(), previous);
    list(&[("ses_here1", &root, 3)]);
    export("ses_here1", &elsewhere, 3, "Moved");
    assert_eq!(opencode(&f).len(), 1);
    assert_eq!(fs::read(&mirror).unwrap(), previous);

    list(&[]);
    assert!(opencode(&f).is_empty());
    assert!(!mirror.exists());
}

#[test]
fn a_shared_opencode_session_lists_the_memories_orka_delivered_into_it() {
    let mut f = Fixture::new();
    f.project["governed"] = json!(true);
    let project_id = f.project["id"].as_str().unwrap().to_owned();
    db::upsert(&f.db, "projects", &project_id, "", &f.project).unwrap();
    let memory = uuid::Uuid::new_v4().to_string();
    let content = "Signing notarization requires the Developer ID certificate.";
    db::upsert(
        &f.db,
        "resources",
        &memory,
        &project_id,
        &json!({"resourceId":memory,"projectId":project_id,"kind":"memory","source":"codex","logicalPath":format!("codex/entries/{memory}.md"),"title":"Signing notarization","files":[{"path":"content.md","hash":db::blob(content.as_bytes()).unwrap(),"size":content.len(),"executable":false}],"deleted":false,"revision":1,"updatedAt":db::now()}),
    )
    .unwrap();
    let hook = |event: &str, prompt: &str| {
        crate::native::hook(
            "opencode",
            json!({"cwd":f.root,"session_id":"ses_here1","hook_event_name":event,"prompt":prompt}),
        )
        .unwrap()
    };
    let delivered = hook("UserPromptSubmit", "Check signing notarization");
    assert!(
        delivered.to_string().contains("Developer ID"),
        "{delivered}"
    );
    // The turn ends, so only the session's record lists the memory.
    hook("Stop", "");

    let home = f._home.path().to_path_buf();
    let fixtures = home.join("opencode-fixtures");
    std::env::set_var("ORKA_TEST_OPENCODE", fake_opencode(&home));
    let _restore = OpenCodeOverride;
    let database = home.join(".local/share/opencode/opencode.db");
    fs::create_dir_all(database.parent().unwrap()).unwrap();
    fs::write(&database, "1").unwrap();
    let root = f.root.canonicalize().unwrap();
    fs::write(
        fixtures.join("list.json"),
        json!([{"id":"ses_here1","title":"Listed","updated":1,"directory":root}]).to_string(),
    )
    .unwrap();
    fs::write(
        fixtures.join("ses_here1.json"),
        json!({
            "info": {"id": "ses_here1", "title": "Sign the build", "location": {"directory": root}, "time": {"updated": 1}},
            "messages": [
                {"id": "msg_1", "type": "user", "text": "Check signing notarization"},
                {"id": "msg_2", "type": "assistant", "content": [{"type": "text", "text": "It needs the Developer ID certificate."}]}
            ]
        })
        .to_string(),
    )
    .unwrap();

    let found: Vec<_> = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .into_iter()
        .filter(|item| item["resource"]["source"] == "opencode")
        .collect();
    assert_eq!(found.len(), 1);
    // The indexer's ID for the session is the one the plugin sends.
    assert_eq!(found[0]["nativeId"], "ses_here1");
    assert_eq!(found[0]["resource"]["contextSources"], json!([memory]));
}

#[test]
fn a_shared_pi_session_lists_the_memories_orka_delivered_into_it() {
    let mut f = Fixture::new();
    f.project["governed"] = json!(true);
    let project_id = f.project["id"].as_str().unwrap().to_owned();
    db::upsert(&f.db, "projects", &project_id, "", &f.project).unwrap();
    let memory = uuid::Uuid::new_v4().to_string();
    let content = "Signing notarization requires the Developer ID certificate.";
    db::upsert(
        &f.db,
        "resources",
        &memory,
        &project_id,
        &json!({"resourceId":memory,"projectId":project_id,"kind":"memory","source":"codex","logicalPath":format!("codex/entries/{memory}.md"),"title":"Signing notarization","files":[{"path":"content.md","hash":db::blob(content.as_bytes()).unwrap(),"size":content.len(),"executable":false}],"deleted":false,"revision":1,"updatedAt":db::now()}),
    )
    .unwrap();
    // The extension sends Pi's own session ID, the header ID of its file.
    let id = uuid::Uuid::new_v4().to_string();
    let hook = |event: &str, prompt: &str| {
        crate::native::hook(
            "pi",
            json!({"cwd":f.root,"session_id":id,"hook_event_name":event,"prompt":prompt}),
        )
        .unwrap()
    };
    let delivered = hook("UserPromptSubmit", "Check signing notarization");
    let delivered = delivered["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(delivered.contains("Developer ID"), "{delivered}");
    // The session ends, so only the session's record lists the memory.
    hook("SessionEnd", "");

    // Pi saves the context in the session as a hidden message, which a
    // complete share includes.
    let directory = crate::pi_sessions::directory().unwrap();
    fs::create_dir_all(&directory).unwrap();
    fs::write(
        directory.join(format!("{id}.jsonl")),
        native::encode(&[
            json!({"type":"session","version":3,"id":id,"cwd":f.root}),
            json!({"type":"message","id":"ask","parentId":null,"message":{"role":"user","content":"Check signing notarization"}}),
            json!({"type":"custom_message","id":"orka","parentId":"ask","customType":"orka-context","content":format!("<orka-context>\n{delivered}</orka-context>"),"display":false}),
            json!({"type":"message","id":"answer","parentId":"orka","message":{"role":"assistant","content":[{"type":"text","text":"It needs the Developer ID certificate."}]}}),
        ]),
    )
    .unwrap();

    let found: Vec<_> = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .into_iter()
        .filter(|item| item["resource"]["source"] == "pi")
        .collect();
    assert_eq!(found.len(), 1);
    // The indexer's ID for the session is the one the extension sends.
    assert_eq!(found[0]["nativeId"], json!(id));
    assert_eq!(found[0]["resource"]["contextSources"], json!([memory]));
}

#[test]
fn a_shared_antigravity_conversation_lists_the_memories_orka_delivered_into_it() {
    use crate::antigravity_sessions::tests::{antigravity_index, antigravity_steps, reply, user};
    let mut f = Fixture::new();
    f.project["governed"] = json!(true);
    let project_id = f.project["id"].as_str().unwrap().to_owned();
    db::upsert(&f.db, "projects", &project_id, "", &f.project).unwrap();
    let memory = uuid::Uuid::new_v4().to_string();
    let content = "Signing notarization requires the Developer ID certificate.";
    db::upsert(
        &f.db,
        "resources",
        &memory,
        &project_id,
        &json!({"resourceId":memory,"projectId":project_id,"kind":"memory","source":"codex","logicalPath":format!("codex/entries/{memory}.md"),"title":"Signing notarization","files":[{"path":"content.md","hash":db::blob(content.as_bytes()).unwrap(),"size":content.len(),"executable":false}],"deleted":false,"revision":1,"updatedAt":db::now()}),
    )
    .unwrap();
    // Hooks name the conversation Antigravity indexes.
    let id = "0b6f6a43-0f5c-4d9f-9d3c-7d7b2c4e1a01";
    let hook = |event: &str, extra: Value| {
        let mut input = json!({"conversationId":id,"rootConversationId":id,"hookEventName":event,"cwd":f.root,"workspacePaths":[f.root]});
        input
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        crate::native::hook("antigravity", input).unwrap()
    };
    hook("SessionStart", json!({}));
    let delivered = hook(
        "PreInvocation",
        json!({"invocationNum":0,"lastUserInput":"Check signing notarization"}),
    );
    assert!(
        delivered.to_string().contains("Developer ID"),
        "{delivered}"
    );
    // The turn ends, so only the conversation's record lists the memory.
    hook("Stop", json!({"fullyIdle":true}));

    let home = f._home.path().to_path_buf();
    let root = f.root.canonicalize().unwrap();
    antigravity_index(
        &home,
        "antigravity-cli",
        &[(id, "Sign the build", &root, "antigravity-cli")],
    );
    antigravity_steps(
        &home,
        "antigravity-cli",
        id,
        &[
            (14, user("Check signing notarization")),
            (15, reply("It needs the Developer ID certificate.", "")),
        ],
    );
    let found: Vec<_> = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .into_iter()
        .filter(|item| item["resource"]["source"] == "antigravity")
        .collect();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["nativeId"], id);
    assert_eq!(found[0]["resource"]["contextSources"], json!([memory]));
}

#[tokio::test]
async fn antigravity_conversations_are_decoded_read_only_and_queue_only_an_explicit_snapshot() {
    use crate::antigravity_sessions::tests::{
        antigravity_index, antigravity_steps, message, reply, tool, user,
    };
    let mut f = Fixture::new();
    prepare(&mut f);
    f.db = db::open().unwrap();
    let home = f._home.path().to_path_buf();
    let root = f.root.canonicalize().unwrap();
    let elsewhere = home.join("different-project");
    let here = "0b6f6a43-0f5c-4d9f-9d3c-7d7b2c4e1a01";
    let away = "5f0c3b0e-2a7d-4c1b-8f1e-3a9d6b2c7e02";
    // The app's index names the app as owner, but the CLI holds the steps.
    antigravity_index(
        &home,
        "antigravity",
        &[
            (here, "Fix login", &root, "antigravity"),
            (away, "Elsewhere", &elsewhere, "antigravity"),
        ],
    );
    let steps = vec![
        (14, user("Fix the login form")),
        (15, reply("Fixed it", "Hidden reasoning")),
        (8, tool("view_file", r#"{"path":"login.tsx"}"#)),
        (23, message(&[(9, b"checkpoint".to_vec())])),
    ];
    antigravity_steps(&home, "antigravity-cli", here, &steps);
    antigravity_steps(&home, "antigravity", away, &steps);
    let antigravity = |f: &Fixture| -> Vec<Value> {
        indexer::discover(&f.db, &f.project, "session")
            .unwrap()
            .into_iter()
            .filter(|item| item["resource"]["source"] == "antigravity")
            .collect()
    };

    let found = antigravity(&f);
    assert_eq!(found.len(), 1);
    let mirror = crate::antigravity_sessions::directory()
        .unwrap()
        .join(format!("{here}.jsonl"));
    assert!(mirror.is_file());
    assert!(!mirror.with_file_name(format!("{away}.jsonl")).exists());
    let header: Value =
        serde_json::from_str(fs::read_to_string(&mirror).unwrap().lines().next().unwrap()).unwrap();
    assert_eq!(header["surface"], "cli");
    let resource = found[0]["resource"].clone();
    assert_eq!(resource["title"], "Fix login");
    assert_eq!(found[0]["nativeId"], here);
    let resource_id = resource["resourceId"].as_str().unwrap();
    let page = crate::commands::session_messages(resource_id.into(), None, None, None)
        .await
        .unwrap();
    let shown: Vec<_> = page["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| (message["role"].clone(), message["text"].clone()))
        .collect();
    assert!(shown.contains(&(json!("user"), json!("Fix the login form"))));
    assert!(shown.contains(&(json!("assistant"), json!("Fixed it"))));
    let prompt = crate::session_launcher::handoff_prompt(resource_id).unwrap();
    assert!(prompt["text"].as_str().unwrap().contains("Fixed it"));

    // Only when asked, a scan queues nothing for the session.
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f
        .outbox()
        .iter()
        .all(|entry| entry["resource"]["source"] != "antigravity"));
    let mut auto = f.project.clone();
    auto["sharing"]["session"] = json!(true);

    let mut request = input(&f);
    request["kind"] = json!("session");
    request["resourceId"] = json!(resource_id);
    let preview = selective_sharing::preview(&f.db, &f.project, &request).unwrap();
    assert!(preview["note"].as_str().unwrap().contains("reasoning"));
    request["previewToken"] = preview["previewToken"].clone();
    assert_eq!(
        selective_sharing::queue(&f.db, &f.project, &request).unwrap()["status"],
        "queued"
    );
    let queued = db::rows(
        &f.db,
        "SELECT value FROM outbox WHERE path=?",
        &[&selective_sharing::QUEUE_PATH],
    )
    .unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0]["resource"]["source"], "antigravity");
    let records = crate::history::resource_records(&queued[0]["resource"]).unwrap();
    assert_eq!(records[0]["type"], "antigravity.conversation");
    // The header, the input, the reply and the tool call; the checkpoint is skipped.
    assert_eq!(records.len(), 4);

    let mut incoming = queued[0]["resource"].clone();
    incoming["resourceId"] = json!(uuid::Uuid::new_v4());
    incoming["revision"] = json!(1);
    sync::materialize(&f.db, &auto, &incoming).unwrap();
    let cached = indexer::binding(&f.db, incoming["resourceId"].as_str().unwrap()).unwrap();
    assert_eq!(cached["paths"], json!([]));

    // A new turn reaches the mirror once Antigravity writes the step file.
    let mut longer = steps.clone();
    longer.push((14, user("Now add a test")));
    antigravity_steps(&home, "antigravity-cli", here, &longer);
    assert_eq!(antigravity(&f).len(), 1);
    assert!(fs::read_to_string(&mirror)
        .unwrap()
        .contains("Now add a test"));

    // A missing step DB or a malformed tail cannot erase earlier good steps.
    let previous = fs::read(&mirror).unwrap();
    let data = home
        .join(".gemini/antigravity-cli/conversations")
        .join(format!("{here}.db"));
    fs::remove_file(&data).unwrap();
    assert_eq!(antigravity(&f).len(), 1);
    assert_eq!(fs::read(&mirror).unwrap(), previous);
    // The second case has valid outer framing and a truncated reply message.
    for payload in [vec![0xff], message(&[(20, vec![0xff])])] {
        longer.push((15, payload));
        antigravity_steps(&home, "antigravity-cli", here, &longer);
        assert_eq!(antigravity(&f).len(), 1);
        assert_eq!(fs::read(&mirror).unwrap(), previous);
        longer.pop();
    }

    // An unreadable index keeps what was found; a conversation Antigravity no
    // longer lists leaves the catalog without touching the shared snapshot.
    let index = home.join(".gemini/antigravity/conversation_summaries.db");
    fs::write(&index, "not a database").unwrap();
    assert_eq!(antigravity(&f).len(), 1);
    antigravity_index(&home, "antigravity", &[]);
    assert!(antigravity(&f).is_empty());
    assert!(!mirror.exists());
}

#[test]
fn antigravity_snapshot_preview_keeps_governed_handoff_sources() {
    use crate::antigravity_sessions::tests::{antigravity_index, antigravity_steps, user};

    let mut f = Fixture::new();
    f.project["governed"] = json!(true);
    f.project["role"] = json!("owner");
    prepare(&mut f);
    let home = f._home.path();
    let shared = uuid::Uuid::new_v4().to_string();
    let private = uuid::Uuid::new_v4().to_string();
    antigravity_index(
        home,
        "antigravity-cli",
        &[
            (&shared, "Shared parent", &f.root, "antigravity-cli"),
            (&private, "Private parent", &f.root, "antigravity-cli"),
        ],
    );
    let inherited = json!(uuid::Uuid::new_v4());
    let decision = json!(uuid::Uuid::new_v4());
    for (conversation, native_session) in [(&shared, false), (&private, true)] {
        let parent = json!({
            "resourceId": uuid::Uuid::new_v4(),
            "projectId": f.project["id"],
            "source": "antigravity",
            "nativeSession": native_session,
            "revision": u64::from(!native_session),
            "contextSources": [&inherited]
        });
        let handoff = f.root.join(format!("{conversation}-handoff.md"));
        fs::write(&handoff, "Project decision").unwrap();
        let context_sources = native::record_handoff(
            &f.db,
            &f.project,
            &parent,
            &handoff,
            std::slice::from_ref(&decision),
        )
        .unwrap();
        crate::session_forks::handoff(
            &f.db,
            &parent,
            "antigravity",
            "terminal",
            &handoff,
            &context_sources,
        )
        .unwrap();
        antigravity_steps(
            home,
            "antigravity-cli",
            conversation,
            &[(14, user(&format!("Continue from {}", handoff.display())))],
        );

        let local = indexer::discover(&f.db, &f.project, "session")
            .unwrap()
            .into_iter()
            .find(|item| item["nativeId"].as_str() == Some(conversation.as_str()))
            .unwrap();
        let mut request = input(&f);
        request["kind"] = json!("session");
        request["resourceId"] = local["resource"]["resourceId"].clone();
        let preview = selective_sharing::preview(&f.db, &f.project, &request).unwrap();
        let prepared = db::get(
            &f.db,
            &format!(
                "share-preview:{}",
                preview["previewToken"].as_str().unwrap()
            ),
        )
        .unwrap();
        let mut expected = vec![inherited.clone()];
        if !native_session {
            expected.push(parent["resourceId"].clone());
        }
        expected.push(decision.clone());
        assert_eq!(
            prepared["change"]["resource"]["contextSources"],
            json!(expected)
        );
    }
}

/// One Pi, OpenCode or Antigravity session for the fixture's project, kept the
/// way its agent keeps it, so a test can share it and then continue it.
pub(super) struct AgentSession {
    source: &'static str,
    pub(super) id: String,
    _opencode: Option<OpenCodeOverride>,
}

impl AgentSession {
    pub(super) fn start(f: &Fixture, source: &'static str) -> Self {
        let opencode = (source == "opencode").then(|| {
            std::env::set_var("ORKA_TEST_OPENCODE", fake_opencode(f._home.path()));
            OpenCodeOverride
        });
        let session = Self {
            source,
            id: if source == "opencode" {
                "ses_shared1".into()
            } else {
                uuid::Uuid::new_v4().to_string()
            },
            _opencode: opencode,
        };
        session.write(f, &["First turn"]);
        session
    }

    /// Replace the agent's history with these prompts, each with its answer.
    pub(super) fn write(&self, f: &Fixture, prompts: &[&str]) {
        let home = f._home.path();
        let answer = |prompt: &str| format!("Answer to {prompt}");
        match self.source {
            "pi" => {
                let mut records =
                    vec![json!({"type":"session","version":3,"id":self.id,"cwd":f.root})];
                let mut parent = Value::Null;
                for (turn, prompt) in prompts.iter().enumerate() {
                    for (role, text) in
                        [("user", prompt.to_string()), ("assistant", answer(prompt))]
                    {
                        let id = json!(format!("{role}-{turn}"));
                        records.push(json!({"type":"message","id":id,"parentId":parent,"message":{"role":role,"content":text}}));
                        parent = id;
                    }
                }
                let directory = crate::pi_sessions::directory().unwrap();
                fs::create_dir_all(&directory).unwrap();
                fs::write(
                    directory.join(format!("{}.jsonl", self.id)),
                    native::encode(&records),
                )
                .unwrap();
            }
            "opencode" => {
                let fixtures = home.join("opencode-fixtures");
                let updated = prompts.len();
                let messages: Vec<_> = prompts
                    .iter()
                    .enumerate()
                    .flat_map(|(turn, prompt)| {
                        [
                            json!({"id":format!("msg_user{turn}"),"type":"user","text":prompt}),
                            json!({"id":format!("msg_reply{turn}"),"type":"assistant","content":[{"type":"text","text":answer(prompt)}]}),
                        ]
                    })
                    .collect();
                fs::write(
                    fixtures.join(format!("{}.json", self.id)),
                    json!({"info":{"id":self.id,"title":"Agent session","location":{"directory":f.root},"time":{"updated":updated}},"messages":messages}).to_string(),
                )
                .unwrap();
                fs::write(
                    fixtures.join("list.json"),
                    json!([{"id":self.id,"title":"Listed","updated":updated,"directory":f.root}])
                        .to_string(),
                )
                .unwrap();
                self.touch_opencode(f, &"1".repeat(updated));
            }
            _ => {
                use crate::antigravity_sessions::tests::{
                    antigravity_index, antigravity_steps, reply, user,
                };
                antigravity_index(
                    home,
                    "antigravity-cli",
                    &[(
                        self.id.as_str(),
                        "Agent session",
                        f.root.as_path(),
                        "antigravity-cli",
                    )],
                );
                let steps: Vec<_> = prompts
                    .iter()
                    .flat_map(|prompt| [(14, user(prompt)), (15, reply(&answer(prompt), ""))])
                    .collect();
                antigravity_steps(home, "antigravity-cli", &self.id, &steps);
            }
        }
    }

    /// OpenCode is only listed again after its database changes.
    pub(super) fn touch_opencode(&self, f: &Fixture, contents: &str) {
        let database = f._home.path().join(".local/share/opencode/opencode.db");
        fs::create_dir_all(database.parent().unwrap()).unwrap();
        fs::write(database, contents).unwrap();
    }

    /// The agent no longer has the session.
    pub(super) fn remove(&self, f: &Fixture) {
        let home = f._home.path();
        match self.source {
            "pi" => fs::remove_file(
                crate::pi_sessions::directory()
                    .unwrap()
                    .join(format!("{}.jsonl", self.id)),
            )
            .unwrap(),
            "opencode" => {
                fs::write(home.join("opencode-fixtures/list.json"), "[]").unwrap();
                self.touch_opencode(f, "removed");
            }
            _ => {
                crate::antigravity_sessions::tests::antigravity_index(home, "antigravity-cli", &[])
            }
        }
    }

    /// The session as a fresh discovery finds it on this Mac.
    pub(super) fn discovered(&self, f: &Fixture) -> Option<Value> {
        indexer::discover(&f.db, &f.project, "session")
            .unwrap()
            .into_iter()
            .find(|item| item["nativeId"] == self.id)
    }

    pub(super) fn resource_id(&self, f: &Fixture) -> String {
        self.discovered(f).unwrap()["resource"]["resourceId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// The hash of the agent's own copy, which a compact snapshot does not have.
    pub(super) fn native_manifest(&self, f: &Fixture) -> String {
        indexer::manifest_hash(&self.discovered(f).unwrap()["resource"]["files"])
    }

    /// The session's row in the Library after a refresh.
    pub(super) fn listed(&self, f: &Fixture) -> Option<Value> {
        crate::local_resources::catalog(&f.db, &f.project, "session").unwrap()["resources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|resource| resource["source"] == self.source)
            .cloned()
    }
}

fn share_request(f: &Fixture, resource_id: &str, compact: bool) -> Value {
    let mut request = input(f);
    request["kind"] = json!("session");
    request["resourceId"] = json!(resource_id);
    if compact {
        request["compactSession"] = json!(true);
    }
    request
}

fn queued_share(f: &Fixture, request_id: &Value) -> Value {
    db::rows(
        &f.db,
        "SELECT json_object('id',id,'project',project,'path',path,'value',json(value),'error',error) FROM outbox WHERE id=?",
        &[&request_id.as_str()],
    )
    .unwrap()
    .remove(0)
}

/// Preview and queue one explicit share from the given base revision. A full
/// Pi tree is acknowledged for this preview.
fn queue_share(f: &Fixture, resource_id: &str, compact: bool, base: u64) -> Value {
    let mut request = share_request(f, resource_id, compact);
    let preview = selective_sharing::preview(&f.db, &f.project, &request).unwrap();
    assert_eq!(preview["baseRevision"], base);
    request["previewToken"] = preview["previewToken"].clone();
    request["acknowledgedPiPreviewToken"] = preview["previewToken"].clone();
    let receipt = selective_sharing::queue(&f.db, &f.project, &request).unwrap();
    queued_share(f, &receipt["requestId"])
}

fn accepted_revision(f: &Fixture, queued: &Value, revision: u64) -> Value {
    let mut published = queued["value"]["resource"].clone();
    published["projectId"] = f.project["id"].clone();
    published["revision"] = json!(revision);
    published["owner"] = db::get(&f.db, "user").unwrap();
    published
}

/// Share explicitly and settle the queued row the way an accepted upload does.
fn publish(f: &Fixture, resource_id: &str, compact: bool, revision: u64) -> Value {
    let queued = queue_share(f, resource_id, compact, revision - 1);
    let published = accepted_revision(f, &queued, revision);
    selective_sharing::complete(
        &f.db,
        &queued,
        &json!({"status":"published","receipt":{"event":{"resource":published,"conflicts":[]}}}),
    )
    .unwrap();
    published
}

/// Turn on automatic session sharing for the project, as Settings saves it.
/// A scan treats a session it no longer finds as removed only when the Codex
/// and Claude history folders are both there to read.
pub(super) fn share_sessions_automatically(f: &mut Fixture) {
    fs::create_dir_all(native::claude_home().unwrap().join("projects")).unwrap();
    f.project["sharing"]["session"] = json!(true);
    db::upsert(
        &f.db,
        "projects",
        f.project["id"].as_str().unwrap(),
        "",
        &f.project,
    )
    .unwrap();
}

pub(super) fn queued_for(f: &Fixture, source: &str) -> Vec<Value> {
    f.outbox()
        .into_iter()
        .filter(|change| change["resource"]["source"] == source)
        .collect()
}

pub(super) fn bindings_for(f: &Fixture, source: &str) -> Vec<Value> {
    db::rows(
        &f.db,
        "SELECT value FROM bindings WHERE json_extract(value,'$.base.source')=?",
        &[&source],
    )
    .unwrap()
}

#[test]
fn a_shared_agent_session_shows_local_edits_only_after_new_turns_and_updates_in_place() {
    for source in crate::agent_sessions::SOURCES {
        for compact in [false, true] {
            let case = format!("{source}, compact {compact}");
            let mut f = Fixture::new();
            prepare(&mut f);
            f.db = db::open().unwrap();
            let session = AgentSession::start(&f, source);
            let id = session.resource_id(&f);
            let first = publish(&f, &id, compact, 1);

            // The share leaves a binding that knows which native session it
            // came from, without claiming any file of the agent's.
            let binding = indexer::binding(&f.db, &id).unwrap();
            assert_eq!(binding["base"], first, "{case}");
            assert_eq!(binding["nativeId"], session.id, "{case}");
            assert_eq!(
                binding["lastSeenHash"],
                session.native_manifest(&f),
                "{case}"
            );
            assert_eq!(binding["paths"], json!([]), "{case}");
            assert_eq!(released_deletion(&f, &binding), None, "{case}");

            // Nothing changed, so no scan or pull offers or queues another
            // share, even once other sessions are shared automatically.
            share_sessions_automatically(&mut f);
            for _ in 0..2 {
                let row = session.listed(&f).unwrap();
                assert_eq!(row["resourceId"], id, "{case}");
                assert_eq!(row["revision"], 1, "{case}");
                assert!(
                    row["localChanges"].is_null() && row["local"].is_null(),
                    "{case}"
                );
                indexer::scan(&f.db, &f.project).unwrap();
                sync::materialize(&f.db, &f.project, &first).unwrap();
                assert_eq!(indexer::binding(&f.db, &id).unwrap(), binding, "{case}");
            }
            assert_eq!(queued_for(&f, "codex").len(), 1, "{case}");
            assert_eq!(queued_for(&f, source), Vec::<Value>::new(), "{case}");

            session.write(&f, &["First turn", "Second turn"]);
            let row = session.listed(&f).unwrap();
            assert_eq!(row["resourceId"], id, "{case}");
            assert_eq!(row["localChanges"], true, "{case}");
            assert_eq!(row["sharedRevision"], 1, "{case}");

            // The update is the next revision of the same session.
            let second = publish(&f, &id, compact, 2);
            assert_eq!(second["resourceId"], first["resourceId"], "{case}");
            assert_eq!(second["logicalPath"], first["logicalPath"], "{case}");
            assert_ne!(second["files"], first["files"], "{case}");
            let shared: Vec<_> = f
                .resources()
                .into_iter()
                .filter(|resource| resource["source"] == source)
                .collect();
            assert_eq!(shared, std::slice::from_ref(&second), "{case}");
            let bindings = bindings_for(&f, source);
            assert_eq!(bindings.len(), 1, "{case}");
            assert_eq!(bindings[0]["base"], second, "{case}");
            assert_eq!(
                bindings[0]["lastSeenHash"],
                session.native_manifest(&f),
                "{case}"
            );
            let row = session.listed(&f).unwrap();
            assert_eq!(row["revision"], 2, "{case}");
            assert!(row["localChanges"].is_null(), "{case}");
            indexer::scan(&f.db, &f.project).unwrap();
            assert_eq!(queued_for(&f, source), Vec::<Value>::new(), "{case}");
        }
    }
}

#[test]
fn an_agent_session_shared_by_an_earlier_version_is_adopted_by_its_next_update() {
    for source in crate::agent_sessions::SOURCES {
        for compact in [false, true] {
            let case = format!("{source}, compact {compact}");
            let mut f = Fixture::new();
            prepare(&mut f);
            f.db = db::open().unwrap();
            let session = AgentSession::start(&f, source);
            let id = session.resource_id(&f);
            // An earlier version queued the share without the session's own
            // manifest and kept no binding when it was accepted. Its next pull
            // cached the snapshot without a native identity.
            let queued = queue_share(&f, &id, compact, 0);
            let key = format!("selected-share:{}", queued["id"].as_str().unwrap());
            let mut receipt = db::get(&f.db, &key).unwrap();
            receipt.as_object_mut().unwrap().remove("nativeManifest");
            db::set(&f.db, &key, &receipt).unwrap();
            let first = accepted_revision(&f, &queued, 1);
            selective_sharing::complete(
                &f.db,
                &queued,
                &json!({"status":"published","receipt":{"event":{"resource":first,"conflicts":[]}}}),
            )
            .unwrap();
            assert_eq!(bindings_for(&f, source), Vec::<Value>::new(), "{case}");
            share_sessions_automatically(&mut f);
            sync::materialize(&f.db, &f.project, &first).unwrap();
            let earlier = indexer::binding(&f.db, &id).unwrap();
            assert!(earlier["nativeId"].is_null(), "{case}");
            assert_eq!(earlier["paths"], json!([]), "{case}");

            session.write(&f, &["First turn", "Second turn"]);
            let row = session.listed(&f).unwrap();
            assert_eq!(row["resourceId"], id, "{case}");
            assert_eq!(row["localChanges"], true, "{case}");
            assert_eq!(row["sharedRevision"], 1, "{case}");

            let second = publish(&f, &id, compact, 2);
            assert_eq!(second["resourceId"], first["resourceId"], "{case}");
            assert_eq!(second["logicalPath"], first["logicalPath"], "{case}");
            let bindings = bindings_for(&f, source);
            assert_eq!(bindings.len(), 1, "{case}");
            let adopted = &bindings[0];
            assert_eq!(adopted["base"], second, "{case}");
            assert_eq!(adopted["nativeId"], session.id, "{case}");
            assert_eq!(
                adopted["lastSeenHash"],
                session.native_manifest(&f),
                "{case}"
            );
            assert_eq!(adopted["paths"], json!([]), "{case}");

            for _ in 0..2 {
                indexer::scan(&f.db, &f.project).unwrap();
                sync::materialize(&f.db, &f.project, &second).unwrap();
                assert_eq!(&indexer::binding(&f.db, &id).unwrap(), adopted, "{case}");
                assert!(
                    session.listed(&f).unwrap()["localChanges"].is_null(),
                    "{case}"
                );
            }
            assert_eq!(queued_for(&f, source), Vec::<Value>::new(), "{case}");
        }
    }
}

/// A later revision of a shared session, as the next pull delivers it.
fn pulled(f: &Fixture, like: &Value, revision: u64, files: &Value) -> Value {
    let mut resource = like.clone();
    resource["revision"] = json!(revision);
    resource["files"] = files.clone();
    sync::apply_event(&f.db, &json!({"resource":resource,"conflicts":[]})).unwrap();
    sync::materialize(&f.db, &f.project, &resource).unwrap();
    resource
}

#[test]
fn an_agent_session_is_current_whichever_revision_holds_its_snapshot() {
    for source in crate::agent_sessions::SOURCES {
        for compact in [false, true] {
            let case = format!("{source}, compact {compact}");
            let mut f = Fixture::new();
            prepare(&mut f);
            f.db = db::open().unwrap();
            let session = AgentSession::start(&f, source);
            let id = session.resource_id(&f);
            let first = publish(&f, &id, compact, 1);

            // The same session shared from another Mac, unchanged.
            pulled(&f, &first, 2, &first["files"]);
            let row = session.listed(&f).unwrap();
            assert_eq!(row["revision"], 2, "{case}");
            assert!(row["localChanges"].is_null(), "{case}");

            // New turns meet a version another Mac published meanwhile, and the
            // service keeps this one as a conflict.
            session.write(&f, &["First turn", "Second turn"]);
            let queued = queue_share(&f, &id, compact, 2);
            let mine = accepted_revision(&f, &queued, 4);
            let mut theirs = first.clone();
            theirs["revision"] = json!(4);
            selective_sharing::complete(
                &f.db,
                &queued,
                &json!({"status":"conflict","receipt":{"event":{"resource":theirs,"conflicts":[{"id":queued["id"],"resourceId":id,"author":first["owner"],"candidate":mine,"revision":4}]}}}),
            )
            .unwrap();
            assert_eq!(session.listed(&f).unwrap()["localChanges"], true, "{case}");

            // Resolving it with this Mac's version publishes that snapshot.
            pulled(&f, &mine, 5, &mine["files"]);
            let row = session.listed(&f).unwrap();
            assert_eq!(row["revision"], 5, "{case}");
            assert!(row["localChanges"].is_null(), "{case}");
            assert_eq!(queued_for(&f, source), Vec::<Value>::new(), "{case}");
        }
    }
}

#[test]
fn an_agent_session_suggested_and_approved_is_current_until_its_next_turn() {
    for source in crate::agent_sessions::SOURCES {
        for compact in [false, true] {
            let case = format!("{source}, compact {compact}");
            let mut f = Fixture::new();
            prepare(&mut f);
            f.db = db::open().unwrap();
            // A member who can only suggest new sessions.
            f.project["governed"] = json!(true);
            f.project["role"] = json!("member");
            let project = f.project["id"].as_str().unwrap().to_owned();
            db::upsert(&f.db, "projects", &project, "", &f.project).unwrap();
            db::set(
                &f.db,
                &format!("governance:{project}"),
                &json!({"access":{"session":{"mode":"hidden","create":"suggest"}}}),
            )
            .unwrap();
            let session = AgentSession::start(&f, source);
            let id = session.resource_id(&f);
            let suggest = |revision: u64| {
                let queued = queue_share(&f, &id, compact, revision - 1);
                let key = format!("selected-share:{}", queued["id"].as_str().unwrap());
                assert_eq!(db::get(&f.db, &key).unwrap()["requireApproval"], true);
                selective_sharing::complete(
                    &f.db,
                    &queued,
                    &json!({"status":"approval_required","request":{"id":queued["id"],"resourceId":id,"projectId":project,"status":"pending"}}),
                )
                .unwrap();
                // An owner approves it, and the next pull brings the revision.
                let mut approved = accepted_revision(&f, &queued, revision);
                approved["access"] = json!({"mode":"suggest"});
                pulled(&f, &approved, revision, &approved["files"])
            };

            suggest(1);
            let row = session.listed(&f).unwrap();
            assert_eq!(row["revision"], 1, "{case}");
            assert!(row["localChanges"].is_null(), "{case}");

            session.write(&f, &["First turn", "Second turn"]);
            assert_eq!(session.listed(&f).unwrap()["localChanges"], true, "{case}");
            suggest(2);
            let row = session.listed(&f).unwrap();
            assert_eq!(row["revision"], 2, "{case}");
            assert!(row["localChanges"].is_null(), "{case}");
        }
    }
}

#[test]
fn a_shared_agent_session_stays_shared_and_readable_after_its_local_copy_disappears() {
    for source in crate::agent_sessions::SOURCES {
        for compact in [false, true] {
            let case = format!("{source}, compact {compact}");
            let mut f = Fixture::new();
            prepare(&mut f);
            f.db = db::open().unwrap();
            let session = AgentSession::start(&f, source);
            let id = session.resource_id(&f);
            let shared = publish(&f, &id, compact, 1);

            session.remove(&f);
            assert!(session.discovered(&f).is_none(), "{case}");
            assert!(session.listed(&f).is_none(), "{case}");
            share_sessions_automatically(&mut f);
            for _ in 0..2 {
                indexer::scan(&f.db, &f.project).unwrap();
                sync::materialize(&f.db, &f.project, &shared).unwrap();
            }
            assert_eq!(queued_for(&f, "codex").len(), 1, "{case}");
            assert_eq!(queued_for(&f, source), Vec::<Value>::new(), "{case}");
            let kept = crate::local_resources::resource(&f.db, &id).unwrap();
            assert_eq!(kept["revision"], 1, "{case}");
            assert_eq!(kept["deleted"], false, "{case}");
            assert_eq!(kept["files"], shared["files"], "{case}");
            assert!(
                kept["localChanges"].is_null() && kept["local"].is_null(),
                "{case}"
            );
            let read = crate::session_forks::reading_resource(&f.db, &kept).unwrap();
            let transcript = json!(read.records().unwrap()).to_string();
            assert!(transcript.contains("Answer to First turn"), "{case}");
        }
    }
}

#[test]
fn an_opencode_copy_of_a_teammates_session_is_its_own_session_and_survives_a_lost_mirror() {
    let mut f = Fixture::new();
    prepare(&mut f);
    f.db = db::open().unwrap();
    let project = f.project["id"].as_str().unwrap().to_owned();
    let teammate = uuid::Uuid::new_v4().to_string();
    let parent = json!({"resourceId":uuid::Uuid::new_v4(),"projectId":project,"kind":"session","source":"opencode","logicalPath":"opencode/ses_teammate1","title":"Teammate session","owner":teammate,"revision":3,"deleted":false,"files":[]});
    db::upsert(
        &f.db,
        "resources",
        parent["resourceId"].as_str().unwrap(),
        &project,
        &parent,
    )
    .unwrap();
    // Opening a teammate's session imports a copy into OpenCode under a new ID
    // and records its mirror.
    let copy = AgentSession::start(&f, "opencode");
    let mirror = PathBuf::from(copy.discovered(&f).unwrap()["paths"][0].as_str().unwrap());
    let mut base = parent.clone();
    base["resourceId"] = json!(uuid::Uuid::new_v4());
    let recorded = crate::session_forks::record(
        &f.db,
        &parent,
        &json!({"base":base,"nativeId":copy.id,"paths":[mirror]}),
        "terminal",
    )
    .unwrap();
    let id = copy.resource_id(&f);
    assert_eq!(recorded["resourceId"], id);
    let opened = indexer::binding(&f.db, &id).unwrap();

    copy.write(&f, &["First turn", "Continued here"]);
    let shared = publish(&f, &id, true, 1);
    assert_ne!(shared["resourceId"], parent["resourceId"]);
    assert_eq!(shared["logicalPath"], format!("opencode/{}", copy.id));
    assert_eq!(
        crate::local_resources::resource(&f.db, parent["resourceId"].as_str().unwrap()).unwrap()
            ["revision"],
        3
    );
    let row = crate::local_resources::catalog(&f.db, &f.project, "session").unwrap()["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["resourceId"] == id.as_str())
        .cloned()
        .unwrap();
    assert_eq!(row["revision"], 1);
    assert!(row["localChanges"].is_null());

    copy.remove(&f);
    assert!(copy.discovered(&f).is_none());
    assert!(!mirror.exists());
    share_sessions_automatically(&mut f);
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(queued_for(&f, "codex").len(), 1);
    assert_eq!(queued_for(&f, "opencode"), Vec::<Value>::new());
    assert_eq!(
        crate::local_resources::resource(&f.db, &id).unwrap()["deleted"],
        false
    );
    // Reopening the copy from its parent still finds the mirror path.
    let binding = indexer::binding(&f.db, &id).unwrap();
    assert_eq!(binding["paths"], json!([mirror]));
    assert_eq!(binding["nativeId"], opened["nativeId"]);
    // After a downgrade, Orka 0.3.34 still sends the deletion it sent before
    // the share, which the service refuses because the path differs.
    assert_eq!(binding["base"], opened["base"]);
    let released = released_deletion(&f, &binding).unwrap();
    assert_eq!(Some(&released), released_deletion(&f, &opened).as_ref());
    assert_eq!(released["baseRevision"], 0);
    assert_ne!(released["logicalPath"], shared["logicalPath"]);
}

/// The deletion Orka 0.3.34 queues for a session binding that a scan of a
/// project sharing sessions automatically does not find, which is every Pi,
/// OpenCode or Antigravity binding: `scan_source`'s absent-binding pass and
/// `collect` in `indexer.rs` at 9b8ea7e, for a session that is not open and
/// has no upload queued. The service stores it only at the resource's current
/// path and revision.
pub(super) fn released_deletion(f: &Fixture, binding: &Value) -> Option<Value> {
    let base = &binding["base"];
    let id = base["resourceId"].as_str()?;
    if crate::pi_sessions::is_private_copy(binding)
        || base["deleted"] == true
        || binding["needsCopy"] == true
    {
        return None;
    }
    let paths = binding["paths"].as_array()?;
    if paths.is_empty()
        || paths
            .iter()
            .any(|path| Path::new(path.as_str().unwrap()).exists())
        || base["owner"].is_string() && base["owner"] != db::get(&f.db, "user").unwrap()
        || binding["lastSeenHash"] == indexer::manifest_hash(&json!([]))
    {
        return None;
    }
    let fork = crate::session_forks::info(&f.db, id).unwrap();
    let logical_path = match (
        fork["parentId"].as_str(),
        fork["destination"].as_str(),
        binding["nativeId"].as_str(),
    ) {
        (Some(parent), Some(destination), Some(native)) => json!(format!(
            "{}/forks/{parent}/{destination}/{native}",
            base["source"].as_str().unwrap()
        )),
        _ => base["logicalPath"].clone(),
    };
    Some(
        json!({"resourceId":id,"logicalPath":logical_path,"baseRevision":base["revision"].as_u64().unwrap_or(0)}),
    )
}

#[test]
fn updating_a_shared_pi_session_still_needs_the_full_tree_acknowledgement() {
    let mut f = Fixture::new();
    prepare(&mut f);
    f.db = db::open().unwrap();
    let session = AgentSession::start(&f, "pi");
    let id = session.resource_id(&f);
    publish(&f, &id, false, 1);
    let path = crate::pi_sessions::directory()
        .unwrap()
        .join(format!("{}.jsonl", session.id));
    let mut records = native::complete_records(&fs::read(&path).unwrap()).unwrap();
    records.push(json!({"type":"message","id":"abandoned","parentId":"user-0","message":{"role":"assistant","content":"Abandoned answer"}}));
    records.push(json!({"type":"message","id":"next","parentId":"assistant-0","message":{"role":"user","content":"Second turn"}}));
    fs::write(&path, native::encode(&records)).unwrap();
    assert_eq!(session.listed(&f).unwrap()["localChanges"], true);

    let mut full = share_request(&f, &id, false);
    let preview = selective_sharing::preview(&f.db, &f.project, &full).unwrap();
    assert_eq!(preview["baseRevision"], 1);
    assert_eq!(
        preview["piScope"],
        json!({"entries":4,"offBranchEntries":1})
    );
    full["previewToken"] = preview["previewToken"].clone();
    for acknowledged in [Value::Null, json!(uuid::Uuid::new_v4())] {
        full["acknowledgedPiPreviewToken"] = acknowledged;
        assert!(selective_sharing::queue(&f.db, &f.project, &full)
            .unwrap_err()
            .contains("Confirm sharing the complete Pi session"));
    }
    assert_eq!(queued_for(&f, "pi"), Vec::<Value>::new());

    // The compact update shares only the current branch and needs no
    // acknowledgement.
    let compact = queue_share_unacknowledged(&f, &id);
    let turns =
        json!(crate::history::resource_records(&compact["value"]["resource"]).unwrap()).to_string();
    assert!(turns.contains("Second turn") && !turns.contains("Abandoned answer"));

    full["acknowledgedPiPreviewToken"] = preview["previewToken"].clone();
    assert_eq!(
        selective_sharing::queue(&f.db, &f.project, &full).unwrap()["status"],
        "queued"
    );
}

fn queue_share_unacknowledged(f: &Fixture, resource_id: &str) -> Value {
    let mut request = share_request(f, resource_id, true);
    let preview = selective_sharing::preview(&f.db, &f.project, &request).unwrap();
    assert!(preview["piScope"].is_null());
    request["previewToken"] = preview["previewToken"].clone();
    let receipt = selective_sharing::queue(&f.db, &f.project, &request).unwrap();
    queued_share(f, &receipt["requestId"])
}

#[test]
fn a_teammate_receives_an_agent_session_update_as_the_same_session() {
    for compact in [false, true] {
        let f = Fixture::new();
        let teammate = uuid::Uuid::new_v4().to_string();
        let id = uuid::Uuid::new_v4().to_string();
        let native_id = uuid::Uuid::new_v4().to_string();
        let revision = |number: u64, prompts: &[&str]| {
            let mut records =
                vec![json!({"type":"session","version":3,"id":native_id,"cwd":f.root})];
            let mut parent = Value::Null;
            for (turn, prompt) in prompts.iter().enumerate() {
                for role in ["user", "assistant"] {
                    let entry = json!(format!("{role}-{turn}"));
                    records.push(json!({"type":"message","id":entry,"parentId":parent,"message":{"role":role,"content":prompt}}));
                    parent = entry;
                }
            }
            let bytes = native::encode(&records);
            let mut resource = json!({"resourceId":id,"projectId":f.project["id"],"kind":"session","source":"pi","logicalPath":format!("pi/{native_id}"),"title":"Explore Pi","owner":teammate,"revision":number,"deleted":false,"files":[{"path":"session.jsonl","hash":db::blob(&bytes).unwrap(),"size":bytes.len(),"executable":false}]});
            if compact {
                crate::team_compact_session::prepare(&mut resource, &records, false, None).unwrap();
            }
            resource
        };
        for (number, prompts) in [
            (1, &["First turn"][..]),
            (2, &["First turn", "Second turn"]),
        ] {
            let resource = revision(number, prompts);
            sync::apply_event(&f.db, &json!({"resource":resource,"conflicts":[]})).unwrap();
            sync::materialize(&f.db, &f.project, &resource).unwrap();
        }
        let received = f.resources();
        assert_eq!(received.len(), 1, "compact {compact}");
        assert_eq!(received[0]["revision"], 2);
        let bindings = bindings_for(&f, "pi");
        assert_eq!(bindings.len(), 1, "compact {compact}");
        assert_eq!(bindings[0]["base"], received[0]);
        assert_eq!(bindings[0]["previous"]["revision"], 1);
        let turns = json!(crate::history::resource_records(&received[0]).unwrap()).to_string();
        assert!(turns.contains("Second turn"), "compact {compact}");
    }
}

#[tokio::test]
async fn sync_keeps_an_agent_session_queued_until_the_service_stores_it_and_sends_other_work() {
    use super::handoff_tests::{signed_in, Service};
    const CAPABILITIES: &str = "GET /v2/projects/capabilities";
    const STAGE: &str = "POST /v2/cloud/team-session-blobs";
    const SHARE: &str = "POST /v2/sharing/selected?memoryDecision=1";
    const PUSH: &str = "POST /v2/sync/push";
    for source in crate::agent_sessions::SOURCES {
        let mut f = Fixture::new();
        prepare(&mut f);
        f.db = db::open().unwrap();
        f.project["sharing"]["plan"] = json!(true);
        let project = f.project["id"].as_str().unwrap().to_owned();
        let session = AgentSession::start(&f, source);
        // The service stores what this Mac prepares, which is the same snapshot
        // whenever the same session is prepared.
        let prepared = {
            let request = share_request(&f, &session.resource_id(&f), true);
            let preview = selective_sharing::preview(&f.db, &f.project, &request).unwrap();
            let token = preview["previewToken"].as_str().unwrap();
            db::get(&f.db, &format!("share-preview:{token}")).unwrap()["change"].clone()
        };
        let published = accepted_revision(&f, &json!({"value":prepared}), 1);
        let other = json!({"resourceId":uuid::Uuid::new_v4(),"kind":"plan","source":"codex","logicalPath":"codex/other-work.md","title":"Other work","deleted":false,"files":[]});
        let mut other_published = other.clone();
        other_published["projectId"] = json!(project);
        other_published["revision"] = json!(1);
        other_published["owner"] = db::get(&f.db, "user").unwrap();

        let older = json!({"selectedSharing":1,"teamCompactSessions":1});
        let mut released = older.clone();
        released[crate::agent_sessions::capability(source).unwrap()] = json!(1);
        let mut current = released.clone();
        current["assistantSources"] = json!(1);
        let capabilities = |value: &Value| (CAPABILITIES.to_owned(), 200, value.clone());
        let service = Service::start(
            vec![
                capabilities(&older),
                capabilities(&released),
                capabilities(&current),
                ("POST /v2/devices".into(), 200, json!({})),
                (
                    STAGE.into(),
                    200,
                    json!({"sessionFormat":"orka-transcript-v1","file":prepared["resource"]["files"][0]}),
                ),
                (
                    SHARE.into(),
                    200,
                    json!({"status":"published","receipt":{"event":{"resource":published,"conflicts":[]}}}),
                ),
                (
                    PUSH.into(),
                    200,
                    json!({"event":{"resource":other_published,"conflicts":[]}}),
                ),
            ],
            None,
        )
        .await;
        let account = signed_in(&mut f, &service.url);
        let owner = account["accountId"].as_str().unwrap().to_owned();
        let mut request = share_request(&f, &session.resource_id(&f), true);
        request["accountId"] = account["accountId"].clone();
        request["serviceOrigin"] = account["serviceOrigin"].clone();
        let preview = selective_sharing::preview(&f.db, &f.project, &request).unwrap();
        request["previewToken"] = preview["previewToken"].clone();
        let receipt = selective_sharing::queue(&f.db, &f.project, &request).unwrap();
        let queued = queued_share(&f, &receipt["requestId"]);
        assert_eq!(
            queued["value"]["resource"], prepared["resource"],
            "{source}"
        );
        indexer::queue(
            &f.db,
            &project,
            "/v2/sync/push",
            &json!({"version":2,"id":uuid::Uuid::new_v4(),"deviceId":db::device(&f.db).unwrap(),"projectId":project,"baseRevision":0,"resource":other}),
        )
        .unwrap();
        let upgrade = crate::agent_sessions::service_upgrade(source).unwrap();
        let sent = |route: &str| {
            service
                .routes()
                .iter()
                .filter(|seen| *seen == route)
                .count()
        };
        let waiting = |passes: usize| {
            // Only the question of what the service accepts was sent for the
            // session. The row keeps the state the app already shows for a
            // service that needs an update.
            assert_eq!(sent(CAPABILITIES), passes, "{source}");
            assert_eq!(service.routes().len(), passes + 1, "{source}");
            let row = queued_share(&f, &receipt["requestId"]);
            assert_eq!(row["error"], upgrade, "{source}");
            assert_eq!(row["value"], queued["value"], "{source}");
            assert_eq!(
                selective_sharing::queued_receipt(row["id"].as_str().unwrap(), &upgrade)["reason"],
                "unsupported"
            );
        };

        // A service that does not know the source is sent nothing for the
        // session, and the upload queued behind it still goes through.
        assert!(sync::drain_outbox_once(&owner, &f.project).await.unwrap());
        waiting(1);
        assert_eq!(sent(PUSH), 1, "{source}");
        assert_eq!(f.outbox().len(), 1, "{source}");
        assert!(f.resources().contains(&other_published), "{source}");

        // Neither is one that knows the source but cannot store its compact
        // transcript. Pi's compact transcript needs nothing further.
        if source != "pi" {
            assert!(sync::drain_outbox_once(&owner, &f.project).await.unwrap());
            waiting(2);
        }

        // Once the service can store it, the next pass sends it.
        assert!(!sync::drain_outbox_once(&owner, &f.project).await.unwrap());
        assert_eq!(
            (sent(STAGE), sent(SHARE), sent(PUSH)),
            (1, 1, 1),
            "{source}"
        );
        assert!(f.outbox().is_empty(), "{source}");
        assert!(f.resources().contains(&published), "{source}");
    }
}
