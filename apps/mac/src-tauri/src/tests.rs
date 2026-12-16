use crate::{
    bundles, db, history::History, indexer, native, packages, projects::ProjectLifecycle, sync,
};
use serde_json::{json, Value};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};
pub(crate) static SERIAL: Mutex<()> = Mutex::new(());
#[path = "agent_session_sharing_tests.rs"]
mod agent_session_sharing_tests;
#[path = "attention_tests.rs"]
mod attention_tests;
#[path = "claude_memory_tests.rs"]
mod claude_memory_tests;
#[path = "codex_rollout_tests.rs"]
mod codex_rollout_tests;
#[path = "codex_trust_live_tests.rs"]
mod codex_trust_live_tests;
#[path = "connection_revert_tests.rs"]
mod connection_revert_tests;
#[path = "context_sharing_tests.rs"]
mod context_sharing_tests;
#[path = "hosted_connections_tests.rs"]
mod hosted_connections_tests;
#[path = "session_fork_tests.rs"]
mod session_fork_tests;
#[cfg(target_os = "macos")]
#[path = "session_storage_bench.rs"]
mod session_storage_bench;
#[path = "snapshot_bench.rs"]
mod snapshot_bench;
#[path = "sync_request_tests.rs"]
mod sync_request_tests;
#[path = "transcript_tests.rs"]
mod transcript_tests;
#[path = "worktree_tests.rs"]
mod worktree_tests;
mod doctor_tests {
    use super::*;
    use crate::codex_trust::{Report, Trust};
    use crate::doctor::Doctor;
    struct Setup;
    impl Setup {
        fn fixture() -> (Fixture, Value) {
            let f = Fixture::new();
            let config = json!({"apiUrl":"https://d.invalid","syncMinutes":1});
            Self::set(&f, "config", config);
            let now = db::now();
            let sync = json!({"online":true,"lastSync":now,"updatedAt":now});
            Self::set(&f, "sync", sync);
            let session = json!({"user":{"id":db::get(&f.db,"user").unwrap()},"apiUrl":"https://d.invalid","access_token":"SECRET_ACCESS","refresh_token":"SECRET_REFRESH","expires_at":chrono::Utc::now().timestamp()+3600});
            native::Hooks::install(&f.root).unwrap();
            for tool in ["claude", "codex"] {
                Self::set(
                    &f,
                    &format!("hookSeen:{tool}"),
                    json!("2001-01-01T00:00:00Z"),
                );
                Self::seen(&f, tool, &f.project);
            }
            (f, session)
        }
        fn seen(f: &Fixture, tool: &str, source: &Value) {
            let key = native::hook_seen_key(tool, source).unwrap();
            Self::set(f, &key, json!("2001-01-01T00:00:00Z"));
        }
        fn set(f: &Fixture, key: &str, value: Value) {
            db::set(&f.db, key, &value).unwrap();
        }
        fn check(f: &Fixture, session: db::Result<Value>) -> Doctor {
            Self::check_codex(f, session, |_| Trust::Trusted)
        }
        fn check_codex(
            f: &Fixture,
            session: db::Result<Value>,
            trust: impl Fn(&Path) -> Trust,
        ) -> Doctor {
            Self::check_report(f, session, |roots: &[PathBuf]| {
                Report::Folders(
                    roots
                        .iter()
                        .map(|root| (root.clone(), trust(root)))
                        .collect(),
                )
            })
        }
        fn check_report(
            f: &Fixture,
            session: db::Result<Value>,
            codex: impl Fn(&[PathBuf]) -> Report,
        ) -> Doctor {
            let report = Doctor::collect_with(Some(&f.db), session, &codex);
            for secret in ["SECRET_ACCESS", "SECRET_REFRESH", "SECRET_ERROR"] {
                assert!(!report.output.contains(secret));
            }
            report
        }
    }
    #[test]
    fn doctor_login_pass_fail_and_refresh_warning_continue_to_sync() {
        let (f, session) = Setup::fixture();
        let mut expired = session.clone();
        expired["expires_at"] = json!(0);
        let mut cases = vec![
            (Ok(session.clone()), 0, "PASS Login"),
            (Err("SECRET_ERROR".into()), 1, "FAIL Login"),
            (Ok(expired), 2, "WARN Login"),
        ];
        for (key, value) in [
            ("user", json!({"id":uuid::Uuid::new_v4().to_string()})),
            ("apiUrl", json!("https://another.invalid")),
            ("access_token", json!("")),
            ("refresh_token", json!("")),
        ] {
            let mut invalid = session.clone();
            invalid[key] = value;
            cases.push((Ok(invalid), 1, "FAIL Login"));
        }
        for (input, code, label) in cases {
            let before = db::get(&f.db, "sync").unwrap();
            let report = Setup::check(&f, input);
            assert_eq!(report.code, code);
            assert!(report.output.contains(label));
            assert!(report.output.contains("PASS Sync"));
            assert_eq!(db::get(&f.db, "sync").unwrap(), before);
        }
    }
    #[test]
    fn doctor_sync_freshness_allows_one_jitter_window_with_a_five_minute_floor() {
        let (f, session) = Setup::fixture();
        for (minutes, age, code) in [(1, 299, 0), (1, 301, 2), (10, 1319, 0), (10, 1321, 2)] {
            let config = json!({"apiUrl":"https://d.invalid","syncMinutes":minutes});
            Setup::set(&f, "config", config);
            let at = (chrono::Utc::now() - chrono::Duration::seconds(age)).to_rfc3339();
            let sync = json!({"online":true,"lastSync":at,"updatedAt":at});
            Setup::set(&f, "sync", sync);
            let report = Setup::check(&f, Ok(session.clone()));
            assert_eq!(report.code, code);
            assert_eq!(report.output.contains("last success is stale"), code == 2);
        }
        for (value, code) in [(Value::Null, 2), (json!({"lastSync":"SECRET_ERROR"}), 1)] {
            db::set(&f.db, "sync", &value).unwrap();
            assert_eq!(Setup::check(&f, Ok(session.clone())).code, code);
        }
    }
    #[test]
    fn doctor_reports_queue_and_sync_failure_without_changing_saved_work() {
        let (f, session) = Setup::fixture();
        let last = db::get(&f.db, "sync").unwrap()["lastSync"].clone();
        let id = f.project["id"].as_str().unwrap();
        let sql = "INSERT INTO outbox VALUES('queued',?,'/test','{}',NULL)";
        f.db.execute(sql, [id]).unwrap();
        let report = Setup::check(&f, Ok(session.clone()));
        assert_eq!(report.code, 2);
        assert!(report.output.contains("queued work; 1 queued"));
        let failure =
            json!({"online":false,"lastSync":last,"updatedAt":db::now(),"error":"SECRET_ERROR"});
        Setup::set(&f, "sync", failure);
        let report = Setup::check(&f, Ok(session));
        assert_eq!(report.code, 1);
        assert!(report.output.contains("FAIL Sync"));
        assert!(report.output.contains("recorded error present"));
        assert_eq!(f.outbox().len(), 1);
        assert_eq!(db::get(&f.db, "sync").unwrap()["lastSync"], last);
        let report = Doctor::collect(None, Err("SECRET_ERROR".into()));
        assert_eq!(report.code, 1);
        assert!(report.output.contains("FAIL Login"));
        assert!(report.output.contains("FAIL Sync"));
        assert!(!report.output.contains("SECRET_ERROR"));
        assert!(report.output.contains("FAIL Hooks"));
    }
    #[test]
    fn doctor_hooks_pass_with_old_activity_without_changing_the_files() {
        let (f, session) = Setup::fixture();
        let path = f.root.join(".claude/settings.local.json");
        let before = fs::read(&path).unwrap();
        let report = Setup::check(&f, Ok(session));
        assert_eq!(report.code, 0);
        assert!(report.output.contains("PASS claude hooks"));
        assert!(report.output.contains("PASS codex hooks"));
        assert!(report
            .output
            .contains("last seen in this folder 2001-01-01"));
        assert!(report.output.contains("trusted by Codex"));
        assert_eq!(fs::read(path).unwrap(), before);
    }
    #[test]
    fn doctor_reports_unseen_missing_and_malformed_hooks_and_keeps_checking() {
        let (f, session) = Setup::fixture();
        let key = native::hook_seen_key("claude", &f.project).unwrap();
        Setup::set(&f, &key, Value::Null);
        let report = Setup::check(&f, Ok(session.clone()));
        assert_eq!(report.code, 2);
        assert!(report.output.contains("WARN claude hooks"));
        assert_eq!(Setup::check(&f, Err("SECRET_ERROR".into())).code, 1);
        let path = f.root.join(".claude/settings.local.json");
        fs::remove_file(&path).unwrap();
        let report = Setup::check(&f, Ok(session.clone()));
        assert_eq!(report.code, 1);
        assert!(report.output.contains("FAIL claude hooks: missing hooks"));
        assert!(report.output.contains("PASS codex hooks"));
        assert!(!path.exists());
        fs::write(f.root.join(".codex/hooks.json"), "[").unwrap();
        let report = Setup::check(&f, Ok(session));
        assert!(report.output.contains("FAIL claude hooks"));
        assert!(report
            .output
            .contains("FAIL codex hooks: malformed configuration"));
    }
    #[test]
    fn doctor_checks_each_connected_source_and_ignores_removed_sources() {
        let (f, session) = Setup::fixture();
        let second = f.root.join("second");
        fs::create_dir(&second).unwrap();
        native::Hooks::install(&second).unwrap();
        let mut project = f.project.clone();
        project["path"] = Value::Null;
        project["sources"] = json!([{"id":"one","path":f.root},{"id":"two","path":second},{"id":"old","path":"/not-a-connected-source","removedAt":db::now()}]);
        let id = project["id"].as_str().unwrap();
        db::upsert(&f.db, "projects", id, "", &project).unwrap();
        fs::remove_file(f.root.join(".claude/settings.local.json")).unwrap();
        let report = Setup::check(&f, Ok(session));
        assert_eq!(report.code, 1);
        assert_eq!(report.output.matches("claude hooks:").count(), 2);
        assert_eq!(report.output.matches("codex hooks:").count(), 2);
        assert!(!report.output.contains("/not-a-connected-source"));
    }
    #[test]
    fn doctor_ignores_unconnected_sources_alongside_healthy_connected_folders() {
        let (f, session) = Setup::fixture();
        let mut project = f.project.clone();
        project["path"] = Value::Null;
        project["sources"] = json!([
            {"id":"connected","path":f.root},
            {"id":"disconnected","path":null,"folderIdentity":null},
            {"id":"remote"}
        ]);
        let id = project["id"].as_str().unwrap();
        db::upsert(&f.db, "projects", id, "", &project).unwrap();
        for tool in ["claude", "codex"] {
            Setup::seen(&f, tool, &json!({"sourceId":"connected"}));
        }
        let report = Setup::check(&f, Ok(session));
        assert_eq!(report.code, 0, "{}", report.output);
        assert_eq!(report.output.matches("PASS claude hooks:").count(), 1);
        assert_eq!(report.output.matches("PASS codex hooks:").count(), 1);
        assert!(!report.output.contains("WARN Hooks"));
    }
    #[test]
    fn doctor_reports_no_connected_folders_for_unconnected_registrations() {
        let (f, session) = Setup::fixture();
        let mut project = f.project.clone();
        project["path"] = Value::Null;
        for sources in [
            json!([{"id":"disconnected","path":null}, {"id":"remote"}]),
            Value::Null,
        ] {
            project["sources"] = sources;
            let id = project["id"].as_str().unwrap();
            db::upsert(&f.db, "projects", id, "", &project).unwrap();
            let report = Setup::check(&f, Ok(session.clone()));
            assert_eq!(report.code, 2, "{}", report.output);
            assert!(report
                .output
                .contains("WARN Hooks: No connected source folders to inspect."));
            assert!(!report.output.contains("Source folder unavailable"));
            assert!(!report.output.contains("claude hooks:"));
            assert!(!report.output.contains("codex hooks:"));
        }
    }
    #[test]
    fn doctor_reports_unreadable_hooks_and_unavailable_or_disconnected_sources() {
        let (f, session) = Setup::fixture();
        let path = f.root.join(".claude/settings.local.json");
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        let report = Setup::check(&f, Ok(session.clone()));
        assert_eq!(report.code, 1);
        assert!(report.output.contains("FAIL claude hooks: file unreadable"));
        fs::remove_dir_all(&f.root).unwrap();
        let report = Setup::check(&f, Ok(session.clone()));
        assert_eq!(report.code, 2);
        assert!(report.output.contains("Source folder unavailable"));
        f.db.execute("DELETE FROM projects", []).unwrap();
        let report = Setup::check(&f, Ok(session));
        assert_eq!(report.code, 2);
        assert!(report.output.contains("No connected source folders"));
    }
    #[test]
    fn doctor_fails_codex_hooks_that_codex_skips_with_the_reason() {
        let (f, session) = Setup::fixture();
        for (trust, expected) in [
            (Trust::FolderNotTrusted, "the folder isn't trusted in Codex"),
            (Trust::FolderUntrusted, "it's marked untrusted in Codex"),
            (
                Trust::HooksNotApproved,
                "Thencee's hooks haven't been approved",
            ),
            (
                Trust::HooksChanged,
                "Thencee's hooks changed since they were approved",
            ),
            (Trust::HooksDisabled, "Codex hooks are turned off"),
        ] {
            let report = Setup::check_codex(&f, Ok(session.clone()), |_| trust.clone());
            assert_eq!(report.code, 1, "{}", report.output);
            assert!(
                report.output.contains("FAIL codex hooks:"),
                "{}",
                report.output
            );
            assert!(report.output.contains(expected), "{}", report.output);
            assert!(report.output.contains("PASS claude hooks"));
            let codex = report
                .output
                .lines()
                .find(|l| l.contains("codex hooks:"))
                .unwrap();
            assert!(!codex.contains("last seen"), "{codex}");
        }
        let unknown = Setup::check_codex(&f, Ok(session.clone()), |_| Trust::Unknown("x".into()));
        assert_eq!(unknown.code, 2);
        assert!(unknown.output.contains("WARN codex hooks"));
        for (codex, expected) in [
            (Report::Unsupported, "this Codex version can't report"),
            (
                Report::Unavailable("Install codex".into()),
                "couldn't ask Codex",
            ),
        ] {
            let report = Setup::check_report(&f, Ok(session.clone()), |_| match &codex {
                Report::Unsupported => Report::Unsupported,
                Report::Unavailable(reason) => Report::Unavailable(reason.clone()),
                Report::Folders(_) => unreachable!(),
            });
            assert_eq!(report.code, 2, "{}", report.output);
            assert!(report.output.contains(expected), "{}", report.output);
        }
    }
    #[test]
    fn doctor_asks_codex_once_and_only_about_folders_with_correct_codex_hooks() {
        let (f, session) = Setup::fixture();
        let second = f.root.join("second");
        fs::create_dir(&second).unwrap();
        native::Hooks::install(&second).unwrap();
        fs::write(second.join(".codex/hooks.json"), "[").unwrap();
        let mut project = f.project.clone();
        project["path"] = Value::Null;
        project["sources"] = json!([{"id":"one","path":f.root},{"id":"two","path":second}]);
        let id = project["id"].as_str().unwrap();
        db::upsert(&f.db, "projects", id, "", &project).unwrap();
        let calls = std::cell::RefCell::new(Vec::new());
        let report = Setup::check_report(&f, Ok(session), |roots: &[PathBuf]| {
            calls.borrow_mut().push(roots.to_vec());
            Report::Folders(
                roots
                    .iter()
                    .map(|root| (root.clone(), Trust::Trusted))
                    .collect(),
            )
        });
        assert_eq!(*calls.borrow(), vec![vec![f.root.clone()]]);
        assert!(report
            .output
            .contains("FAIL codex hooks: malformed configuration"));
        assert_eq!(
            report
                .output
                .matches("no activity recorded in this folder yet")
                .count(),
            3
        );
    }
}
#[path = "global_skill_tests.rs"]
mod global_skill_tests;
#[path = "governance_tests.rs"]
mod governance_tests;
#[path = "handoff_tests.rs"]
mod handoff_tests;
#[path = "hook_capture_tests.rs"]
mod hook_capture_tests;
#[path = "knowledge_role_tests.rs"]
mod knowledge_role_tests;
#[path = "local_resource_tests.rs"]
mod local_resource_tests;
#[path = "memory_context_tests.rs"]
mod memory_context_tests;
#[path = "menu_bar_tests.rs"]
mod menu_bar_tests;
#[path = "plan_tests.rs"]
mod plan_tests;
#[path = "plugin_connection_tests.rs"]
mod plugin_connection_tests;
#[path = "plugin_mcp_tests.rs"]
mod plugin_mcp_tests;
#[path = "plugin_operations_tests.rs"]
mod plugin_operations_tests;
#[path = "private_cloud_tests.rs"]
mod private_cloud_tests;
#[path = "project_conflict_tests.rs"]
mod project_conflict_tests;
#[path = "project_export_tests.rs"]
mod project_export_tests;
#[path = "project_restore_tests.rs"]
mod project_restore_tests;
#[path = "repository_tests.rs"]
mod repository_tests;
#[path = "resource_command_tests.rs"]
mod resource_command_tests;
#[path = "scan_cache_tests.rs"]
mod scan_cache_tests;
#[path = "selective_sharing_tests.rs"]
mod selective_sharing_tests;
#[path = "session_compatibility_tests.rs"]
mod session_compatibility_tests;
#[path = "session_launcher_tests.rs"]
mod session_launcher_tests;
#[path = "session_redaction_tests.rs"]
mod session_redaction_tests;
#[path = "session_snapshot_tests.rs"]
mod session_snapshot_tests;
#[path = "sharing_tests.rs"]
mod sharing_tests;
#[path = "source_tests.rs"]
mod source_tests;
#[path = "tools_during_sync_tests.rs"]
mod tools_during_sync_tests;
#[path = "updates_tests.rs"]
mod updates_tests;
#[path = "upload_review_tests.rs"]
mod upload_review_tests;

