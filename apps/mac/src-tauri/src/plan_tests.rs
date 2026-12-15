use super::*;
use crate::plans;
use std::{
    collections::HashMap,
    io::Write,
    net::TcpListener,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

fn write_session(f: &Fixture, source: &str, id: &str, records: &[Value]) -> PathBuf {
    let directory = if source == "codex" {
        native::codex_home().unwrap().join("sessions")
    } else {
        native::claude_home().unwrap().join("projects/test")
    };
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join(if source == "codex" {
        format!("rollout-{id}.jsonl")
    } else {
        format!("{id}.jsonl")
    });
    let metadata = if source == "codex" {
        json!({"type":"session_meta","payload":{"id":id,"cwd":f.root,"cli_version":"0.159.2","history_mode":"legacy","source":"cli"}})
    } else {
        json!({"type":"user","cwd":f.root,"sessionId":id,"version":"2.1.286","message":{"role":"user","content":"Build this feature"}})
    };
    let records = std::iter::once(metadata)
        .chain(records.iter().cloned())
        .collect::<Vec<_>>();
    fs::write(&path, native::encode(&records)).unwrap();
    path
}

fn resources(f: &Fixture) -> Vec<Value> {
    f.resources()
        .into_iter()
        .filter(|r| r["kind"] == "plan")
        .collect()
}

fn session_project(f: &Fixture) -> Value {
    let mut project = f.project.clone();
    project["sharing"] = json!({"memory":false,"skill":false,"session":true,"plan":false});
    project
}

#[test]
fn negative_history_cache_skips_unchanged_unrelated_transcripts() {
    let f = Fixture::new();
    let project = session_project(&f);
    let mut paths = Vec::new();
    for tool in ["claude", "codex"] {
        let path = write_session(&f, tool, &uuid::Uuid::new_v4().to_string(), &[]);
        let bytes = fs::read_to_string(&path).unwrap().replace(
            f.root.to_str().unwrap(),
            f.root.with_file_name("outside").to_str().unwrap(),
        );
        fs::write(&path, &bytes).unwrap();
        if tool == "codex" {
            let compressed = path.with_extension("jsonl.zst");
            fs::write(
                &compressed,
                zstd::stream::encode_all(bytes.as_bytes(), 0).unwrap(),
            )
            .unwrap();
            paths.push((compressed, (0, 1)));
        }
        paths.push((path, if tool == "claude" { (1, 0) } else { (0, 1) }));
    }
    for _ in 0..2 {
        indexer::scan(&f.db, &project).unwrap();
        assert!(f.resources().is_empty());
        assert!(f.outbox().is_empty());
        for (path, expected) in &paths {
            assert_eq!(
                crate::history::read_counts(path),
                *expected,
                "{}",
                path.display()
            );
        }
    }
}

#[test]
fn negative_history_cache_rechecks_same_size_edits_with_newer_mtime() {
    use std::time::{Duration, UNIX_EPOCH};
    let f = Fixture::new();
    let project = session_project(&f);
    for tool in ["claude", "codex"] {
        let path = write_session(&f, tool, &uuid::Uuid::new_v4().to_string(), &[]);
        let related = fs::read_to_string(&path).unwrap();
        let unrelated = related.replace(
            f.root.to_str().unwrap(),
            f.root.with_file_name("outside").to_str().unwrap(),
        );
        assert_eq!(related.len(), unrelated.len());
        fs::write(&path, unrelated).unwrap();
        let file = fs::File::open(&path).unwrap();
        let before = UNIX_EPOCH + Duration::new(1_700_000_000, 10);
        let after = UNIX_EPOCH + Duration::new(1_700_000_000, 11);
        file.set_times(fs::FileTimes::new().set_modified(before))
            .unwrap();
        indexer::scan(&f.db, &project).unwrap();
        assert!(!f.resources().iter().any(|r| r["source"] == tool));
        fs::write(&path, related).unwrap();
        file.set_times(fs::FileTimes::new().set_modified(after))
            .unwrap();
        assert_eq!(file.metadata().unwrap().modified().unwrap(), after);
        indexer::scan(&f.db, &project).unwrap();
        assert_eq!(
            f.resources().iter().filter(|r| r["source"] == tool).count(),
            1
        );
    }
}

#[test]
fn negative_history_cache_keeps_related_sessions_on_repeated_scans() {
    let f = Fixture::new();
    let project = session_project(&f);
    for tool in ["claude", "codex"] {
        write_session(&f, tool, &uuid::Uuid::new_v4().to_string(), &[]);
    }
    indexer::scan(&f.db, &project).unwrap();
    let resources = f.resources();
    let outbox = f.outbox();
    assert_eq!(resources.len(), 2);
    indexer::scan(&f.db, &project).unwrap();
    assert_eq!(f.resources(), resources);
    assert_eq!(f.outbox(), outbox);
    let first = indexer::discover(&f.db, &project, "session").unwrap();
    let second = indexer::discover(&f.db, &project, "session").unwrap();
    assert_eq!(second.len(), 2);
    for (before, after) in first.iter().zip(&second) {
        assert_eq!(before["resource"], after["resource"]);
        assert_eq!(before["updatedAt"], after["updatedAt"]);
    }
}

#[test]
fn negative_history_cache_scopes_results_to_each_source() {
    let f = Fixture::new();
    let other = f.root.with_file_name("outside");
    fs::create_dir(&other).unwrap();
    let mut project = session_project(&f);
    project["sources"] = json!([
        {"id":"first","path":f.root}, {"id":"second","path":other}
    ]);
    for root in [&f.root, &other] {
        for tool in ["claude", "codex"] {
            let path = write_session(&f, tool, &uuid::Uuid::new_v4().to_string(), &[]);
            let bytes = fs::read_to_string(&path)
                .unwrap()
                .replace(f.root.to_str().unwrap(), root.to_str().unwrap());
            fs::write(path, bytes).unwrap();
        }
    }
    indexer::scan(&f.db, &project).unwrap();
    let first = f.resources();
    assert_eq!(first.len(), 4);
    indexer::scan(&f.db, &project).unwrap();
    assert_eq!(f.resources(), first);
    for source in ["first", "second"] {
        assert_eq!(first.iter().filter(|r| r["sourceId"] == source).count(), 2);
    }
}

#[test]
fn negative_history_cache_rechecks_changed_root_and_source() {
    let f = Fixture::new();
    let other = f.root.with_file_name("outside");
    fs::create_dir(&other).unwrap();
    let mut project = session_project(&f);
    let path = write_session(&f, "claude", &uuid::Uuid::new_v4().to_string(), &[]);
    let bytes = fs::read_to_string(&path)
        .unwrap()
        .replace(f.root.to_str().unwrap(), other.to_str().unwrap());
    fs::write(&path, bytes).unwrap();
    indexer::scan(&f.db, &project).unwrap();
    project["sourceId"] = json!("another-source");
    indexer::scan(&f.db, &project).unwrap();
    assert_eq!(crate::history::read_counts(&path), (2, 0));
    assert!(f.resources().is_empty());
    project["path"] = json!(other);
    indexer::scan(&f.db, &project).unwrap();
    assert_eq!(f.resources().len(), 1);
}

#[test]
fn plan_only_scan_skips_unrelated_codex_histories_before_parsing_their_bodies() {
    let f = Fixture::new();
    let mut project = f.project.clone();
    project["sharing"] = json!({"memory":false,"skill":false,"session":false,"plan":true});
    let id = uuid::Uuid::new_v4().to_string();
    write_session(
        &f,
        "codex",
        &id,
        &[
            json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"<proposed_plan># Keep this plan</proposed_plan>"}]}}),
        ],
    );
    let directory = native::codex_home().unwrap().join("sessions");
    let mut unrelated = native::encode(&[
        json!({"type":"session_meta","payload":{"id":uuid::Uuid::new_v4().to_string(),"cwd":f.root.with_file_name("project-other")}}),
        json!({"type":"event_msg","payload":{"message":"x".repeat(1024 * 1024)}}),
    ]);
    unrelated.extend_from_slice(b"not JSON\n");
    let mut originals = Vec::new();
    for extension in ["jsonl", "jsonl.zst"] {
        let path = directory.join(format!("unrelated.{extension}"));
        let bytes = if extension.ends_with("zst") {
            zstd::stream::encode_all(&unrelated[..], 0).unwrap()
        } else {
            unrelated.clone()
        };
        fs::write(&path, &bytes).unwrap();
        let source = format!(
            "{}{}",
            crate::history::UNATTRIBUTED_SESSION_PREFIX,
            path.display()
        );
        f.db.execute(
            "INSERT INTO errors VALUES(?,?)",
            [&source, crate::history::UNATTRIBUTED_SESSION_ERROR],
        )
        .unwrap();
        originals.push((path, bytes));
    }
    indexer::scan(&f.db, &project).unwrap();
    assert_eq!(
        db::rows(&f.db, "SELECT json_object('error',error) FROM errors", &[]).unwrap(),
        Vec::<Value>::new(),
        "unrelated bodies must not be parsed and stale attribution errors must clear"
    );
    let plans = resources(&f);
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0]["title"], "Keep this plan");
    assert!(!f
        .resources()
        .iter()
        .any(|resource| resource["kind"] == "session"));
    for (path, bytes) in originals {
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
}

