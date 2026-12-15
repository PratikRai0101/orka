use super::*;
use crate::{context_sharing, governance, projects};

fn fixture(mode: &str) -> Fixture {
    let mut f = Fixture::new();
    f.project["governed"] = json!(true);
    f.project["sharing"] = json!({"memory":true,"skill":true});
    db::upsert(
        &f.db,
        "projects",
        f.project["id"].as_str().unwrap(),
        "",
        &f.project,
    )
    .unwrap();
    db::set(&f.db, &format!("governance:{}", f.project["id"].as_str().unwrap()), &json!({"owner":mode=="owner","access":{"memory":{"create":mode},"instructions":{"create":mode},"skill":{"create":mode}}})).unwrap();
    f
}

fn native_memory(f: &Fixture, text: &str) -> PathBuf {
    let directory = indexer::claude_memory(&f.root).unwrap();
    fs::create_dir_all(&directory).unwrap();
    let file = directory.join("MEMORY.md");
    fs::write(&file, text).unwrap();
    file
}

fn queued(f: &Fixture) -> Value {
    db::rows(&f.db, "SELECT json_object('id',id,'project',project,'path',path,'value',json(value)) FROM outbox ORDER BY rowid", &[]).unwrap().remove(0)
}

#[test]
fn learned_memory_push_freezes_local_edit_time_and_retries_with_current_preference() {
    use crate::memory_upload_review::{request_edit_time, MemoryPush};
    use std::time::{Duration, UNIX_EPOCH};

    for governed in [false, true] {
        let mut f = fixture("owner");
        f.project["governed"] = json!(governed);
        db::upsert(
            &f.db,
            "projects",
            f.project["id"].as_str().unwrap(),
            "",
            &f.project,
        )
        .unwrap();
        let path = native_memory(&f, "Run integration checks before deployment.\n");
        fs::File::open(&path)
            .unwrap()
            .set_times(
                fs::FileTimes::new()
                    .set_modified(UNIX_EPOCH + Duration::from_millis(1_790_000_000_321)),
            )
            .unwrap();
        indexer::scan(&f.db, &f.project).unwrap();
        let snapshot = queued(&f);
        let body = context_sharing::wire_change(&snapshot).unwrap();
        assert_eq!(body["memoryEditedAtMs"], Value::Null);
        assert_eq!(body["resource"]["memoryEditedAtMs"], Value::Null);
        assert_eq!(
            request_edit_time(&f.db, snapshot["id"].as_str().unwrap()).unwrap(),
            Some(1_790_000_000_321)
        );
        let path_for_retry = || MemoryPush::QuietHold.push_path(&f.db, &body).unwrap();
        assert_eq!(
            path_for_retry(),
            "/v2/sync/push?memoryDecision=2&memoryConflict=newest&memoryEditedAtMs=1790000000321"
        );
        fs::write(
            path,
            "A newer edit remains local while this request is retried.\n",
        )
        .unwrap();
        db::set(&f.db, "memoryNewestEditWins", &json!(false)).unwrap();
        assert_eq!(
            path_for_retry(),
            "/v2/sync/push?memoryDecision=2&memoryEditedAtMs=1790000000321"
        );
        assert_eq!(
            MemoryPush::Legacy.push_path(&f.db, &body).unwrap(),
            "/v2/sync/push"
        );
        assert_eq!(
            MemoryPush::OwnerReview.push_path(&f.db, &body).unwrap(),
            "/v2/sync/push?memoryDecision=1"
        );
        assert_eq!(queued(&f)["value"], snapshot["value"]);
        let request_id = snapshot["id"].as_str().unwrap();
        f.db.execute("DELETE FROM outbox WHERE id=?", [request_id])
            .unwrap();
        assert_eq!(request_edit_time(&f.db, request_id).unwrap(), None);
        assert_eq!(path_for_retry(), "/v2/sync/push?memoryDecision=2");
        if governed {
            let draft = snapshot["value"]["contextDraft"].as_str().unwrap();
            context_sharing::queue(&f.db, &f.project, draft).unwrap();
            assert_eq!(queued(&f)["value"], snapshot["value"]);
            assert_eq!(
                path_for_retry(),
                "/v2/sync/push?memoryDecision=2&memoryEditedAtMs=1790000000321"
            );
        }
    }
}

#[test]
fn memory_draft_keeps_the_first_verified_edit_time_until_reactivated() {
    use std::time::{Duration, UNIX_EPOCH};

    let f = fixture("owner");
    let project_id = f.project["id"].as_str().unwrap();
    let source_id = uuid::Uuid::new_v4().to_string();
    let first = source_memory(&source_id);
    let path = native_memory(&f, "Saved learning\n");
    let paths = json!([path]);
    let touch = |edit_ms| {
        fs::File::open(&path)
            .unwrap()
            .set_times(
                fs::FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_millis(edit_ms)),
            )
            .unwrap();
    };
    let capture = |resource: &Value, files: &Value| {
        governance::capture(&f.db, &f.project, resource, files).unwrap()
    };
    let no_paths = json!([]);
    let read = |id: &str| {
        db::rows(
            &f.db,
            "SELECT value FROM drafts WHERE id=? AND project=?",
            &[&id, &project_id],
        )
        .unwrap()
        .remove(0)
    };

    touch(1_790_000_000_321);
    let id = capture(&first, &paths);
    touch(1_790_000_300_123);
    assert_eq!(capture(&first, &paths), id);
    assert_eq!(read(&id)["memoryEditedAtMs"], 1_790_000_000_321_i64);

    let mut second = first.clone();
    second["files"] = json!([{"path":"content.md","hash":db::blob(b"Other learning\n").unwrap(),"size":15,"executable":false}]);
    assert_ne!(capture(&second, &no_paths), id);
    assert_eq!(read(&id)["dismissalReason"], "source_replaced");

    assert_eq!(capture(&first, &no_paths), id);
    assert_eq!(read(&id)["status"], "local");
    assert_eq!(read(&id)["memoryEditedAtMs"], Value::Null);
    assert_eq!(capture(&first, &paths), id);
    assert_eq!(read(&id)["memoryEditedAtMs"], 1_790_000_300_123_i64);
}

#[test]
fn memory_edit_time_ignores_transformed_and_mismatched_snapshots() {
    let f = fixture("owner");
    let original = "Run integration checks before deployment.\n";
    let file = native_memory(&f, original);
    let exact = json!({"kind":"memory","source":"codex","logicalPath":"codex/summaries/case.md","files":[{"path":"content.md","hash":db::digest(original.as_bytes()),"size":original.len()}]});
    let verified = crate::memory_upload_review::verified_edit_time;
    assert!(verified(&exact, &file).is_some());
    let mut derived = exact.clone();
    derived["logicalPath"] = json!("codex/entries/case.md");
    assert_eq!(verified(&derived, &file), None);
    let mut instruction = exact.clone();
    instruction["logicalPath"] = json!("instructions/AGENTS.md");
    assert_eq!(verified(&instruction, &file), None);
    fs::write(&file, "The snapshot no longer matches the file.\n").unwrap();
    assert_eq!(verified(&exact, &file), None);
}

fn source_project(f: &Fixture) -> (Value, String, String) {
    let removed = uuid::Uuid::new_v4().to_string();
    let active = uuid::Uuid::new_v4().to_string();
    let mut project = f.project.clone();
    project["sources"] = json!([
        {"id":removed,"name":"Removed","path":f.root,"folderIdentity":f.project["folderIdentity"]},
        {"id":active,"name":"Offline","path":null,"folderIdentity":null}
    ]);
    db::upsert(
        &f.db,
        "projects",
        project["id"].as_str().unwrap(),
        "",
        &project,
    )
    .unwrap();
    (project, removed, active)
}

fn source_memory(source: &str) -> Value {
    json!({"resourceId":uuid::Uuid::new_v4().to_string(),"sourceId":source,"kind":"memory","source":"claude","logicalPath":"claude/MEMORY.md","title":"Saved learning","deleted":false,"files":[{"path":"content.md","hash":db::blob(b"Saved learning\n").unwrap(),"size":15,"executable":false}]})
}