#[test]
fn retired_sharing_preference_preserves_pending_data() {
    let f = Fixture::new();
    let mut project = f.project.clone();
    project["sharing"] = json!({"env":true,"memory":true,"skill":true,"session":true,"plan":true});
    let id = project["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", id, "", &project).unwrap();
    assert!(!crate::projects::sharing_allowed(&project, "env"));
    assert!(!crate::projects::sharing_allowed(&f.project, "env"));
    assert!(crate::projects::sharing_allowed(&project, "skill"));
    let pending =
        json!({"header":{"manifest":{"projectId":id}},"ciphertext":"retained encrypted payload"});
    db::set(&f.db, "env:test:pending:publication", &pending).unwrap();
    let snapshot = crate::commands::snapshot().unwrap();
    assert_eq!(snapshot["managedProjects"][0]["pendingChanges"], 0);
    assert_eq!(
        db::get(&f.db, "env:test:pending:publication").unwrap(),
        pending
    );
    assert_eq!(
        crate::governance::project(&f.db, id).unwrap()["sharing"]["env"],
        true
    );
}
#[test]
fn digest_preserves_sha256_hex_vectors() {
    assert_eq!(
        db::digest(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        db::digest(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn sync_yields_to_waiting_imports_without_claiming_a_completed_sync() {
    use fs2::FileExt;
    let f = Fixture::new();
    let previous = json!({"online":true,"lastSync":"2026-10-21T00:00:00Z"});
    db::set(&f.db, "sync", &previous).unwrap();
    fs::write(f.root.join("CLAUDE.md"), "Local instructions\n").unwrap();
    let waiting = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(db::root().unwrap().join("workspace-waiters.lock"))
        .unwrap();
    FileExt::lock_shared(&waiting).unwrap();
    assert!(crate::projects::foreground_waiting().unwrap());
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(sync::once())
        .unwrap();
    assert_eq!(db::get(&f.db, "sync").unwrap(), previous);
    assert!(db::get(&f.db, "syncProgress").unwrap().is_null());
    assert!(f.outbox().is_empty());
    assert!(f.resources().is_empty());
    drop(waiting);
    assert!(!crate::projects::foreground_waiting().unwrap());
    let _lock = crate::projects::wait_for_lock(std::time::Duration::from_millis(20)).unwrap();
}

#[test]
fn project_setup_wait_signals_sync_and_stops_when_cancelled() {
    let _f = Fixture::new();
    let held = crate::projects::lock().unwrap();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let waiter = {
        let cancel = cancel.clone();
        std::thread::spawn(move || {
            crate::projects::wait_for_lock_unless(std::time::Duration::from_secs(5), || {
                cancel.load(std::sync::atomic::Ordering::SeqCst)
            })
            .map(drop)
        })
    };
    while !crate::projects::foreground_waiting().unwrap() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        waiter.join().unwrap().unwrap_err(),
        crate::projects::LOCK_WAIT_CANCELLED
    );
    assert!(crate::projects::try_lock().unwrap().is_none());
    assert!(!crate::projects::foreground_waiting().unwrap());
    drop(held);
    let _lock =
        crate::projects::wait_for_lock_unless(std::time::Duration::from_millis(20), || false)
            .unwrap();
}

#[test]
fn shared_workspace_wait_runs_beside_project_syncs_and_gives_up_on_exclusive_holders() {
    let f = Fixture::new();
    let project_sync = crate::projects::try_lock_scope(f.project["id"].as_str())
        .unwrap()
        .unwrap();
    let started = std::time::Instant::now();
    let shared = crate::projects::wait_for_shared_lock(std::time::Duration::from_secs(5)).unwrap();
    assert!(shared.is_some() && started.elapsed() < std::time::Duration::from_secs(1));
    drop((shared, project_sync));
    let exclusive = crate::projects::lock().unwrap();
    let waiter = std::thread::spawn(|| {
        crate::projects::wait_for_shared_lock(std::time::Duration::from_millis(300))
            .map(|lock| lock.is_some())
    });
    // It doesn't ask the holder to yield, as a foreground wait does.
    while !waiter.is_finished() {
        assert!(!crate::projects::foreground_waiting().unwrap());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!waiter.join().unwrap().unwrap());
    drop(exclusive);
}

#[test]
fn scope_wait_runs_beside_other_projects_syncs_and_gives_up_busy() {
    let f = Fixture::new();
    let project = f.project["id"].as_str().unwrap().to_owned();
    let other_sync = crate::projects::try_lock_scope(Some("other"))
        .unwrap()
        .unwrap();
    let started = std::time::Instant::now();
    let lock =
        crate::projects::wait_for_scope(Some(&project), std::time::Duration::from_secs(5)).unwrap();
    assert!(lock.is_some() && started.elapsed() < std::time::Duration::from_secs(1));
    drop(lock);
    // The whole workspace waits for every sync, and a project for its own.
    // Neither asks the sync to yield.
    let project_sync = crate::projects::try_lock_scope(Some(&project))
        .unwrap()
        .unwrap();
    for scope in [None, Some(project.clone())] {
        let started = std::time::Instant::now();
        let waiter = std::thread::spawn(move || {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(crate::projects::wait_for_scope_async(
                    scope,
                    std::time::Duration::from_millis(300),
                ))
                .err()
        });
        while !waiter.is_finished() {
            assert!(started.elapsed() < std::time::Duration::from_secs(5));
            assert!(!crate::projects::foreground_waiting().unwrap());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(started.elapsed() >= std::time::Duration::from_millis(300));
        assert!(waiter
            .join()
            .unwrap()
            .is_some_and(|error| error.starts_with("A sync or project operation is in progress")));
    }
    drop((project_sync, other_sync));
}

#[test]
fn remembering_a_project_ignores_older_selection_requests() {
    let fixture = Fixture::new();
    let origin = "https://workspace.example";
    let account = uuid::Uuid::new_v4().to_string();
    db::set(&fixture.db, "config", &json!({"apiUrl": origin})).unwrap();
    db::profile(&account).unwrap();
    let db = db::open().unwrap();
    db::set(&db, "user", &json!(account)).unwrap();
    for id in ["first", "last"] {
        db::upsert(&db, "projects", id, "", &json!({"id": id, "name": id})).unwrap();
    }
    let snapshot = || crate::commands::snapshot().unwrap();
    let epoch = snapshot()["projectSelectionEpoch"].as_u64().unwrap();
    let remember = |id: &str, order| {
        crate::commands::remember_project(id.into(), account.clone(), origin.into(), order)
            .unwrap();
    };

    remember("last", [epoch, 2]);
    remember("first", [epoch, 1]);
    assert_eq!(snapshot()["lastProjectId"], "last");

    let reopened = snapshot()["projectSelectionEpoch"].as_u64().unwrap();
    remember("first", [reopened, 1]);
    remember("last", [epoch, 3]);
    assert_eq!(snapshot()["lastProjectId"], "first");
}

#[test]
fn snapshot_handles_legacy_sync_without_review_requests() {
    let f = Fixture::new();
    let key = format!("requests:{}", f.project["id"].as_str().unwrap());
    db::set(&f.db, &key, &Value::Null).unwrap();
    assert_eq!(
        crate::commands::snapshot().unwrap()["reviewRequests"],
        json!([])
    );

    let requests = json!([{"id":"request","status":"pending"}]);
    db::set(&f.db, &key, &requests).unwrap();
    assert_eq!(
        crate::commands::snapshot().unwrap()["reviewRequests"],
        requests
    );
}

#[test]
fn removed_projects_stay_removed_and_keep_source_files() {
    let f = Fixture::new();
    let id = f.project["id"].as_str().unwrap();
    let file = f.root.join("CLAUDE.md");
    fs::write(&file, "Keep my local work\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(!f.resources().is_empty());
    assert!(!f.outbox().is_empty());
    let lock = crate::projects::lock().unwrap();
    assert!(crate::projects::lock().is_err());
    drop(lock);
    crate::projects::remove_local(&f.db, id).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "Keep my local work\n");
    assert!(f.resources().is_empty());
    assert!(f.outbox().is_empty());
    assert!(crate::projects::active(&f.db, id).is_err());
    crate::projects::merge_catalog(
        &f.db,
        &json!([{"id":id,"name":"Cloud name","role":"owner","archivedAt":null}]),
    )
    .unwrap();
    let p = db::rows(&f.db, "SELECT value FROM projects WHERE id=?", &[&id])
        .unwrap()
        .remove(0);
    assert_eq!(p["hidden"], true);
    assert!(p["path"].is_null());
    let snap = crate::commands::snapshot().unwrap();
    assert!(snap["projects"].as_array().unwrap().is_empty());
    assert!(snap["resources"].as_array().unwrap().is_empty());
    assert_eq!(snap["managedProjects"][0]["id"], id);
    assert!(crate::commands::connect_project(id.into(), f.root.to_string_lossy().into()).is_err());
    crate::projects::merge_catalog(&f.db, &json!([])).unwrap();
    assert_eq!(
        db::rows(&f.db, "SELECT value FROM projects WHERE id=?", &[&id]).unwrap()[0]["revoked"],
        true
    );
}

#[test]
fn detach_and_local_removal_clear_only_their_pending_session_rebuild_state() {
    for detach in [true, false] {
        let f = Fixture::new();
        let id = f.project["id"].as_str().unwrap();
        fs::write(f.root.join("CLAUDE.md"), "Keep my local work\n").unwrap();
        indexer::scan(&f.db, &f.project).unwrap();
        let mut keys = Vec::new();
        for queued in f.outbox() {
            let key = format!("sessionOutboxRedaction:{}", queued["id"].as_str().unwrap());
            db::set(&f.db, &key, &json!({"drop":true})).unwrap();
            keys.push(key);
        }
        assert!(!keys.is_empty());
        if !detach {
            db::set(
                &f.db,
                "sessionCopy:orphan",
                &json!({"source":{"projectId":id}}),
            )
            .unwrap();
            db::set(
                &f.db,
                "sessionOutboxRedaction:orphan",
                &json!({"drop":true}),
            )
            .unwrap();
            keys.extend([
                "sessionCopy:orphan".into(),
                "sessionOutboxRedaction:orphan".into(),
            ]);
        }
        db::set(&f.db, "sessionOutboxRedaction:other", &json!({"drop":true})).unwrap();
        if detach {
            crate::governance::DetachProject::detach_project(&f.db, id).unwrap();
        } else {
            crate::projects::remove_local(&f.db, id).unwrap();
        }
        for key in keys {
            assert!(db::get(&f.db, &key).unwrap().is_null(), "{key}");
        }
        assert_eq!(
            db::get(&f.db, "sessionOutboxRedaction:other").unwrap(),
            json!({"drop":true})
        );
        assert_eq!(
            fs::read_to_string(f.root.join("CLAUDE.md")).unwrap(),
            "Keep my local work\n"
        );
    }
}

#[test]
fn archived_projects_keep_their_mapping_but_are_excluded_from_active_work() {
    let f = Fixture::new();
    let id = f.project["id"].as_str().unwrap();
    crate::projects::merge_catalog(&f.db,&json!([{"id":id,"name":"test","role":"owner","archivedAt":"2026-10-03T00:00:00Z","lifecycleRevision":1}])).unwrap();
    assert!(crate::projects::active(&f.db, id).is_err());
    assert!(crate::commands::snapshot().unwrap()["projects"]
        .as_array()
        .unwrap()
        .is_empty());
    crate::projects::merge_catalog(
        &f.db,
        &json!([{"id":id,"name":"test","role":"owner","archivedAt":null,"lifecycleRevision":0}]),
    )
    .unwrap();
    assert!(crate::projects::active(&f.db, id).is_err());
    crate::projects::merge_catalog(
        &f.db,
        &json!([{"id":id,"name":"test","role":"owner","archivedAt":null,"lifecycleRevision":2}]),
    )
    .unwrap();
    crate::projects::active(&f.db, id).unwrap();
    assert_eq!(
        db::rows(&f.db, "SELECT value FROM projects WHERE id=?", &[&id]).unwrap()[0]["path"],
        f.project["path"]
    );
}

#[test]
fn deleted_projects_leave_the_active_list_but_keep_their_row() {
    let f = Fixture::new();
    let id = f.project["id"].as_str().unwrap();
    crate::projects::merge_catalog(
        &f.db,
        &json!([{"id":id,"name":"test","role":"member","lifecycleRevision":3}]),
    )
    .unwrap();
    crate::projects::merge_catalog(&f.db,&json!([{"id":id,"name":"test","deletedAt":"2026-01-01T00:00:00Z","purgeAfter":"2026-01-31T00:00:00Z"}])).unwrap();
    let saved = db::rows(&f.db, "SELECT value FROM projects WHERE id=?", &[&id])
        .unwrap()
        .remove(0);
    assert_eq!(saved["deletedAt"], "2026-01-01T00:00:00Z");
    assert_eq!(saved["purgeAfter"], "2026-01-31T00:00:00Z");
    assert!(saved["revoked"].is_null());
    assert_eq!(saved["path"], f.project["path"]);
    assert_eq!(saved["lifecycleRevision"], 3);
    assert!(crate::projects::active(&f.db, id).is_err());
    crate::projects::merge_catalog(
        &f.db,
        &json!([{"id":id,"deletedAt":"2026-01-01T00:00:00Z","purged":true}]),
    )
    .unwrap();
    let saved = db::rows(&f.db, "SELECT value FROM projects WHERE id=?", &[&id])
        .unwrap()
        .remove(0);
    assert_eq!(saved["purged"], true);
    assert_eq!(saved["name"], "test");
    assert!(crate::projects::active(&f.db, id).is_err());
    crate::projects::merge_catalog(
        &f.db,
        &json!([{"id":id,"name":"test","role":"member","lifecycleRevision":4}]),
    )
    .unwrap();
    let saved = db::rows(&f.db, "SELECT value FROM projects WHERE id=?", &[&id])
        .unwrap()
        .remove(0);
    assert_eq!(saved["purged"], true);
    assert_eq!(saved["path"], f.project["path"]);
    assert!(crate::projects::active(&f.db, id).is_err());
}

#[test]
fn recoverable_project_deletion_requires_advertised_server_support() {
    for caps in [
        json!({}),
        json!({"lifecycle":1}),
        json!({"softDelete":0}),
        json!({"softDelete":"1"}),
    ] {
        assert!(crate::projects::require_soft_delete(&caps)
            .unwrap_err()
            .contains("Update the server"));
    }
    crate::projects::require_soft_delete(&json!({"lifecycle":1,"softDelete":1})).unwrap();
}

#[test]
fn a_successful_soft_delete_pauses_even_with_an_older_minimal_receipt() {
    let f = Fixture::new();
    let id = f.project["id"].as_str().unwrap();
    f.db.mark_deleted(
        id,
        &json!({"projectId":id,"action":"delete","lifecycleRevision":1}),
    )
    .unwrap();
    assert!(crate::projects::active(&f.db, id).is_err());
    let saved = db::rows(&f.db, "SELECT value FROM projects WHERE id=?", &[&id])
        .unwrap()
        .remove(0);
    assert!(saved["deletedAt"].is_string());
    assert!(
        saved["purgeAfter"].is_null(),
        "Do not fabricate a restore deadline"
    );
    assert_eq!(saved["path"], f.project["path"]);
}

#[test]
fn deleted_owner_catalog_refreshes_recovery_metadata_on_existing_and_fresh_macs() {
    let mut f = Fixture::new();
    let id = f.project["id"].as_str().unwrap().to_string();
    let source = uuid::Uuid::new_v4().to_string();
    f.project["role"] = json!("owner");
    f.project["lifecycleRevision"] = json!(1);
    f.project["sources"] = json!([{"id":source,"name":"repo","path":f.root,"folderIdentity":indexer::folder_identity(&f.root).unwrap()}]);
    db::upsert(&f.db, "projects", &id, &id, &f.project).unwrap();
    let deleted = json!([{"id":id,"name":"test","role":"owner","lifecycleRevision":2,"deletedAt":"2026-11-19T00:00:00Z","archivedAt":"2026-11-19T00:00:00Z","purgeAfter":"2026-12-19T00:00:00Z","sources":[{"id":source,"name":"repo"}]}]);
    crate::projects::merge_catalog(&f.db, &deleted).unwrap();
    let saved = db::rows(&f.db, "SELECT value FROM projects WHERE id=?", &[&id])
        .unwrap()
        .remove(0);
    assert_eq!(saved["role"], "owner");
    assert_eq!(saved["lifecycleRevision"], 2);
    assert_eq!(saved["sources"][0]["path"], json!(f.root));
    assert!(crate::projects::active(&f.db, &id).is_err());

    crate::projects::merge_catalog(
        &f.db,
        &json!([{"id":id,"name":"test","role":"owner","lifecycleRevision":1}]),
    )
    .unwrap();
    assert!(crate::projects::active(&f.db, &id).is_err());
    crate::projects::merge_catalog(&f.db, &json!([{"id":id,"name":"test","role":"owner","lifecycleRevision":3,"sources":[{"id":source,"name":"repo"}]}])).unwrap();
    crate::projects::active(&f.db, &id).unwrap();
    let restored = db::rows(&f.db, "SELECT value FROM projects WHERE id=?", &[&id])
        .unwrap()
        .remove(0);
    assert_eq!(restored["sources"][0]["path"], json!(f.root));

    f.db.execute("DELETE FROM projects", []).unwrap();
    crate::projects::merge_catalog(&f.db, &deleted).unwrap();
    let fresh = db::rows(&f.db, "SELECT value FROM projects WHERE id=?", &[&id])
        .unwrap()
        .remove(0);
    assert_eq!(fresh["role"], "owner");
    assert_eq!(fresh["lifecycleRevision"], 2);
    assert_eq!(fresh["purgeAfter"], "2026-12-19T00:00:00Z");
}

#[test]
fn reduced_deleted_member_rows_order_lifecycle_and_update_membership_without_losing_bindings() {
    let mut f = Fixture::new();
    let id = f.project["id"].as_str().unwrap().to_string();
    f.project["role"] = json!("owner");
    f.project["lifecycleRevision"] = json!(2);
    f.project["revoked"] = json!(true);
    f.project["detachedAt"] = json!("2026-11-18T00:00:00Z");
    db::upsert(&f.db, "projects", &id, &id, &f.project).unwrap();
    let deleted = json!([{"id":id,"name":"test","role":"admin","lifecycleRevision":3,"deletedAt":"2026-11-19T00:00:00Z","purgeAfter":"2026-12-19T00:00:00Z"}]);
    crate::projects::merge_catalog(&f.db, &deleted).unwrap();
    let saved = db::rows(&f.db, "SELECT value FROM projects WHERE id=?", &[&id])
        .unwrap()
        .remove(0);
    assert_eq!(saved["role"], "admin");
    assert_eq!(saved["lifecycleRevision"], 3);
    assert!(saved["revoked"].is_null() && saved["detachedAt"].is_null());
    assert_eq!(saved["path"], f.project["path"]);
    crate::projects::merge_catalog(
        &f.db,
        &json!([{"id":id,"name":"test","role":"member","lifecycleRevision":4}]),
    )
    .unwrap();
    crate::projects::merge_catalog(&f.db, &deleted).unwrap();
    crate::projects::active(&f.db, &id).unwrap();
}

#[test]
fn snapshot_lists_archived_owned_projects_even_when_hidden() {
    let f = Fixture::new();
    let id = f.project["id"].as_str().unwrap();
    let mut project = f.project.clone();
    project["role"] = json!("owner");
    project["archivedAt"] = json!("2026-01-01T00:00:00Z");
    project["hidden"] = json!(true);
    db::upsert(&f.db, "projects", id, id, &project).unwrap();
    let state = crate::commands::snapshot().unwrap();
    assert!(state["projects"].as_array().unwrap().is_empty());
    assert_eq!(state["archivedProjects"][0]["id"], id);
    project["role"] = json!("member");
    db::upsert(&f.db, "projects", id, id, &project).unwrap();
    assert!(crate::commands::snapshot().unwrap()["archivedProjects"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn snapshot_lists_deleted_owned_projects_until_they_are_purged() {
    let f = Fixture::new();
    let id = f.project["id"].as_str().unwrap();
    crate::projects::merge_catalog(
        &f.db,
        &json!([{"id":id,"name":"test","role":"owner","lifecycleRevision":1}]),
    )
    .unwrap();
    f.db.mark_deleted(
        id,
        &json!({
            "deletedAt":"2026-01-01T00:00:00Z",
            "purgeAfter":"2026-01-31T00:00:00Z",
            "lifecycleRevision":2
        }),
    )
    .unwrap();
    let snapshot = crate::commands::snapshot().unwrap();
    assert!(snapshot["projects"].as_array().unwrap().is_empty());
    assert_eq!(snapshot["deletedProjects"][0]["id"], id);
    assert_eq!(
        snapshot["deletedProjects"][0]["purgeAfter"],
        "2026-01-31T00:00:00Z"
    );
    crate::projects::merge_catalog(
        &f.db,
        &json!([{"id":id,"name":"test","deletedAt":"2026-01-01T00:00:00Z","purged":true}]),
    )
    .unwrap();
    assert!(crate::commands::snapshot().unwrap()["deletedProjects"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn a_restored_project_clears_the_errors_its_403_left() {
    let f = Fixture::new();
    let id = f.project["id"].as_str().unwrap();
    let delete = || {
        crate::projects::merge_catalog(&f.db,&json!([{"id":id,"deletedAt":"2026-01-01T00:00:00Z","purgeAfter":"2026-01-31T00:00:00Z"}])).unwrap()
    };
    let restore = |revision: i64| {
        crate::projects::merge_catalog(
            &f.db,
            &json!([{"id":id,"name":"test","role":"member","lifecycleRevision":revision}]),
        )
        .unwrap()
    };
    let queued = |row: &str| {
        f.db.query_row("SELECT error FROM outbox WHERE id=?", [row], |r| {
            r.get::<_, Option<String>>(0)
        })
        .unwrap()
    };
    for (id, error) in [
        ("refused", "403: project_deleted: Project is deleted"),
        ("offline", "503: Service unavailable"),
    ] {
        f.db.execute(
            "INSERT INTO outbox VALUES(?,?,'/v2/sync/push','{}',?)",
            rusqlite::params![id, f.project["id"].as_str(), error],
        )
        .unwrap();
    }
    delete();
    assert!(crate::projects::active(&f.db, id).is_err());
    assert_eq!(
        queued("refused"),
        Some("403: project_deleted: Project is deleted".into())
    );
    restore(1);
    crate::projects::active(&f.db, id).unwrap();
    assert_eq!(queued("refused"), None);
    assert_eq!(queued("offline"), Some("503: Service unavailable".into()));
    f.db.execute(
        "UPDATE outbox SET error='403: project_deleted: Project is deleted' WHERE id='refused'",
        [],
    )
    .unwrap();
    delete();
    crate::projects::merge_catalog(&f.db,&json!([{"id":id,"name":"test","role":"member","archivedAt":"2026-01-02T00:00:00Z","lifecycleRevision":2}])).unwrap();
    assert!(crate::projects::active(&f.db, id).is_err());
    assert_eq!(
        queued("refused"),
        Some("403: project_deleted: Project is deleted".into())
    );
    crate::projects::merge_catalog(
        &f.db,
        &json!([{"id":id,"name":"test","role":"member","archivedAt":null,"lifecycleRevision":3}]),
    )
    .unwrap();
    crate::projects::active(&f.db, id).unwrap();
    assert_eq!(queued("refused"), None);
}

#[test]
fn snapshot_keeps_archived_deleted_and_removed_projects_visible_until_hidden() {
    let f = Fixture::new();
    let id = f.project["id"].as_str().unwrap();
    let snapshot = || crate::commands::snapshot().unwrap();
    crate::projects::merge_catalog(&f.db,&json!([{"id":id,"name":"test","role":"member","archivedAt":"2026-10-03T00:00:00Z","lifecycleRevision":1}])).unwrap();
    let state = snapshot();
    assert!(state["projects"].as_array().unwrap().is_empty());
    assert_eq!(state["inactive"].as_array().unwrap().len(), 1);
    assert_eq!(state["inactive"][0]["archivedAt"], "2026-10-03T00:00:00Z");
    assert!(state["inactive"][0]["deletedAt"].is_null());
    crate::projects::merge_catalog(&f.db,&json!([{"id":id,"name":"test","deletedAt":"2026-01-01T00:00:00Z","purgeAfter":"2026-01-31T00:00:00Z"}])).unwrap();
    let state = snapshot();
    assert!(state["projects"].as_array().unwrap().is_empty());
    assert_eq!(state["inactive"][0]["purgeAfter"], "2026-01-31T00:00:00Z");
    crate::projects::merge_catalog(&f.db, &json!([])).unwrap();
    let state = snapshot();
    assert_eq!(state["inactive"][0]["revoked"], true);
    assert!(state["inactive"][0]["detachedAt"].is_string());
    crate::projects::remove_local(&f.db, id).unwrap();
    assert!(snapshot()["inactive"].as_array().unwrap().is_empty());
}

#[test]
fn exporting_a_project_writes_cached_resources_and_drafts() {
    let f = Fixture::new();
    let id = f.project["id"].as_str().unwrap();
    let cached = b"# Cached memory\n";
    let draft = b"# Unpublished draft\n";
    let resource = json!({"resourceId":"cached","projectId":id,"kind":"memory","source":"shared","logicalPath":"knowledge/cached.md","title":"Cached","deleted":false,"files":[{"path":"content.md","hash":db::blob(cached).unwrap(),"size":cached.len(),"executable":false}]});
    db::upsert(&f.db, "resources", "cached", id, &resource).unwrap();
    let queued = json!({"id":"draft","projectId":id,"status":"local","createdAt":db::now(),"resource":{"resourceId":"draft-resource","kind":"memory","source":"shared","logicalPath":"knowledge/draft.md","title":"Draft","deleted":false,"files":[{"path":"content.md","hash":db::blob(draft).unwrap(),"size":draft.len(),"executable":false}]}});
    db::upsert(&f.db, "drafts", "draft", id, &queued).unwrap();
    let path = f.root.join("project.zip");
    bundles::export_project(&db::CacheScope::current().unwrap(), id, &path).unwrap();
    let mut zip = zip::ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
    let mut names = Vec::new();
    for index in 0..zip.len() {
        names.push(zip.by_index(index).unwrap().name().unwrap().to_string());
    }
    let memory_hash = db::blob(cached).unwrap();
    let draft_hash = db::blob(draft).unwrap();
    for name in [
        "project.json".to_string(),
        "resources/cached/resource.json".to_string(),
        format!("resources/cached/blobs/{memory_hash}"),
        "drafts/draft/draft.json".to_string(),
        format!("drafts/draft/blobs/{draft_hash}"),
    ] {
        assert!(names.contains(&name), "missing {name}: {names:?}");
    }
    let mut header = String::new();
    zip.by_name("project.json")
        .unwrap()
        .read_to_string(&mut header)
        .unwrap();
    let header: Value = serde_json::from_str(&header).unwrap();
    assert_eq!(header["project"]["name"], "test");
    assert_eq!(header["resources"], 1);
    assert_eq!(header["drafts"], 1);
    let mut blob = Vec::new();
    zip.by_name(&format!("drafts/draft/blobs/{draft_hash}"))
        .unwrap()
        .read_to_end(&mut blob)
        .unwrap();
    assert_eq!(blob, draft);
    assert_eq!(f.resources().len(), 1);
    assert_eq!(
        db::rows(&f.db, "SELECT value FROM drafts", &[])
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn deleting_a_project_with_queued_changes_is_refused() {
    let f = Fixture::new();
    let id = f.project["id"].as_str().unwrap();
    f.db.execute(
        "INSERT INTO outbox VALUES('queued',?,'/test','{}',NULL)",
        [id],
    )
    .unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    for action in ["delete", "purge"] {
        let error = runtime
            .block_on(crate::projects::project_command(
                action.into(),
                json!({"projectId":id,"expectedRevision":0,"confirmation":"test"}),
            ))
            .unwrap_err();
        assert!(
            error.contains("before deleting this project"),
            "{action}: {error}"
        );
    }
    assert_eq!(f.outbox().len(), 1);
}

#[tokio::test]
async fn deleting_a_project_during_another_projects_sync() {
    use crate::sync_queue::{Outcome, Priority, SyncQueue};
    use crate::sync_schedule::Interval;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let f = Fixture::new();
    let a = f.project["id"].as_str().unwrap();
    let b = uuid::Uuid::new_v4().to_string();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    db::set(&f.db, "config", &json!({"apiUrl":url})).unwrap();
    crate::test_support::install_memory_keychain();
    let owner = db::get(&f.db, "user").unwrap().as_str().unwrap().to_owned();
    crate::auth::test_session(&json!({
        "user":{"id":owner},"access_token":"expired","refresh_token":"old","expires_at":0
    }))
    .unwrap();
    let db = db::open().unwrap();
    db::upsert(&db, "projects", a, a, &f.project).unwrap();
    db::upsert(&db, "projects", &b, &b, &json!({"id":b,"name":"B"})).unwrap();
    db.execute(
        "INSERT INTO outbox VALUES('a-pending',?,'/test','{}',NULL)",
        [a],
    )
    .unwrap();
    let project = b.to_uppercase();
    let request_id = uuid::Uuid::new_v4().to_string();
    let expected_request_id = request_id.clone();
    let refreshed_session = json!({
        "user":{"id":owner},"access_token":"fresh","refresh_token":"rotated"
    });
    let (refresh_started, refresh_in_flight) = tokio::sync::oneshot::channel();
    let service = tokio::spawn(async move {
        let mut refresh_started = Some(refresh_started);
        let mut routes = std::collections::BTreeMap::from([
            (
                "POST /auth/token?grant_type=refresh_token HTTP/1.1",
                refreshed_session,
            ),
            ("GET /v2/sync/pull HTTP/1.1", json!({})),
            (
                "GET /v2/projects/capabilities HTTP/1.1",
                json!({"softDelete":1}),
            ),
            (
                "POST /v2/projects/action HTTP/1.1",
                json!({"lifecycleRevision":2}),
            ),
        ]);
        while !routes.is_empty() {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            let route = line.trim_end().to_owned();
            let body = routes
                .remove(route.as_str())
                .unwrap_or_else(|| panic!("Unexpected request: {route}"));
            let mut length = 0;
            let mut bearer = None;
            loop {
                line.clear();
                assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                let (name, value) = line.split_once(':').unwrap();
                if name.eq_ignore_ascii_case("content-length") {
                    length = value.trim().parse().unwrap();
                } else if name.eq_ignore_ascii_case("authorization") {
                    bearer = Some(value.trim().to_owned());
                }
            }
            let mut bytes = vec![0; length];
            stream.read_exact(&mut bytes).await.unwrap();
            if route.starts_with("POST /auth/") {
                assert_eq!(
                    serde_json::from_slice::<Value>(&bytes).unwrap()["refresh_token"],
                    "old"
                );
                refresh_started.take().unwrap().send(()).unwrap();
                assert!(
                    tokio::time::timeout(std::time::Duration::from_millis(200), listener.accept())
                        .await
                        .is_err(),
                    "a second refresh reached the service"
                );
            } else {
                assert_eq!(bearer.as_deref(), Some("Bearer fresh"));
            }
            if route.starts_with("POST /v2/projects/action") {
                let request: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(request["projectId"], project);
                assert_eq!(request["requestId"], expected_request_id);
                assert_eq!(request["action"], "delete");
            }
            let body = body.to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream
                .get_mut()
                .write_all(response.as_bytes())
                .await
                .unwrap();
        }
    });

    let delete = |id: &str| {
        crate::projects::project_command(
            "delete".into(),
            json!({"projectId":id,"requestId":request_id,"expectedRevision":0,"confirmation":"B"}),
        )
    };
    SyncQueue::request(&db, a, Priority::User, "fixture").unwrap();
    let ran = SyncQueue::new(0)
        .run_next(&Interval::from_config(&json!({})), async |db, job| {
            assert_eq!(job.project, a);
            let same_project = delete(a).await.unwrap_err();
            assert!(same_project.starts_with("A sync or project operation is in progress"));
            assert!(crate::projects::try_lock().unwrap().is_none());

            db::set(
                db,
                "env:fixture:pending:1",
                &json!({"header":{"manifest":{"projectId":b}}}),
            )
            .unwrap();
            let pending = delete(&b.to_uppercase()).await.unwrap_err();
            assert!(pending.contains("The encrypted data remains on this device."));
            db.execute("DELETE FROM meta WHERE key='env:fixture:pending:1'", [])
                .unwrap();

            let sync = sync::api_as(&owner, "GET", "/v2/sync/pull", None);
            let delete = async {
                refresh_in_flight.await.unwrap();
                delete(&b.to_uppercase()).await
            };
            let (pulled, deleted) =
                tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    tokio::join!(sync, delete)
                })
                .await
                .unwrap();
            pulled.unwrap();
            deleted.unwrap();
            assert!(SyncQueue::states(db, 0)
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["projectId"] == a && row["state"] == "running"));
            assert!(crate::projects::active(db, a).is_ok());
            assert!(crate::projects::active(db, &b).is_err());
            assert_eq!(
                db::rows(db, "SELECT value FROM projects WHERE id=?", &[&b]).unwrap()[0]
                    ["lifecycleRevision"],
                2
            );
            Ok(Outcome::Synced)
        })
        .await
        .unwrap();
    assert!(ran);
    service.await.unwrap();
}

#[test]
fn leaving_a_project_with_queued_changes_is_refused() {
    let f = Fixture::new();
    let id = f.project["id"].as_str().unwrap();
    f.db.execute(
        "INSERT INTO outbox VALUES('queued',?,'/test','{}',NULL)",
        [id],
    )
    .unwrap();
    let error = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(crate::projects::project_command(
            "leave".into(),
            json!({"projectId":id,"expectedPolicyRevision":1}),
        ))
        .unwrap_err();
    assert!(error.contains("before leaving this project"), "{error}");
    assert_eq!(f.outbox().len(), 1);
}

#[test]
fn leaving_a_project_detaches_it_and_keeps_local_work() {
    let f = Fixture::new();
    let id = f.project["id"].as_str().unwrap();
    let file = f.root.join("CLAUDE.md");
    fs::write(&file, "Keep my local work\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(!f.outbox().is_empty());
    f.db.leave(id).unwrap();
    let saved = db::rows(&f.db, "SELECT value FROM projects WHERE id=?", &[&id])
        .unwrap()
        .remove(0);
    assert_eq!(saved["revoked"], true);
    assert!(saved["detachedAt"].is_string());
    assert!(saved["hidden"].is_null());
    assert_eq!(saved["path"], f.project["path"]);
    assert!(f.outbox().is_empty());
    assert!(!db::rows(&f.db, "SELECT value FROM drafts", &[])
        .unwrap()
        .is_empty());
    assert_eq!(fs::read_to_string(file).unwrap(), "Keep my local work\n");
}

#[test]
fn deleting_a_project_keeps_its_local_copy_for_a_restore() {
    let f = Fixture::new();
    let id = f.project["id"].as_str().unwrap();
    let file = f.root.join("CLAUDE.md");
    fs::write(&file, "Keep my local work\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(!f.outbox().is_empty());
    f.db.mark_deleted(
        id,
        &json!({
            "deletedAt":"2026-01-01T00:00:00Z",
            "purgeAfter":"2026-01-31T00:00:00Z",
            "lifecycleRevision":4
        }),
    )
    .unwrap();
    let saved = db::rows(&f.db, "SELECT value FROM projects WHERE id=?", &[&id])
        .unwrap()
        .remove(0);
    assert_eq!(saved["deletedAt"], "2026-01-01T00:00:00Z");
    assert_eq!(saved["purgeAfter"], "2026-01-31T00:00:00Z");
    assert_eq!(saved["lifecycleRevision"], 4);
    assert!(saved["revoked"].is_null() && saved["hidden"].is_null());
    assert_eq!(saved["path"], f.project["path"]);
    assert!(crate::projects::active(&f.db, id).is_err());
    assert!(!f.resources().is_empty());
    assert!(!f.outbox().is_empty());
    assert_eq!(fs::read_to_string(file).unwrap(), "Keep my local work\n");
}

#[test]
fn purging_a_project_detaches_it_then_removes_its_local_state() {
    let f = Fixture::new();
    let id = f.project["id"].as_str().unwrap();
    let file = f.root.join("CLAUDE.md");
    fs::write(&file, "Keep my local work\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(!f.outbox().is_empty());
    f.db.purge_local(id).unwrap();
    let saved = db::rows(&f.db, "SELECT value FROM projects WHERE id=?", &[&id])
        .unwrap()
        .remove(0);
    assert_eq!(saved["revoked"], true);
    assert!(saved["detachedAt"].is_string());
    assert_eq!(saved["hidden"], true);
    assert!(saved["path"].is_null());
    assert!(f.outbox().is_empty());
    assert!(f.resources().is_empty());
    let drafts = db::rows(&f.db, "SELECT value FROM drafts", &[]).unwrap();
    assert!(!drafts.is_empty());
    assert_eq!(fs::read_to_string(file).unwrap(), "Keep my local work\n");
}

#[test]
fn project_owner_names_use_the_shared_name_and_members_keep_their_override() {
    let mut project = json!({"role":"owner","name":"Shared name","localName":"Old personal name"});
    assert_eq!(crate::projects::display_name(&project), Some("Shared name"));
    project["name"] = json!("Owner's new name");
    assert_eq!(
        crate::projects::display_name(&project),
        Some("Owner's new name")
    );
    project["role"] = json!("member");
    assert_eq!(
        crate::projects::display_name(&project),
        Some("Old personal name")
    );
    project["localName"] = Value::Null;
    assert_eq!(
        crate::projects::display_name(&project),
        Some("Owner's new name")
    );
}

#[test]
fn project_names_stay_local_across_catalog_updates_and_restart() {
    let f = Fixture::new();
    let id = f.project["id"].as_str().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let rename = |name: Value| {
        runtime.block_on(crate::projects::project_command(
            "local_name".into(),
            json!({"projectId":id,"name":name}),
        ))
    };
    let lock = crate::projects::lock().unwrap();
    rename(json!("  My workspace  ")).unwrap();
    drop(lock);
    db::upsert(&f.db, "projects", id, id, &f.project).unwrap();
    assert!(db::get(&f.db, "syncRequest").unwrap().is_null());
    assert!(f.outbox().is_empty());
    let peer = db::open_at(&f._home.path().join("peer-cache")).unwrap();
    for name in ["Owner's first name", "Owner's next name"] {
        let remote = json!([{"id":id,"name":name,"role":"member","localName":"Not trusted"}]);
        crate::projects::merge_catalog(&f.db, &remote).unwrap();
        crate::projects::merge_catalog(&peer, &remote).unwrap();
        let project = &crate::commands::snapshot().unwrap()["projects"][0];
        assert_eq!(project["name"], name);
        assert_eq!(project["localName"], "My workspace");
        assert_eq!(project["path"], f.project["path"]);
        assert_eq!(crate::projects::display_name(project), Some("My workspace"));
        let other = &db::rows(&peer, "SELECT value FROM projects", &[]).unwrap()[0];
        assert!(other["localName"].is_null());
        assert_eq!(crate::projects::display_name(other), Some(name));
    }
    let reopened = db::open().unwrap();
    assert_eq!(
        db::rows(&reopened, "SELECT value FROM projects", &[]).unwrap()[0]["localName"],
        "My workspace"
    );
    rename(json!("Owner's next name")).unwrap();
    crate::projects::merge_catalog(&f.db, &json!([{"id":id,"name":"Latest shared name"}])).unwrap();
    assert_eq!(
        crate::projects::display_name(&crate::commands::snapshot().unwrap()["projects"][0]),
        Some("Owner's next name")
    );
    rename(Value::Null).unwrap();
    assert_eq!(
        crate::projects::display_name(&crate::commands::snapshot().unwrap()["projects"][0]),
        Some("Latest shared name")
    );
    for name in [
        json!(""),
        json!("   "),
        json!("x".repeat(101)),
        json!(false),
        json!({}),
    ] {
        assert!(rename(name).is_err());
    }
    assert!(runtime
        .block_on(crate::projects::project_command(
            "local_name".into(),
            json!({"projectId":id})
        ))
        .is_err());
    assert!(crate::commands::snapshot().unwrap()["projects"][0]["localName"].is_null());
    crate::projects::remove_local(&f.db, id).unwrap();
    assert!(rename(json!("Unavailable")).is_err());
}
#[test]
fn native_opened_routes_to_the_destination_without_the_receiving_webview() {
    use crate::{main_window, profiles};
    let _fixture = Fixture::new();
    let destination = profiles::current();
    let lock = profiles::instance_lock(destination).unwrap();
    fs2::FileExt::try_lock_exclusive(&lock).unwrap();
    let focus = profiles::root(destination).unwrap().join("focus");
    let callback = format!("orka://auth/callback?code=synthetic&profile={destination}");
    let urls = [callback.parse().unwrap()];

    assert_eq!(main_window::route_opened(&urls, "alice"), (false, None));
    assert_eq!(main_window::route_opened(&urls, "alice"), (false, None));
    assert!(focus.exists());
    assert_eq!(profiles::take_callback().unwrap(), Some(callback.clone()));
    assert_eq!(profiles::take_callback().unwrap(), None);

    fs::remove_file(&focus).unwrap();
    assert_eq!(main_window::route_opened(&urls, "alice"), (false, None));
    assert!(focus.exists());
    assert_eq!(profiles::take_callback().unwrap(), Some(callback));

    let new_callback = format!("orka://auth/callback?code=next&profile={destination}");
    let mixed = [
        "orka://join/token".parse().unwrap(),
        new_callback.parse().unwrap(),
    ];
    assert_eq!(main_window::route_opened(&mixed, "alice"), (true, None));
    assert_eq!(profiles::take_callback().unwrap(), Some(new_callback));
}

#[test]
fn native_opened_surfaces_failed_handoffs_and_can_retry_them() {
    use crate::{main_window, profiles};
    let _fixture = Fixture::new();
    let destination = profiles::current();
    let lock = profiles::instance_lock(destination).unwrap();
    fs2::FileExt::try_lock_exclusive(&lock).unwrap();
    let focus = profiles::root(destination).unwrap().join("focus");
    fs::create_dir(&focus).unwrap();

    let callback = format!("orka://auth/callback?code=retry&profile={destination}");
    let urls = [callback.parse().unwrap()];
    let (reveal, error) = main_window::route_opened(&urls, "alice");
    assert!(reveal);
    assert!(error.is_some());
    assert!(focus.is_dir());

    fs::remove_dir(&focus).unwrap();
    assert_eq!(main_window::route_opened(&urls, "alice"), (false, None));
    assert!(focus.is_file());
    assert_eq!(profiles::take_callback().unwrap(), Some(callback));

    let missing = ["orka://auth/callback?code=missing&profile=missing"
        .parse()
        .unwrap()];
    assert_eq!(
        main_window::route_opened(&missing, "alice"),
        (
            true,
            Some("The window that requested this sign-in is unavailable".into())
        )
    );
}

#[cfg(target_os = "macos")]
#[test]
fn forwarded_webview_events_do_not_repeat_native_sign_in_delivery() {
    use crate::{main_window, profiles};
    let _fixture = Fixture::new();
    let destination = profiles::current();
    let own = format!("orka://auth/callback?code=local&profile={destination}");
    let malformed = "orka://auth/callback?profile=bob&profile=alice";
    let urls = [own.parse().unwrap(), malformed.parse().unwrap()];

    assert_eq!(main_window::route_opened(&urls, destination), (true, None));
    assert_eq!(profiles::take_callback().unwrap(), Some(own.clone()));
    assert!(profiles::route_auth_callback(malformed.into()).is_err());
    profiles::route_auth_callback(own).unwrap();
    assert_eq!(profiles::take_callback().unwrap(), None);

    let bob = profiles::root("bob").unwrap();
    fs::create_dir_all(&bob).unwrap();
    profiles::route_auth_callback("orka://auth/callback?code=foreign&profile=bob".into()).unwrap();
    assert!(!bob.join("auth-callback.json").exists());
    assert!(!bob.join("focus").exists());
}

pub(crate) struct Fixture {
    _lock: MutexGuard<'static, ()>,
    _home: tempfile::TempDir,
    pub(crate) root: PathBuf,
    pub(crate) db: rusqlite::Connection,
    pub(crate) project: Value,
}
impl Fixture {
    pub(crate) fn new() -> Self {
        Self::with_home(tempfile::tempdir().unwrap())
    }

    fn with_home(home: tempfile::TempDir) -> Self {
        let lock = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("ORKA_TEST_HOME", home.path());
        std::env::set_var("CODEX_HOME", home.path().join(".codex"));
        std::env::set_var("CLAUDE_CONFIG_DIR", home.path().join(".claude"));
        let root = home.path().join("project");
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let db = db::open().unwrap();
        db::set(&db, "user", &json!(uuid::Uuid::new_v4().to_string())).unwrap();
        let project = json!({"id":uuid::Uuid::new_v4().to_string(),"name":"test","path":root});
        db::upsert(
            &db,
            "projects",
            project["id"].as_str().unwrap(),
            "",
            &project,
        )
        .unwrap();
        Self {
            _lock: lock,
            _home: home,
            root,
            db,
            project,
        }
    }
    fn mock_claude(&self) {
        use std::os::unix::fs::PermissionsExt;

        let bin = self._home.path().join(".local/bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(
            bin.join("claude"),
            "#!/bin/sh\nprintf '2.1.286 (Claude Code)\\n'\n",
        )
        .unwrap();
        fs::set_permissions(bin.join("claude"), fs::Permissions::from_mode(0o700)).unwrap();
    }
    fn select_codex_binary(&self) {
        if let Some(binary) = std::env::var_os("ORKA_TEST_CODEX_BINARY") {
            let directory = self._home.path().join(".local/bin");
            fs::create_dir_all(&directory).unwrap();
            std::os::unix::fs::symlink(binary, directory.join("codex")).unwrap();
        }
    }
    fn resources(&self) -> Vec<Value> {
        db::rows(&self.db, "SELECT value FROM resources", &[]).unwrap()
    }
    fn outbox(&self) -> Vec<Value> {
        db::rows(&self.db, "SELECT value FROM outbox", &[]).unwrap()
    }
    fn accept(&self, resource: &Value) -> Value {
        self.db.execute("DELETE FROM outbox", []).unwrap();
        let mut r = resource.clone();
        r["revision"] = json!(1);
        db::upsert(
            &self.db,
            "resources",
            r["resourceId"].as_str().unwrap(),
            self.project["id"].as_str().unwrap(),
            &r,
        )
        .unwrap();
        sync::materialize(&self.db, &self.project, &r).unwrap();
        r
    }
    fn install_native_session(&self, project: &Value, resource: &Value) -> db::Result<Value> {
        let id = resource["resourceId"].as_str().unwrap();
        let mut binding = native::materialize(
            &self.db,
            project,
            resource,
            &indexer::binding(&self.db, id)?,
        )?;
        let guards = sync::live_hash(
            &binding,
            "session",
            Path::new(project["path"].as_str().unwrap()),
        )?;
        binding["lastSeenHash"] = json!(guards.first());
        binding["writeGuard"] = binding["lastSeenHash"].clone();
        binding["guards"] = json!(guards);
        binding["managed"] = json!(true);
        db::upsert(
            &self.db,
            "bindings",
            id,
            project["id"].as_str().unwrap(),
            &binding,
        )?;
        crate::codex_import::finish(&self.db, binding["nativeId"].as_str().unwrap())?;
        Ok(binding)
    }
}
#[test]
fn sync_progress_local_scan_reports_the_file_without_an_estimated_total() {
    let f = Fixture::new();
    fs::write(f.root.join("AGENTS.md"), "Project instructions\n").unwrap();
    let mut project = f.project.clone();
    project["sharing"] = json!({"memory":true,"skill":false,"plan":false,"session":false});
    indexer::scan(&f.db, &project).unwrap();
    assert_eq!(db::get(&f.db, "syncProgress").unwrap(), Value::Null);
    indexer::scan_with_progress(&f.db, &project).unwrap();
    let progress = db::get(&f.db, "syncProgress").unwrap();
    assert_eq!(progress["label"], "Checking local files");
    assert_eq!(progress["detail"], "test · AGENTS.md");
    assert_eq!(progress["total"], Value::Null);
}

#[test]
fn sync_progress_tracks_requests_and_hides_stopped_or_signed_out_work() {
    let f = Fixture::new();
    assert_eq!(sync::current_progress(&f.db, true).unwrap(), Value::Null);
    db::set(&f.db, "syncRequest", &json!("first")).unwrap();
    assert_eq!(
        sync::current_progress(&f.db, true).unwrap()["label"],
        "Waiting for sync to start…"
    );
    db::set(&f.db, "syncHandledRequest", &json!("first")).unwrap();
    let uploading = json!({"label":"Uploading changes","completed":2,"total":8});
    db::set(&f.db, "syncProgress", &uploading).unwrap();
    db::set(&f.db, "syncRequest", &json!("second")).unwrap();
    assert_eq!(sync::current_progress(&f.db, true).unwrap(), uploading);
    assert_eq!(sync::current_progress(&f.db, false).unwrap(), Value::Null);
    db::set(&f.db, "syncProgress", &Value::Null).unwrap();
    assert_eq!(
        sync::current_progress(&f.db, true).unwrap()["label"],
        "Waiting for sync to start…"
    );
    db::set(&f.db, "syncHandledRequest", &json!("second")).unwrap();
    assert_eq!(sync::current_progress(&f.db, true).unwrap(), Value::Null);
    db::set(&f.db, "syncProgress", &uploading).unwrap();
    db::set(&f.db, "user", &Value::Null).unwrap();
    assert_eq!(sync::current_progress(&f.db, true).unwrap(), Value::Null);
}

#[test]
fn failed_sync_clears_progress_and_preserves_last_success() {
    let f = Fixture::new();
    db::set(
        &f.db,
        "sync",
        &json!({"online":true,"lastSync":"2026-10-01T00:00:00Z"}),
    )
    .unwrap();
    db::set(&f.db, "syncRequest", &json!("request")).unwrap();
    let error = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(sync::once())
        .unwrap_err();
    let status = db::get(&f.db, "sync").unwrap();
    assert_eq!(status["online"], false);
    assert_eq!(status["lastSync"], "2026-10-01T00:00:00Z");
    assert_eq!(status["error"], error);
    assert_eq!(db::get(&f.db, "syncProgress").unwrap(), Value::Null);
    assert_eq!(sync::current_progress(&f.db, true).unwrap(), Value::Null);
}

#[test]
fn scan_is_project_scoped_and_offline_queue_survives_restart() {
    let f = Fixture::new();
    fs::write(f.root.join("AGENTS.md"), "keep instructions\n").unwrap();
    let memory = f
        ._home
        .path()
        .join(".claude/projects")
        .join(
            f.root
                .to_string_lossy()
                .chars()
                .map(|c| if c.is_alphanumeric() { c } else { '-' })
                .collect::<String>(),
        )
        .join("memory");
    fs::create_dir_all(&memory).unwrap();
    fs::write(memory.join("MEMORY.md"), "Claude learned fact").unwrap();
    let summaries = f._home.path().join(".codex/memories/rollout_summaries");
    fs::create_dir_all(&summaries).unwrap();
    fs::write(
        summaries.join("our.md"),
        format!("cwd: {}\nproject fact", f.root.display()),
    )
    .unwrap();
    fs::write(
        summaries.join("elsewhere.md"),
        "cwd: /unrelated/project\nprivate fact",
    )
    .unwrap();
    fs::write(
        f._home.path().join(".codex/memories/MEMORY.md"),
        "# Our project\n- our.md\nshared fact\n# Mixed\n- our.md\n- elsewhere.md\nexcluded",
    )
    .unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let resources = f.resources();
    assert_eq!(resources.len(), 3);
    assert!(!resources
        .iter()
        .any(|r| r["title"] == "Mixed" || r["title"] == "elsewhere.md"));
    let queued = f.outbox();
    assert_eq!(queued.len(), 3);
    let reopened = db::open().unwrap();
    assert_eq!(
        db::rows(&reopened, "SELECT value FROM outbox", &[]).unwrap(),
        queued
    );
    indexer::scan(&reopened, &f.project).unwrap();
    assert_eq!(f.outbox().len(), 3);
    indexer::memory_index(&f.db, &f.project).unwrap();
    let cached = fs::read_to_string(f.root.join(".orka/memory/index.md")).unwrap();
    assert!(cached.contains("Claude learned fact") && cached.contains("shared fact"));
    assert!(!cached.contains("private fact"));
    let output=native::hook("codex",json!({"cwd":f.root,"hook_event_name":"UserPromptSubmit","prompt":"Claude learned fact","session_id":uuid::Uuid::new_v4().to_string()})).unwrap();
    assert!(output["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap()
        .contains("Claude learned fact"));
}
#[test]
fn incomplete_scan_never_deletes_and_concurrent_file_edits_are_staged() {
    let f = Fixture::new();
    let path = f.root.join("CLAUDE.md");
    fs::write(&path, "base\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let r = f.accept(&f.resources()[0]);
    let mut unavailable = f.project.clone();
    unavailable["path"] = json!(f.root.join("missing-mount"));
    assert!(indexer::scan(&f.db, &unavailable).is_err());
    assert!(f.outbox().is_empty());
    let mut incoming = r.clone();
    let bytes = b"server\n";
    incoming["revision"] = json!(2);
    incoming["files"][0]["hash"] = json!(db::blob(bytes).unwrap());
    incoming["files"][0]["size"] = json!(bytes.len());
    fs::write(&path, "unsynced local\n").unwrap();
    assert!(sync::materialize(&f.db, &f.project, &incoming).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "unsynced local\n");
}
#[test]
fn uninstalled_divergent_skill_copies_wait_for_review_without_feedback_uploads() {
    let f = Fixture::new();
    let a = f.root.join(".agents/skills/test-skill");
    let b = f.root.join(".claude/skills/test-skill");
    for directory in [&a, &b] {
        fs::create_dir_all(directory).unwrap();
    }
    fs::write(a.join("SKILL.md"), "Codex instructions").unwrap();
    fs::write(b.join("SKILL.md"), "Claude instructions").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
    assert_eq!(
        db::rows(&f.db, "SELECT value FROM drafts", &[])
            .unwrap()
            .len(),
        2
    );
    let id = indexer::resource_id(f.project["id"].as_str().unwrap(), "skill", "test-skill");
    let resource = json!({"resourceId":id,"kind":"skill","logicalPath":"test-skill","revision":1,"deleted":false,"files":packages::directory(&a).unwrap()});
    assert!(sync::materialize(&f.db, &f.project, &resource).is_err());
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
    assert_eq!(
        fs::read_to_string(b.join("SKILL.md")).unwrap(),
        "Claude instructions"
    );

    fs::write(b.join("SKILL.md"), "Codex instructions").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox().len(), 1);
    f.accept(&f.resources()[0]);
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
}

#[test]
fn divergent_skill_recovery_preserves_queued_bytes_before_removing_uploads() {
    let f = Fixture::new();
    let a = f.root.join(".agents/skills/test-skill");
    let b = f.root.join(".claude/skills/test-skill");
    fs::create_dir_all(&a).unwrap();
    fs::write(a.join("SKILL.md"), "Original queued instructions").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let queued = f.outbox();
    fs::write(a.join("SKILL.md"), "New Codex instructions").unwrap();
    fs::create_dir_all(&b).unwrap();
    fs::write(b.join("SKILL.md"), "Claude instructions").unwrap();
    f.db.execute_batch("CREATE TRIGGER reject_drafts BEFORE INSERT ON drafts BEGIN SELECT RAISE(FAIL,'draft failure'); END;").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(
        db::rows(&f.db, "SELECT json_object('error',error) FROM errors", &[])
            .unwrap()
            .iter()
            .any(|e| e["error"]
                .as_str()
                .is_some_and(|e| e.contains("draft failure")))
    );
    assert_eq!(f.outbox(), queued);
    f.db.execute_batch("DROP TRIGGER reject_drafts;").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
    let drafts = db::rows(&f.db, "SELECT value FROM drafts", &[]).unwrap();
    assert_eq!(drafts.len(), 3);
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(
        db::rows(&f.db, "SELECT value FROM drafts", &[])
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        fs::read_to_string(a.join("SKILL.md")).unwrap(),
        "New Codex instructions"
    );
    assert_eq!(
        fs::read_to_string(b.join("SKILL.md")).unwrap(),
        "Claude instructions"
    );
    fs::remove_dir_all(&a).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox().len(), 1);
    assert_eq!(f.outbox()[0]["resource"]["deleted"], false);
}

#[test]
fn skills_preserve_assets_modes_and_both_locations_without_feedback_uploads() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let service = "https://service.example";
    db::set(&f.db, "config", &json!({"apiUrl":service})).unwrap();
    let directory = f.root.join(".agents/skills/test-skill");
    fs::create_dir_all(directory.join("scripts")).unwrap();
    fs::write(directory.join("SKILL.md"), "skill").unwrap();
    fs::write(directory.join("scripts/run.sh"), "#!/bin/sh\necho ok\n").unwrap();
    fs::set_permissions(
        directory.join("scripts/run.sh"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let accepted = f.accept(&f.resources()[0]);
    let mirror = f.root.join(".claude/skills/test-skill");
    assert!(!mirror.join("scripts/run.sh").exists());
    let owner = db::get(&f.db, "user").unwrap();
    let marker = orka_sync::skill_scripts::marker(
        &db::home().unwrap(),
        [
            service,
            owner.as_str().unwrap(),
            f.project["id"].as_str().unwrap(),
            accepted["resourceId"].as_str().unwrap(),
        ],
        &orka_sync::skill_scripts::fingerprint(&orka_sync::skill_scripts::resource_manifest(
            &accepted,
        )),
        "approved",
    );
    fs::create_dir_all(marker.parent().unwrap()).unwrap();
    fs::write(marker, b"yes").unwrap();
    sync::materialize(&f.db, &f.project, &accepted).unwrap();
    assert_eq!(
        fs::read(directory.join("scripts/run.sh")).unwrap(),
        fs::read(mirror.join("scripts/run.sh")).unwrap()
    );
    assert_ne!(
        fs::metadata(mirror.join("scripts/run.sh"))
            .unwrap()
            .permissions()
            .mode()
            & 0o111,
        0
    );
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
    fs::write(directory.join("SKILL.md"), "codex edit").unwrap();
    fs::write(mirror.join("scripts/run.sh"), "claude edit").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox().len(), 2);
}
#[test]
fn acknowledged_skill_edits_settle_both_mirrors_without_requeuing() {
    let f = Fixture::new();
    let directory = f.root.join(".agents/skills/test-skill");
    let mirror = f.root.join(".claude/skills/test-skill");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("SKILL.md"), "original").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let mut accepted = f.accept(&f.resources()[0]);
    for (index, edited) in [&directory, &mirror].into_iter().enumerate() {
        let text = format!("edit {index}");
        fs::write(edited.join("SKILL.md"), &text).unwrap();
        indexer::scan(&f.db, &f.project).unwrap();
        assert_eq!(f.outbox().len(), 1);
        accepted["files"] = f.outbox()[0]["resource"]["files"].clone();
        accepted["revision"] = json!(index + 2);
        f.db.execute("DELETE FROM outbox", []).unwrap();
        db::upsert(
            &f.db,
            "resources",
            accepted["resourceId"].as_str().unwrap(),
            f.project["id"].as_str().unwrap(),
            &accepted,
        )
        .unwrap();
        indexer::scan(&f.db, &f.project).unwrap();
        assert!(f.outbox().is_empty());
        sync::materialize(&f.db, &f.project, &accepted).unwrap();
        for path in [&directory, &mirror] {
            assert_eq!(fs::read_to_string(path.join("SKILL.md")).unwrap(), text);
        }
        indexer::scan(&f.db, &f.project).unwrap();
        assert!(f.outbox().is_empty());
    }
}
#[test]
fn operating_system_metadata_is_no_part_of_a_skill() {
    let f = Fixture::new();
    let directory = f.root.join(".agents/skills/test-skill");
    let mirror = f.root.join(".claude/skills/test-skill");
    let listed = |copy: &Path| -> Vec<String> {
        let mut files: Vec<String> = walkdir::WalkDir::new(copy)
            .into_iter()
            .map(Result::unwrap)
            .filter(|entry| entry.file_type().is_file())
            .map(|entry| {
                let relative = entry.path().strip_prefix(copy).unwrap();
                relative.to_string_lossy().into_owned()
            })
            .collect();
        files.sort();
        files
    };
    // Finder's, Explorer's and an archive's own files are never shared,
    // `Icon\r` included, whose name no shared path may have.
    fs::create_dir_all(directory.join("__MACOSX")).unwrap();
    fs::write(directory.join("SKILL.md"), "skill").unwrap();
    for metadata in [".DS_Store", "Icon\r", "Thumbs.db", "__MACOSX/._SKILL.md"] {
        fs::write(directory.join(metadata), "metadata").unwrap();
    }
    indexer::scan(&f.db, &f.project).unwrap();
    let queued = &f.outbox()[0]["resource"]["files"];
    assert_eq!(queued.as_array().unwrap().len(), 1);
    assert_eq!(queued[0]["path"], "SKILL.md");
    let accepted = f.accept(&f.resources()[0]);
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());

    // Nor does a change to them change the skill.
    fs::write(directory.join(".DS_Store"), "Finder").unwrap();
    fs::write(mirror.join(".DS_Store"), "Finder").unwrap();
    fs::write(mirror.join("desktop.ini"), "Explorer").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());

    // A revision that an older app shared with them installs without them,
    // whatever their executable bits, and is no local change once it has.
    let file = |path: &str, bytes: &[u8], executable: bool| json!({"path":path,"hash":db::blob(bytes).unwrap(),"size":bytes.len(),"executable":executable});
    let mut update = accepted.clone();
    update["revision"] = json!(2);
    update["files"] = json!([
        file(".DS_Store", b"Finder", false),
        file("SKILL.md", b"skill update", false),
        file("__MACOSX/._SKILL.md", b"AppleDouble", false),
        file("scripts/._run.sh", b"AppleDouble", true),
    ]);
    let id = update["resourceId"].as_str().unwrap();
    db::upsert(
        &f.db,
        "resources",
        id,
        f.project["id"].as_str().unwrap(),
        &update,
    )
    .unwrap();
    sync::materialize(&f.db, &f.project, &update).unwrap();
    for copy in [&directory, &mirror] {
        assert_eq!(listed(copy), ["SKILL.md"]);
        assert_eq!(
            fs::read_to_string(copy.join("SKILL.md")).unwrap(),
            "skill update"
        );
    }
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
    indexer::discover_handoff_skills(&f.db, &f.project).unwrap();
    let local = crate::local_resources::discovered_skill(&f.db, &f.project, id)
        .unwrap()
        .unwrap();
    assert_eq!(local["revision"], 2);
    assert!(local["localChanges"].is_null());
}
#[test]
fn a_note_an_older_app_took_of_metadata_queues_no_upload() {
    let f = Fixture::new();
    let directory = f.root.join(".agents/skills/test-skill");
    let mirror = f.root.join(".claude/skills/test-skill");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("SKILL.md"), "skill").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let accepted = f.accept(&f.resources()[0]);
    // An older app noted its copies with Finder's file, which the shared
    // revision lacks, as when the service dropped its upload as unchanged.
    let mut noted = packages::directory(&directory).unwrap();
    for copy in [&directory, &mirror] {
        fs::write(copy.join(".DS_Store"), "Finder").unwrap();
    }
    noted.insert(
        0,
        json!({"path":".DS_Store","hash":db::blob(b"Finder").unwrap(),"size":6,"executable":false}),
    );
    let note = indexer::manifest_hash(&json!(noted));
    let id = accepted["resourceId"].as_str().unwrap();
    let mut binding = indexer::binding(&f.db, id).unwrap();
    binding["lastSeenHash"] = json!(note);
    binding["writeGuard"] = json!(note);
    binding["guards"] = json!([note, note]);
    db::upsert(
        &f.db,
        "bindings",
        id,
        f.project["id"].as_str().unwrap(),
        &binding,
    )
    .unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
}
/// The project as a capture-only scan sees it after the team deleted it.
fn capture_only(f: &Fixture) -> Value {
    let mut deleted = f.project.clone();
    deleted["deletedAt"] = json!("2026-11-18T00:00:00Z");
    deleted["archivedAt"] = deleted["deletedAt"].clone();
    deleted["purgeAfter"] = json!((chrono::Utc::now() + chrono::Duration::days(30)).to_rfc3339());
    let id = deleted["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", id, "", &deleted).unwrap();
    deleted["captureOnly"] = json!(true);
    deleted
}
/// Each queued or held skill upload: whether it deletes the skill, and the
/// text of its one file.
fn queued_skill(f: &Fixture) -> Vec<(Value, String)> {
    f.outbox()
        .iter()
        .map(|change| {
            let files = &change["resource"]["files"];
            let text = files[0]["hash"].as_str().map_or_else(String::new, |hash| {
                String::from_utf8(db::blob_read(hash).unwrap()).unwrap()
            });
            (change["resource"]["deleted"].clone(), text)
        })
        .collect()
}
#[test]
fn a_skill_deleted_before_its_first_revision_installs_is_deleted() {
    let f = Fixture::new();
    let directory = f.root.join(".agents/skills/release");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("SKILL.md"), "Shared once").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    // The team published the first upload, but no pull installed it, so the
    // skill's base is still the placeholder, which has no files.
    let mut published = f.resources()[0].clone();
    published["revision"] = json!(1);
    f.db.execute("DELETE FROM outbox", []).unwrap();
    sync::apply_event(&f.db, &json!({"resource":published,"conflicts":[]})).unwrap();
    fs::remove_dir_all(&directory).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(queued_skill(&f), [(json!(true), String::new())]);
    assert!(sync::materialize(&f.db, &f.project, &published).is_err());
    assert!(!directory.exists());
}
#[test]
fn a_revert_of_an_edit_the_team_has_but_no_pull_installed_is_queued() {
    let f = Fixture::new();
    let skill = f.root.join(".agents/skills/release/SKILL.md");
    fs::create_dir_all(skill.parent().unwrap()).unwrap();
    fs::write(&skill, "First").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let first = f.accept(&f.resources()[0]);
    fs::write(&skill, "Edited").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    // The team published the edit as revision 2, but no pull installed it.
    let mut edited = first.clone();
    edited["files"] = f.outbox()[0]["resource"]["files"].clone();
    edited["revision"] = json!(2);
    f.db.execute("DELETE FROM outbox", []).unwrap();
    sync::apply_event(&f.db, &json!({"resource":edited,"conflicts":[]})).unwrap();
    fs::write(&skill, "First").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    // This checks only that the revert is queued and no pull overwrites it.
    // The upload carries base revision 1, because only a pull moves a skill's
    // base, so the service merges it with the edit and drops it as unchanged,
    // and the next pull restores the edit. That end-to-end result depends on a
    // separate follow-up.
    assert_eq!(queued_skill(&f), [(json!(false), "First".to_string())]);
    assert!(sync::materialize(&f.db, &f.project, &edited).is_err());
    assert_eq!(fs::read_to_string(&skill).unwrap(), "First");
}
#[test]
fn a_held_skill_deleted_before_a_restore_holds_its_deletion() {
    let f = Fixture::new();
    let deleted = capture_only(&f);
    let directory = f.root.join(".agents/skills/release");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("SKILL.md"), "Held").unwrap();
    indexer::scan(&f.db, &deleted).unwrap();
    assert_eq!(queued_skill(&f), [(json!(false), "Held".to_string())]);
    fs::remove_dir_all(&directory).unwrap();
    indexer::scan(&f.db, &deleted).unwrap();
    assert_eq!(queued_skill(&f), [(json!(true), String::new())]);
}
#[test]
fn a_held_skill_edit_reverted_before_a_restore_holds_the_revert() {
    let f = Fixture::new();
    let copies =
        [".agents", ".claude"].map(|tool| f.root.join(tool).join("skills/release/SKILL.md"));
    fs::create_dir_all(copies[0].parent().unwrap()).unwrap();
    fs::write(&copies[0], "Shared").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    f.accept(&f.resources()[0]);
    let deleted = capture_only(&f);
    for copy in &copies {
        fs::write(copy, "Held edit").unwrap();
    }
    indexer::scan(&f.db, &deleted).unwrap();
    assert_eq!(queued_skill(&f), [(json!(false), "Held edit".to_string())]);
    for copy in &copies {
        fs::write(copy, "Shared").unwrap();
    }
    indexer::scan(&f.db, &deleted).unwrap();
    assert_eq!(queued_skill(&f), [(json!(false), "Shared".to_string())]);
}
#[test]
fn a_retained_mirror_that_differs_only_in_metadata_detaches_no_draft() {
    let f = Fixture::new();
    let project = f.project["id"].as_str().unwrap();
    let file = |path: &str, bytes: &[u8]| json!({"path":path,"hash":db::blob(bytes).unwrap(),"size":bytes.len(),"executable":false});
    // An older app recorded the mirror with Finder's file.
    let mirror = json!([file(".DS_Store", b"Finder"), file("SKILL.md", b"base")]);
    let retained = json!({"id":"retained","status":"retained","resource":{"resourceId":"skill","kind":"skill","files":mirror},"baseFiles":[file("SKILL.md", b"base")],"sharedFiles":[file("SKILL.md", b"shared")],"mirrors":[{"path":".agents/skills/skill","files":mirror}]});
    db::upsert(&f.db, "drafts", "retained", project, &retained).unwrap();
    crate::skill_reconciliation::detach_retained(&f.db, project, "skill").unwrap();
    assert!(
        db::rows(&f.db, "SELECT value FROM drafts WHERE id='retained'", &[])
            .unwrap()
            .is_empty()
    );
}
#[test]
fn an_apple_double_file_is_metadata_whatever_its_name_but_a_secret_file_is_refused() {
    let f = Fixture::new();
    let skill = f.root.join("skill");
    fs::create_dir_all(&skill).unwrap();
    fs::write(skill.join("SKILL.md"), "skill").unwrap();
    // As thencee has it: `._.env` is the AppleDouble file of one, no secret.
    fs::write(skill.join("._.env"), "AppleDouble").unwrap();
    let files = packages::directory(&skill).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["path"], "SKILL.md");
    // The scan cache keeps the folder, so the second read walks nothing.
    let blobs = db::BlobStore::current().unwrap();
    for _ in 0..2 {
        let cached = crate::scan_cache::skill_directory(&f.db, &blobs, &skill).unwrap();
        assert_eq!(cached, files);
    }
    assert_eq!(crate::scan_cache::skill_dir_reads(&skill), 1);
    fs::write(skill.join(".env"), "TOKEN=1").unwrap();
    assert!(packages::directory(&skill)
        .unwrap_err()
        .starts_with("Secret files"));
}
#[test]
fn deleting_a_skill_mirror_produces_one_tombstone() {
    let f = Fixture::new();
    let directory = f.root.join(".agents/skills/test-skill");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("SKILL.md"), "skill").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    f.accept(&f.resources()[0]);
    fs::remove_dir_all(&directory).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox().len(), 1);
    assert_eq!(f.outbox()[0]["resource"]["deleted"], true);
}
#[test]
fn open_sessions_survive_updates_deletions_and_stop_is_not_session_end() {
    let f = Fixture::new();
    let id = uuid::Uuid::new_v4().to_string();
    let path = f._home.path().join("native.jsonl");
    fs::write(&path, "{\"original\":true}\n").unwrap();
    let r = json!({"resourceId":uuid::Uuid::new_v4().to_string(),"projectId":f.project["id"],"revision":2,"kind":"session","source":"claude","logicalPath":format!("claude/{id}"),"title":"session","files":[],"deleted":true});
    let b = json!({"nativeId":id,"paths":[path],"base":{"resourceId":r["resourceId"],"revision":1,"owner":db::get(&f.db,"user").unwrap()},"writeGuard":"base"});
    db::upsert(
        &f.db,
        "bindings",
        r["resourceId"].as_str().unwrap(),
        f.project["id"].as_str().unwrap(),
        &b,
    )
    .unwrap();
    native::hook(
        "claude",
        json!({"cwd":f.root,"session_id":id,"hook_event_name":"Stop"}),
    )
    .unwrap();
    assert!(native::active(&f.db, &id, "claude"));
    assert!(sync::materialize(&f.db, &f.project, &r).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "{\"original\":true}\n");
    let mut update = r.clone();
    update["deleted"] = json!(false);
    assert!(sync::materialize(&f.db, &f.project, &update).is_err());
    native::hook(
        "claude",
        json!({"cwd":f.root,"session_id":id,"hook_event_name":"SessionEnd"}),
    )
    .unwrap();
    assert!(!native::active(&f.db, &id, "claude"));
}
#[test]
fn an_open_claude_session_does_not_make_another_agents_session_active() {
    let f = Fixture::new();
    let projects = native::claude_home().unwrap().join("projects/open");
    fs::create_dir_all(&projects).unwrap();
    let _open = fs::File::create(projects.join("session.jsonl")).unwrap();
    assert!(native::active(&f.db, "another-session", "claude"));
    for source in crate::agent_sessions::SOURCES {
        assert!(!native::active(&f.db, "ses_agent1", source), "{source}");
    }
    // A session Orka itself opened is still reported.
    f.db.execute(
        "INSERT INTO active VALUES('ses_agent1','{\"pid\":null}')",
        [],
    )
    .unwrap();
    assert!(native::active(&f.db, "ses_agent1", "opencode"));
}
#[test]
fn teammate_continuation_is_durably_promoted_even_without_network() {
    let f = Fixture::new();
    let id = uuid::Uuid::new_v4().to_string();
    let resource = uuid::Uuid::new_v4().to_string();
    let b = json!({"nativeId":id,"base":{"resourceId":resource,"owner":uuid::Uuid::new_v4().to_string(),"projectId":f.project["id"]}});
    db::upsert(
        &f.db,
        "bindings",
        &resource,
        f.project["id"].as_str().unwrap(),
        &b,
    )
    .unwrap();
    native::hook(
        "claude",
        json!({"cwd":f.root,"session_id":id,"hook_event_name":"SessionStart"}),
    )
    .unwrap();
    assert_eq!(
        indexer::binding(&db::open().unwrap(), &resource).unwrap()["needsCopy"],
        true
    );
}
#[test]
fn partial_tails_and_unsafe_zip_paths_are_rejected_without_source_changes() {
    let f = Fixture::new();
    assert_eq!(
        native::complete_records(b"{\"ok\":1}\n{\"unfinished\":").unwrap(),
        vec![json!({"ok":1})]
    );
    assert!(native::complete_records(b"not json\n").is_err());
    let path = f._home.path().join("bad.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    zip.start_file("../escape", zip::write::SimpleFileOptions::default())
        .unwrap();
    use std::io::Write;
    zip.write_all(b"bad").unwrap();
    zip.finish().unwrap();
    assert!(bundles::import(&f.db, f.project["id"].as_str().unwrap(), &path).is_err());
    assert!(!f._home.path().join("escape").exists());
    let outside = f._home.path().join("outside");
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, f.root.join("symlink")).unwrap();
    assert!(packages::safe_directory(&f.root, &f.root.join("symlink/nested")).is_err());
}
#[test]
fn observed_session_formats_are_indexed_without_rewriting_native_history() {
    let f = Fixture::new();
    let codex = f._home.path().join(".codex/sessions");
    let claude = f._home.path().join(".claude/projects/test");
    fs::create_dir_all(&codex).unwrap();
    fs::create_dir_all(&claude).unwrap();
    for version in ["0.155.0-alpha.16.3", "0.159.2"] {
        let id = uuid::Uuid::new_v4().to_string();
        let records = vec![
            json!({"type":"session_meta","ordinal":0,"payload":{"id":id,"cwd":f.root,"cli_version":version,"history_mode":"paginated","source":"cli"}}),
            json!({"type":"response_item","ordinal":1,"metadata":{"preserved":true},"payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Project session"}]}}),
        ];
        let path = codex.join(format!("{id}.jsonl"));
        let bytes = native::encode(&records);
        fs::write(&path, &bytes).unwrap();
        assert!(native::session_info("codex", &records).is_ok());
        assert!(native::validate_session_import("codex", &records).is_ok());
        let mut unknown = records.clone();
        unknown[0]["payload"]["history_mode"] = json!("future-format");
        assert!(native::session_info("codex", &unknown).is_err());
        let source = format!("{}:{}", f.project["id"].as_str().unwrap(), path.display());
        f.db.execute(
            "INSERT INTO errors VALUES(?,?)",
            [&source, "old unsupported-format error"],
        )
        .unwrap();
    }
    let id = uuid::Uuid::new_v4().to_string();
    let records = vec![
        json!({"type":"permission-mode","sessionId":id}),
        json!({"type":"user","sessionId":id,"cwd":f.root,"version":"2.1.283","message":{"role":"user","content":"Claude project session"}}),
    ];
    fs::write(claude.join(format!("{id}.jsonl")), native::encode(&records)).unwrap();
    assert!(native::validate_session_import("claude", &records).is_ok());
    let unrelated = uuid::Uuid::new_v4().to_string();
    fs::write(claude.join(format!("{unrelated}.jsonl")), native::encode(&[
        json!({"type":"user","sessionId":unrelated,"cwd":f._home.path(),"version":"unknown","message":{"content":"Unrelated home session"}}),
        json!({"type":"attachment","sessionId":unrelated,"cwd":f.root}),
    ])).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.resources().len(), 3);
    assert!(
        db::rows(&f.db, "SELECT json_object('error',error) FROM errors", &[])
            .unwrap()
            .is_empty()
    );
    for resource in f.resources().into_iter().filter(|r| r["source"] == "codex") {
        let bytes = db::blob_read(resource["files"][0]["hash"].as_str().unwrap()).unwrap();
        let records = native::complete_records(&bytes).unwrap();
        assert_eq!(records[0]["payload"]["history_mode"], "paginated");
        assert_eq!(records[1]["ordinal"], 1);
        assert_eq!(records[1]["metadata"]["preserved"], true);
    }
    let before = f.outbox();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox(), before);
}
#[test]
fn zip_round_trip_preserves_complete_skill_package() {
    let f = Fixture::new();
    let directory = f.root.join(".agents/skills/test-skill");
    fs::create_dir_all(directory.join("assets")).unwrap();
    fs::write(directory.join("SKILL.md"), "skill").unwrap();
    fs::write(directory.join("assets/binary"), [0, 1, 255]).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let resource = f.resources()[0].clone();
    let zip = f._home.path().join("export.zip");
    bundles::export(&f.db, resource["resourceId"].as_str().unwrap(), &zip).unwrap();
    f.db.execute("DELETE FROM outbox", []).unwrap();
    bundles::import(&f.db, f.project["id"].as_str().unwrap(), &zip).unwrap();
    assert_eq!(f.outbox()[0]["resource"]["files"], resource["files"]);
    assert_eq!(
        db::rows(
            &f.db,
            "SELECT json_object('project',project,'priority',priority,'reason',reason) FROM sync_queue",
            &[]
        )
        .unwrap(),
        [json!({"project":f.project["id"],"priority":2,"reason":"import"})]
    );
}
#[test]
fn delayed_receipts_cannot_replay_obsolete_events() {
    let f = Fixture::new();
    let r = json!({"resourceId":uuid::Uuid::new_v4().to_string(),"projectId":f.project["id"],"revision":10,"deleted":true});
    sync::apply_event(&f.db, &json!({"resource":r,"conflicts":[],"activity":null})).unwrap();
    let mut old = r.clone();
    old["revision"] = json!(1);
    old["deleted"] = json!(false);
    sync::apply_event(
        &f.db,
        &json!({"resource":old,"conflicts":[],"activity":null}),
    )
    .unwrap();
    assert_eq!(f.resources()[0]["deleted"], true);
}
#[test]
fn session_conflict_inspection_shows_both_preserved_versions() {
    let f = Fixture::new();
    let id = uuid::Uuid::new_v4().to_string();
    let conflict = uuid::Uuid::new_v4().to_string();
    let shared = native::encode(&[
        json!({"type":"user","message":{"role":"user","content":"shared version"}}),
    ]);
    let incoming = native::encode(&[
        json!({"type":"user","message":{"role":"user","content":format!("incoming version {}", "x".repeat(4 * 1024 * 1024))}}),
    ]);
    let previous = native::encode(&[
        json!({"type":"turn_context","payload":{"context":"x".repeat(8 * 1024 * 1024)}}),
    ]);
    let project_id = f.project["id"].as_str().unwrap();
    let r = json!({"resourceId":id,"projectId":project_id,"kind":"session","owner":db::get(&f.db, "user").unwrap(),"source":"claude","title":"Session","logicalPath":"claude/session.jsonl","files":[{"path":"session.jsonl","hash":db::blob(&shared).unwrap(),"size":shared.len()}],"deleted":false});
    db::upsert(&f.db, "resources", &id, project_id, &r).unwrap();
    let mut candidate = r.clone();
    candidate["files"][0] =
        json!({"path":"session.jsonl","hash":db::blob(&incoming).unwrap(),"size":incoming.len()});
    db::upsert(
        &f.db,
        "conflicts",
        &conflict,
        project_id,
        &json!({"resourceId":id,"candidate":candidate}),
    )
    .unwrap();
    db::upsert(
        &f.db,
        "bindings",
        &id,
        project_id,
        &json!({"previous":{"files":[{"path":"session.jsonl","hash":db::blob(&previous).unwrap()}]}}),
    )
    .unwrap();
    let private = native::encode(&[
        json!({"type":"user","message":{"role":"user","content":"later private turn"}}),
    ]);
    let mut local = r.clone();
    local["files"][0] =
        json!({"path":"session.jsonl","hash":db::blob(&private).unwrap(),"size":private.len()});
    db::upsert(
        &f.db,
        "local_resources",
        &id,
        project_id,
        &json!({"resource":local,"path":f.project["path"]}),
    )
    .unwrap();
    assert_eq!(
        crate::local_resources::resource(&f.db, &id).unwrap()["localChanges"],
        true
    );
    let conversation = |conflict_id| {
        tauri::async_runtime::block_on(crate::commands::session_messages(
            id.clone(),
            conflict_id,
            None,
            Some(1),
        ))
        .unwrap()["messages"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(conversation(None), "shared version");
    assert!(conversation(Some(conflict.clone())).starts_with("incoming version "));

    let uncapped =
        crate::commands::inspect_resource(id.clone(), "session.jsonl".into(), None, None).unwrap();
    let shared_transcript = uncapped["content"].as_str().unwrap();
    assert!(shared_transcript.contains("shared version"));
    assert_eq!(
        uncapped["previous"].as_str().unwrap().as_bytes(),
        previous.as_slice()
    );
    assert!(uncapped["messages"].is_array());
    let full = shared_transcript.len();
    let within =
        crate::commands::inspect_resource(id.clone(), "session.jsonl".into(), None, Some(full))
            .unwrap();
    assert!(within["content"]
        .as_str()
        .unwrap()
        .contains("shared version"));
    assert!(within["tooLarge"].is_null() && within["messages"].is_null());
    assert!(within["previous"].is_null());
    let over =
        crate::commands::inspect_resource(id.clone(), "session.jsonl".into(), None, Some(full - 1))
            .unwrap();
    assert!(over["content"].is_null());
    assert_eq!(over["tooLarge"], true);
    assert_eq!(over["size"], full);
    assert!(crate::commands::inspect_resource(
        id.clone(),
        "session.jsonl".into(),
        Some(conflict.clone()),
        None
    )
    .unwrap()["content"]
        .as_str()
        .unwrap()
        .contains("incoming version"));
    assert!(crate::commands::inspect_resource(
        uuid::Uuid::new_v4().to_string(),
        "session.jsonl".into(),
        Some(conflict.clone()),
        None
    )
    .is_err());

    let oversized = crate::commands::inspect_resource(
        id.clone(),
        "session.jsonl".into(),
        Some(conflict.clone()),
        Some(4 * 1024 * 1024),
    )
    .unwrap();
    assert_eq!(oversized["tooLarge"], true);
    let download = |resource_id: &str, inspection: &Value, path: &Path| {
        crate::commands::export_bundle(
            resource_id.into(),
            path.to_string_lossy().into(),
            Some(serde_json::from_value(inspection["sessionSnapshot"].clone()).unwrap()),
        )
    };
    let download_transcript = |inspection: &Value, name: &str| {
        let destination = f._home.path().join(name);
        download(&id, inspection, &destination).unwrap();
        let mut archive = zip::ZipArchive::new(fs::File::open(destination).unwrap()).unwrap();
        let mut transcript = String::new();
        archive
            .by_name("transcript.md")
            .unwrap()
            .read_to_string(&mut transcript)
            .unwrap();
        transcript
    };
    for (selection, expected, inspection) in [
        (None, "shared version", &over),
        (Some(conflict.clone()), "incoming version ", &oversized),
    ] {
        let opened = tauri::async_runtime::block_on(crate::transcript::open_transcript(
            id.clone(),
            selection,
            None,
        ))
        .unwrap();
        let opened = serde_json::to_value(opened).unwrap();
        assert_eq!(opened["sessionSnapshot"], inspection["sessionSnapshot"]);
        let reader = opened["readerId"].as_str().unwrap();
        let first = tauri::async_runtime::block_on(crate::transcript::read_transcript(
            reader.to_owned(),
            Some(0),
            256,
            None,
        ))
        .unwrap();
        let first = serde_json::to_value(first).unwrap();
        assert!(first["text"].as_str().unwrap().contains(expected));
        crate::transcript::close_transcript(reader.to_owned()).unwrap();
    }
    let transcript = download_transcript(&oversized, "incoming.zip");
    assert!(transcript.starts_with("## user\n\nincoming version "));
    assert_eq!(
        transcript.len(),
        oversized["size"].as_u64().unwrap() as usize
    );

    let reviewed_shared = json!({"sessionSnapshot":{"reviewed":r}});
    let reviewed_incoming = json!({"sessionSnapshot":{"reviewed":candidate,"conflictId":conflict}});
    let prompt = |inspection: &Value| {
        let selection = serde_json::from_value(inspection["sessionSnapshot"].clone()).unwrap();
        tauri::async_runtime::block_on(crate::commands::session_handoff_prompt(
            id.clone(),
            selection,
        ))
        .map(|result| result["text"].as_str().unwrap().to_owned())
    };
    assert!(prompt(&Value::Null).unwrap().contains("later private turn"));
    let shared_prompt = prompt(&reviewed_shared).unwrap();
    assert!(shared_prompt.contains("shared version"));
    assert!(!shared_prompt.contains("later private turn"));
    let incoming_prompt = prompt(&reviewed_incoming).unwrap();
    assert!(incoming_prompt.contains("incoming version"));
    assert!(!incoming_prompt.contains("later private turn"));
    assert_eq!(
        download_transcript(&reviewed_shared, "reviewed-shared.zip"),
        shared_transcript
    );
    assert_eq!(
        download_transcript(&reviewed_incoming, "reviewed-incoming.zip"),
        transcript
    );
    let blocked = f._home.path().join("blocked.zip");
    let mut tombstone = r.clone();
    tombstone["deleted"] = json!(true);
    db::upsert(&f.db, "resources", &id, project_id, &tombstone).unwrap();
    assert_eq!(
        prompt(&reviewed_shared).unwrap_err(),
        "session_snapshot_changed"
    );
    assert_eq!(
        download(&id, &reviewed_shared, &blocked).unwrap_err(),
        "session_snapshot_changed"
    );
    assert!(!blocked.exists());
    assert_eq!(
        download_transcript(&reviewed_incoming, "candidate-after-tombstone.zip"),
        transcript
    );
    let mut updated = r.clone();
    updated["title"] = json!("Updated session title");
    updated["updatedAt"] = json!(db::now());
    db::upsert(&f.db, "resources", &id, project_id, &updated).unwrap();
    assert_eq!(download_transcript(&over, "shared.zip"), shared_transcript);
    updated["files"] = candidate["files"].clone();
    db::upsert(&f.db, "resources", &id, project_id, &updated).unwrap();
    assert_eq!(
        download(&id, &over, &blocked).unwrap_err(),
        "session_snapshot_changed"
    );
    assert!(!blocked.exists());

    let other_id = uuid::Uuid::new_v4().to_string();
    let mut other = r.clone();
    other["resourceId"] = json!(other_id);
    db::upsert(&f.db, "resources", &other_id, project_id, &other).unwrap();
    assert!(download(&other_id, &oversized, &blocked).is_err());
    assert!(!blocked.exists());

    candidate["files"] = r["files"].clone();
    db::upsert(
        &f.db,
        "conflicts",
        &conflict,
        project_id,
        &json!({"resourceId":id,"candidate":candidate}),
    )
    .unwrap();
    assert_eq!(
        download(&id, &oversized, &blocked).unwrap_err(),
        "session_snapshot_changed"
    );
    assert!(!blocked.exists());

    f.db.execute("DELETE FROM conflicts WHERE id=?", [&conflict])
        .unwrap();
    assert_eq!(conversation(None), "later private turn");
    for reviewed in [&reviewed_shared, &reviewed_incoming] {
        assert_eq!(prompt(reviewed).unwrap_err(), "session_snapshot_changed");
        assert_eq!(
            download(&id, reviewed, &blocked).unwrap_err(),
            "session_snapshot_changed"
        );
        assert!(!blocked.exists());
    }
    assert_eq!(
        download(&id, &oversized, &blocked).unwrap_err(),
        "session_snapshot_changed"
    );
    assert!(!blocked.exists());
}

#[test]
fn transcript_messages_preserve_native_author_boundaries() {
    let records = vec![
        json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"## assistant\nThis is user text.\n```unclosed"}]}}),
        json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"The actual assistant response."}]}}),
        json!({"type":"response_item","payload":{"type":"function_call","name":"read_file","arguments":"{}"}}),
    ];
    let messages = native::transcript_messages(&records);
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(
        messages[0]["content"],
        "## assistant\nThis is user text.\n```unclosed"
    );
    assert_eq!(messages[1]["role"], "assistant");
    assert_eq!(messages[1]["content"], "The actual assistant response.");
    assert_eq!(messages[2]["role"], "Tool record");
    assert!(native::transcript(&records).contains("## assistant\n\nThe actual assistant response."));
}