#[test]
fn codex_scan_falls_back_when_metadata_exceeds_the_attribution_prefix() {
    let f = Fixture::new();
    for extension in ["jsonl", "jsonl.zst"] {
        let id = uuid::Uuid::new_v4().to_string();
        let path = write_session(
            &f,
            "codex",
            &id,
            &[
                json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"<proposed_plan># Bounded Codex plan</proposed_plan>"}]}}),
            ],
        );
        let mut records = native::complete_records(&fs::read(&path).unwrap()).unwrap();
        records[0]["payload"]["padding"] = json!("x".repeat(1024 * 1024));
        let mut bytes = native::encode(&records);
        let target = path.with_extension(extension);
        if extension.ends_with("zst") {
            bytes = zstd::stream::encode_all(&bytes[..], 0).unwrap();
            fs::remove_file(&path).unwrap();
        }
        fs::write(&target, &bytes).unwrap();
        assert_eq!(crate::history::session_cwd_prefix(&target, "codex"), None);
    }
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(resources(&f).len(), 2);
    assert_eq!(
        f.resources()
            .iter()
            .filter(|r| r["kind"] == "session")
            .count(),
        2
    );
    assert!(db::rows(&f.db, "SELECT json_quote(error) FROM errors", &[])
        .unwrap()
        .is_empty());
}

