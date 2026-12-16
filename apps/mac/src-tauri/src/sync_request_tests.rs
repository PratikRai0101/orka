use super::*;
use crate::sync_queue::{Priority, SyncQueue, WORKSPACE};

fn queue(f: &Fixture) -> Vec<Value> {
    db::rows(
        &f.db,
        "SELECT json_object('project',project,'priority',priority,'reason',reason) FROM sync_queue ORDER BY project",
        &[],
    )
    .unwrap()
}

fn assert_user(job: &Value, project: &str, reason: &str) {
    assert_eq!(job["project"], json!(project));
    assert_eq!(job["priority"], json!(2), "{job}");
    assert_eq!(job["reason"], json!(reason), "{job}");
}

#[test]
fn daemon_status_distinguishes_another_probe_from_the_worker() {
    let _fixture = Fixture::new();
    let other_probe = db::daemon_lock().unwrap();
    fs2::FileExt::lock_shared(&other_probe).unwrap();
    assert!(!db::daemon_running().unwrap());
    drop(other_probe);

    let worker = db::daemon_lock().unwrap();
    fs2::FileExt::lock_exclusive(&worker).unwrap();
    assert!(db::daemon_running().unwrap());
    drop(worker);
    assert!(!db::daemon_running().unwrap());
}

#[test]
fn sync_now_queues_the_workspace_and_every_project_at_user_priority() {
    let f = Fixture::new();
    crate::commands::sync_now().unwrap();
    let jobs = queue(&f);
    let projects: Vec<_> = jobs.iter().map(|job| job["project"].as_str()).collect();
    assert_eq!(projects, [Some(WORKSPACE), f.project["id"].as_str()]);
    for job in &jobs {
        assert_user(job, job["project"].as_str().unwrap(), "sync now");
    }
    assert!(db::get(&f.db, "syncRequest").unwrap().is_null());
}

#[test]
fn retrying_a_scan_only_queues_the_affected_project() {
    let f = Fixture::new();
    let worker = db::daemon_lock().unwrap();
    fs2::FileExt::lock_exclusive(&worker).unwrap();
    let project = f.project["id"].as_str().unwrap();
    let mut other = f.project.clone();
    other["id"] = json!("other");
    db::upsert(&f.db, "projects", "other", "", &other).unwrap();
    SyncQueue::request(&f.db, "other", Priority::User, "project").unwrap();
    SyncQueue::cancel(&f.db, "other").unwrap();

    crate::commands::rescan_project(project.into()).unwrap();
    let jobs = queue(&f);
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    assert_user(&jobs[0], project, "retry");
    assert!(crate::commands::rescan_project("missing".into()).is_err());
}

#[test]
fn a_stopped_registered_worker_leaves_one_scoped_retry_and_tells_the_user_how_to_resume() {
    let f = Fixture::new();
    let project = f.project["id"].as_str().unwrap();
    db::set(&f.db, "background", &json!(true)).unwrap();
    assert!(!db::daemon_running().unwrap());
    let error = crate::commands::rescan_project(project.into()).unwrap_err();
    let recovery_hint = if cfg!(target_os = "macos") {
        "Allow Thencee in macOS Login Items"
    } else {
        "Turn off background sync in Settings"
    };
    assert!(error.contains(recovery_hint), "{error}");
    let jobs = queue(&f);
    assert_eq!(jobs.len(), 1);
    assert_user(&jobs[0], project, "retry");

    db::set(&f.db, "backgroundHandoff", &json!(true)).unwrap();
    let error = crate::commands::rescan_project(project.into()).unwrap_err();
    assert!(error.contains("when the sync service starts"), "{error}");
    assert_eq!(db::get(&f.db, "backgroundHandoff").unwrap(), true);

    db::set(&f.db, "backgroundHandoff", &json!(false)).unwrap();
    db::set(&f.db, "background", &json!(false)).unwrap();
    crate::commands::rescan_project(project.into()).unwrap();
    assert_eq!(queue(&f), jobs);
    assert_eq!(db::get(&f.db, "background").unwrap(), false);
}

#[test]
fn a_service_change_queues_only_the_workspace_at_user_priority() {
    let f = Fixture::new();
    db::set(&f.db, "user", &Value::Null).unwrap();
    tauri::async_runtime::block_on(crate::commands::configure(
        json!({"apiUrl":"https://service.example","syncMinutes":15}),
    ))
    .unwrap();
    let jobs = queue(&f);
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    assert_user(&jobs[0], WORKSPACE, "service");
}

#[test]
fn connecting_a_project_folder_queues_that_project_at_user_priority() {
    let f = Fixture::new();
    let id = f.project["id"].as_str().unwrap().to_string();
    crate::commands::connect_project(id.clone(), f.root.to_string_lossy().into()).unwrap();
    let jobs = queue(&f);
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    assert_user(&jobs[0], &id, "project");
}

#[test]
fn a_session_action_queues_that_project_at_user_priority() {
    let f = Fixture::new();
    let mut project = f.project.clone();
    project["role"] = json!("owner");
    db::upsert(
        &f.db,
        "projects",
        f.project["id"].as_str().unwrap(),
        "",
        &project,
    )
    .unwrap();
    let resource = json!({"resourceId":uuid::Uuid::new_v4().to_string(),"kind":"session","source":"claude","projectId":f.project["id"],"revision":1,"files":[],"deleted":false,"access":{"mode":"publish"}});
    let id = resource["resourceId"].as_str().unwrap().to_string();
    db::upsert(
        &f.db,
        "resources",
        &id,
        f.project["id"].as_str().unwrap(),
        &resource,
    )
    .unwrap();
    crate::commands::session_action(id, "delete".into(), None, None).unwrap();
    let jobs = queue(&f);
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    assert_user(&jobs[0], f.project["id"].as_str().unwrap(), "session");
}

#[test]
fn a_teammates_changed_session_queues_its_project_at_local_priority() {
    let f = Fixture::new();
    let native_id = uuid::Uuid::new_v4().to_string();
    let resource = uuid::Uuid::new_v4().to_string();
    let directory = native::claude_home().unwrap().join("projects/test");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("{native_id}.jsonl"));
    let records = [
        json!({"type":"user","cwd":f.root,"sessionId":native_id,"version":"2.1.286","message":{"role":"user","content":"Teammate turn"}}),
    ];
    fs::write(&path, native::encode(&records)).unwrap();
    let binding = json!({"nativeId":native_id,"paths":[path],"lastSeenHash":"stale","base":{"resourceId":resource,"owner":uuid::Uuid::new_v4().to_string(),"projectId":f.project["id"]}});
    db::upsert(
        &f.db,
        "bindings",
        &resource,
        f.project["id"].as_str().unwrap(),
        &binding,
    )
    .unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let jobs = queue(&f);
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    assert_eq!(jobs[0]["project"], f.project["id"]);
    assert_eq!(jobs[0]["priority"], 1, "{jobs:?}");
    assert_eq!(jobs[0]["reason"], "indexer");
    assert!(db::get(&f.db, "syncRequest").unwrap().is_null());
}