fn paginated_turn(id: &str, marker: &str, start: u64) -> Vec<Value> {
    let turn = uuid::Uuid::new_v4().to_string();
    let stamp = "2026-10-02T00:00:00.000Z";
    let mut records = vec![
        json!({"type":"event_msg","payload":{"type":"task_started","turn_id":turn,"model_context_window":258400,"collaboration_mode_kind":"default"}}),
        json!({"type":"event_msg","payload":{"type":"user_message","message":marker,"images":[],"local_images":[],"text_elements":[]}}),
    ];
    for (role, text) in [
        ("user", marker.to_owned()),
        ("assistant", format!("Answer to {marker}")),
    ] {
        let message_id = format!("msg_{}", uuid::Uuid::new_v4());
        records.push(json!({"type":"response_item","metadata":{"retained_source":{"id":{"message_id":message_id,"turn_id":turn,"role":role},"revision":format!("retained_{}",uuid::Uuid::new_v4()),"complete":true},"client_authored":false,"user_input_order":if role=="user" {0} else {1}},"payload":{"type":"message","id":message_id,"role":role,"content":[{"type":if role=="user" {"input_text"} else {"output_text"},"text":text}]}}));
        let item = if role == "user" {
            json!({"type":"UserMessage","id":message_id,"content":[{"type":"text","text":text,"text_elements":[]}]})
        } else {
            json!({"type":"AgentMessage","id":message_id,"content":[{"type":"Text","text":text}],"phase":"final_answer"})
        };
        records.push(json!({"type":"event_msg","payload":{"type":"item_completed","thread_id":id,"turn_id":turn,"item":item}}));
    }
    records.push(json!({"type":"response_item","payload":{"type":"function_call","call_id":format!("call_{turn}"),"name":"fixture_check","arguments":"{}"}}));
    records.push(json!({"type":"response_item","payload":{"type":"function_call_output","call_id":format!("call_{turn}"),"output":format!("Tool result for {marker}")}}));
    records.push(json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":turn,"last_agent_message":format!("Answer to {marker}")}}));
    for (i, r) in records.iter_mut().enumerate() {
        r["ordinal"] = json!(start + i as u64);
        r["timestamp"] = json!(stamp);
    }
    records
}

fn paginated_chain(f: &Fixture) -> (Value, Vec<PathBuf>) {
    let directory = native::codex_home().unwrap().join("sessions/2026/10/02");
    fs::create_dir_all(&directory).unwrap();
    let mut paths = Vec::new();
    let mut parent: Option<(String, u64, usize)> = None;
    for marker in ["Ancestor α 🌊", "Middle β", "Leaf γ"] {
        let id = uuid::Uuid::new_v4().to_string();
        let ordinal = parent.as_ref().map(|p| p.1).unwrap_or(0);
        let mut meta = json!({"type":"session_meta","timestamp":"2026-10-02T00:00:00.000Z","ordinal":ordinal,"payload":{"id":id,"session_id":id,"timestamp":"2026-10-02T00:00:00.000Z","cwd":f.root,"cli_version":"0.159.2","history_mode":"paginated","source":"cli","originator":"codex_cli_rs","model_provider":"openai"}});
        if let Some((parent_id, end, offset)) = parent {
            meta["payload"]["history_base"] =
                json!({"thread_id":parent_id,"end_ordinal_exclusive":end,"end_byte_offset":offset});
            meta["payload"]["forked_from_id"] = json!(parent_id);
            meta["payload"]["forked_from_ordinal_exclusive"] = json!(end);
        }
        let mut records = vec![meta];
        records.extend(paginated_turn(&id, marker, ordinal + 1));
        if marker == "Middle β" {
            records.push(json!({"type":"compacted","timestamp":"2026-10-02T00:00:00.000Z","ordinal":ordinal+records.len() as u64,"payload":{"message":"Compacted fixture","replacement_history":[{"type":"message","role":"user","content":[{"type":"input_text","text":"Compact context retained 🌊"}]}]}}));
        }
        let bytes = native::encode(&records);
        parent = Some((id.clone(), ordinal + records.len() as u64, bytes.len()));
        let path = directory.join(format!("rollout-2026-10-02T00-00-00-{id}.jsonl"));
        fs::write(&path, bytes).unwrap();
        paths.push(path);
    }
    let history = History::local(paths.last().unwrap(), Some(&f.root)).unwrap();
    let resource = json!({"resourceId":uuid::Uuid::new_v4().to_string(),"projectId":f.project["id"],"kind":"session","source":"codex","logicalPath":"codex/import-test","title":"Paginated import","files":history.files().unwrap(),"revision":1,"owner":db::get(&f.db,"user").unwrap(),"deleted":false});
    (resource, paths)
}

#[test]
fn paginated_snapshots_preserve_exact_ancestry_and_export_without_sources() {
    let f = Fixture::new();
    let (resource, paths) = paginated_chain(&f);
    let original = paths
        .iter()
        .map(|p| fs::read(p).unwrap())
        .collect::<Vec<_>>();
    let mut root_records = native::complete_records(&original[0]).unwrap();
    let id = root_records[0]["payload"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    root_records.extend(paginated_turn(
        &id,
        "PRIVATE LATER BRANCH",
        root_records.len() as u64,
    ));
    fs::write(&paths[0], native::encode(&root_records)).unwrap();
    let snapshot = History::local(paths.last().unwrap(), Some(&f.root)).unwrap();
    assert_eq!(
        snapshot.files().unwrap(),
        resource["files"].as_array().unwrap().clone()
    );
    assert!(!native::transcript(&snapshot.records()).contains("PRIVATE LATER BRANCH"));
    assert_eq!(fs::read(&paths[1]).unwrap(), original[1]);
    assert_eq!(fs::read(&paths[2]).unwrap(), original[2]);
    for path in paths {
        fs::remove_file(path).unwrap();
    }
    let detached = History::resource(&resource).unwrap();
    let transcript = native::transcript(&detached.records());
    for marker in ["Ancestor α 🌊", "Middle β", "Leaf γ", "Tool result"] {
        assert!(transcript.contains(marker));
    }
    db::upsert(
        &f.db,
        "resources",
        resource["resourceId"].as_str().unwrap(),
        f.project["id"].as_str().unwrap(),
        &resource,
    )
    .unwrap();
    let inspected = crate::commands::inspect_resource(
        resource["resourceId"].as_str().unwrap().into(),
        "session.jsonl".into(),
        None,
        None,
    )
    .unwrap();
    assert!(inspected["content"]
        .as_str()
        .unwrap()
        .contains("Ancestor α 🌊"));
    let bundle = f.root.join("complete.orka-session");
    let handoff =
        crate::session_launcher::handoff_prompt(resource["resourceId"].as_str().unwrap()).unwrap();
    let text = handoff["text"].as_str().unwrap();
    for marker in ["Ancestor α 🌊", "Middle β", "Leaf γ"] {
        assert!(text.contains(marker));
    }
    assert!(!text.contains("PRIVATE LATER BRANCH"));
    assert!(!text.contains("Tool result"));
    bundles::export(&f.db, resource["resourceId"].as_str().unwrap(), &bundle).unwrap();
    bundles::import(&f.db, f.project["id"].as_str().unwrap(), &bundle).unwrap();
    let copy = detached
        .independent_paginated(&uuid::Uuid::new_v4().to_string(), &f.root.join("接続 🌊"))
        .unwrap();
    assert!(copy.records[0]["payload"]["history_base"].is_null());
    assert_eq!(native::transcript(&copy.records), transcript);
    assert_eq!(
        copy.records
            .iter()
            .filter(|r| r["type"] == "session_meta")
            .count(),
        1
    );
    assert!(copy
        .records
        .iter()
        .enumerate()
        .all(|(i, r)| r["ordinal"] == i));
}

#[test]
fn paginated_invalid_or_private_ancestry_is_rejected() {
    let f = Fixture::new();
    let (resource, paths) = paginated_chain(&f);
    let mut missing = resource.clone();
    missing["files"].as_array_mut().unwrap().pop();
    assert!(History::resource(&missing).is_err());
    let mut duplicate = resource.clone();
    duplicate["files"]
        .as_array_mut()
        .unwrap()
        .push(resource["files"][1].clone());
    assert!(History::resource(&duplicate).is_err());
    let bytes = fs::read(paths.last().unwrap()).unwrap();
    let mut records = native::complete_records(&bytes).unwrap();
    records[0]["payload"]["history_base"]["end_byte_offset"] = json!(1);
    fs::write(paths.last().unwrap(), native::encode(&records)).unwrap();
    assert!(History::local(paths.last().unwrap(), Some(&f.root)).is_err());
    fs::write(paths.last().unwrap(), &bytes).unwrap();
    let mut ancestor = native::complete_records(&fs::read(&paths[0]).unwrap()).unwrap();
    ancestor[0]["payload"]["cwd"] = json!(f._home.path().join("private"));
    fs::write(&paths[0], native::encode(&ancestor)).unwrap();
    assert!(History::local(paths.last().unwrap(), Some(&f.root)).is_err());
    let mut snapshot = History::resource(&resource).unwrap();
    snapshot.rollouts[0].records[0]["payload"]["subagent_history_start_ordinal"] = json!(5);
    assert!(snapshot
        .independent_paginated(&uuid::Uuid::new_v4().to_string(), &f.root)
        .is_err());
}

#[test]
#[ignore = "requires installed Codex with pagination; isolated native integration"]
fn paginated_native_import_is_visible_restartable_and_does_not_echo() {
    check_paginated_native_import(false);
}

#[test]
#[ignore = "requires installed Codex; isolated same-thread segment integration"]
fn segmented_paginated_native_import_is_complete_and_restartable() {
    check_paginated_native_import(true);
}

fn check_paginated_native_import(segmented: bool) {
    let f = Fixture::new();
    f.select_codex_binary();
    let (resource, source_paths) = if segmented {
        segmented_chain(&f)
    } else {
        paginated_chain(&f)
    };
    fs::remove_dir_all(native::codex_home().unwrap()).unwrap();
    let target_home = f._home.path().join("receiving-codex");
    std::env::set_var("CODEX_HOME", &target_home);
    let target = f.root.join("接続 🌊");
    fs::create_dir(&target).unwrap();
    let mut project = f.project.clone();
    project["path"] = json!(target);
    db::upsert(
        &f.db,
        "projects",
        project["id"].as_str().unwrap(),
        "",
        &project,
    )
    .unwrap();
    db::upsert(
        &f.db,
        "resources",
        resource["resourceId"].as_str().unwrap(),
        project["id"].as_str().unwrap(),
        &resource,
    )
    .unwrap();
    let binding = f.install_native_session(&project, &resource).unwrap();
    let id = binding["nativeId"].as_str().unwrap();
    assert!(source_paths.iter().all(|p| !p.exists()));
    assert_eq!(binding["paths"].as_array().unwrap().len(), 1);
    let imported = History::local(
        std::path::Path::new(binding["paths"][0].as_str().unwrap()),
        Some(&target),
    )
    .unwrap();
    assert_eq!(imported.rollouts.len(), 1);
    let before = imported.records();
    indexer::scan(&f.db, &project).unwrap();
    indexer::scan(&f.db, &project).unwrap();
    assert!(f.outbox().is_empty());
    assert_eq!(f.resources().len(), 1);
    assert_eq!(
        before
            .iter()
            .filter(|r| r["payload"]["type"] == "task_started")
            .count(),
        3
    );
    assert_eq!(
        before
            .iter()
            .filter(|r| r["payload"]["type"] == "task_complete")
            .count(),
        3
    );
    let mut rpc = native::Rpc::connect().unwrap();
    let listed = rpc
        .call(
            "thread/list",
            json!({"cwd":target,"limit":100,"modelProviders":[]}),
        )
        .unwrap();
    assert!(
        listed["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == id),
        "Imported session absent: {listed}"
    );
    let read = rpc
        .call("thread/read", json!({"threadId":id,"includeTurns":false}))
        .unwrap();
    assert!(read["thread"]["projectId"].is_string());
    assert_eq!(read["thread"]["cwd"], json!(target));
    let resumed = rpc
        .call("thread/resume", json!({"threadId":id,"excludeTurns":true}))
        .unwrap();
    assert_eq!(resumed["thread"]["historyMode"], "paginated");
    assert_eq!(resumed["thread"]["cwd"], json!(target));
    let mut cursor = Value::Null;
    let mut items = Vec::new();
    loop {
        let page = rpc
            .call(
                "thread/items/list",
                json!({"threadId":id,"limit":2,"cursor":cursor}),
            )
            .unwrap();
        items.extend(page["data"].as_array().unwrap().clone());
        cursor = page["nextCursor"].clone();
        if cursor.is_null() {
            break;
        }
    }
    assert_eq!(items.len(), 6);
    for (i, marker) in ["Ancestor α 🌊", "Middle β", "Leaf γ"].iter().enumerate() {
        assert_eq!(items[i * 2]["item"]["content"][0]["text"], *marker);
        assert_eq!(
            items[i * 2 + 1]["item"]["text"],
            format!("Answer to {marker}")
        );
    }
    let expected_ids = before
        .iter()
        .filter(|r| r["payload"]["type"] == "item_completed")
        .map(|r| r["payload"]["item"]["id"].clone())
        .collect::<Vec<_>>();
    assert_eq!(
        items
            .iter()
            .map(|i| i["item"]["id"].clone())
            .collect::<Vec<_>>(),
        expected_ids
    );
    assert!(
        before
            .iter()
            .any(|r| r["type"] == "compacted"
                && r.to_string().contains("Compact context retained 🌊"))
    );
    rpc.call("thread/unsubscribe", json!({"threadId":id}))
        .unwrap();
    let fork = rpc.call("thread/fork",json!({"threadId":id,"excludeTurns":true,"deferGoalContinuation":true,"threadSource":"cli"})).unwrap();
    rpc.call(
        "thread/unsubscribe",
        json!({"threadId":fork["thread"]["id"]}),
    )
    .unwrap();
    drop(rpc);
    let after_resume = History::local(
        std::path::Path::new(binding["paths"][0].as_str().unwrap()),
        Some(&target),
    )
    .unwrap();
    assert_eq!(
        native::transcript(&after_resume.records()),
        native::transcript(&before)
    );
    indexer::scan(&f.db, &project).unwrap();
    assert!(
        f.resources().iter().any(
            |r| r["logicalPath"] == format!("codex/{}", fork["thread"]["id"].as_str().unwrap())
        ),
        "A later native fork must be captured"
    );
    sync::materialize(&f.db, &project, &resource).unwrap();
    assert_eq!(
        indexer::binding(&f.db, resource["resourceId"].as_str().unwrap()).unwrap()["nativeId"],
        id
    );
}

#[test]
#[ignore = "requires installed Codex; isolated native retry integration"]
fn paginated_import_retries_reuse_identity_and_preserve_local_edits() {
    let f = Fixture::new();
    f.select_codex_binary();
    let (mut resource, _) = paginated_chain(&f);
    fs::remove_dir_all(native::codex_home().unwrap()).unwrap();
    let mut broken_project = f.project.clone();
    broken_project["name"] = Value::Null;
    assert!(f
        .install_native_session(&broken_project, &resource)
        .is_err());
    let attempts = db::rows(
        &f.db,
        "SELECT value FROM meta WHERE key LIKE 'codexImport:%'",
        &[],
    )
    .unwrap();
    let child = attempts[0]["child"].clone();
    assert!(child["id"].is_string());
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(
        f.outbox().is_empty(),
        "Partial imports must not be uploaded as new conversations"
    );
    f.install_native_session(&f.project, &resource).unwrap();
    let binding = indexer::binding(&f.db, resource["resourceId"].as_str().unwrap()).unwrap();
    assert_eq!(binding["nativeId"], child["id"]);
    resource["resourceId"] = json!(uuid::Uuid::new_v4().to_string());
    assert!(f
        .install_native_session(&broken_project, &resource)
        .is_err());
    let attempts = db::rows(
        &f.db,
        "SELECT value FROM meta WHERE key LIKE 'codexImport:%'",
        &[],
    )
    .unwrap();
    let child2 = attempts
        .iter()
        .find(|a| a["child"]["id"] != child["id"])
        .unwrap()["child"]
        .clone();
    f.db.execute(
        "INSERT INTO active VALUES(?,?)",
        rusqlite::params![
            child2["id"].as_str().unwrap(),
            json!({"pid":std::process::id()}).to_string()
        ],
    )
    .unwrap();
    assert!(f
        .install_native_session(&f.project, &resource)
        .unwrap_err()
        .contains("open"));
    f.db.execute("DELETE FROM active", []).unwrap();
    let path = child2["path"].as_str().unwrap();
    let mut records = native::complete_records(&fs::read(path).unwrap()).unwrap();
    records.extend(paginated_turn(
        child2["id"].as_str().unwrap(),
        "Local continuation",
        records.len() as u64,
    ));
    let changed = native::encode(&records);
    fs::write(path, &changed).unwrap();
    assert!(f
        .install_native_session(&f.project, &resource)
        .unwrap_err()
        .contains("changed"));
    assert_eq!(fs::read(path).unwrap(), changed);
    assert!(
        indexer::binding(&f.db, resource["resourceId"].as_str().unwrap()).unwrap()["nativeId"]
            .is_null()
    );
}

#[test]
fn malformed_paginated_records_return_errors_without_native_writes() {
    let f = Fixture::new();
    let (resource, _) = paginated_chain(&f);
    for bad in [
        json!({"type":"turn_context","payload":"invalid"}),
        json!({"type":"event_msg","payload":{"type":"thread_settings_applied","thread_settings":[]}}),
    ] {
        let mut r = resource.clone();
        let mut records = native::complete_records(
            &db::blob_read(r["files"][0]["hash"].as_str().unwrap()).unwrap(),
        )
        .unwrap();
        let ordinal = records[1]["ordinal"].clone();
        records[1] = bad;
        records[1]["ordinal"] = ordinal;
        let bytes = native::encode(&records);
        r["files"][0]["hash"] = json!(db::blob(&bytes).unwrap());
        r["files"][0]["size"] = json!(bytes.len());
        assert!(History::resource(&r).err().unwrap().contains("shape"));
    }
}

#[test]
#[ignore = "requires installed Codex; isolated legacy adapter regression"]
fn legacy_native_import_still_registers_and_resumes() {
    let f = Fixture::new();
    f.select_codex_binary();
    let (mut resource, _) = paginated_chain(&f);
    let mut rollout = History::resource(&resource)
        .unwrap()
        .independent_paginated(&uuid::Uuid::new_v4().to_string(), &f.root)
        .unwrap();
    rollout.records[0]["payload"]["history_mode"] = json!("legacy");
    for record in &mut rollout.records {
        record.as_object_mut().unwrap().remove("ordinal");
    }
    let bytes = native::encode(&rollout.records);
    resource["files"] = json!([{"path":"session.jsonl","hash":db::blob(&bytes).unwrap(),"size":bytes.len(),"executable":false}]);
    fs::remove_dir_all(native::codex_home().unwrap()).unwrap();
    let binding = f.install_native_session(&f.project, &resource).unwrap();
    let mut rpc = native::Rpc::connect().unwrap();
    let listed = rpc
        .call(
            "thread/list",
            json!({"cwd":f.root,"modelProviders":[],"limit":100}),
        )
        .unwrap();
    assert_eq!(listed["data"].as_array().unwrap().len(), 1);
    assert_eq!(listed["data"][0]["id"], binding["nativeId"]);
    let resumed = rpc
        .call(
            "thread/resume",
            json!({"threadId":binding["nativeId"],"excludeTurns":true}),
        )
        .unwrap();
    assert_eq!(resumed["thread"]["historyMode"], "legacy");
    assert_eq!(resumed["thread"]["cwd"], f.project["path"]);
    rpc.call(
        "thread/unsubscribe",
        json!({"threadId":binding["nativeId"]}),
    )
    .unwrap();
}

fn segmented_chain(f: &Fixture) -> (Value, Vec<PathBuf>) {
    let (mut resource, paths) = paginated_chain(f);
    let common_id = native::complete_records(&fs::read(&paths[0]).unwrap()).unwrap()[0]["payload"]
        ["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut previous_size = 0;
    let mut mapped = Vec::new();
    for (i, path) in paths.iter().enumerate() {
        let mut records = native::complete_records(&fs::read(path).unwrap()).unwrap();
        records[0]["payload"]["id"] = json!(common_id);
        records[0]["payload"]["session_id"] = json!(common_id);
        if i > 0 {
            records[0]["payload"]["history_base"]["thread_id"] = json!(common_id);
            records[0]["payload"]["history_base"]["end_byte_offset"] = json!(previous_size);
            records[0]["payload"]
                .as_object_mut()
                .unwrap()
                .remove("forked_from_id");
            records[0]["payload"]
                .as_object_mut()
                .unwrap()
                .remove("forked_from_ordinal_exclusive");
        }
        let bytes = native::encode(&records);
        previous_size = bytes.len();
        let target = if i == 0 {
            path.clone()
        } else {
            path.with_file_name(format!(
                "rollout-2026-10-02T00-00-00-{common_id}_{}.jsonl",
                uuid::Uuid::new_v4()
            ))
        };
        fs::remove_file(path).unwrap();
        fs::write(&target, bytes).unwrap();
        mapped.push(target);
    }
    resource["files"] = json!(History::local(mapped.last().unwrap(), Some(&f.root))
        .unwrap()
        .files()
        .unwrap());
    (resource, mapped)
}

#[test]
fn segmented_paginated_history_tracks_one_session_and_newest_binding() {
    let f = Fixture::new();
    let (resource, paths) = segmented_chain(&f);
    let leaf_bytes = fs::read(&paths[2]).unwrap();
    let middle_bytes = fs::read(&paths[1]).unwrap();
    fs::remove_file(&paths[2]).unwrap();
    fs::remove_file(&paths[1]).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.resources().len(), 1);
    let id = f.resources()[0]["resourceId"].as_str().unwrap().to_owned();
    assert_eq!(
        indexer::binding(&f.db, &id).unwrap()["paths"][0],
        json!(paths[0])
    );
    f.db.execute("DELETE FROM outbox", []).unwrap();
    fs::write(&paths[1], middle_bytes).unwrap();
    fs::write(&paths[2], leaf_bytes).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.resources().len(), 1);
    assert_eq!(f.outbox().len(), 1);
    let binding = indexer::binding(&f.db, &id).unwrap();
    assert_eq!(binding["paths"][0], json!(paths[2]));
    assert_eq!(f.resources()[0]["files"], resource["files"]);
    let files = History::resource(&resource).unwrap().files().unwrap();
    assert_eq!(files.len(), 3);
    assert_ne!(files[1]["path"], files[2]["path"]);
    let hashes = sync::live_hash(&binding, "session", &f.root).unwrap();
    assert_eq!(hashes[0], indexer::manifest_hash(&resource["files"]));
    let queued = f.outbox();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox(), queued);
}

#[test]
#[ignore = "requires installed Codex for native active-session checks"]
fn segmented_paginated_history_rejects_conflicting_ancestors_and_honors_archived_heads() {
    let f = Fixture::new();
    f.select_codex_binary();
    fs::create_dir_all(native::claude_home().unwrap().join("projects")).unwrap();
    let (_, paths) = segmented_chain(&f);
    let archive = native::codex_home().unwrap().join("archived_sessions");
    fs::create_dir_all(&archive).unwrap();
    let id = native::complete_records(&fs::read(&paths[0]).unwrap()).unwrap()[0]["payload"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let original = fs::read(&paths[0]).unwrap();
    let duplicate = archive.join(format!(
        "rollout-2026-10-02T00-00-00-{id}_{}.jsonl",
        uuid::Uuid::new_v4()
    ));
    fs::write(&duplicate, &original).unwrap();
    assert!(History::local(&paths[2], Some(&f.root)).is_ok());
    let text = String::from_utf8(original)
        .unwrap()
        .replace("Ancestor", "Altered!");
    fs::write(&duplicate, text).unwrap();
    assert!(History::local(&paths[2], Some(&f.root))
        .err()
        .unwrap()
        .contains("Ambiguous"));
    fs::remove_file(&duplicate).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let resource = f.resources()[0].clone();
    let binding = indexer::binding(&f.db, resource["resourceId"].as_str().unwrap()).unwrap();
    let archived = archive.join(paths[2].file_name().unwrap());
    fs::rename(&paths[2], &archived).unwrap();
    assert_eq!(
        crate::history::current_path(&paths[0], &id).unwrap(),
        archived
    );
    assert_eq!(
        sync::live_hash(&binding, "session", &f.root).unwrap()[0],
        indexer::manifest_hash(&json!([]))
    );
    let queued = f.outbox();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox(), queued);
    assert_eq!(
        indexer::binding(&f.db, resource["resourceId"].as_str().unwrap()).unwrap()["paths"],
        binding["paths"]
    );
    f.db.execute("DELETE FROM outbox", []).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox().len(), 1);
    assert_eq!(f.outbox()[0]["resource"]["deleted"], true);
}