#[test]
fn codex_scan_preserves_errors_when_prefix_attribution_is_unknown() {
    let f = Fixture::new();
    let directory = native::codex_home().unwrap().join("sessions");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("corrupt.jsonl"), b"not JSON\n").unwrap();
    fs::write(
        directory.join("missing-metadata.jsonl"),
        native::encode(&[json!({"type":"event_msg","payload":{"cwd":f.root}})]),
    )
    .unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let errors = db::rows(
        &f.db,
        "SELECT json_quote(error) FROM errors ORDER BY error",
        &[],
    )
    .unwrap();
    assert_eq!(
        errors,
        vec![
            json!("Missing initial Codex session metadata"),
            json!("Unknown or corrupt native transcript; source preserved"),
        ]
    );
    assert!(f.resources().is_empty());
    assert!(f.outbox().is_empty());
}

#[test]
fn claude_scan_uses_authoritative_metadata_after_the_attribution_prefix() {
    let f = Fixture::new();
    let id = uuid::Uuid::new_v4().to_string();
    let directory = native::claude_home().unwrap().join("projects/test");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("{id}.jsonl"));
    let bytes = native::encode(&[
        json!({"type":"attachment","sessionId":id,"cwd":f.root.with_file_name("other-project")}),
        json!({"type":"progress","message":"x".repeat(1024 * 1024)}),
        json!({"type":"user","sessionId":id,"cwd":f.root,"message":{"role":"user","content":"Make a plan"}}),
        json!({"type":"assistant","sessionId":id,"message":{"content":[{"type":"tool_use","name":"ExitPlanMode","input":{"plan":"# Claude after prefix"}}]}}),
    ]);
    fs::write(&path, &bytes).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(resources(&f).len(), 1);
    assert_eq!(resources(&f)[0]["title"], "Claude after prefix");
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn paginated_plans_read_all_segments_and_keep_incomplete_history_intact() {
    let f = Fixture::new();
    let (_, paths) = segmented_chain(&f);
    let mut previous_size = 0;
    for (index, path) in paths.iter().enumerate() {
        let mut records = native::complete_records(&fs::read(path).unwrap()).unwrap();
        if index > 0 {
            records[0]["payload"]["history_base"]["end_byte_offset"] = json!(previous_size);
        }
        let assistant = records
            .iter_mut()
            .find(|record| {
                record["type"] == "response_item" && record["payload"]["role"] == "assistant"
            })
            .unwrap();
        assistant["payload"]["content"][0]["text"] = json!(format!(
            "<proposed_plan># Segment {index} proposal\n\nComplete plan.</proposed_plan>"
        ));
        if index == 2 {
            let ordinal = records.last().unwrap()["ordinal"].as_u64().unwrap() + 1;
            records.push(json!({"type":"event_msg","ordinal":ordinal,"payload":{"type":"plan_update","plan":[{"step":"Verify","status":"completed"}]}}));
        }
        let bytes = native::encode(&records);
        previous_size = bytes.len();
        fs::write(path, bytes).unwrap();
    }
    let originals = paths
        .iter()
        .map(|path| fs::read(path).unwrap())
        .collect::<Vec<_>>();
    indexer::scan(&f.db, &f.project).unwrap();
    let plans = resources(&f);
    assert_eq!(plans.len(), 2);
    assert!(plans
        .iter()
        .any(|plan| plan["title"] == "Segment 2 proposal"));
    let progress = plans
        .iter()
        .find(|plan| plan["title"] == "Plan progress")
        .unwrap();
    assert!(String::from_utf8(
        db::blob_read(progress["files"][0]["hash"].as_str().unwrap()).unwrap()
    )
    .unwrap()
    .contains("- [x] Verify"));
    for (path, original) in paths.iter().zip(&originals) {
        assert_eq!(fs::read(path).unwrap(), *original);
    }
    f.db.execute("DELETE FROM outbox", []).unwrap();
    let mut incomplete = originals[2].clone();
    incomplete.extend_from_slice(b"{\"type\":");
    fs::write(&paths[2], &incomplete).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(resources(&f).len(), 2);
    assert!(f.outbox().is_empty());
    assert_eq!(fs::read(&paths[2]).unwrap(), incomplete);
}

#[test]
fn embedded_plans_use_only_provider_output_and_latest_complete_updates() {
    let records = vec![
        json!({"type":"response_item","payload":{"type":"message","role":"developer","content":[{"text":"<proposed_plan>Private instructions</proposed_plan>"}]}}),
        json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"text":"<proposed_plan>User example</proposed_plan>"}]}}),
        json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"text":"<proposed_plan># Initial plan</proposed_plan>"}]}}),
        json!({"type":"response_item","payload":{"type":"function_call","name":"functions.update_plan","arguments":json!({"explanation":"Start work","plan":[{"step":"Design","status":"completed"},{"step":"Implement","status":"in_progress"},{"step":"Test","status":"pending"}]}).to_string()}}),
        json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"Plan","text":"# Final proposal\n\nShip the feature."}}}),
        json!({"type":"response_item","payload":{"type":"function_call","name":"update_plan","arguments":"not JSON"}}),
        json!({"type":"event_msg","payload":{"type":"agent_message","message":"<proposed_plan>Incomplete"}}),
    ];
    let plans = plans::embedded("codex", &records);
    assert_eq!(plans.len(), 2);
    assert_eq!(
        plans[0],
        ("plan.md", "# Final proposal\n\nShip the feature.".into())
    );
    assert!(plans[1]
        .1
        .contains("- [x] Design\n- [ ] **In progress:** Implement\n- [ ] Test"));
    assert!(!plans
        .iter()
        .any(|(_, text)| text.contains("Private instructions") || text.contains("User example")));
    assert_eq!(plans::embedded("claude", &[json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"ExitPlanMode","input":{"plan":"# Claude proposal"}}]}})])[0].1, "# Claude proposal");
}

