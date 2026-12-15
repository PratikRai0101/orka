use super::*;
use crate::projects::{self, Sharing};

fn set_sharing(f: &mut Fixture, kinds: &[&str]) {
    f.project["sharing"] = json!(Sharing::default());
    for kind in kinds {
        f.project["sharing"][kind] = json!(true);
    }
    let id = f.project["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", id, id, &f.project).unwrap();
}

pub(super) fn seed(f: &Fixture) {
    fs::write(f.root.join("AGENTS.md"), "Private instructions").unwrap();
    fs::create_dir_all(f.root.join(".agents/skills/example")).unwrap();
    fs::write(
        f.root.join(".agents/skills/example/SKILL.md"),
        "# Example skill",
    )
    .unwrap();
    fs::create_dir_all(f.root.join(".codex/plans")).unwrap();
    fs::write(f.root.join(".codex/plans/feature.md"), "# File plan").unwrap();
    fs::write(f.root.join(".env"), "PRIVATE_KEY=never-upload").unwrap();
    let sessions = native::codex_home().unwrap().join("sessions");
    fs::create_dir_all(&sessions).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    fs::write(sessions.join(format!("rollout-{id}.jsonl")), native::encode(&[
        json!({"type":"session_meta","payload":{"id":id,"cwd":f.root,"cli_version":"0.159.2","source":"cli"}}),
        json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"text":"Private conversation"}]}}),
        json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"text":"<proposed_plan># Session plan</proposed_plan>"}]}}),
    ])).unwrap();
}

#[test]
fn sharing_scan_only_collects_selected_categories_and_plans_without_sessions() {
    for kind in ["none", "memory", "skill", "session", "plan"] {
        let mut f = Fixture::new();
        seed(&f);
        set_sharing(
            &mut f,
            if kind == "none" {
                &[]
            } else {
                std::slice::from_ref(&kind)
            },
        );
        indexer::scan(&f.db, &f.project).unwrap();
        let resources = f.resources();
        assert!(resources.iter().all(|r| r["kind"] == kind));
        assert_eq!(
            resources.len(),
            match kind {
                "none" => 0,
                "plan" => 2,
                _ => 1,
            }
        );
        assert_eq!(f.outbox().len(), resources.len());
        for entry in f.outbox() {
            assert!(!entry.to_string().contains("never-upload"));
            if kind == "plan" {
                assert_eq!(entry["resource"]["files"][0]["path"], "content.md");
                let content =
                    db::blob_read(entry["resource"]["files"][0]["hash"].as_str().unwrap()).unwrap();
                assert!(!String::from_utf8(content)
                    .unwrap()
                    .contains("Private conversation"));
            }
        }
        assert_eq!(
            fs::read_to_string(f.root.join(".env")).unwrap(),
            "PRIVATE_KEY=never-upload"
        );
    }
}

#[test]
fn sharing_catalog_preserves_local_consent_and_defaults_new_macs_to_private() {
    let mut f = Fixture::new();
    set_sharing(&mut f, &["memory"]);
    let new_id = uuid::Uuid::new_v4().to_string();
    projects::merge_catalog(
        &f.db,
        &json!([
            {"id":f.project["id"],"name":"Renamed","sharing":{"session":true}},
            {"id":new_id,"name":"New on this Mac","sharing":{"memory":true}}
        ]),
    )
    .unwrap();
    let projects = db::rows(&f.db, "SELECT value FROM projects", &[]).unwrap();
    let old = projects
        .iter()
        .find(|p| p["id"] == f.project["id"])
        .unwrap();
    assert_eq!(old["sharing"], f.project["sharing"]);
    assert_eq!(old["path"], f.project["path"]);
    let new = projects.iter().find(|p| p["id"] == new_id).unwrap();
    assert_eq!(new["sharing"], json!(Sharing::default()));
    assert!(!projects::sharing_allowed(new, "memory"));
    assert!(projects::sharing_allowed(
        &json!({"id":"legacy"}),
        "session"
    ));
    assert!(!projects::sharing_allowed(
        &json!({"sharing":{"memory":"true"}}),
        "memory"
    ));
    assert!(serde_json::from_value::<Sharing>(json!({"memory":true})).is_err());
}