#[test]
fn env_skill_guards_run_before_caching_and_preserve_local_secrets() {
    let f = Fixture::new();
    let directory = f.root.join(".agents/skills/secret-test");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("SKILL.md"), "safe skill").unwrap();
    fs::write(directory.join(".env"), "KEY=ENV_CANARY_DO_NOT_CACHE").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(
        db::rows(&f.db, "SELECT json_object('error',error) FROM errors", &[])
            .unwrap()
            .iter()
            .any(|e| e["error"]
                .as_str()
                .is_some_and(|e| e.contains("Secret files")))
    );
    assert!(f.outbox().is_empty());
    assert!(!db::blob_path(&db::digest(b"KEY=ENV_CANARY_DO_NOT_CACHE"))
        .unwrap()
        .exists());
    assert!(packages::install(&f.root, &directory, &[]).is_err());
    assert_eq!(
        fs::read_to_string(directory.join(".env")).unwrap(),
        "KEY=ENV_CANARY_DO_NOT_CACHE"
    );
    let id = uuid::Uuid::new_v4().to_string();
    let secret = json!({"resourceId":id,"projectId":f.project["id"],"kind":"skill","files":[{"path":".env.production","hash":db::digest(b"another canary"),"size":14,"executable":false}],"deleted":false});
    db::upsert(
        &f.db,
        "resources",
        &id,
        f.project["id"].as_str().unwrap(),
        &secret,
    )
    .unwrap();
    assert!(bundles::export(&f.db, &id, &f.root.join("unsafe.zip")).is_err());
    assert!(!f.root.join("unsafe.zip").exists());
}