#[test]
fn removed_sources_keep_deferred_context_private_without_blocking_other_saved_snapshots() {
    for (mode, sharing) in [
        ("owner", true),
        ("suggest", true),
        ("owner", false),
        ("suggest", false),
    ] {
        let f = fixture(mode);
        let (mut project, removed, active) = source_project(&f);
        let resource = source_memory(&removed);
        let id = governance::capture(&f.db, &project, &resource, &json!([])).unwrap();
        project["deferAutomaticSharing"] = json!(true);
        context_sharing::queue_automatic(&f.db, &project, &id).unwrap();
        assert!(f.outbox().is_empty());
        project
            .as_object_mut()
            .unwrap()
            .remove("deferAutomaticSharing");
        project["sharing"]["memory"] = json!(sharing);
        db::upsert(
            &f.db,
            "projects",
            project["id"].as_str().unwrap(),
            "",
            &project,
        )
        .unwrap();
        project["sources"][0]["removedAt"] = json!("2026-11-13T00:00:00Z");
        projects::merge_catalog(&f.db, &json!([project])).unwrap();
        let mut project = governance::project(&f.db, f.project["id"].as_str().unwrap()).unwrap();
        assert_eq!(project["sharing"]["memory"], sharing);
        for _ in 0..3 {
            context_sharing::queue_waiting(&f.db, &project).unwrap();
        }
        assert!(f.outbox().is_empty());
        let drafts = db::rows(&f.db, "SELECT value FROM drafts", &[]).unwrap();
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0]["resource"], resource);
        assert_eq!(drafts[0]["automaticSharing"], false);
        assert_eq!(
            drafts[0]["sourceRemoval"],
            json!({"sourceId":removed,"removedAt":"2026-11-13T00:00:00Z"})
        );
        assert!(context_sharing::queue(&f.db, &project, &id).is_err());
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let input = json!({"projectId":project["id"],"id":id});
        let detail = runtime
            .block_on(governance::governance_command(
                "draft".into(),
                input.clone(),
            ))
            .unwrap();
        assert_eq!(detail["sourceUnavailable"], true);
        assert_eq!(detail["files"]["content.md"], "Saved learning\n");
        assert!(runtime
            .block_on(governance::governance_command("submit-draft".into(), input))
            .is_err());
        assert!(f.outbox().is_empty());
        project["sharing"]["memory"] = json!(true);
        db::upsert(
            &f.db,
            "projects",
            project["id"].as_str().unwrap(),
            "",
            &project,
        )
        .unwrap();
        let healthy = source_memory(&active);
        let healthy_id = governance::capture(&f.db, &project, &healthy, &json!([])).unwrap();
        context_sharing::queue_automatic(&f.db, &project, &healthy_id).unwrap();
        assert_eq!(
            f.outbox().len(),
            1,
            "offline but registered sources retain durable publication"
        );
        assert_eq!(queued(&f)["value"]["resource"]["sourceId"], active);
        assert_eq!(
            db::rows(
                &f.db,
                "SELECT json_object('project',project,'priority',priority) FROM sync_queue",
                &[]
            )
            .unwrap(),
            [json!({"project":project["id"],"priority":1})]
        );
    }
}

#[test]
fn removed_sources_stop_own_pending_approvals_and_preserve_recovery_metadata() {
    let f = fixture("owner");
    let (mut project, removed, active) = source_project(&f);
    let owner = db::get(&f.db, "user").unwrap();
    let mut requests = Vec::new();
    let mut removed_draft = String::new();
    let mut removed_queue = Value::Null;
    for source in [&removed, &active] {
        let resource = source_memory(source);
        let id = governance::capture(&f.db, &project, &resource, &json!([])).unwrap();
        context_sharing::queue_automatic(&f.db, &project, &id).unwrap();
        let entry = queued(&f);
        let request = json!({"id":entry["id"],"projectId":project["id"],"resourceId":entry["value"]["resource"]["resourceId"],"status":"pending","author":owner,"canReview":true,"previewHash":"exact-version"});
        context_sharing::complete(&f.db, &entry, &json!({"proposal":request})).unwrap();
        f.db.execute(
            "DELETE FROM outbox WHERE id=?",
            [entry["id"].as_str().unwrap()],
        )
        .unwrap();
        requests.push(request);
        if source == &removed {
            removed_draft = id;
            removed_queue = entry;
        }
    }
    project["sources"][0]["removedAt"] = json!("2026-11-13T00:00:00Z");
    projects::merge_catalog(&f.db, &json!([project])).unwrap();
    let project = governance::project(&f.db, f.project["id"].as_str().unwrap()).unwrap();
    let catalog = json!({"requests":requests,"policyRevision":1});
    assert_eq!(
        context_sharing::pending_publications(&f.db, owner.as_str().unwrap(), &project, &catalog)
            .unwrap(),
        json!([requests[1]]).as_array().unwrap().clone()
    );
    let mut draft = db::rows(
        &f.db,
        "SELECT value FROM drafts WHERE id=?",
        &[&removed_draft],
    )
    .unwrap()
    .remove(0);
    assert_eq!(draft["automaticSharing"], false);
    draft["sourceRemoval"]["queued"] = removed_queue;
    db::upsert(
        &f.db,
        "drafts",
        &removed_draft,
        project["id"].as_str().unwrap(),
        &draft,
    )
    .unwrap();
    for _ in 0..3 {
        context_sharing::pending_publications(&f.db, owner.as_str().unwrap(), &project, &catalog)
            .unwrap();
    }
    assert_eq!(
        db::rows(
            &f.db,
            "SELECT value FROM drafts WHERE id=?",
            &[&removed_draft]
        )
        .unwrap()[0],
        draft
    );
    assert!(f.outbox().is_empty());
}

#[test]
fn enabled_context_shares_for_owners_publishers_and_suggesters_without_repeated_sync_requests() {
    for mode in ["owner", "publish", "suggest", "read", "hidden"] {
        let f = fixture(mode);
        native_memory(&f, "Saved learning\n");
        fs::write(f.root.join("AGENTS.md"), "Project instructions\n").unwrap();
        for folder in [".agents/skills/example", ".claude/skills/example"] {
            fs::create_dir_all(f.root.join(folder)).unwrap();
            fs::write(f.root.join(folder).join("SKILL.md"), "# Example\n").unwrap();
        }
        indexer::scan(&f.db, &f.project).unwrap();
        assert_eq!(
            f.outbox().len(),
            if matches!(mode, "read" | "hidden") {
                0
            } else {
                3
            },
            "{mode}"
        );
        let initial = f.outbox();
        f.db.execute("DELETE FROM sync_queue", []).unwrap();
        indexer::scan(&f.db, &f.project).unwrap();
        assert_eq!(
            f.outbox(),
            initial,
            "{mode} must retain exact retry identities"
        );
        assert!(
            db::rows(&f.db, "SELECT project FROM sync_queue", &[])
                .unwrap()
                .is_empty(),
            "{mode} must not queue unchanged scans"
        );
        governance::localize_outbox(&f.db, &f.project).unwrap();
        assert_eq!(f.outbox(), initial);
        assert!(f.resources().is_empty());
    }
}