#[test]
fn sharing_off_keeps_memory_readable_and_protects_private_edits_without_uploads() {
    let mut f = Fixture::new();
    set_sharing(&mut f, &["memory"]);
    fs::write(f.root.join("AGENTS.md"), "# Original").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let resource = f.accept(&f.resources()[0]);
    set_sharing(&mut f, &[]);
    fs::write(f.root.join("AGENTS.md"), "# Private local edit").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
    let mut incoming = resource.clone();
    incoming["revision"] = json!(2);
    incoming["deleted"] = json!(true);
    incoming["files"] = json!([]);
    assert!(sync::materialize(&f.db, &f.project, &incoming)
        .unwrap_err()
        .contains("Files changed during sync"));
    indexer::memory_index(&f.db, &f.project).unwrap();
    assert_eq!(
        fs::read_to_string(f.root.join("AGENTS.md")).unwrap(),
        "# Private local edit"
    );
    let index = fs::read_to_string(f.root.join(".orka/memory/index.md")).unwrap();
    assert!(index.contains("AGENTS.md"));
    let shared = crate::memory_context::catalog(&f.db, &f.project).unwrap();
    assert_eq!(shared[0].text, "# Original");
    fs::remove_file(f.root.join("AGENTS.md")).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
    set_sharing(&mut f, &["memory"]);
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox().len(), 1);
    assert_eq!(f.outbox()[0]["resource"]["deleted"], true);
}

#[tokio::test]
async fn memory_conflict_preference_defaults_on_and_persists_locally() {
    let f = Fixture::new();
    let context = json!({
        "user": db::get(&f.db, "user").unwrap(),
        "service": db::get(&f.db, "config").unwrap()["apiUrl"],
    });
    assert!(crate::settings::memory_newest_edit_wins(&f.db).unwrap());
    assert_eq!(
        crate::commands::snapshot().unwrap()["memoryNewestEditWins"],
        true
    );
    crate::settings::settings_command(
        "memory-newest-edit-wins".into(),
        context.clone(),
        Some(json!({"enabled":false})),
    )
    .await
    .unwrap();
    assert!(!crate::settings::memory_newest_edit_wins(&db::open().unwrap()).unwrap());
    assert_eq!(
        crate::commands::snapshot().unwrap()["memoryNewestEditWins"],
        false
    );
    assert!(crate::settings::settings_command(
        "memory-newest-edit-wins".into(),
        json!({"user":context["user"],"service":"https://different.example"}),
        Some(json!({"enabled":true})),
    )
    .await
    .unwrap_err()
    .contains("Account or service changed"));
    assert!(!crate::settings::memory_newest_edit_wins(&f.db).unwrap());
}

#[tokio::test]
async fn existing_automatic_sharing_continues_without_paths_until_notice_is_acknowledged() {
    let mut f = Fixture::new();
    db::set(&f.db, "config", &json!({"apiUrl":"https://orka.example"})).unwrap();
    set_sharing(&mut f, &["session"]);
    let db = db::open().unwrap();
    let context = json!({
        "user": db::get(&db, "user").unwrap(),
        "service": db::get(&db, "config").unwrap()["apiUrl"],
    });
    assert!(!crate::settings::automatic_session_files(&db, false).unwrap());
    assert_eq!(
        crate::commands::snapshot().unwrap()["sessionFilesNoticePending"],
        false
    );
    assert!(!crate::settings::automatic_session_files(&db, true).unwrap());
    assert_eq!(
        crate::commands::snapshot().unwrap()["sessionFilesNoticePending"],
        true
    );
    assert!(crate::settings::settings_command(
        "acknowledge-session-files-notice".into(),
        json!({"user":context["user"],"service":"https://different.example"}),
        None,
    )
    .await
    .is_err());
    assert!(!crate::settings::automatic_session_files(&db, true).unwrap());
    crate::settings::settings_command("acknowledge-session-files-notice".into(), context, None)
        .await
        .unwrap();
    let reopened = crate::db::open().unwrap();
    assert!(crate::settings::automatic_session_files(&reopened, true).unwrap());
    assert!(!crate::settings::automatic_session_files(&reopened, false).unwrap());
    assert_eq!(
        crate::commands::snapshot().unwrap()["sessionFilesNoticePending"],
        false
    );
}