#[test]
fn file_plans_are_project_scoped_and_honor_claude_directory_settings() {
    let f = Fixture::new();
    fs::create_dir_all(f.root.join(".codex/plans/nested")).unwrap();
    fs::write(
        f.root.join(".codex/plans/nested/feature.md"),
        "# Codex file plan\n\nImplement it.",
    )
    .unwrap();
    fs::create_dir_all(f.root.join(".claude")).unwrap();
    fs::write(
        f.root.join(".claude/settings.json"),
        r#"{"plansDirectory":"./docs/plans"}"#,
    )
    .unwrap();
    fs::create_dir_all(f.root.join("docs/plans")).unwrap();
    fs::write(f.root.join("docs/plans/feature.md"), "# Claude file plan").unwrap();
    for source in ["claude", "codex"] {
        fs::create_dir_all(plans::native_directory(source).unwrap()).unwrap();
        fs::write(
            plans::native_directory(source)
                .unwrap()
                .join("unrelated.md"),
            "# Unrelated private plan",
        )
        .unwrap();
    }
    indexer::scan(&f.db, &f.project).unwrap();
    let plans = resources(&f);
    assert_eq!(plans.len(), 2);
    assert!(plans
        .iter()
        .any(|r| r["logicalPath"] == "codex/files/nested/feature.md"));
    assert!(plans
        .iter()
        .any(|r| r["logicalPath"] == "claude/files/feature.md"));
    assert!(!plans.iter().any(|r| r["title"] == "Unrelated private plan"));
    assert_eq!(f.outbox().len(), 2);
    indexer::scan(&db::open().unwrap(), &f.project).unwrap();
    assert_eq!(f.outbox().len(), 2);
    fs::write(
        f.root.join(".claude/settings.local.json"),
        r#"{"plansDirectory":"../private"}"#,
    )
    .unwrap();
    assert!(indexer::scan(&f.db, &f.project).is_err());
    assert!(!f.outbox().iter().any(|c| c["resource"]["deleted"] == true));
}

#[test]
fn session_plans_and_referenced_claude_files_sync_without_rewriting_history() {
    let f = Fixture::new();
    let codex_id = uuid::Uuid::new_v4().to_string();
    let claude_id = uuid::Uuid::new_v4().to_string();
    let records = vec![
        json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"<proposed_plan># Build a feature\n\nOriginal proposal.</proposed_plan>"}]}}),
        json!({"type":"event_msg","payload":{"type":"plan_update","plan":[{"step":"Implement","status":"in_progress"}]}}),
    ];
    let codex = write_session(&f, "codex", &codex_id, &records);
    let global = plans::native_directory("claude").unwrap();
    fs::create_dir_all(&global).unwrap();
    let claude_plan = global.join("steady-feature.md");
    fs::write(
        &claude_plan,
        "# Claude native plan\n\nCurrent file content.",
    )
    .unwrap();
    fs::write(global.join("unrelated.md"), "Private").unwrap();
    let claude = write_session(
        &f,
        "claude",
        &claude_id,
        &[
            json!({"type":"assistant","slug":"steady-feature","message":{"content":[{"type":"tool_use","name":"ExitPlanMode","input":{"plan":"Stale inline version","planFilePath":claude_plan}}]}}),
        ],
    );
    let original_codex = fs::read(&codex).unwrap();
    let original_claude = fs::read(&claude).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(resources(&f).len(), 3);
    assert!(!resources(&f)
        .iter()
        .any(|r| r["title"] == "Stale inline version"));
    let proposal = resources(&f)
        .into_iter()
        .find(|r| r["title"] == "Build a feature")
        .unwrap();
    f.accept(&proposal);
    let binding = indexer::binding(&f.db, proposal["resourceId"].as_str().unwrap()).unwrap();
    let cache = PathBuf::from(binding["paths"][0].as_str().unwrap());
    assert!(cache.starts_with(f.root.join(".orka/plans")));
    assert!(f.outbox().is_empty());
    fs::write(&cache, "# Build a feature\n\nTeam edits.").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox().len(), 1);
    let change = f.outbox().remove(0);
    let bytes = db::blob_read(change["resource"]["files"][0]["hash"].as_str().unwrap()).unwrap();
    assert!(String::from_utf8(bytes).unwrap().contains("Team edits"));
    let mut edited = change["resource"].clone();
    for field in ["projectId", "owner", "updatedBy", "updatedAt"] {
        edited[field] = proposal[field].clone();
    }
    edited["revision"] = json!(2);
    f.db.execute("DELETE FROM outbox", []).unwrap();
    sync::materialize(&f.db, &f.project, &edited).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(
        f.outbox().is_empty(),
        "Unchanged native proposals must not revert shared edits"
    );
    assert_eq!(fs::read(&codex).unwrap(), original_codex);
    assert_eq!(fs::read(&claude).unwrap(), original_claude);
    assert!(fs::read_to_string(&cache).unwrap().contains("Team edits"));
    let mut updated_records = native::complete_records(&original_codex).unwrap();
    updated_records.push(json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"Plan","text":"# Updated native proposal\n\nNew requirements."}}}));
    fs::write(&codex, native::encode(&updated_records)).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let updates = f.outbox();
    assert_eq!(
        updates.len(),
        2,
        "The native session and its proposal both changed"
    );
    let update = updates
        .iter()
        .find(|change| change["resource"]["kind"] == "plan")
        .unwrap()["resource"]
        .clone();
    assert_eq!(update["resourceId"], proposal["resourceId"]);
    assert_eq!(update["title"], "Updated native proposal");
    let mut accepted = edited;
    accepted["files"] = update["files"].clone();
    accepted["title"] = update["title"].clone();
    accepted["revision"] = json!(3);
    f.db.execute("DELETE FROM outbox", []).unwrap();
    sync::materialize(&f.db, &f.project, &accepted).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
    assert!(fs::read_to_string(&cache)
        .unwrap()
        .contains("New requirements"));
}