#[test]
fn session_presentation_preview_preserves_stored_resource() {
    let f = Fixture::new();
    let records = vec![
        json!({"type":"response_item","payload":{"role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions\n<INSTRUCTIONS>Project context</INSTRUCTIONS>"}]}}),
        json!({"type":"response_item","payload":{"role":"user","content":[{"type":"input_text","text":"Clean up the session list"}]}}),
    ];
    let bytes = native::encode(&records);
    let id = uuid::Uuid::new_v4().to_string();
    let original = json!({"resourceId":id,"projectId":f.project["id"],"kind":"session","title":"# AGENTS.md instructions","files":[{"path":"session.jsonl","hash":db::blob(&bytes).unwrap()}],"deleted":false});
    db::upsert(
        &f.db,
        "resources",
        &id,
        f.project["id"].as_str().unwrap(),
        &original,
    )
    .unwrap();
    let title =
        tauri::async_runtime::block_on(crate::commands::session_display_title(id.clone())).unwrap();
    assert_eq!(title.as_deref(), Some("Clean up the session list"));
    assert_eq!(f.resources()[0], original);
    assert!(f.outbox().is_empty());
    let mut corrupt = original.clone();
    corrupt["files"][0]["hash"] = json!(db::blob(b"invalid JSON\n").unwrap());
    db::upsert(
        &f.db,
        "resources",
        &id,
        f.project["id"].as_str().unwrap(),
        &corrupt,
    )
    .unwrap();
    assert!(
        tauri::async_runtime::block_on(crate::commands::session_display_title(id.clone())).is_err()
    );
    let mut deleted = original.clone();
    deleted["deleted"] = json!(true);
    db::upsert(
        &f.db,
        "resources",
        &id,
        f.project["id"].as_str().unwrap(),
        &deleted,
    )
    .unwrap();
    assert!(tauri::async_runtime::block_on(crate::commands::session_display_title(id)).is_err());
}