#[tokio::test]
async fn sharing_settings_persist_and_native_queue_rejects_unselected_kinds() {
    let mut f = Fixture::new();
    set_sharing(&mut f, &[]);
    let id = f.project["id"].as_str().unwrap();
    for (path, value) in [
        ("/v2/sync/push", json!({"resource":{"kind":"memory"}})),
        ("/v2/sessions/copy", json!({"resourceId":"session"})),
        (
            "/v2/sessions/resolve",
            json!({"resourceId":"session","action":"copy"}),
        ),
    ] {
        assert!(indexer::queue(&f.db, id, path, &value)
            .unwrap_err()
            .contains("Sharing"));
    }
    let sharing = json!({"memory":true,"skill":false,"session":false,"plan":false});
    projects::project_command("sharing".into(), json!({"projectId":id,"sharing":sharing}))
        .await
        .unwrap();
    let saved = db::rows(&f.db, "SELECT value FROM projects WHERE id=?", &[&id])
        .unwrap()
        .remove(0);
    assert_eq!(saved["sharing"], sharing);
    assert!(!projects::sharing_allowed(
        &saved,
        projects::queued_kind("/v2/sessions/copy", &json!({}))
    ));
    let request = json!({"id":uuid::Uuid::new_v4().to_string(),"resource":{"kind":"memory"}});
    indexer::queue(&f.db, id, "/v2/sync/push", &request).unwrap();
    assert_eq!(f.outbox().len(), 1);
    assert!(projects::project_command(
        "sharing".into(),
        json!({"projectId":id,"sharing":{"memory":true}})
    )
    .await
    .is_err());
}

#[test]
fn new_projects_only_share_memories_and_skills_automatically() {
    assert_eq!(
        json!(Sharing::new_project()),
        json!({"memory":true,"skill":true,"session":false,"plan":false})
    );
}

#[test]
fn saved_sharing_choices_accept_the_retired_preference() {
    let expected = json!({"memory":true,"skill":false,"session":true,"plan":false});
    let mut saved = expected.clone();
    saved["env"] = json!(true);
    let sharing = serde_json::from_value::<Sharing>(saved).unwrap();
    assert_eq!(json!(sharing), expected);
}

#[tokio::test]
async fn sharing_kind_waits_for_sync_and_preserves_other_categories() {
    let mut f = Fixture::new();
    set_sharing(&mut f, &["memory", "plan"]);
    let id = f.project["id"].as_str().unwrap();
    let sync_lock = projects::lock().unwrap();
    let release_sync = async {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !projects::foreground_waiting().unwrap() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        drop(sync_lock);
    };
    let (saved, _) = tokio::join!(
        projects::project_command(
            "sharing-kind".into(),
            json!({"projectId":id,"kind":"skill","enabled":true}),
        ),
        release_sync
    );
    let saved = saved.unwrap();
    let project = crate::governance::project(&f.db, id).unwrap();
    assert_eq!(
        saved["sharing"],
        json!({"memory":true,"skill":true,"session":false,"plan":true})
    );
    assert_eq!(saved["sharing"], project["sharing"]);
    let queued: bool =
        f.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sync_queue WHERE project=?)",
            [id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(queued);
}

#[tokio::test]
async fn sharing_kind_preserves_legacy_behavior_for_unspecified_categories() {
    let f = Fixture::new();
    let id = f.project["id"].as_str().unwrap();
    assert!(f.project["sharing"].is_null());
    projects::project_command(
        "sharing-kind".into(),
        json!({"projectId":id,"kind":"skill","enabled":false}),
    )
    .await
    .unwrap();
    let project = crate::governance::project(&f.db, id).unwrap();
    assert_eq!(
        project["sharing"],
        json!({"memory":true,"skill":false,"session":true,"plan":true})
    );
}

#[test]
fn a_codex_thread_name_alone_does_not_requeue_a_shared_session() {
    let mut f = Fixture::new();
    seed(&f);
    set_sharing(&mut f, &["session"]);
    indexer::scan(&f.db, &f.project).unwrap();
    let queued = f.outbox();
    assert_eq!(queued.len(), 1);
    f.accept(&queued[0]["resource"]);
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
    let binding = &db::rows(&f.db, "SELECT value FROM bindings", &[]).unwrap()[0];
    fs::write(
        native::codex_home().unwrap().join("session_index.jsonl"),
        format!(
            "{}\n",
            json!({"id":binding["nativeId"],"thread_name":"Review held uploads"})
        ),
    )
    .unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
}