#[test]
fn incoming_plans_materialize_export_import_and_guard_concurrent_edits() {
    let f = Fixture::new();
    for source in ["codex", "claude"] {
        let logical = format!("{source}/native/remote.md");
        let id = indexer::resource_id(f.project["id"].as_str().unwrap(), "plan", &logical);
        let r = json!({"resourceId":id,"projectId":f.project["id"],"kind":"plan","source":source,"logicalPath":logical,"title":"Remote plan","files":[plans::content(b"# Remote plan\n\nShared content.").unwrap()],"deleted":false,"revision":1,"owner":db::get(&f.db,"user").unwrap()});
        let r = f.accept(&r);
        let path = plans::destination(&f.root, &r).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "# Remote plan\n\nShared content."
        );
        assert!(!plans::native_directory(source)
            .unwrap()
            .join("remote.md")
            .exists());
        let bundle = f.root.join(format!("{source}.zip"));
        bundles::export(&f.db, &id, &bundle).unwrap();
        let other_project = uuid::Uuid::new_v4().to_string();
        db::upsert(&f.db, "projects", &other_project, &other_project,
            &json!({"id":other_project,"name":"Import destination","sharing":{"memory":false,"skill":false,"session":false,"plan":true}})).unwrap();
        let imported_id = bundles::import(&f.db, &other_project, &bundle).unwrap();
        assert_ne!(imported_id, id);
        let queued = f.outbox().remove(0);
        assert_eq!(queued["resource"]["kind"], "plan");
        assert_eq!(queued["resource"]["source"], source);
        f.db.execute("DELETE FROM outbox", []).unwrap();
        fs::write(&path, "# Local edit").unwrap();
        let mut newer = r.clone();
        newer["revision"] = json!(2);
        newer["files"] = json!([plans::content(b"# Incoming edit").unwrap()]);
        assert!(sync::materialize(&f.db, &f.project, &newer)
            .unwrap_err()
            .contains("Files changed"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "# Local edit");
        indexer::scan(&f.db, &f.project).unwrap();
        assert!(f.outbox().iter().any(|c| c["resource"]["resourceId"] == id));
        f.db.execute("DELETE FROM outbox", []).unwrap();
    }
}

#[test]
fn invalid_and_symlinked_plans_preserve_sources_and_pause_deletions() {
    let f = Fixture::new();
    let directory = f.root.join(".codex/plans");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join("valid.md");
    fs::write(&path, "# Valid plan").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    f.accept(&resources(&f)[0]);
    fs::write(directory.join("binary.md"), [0xff, 0xfe]).unwrap();
    fs::write(directory.join("large.md"), vec![b'x'; 1_000_001]).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(resources(&f).len(), 1);
    assert_eq!(
        db::rows(&f.db, "SELECT json_object('error',error) FROM errors", &[])
            .unwrap()
            .len(),
        2
    );
    let outside = f._home.path().join("private.md");
    fs::write(&outside, "# Private plan").unwrap();
    std::os::unix::fs::symlink(&outside, directory.join("linked.md")).unwrap();
    assert!(indexer::scan(&f.db, &f.project).is_err());
    assert!(f.outbox().is_empty());
    assert_eq!(fs::read_to_string(&outside).unwrap(), "# Private plan");
    fs::remove_file(directory.join("linked.md")).unwrap();
    fs::remove_file(&path).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox().len(), 1);
    assert_eq!(f.outbox()[0]["resource"]["deleted"], true);
}