#[test]
fn recovered_legacy_import_can_finish_after_lost_fork_response() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let (mut resource, _) = paginated_chain(&f);
    let mut rollout = History::resource(&resource)
        .unwrap()
        .independent_paginated(&uuid::Uuid::new_v4().to_string(), &f.root)
        .unwrap();
    rollout.records[0]["payload"]["history_mode"] = json!("legacy");
    for record in &mut rollout.records {
        record.as_object_mut().unwrap().remove("ordinal");
    }
    let bytes = native::encode(&rollout.records);
    resource["files"] = json!([{"path":"session.jsonl","hash":db::blob(&bytes).unwrap(),"size":bytes.len(),"executable":false}]);
    fs::remove_dir_all(native::codex_home().unwrap()).unwrap();
    let native_dir = native::codex_home().unwrap().join("sessions/2026/10/02");
    fs::create_dir_all(&native_dir).unwrap();
    let staged_id = uuid::Uuid::new_v4().to_string();
    let child_id = uuid::Uuid::new_v4().to_string();
    rollout.records[0]["payload"]["id"] = json!(staged_id);
    fs::write(
        native_dir.join(format!("rollout-2026-10-02T00-00-00-{staged_id}.jsonl")),
        native::encode(&rollout.records),
    )
    .unwrap();
    rollout.records[0]["payload"]["id"] = json!(child_id);
    rollout.records[0]["payload"]["forked_from_id"] = json!(staged_id);
    fs::write(
        native_dir.join(format!("rollout-2026-10-02T00-00-00-{child_id}.jsonl")),
        native::encode(&rollout.records),
    )
    .unwrap();
    let key = format!(
        "codexImport:{}:{}:{}:{}",
        f.project["id"].as_str().unwrap(),
        resource["resourceId"].as_str().unwrap(),
        resource["revision"],
        db::digest(resource["files"].to_string().as_bytes())
    );
    db::set(
        &f.db,
        &key,
        &json!({"ids":[staged_id],"strategy":"legacy","date":"2026-10-02T00-00-00"}),
    )
    .unwrap();
    let bin = f._home.path().join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    let cli = bin.join("codex");
    fs::write(&cli, r##"#!/usr/bin/env python3
import json,os,sys
if '--version' in sys.argv:
 print('codex-cli 0.159.2')
 sys.exit()
for line in sys.stdin:
 request=json.loads(line)
 if 'id' not in request: continue
 result={'codexHome':os.environ['CODEX_HOME'],'userAgent':'codex/0.159.2 test'} if request['method']=='initialize' else {'data':[],'project':{'id':'test-project'}}
 print(json.dumps({'id':request['id'],'result':result}),flush=True)
"##).unwrap();
    fs::set_permissions(&cli, fs::Permissions::from_mode(0o755)).unwrap();
    let result = crate::codex_import::materialize(&f.db, &f.project, &resource, &json!({}));
    let (recovered_id, path) = result.expect("An unedited recovered fork should finish importing");
    assert_eq!(recovered_id, child_id);
    let original = fs::read(&path).unwrap();
    assert_eq!(original, native::encode(&rollout.records));
    let mut saved = db::get(&f.db, &key).unwrap();
    assert_eq!(saved["guard"], db::digest(&original));
    saved.as_object_mut().unwrap().remove("guard");
    db::set(&f.db, &key, &saved).unwrap();
    crate::codex_import::materialize(&f.db, &f.project, &resource, &json!({})).unwrap();
    let edited = [original.as_slice(), b"\n"].concat();
    fs::write(&path, &edited).unwrap();
    assert!(
        crate::codex_import::materialize(&f.db, &f.project, &resource, &json!({}))
            .unwrap_err()
            .contains("session changed")
    );
    assert_eq!(fs::read(&path).unwrap(), edited);
}