#[test]
fn memory_edits_reuse_the_shared_identity_and_keep_native_learning_unchanged() {
    let f = fixture("owner");
    let native = native_memory(&f, "Original learning\n");
    indexer::scan(&f.db, &f.project).unwrap();
    let first = queued(&f);
    assert_eq!(first["path"], context_sharing::QUEUE_PATH);
    let mut accepted = first["value"]["resource"].clone();
    accepted["projectId"] = f.project["id"].clone();
    accepted["revision"] = json!(1);
    accepted["owner"] = db::get(&f.db, "user").unwrap();
    accepted["updatedBy"] = accepted["owner"].clone();
    accepted["files"][0]["hash"] = json!(db::blob(b"Consolidated learning\n").unwrap());
    accepted["files"][0]["size"] = json!(22);
    context_sharing::complete(
        &f.db,
        &first,
        &json!({"event":{"resource":accepted,"conflicts":[]}}),
    )
    .unwrap();
    f.db.execute("DELETE FROM outbox WHERE id=?", [first["id"].as_str()])
        .unwrap();
    sync::materialize(&f.db, &f.project, &accepted).unwrap();
    assert_eq!(fs::read_to_string(&native).unwrap(), "Original learning\n");
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(
        f.outbox().is_empty(),
        "consolidated shared bytes must not repeatedly republish native learning"
    );
    let other_source = uuid::Uuid::new_v4().to_string();
    db::set(
        &f.db,
        &format!("exposedSources:{}", f.project["id"].as_str().unwrap()),
        &json!([accepted["resourceId"], other_source]),
    )
    .unwrap();
    fs::write(&native, "Updated learning\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let second = queued(&f);
    assert_ne!(first["id"], second["id"]);
    assert_eq!(
        first["value"]["resource"]["resourceId"],
        second["value"]["resource"]["resourceId"]
    );
    assert_eq!(second["value"]["baseRevision"], 1);
    assert_eq!(
        second["value"]["resource"]["contextSources"],
        json!([other_source])
    );
    assert_eq!(f.resources().len(), 1);
}

fn publish(f: &Fixture, queued: &Value, revision: u64) {
    let mut accepted = queued["value"]["resource"].clone();
    accepted["projectId"] = f.project["id"].clone();
    accepted["revision"] = json!(revision);
    accepted["owner"] = db::get(&f.db, "user").unwrap();
    accepted["updatedBy"] = accepted["owner"].clone();
    context_sharing::complete(
        &f.db,
        queued,
        &json!({"event":{"resource":accepted,"conflicts":[]}}),
    )
    .unwrap();
    f.db.execute("DELETE FROM outbox WHERE id=?", [queued["id"].as_str()])
        .unwrap();
}

#[test]
fn reverting_to_a_published_native_version_creates_a_new_publication() {
    for kind in ["memory", "skill"] {
        let f = fixture("owner");
        let path = if kind == "memory" {
            native_memory(&f, "Version A\n")
        } else {
            let path = f.root.join(".agents/skills/example/SKILL.md");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "Version A\n").unwrap();
            path
        };
        indexer::scan(&f.db, &f.project).unwrap();
        let first = queued(&f);
        publish(&f, &first, 1);
        fs::write(&path, "Version B\n").unwrap();
        indexer::scan(&f.db, &f.project).unwrap();
        let second = queued(&f);
        publish(&f, &second, 2);
        fs::write(&path, "Version A\n").unwrap();
        indexer::scan(&f.db, &f.project).unwrap();
        let third = queued(&f);
        assert_eq!(
            third["value"]["resource"]["resourceId"],
            first["value"]["resource"]["resourceId"]
        );
        assert_eq!(
            third["value"]["resource"]["files"],
            first["value"]["resource"]["files"]
        );
        assert_eq!(third["value"]["baseRevision"], 2);
        assert_ne!(third["id"], first["id"]);
        let before = f.outbox();
        indexer::scan(&f.db, &f.project).unwrap();
        assert_eq!(f.outbox(), before);
    }
}

#[test]
fn offline_context_edits_wait_for_the_previous_publication_before_freezing_their_base() {
    for kind in ["instructions", "skill"] {
        let f = fixture("owner");
        let path = if kind == "instructions" {
            f.root.join("AGENTS.md")
        } else {
            f.root.join(".agents/skills/example/SKILL.md")
        };
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "Version A\n").unwrap();
        indexer::scan(&f.db, &f.project).unwrap();
        let first = queued(&f);
        fs::write(&path, "Version B\n").unwrap();
        indexer::scan(&f.db, &f.project).unwrap();
        fs::write(&path, "Version C\n").unwrap();
        indexer::scan(&f.db, &f.project).unwrap();
        assert_eq!(
            f.outbox().len(),
            1,
            "{kind}: only one snapshot may have a frozen base"
        );
        publish(&f, &first, 1);
        context_sharing::queue_waiting(&f.db, &f.project).unwrap();
        let latest = queued(&f);
        assert_eq!(latest["value"]["baseRevision"], 1);
        let bytes = db::blob_read(
            latest["value"]["resource"]["files"][0]["hash"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            bytes, b"Version C\n",
            "{kind}: coalesce unsent intermediate content"
        );
    }
}