/// A loopback Orka service that answers each pull with the events queued since
/// the last one and serves their blobs.
struct PlanService {
    url: String,
    events: Arc<Mutex<Vec<Value>>>,
    blobs: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for PlanService {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl PlanService {
    fn start(project: &Value) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let events = Arc::new(Mutex::new(Vec::<Value>::new()));
        let blobs = Arc::new(Mutex::new(HashMap::<String, Vec<u8>>::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (queued, stored, stopped) = (events.clone(), blobs.clone(), stop.clone());
        let project = project.clone();
        let thread = std::thread::spawn(move || {
            let mut cursor = 0;
            while !stopped.load(Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                let mut request = Vec::new();
                let mut chunk = [0; 4096];
                let end = loop {
                    if let Some(at) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                        break at + 4;
                    }
                    let read = stream.read(&mut chunk).unwrap_or(0);
                    if read == 0 {
                        break request.len();
                    }
                    request.extend_from_slice(&chunk[..read]);
                };
                let head = String::from_utf8_lossy(&request[..end]).to_string();
                let length = head
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                while request.len() < end + length {
                    let read = stream.read(&mut chunk).unwrap_or(0);
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&chunk[..read]);
                }
                let path = head.split_whitespace().nth(1).unwrap_or_default();
                let (status, body) = if path.starts_with("/v2/blobs/") {
                    match stored.lock().unwrap().get(path.rsplit('/').next().unwrap()) {
                        Some(bytes) => ("200 OK", bytes.clone()),
                        None => ("404 Not Found", b"{}".to_vec()),
                    }
                } else {
                    let value = if path.starts_with("/v2/sync/pull") {
                        cursor += 1;
                        let events = std::mem::take(&mut *queued.lock().unwrap());
                        json!({"events":events,"cursor":cursor,"hasMore":false,"policyRevision":1,"requests":[],"presence":[]})
                    } else if path == "/v2/devices/register" {
                        json!({"capabilities":{}})
                    } else if path == "/v2/devices" {
                        json!([])
                    } else if path.starts_with("/v2/projects/capabilities") {
                        json!({})
                    } else if path.starts_with("/v2/projects") {
                        json!([project])
                    } else {
                        json!({})
                    };
                    ("200 OK", value.to_string().into_bytes())
                };
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                    .as_bytes(),
                );
                let _ = stream.write_all(&body);
            }
        });
        Self {
            url,
            events,
            blobs,
            stop,
            thread: Some(thread),
        }
    }

    fn publish(&self, events: impl IntoIterator<Item = Value>) {
        self.events.lock().unwrap().extend(events);
    }

    /// A teammate's plan revision as a pull event. Without text it is a deletion.
    fn plan(
        &self,
        project: &str,
        source: &str,
        logical: &str,
        revision: u64,
        text: Option<&str>,
    ) -> Value {
        let files = match text {
            Some(text) => {
                let hash = db::digest(text.as_bytes());
                self.blobs
                    .lock()
                    .unwrap()
                    .insert(hash.clone(), text.as_bytes().to_vec());
                json!([{"path":"content.md","hash":hash,"size":text.len(),"executable":false}])
            }
            None => json!([]),
        };
        json!({"resource":{"resourceId":indexer::resource_id(project,"plan",logical),"projectId":project,"kind":"plan","source":source,"logicalPath":logical,"title":format!("{source} plan"),"files":files,"deleted":text.is_none(),"revision":revision,"owner":"mira","updatedBy":"mira","updatedAt":"2026-12-09T10:00:00Z"},"conflicts":[],"related":[],"activity":null})
    }
}

/// A signed-in Mac whose project syncs with a `PlanService` and shares nothing itself.
fn connected() -> (Fixture, PlanService, tokio::runtime::Runtime) {
    let mut f = Fixture::new();
    f.project["sharing"] = json!({"memory":false,"skill":false,"session":false,"plan":false});
    let service = PlanService::start(&f.project);
    db::set(&f.db, "config", &json!({"apiUrl":service.url})).unwrap();
    crate::test_support::install_memory_keychain();
    let owner = db::get(&f.db, "user").unwrap();
    crate::auth::test_session(&json!({
        "user":{"id":owner},"access_token":"plan-test","refresh_token":"unused","expires_at":i64::MAX
    }))
    .unwrap();
    // Signing in moves the cache to this account's database.
    f.db = db::open().unwrap();
    db::set(&f.db, "user", &owner).unwrap();
    let id = f.project["id"].as_str().unwrap().to_owned();
    db::upsert(&f.db, "projects", &id, "", &f.project).unwrap();
    (f, service, tokio::runtime::Runtime::new().unwrap())
}

fn sync_errors(f: &Fixture) -> Vec<Value> {
    db::rows(
        &f.db,
        "SELECT json_object('source',source,'error',error) FROM errors",
        &[],
    )
    .unwrap()
}

/// Completed syncs since the last uncached reconciliation pass.
fn reconciliation(f: &Fixture) -> Value {
    db::get(
        &f.db,
        &format!("syncReconciliation:{}", f.project["id"].as_str().unwrap()),
    )
    .unwrap()
}

