use super::*;
use crate::{governance, selective_sharing};

fn input(f: &Fixture) -> Value {
    json!({"accountId":db::get(&f.db,"user").unwrap(),"serviceOrigin":"https://selected.example","projectId":f.project["id"]})
}

fn prepare(f: &mut Fixture) {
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
        .contains("same Orka account"));
    request = input(&f);
    request["kind"] = json!("session");
    request["serviceOrigin"] = json!("https://another.example");
    assert!(selective_sharing::command("list_local_resources", &request)
        .await
        .unwrap_err()
        .contains("same Orka service"));
    assert!(db::rows(&f.db, "SELECT value FROM local_resources", &[])
        .unwrap()
        .is_empty());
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
/// from fixture files, so the test never reads the developer's history.
fn fake_opencode(home: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let fixtures = home.join("opencode-fixtures");
    fs::create_dir_all(&fixtures).unwrap();
    let script = fixtures.join("opencode");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nset -e\ncd '{0}'\n[ -f fail ] && exit 1\nif [ \"$2\" = list ]; then cat list.json; else cat \"$4.json\"; fi\n",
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

    let mut auto = f.project.clone();
    auto["sharing"]["session"] = json!(true);
    indexer::scan(&f.db, &auto).unwrap();
    assert!(f
        .outbox()
        .iter()
        .all(|entry| entry["resource"]["source"] != "opencode"));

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

    let mut auto = f.project.clone();
    auto["sharing"]["session"] = json!(true);
    indexer::scan(&f.db, &auto).unwrap();
    assert!(f
        .outbox()
        .iter()
        .all(|entry| entry["resource"]["source"] != "antigravity"));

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
        native::record_handoff(
            &f.db,
            &f.project,
            &parent,
            &handoff,
            std::slice::from_ref(&decision),
        )
        .unwrap();
        crate::session_forks::handoff(&f.db, &parent, "antigravity", "terminal", &handoff).unwrap();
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