#[test]
fn configuration_saves_use_the_workspace_lock_even_for_the_current_service() {
    let f = Fixture::new();
    let config = json!({"apiUrl":"https://service.example","syncMinutes":5});
    db::set(&f.db, "config", &config).unwrap();
    let _lock = crate::projects::lock().unwrap();

    let result = tauri::async_runtime::block_on(crate::commands::configure(
        json!({"apiUrl":"https://service.example","syncMinutes":10}),
    ));

    assert!(result.unwrap_err().contains("operation is in progress"));
    assert_eq!(db::get(&f.db, "config").unwrap(), config);
}

#[test]
fn an_interval_picked_in_settings_stays_picked_until_it_changes() {
    let f = Fixture::new();
    db::set(&f.db, "user", &Value::Null).unwrap();
    let configure = |config: Value| {
        tauri::async_runtime::block_on(crate::commands::configure(config)).unwrap();
        db::get(&f.db, "config").unwrap()
    };
    let service = "https://service.example";
    let picked = json!({"apiUrl":service,"syncMinutes":15,"syncMinutesChosen":true});
    assert_eq!(configure(picked)["syncMinutesChosen"], true);
    // Saving the same interval again, as sign-in does, keeps it picked.
    let saved = configure(json!({"apiUrl":service,"syncMinutes":15}));
    assert_eq!(saved["syncMinutesChosen"], true);
    // An interval saved without being picked isn't.
    let other = configure(json!({"apiUrl":service,"syncMinutes":5}));
    assert_eq!(other.get("syncMinutesChosen"), None);
}

/// A profile still on 15 minutes, the former default, moves to five as the
/// app starts, once. The move and the note that it happened are one write
/// of the configuration, and a Settings save keeps the note.
#[test]
fn a_profile_on_the_former_default_interval_moves_to_five_minutes_once() {
    use crate::sync_schedule::MIGRATED;
    let f = Fixture::new();
    let root = db::root().unwrap();
    let service = "https://service.example";
    let fifteen = json!({"apiUrl":service,"syncMinutes":15});
    let picked = json!({"apiUrl":service,"syncMinutes":15,"syncMinutesChosen":true});
    for (stored, moved) in [
        (fifteen.clone(), true),
        (json!({"apiUrl":service,"syncMinutes":1}), false),
        (json!({"apiUrl":service,"syncMinutes":5}), false),
        (picked, false),
    ] {
        db::set(&f.db, "config", &stored).unwrap();
        crate::prepare_profile(&f.db);
        let mut expected = stored.clone();
        if moved {
            expected["syncMinutes"] = json!(5);
        }
        expected[MIGRATED] = json!(moved);
        assert_eq!(db::get(&f.db, "config").unwrap(), expected, "{stored}");
        let snapshot = crate::commands::snapshot().unwrap();
        assert_eq!(snapshot["syncMinutesMigrated"], moved, "{stored}");
    }

    // A profile without a configuration has nothing to move.
    fs::remove_file(root.join("config.json")).unwrap();
    crate::prepare_profile(&f.db);
    assert_eq!(db::get(&f.db, "config").unwrap(), Value::Null);

    // It moves once, so 15 saved again in Settings stays.
    db::set(&f.db, "config", &fifteen).unwrap();
    crate::prepare_profile(&f.db);
    tauri::async_runtime::block_on(crate::commands::configure(fifteen)).unwrap();
    crate::prepare_profile(&f.db);
    let config = db::get(&f.db, "config").unwrap();
    assert_eq!(
        (&config["syncMinutes"], &config[MIGRATED]),
        (&json!(15), &json!(true))
    );
    assert_eq!(
        crate::commands::snapshot().unwrap()["syncMinutesMigrated"],
        true
    );
}

/// Only the app moves the interval, as it starts and before it takes a
/// Settings save. The background worker, which may run in another process,
/// never rewrites the configuration, so the two can't race.
#[test]
fn the_background_worker_leaves_the_former_default_interval_alone() {
    let f = Fixture::new();
    db::set(&f.db, "user", &Value::Null).unwrap();
    let fifteen = json!({"apiUrl":"https://service.example","syncMinutes":15});
    db::set(&f.db, "config", &fifteen).unwrap();
    db::set(&f.db, "background", &json!(false)).unwrap();
    let worker = std::thread::spawn(|| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(crate::sync::run_mode(true));
    });
    let started = std::time::Instant::now();
    while db::get(&f.db, "daemon").unwrap()["running"] != true
        && started.elapsed() < std::time::Duration::from_secs(10)
    {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    db::set(&f.db, "background", &json!(true)).unwrap();
    worker.join().unwrap();

    assert_eq!(db::get(&f.db, "daemon").unwrap()["running"], true);
    assert_eq!(db::get(&f.db, "config").unwrap(), fifteen);
}

#[test]
fn service_profiles_isolate_same_identity_and_preserve_legacy_cache() {
    let _f = Fixture::new();
    let id = uuid::Uuid::new_v4().to_string();
    let cloud = "https://cloud.example.com";
    let private = "https://private.example.com";
    let legacy = db::root().unwrap().join(&id);
    let old = db::open_at(&legacy).unwrap();
    db::set(&old, "sentinel", &json!("legacy pending work")).unwrap();
    db::set(&old, "config", &json!({"apiUrl":cloud,"syncMinutes":15})).unwrap();
    db::profile(&id).unwrap();
    let cloud_db = db::open().unwrap();
    let blob = db::blob(b"cloud-only content").unwrap();
    assert_eq!(
        db::get(&cloud_db, "sentinel").unwrap(),
        "legacy pending work"
    );
    db::set(
        &cloud_db,
        "config",
        &json!({"apiUrl":private,"syncMinutes":15}),
    )
    .unwrap();
    let private_db = db::open().unwrap();
    assert!(db::get(&private_db, "sentinel").unwrap().is_null());
    assert!(db::blob_read(&blob).is_err());
    db::set(&private_db, "sentinel", &json!("private work")).unwrap();
    db::set(
        &private_db,
        "config",
        &json!({"apiUrl":cloud,"syncMinutes":15}),
    )
    .unwrap();
    assert_eq!(
        db::get(&db::open().unwrap(), "sentinel").unwrap(),
        "legacy pending work"
    );
    assert_eq!(db::blob_read(&blob).unwrap(), b"cloud-only content");
    assert_ne!(
        db::profile_path(&id, cloud).unwrap(),
        db::profile_path(&id, private).unwrap()
    );
}

#[test]
fn onboarding_marks_counts_from_incomplete_history() {
    let home = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let fixture = Fixture::with_home(home);
    let sessions = native::codex_home().unwrap().join("sessions");
    fs::create_dir_all(&sessions).unwrap();
    let metadata = json!({"type":"session_meta","payload":{"cwd":fixture.root,"id":"local"}});
    fs::write(sessions.join("rollout-local.jsonl"), metadata.to_string()).unwrap();
    let scan = || crate::onboarding::discovery::discover(None).unwrap();
    let complete = scan();
    assert_eq!(complete["projects"][0]["sessions"], 1);
    assert_eq!(complete["projects"][0]["sessionsPartial"], false);

    fs::write(sessions.join("rollout-unreadable.jsonl"), "broken data").unwrap();
    let incomplete = scan();
    assert_eq!(incomplete["incomplete"], true);
    assert_eq!(incomplete["projects"][0]["sessions"], 1);
    assert_eq!(incomplete["projects"][0]["sessionsPartial"], true);
}

#[test]
fn onboarding_refuses_a_folder_bound_to_a_different_project() {
    let f = Fixture::new();
    let service = "http://127.0.0.1:1";
    db::set(&f.db, "config", &json!({"apiUrl":service})).unwrap();
    let project = f.project["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", project, project, &f.project).unwrap();
    let saved = json!({
        "active":true,"owner":db::get(&f.db,"user").unwrap(),"service":service,
        "draft":{"step":"syncing","selected":[f.root]}
    });
    fs::write(
        db::root().unwrap().join("onboarding.json"),
        saved.to_string(),
    )
    .unwrap();

    let runtime = tokio::runtime::Runtime::new().unwrap();
    for destination in [Value::Null, json!(uuid::Uuid::new_v4().to_string())] {
        let failure = runtime
            .block_on(crate::onboarding::onboarding_command(
                "connect".into(),
                json!({
                    "path":f.root,"name":"Project","existingId":destination,
                    "sharing":{"session":true,"plan":false,"memory":false,"skill":false}
                }),
                None,
            ))
            .unwrap_err();
        assert!(
            failure.contains("Review the destination before syncing"),
            "{failure}"
        );
    }
    let stored = crate::governance::project(&f.db, project).unwrap();
    assert_eq!(stored["sharing"], f.project["sharing"]);
}

#[test]
fn oversized_transcript_only_marks_its_project_even_with_plan_only_sharing() {
    let f = Fixture::new();
    let other = f._home.path().join("unrelated");
    fs::create_dir(&other).unwrap();
    let other = other.canonicalize().unwrap();
    let dir = native::claude_home().unwrap().join("projects/fixture");
    fs::create_dir_all(&dir).unwrap();
    let transcript = dir.join("oversized.jsonl");
    fs::write(
        &transcript,
        native::encode(&[json!({
            "type":"user","cwd":f.root,"sessionId":uuid::Uuid::new_v4().to_string(),
            "message":"x".repeat(70_000)
        })]),
    )
    .unwrap();
    let size = crate::history::MAX_FILE + 1;
    fs::OpenOptions::new()
        .write(true)
        .open(&transcript)
        .unwrap()
        .set_len(size)
        .unwrap();
    let mut project = f.project.clone();
    project["sharing"] = json!({"memory":false,"skill":false,"session":false,"plan":true});
    indexer::scan(&f.db, &project).unwrap();
    let owner = project["id"].clone();
    project["id"] = json!(uuid::Uuid::new_v4().to_string());
    project["path"] = json!(other);
    indexer::scan(&f.db, &project).unwrap();
    let issues = db::rows(
        &f.db,
        "SELECT json_object('source',source) FROM errors WHERE error=?",
        &[&crate::history::SESSION_SIZE_ERROR],
    )
    .unwrap();
    assert_eq!(
        issues,
        vec![
            json!({"source":format!("{}:scan:{}", owner.as_str().unwrap(), transcript.display())})
        ]
    );
    assert_eq!(fs::metadata(transcript).unwrap().len(), size);
    assert!(f.outbox().is_empty());
}

#[test]
fn unattributed_oversized_transcript_surfaces_once_and_clears_after_repair() {
    let f = Fixture::new();
    let dir = native::claude_home().unwrap().join("projects/fixture");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("oversized.jsonl");
    fs::File::create(&path)
        .unwrap()
        .set_len(crate::history::MAX_FILE + 1)
        .unwrap();
    for _ in 0..2 {
        indexer::scan(&f.db, &f.project).unwrap();
    }
    let issue = format!(
        "{}{}",
        crate::history::UNATTRIBUTED_SESSION_PREFIX,
        path.display()
    );
    let issues = || {
        db::rows(
            &f.db,
            "SELECT json_quote(source) FROM errors WHERE error=?",
            &[&crate::history::UNATTRIBUTED_SESSION_ERROR],
        )
        .unwrap()
    };
    assert_eq!(issues(), vec![json!(issue)]);
    fs::write(&path, []).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert!(issues().is_empty());
}

#[test]
fn dismissed_missing_folder_does_not_block_an_existing_projects_first_scan() {
    let f = Fixture::new();
    let service = "http://127.0.0.1:1";
    db::set(&f.db, "config", &json!({"apiUrl":service})).unwrap();
    let absent = f._home.path().join("missing-folder");
    let draft = json!({"owner":db::get(&f.db,"user").unwrap(),"service":service,"active":false,
        "draft":{"completedAt":"done","reviewed":true,"selected":[absent],
                 "projects":[{"path":absent,"name":"missing","status":"error"}]}});
    fs::write(
        db::root().unwrap().join("onboarding.json"),
        draft.to_string(),
    )
    .unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    crate::test_support::install_memory_keychain();
    let error = runtime.block_on(sync::once()).unwrap_err();
    assert_eq!(error, "Sync authentication: Sign in required");
    assert_eq!(db::get(&f.db, "sync").unwrap()["reason"], "signedOut");
    assert!(db::get(
        &f.db,
        &format!("firstScan:{}", f.project["id"].as_str().unwrap())
    )
    .unwrap()
    .is_string());
    let saved = runtime
        .block_on(crate::onboarding::onboarding_command(
            "progress".into(),
            json!({}),
            None,
        ))
        .unwrap();
    assert_eq!(
        saved["projects"][0]["error"],
        "Project folder is unavailable"
    );
}

#[test]
fn dismissed_setup_stays_visible_until_the_reconnected_project_syncs() {
    let f = Fixture::new();
    let service = "http://127.0.0.1:1";
    db::set(&f.db, "config", &json!({"apiUrl":service})).unwrap();
    let id = f.project["id"].as_str().unwrap();
    let draft = json!({"owner":db::get(&f.db,"user").unwrap(),"service":service,"active":false,
        "draft":{"step":"retrying","completedAt":"done","reviewed":true,"selected":[f.root],
                 "projects":[{"path":f.root,"name":"test","projectId":id,"status":"scanning"}]}});
    fs::write(
        db::root().unwrap().join("onboarding.json"),
        draft.to_string(),
    )
    .unwrap();

    crate::onboarding::reconcile_workspace_sync(&f.db, None).unwrap();
    let setup =
        |db: &rusqlite::Connection| crate::onboarding::snapshot(db).unwrap()["setup"].clone();
    assert_eq!(setup(&f.db)["step"], "syncing");
    assert_eq!(setup(&f.db)["projects"][0]["status"], "syncing");

    db::set(&f.db, &format!("firstScan:{id}"), &json!(db::now())).unwrap();
    let resource = format!("{id}:scan:skills/broken");
    sync::record_result(&f.db, &resource, Err("Package contains symlink".into())).unwrap();
    crate::onboarding::reconcile_workspace_sync(&f.db, None).unwrap();
    assert_eq!(setup(&f.db)["step"], "sync-error");
    assert_eq!(setup(&f.db)["projects"][0]["issues"][0]["item"], resource);

    sync::record_result(&f.db, &resource, Ok(())).unwrap();
    crate::onboarding::reconcile_workspace_sync(&f.db, None).unwrap();
    assert!(setup(&f.db).is_null());
}

#[test]
fn completed_setup_keeps_a_disconnected_folder_visible_despite_an_old_scan() {
    let f = Fixture::new();
    let service = "http://127.0.0.1:1";
    db::set(&f.db, "config", &json!({"apiUrl":service})).unwrap();
    let id = f.project["id"].as_str().unwrap();
    db::set(&f.db, &format!("firstScan:{id}"), &json!(db::now())).unwrap();
    let mut disconnected = f.project.clone();
    disconnected["path"] = Value::Null;
    db::upsert(&f.db, "projects", id, id, &disconnected).unwrap();
    let draft = json!({"owner":db::get(&f.db,"user").unwrap(),"service":service,"active":false,
        "draft":{"step":"offline","completedAt":"done","reviewed":true,"selected":[f.root],
                 "projects":[{"path":f.root,"name":"test","projectId":id,"status":"syncing"}]}});
    fs::write(
        db::root().unwrap().join("onboarding.json"),
        draft.to_string(),
    )
    .unwrap();

    crate::onboarding::reconcile_workspace_sync(&f.db, None).unwrap();
    let setup = crate::onboarding::snapshot(&f.db).unwrap()["setup"].clone();
    assert_eq!(setup["step"], "sync-error");
    assert!(setup["projects"][0]["projectId"].is_null());
    assert!(setup["projects"][0]["error"]
        .as_str()
        .unwrap()
        .contains("Review the destination"));
}