#[test]
fn teammate_plans_from_pi_opencode_and_antigravity_install_update_and_delete_in_orka_plans() {
    let (f, service, runtime) = connected();
    let project = f.project["id"].as_str().unwrap().to_owned();
    let plans = [
        (
            "pi",
            "pi/plans/release.md",
            ".orka/plans/pi/plans/release.md",
        ),
        (
            "opencode",
            "opencode/files/plans/migration.md",
            ".orka/plans/opencode/files/plans/migration.md",
        ),
        (
            "antigravity",
            "antigravity/native/brain/conversation/implementation_plan.md",
            ".orka/plans/antigravity/native/brain/conversation/implementation_plan.md",
        ),
        // Codex and Claude plans keep their native project folder.
        ("codex", "codex/files/rollout.md", ".codex/plans/rollout.md"),
        (
            "claude",
            "claude/files/review.md",
            ".claude/plans/review.md",
        ),
    ];
    let publish = |revision, body: Option<&str>| {
        service.publish(plans.iter().map(|(source, logical, _)| {
            let text = body.map(|body| format!("# {source} plan\n\n{body}"));
            service.plan(&project, source, logical, revision, text.as_deref())
        }))
    };
    let check = |body: Option<&str>| {
        assert_eq!(sync_errors(&f), Vec::<Value>::new());
        for (source, logical, path) in &plans {
            let path = f.root.join(path);
            let binding =
                indexer::binding(&f.db, &indexer::resource_id(&project, "plan", logical)).unwrap();
            assert_eq!(binding["installationState"], "current", "{source}");
            assert_eq!(binding["base"]["deleted"], body.is_none(), "{source}");
            match body {
                Some(body) => {
                    assert_eq!(
                        fs::read_to_string(&path).unwrap(),
                        format!("# {source} plan\n\n{body}")
                    );
                    assert_eq!(binding["paths"], json!([path]));
                }
                None => assert!(!path.exists(), "{source}"),
            }
        }
    };

    publish(1, Some("First draft."));
    runtime.block_on(sync::once()).unwrap();
    check(Some("First draft."));
    for unused in [".agents", ".opencode", ".pi", ".gemini"] {
        assert!(!f.root.join(unused).exists(), "{unused}");
        assert!(!f._home.path().join(unused).exists(), "{unused}");
    }
    assert_eq!(reconciliation(&f), 1);

    let applied = sync::pull_applied_resources(&project);
    runtime.block_on(sync::once()).unwrap();
    assert_eq!(sync::pull_applied_resources(&project), applied);

    publish(2, Some("Revised."));
    runtime.block_on(sync::once()).unwrap();
    check(Some("Revised."));

    publish(3, None);
    runtime.block_on(sync::once()).unwrap();
    check(None);
    assert_eq!(reconciliation(&f), 4);
}

#[test]
fn an_upgraded_mac_installs_or_settles_assistant_plans_that_0_3_34_could_not_read() {
    // The state below is shaped like what 0.3.34 and earlier leave behind.
    // They stopped counting syncs where the count stood: below five the
    // uncached scan never ran again, at five it ran on every sync.
    for (stuck, next) in [(2, 3), (5, 0)] {
        let (f, _service, runtime) = connected();
        let project = f.project["id"].as_str().unwrap().to_owned();
        // They stored each pulled revision and its blob, then failed on
        // every sync without a binding: once for a live plan and once for a
        // deletion that arrived after the plan's first revision.
        let live = "antigravity/native/brain/conversation/implementation_plan.md";
        let deleted = "pi/plans/abandoned.md";
        let text = b"# Antigravity plan\n\nStill current.";
        for (source, logical, revision, files) in [
            (
                "antigravity",
                live,
                1,
                json!([plans::content(text).unwrap()]),
            ),
            ("pi", deleted, 2, json!([])),
        ] {
            let id = indexer::resource_id(&project, "plan", logical);
            let resource = json!({"resourceId":id,"projectId":project,"kind":"plan","source":source,"logicalPath":logical,"title":"Teammate plan","files":files,"deleted":revision == 2,"revision":revision,"owner":"mira"});
            db::upsert(&f.db, "resources", &id, &project, &resource).unwrap();
            sync::record_result(&f.db, &id, Err("Invalid plan source or path".into())).unwrap();
        }
        f.db.execute(
            "INSERT INTO cursors VALUES(?,?)",
            rusqlite::params![project, 3],
        )
        .unwrap();
        db::set(
            &f.db,
            &format!("syncReconciliation:{project}"),
            &json!(stuck),
        )
        .unwrap();

        runtime.block_on(sync::once()).unwrap();

        assert_eq!(sync_errors(&f), Vec::<Value>::new());
        assert_eq!(
            fs::read(f.root.join(".orka/plans").join(live)).unwrap(),
            text
        );
        let settled =
            indexer::binding(&f.db, &indexer::resource_id(&project, "plan", deleted)).unwrap();
        assert_eq!(settled["base"]["deleted"], true);
        assert_eq!(settled["paths"], json!([]));
        assert_eq!(reconciliation(&f), next, "count stuck at {stuck}");
    }
}

#[test]
fn an_edited_or_removed_teammate_plan_in_orka_plans_syncs_like_a_cached_claude_plan() {
    let (mut f, service, runtime) = connected();
    let project = f.project["id"].as_str().unwrap().to_owned();
    let plans = [
        ("claude", "claude/native/release.md"),
        ("pi", "pi/plans/release.md"),
    ];
    service
        .publish(plans.map(|(source, logical)| {
            service.plan(&project, source, logical, 1, Some("# Release"))
        }));
    runtime.block_on(sync::once()).unwrap();
    for (_, logical) in plans {
        fs::write(
            f.root.join(".orka/plans").join(logical),
            "# Release\n\nEdited.",
        )
        .unwrap();
    }
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox(), Vec::<Value>::new());

    let queued = |f: &Fixture| {
        let mut rows: Vec<_> = f
            .outbox()
            .iter()
            .map(|row| {
                (
                    row["resource"]["source"].as_str().unwrap().to_owned(),
                    row["resource"]["logicalPath"].as_str().unwrap().to_owned(),
                    row["resource"]["deleted"] == true,
                )
            })
            .collect();
        rows.sort();
        f.db.execute("DELETE FROM outbox", []).unwrap();
        rows
    };
    let expected =
        |deleted| plans.map(|(source, logical)| (source.to_owned(), logical.to_owned(), deleted));
    f.project["sharing"]["plan"] = json!(true);
    db::upsert(&f.db, "projects", &project, "", &f.project).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(queued(&f), expected(false));

    for (_, logical) in plans {
        fs::remove_file(f.root.join(".orka/plans").join(logical)).unwrap();
    }
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(queued(&f), expected(true));
}