#[test]
fn ignoring_an_automatically_queued_instruction_cancels_its_upload() {
    let f = fixture("owner");
    assert!(std::process::Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(&f.root)
        .status()
        .unwrap()
        .success());
    fs::write(f.root.join("AGENTS.md"), "Private source\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox().len(), 1);
    fs::write(f.root.join("AGENTS.md"), "Updated private source\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox().len(), 1);
    fs::write(f.root.join(".gitignore"), "AGENTS.md\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
    assert_eq!(
        db::rows(&f.db, "SELECT value FROM drafts", &[]).unwrap()[0]["dismissalReason"],
        "ignored_source"
    );
}

#[test]
fn pending_approvals_resolve_and_pull_before_the_next_exact_base_snapshot_is_prepared() {
    for kind in ["instructions", "skill"] {
        let f = fixture("owner");
        let path = if kind == "instructions" {
            f.root.join("AGENTS.md")
        } else {
            f.root.join(".agents/skills/example/SKILL.md")
        };
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "Version A\n").unwrap();
        indexer::scan(&f.db, &f.project).unwrap();
        let first = queued(&f);
        let owner = db::get(&f.db, "user").unwrap();
        let request = json!({"id":first["id"],"projectId":f.project["id"],"resourceId":first["value"]["resource"]["resourceId"],"status":"pending","author":owner,"canReview":true});
        context_sharing::complete(&f.db, &first, &json!({"proposal":request})).unwrap();
        f.db.execute("DELETE FROM outbox", []).unwrap();
        fs::write(&path, "Version B\n").unwrap();
        indexer::scan(&f.db, &f.project).unwrap();
        context_sharing::queue_waiting(&f.db, &f.project).unwrap();
        assert!(
            f.outbox().is_empty(),
            "pending proposal must serialize the next snapshot"
        );
        let mut approved = request;
        approved["status"] = json!("approved");
        governance::reconcile_requests(
            &f.db,
            f.project["id"].as_str().unwrap(),
            &json!([approved]),
        )
        .unwrap();
        let mut discovery = f.project.clone();
        discovery["deferAutomaticSharing"] = json!(true);
        indexer::scan(&f.db, &discovery).unwrap();
        assert!(
            f.outbox().is_empty(),
            "pre-pull discovery must not freeze a stale base"
        );
        publish(&f, &first, 1);
        context_sharing::queue_waiting(&f.db, &f.project).unwrap();
        assert_eq!(queued(&f)["value"]["baseRevision"], 1);
    }
}

#[test]
fn concurrent_teammate_changes_require_review_before_local_context_can_replace_them() {
    for kind in ["instructions", "skill"] {
        let f = fixture("owner");
        let path = if kind == "instructions" {
            f.root.join("AGENTS.md")
        } else {
            f.root.join(".agents/skills/example/SKILL.md")
        };
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "Version A\n").unwrap();
        indexer::scan(&f.db, &f.project).unwrap();
        let first = queued(&f);
        publish(&f, &first, 1);
        let mut accepted = f.resources()[0].clone();
        db::upsert(
            &f.db,
            "bindings",
            accepted["resourceId"].as_str().unwrap(),
            f.project["id"].as_str().unwrap(),
            &json!({"base":accepted,"paths":[path]}),
        )
        .unwrap();
        fs::write(&path, "Local version B\n").unwrap();
        let mut discovery = f.project.clone();
        discovery["deferAutomaticSharing"] = json!(true);
        indexer::scan(&f.db, &discovery).unwrap();
        accepted["revision"] = json!(2);
        accepted["updatedBy"] = json!("teammate");
        accepted["files"][0]["hash"] = json!(db::blob(b"Teammate version C\n").unwrap());
        accepted["files"][0]["size"] = json!(19);
        db::upsert(
            &f.db,
            "resources",
            accepted["resourceId"].as_str().unwrap(),
            f.project["id"].as_str().unwrap(),
            &accepted,
        )
        .unwrap();
        context_sharing::queue_waiting(&f.db, &f.project).unwrap();
        assert!(
            f.outbox().is_empty(),
            "{kind}: automatic sharing must preserve the teammate update"
        );
        let draft = db::rows(
            &f.db,
            "SELECT value FROM drafts WHERE json_extract(value,'$.conflictReview')=1",
            &[],
        )
        .unwrap()
        .remove(0);
        assert_eq!(draft["baseRevision"], 1);
        assert_eq!(draft["automaticSharing"], false);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let input = json!({"projectId":f.project["id"],"id":draft["id"]});
        let review = runtime
            .block_on(governance::governance_command("draft".into(), input))
            .unwrap();
        assert_eq!(review["baseRevision"], 2);
        assert!(review["before"].to_string().contains("Teammate version C"));
        let result=runtime.block_on(governance::governance_command("submit-draft".into(),json!({"projectId":f.project["id"],"id":draft["id"],"reviewedFiles":draft["resource"]["files"],"reviewedRevision":2}))).unwrap();
        assert_eq!(result["status"], "queued");
        assert_eq!(queued(&f)["value"]["baseRevision"], 2);
        assert_eq!(fs::read_to_string(&path).unwrap(), "Local version B\n");
    }
}

#[test]
fn restricted_plan_and_session_scans_keep_their_suggestion_flow_without_context_queue_errors() {
    let mut f = fixture("suggest");
    super::sharing_tests::seed(&f);
    f.project["sharing"] = json!({"plan":true,"session":true});
    db::upsert(
        &f.db,
        "projects",
        f.project["id"].as_str().unwrap(),
        "",
        &f.project,
    )
    .unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let resources = f.resources();
    assert!(!resources.is_empty());
    f.db.execute("DELETE FROM outbox", []).unwrap();
    for mut resource in resources {
        resource["access"] = json!({"mode":"suggest"});
        resource["files"] = json!([]);
        db::upsert(
            &f.db,
            "resources",
            resource["resourceId"].as_str().unwrap(),
            f.project["id"].as_str().unwrap(),
            &resource,
        )
        .unwrap();
    }
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(db::rows(
        &f.db,
        "SELECT json_object('source',source,'error',error) FROM errors",
        &[]
    )
    .unwrap()
    .is_empty());
    assert!(!db::rows(&f.db, "SELECT value FROM drafts", &[])
        .unwrap()
        .is_empty());
    assert!(f.outbox().is_empty());
}

#[test]
fn disabled_categories_and_resource_restrictions_preserve_local_candidates() {
    let mut f = fixture("publish");
    native_memory(&f, "Saved learning\n");
    f.project["sharing"]["memory"] = json!(false);
    db::upsert(
        &f.db,
        "projects",
        f.project["id"].as_str().unwrap(),
        "",
        &f.project,
    )
    .unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
    assert!(db::rows(&f.db, "SELECT value FROM drafts", &[])
        .unwrap()
        .is_empty());
    f.project["sharing"]["memory"] = json!(true);
    db::upsert(
        &f.db,
        "projects",
        f.project["id"].as_str().unwrap(),
        "",
        &f.project,
    )
    .unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let change = queued(&f);
    let mut restricted = change["value"]["resource"].clone();
    restricted["projectId"] = f.project["id"].clone();
    restricted["revision"] = json!(1);
    restricted["access"] = json!({"mode":"read"});
    db::upsert(
        &f.db,
        "resources",
        restricted["resourceId"].as_str().unwrap(),
        f.project["id"].as_str().unwrap(),
        &restricted,
    )
    .unwrap();
    f.db.execute("DELETE FROM outbox", []).unwrap();
    native_memory(&f, "Restricted local update\n");
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(
        f.outbox().is_empty(),
        "collection publishing rights must not override a file restriction"
    );
}

#[test]
fn draft_reviews_preserve_executable_and_binary_manifest_metadata() {
    let f = fixture("owner");
    let id = uuid::Uuid::new_v4().to_string();
    let project = f.project["id"].as_str().unwrap();
    let original = json!({"resourceId":id,"projectId":project,"kind":"skill","source":"shared","logicalPath":"example","title":"Example","revision":3,"owner":db::get(&f.db,"user").unwrap(),"deleted":false,"files":[{"path":"run.sh","hash":db::blob(b"echo hello\n").unwrap(),"size":11,"executable":false},{"path":"literal.txt","hash":db::blob(b"Binary asset").unwrap(),"size":12,"executable":false},{"path":"asset.bin","hash":db::blob(&[255,254]).unwrap(),"size":2,"executable":false}]});
    db::upsert(&f.db, "resources", &id, project, &original).unwrap();
    let mut edited = original.clone();
    edited["files"][0]["executable"] = json!(true);
    let draft = governance::capture(&f.db, &f.project, &edited, &json!([])).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let detail = runtime
        .block_on(governance::governance_command(
            "draft".into(),
            json!({"projectId":project,"id":draft}),
        ))
        .unwrap();
    assert_eq!(detail["baseRevision"], 3);
    assert_eq!(detail["beforeManifest"][0]["executable"], false);
    assert_eq!(detail["manifest"][0]["executable"], true);
    assert_eq!(detail["before"], detail["files"]);
    for key in ["manifest", "beforeManifest"] {
        assert_eq!(detail[key][1]["binary"], false);
        assert_eq!(detail[key][2]["binary"], true);
    }
}

#[test]
fn owners_submit_memory_directly_and_legacy_pending_requests_finish_without_self_review() {
    let f = fixture("owner");
    let resource = json!({"resourceId":uuid::Uuid::new_v4().to_string(),"kind":"memory","source":"claude","logicalPath":"claude/MEMORY.md","title":"Learning","deleted":false,"files":[{"path":"content.md","hash":db::blob(b"Saved learning\n").unwrap(),"size":15,"executable":false}]});
    let id = governance::capture(&f.db, &f.project, &resource, &json!([])).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let input = json!({"projectId":f.project["id"],"id":id});
    let detail = runtime
        .block_on(governance::governance_command(
            "draft".into(),
            input.clone(),
        ))
        .unwrap();
    assert_eq!(detail["canPublish"], true);
    assert_eq!(
        runtime
            .block_on(governance::governance_command("submit-draft".into(), input))
            .unwrap()["status"],
        "queued"
    );
    let change = queued(&f);
    let owner = db::get(&f.db, "user").unwrap();
    let request = json!({"id":change["id"],"projectId":f.project["id"],"resourceId":change["value"]["resource"]["resourceId"],"status":"pending","author":owner,"canReview":true,"previewHash":"prepared-version"});
    context_sharing::complete(&f.db, &change, &json!({"proposal":request})).unwrap();
    let catalog = json!({"requests":[request],"policyRevision":1});
    assert_eq!(
        context_sharing::pending_publications(&f.db, owner.as_str().unwrap(), &f.project, &catalog)
            .unwrap()
            .len(),
        1
    );
    for variant in [
        "memory-conflict",
        "other-author",
        "cannot-review",
        "already-decided",
        "sharing-paused",
        "source-waiting",
    ] {
        let mut catalog = catalog.clone();
        let mut project = f.project.clone();
        match variant {
            "memory-conflict" => catalog["requests"][0]["decisionKind"] = json!("memory_conflict"),
            "other-author" => catalog["requests"][0]["author"] = json!("teammate"),
            "cannot-review" => catalog["requests"][0]["canReview"] = json!(false),
            "already-decided" => catalog["requests"][0]["status"] = json!("rejected"),
            "source-waiting" => {
                project["sources"] = json!([{"id":"waiting","firstSyncWaiting":true}])
            }
            _ => project["sharing"]["memory"] = json!(false),
        }
        assert!(
            context_sharing::pending_publications(
                &f.db,
                owner.as_str().unwrap(),
                &project,
                &catalog
            )
            .unwrap()
            .is_empty(),
            "{variant}"
        );
    }
    let mut approved = catalog["requests"][0].clone();
    approved["status"] = json!("approved");
    governance::reconcile_requests(&f.db, f.project["id"].as_str().unwrap(), &json!([approved]))
        .unwrap();
    assert_eq!(
        db::rows(&f.db, "SELECT value FROM drafts WHERE id=?", &[&id]).unwrap()[0]["status"],
        "published"
    );
    let mut edit = resource.clone();
    edit["files"][0]["hash"] = json!(db::blob(b"New learning\n").unwrap());
    assert_eq!(
        context_sharing::publication_resource(&f.db, f.project["id"].as_str().unwrap(), &edit)
            .unwrap()["resourceId"],
        change["value"]["resource"]["resourceId"]
    );
}

#[test]
fn settled_memory_receipt_records_the_owner_choice_and_checks_its_request() {
    let f = fixture("owner");
    let (project, source, _) = source_project(&f);
    let resource = source_memory(&source);
    let draft = governance::capture(&f.db, &project, &resource, &json!([])).unwrap();
    context_sharing::queue(&f.db, &project, &draft).unwrap();
    let queued = queued(&f);
    let mut accepted = queued["value"]["resource"].clone();
    accepted["projectId"] = f.project["id"].clone();
    accepted["revision"] = json!(2);
    let mut receipt = json!({"event":{"resource":accepted,"conflicts":[]},"memoryDecision":{"requestId":queued["id"],"status":"rejected"}});
    for (status, expected) in [("rejected", "rejected"), ("approved", "published")] {
        receipt["memoryDecision"]["status"] = json!(status);
        context_sharing::complete(&f.db, &queued, &receipt).unwrap();
        assert_eq!(
            db::rows(&f.db, "SELECT value FROM drafts WHERE id=?", &[&draft]).unwrap()[0]["status"],
            expected
        );
    }
    receipt["event"]["resource"]["deleted"] = json!(true);
    receipt["event"]["resource"]["files"] = json!([]);
    assert!(context_sharing::complete(&f.db, &queued, &receipt).is_err());
    receipt["memoryDecision"]["status"] = json!("rejected");
    context_sharing::complete(&f.db, &queued, &receipt).unwrap();
    assert_eq!(f.resources()[0]["deleted"], true);
    receipt["memoryDecision"]["requestId"] = json!("other");
    assert!(context_sharing::complete(&f.db, &queued, &receipt).is_err());
}

#[test]
fn plugin_retries_keep_frozen_context_queues_eligible_without_unblocking_legacy_uploads() {
    let f = fixture("owner");
    fs::write(f.root.join("AGENTS.md"), "Frozen instructions\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let frozen = queued(&f);
    assert_eq!(frozen["path"], context_sharing::QUEUE_PATH);
    let original = f.outbox();
    let legacy_id = uuid::Uuid::new_v4().to_string();
    let mut legacy = frozen["value"].clone();
    legacy["id"] = json!(legacy_id);
    f.db.execute(
        "INSERT INTO outbox VALUES(?,?,?,?,NULL)",
        rusqlite::params![
            legacy_id,
            f.project["id"].as_str(),
            format!("{}-other", context_sharing::QUEUE_PATH),
            legacy.to_string()
        ],
    )
    .unwrap();
    governance::block_legacy_retry(&f.db, &f.project).unwrap();
    let errors = db::rows(
        &f.db,
        "SELECT json_object('id',id,'error',error) FROM outbox ORDER BY rowid",
        &[],
    )
    .unwrap();
    assert_eq!(errors[0]["id"], frozen["id"]);
    assert_eq!(errors[0]["error"], Value::Null);
    assert!(errors[1]["error"].as_str().unwrap().starts_with("409:"));
    assert_eq!(f.outbox()[0], original[0]);
    context_sharing::check_upload_eligibility(&f.db, &frozen).unwrap();
}

#[test]
fn ignored_frozen_instructions_stop_before_upload_and_preserve_the_exact_queue() {
    let f = fixture("owner");
    db::set(&f.db, "config", &json!({"apiUrl":"invalid-fixture-origin"})).unwrap();
    assert!(std::process::Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(&f.root)
        .status()
        .unwrap()
        .success());
    fs::write(f.root.join("AGENTS.md"), "Frozen original source\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let frozen = queued(&f);
    let before = db::rows(
        &f.db,
        "SELECT json_object('id',id,'raw',value) FROM outbox",
        &[],
    )
    .unwrap();
    let drafts = db::rows(&f.db, "SELECT value FROM drafts", &[]).unwrap();
    fs::write(f.root.join("AGENTS.md"), "Later private source\n").unwrap();
    fs::write(f.root.join(".gitignore"), "AGENTS.md\n").unwrap();
    let owner = db::get(&f.db, "user").unwrap();
    let error = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(context_sharing::upload(
            &f.db,
            owner.as_str().unwrap(),
            &frozen,
        ))
        .unwrap_err();
    assert!(
        error.starts_with("409: Queued instruction is now ignored"),
        "{error}"
    );
    assert_eq!(
        db::rows(
            &f.db,
            "SELECT json_object('id',id,'raw',value) FROM outbox",
            &[]
        )
        .unwrap(),
        before
    );
    assert_eq!(
        db::rows(&f.db, "SELECT value FROM drafts", &[]).unwrap(),
        drafts
    );
    assert_eq!(
        fs::read_to_string(f.root.join("AGENTS.md")).unwrap(),
        "Later private source\n"
    );
    let mut selected = frozen;
    selected["path"] = json!(crate::selective_sharing::QUEUE_PATH);
    context_sharing::check_upload_eligibility(&f.db, &selected).unwrap();
}

#[test]
fn queued_instruction_eligibility_uses_its_frozen_resource_instead_of_the_latest_draft() {
    let f = fixture("owner");
    assert!(std::process::Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(&f.root)
        .status()
        .unwrap()
        .success());
    fs::write(f.root.join("CLAUDE.md"), "Frozen allowed source\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let frozen = queued(&f);
    let project = f.project["id"].as_str().unwrap();
    let draft_id = frozen["value"]["contextDraft"].as_str().unwrap();
    let mut newer = db::rows(&f.db, "SELECT value FROM drafts WHERE id=?", &[&draft_id])
        .unwrap()
        .remove(0);
    let newer_id = uuid::Uuid::new_v4().to_string();
    newer["id"] = json!(newer_id);
    newer["resource"]["logicalPath"] = json!("instructions/AGENTS.md");
    newer["updatedAt"] = json!("9999-01-01T00:00:00Z");
    db::upsert(&f.db, "drafts", &newer_id, project, &newer).unwrap();
    fs::write(f.root.join("AGENTS.md"), "Newer ignored source\n").unwrap();
    fs::write(f.root.join(".gitignore"), "AGENTS.md\n").unwrap();
    assert_eq!(
        governance::latest_draft(
            &f.db,
            project,
            frozen["value"]["resource"]["resourceId"].as_str().unwrap()
        )
        .unwrap()
        .unwrap()["id"],
        newer_id
    );
    context_sharing::check_upload_eligibility(&f.db, &frozen).unwrap();
    fs::write(f.root.join(".gitignore"), "CLAUDE.md\n").unwrap();
    assert!(context_sharing::check_upload_eligibility(&f.db, &frozen).is_err());
    assert_eq!(queued(&f), frozen);
}

fn saved_draft(db: &rusqlite::Connection, id: &Value) -> Value {
    db::rows(db, "SELECT value FROM drafts WHERE id=?", &[&id.as_str()])
        .unwrap()
        .remove(0)
}

#[test]
fn replaced_learned_memory_cannot_send_its_blobs_or_publish_a_scheduled_snapshot() {
    let f = fixture("owner");
    let file = native_memory(&f, "First memory\n");
    indexer::scan(&f.db, &f.project).unwrap();
    let first = queued(&f);
    assert!(crate::memory_upload::current(&f.db, &first).unwrap());
    fs::write(&file, "Replacement\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let replacement = queued(&f);
    assert_ne!(replacement["id"], first["id"]);
    let old = saved_draft(&f.db, &first["value"]["contextDraft"]);
    assert_eq!(old["status"], "dismissed");
    assert_eq!(
        old["retiredMemoryUploads"][first["id"].as_str().unwrap()]["change"],
        first["value"]
    );
    assert_eq!(
        db::blob_read(
            replacement["value"]["resource"]["files"][0]["hash"]
                .as_str()
                .unwrap()
        )
        .unwrap(),
        b"Replacement\n"
    );
    let runtime = tokio::runtime::Runtime::new().unwrap();
    // Any actual blob or push request using this deliberately wrong owner fails.
    runtime
        .block_on(context_sharing::upload(&f.db, "no network access", &first))
        .unwrap();
    assert!(runtime
        .block_on(context_sharing::share(
            &f.db,
            "no network access",
            "https://example.invalid",
            &first,
            crate::memory_upload_review::MemoryPush::Legacy
        ))
        .unwrap()
        .is_none());
    assert_eq!(queued(&f), replacement);
    assert!(crate::memory_upload::begin_dispatch(&f.db, &replacement).unwrap());
    publish(&f, &replacement, 1);
    assert!(f.outbox().is_empty());
}

#[test]
fn legacy_rejected_memory_is_repaired_once_and_respects_current_sharing() {
    let f = fixture("owner");
    let file = native_memory(&f, "Legacy frozen memory\n");
    indexer::scan(&f.db, &f.project).unwrap();
    let old = queued(&f);
    let project = f.project["id"].as_str().unwrap();
    let id = old["id"].as_str().unwrap();
    let draft_id = old["value"]["contextDraft"].as_str().unwrap();
    f.db.execute(
        "UPDATE drafts SET value=json_remove(value,'$.unsentMemory') WHERE id=?",
        [draft_id],
    )
    .unwrap();
    f.db.execute(
        "UPDATE outbox SET error='503: Memory consolidation pending: jev_context_limit' WHERE id=?",
        [id],
    )
    .unwrap();
    // Construct the persisted 0.3.26 shape: replacement exists, old request
    // remains queued and the dismissed draft has no new lifecycle metadata.
    let mut successor = saved_draft(&f.db, &json!(draft_id));
    successor["id"] = json!(uuid::Uuid::new_v4().to_string());
    successor["submission"] = Value::Null;
    successor["requestId"] = Value::Null;
    successor["automaticSharing"] = json!(true);
    successor["updatedAt"] = json!("2099-01-01T00:00:00Z");
    fs::write(file, "Successor bytes\n").unwrap();
    successor["resource"]["files"][0]["hash"] = json!(db::blob(b"Successor bytes\n").unwrap());
    successor["resource"]["files"][0]["size"] = json!(16);
    db::upsert(
        &f.db,
        "drafts",
        successor["id"].as_str().unwrap(),
        project,
        &successor,
    )
    .unwrap();
    f.db.execute("UPDATE drafts SET value=json_set(value,'$.status','dismissed','$.dismissalReason','source_replaced') WHERE id=?",[draft_id]).unwrap();
    f.db.execute(
        "INSERT INTO outbox VALUES('unrelated','other','/v2/sync/push','{}',NULL)",
        [],
    )
    .unwrap();
    let mut paused = f.project.clone();
    paused["sharing"]["memory"] = json!(false);
    let reopened = db::open().unwrap();
    for _ in 0..2 {
        crate::memory_upload::reconcile(&reopened, project).unwrap();
        context_sharing::queue_waiting(&reopened, &paused).unwrap();
    }
    assert_eq!(f.outbox(), [json!({})]);
    let old_draft = saved_draft(&reopened, &json!(draft_id));
    assert_eq!(
        old_draft["retiredMemoryUploads"][id]["change"],
        old["value"]
    );
    assert_eq!(old_draft["retiredMemoryUploads"][id]["status"], "retired");
    let again = db::open().unwrap();
    for _ in 0..2 {
        context_sharing::queue_waiting(&again, &f.project).unwrap();
    }
    let next = db::rows(
        &again,
        "SELECT value FROM outbox WHERE project=?",
        &[&project],
    )
    .unwrap();
    assert_eq!(next.len(), 1);
    assert_ne!(next[0]["id"], old["id"]);
    assert_eq!(next[0]["resource"]["files"], successor["resource"]["files"]);
}

#[test]
fn lost_memory_response_gates_only_its_successor_until_review_or_a_matching_approval() {
    let f = fixture("owner");
    let project = f.project["id"].as_str().unwrap();
    let file = native_memory(&f, "Original\n");
    indexer::scan(&f.db, &f.project).unwrap();
    let old = queued(&f);
    assert!(crate::memory_upload::begin_dispatch(&f.db, &old).unwrap());
    fs::write(&file, "Replacement\n").unwrap();
    fs::write(f.root.join("AGENTS.md"), "Independent instruction\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let queued_rows = f.outbox();
    assert_eq!(queued_rows.len(), 1);
    assert!(governance::protected(&queued_rows[0]["resource"]));
    let local_id =
        saved_draft(&f.db, &old["value"]["contextDraft"])["resource"]["resourceId"].clone();
    let next = governance::latest_draft(&f.db, project, local_id.as_str().unwrap())
        .unwrap()
        .unwrap();
    let review = json!({"reviewedFiles":next["resource"]["files"],"reviewedRevision":0});
    assert!(crate::memory_upload::allow_reviewed(&f.db, project, &next, &review).is_err());
    governance::reconcile_request_page(&f.db, project, &json!([]), true).unwrap();
    assert!(crate::memory_upload::allow_reviewed(&f.db, project, &next, &json!({})).is_err());
    let request = json!({"id":old["id"],"projectId":project,"resourceId":old["value"]["resource"]["resourceId"],"status":"pending"});
    governance::reconcile_requests(&f.db, project, &json!([request])).unwrap();
    assert!(crate::memory_upload::allow_reviewed(&f.db, project, &next, &review).is_err());
    assert_eq!(
        saved_draft(&f.db, &old["value"]["contextDraft"])["status"],
        "dismissed"
    );
    let mut closed = request;
    closed["status"] = json!("rejected");
    governance::reconcile_requests(&f.db, project, &json!([closed])).unwrap();
    assert!(
        crate::memory_upload::unsettled(&f.db, project, &old["value"]["resource"])
            .unwrap()
            .is_empty()
    );
}

#[test]
fn late_memory_receipt_settles_its_own_request_after_a_b_a_content_reuse() {
    let f = fixture("owner");
    let project = f.project["id"].as_str().unwrap();
    let path = native_memory(&f, "A\n");
    indexer::scan(&f.db, &f.project).unwrap();
    let original = queued(&f);
    assert!(crate::memory_upload::begin_dispatch(&f.db, &original).unwrap());
    fs::write(&path, "B\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    fs::write(&path, "A\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let draft_id = &original["value"]["contextDraft"];
    let next = saved_draft(&f.db, draft_id);
    assert_eq!(next["status"], "local");
    // The reviews page invokes these two native commands with the observed
    // files and revision. Simulate the remote version delivered by a full pull.
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let scope = json!({"projectId":project,"id":draft_id});
    let mut remote = original["value"]["resource"].clone();
    remote["projectId"] = json!(project);
    remote["revision"] = json!(7);
    remote["files"][0]["hash"] = json!(db::blob(b"Remote memory\n").unwrap());
    remote["files"][0]["size"] = json!(14);
    sync::apply_event(&f.db, &json!({"resource":remote,"conflicts":[]})).unwrap();
    governance::reconcile_request_page(&f.db, project, &json!([]), true).unwrap();
    let preview = runtime
        .block_on(governance::governance_command(
            "draft".into(),
            scope.clone(),
        ))
        .unwrap();
    assert_eq!(preview["before"]["content.md"], "Remote memory\n");
    assert_eq!(preview["files"]["content.md"], "A\n");
    let mut reviewed = scope;
    reviewed["reviewedFiles"] = preview["draft"]["resource"]["files"].clone();
    reviewed["reviewedRevision"] = json!(6);
    assert!(runtime
        .block_on(governance::governance_command(
            "submit-draft".into(),
            reviewed.clone()
        ))
        .is_err());
    // An interrupted save must leave the predecessor held even when updating
    // this newer generation and its archived predecessor touches the same row.
    reviewed["reviewedRevision"] = preview["baseRevision"].clone();
    f.db.execute_batch("CREATE TRIGGER interrupt_review BEFORE UPDATE ON drafts WHEN json_extract(NEW.value,'$.baseRevision')=7 BEGIN SELECT RAISE(ABORT,'interrupted review'); END").unwrap();
    assert!(runtime
        .block_on(governance::governance_command(
            "submit-draft".into(),
            reviewed.clone()
        ))
        .is_err());
    assert_eq!(
        crate::memory_upload::unsettled(&f.db, project, &original["value"]["resource"]).unwrap()[0]
            ["status"],
        "checked"
    );
    f.db.execute_batch("DROP TRIGGER interrupt_review").unwrap();

    let result = runtime
        .block_on(governance::governance_command(
            "submit-draft".into(),
            reviewed,
        ))
        .unwrap();
    assert_eq!(result["status"], "queued");
    let new = queued(&f);
    assert_eq!(new["value"]["baseRevision"], 7);
    assert_ne!(new["id"], original["id"]);
    assert_eq!(new["value"]["contextDraft"], *draft_id);
    publish(&f, &original, 1);
    let current = saved_draft(&f.db, draft_id);
    assert_eq!(current["requestId"], new["id"]);
    assert_eq!(current["status"], "local");
    assert_eq!(
        current["retiredMemoryUploads"][original["id"].as_str().unwrap()]["status"],
        "published"
    );
    assert_eq!(queued(&f), new);
}

#[test]
fn replaced_pending_memory_approval_stays_remote_and_never_enters_self_approval() {
    let f = fixture("owner");
    let path = native_memory(&f, "Proposed version\n");
    indexer::scan(&f.db, &f.project).unwrap();
    let old = queued(&f);
    let owner = db::get(&f.db, "user").unwrap();
    let request = json!({"id":old["id"],"resourceId":old["value"]["resource"]["resourceId"],"projectId":f.project["id"],"status":"pending","canReview":true,"author":owner});
    context_sharing::complete(&f.db, &old, &json!({"proposal":request})).unwrap();
    f.db.execute("DELETE FROM outbox WHERE id=?", [old["id"].as_str()])
        .unwrap();
    fs::write(path, "Newer local version\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
    let catalog = json!({"requests":[request]});
    assert!(context_sharing::pending_publications(
        &f.db,
        owner.as_str().unwrap(),
        &f.project,
        &catalog
    )
    .unwrap()
    .is_empty());
    let mut closed = request;
    closed["status"] = json!("rejected");
    governance::reconcile_requests(&f.db, f.project["id"].as_str().unwrap(), &json!([closed]))
        .unwrap();
    context_sharing::queue_waiting(&f.db, &f.project).unwrap();
    let next = queued(&f);
    assert_ne!(next["id"], old["id"]);
    assert_eq!(
        db::blob_read(
            next["value"]["resource"]["files"][0]["hash"]
                .as_str()
                .unwrap()
        )
        .unwrap(),
        b"Newer local version\n"
    );
}

#[test]
fn late_definitive_rejection_releases_the_current_memory_after_refresh() {
    let f = fixture("owner");
    let path = native_memory(&f, "Original request\n");
    indexer::scan(&f.db, &f.project).unwrap();
    let original = queued(&f);
    assert!(crate::memory_upload::begin_dispatch(&f.db, &original).unwrap());
    fs::write(path, "Waiting successor\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
    sync::record_upload_failure(&f.db, &original, "503: Service unavailable").unwrap();
    context_sharing::queue_waiting(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
    sync::record_upload_failure(
        &f.db,
        &original,
        "503: Memory consolidation pending: jev_context_limit",
    )
    .unwrap();
    context_sharing::queue_waiting(&f.db, &f.project).unwrap();
    let next = queued(&f);
    assert_ne!(original["id"], next["id"]);
    assert_eq!(
        db::blob_read(
            next["value"]["resource"]["files"][0]["hash"]
                .as_str()
                .unwrap()
        )
        .unwrap(),
        b"Waiting successor\n"
    );
}

#[test]
fn old_inline_memory_suggestion_preserves_its_publication_id_across_a_b_a() {
    let f = fixture("suggest");
    let project = f.project["id"].as_str().unwrap();
    let path = native_memory(&f, "A\n");
    indexer::scan(&f.db, &f.project).unwrap();
    let first = queued(&f);
    // Older promotion IDs came from the first draft. Use one that deliberately
    // differs from today's deterministic (project, local resource) fallback.
    let target = uuid::Uuid::new_v4().to_string();
    let mut old = saved_draft(&f.db, &first["value"]["contextDraft"]);
    old["submission"]["resource"]["resourceId"] = json!(target);
    old.as_object_mut().unwrap().remove("unsentMemory");
    db::upsert(&f.db, "drafts", old["id"].as_str().unwrap(), project, &old).unwrap();
    f.db.execute("DELETE FROM outbox WHERE id=?", [first["id"].as_str()])
        .unwrap();
    fs::write(&path, "B\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    fs::write(&path, "A\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
    let latest = saved_draft(&f.db, &old["id"]);
    let retained = &latest["retiredMemoryUploads"][first["id"].as_str().unwrap()];
    assert_eq!(retained["change"], old["submission"]);
    assert_eq!(retained["status"], "unknown");
    assert_eq!(
        context_sharing::publication_id(&f.db, project, &latest["resource"]).unwrap(),
        target
    );
    let proposal =
        json!({"id":first["id"],"resourceId":target,"projectId":project,"status":"pending"});
    governance::reconcile_request_page(&f.db, project, &json!([proposal]), true).unwrap();
    assert_eq!(saved_draft(&f.db, &old["id"])["status"], "local");
    assert!(f.outbox().is_empty());
}

#[test]
fn retained_memory_suggestion_stays_held_across_acknowledgment_and_governed_pulls() {
    let f = fixture("suggest");
    let project = f.project["id"].as_str().unwrap();
    let path = native_memory(&f, "Private proposed wording\n");
    indexer::scan(&f.db, &f.project).unwrap();
    let row = queued(&f);
    let draft_id = &row["value"]["contextDraft"];
    let request_id = row["id"].as_str().unwrap();
    let original = saved_draft(&f.db, draft_id);
    let owner = db::get(&f.db, "user").unwrap();
    let held = json!({"id":request_id,"projectId":project,"resourceId":row["value"]["resource"]["resourceId"],
        "type":"change","decisionKind":"memory_conflict","status":"rejected","retained":true,"author":owner});
    for (key, wrong) in [
        ("author", "someone else"),
        ("resourceId", "another target"),
        ("projectId", "another project"),
        ("id", "another request"),
        ("decisionKind", "another decision"),
        ("type", "access"),
    ] {
        let mut mismatched = held.clone();
        mismatched[key] = json!(wrong);
        assert!(context_sharing::complete(&f.db, &row, &json!({"proposal":mismatched})).is_err());
        governance::reconcile_request_page(&f.db, project, &json!([mismatched]), true).unwrap();
        assert_eq!(saved_draft(&f.db, draft_id), original);
    }
    context_sharing::complete(&f.db, &row, &json!({"proposal":held})).unwrap();
    assert_eq!(saved_draft(&f.db, draft_id)["status"], "held");
    governance::reconcile_request_page(&f.db, project, &json!([held]), true).unwrap();
    let local = saved_draft(&f.db, draft_id);
    assert_eq!(local["status"], "held");
    assert_eq!(local["submission"], original["submission"]);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "Private proposed wording\n"
    );
    f.db.execute("DELETE FROM outbox WHERE id=?", [request_id])
        .unwrap();
    assert_eq!(
        context_sharing::queue(&f.db, &f.project, draft_id.as_str().unwrap()).unwrap()["status"],
        "held"
    );
    assert!(f.outbox().is_empty());

    // A delayed response can belong to a replaced upload. Settle that exact
    // historical submission while leaving the active successor untouched.
    let mut successor = original.clone();
    successor["requestId"] = json!("next submission");
    successor["retiredMemoryUploads"][request_id] =
        json!({"status":"pending","change":row["value"]});
    db::upsert(
        &f.db,
        "drafts",
        draft_id.as_str().unwrap(),
        project,
        &successor,
    )
    .unwrap();
    context_sharing::complete(&f.db, &row, &json!({"proposal":held})).unwrap();
    let local = saved_draft(&f.db, draft_id);
    assert_eq!(local["status"], successor["status"]);
    assert_eq!(local["retiredMemoryUploads"][request_id]["status"], "held");
    for (server, expected) in [("pending", "proposed"), ("rejected", "rejected")] {
        let ordinary = json!({"id":request_id,"projectId":project,"resourceId":row["value"]["resource"]["resourceId"],"status":server});
        db::upsert(
            &f.db,
            "drafts",
            draft_id.as_str().unwrap(),
            project,
            &original,
        )
        .unwrap();
        context_sharing::complete(&f.db, &row, &json!({"proposal":ordinary})).unwrap();
        assert_eq!(saved_draft(&f.db, draft_id)["status"], expected);
        governance::reconcile_request_page(&f.db, project, &json!([ordinary]), true).unwrap();
        assert_eq!(saved_draft(&f.db, draft_id)["status"], expected);
    }
}

#[test]
fn upgrading_a_lost_inline_suggestion_holds_its_already_frozen_successor() {
    let f = fixture("suggest");
    let project = f.project["id"].as_str().unwrap();
    let path = native_memory(&f, "Earlier memory\n");
    indexer::scan(&f.db, &f.project).unwrap();
    let first = queued(&f);
    let mut earlier = saved_draft(&f.db, &first["value"]["contextDraft"]);
    f.db.execute("DELETE FROM outbox WHERE id=?", [first["id"].as_str()])
        .unwrap();
    // Temporarily omit the old frozen data while obtaining a genuine second
    // queue row. Then restore the exact layout an older desktop could leave.
    f.db.execute(
        "UPDATE drafts SET value=json_remove(value,'$.submission','$.requestId') WHERE id=?",
        [earlier["id"].as_str()],
    )
    .unwrap();
    fs::write(&path, "Newer memory\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let second = queued(&f);
    earlier["status"] = json!("dismissed");
    earlier["dismissalReason"] = json!("source_replaced");
    earlier.as_object_mut().unwrap().remove("unsentMemory");
    db::upsert(
        &f.db,
        "drafts",
        earlier["id"].as_str().unwrap(),
        project,
        &earlier,
    )
    .unwrap();
    f.db.execute(
        "UPDATE drafts SET value=json_remove(value,'$.unsentMemory') WHERE id=?",
        [second["value"]["contextDraft"].as_str()],
    )
    .unwrap();
    // Startup repair must hold B even if an old worker already selected B.
    crate::memory_upload::reconcile(&f.db, project).unwrap();
    assert!(!crate::memory_upload::begin_dispatch(&f.db, &second).unwrap());
    let draft = saved_draft(&f.db, &second["value"]["contextDraft"]);
    let held = &draft["retiredMemoryUploads"][second["id"].as_str().unwrap()];
    assert_eq!(held["status"], "unknown");
    assert_eq!(held["change"], second["value"]);
    assert_eq!(
        draft["resource"]["files"],
        second["value"]["resource"]["files"]
    );
    assert!(draft["requestId"].is_null());
    let proposal = json!({"id":first["id"],"resourceId":first["value"]["resource"]["resourceId"],"projectId":project,"status":"pending"});
    governance::reconcile_request_page(&f.db, project, &json!([proposal]), true).unwrap();
    context_sharing::queue_waiting(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
    assert_eq!(
        saved_draft(&f.db, &second["value"]["contextDraft"])["retiredMemoryUploads"]
            [second["id"].as_str().unwrap()]["status"],
        "checked"
    );
}

#[tokio::test]
async fn manual_memory_suggestion_freezes_the_reviewed_base_and_route_before_network() {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    let mut f = fixture("suggest");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let owner = db::get(&f.db, "user").unwrap();
    db::set(&f.db, "config", &json!({"apiUrl":origin})).unwrap();
    crate::test_support::install_memory_keychain();
    crate::auth::test_session(&json!({"user":{"id":owner},"access_token":"local-test","refresh_token":"local-refresh","expires_at":chrono::Utc::now().timestamp()+3600})).unwrap();
    f.db = db::open().unwrap();
    let project = f.project["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", project, "", &f.project).unwrap();
    db::set(
        &f.db,
        &format!("governance:{project}"),
        &json!({"access":{"memory":{"create":"suggest"}}}),
    )
    .unwrap();
    let resource = source_memory(&uuid::Uuid::new_v4().to_string());
    let mut resource = resource;
    resource.as_object_mut().unwrap().remove("sourceId");
    let draft = governance::capture(&f.db, &f.project, &resource, &json!([])).unwrap();
    let wire_target = context_sharing::publication_id(&f.db, project, &resource).unwrap();
    let mut accepted = context_sharing::publication_resource(&f.db, project, &resource).unwrap();
    accepted["projectId"] = json!(project);
    accepted["revision"] = json!(4);
    accepted["access"] = json!({"mode":"suggest"});
    db::upsert(&f.db, "resources", &wire_target, project, &accepted).unwrap();
    let observed = tokio::spawn(async move {
        let mut routes = Vec::new();
        let mut submission = Value::Null;
        for _ in 0..2 {
            let (stream, _) = listener.accept().await.unwrap();
            let mut io = BufReader::new(stream);
            let mut line = String::new();
            io.read_line(&mut line).await.unwrap();
            routes.push(line.trim().to_owned());
            let mut length = 0;
            loop {
                line.clear();
                io.read_line(&mut line).await.unwrap();
                if line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':') {
                    if name.eq_ignore_ascii_case("content-length") {
                        length = value.trim().parse().unwrap();
                    }
                }
            }
            let mut data = vec![0; length];
            io.read_exact(&mut data).await.unwrap();
            let result = if routes.last().unwrap().starts_with("POST ") {
                submission =
                    serde_json::from_slice::<Value>(&data).unwrap()["input"]["change"].clone();
                let db = db::open().unwrap();
                let frozen = db::rows(
                    &db,
                    "SELECT value FROM outbox WHERE id=?",
                    &[&submission["id"].as_str()],
                )
                .unwrap()
                .remove(0);
                assert_eq!(frozen["reviewRequired"], true);
                assert_eq!(frozen["resource"], submission["resource"]);
                assert!(db.is_autocommit());
                json!({"status":"pending","id":submission["id"],"projectId":submission["projectId"],"resourceId":submission["resource"]["resourceId"]})
            } else {
                json!({})
            };
            let body = result.to_string();
            let response=format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
            io.get_mut().write_all(response.as_bytes()).await.unwrap();
        }
        (routes, submission)
    });
    let result=governance::governance_command("submit-draft".into(),json!({"projectId":project,"id":draft,"reviewedFiles":resource["files"],"reviewedRevision":4})).await.unwrap();
    assert_eq!(result["status"], "pending");
    let (routes, sent) = observed.await.unwrap();
    assert!(routes[0].starts_with("PUT /v2/blobs/"));
    assert_eq!(routes[1], "POST /v2/governance/action HTTP/1.1");
    assert_eq!(sent["baseRevision"], 4);
    assert!(sent.get("reviewRequired").is_none());
    assert!(f.outbox().is_empty());
    assert_eq!(saved_draft(&f.db, &json!(draft))["status"], "proposed");
}

#[test]
fn late_owner_approval_holds_the_replaced_request_after_content_id_reuse() {
    let f = fixture("owner");
    let project = f.project["id"].as_str().unwrap();
    let path = native_memory(&f, "A\n");
    indexer::scan(&f.db, &f.project).unwrap();
    let first = queued(&f);
    assert!(crate::memory_upload::begin_dispatch(&f.db, &first).unwrap());
    fs::write(&path, "B\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    fs::write(&path, "A\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let draft_id = &first["value"]["contextDraft"];
    let before = saved_draft(&f.db, draft_id);
    let id = first["id"].as_str().unwrap();
    assert_eq!(before["status"], "local");
    assert_ne!(before["requestId"], first["id"]);
    assert_eq!(before["retiredMemoryUploads"][id]["status"], "unknown");
    let request = json!({"id":id,"projectId":project,"resourceId":first["value"]["resource"]["resourceId"],"decisionKind":"memory_conflict","status":"pending"});
    crate::memory_upload_review::record_pending(
        &f.db,
        &first,
        &json!({"status":"approval_required","request":request}),
    )
    .unwrap();
    // A later pull can omit this review, for example while permissions change.
    governance::reconcile_request_page(&f.db, project, &json!([]), true).unwrap();
    let after = saved_draft(&f.db, draft_id);
    assert_eq!(after["retiredMemoryUploads"][id]["status"], "pending");
    assert_eq!(after["retiredMemoryUploads"][id]["change"], first["value"]);
    assert_eq!(after["status"], "local");
    assert_eq!(after["resource"], before["resource"]);
    assert_eq!(after["requestId"], before["requestId"]);
    assert!(crate::memory_upload::allow_reviewed(
        &f.db,
        project,
        &after,
        &json!({"reviewedRevision":0,"reviewedFiles":after["resource"]["files"]})
    )
    .is_err());
    assert!(f.outbox().is_empty());
}

#[test]
fn member_memory_edits_wait_for_access_and_preserve_it_across_receipts() {
    let f = fixture("publish");
    let project = f.project["id"].as_str().unwrap();
    db::set(
        &f.db,
        &format!("governance:{project}"),
        &json!({
            "owner": false,
            "access": {
                "memory": {"mode": "publish", "create": "publish"},
                "instructions": {"mode": "publish", "create": "publish"},
                "skill": {"mode": "publish", "create": "publish"}
            }
        }),
    )
    .unwrap();
    let native = native_memory(&f, "Initial member learning\n");
    indexer::scan(&f.db, &f.project).unwrap();
    let first = queued(&f);
    assert_eq!(first["path"], context_sharing::QUEUE_PATH);

    publish(&f, &first, 1);
    assert!(f.outbox().is_empty());
    let stored = f.resources().remove(0);
    assert!(stored["access"].is_null());

    fs::write(&native, "Updated member learning\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());

    let mut accessible = stored.clone();
    accessible["access"] = json!({"mode": "publish", "create": "publish"});
    sync::apply_event(&f.db, &json!({"resource": accessible, "conflicts": []})).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let second = queued(&f);
    assert_eq!(second["path"], context_sharing::QUEUE_PATH);
    assert_eq!(second["value"]["baseRevision"], 1);
    assert_eq!(
        second["value"]["resource"]["resourceId"],
        first["value"]["resource"]["resourceId"]
    );

    publish(&f, &second, 2);
    let mut restricted = f.resources().remove(0);
    assert_eq!(restricted["access"]["mode"], "publish");
    restricted["access"] = json!({"mode": "read", "create": "publish"});
    sync::apply_event(&f.db, &json!({"resource": restricted, "conflicts": []})).unwrap();
    publish(&f, &second, 2);
    let after_push = f.resources().remove(0);
    assert_eq!(after_push["access"]["mode"], "read");

    fs::write(&native, "Edit after restriction\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
}

#[test]
fn member_add_only_memory_does_not_auto_queue_edits_after_first_publish() {
    let f = fixture("publish");
    let project = f.project["id"].as_str().unwrap();
    db::set(
        &f.db,
        &format!("governance:{project}"),
        &json!({
            "owner": false,
            "access": {
                "memory": {"mode": "hidden", "create": "publish"},
                "instructions": {"mode": "hidden", "create": "publish"},
                "skill": {"mode": "hidden", "create": "publish"}
            }
        }),
    )
    .unwrap();
    let native = native_memory(&f, "First add-only learning\n");
    indexer::scan(&f.db, &f.project).unwrap();
    let first = queued(&f);
    publish(&f, &first, 1);

    fs::write(&native, "Follow-up edit\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
}