#[test]
fn onboarding_checks_current_reads_and_does_not_treat_local_writes_as_saved() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let f = Fixture::new();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let service = format!("http://{}", listener.local_addr().unwrap());
    let server = runtime.spawn(async move {
        let response = r#"{"version":1,"auth":{"password":true}}"#;
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            let mut line = String::new();
            socket.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim_end(), "GET /v2/instance HTTP/1.1");
            loop {
                line.clear();
                if socket.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                    break;
                }
            }
            socket.get_mut().write_all(
                format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).as_bytes(),
            ).await.unwrap();
        }
    });
    let user = db::get(&f.db, "user").unwrap();
    db::set(&f.db, "config", &json!({"apiUrl":service})).unwrap();
    let context = json!({"user":user,"service":service});
    let call = |action: &str, input: Value| {
        runtime.block_on(crate::onboarding::onboarding_command(
            action.into(),
            input,
            Some(context.clone()),
        ))
    };
    call(
        "checkpoint",
        json!({"step":"syncing","at":"agents","reviewed":true,"selected":[f.root],
            "projects":[{"path":f.root,"name":"test","status":"syncing"}]}),
    )
    .unwrap();
    crate::onboarding::agent_called("create_memory", true);
    std::thread::sleep(std::time::Duration::from_millis(5));

    call("begin-agent-setup", json!({"kind":"read"})).unwrap();
    let before = call("agents", json!({"kind":"read"})).unwrap();
    assert_eq!(
        before["activity"],
        json!({"call":false,"read":false,"write":false})
    );
    assert_eq!(before["hosted"]["offered"], json!([]));
    assert!(before["hosted"]["address"].is_null());

    crate::onboarding::agent_called("get_profile", false);
    assert_eq!(
        call("agents", json!({"kind":"read"})).unwrap()["activity"],
        json!({"call":true,"read":false,"write":false})
    );
    crate::onboarding::agent_called("list_projects", false);
    assert_eq!(
        call("agents", json!({"kind":"read"})).unwrap()["activity"],
        json!({"call":true,"read":true,"write":false})
    );
    crate::onboarding::agent_called("create_memory", true);
    assert_eq!(
        call("agents", json!({"kind":"read"})).unwrap()["activity"],
        json!({"call":false,"read":true,"write":false})
    );

    server.abort();

    let none = json!({});
    assert!(crate::plugin_mcp::writes("create_memory", &none));
    assert!(crate::plugin_mcp::writes("share_selected", &none));
    assert!(!crate::plugin_mcp::writes("list_projects", &none));
    assert!(!crate::plugin_mcp::writes("search_resources", &none));
}

#[test]
fn sharing_changed_after_sync_started_reaches_connected_projects_and_keeps_the_job_state() {
    let f = Fixture::new();
    let service = "http://127.0.0.1:1";
    let user = db::get(&f.db, "user").unwrap();
    db::set(&f.db, "config", &json!({"apiUrl":service})).unwrap();
    let context = json!({"user":user,"service":service});
    let id = f.project["id"].as_str().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let call = |action: &str, input: Value| {
        runtime.block_on(crate::onboarding::onboarding_command(
            action.into(),
            input,
            Some(context.clone()),
        ))
    };
    let on = |to: &str| json!({"on":true,"to":to});
    call(
        "checkpoint",
        json!({"step":"syncing","at":"agents","reviewed":true,"selected":[f.root],
            "share":{"session":on("team"),"skill":on("team"),"memory":on("team")},
            "projects":[{"path":f.root,"name":"test","projectId":id,"status":"syncing"}]}),
    )
    .unwrap();

    let moved = call("adjust", json!({"at":"prompt","step":"ready"})).unwrap();
    assert_eq!(moved["at"], "prompt");
    assert_eq!(moved["step"], "syncing");
    assert_eq!(moved["projects"][0]["status"], "syncing");
    assert!(call("adjust", json!({"at":"select"})).is_err());

    let changed = call(
        "adjust",
        json!({"share":{"session":{"on":false,"to":"team"},"skill":on("private"),"memory":on("team")}}),
    )
    .unwrap();
    assert_eq!(changed["at"], "prompt");
    let project = db::rows(&f.db, "SELECT value FROM projects WHERE id=?", &[&id])
        .unwrap()
        .remove(0);
    assert_eq!(project["sharing"]["session"], false);
    assert_eq!(project["sharing"]["skill"], false);
    assert_eq!(project["sharing"]["memory"], true);
    assert_eq!(
        db::get(&f.db, "privateKinds").unwrap()[id],
        json!(["skill"])
    );
}

#[test]
fn broken_skill_and_stale_binding_do_not_block_healthy_files_or_queue_deletions() {
    let f = Fixture::new();
    let broken = f.root.join(".agents/skills/broken");
    let healthy = f.root.join(".agents/skills/healthy");
    for path in [&broken, &healthy] {
        fs::create_dir_all(path).unwrap();
        fs::write(path.join("SKILL.md"), "# Instructions").unwrap();
    }
    std::os::unix::fs::symlink(f.root.join("private"), broken.join("link")).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    db::upsert(
        &f.db,
        "bindings",
        &id,
        f.project["id"].as_str().unwrap(),
        &json!({"base":{"resourceId":id,"kind":"skill","deleted":false}}),
    )
    .unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox().len(), 1);
    assert_eq!(f.outbox()[0]["resource"]["logicalPath"], "healthy");
    let errors = db::rows(
        &f.db,
        "SELECT json_object('error',error,'source',source) FROM errors",
        &[],
    )
    .unwrap();
    assert!(errors
        .iter()
        .any(|e| e["error"] == "Package contains symlink"
            && e["source"]
                .as_str()
                .is_some_and(|source| source.ends_with(":scan:skills/broken"))));
    assert!(errors.iter().any(|e| e["error"] == "Missing binding paths"));
    assert!(!f.outbox().iter().any(|r| r["resource"]["deleted"] == true));
    fs::remove_file(broken.join("link")).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox().len(), 2);
    assert!(
        !db::rows(&f.db, "SELECT json_object('error',error) FROM errors", &[])
            .unwrap()
            .iter()
            .any(|e| e["error"] == "Package contains symlink")
    );
}

#[test]
fn memory_index_skips_broken_bytes_and_recovers_after_repair() {
    let f = Fixture::new();
    fs::write(f.root.join("AGENTS.md"), "# Healthy knowledge").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let healthy = f.resources().remove(0);
    let id = uuid::Uuid::new_v4().to_string();
    let mut broken = healthy.clone();
    broken["resourceId"] = json!(id);
    broken["logicalPath"] = json!("instructions/broken.md");
    broken["files"] = json!([{"path":"content.md","hash":db::blob(&[0xff]).unwrap(),"size":1,"executable":false}]);
    db::upsert(
        &f.db,
        "resources",
        &id,
        f.project["id"].as_str().unwrap(),
        &broken,
    )
    .unwrap();
    indexer::memory_index(&f.db, &f.project).unwrap();
    let index = fs::read_to_string(f.root.join(".orka/memory/index.md")).unwrap();
    assert!(index.contains("Healthy knowledge"));
    assert_eq!(
        db::get(
            &f.db,
            &format!("contextSources:{}", f.project["id"].as_str().unwrap())
        )
        .unwrap(),
        json!([healthy["resourceId"]])
    );
    assert!(
        db::rows(&f.db, "SELECT json_object('error',error) FROM errors", &[])
            .unwrap()
            .iter()
            .any(|e| e["error"] == "Memory must be UTF-8")
    );
    broken["files"] = healthy["files"].clone();
    db::upsert(
        &f.db,
        "resources",
        &id,
        f.project["id"].as_str().unwrap(),
        &broken,
    )
    .unwrap();
    indexer::memory_index(&f.db, &f.project).unwrap();
    assert!(
        db::rows(&f.db, "SELECT json_object('error',error) FROM errors", &[])
            .unwrap()
            .is_empty()
    );
}

#[test]
fn failed_installation_recovery_preserves_journal_and_allows_other_skills() {
    let f = Fixture::new();
    let id = uuid::Uuid::new_v4().to_string();
    let key = format!("installation:{id}");
    let blocked = f.root.join("blocked");
    fs::write(&blocked, "Preserve this file").unwrap();
    let journal = json!({"project":f.project,"resourceId":id,"originals":[{"path":blocked,"files":null}],"desired":[]});
    db::set(&f.db, &key, &journal).unwrap();
    packages::recover_installations(&f.db).unwrap();
    assert_eq!(db::get(&f.db, &key).unwrap(), journal);
    assert_eq!(fs::read_to_string(&blocked).unwrap(), "Preserve this file");
    let resource = json!({"resourceId":id,"kind":"skill"});
    assert!(sync::materialize(&f.db, &f.project, &resource)
        .unwrap_err()
        .contains("recovery pending"));
    fs::write(f.root.join("AGENTS.md"), "# Independent memory").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox().len(), 1);
    assert!(
        !db::rows(&f.db, "SELECT json_object('error',error) FROM errors", &[])
            .unwrap()
            .is_empty()
    );
}

#[test]
fn uninstalled_tombstones_settle_without_missing_binding_errors() {
    let f = Fixture::new();
    for kind in ["skill", "session", "memory"] {
        let id = uuid::Uuid::new_v4().to_string();
        let resource = json!({"resourceId":id,"projectId":f.project["id"],"kind":kind,"source":"codex","logicalPath":"gone","deleted":true,"revision":7,"files":[]});
        sync::materialize(&f.db, &f.project, &resource).unwrap();
        let b = indexer::binding(&f.db, &id).unwrap();
        assert_eq!(b["base"], resource);
        assert_eq!(b["paths"], json!([]));
        sync::materialize(&f.db, &f.project, &resource).unwrap();
        assert!(f.outbox().is_empty());
    }
}

#[test]
fn peer_archive_does_not_promote_a_delete_to_a_new_owned_copy() {
    let f = Fixture::new();
    let id = uuid::Uuid::new_v4().to_string();
    let native_id = uuid::Uuid::new_v4().to_string();
    let path = native::codex_home()
        .unwrap()
        .join("sessions")
        .join(format!("rollout-fixture-{native_id}.jsonl"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::create_dir_all(native::claude_home().unwrap().join("projects")).unwrap();
    let archive = native::codex_home().unwrap().join("archived_sessions");
    fs::create_dir_all(&archive).unwrap();
    let archived = archive.join(path.file_name().unwrap());
    let bytes = native::encode(&[
        json!({"type":"session_meta","payload":{"id":native_id,"cwd":f.root,"cli_version":"0.159.2","history_mode":"legacy"}}),
    ]);
    fs::write(&archived, bytes).unwrap();
    let base = json!({"resourceId":id,"projectId":f.project["id"],"owner":uuid::Uuid::new_v4().to_string(),"kind":"session","source":"codex","logicalPath":format!("codex/{native_id}"),"revision":1,"deleted":false,"title":"Peer session","files":[{"path":"session.jsonl","hash":"old","size":1}]});
    db::upsert(
        &f.db,
        "bindings",
        &id,
        f.project["id"].as_str().unwrap(),
        &json!({"nativeId":native_id,"paths":[path],"base":base,"lastSeenHash":"original"}),
    )
    .unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let b = indexer::binding(&f.db, &id).unwrap();
    assert_ne!(b["needsCopy"], true);
    assert_eq!(b["lastSeenHash"], "original");
    assert!(f.outbox().is_empty());
    let b = crate::repair::binding(&f.db, &base, b).unwrap();
    assert_eq!(b["paths"], json!([archived]));
}

#[test]
fn deleted_skill_capture_coalesces_each_mirror_independently() {
    let f = Fixture::new();
    let first = f.root.join(".agents/skills/release");
    let second = f.root.join(".claude/skills/release");
    let first_file = first.join("SKILL.md");
    let second_file = second.join("SKILL.md");
    fs::create_dir_all(&first).unwrap();
    fs::write(&first_file, "baseline").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    f.accept(&f.resources()[0]);
    assert_eq!(fs::read_to_string(&second_file).unwrap(), "baseline");

    let mut deleted = f.project.clone();
    deleted["deletedAt"] = json!("2026-11-18T00:00:00Z");
    deleted["archivedAt"] = deleted["deletedAt"].clone();
    deleted["purgeAfter"] = json!("2026-12-18T00:00:00Z");
    db::upsert(
        &f.db,
        "projects",
        deleted["id"].as_str().unwrap(),
        "",
        &deleted,
    )
    .unwrap();
    deleted["captureOnly"] = json!(true);
    fs::write(&first_file, "Codex variant").unwrap();
    fs::write(&second_file, "Claude variant").unwrap();
    indexer::scan(&f.db, &deleted).unwrap();

    let pending = || -> Vec<(String, Value)> {
        f.outbox()
            .iter()
            .map(|request| {
                let hash = request["resource"]["files"][0]["hash"].as_str().unwrap();
                (
                    String::from_utf8(db::blob_read(hash).unwrap()).unwrap(),
                    request["id"].clone(),
                )
            })
            .collect()
    };
    let before = pending();
    assert_eq!(before.len(), 2);
    assert!(before.iter().any(|(text, _)| text == "Codex variant"));
    let claude = before
        .iter()
        .find(|(text, _)| text == "Claude variant")
        .unwrap();

    fs::write(&first_file, "Updated Codex variant").unwrap();
    indexer::scan(&f.db, &deleted).unwrap();
    let after = pending();
    assert_eq!(after.len(), 2);
    assert!(after.contains(claude));
    assert!(after
        .iter()
        .any(|(text, id)| text == "Updated Codex variant"
            && !before.iter().any(|(_, old)| id == old)));

    fs::write(&second_file, "Updated Codex variant").unwrap();
    indexer::scan(&f.db, &deleted).unwrap();
    let aligned = pending();
    assert_eq!(aligned.len(), 1);
    assert_eq!(aligned[0].0, "Updated Codex variant");

    fs::write(&first_file, "Codex only").unwrap();
    fs::write(&second_file, "Claude only").unwrap();
    indexer::scan(&f.db, &deleted).unwrap();
    assert_eq!(pending().len(), 2);
    for file in [&first_file, &second_file] {
        fs::write(file, "Agreed new variant").unwrap();
    }
    indexer::scan(&f.db, &deleted).unwrap();
    let agreed = pending();
    assert_eq!(agreed.len(), 1);
    assert_eq!(agreed[0].0, "Agreed new variant");

    for (changed, other) in [(&first_file, &second_file), (&second_file, &first_file)] {
        let edit = format!("Edited at {}", changed.display());
        fs::write(changed, &edit).unwrap();
        indexer::scan(&f.db, &deleted).unwrap();
        let rows = pending();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, edit);
        fs::write(other, edit).unwrap();
        indexer::scan(&f.db, &deleted).unwrap();
        assert_eq!(pending().len(), 1);
    }
}

#[test]
fn uninstalled_skill_keeps_its_frozen_request_through_restore() {
    let f = Fixture::new();
    let first = f.root.join(".agents/skills/release");
    let second = f.root.join(".claude/skills/release");
    fs::create_dir_all(&first).unwrap();
    fs::write(first.join("SKILL.md"), "Submitted version").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let submitted = f.outbox();
    assert_eq!(submitted.len(), 1);

    let mut deleted = f.project.clone();
    deleted["deletedAt"] = json!("2026-11-18T00:00:00Z");
    deleted["archivedAt"] = deleted["deletedAt"].clone();
    deleted["purgeAfter"] = json!("2026-12-18T00:00:00Z");
    db::upsert(
        &f.db,
        "projects",
        deleted["id"].as_str().unwrap(),
        "",
        &deleted,
    )
    .unwrap();
    deleted["captureOnly"] = json!(true);
    fs::create_dir_all(&second).unwrap();
    fs::write(second.join("SKILL.md"), "Divergent variant").unwrap();
    indexer::scan(&f.db, &deleted).unwrap();
    assert_eq!(f.outbox(), submitted);

    let id = f.project["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", id, "", &f.project).unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox(), submitted);
}

#[test]
fn invites_go_out_in_one_action_and_fall_back_to_one_at_a_time_on_an_older_service() {
    let f = Fixture::new();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let service = format!("http://{}", listener.local_addr().unwrap());
    let user = db::get(&f.db, "user").unwrap();
    db::set(&f.db, "config", &json!({"apiUrl":service})).unwrap();
    crate::test_support::install_memory_keychain();
    crate::auth::test_session(
        &json!({"user":{"id":user},"access_token":"fixture","refresh_token":"fixture"}),
    )
    .unwrap();
    let context = json!({"user":user,"service":service});
    let call = |action: &str, input: Value| {
        runtime.block_on(crate::onboarding::onboarding_command(
            action.into(),
            input,
            Some(context.clone()),
        ))
    };
    call(
        "checkpoint",
        json!({"step":"syncing","at":"invite","reviewed":true,"selected":[f.root],
            "projects":[{"path":f.root,"name":"test","status":"syncing"}]}),
    )
    .unwrap();
    let current = json!({"email":true,"batch":1,"maxEmails":2,"maxProjects":20});
    let instance = |invites: &Value| {
        (
            "GET /v2/instance",
            Value::Null,
            200,
            json!({"version":1,"auth":{},"invites":invites}),
        )
    };
    let server = runtime.spawn(crate::test_http::serve(
        listener,
        vec![
            instance(&current),
            (
                "GET /v2/invites/sent?projectIds=web,api",
                Value::Null,
                200,
                json!({"invites":[
                    {"email":"kai@acme.com","status":"sent","projectIds":["web"]},
                    {"email":"noor@acme.com","status":"failed","projectIds":["web","api"]},
                ]}),
            ),
            instance(&current),
            (
                "POST /v2/invites/batch",
                json!({"projectIds":["web","api"],"emails":["Maya@acme.com","sam@acme"]}),
                422,
                json!({"error":"refused","code":"invite_recipients_refused","recipients":[
                    {"email":"sam@acme","reason":"invalid"},
                    {"email":"maya@acme.com","reason":"already_member","projectIds":["api"]},
                ]}),
            ),
            instance(&current),
            (
                "POST /v2/invites/batch",
                json!({"projectIds":["web"],"emails":["Maya@acme.com","sam@acme.com"]}),
                200,
                json!({"invites":[
                    {"email":"maya@acme.com","status":"sent"},
                    {"email":"sam@acme.com","status":"failed"},
                ]}),
            ),
            (
                "POST /v2/invites/batch",
                json!({"projectIds":["web"],"emails":["lee@acme.com"]}),
                200,
                json!({"invites":[{"email":"lee@acme.com","status":"sent"}]}),
            ),
            instance(&current),
            (
                "POST /v2/invites/link",
                json!({"projectIds":["web","api"]}),
                200,
                json!({"token":"fixture","projectIds":["web","api"]}),
            ),
            instance(&json!({"email":true})),
            instance(&json!({"email":true})),
            (
                "POST /v2/invites",
                json!({"projectId":"web","email":"maya@acme.com"}),
                200,
                json!({"sent":true,"email":"maya@acme.com"}),
            ),
            (
                "POST /v2/invites",
                json!({"projectId":"api","email":"maya@acme.com"}),
                200,
                json!({"sent":true,"email":"maya@acme.com"}),
            ),
            instance(&json!({"email":false})),
        ],
    ));

    assert_eq!(
        call("invites", json!({"projectIds":["web","api"]})).unwrap(),
        json!({"email":true,"batch":true,"invited":[{"email":"kai@acme.com","projectIds":["web"]}]})
    );
    assert_eq!(
        call(
            "invite-send",
            json!({"projectIds":["web","api"],"emails":["Maya@acme.com","sam@acme"]})
        )
        .unwrap(),
        json!({"sent":[],"failed":[],"problems":[
            {"email":"sam@acme","reason":"invalid"},
            {"email":"Maya@acme.com","reason":"invited"},
        ]})
    );
    assert_eq!(
        call(
            "invite-send",
            json!({"projectIds":["web"],"emails":["Maya@acme.com","sam@acme.com","lee@acme.com"]})
        )
        .unwrap(),
        json!({"sent":["Maya@acme.com","lee@acme.com"],"problems":[],"failed":["sam@acme.com"]})
    );
    assert_eq!(
        call("invite-link", json!({"projectIds":["web","api"]})).unwrap(),
        json!({"url":format!("{service}/join/fixture")})
    );
    assert_eq!(
        call("invites", json!({"projectIds":["web","api"]})).unwrap(),
        json!({"email":true,"batch":false,"invited":[]})
    );
    assert_eq!(
        call(
            "invite-send",
            json!({"projectIds":["web","api"],"emails":["Maya@acme.com"]})
        )
        .unwrap(),
        json!({"sent":["Maya@acme.com"],"problems":[],"failed":[]})
    );
    assert!(call("invite-link", json!({"projectIds":["web","api"]})).is_err());
    runtime.block_on(server).unwrap();
}

#[tokio::test]
async fn sign_in_uses_advertised_self_hosted_password_and_stores_the_session() {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let fixture = Fixture::new();
    crate::test_support::install_memory_keychain();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let user = uuid::Uuid::new_v4().to_string();
    let account = user.clone();
    let service = tokio::spawn(async move {
        for (expected, response) in [
            (
                "GET /v2/instance HTTP/1.1",
                json!({"version":1,"auth":{"password":true,"github":false,"emailCode":false}}),
            ),
            (
                "POST /auth/token?grant_type=password HTTP/1.1",
                json!({"user":{"id":account},"access_token":"fixture-access","refresh_token":"fixture-refresh"}),
            ),
        ] {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            let mut line = String::new();
            socket.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim_end(), expected);
            let mut length = 0;
            loop {
                line.clear();
                if socket.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
            }
            if length > 0 {
                let mut body = vec![0; length];
                socket.read_exact(&mut body).await.unwrap();
                assert_eq!(
                    serde_json::from_slice::<Value>(&body).unwrap(),
                    json!({"email":"maya@example.test","password":"fixture-password"})
                );
            }
            let body = response.to_string();
            socket
                .get_mut()
                .write_all(
                    format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes(),
                )
                .await
                .unwrap();
        }
    });
    db::set(
        &fixture.db,
        "config",
        &json!({"apiUrl":origin,"mode":"cloud"}),
    )
    .unwrap();
    assert!(
        crate::auth::sign_in("maya@example.test".into(), "fixture-password".into())
            .await
            .unwrap_err()
            .contains("password-only self-hosted")
    );
    db::set(
        &fixture.db,
        "config",
        &json!({"apiUrl":origin,"mode":"self-hosted"}),
    )
    .unwrap();
    assert_eq!(
        crate::auth::sign_in(" maya@example.test ".into(), "fixture-password".into())
            .await
            .unwrap(),
        json!({"signedIn":true})
    );
    service.await.unwrap();
    assert_eq!(
        crate::auth::session().unwrap()["access_token"],
        "fixture-access"
    );
    assert_eq!(db::get(&db::open().unwrap(), "user").unwrap(), user);
}