#[test]
fn a_plan_without_a_source_reports_an_error_and_its_deletion_still_applies() {
    let (f, service, runtime) = connected();
    let project = f.project["id"].as_str().unwrap().to_owned();
    let logical = "pi/plans/unsourced.md";
    let id = indexer::resource_id(&project, "plan", logical);
    let unsourced = |revision, text| {
        let mut event = service.plan(&project, "pi", logical, revision, text);
        event["resource"].as_object_mut().unwrap().remove("source");
        event
    };

    service.publish([unsourced(1, Some("# Unsourced"))]);
    runtime.block_on(sync::once()).unwrap();
    assert_eq!(
        sync_errors(&f),
        [json!({"source":id,"error":"Missing plan source"})]
    );
    assert!(!f.root.join(".orka/plans").exists());
    assert_eq!(indexer::binding(&f.db, &id).unwrap(), json!({}));

    service.publish([unsourced(2, None)]);
    runtime.block_on(sync::once()).unwrap();
    assert_eq!(sync_errors(&f), Vec::<Value>::new());
    assert_eq!(
        indexer::binding(&f.db, &id).unwrap()["base"]["deleted"],
        true
    );
    assert_eq!(reconciliation(&f), 1);
}

#[test]
fn a_codex_or_claude_plan_deletion_removes_only_its_bound_file_whatever_its_path() {
    let f = Fixture::new();
    let project = f.project["id"].as_str().unwrap().to_owned();
    let decoys = [f.root.join("outside.md"), f.root.join(".orka/outside.md")];
    fs::create_dir_all(f.root.join(".orka")).unwrap();
    for decoy in &decoys {
        fs::write(decoy, "# Not a plan").unwrap();
    }
    for (source, logical) in [
        ("codex", "codex/files/bound.md"),
        ("claude", "claude/native/bound.md"),
    ] {
        let id = indexer::resource_id(&project, "plan", logical);
        let live = f.accept(&json!({"resourceId":id,"projectId":project,"kind":"plan","source":source,"logicalPath":logical,"title":"Bound plan","files":[plans::content(b"# Bound plan").unwrap()],"deleted":false,"owner":"mira"}));
        let path = plans::destination(&f.root, &live).unwrap();
        assert!(path.exists());
        // Deletion reads only the paths this Mac bound, never the logical path,
        // so a tombstone with an unsafe one still removes the bound file.
        let mut tombstone = live.clone();
        tombstone["revision"] = json!(2);
        tombstone["deleted"] = json!(true);
        tombstone["files"] = json!([]);
        tombstone["logicalPath"] = json!(format!("{source}/../../outside.md"));
        db::upsert(&f.db, "resources", &id, &project, &tombstone).unwrap();
        sync::materialize(&f.db, &f.project, &tombstone).unwrap();
        assert!(!path.exists(), "{source}");
        assert_eq!(
            indexer::binding(&f.db, &id).unwrap()["base"]["deleted"],
            true
        );
    }
    for decoy in &decoys {
        assert_eq!(fs::read_to_string(decoy).unwrap(), "# Not a plan");
    }
}

#[test]
fn a_plan_from_an_unknown_assistant_stays_readable_without_blocking_sync() {
    let (f, service, runtime) = connected();
    let project = f.project["id"].as_str().unwrap().to_owned();
    let logical = "gemini/plans/launch.md";
    let id = indexer::resource_id(&project, "plan", logical);
    service.publish([service.plan(&project, "gemini", logical, 1, Some("# Launch"))]);
    let before = sync::pull_applied_resources(&project);
    runtime.block_on(sync::once()).unwrap();
    assert_eq!(sync_errors(&f), Vec::<Value>::new());
    let resource = f.resources().remove(0);
    assert!(db::BlobStore::current()
        .unwrap()
        .all_present(resource["files"].as_array().unwrap()));
    assert!(!f.root.join(".orka/plans").exists());
    assert_eq!(indexer::binding(&f.db, &id).unwrap(), json!({}));
    let applied = sync::pull_applied_resources(&project);
    assert_eq!(applied - before, 1);
    runtime.block_on(sync::once()).unwrap();
    assert_eq!(sync::pull_applied_resources(&project), applied);

    // An error an earlier version recorded for the plan clears on the next sync.
    sync::record_result(&f.db, &id, Err("Invalid plan source or path".into())).unwrap();
    runtime.block_on(sync::once()).unwrap();
    assert_eq!(sync_errors(&f), Vec::<Value>::new());

    service.publish([service.plan(&project, "gemini", logical, 2, None)]);
    runtime.block_on(sync::once()).unwrap();
    assert_eq!(sync_errors(&f), Vec::<Value>::new());
    assert_eq!(
        indexer::binding(&f.db, &id).unwrap()["base"]["deleted"],
        true
    );
    assert_eq!(reconciliation(&f), 4);

    // A known assistant's plan that breaks the plan rules still fails visibly.
    let invalid = "codex/files/launch.txt";
    let mut broken = resource;
    broken["resourceId"] = json!(indexer::resource_id(&project, "plan", invalid));
    broken["source"] = json!("codex");
    broken["logicalPath"] = json!(invalid);
    assert_eq!(
        sync::materialize(&f.db, &f.project, &broken).unwrap_err(),
        "Invalid plan source or path"
    );
}
