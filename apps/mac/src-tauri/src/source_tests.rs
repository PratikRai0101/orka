use super::*;
use crate::sources;
use uuid::Uuid;

fn multi_source(f: &Fixture) -> Value {
    let backend = f.root.parent().unwrap().join("backend");
    fs::create_dir(&backend).unwrap();
    let mut project = f.project.clone();
    project.as_object_mut().unwrap().remove("path");
    project["sources"] = json!([
        {"id":uuid::Uuid::new_v4().to_string(),"name":"desktop","path":f.root,"folderIdentity":indexer::folder_identity(&f.root).unwrap()},
        {"id":uuid::Uuid::new_v4().to_string(),"name":"backend","path":backend,"folderIdentity":indexer::folder_identity(&backend).unwrap()}
    ]);
    project
}

#[test]
fn folder_identity_preserves_directory_moves_and_rejects_replacements() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("项目 checkout");
    fs::create_dir(&root).unwrap();
    let identity = indexer::folder_identity(&root).unwrap();
    #[cfg(target_os = "macos")]
    assert!(identity.starts_with("volume:"));
    let moved = home.path().join("moved");
    fs::rename(&root, &moved).unwrap();
    assert!(indexer::folder_identity_matches(&moved, &identity).unwrap());
    let linked = home.path().join("linked");
    std::os::unix::fs::symlink(&moved, &linked).unwrap();
    assert!(indexer::folder_identity_matches(&linked, &identity).unwrap());
    fs::create_dir(&root).unwrap();
    assert!(!indexer::folder_identity_matches(&root, &identity).unwrap());
    assert!(sources::validate(&json!({"path":root,"folderIdentity":identity})).is_err());
    fs::remove_dir(&root).unwrap();
    assert!(sources::validate(&json!({"path":root,"folderIdentity":identity})).is_err());
}

#[test]
fn moving_a_verified_source_preserves_its_queue_and_prefers_identity_over_folder_name() {
    use crate::onboarding::discovery::key_for_remote;

    let f = Fixture::new();
    let origin = "https://github.com/example/repository.git";
    let other = "https://github.com/example/other.git";
    let renamed = f.root.parent().unwrap().join("other");
    for root in [&f.root, &renamed] {
        fs::create_dir_all(root).unwrap();
        for args in [vec!["init", "-q"], vec!["remote", "add", "origin", origin]] {
            assert!(std::process::Command::new("/usr/bin/git")
                .current_dir(root)
                .args(args)
                .status()
                .unwrap()
                .success());
        }
    }
    let mut project = f.project.clone();
    project["path"] = Value::Null;
    let source = Uuid::new_v4().to_string();
    project["sources"] = json!([
        {"id":source,"name":"repository","path":f.root,"remoteKey":key_for_remote(origin).unwrap(),
         "folderIdentity":indexer::folder_identity(&f.root).unwrap()},
        {"id":Uuid::new_v4().to_string(),"name":"other","remoteKey":key_for_remote(other).unwrap()}
    ]);
    let project_id = project["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", project_id, project_id, &project).unwrap();
    let queued = json!({
        "id":Uuid::new_v4().to_string(),"projectId":project_id,
        "resource":{"resourceId":Uuid::new_v4().to_string(),"sourceId":source}
    });
    f.db.execute(
        "INSERT INTO outbox VALUES(?,?,?,?,NULL)",
        rusqlite::params![
            queued["id"].as_str(),
            project_id,
            "/v2/sync/push",
            queued.to_string()
        ],
    )
    .unwrap();
    let old_claude = f.root.join(".claude/settings.local.json");
    let user = json!({"permissions":{"allow":["Bash(ls)"]}});
    fs::create_dir_all(old_claude.parent().unwrap()).unwrap();
    fs::write(&old_claude, user.to_string()).unwrap();
    native::Hooks::install(&f.root).unwrap();
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(sources::connect_project_sources(
            project_id.into(),
            vec![renamed.to_string_lossy().into()],
            None,
        ))
        .unwrap();
    let repaired = crate::governance::project(&f.db, project_id).unwrap();
    assert_eq!(
        repaired["sources"][0]["path"],
        fs::canonicalize(&renamed).unwrap().to_str().unwrap()
    );
    let after: Value = serde_json::from_slice(&fs::read(&old_claude).unwrap()).unwrap();
    assert_eq!(after, user);
    assert_eq!(
        fs::read_to_string(f.root.join(".codex/hooks.json")).unwrap(),
        "{}"
    );
    for file in [".claude/settings.local.json", ".codex/hooks.json"] {
        assert!(fs::read_to_string(renamed.join(file))
            .unwrap()
            .contains("--orka-hook"));
    }
    assert_eq!(repaired["sources"][0]["id"], source);
    assert!(repaired["sources"][1]["path"].is_null());
    assert_eq!(f.outbox(), vec![queued]);
}

#[test]
fn provider_verified_checkout_stops_sync_when_its_verified_remote_changes() {
    use crate::onboarding::discovery::{github_checkout_identity, key_for_remote, remote_keys};
    use crate::repositories::recovery;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let config = root.join(".git/config");
    fs::create_dir(root.join(".git")).unwrap();
    fs::write(
        &config,
        "[remote \"origin\"]\n  url = https://github.com/example/old.git\n",
    )
    .unwrap();
    let mut source = json!({
        "path":root,"folderIdentity":indexer::folder_identity(root).unwrap(),
        "remoteKey":key_for_remote("https://github.com/example/repo.git").unwrap(),
        "repository":{"id":"42","cloneUrl":"https://github.com/example/repo.git","revision":1},
        "repositoryRevision":1
    });
    let mut reply = json!({
        "checkoutRemote":"example/old","bindingRevision":1,
        "repository":{"id":"84","cloneUrl":"https://github.com/example/repo.git"}
    });
    let keys = remote_keys(root).unwrap();
    let git = github_checkout_identity(root).unwrap();
    assert!(recovery::apply_verified(&mut source, &reply, &keys, root, &git).is_err());
    reply["repository"]["id"] = json!("42");
    reply["remoteKey"] = json!("");
    recovery::apply_verified(&mut source, &reply, &keys, root, &git).unwrap();
    assert!(source["remoteKey"].is_null());
    assert_eq!(sources::source_folder_state(&source), "connected");
    let original = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        "[remote \"origin\"]\n  url = https://github.com/example/unrelated.git\n",
    )
    .unwrap();
    assert_eq!(sources::source_folder_state(&source), "repository-conflict");
    fs::rename(root.join(".git"), root.join(".git-original")).unwrap();
    fs::create_dir(root.join(".git")).unwrap();
    fs::write(&config, original).unwrap();
    assert_eq!(sources::source_folder_state(&source), "repository-conflict");
}

#[test]
fn catalog_upgrades_verified_legacy_identities_without_trusting_changed_devices() {
    use std::os::unix::fs::MetadataExt;
    let f = Fixture::new();
    let mut project = multi_source(&f);
    for (index, source) in project["sources"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        let meta = fs::metadata(source["path"].as_str().unwrap()).unwrap();
        source["folderIdentity"] = json!(format!("{}:{}", meta.dev() + index as u64, meta.ino()));
    }
    let views = sources::views(&project);
    sources::validate(&views[0]).unwrap();
    assert!(sources::validate(&views[1]).is_err());
    let id = project["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", id, id, &project).unwrap();
    let mut remote = project.clone();
    for source in remote["sources"].as_array_mut().unwrap() {
        source.as_object_mut().unwrap().remove("path");
        source.as_object_mut().unwrap().remove("folderIdentity");
    }
    crate::projects::merge_catalog(&f.db, &json!([remote])).unwrap();
    let saved = db::rows(&f.db, "SELECT value FROM projects WHERE id=?", &[&id])
        .unwrap()
        .remove(0);
    assert_eq!(
        saved["sources"][0]["folderIdentity"],
        indexer::folder_identity(&f.root).unwrap()
    );
    assert_eq!(saved["sources"][1], project["sources"][1]);
    let views = sources::views(&saved);
    sources::validate(&views[0]).unwrap();
    assert!(sources::validate(&views[1]).is_err());
}

#[test]
fn global_skill_publication_adopts_the_selected_repository_in_a_multi_source_project() {
    let f = Fixture::new();
    let mut project = multi_source(&f);
    project["governed"] = json!(true);
    let project_id = project["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", project_id, "", &project).unwrap();
    let global = f._home.path().join(".codex/skills/example");
    fs::create_dir_all(&global).unwrap();
    fs::write(
        global.join("SKILL.md"),
        "---\nname: example\ndescription: Example\n---\n# Example\n",
    )
    .unwrap();
    for source in sources::views(&project) {
        let scan = crate::global_skills::scan(&f.db, &source).unwrap();
        let id = &scan.skills[0].id;
        crate::global_skills::add(&f.db, &source, id).unwrap();
        let value = f
            .outbox()
            .into_iter()
            .find(|item| item["resource"]["sourceId"] == source["sourceId"])
            .unwrap();
        let queued = json!({"project":project_id,"id":value["id"],"value":value});
        let mut resource = queued["value"]["resource"].clone();
        resource["projectId"] = json!(project_id);
        resource["updatedBy"] = db::get(&f.db, "user").unwrap();
        resource["revision"] = json!(1);
        crate::global_skills::complete_share(
            &f.db,
            &queued,
            &json!({"event":{"resource":resource,"conflicts":[]}}),
        )
        .unwrap();
        let binding = indexer::binding(&f.db, resource["resourceId"].as_str().unwrap()).unwrap();
        assert_eq!(binding["installationState"], "current");
        assert_eq!(binding["reviewedRevision"], 1);
        assert!(binding["paths"]
            .as_array()
            .unwrap()
            .iter()
            .all(|path| PathBuf::from(path.as_str().unwrap())
                .starts_with(source["path"].as_str().unwrap())));
        assert_eq!(binding["base"]["sourceId"], source["sourceId"]);
    }
}

#[test]
fn scans_and_materializes_identical_paths_in_independent_sources() {
    let f = Fixture::new();
    let project = multi_source(&f);
    let views = sources::views(&project);
    for source in &views {
        fs::write(
            PathBuf::from(source["path"].as_str().unwrap()).join("AGENTS.md"),
            source["sourceId"].as_str().unwrap(),
        )
        .unwrap();
    }
    indexer::scan(&f.db, &project).unwrap();
    let resources = f.resources();
    assert_eq!(resources.len(), 2);
    assert_ne!(resources[0]["resourceId"], resources[1]["resourceId"]);
    assert_ne!(resources[0]["sourceId"], resources[1]["sourceId"]);
    assert!(f
        .outbox()
        .iter()
        .all(|queued| queued["resource"]["sourceId"].is_string()));
    f.db.execute("DELETE FROM outbox", []).unwrap();
    for mut resource in resources {
        let source = sources::for_resource(&project, &resource).unwrap();
        let root = PathBuf::from(source["path"].as_str().unwrap());
        let text = format!("Remote {}\n", resource["sourceId"].as_str().unwrap());
        resource["files"] = json!([{"path":"content.md","hash":db::blob(text.as_bytes()).unwrap(),"size":text.len(),"executable":false}]);
        resource["revision"] = json!(1);
        f.db.execute(
            "DELETE FROM bindings WHERE id=?",
            [resource["resourceId"].as_str().unwrap()],
        )
        .unwrap();
        fs::remove_file(root.join("AGENTS.md")).unwrap();
        sync::materialize(&f.db, &project, &resource).unwrap();
        assert_eq!(fs::read_to_string(root.join("AGENTS.md")).unwrap(), text);
    }
}

#[test]
fn an_unavailable_source_does_not_block_another_or_receive_writes() {
    let f = Fixture::new();
    let mut project = multi_source(&f);
    fs::write(f.root.join("AGENTS.md"), "Desktop instructions\n").unwrap();
    project["sources"][1]["folderIdentity"] = json!("unavailable");
    indexer::scan(&f.db, &project).unwrap();
    assert_eq!(f.resources().len(), 1);
    assert_eq!(f.resources()[0]["sourceId"], project["sources"][0]["id"]);
    let mut wrong = f.resources()[0].clone();
    wrong["sourceId"] = project["sources"][1]["id"].clone();
    assert!(sync::materialize(&f.db, &project, &wrong).is_err());
    assert!(sources::select(&project, None).is_err());
}

#[test]
fn parent_scan_finds_git_directories_and_worktree_files_without_recursing_or_following_links() {
    let f = Fixture::new();
    let parent = f.root.parent().unwrap();
    fs::create_dir(f.root.join(".git")).unwrap();
    let backend = parent.join("backend");
    fs::create_dir(&backend).unwrap();
    fs::write(backend.join(".git"), "gitdir: ../worktree-data\n").unwrap();
    let nested = parent.join("unrelated/nested");
    fs::create_dir_all(nested.join(".git")).unwrap();
    std::os::unix::fs::symlink(&backend, parent.join("linked-backend")).unwrap();
    let found = sources::scan_project_folders(parent.to_string_lossy().into()).unwrap();
    assert_eq!(found.len(), 2);
    assert!(found
        .iter()
        .all(|item| item["name"] == "backend" || item["name"] == "project"));
}

#[test]
fn source_catalog_refresh_preserves_each_macs_bindings_by_id() {
    let f = Fixture::new();
    let project = multi_source(&f);
    let id = project["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", id, id, &project).unwrap();
    let mut remote = project.clone();
    for source in remote["sources"].as_array_mut().unwrap() {
        source.as_object_mut().unwrap().remove("path");
        source.as_object_mut().unwrap().remove("folderIdentity");
    }
    crate::projects::merge_catalog(&f.db, &json!([remote])).unwrap();
    let saved = db::rows(&f.db, "SELECT value FROM projects WHERE id=?", &[&id])
        .unwrap()
        .remove(0);
    assert_eq!(saved["sources"], project["sources"]);
}

#[test]
fn source_merge_keeps_the_original_resource_and_local_checkout() {
    let f = Fixture::new();
    let project = multi_source(&f);
    let id = project["id"].as_str().unwrap();
    let legacy = project["sources"][0]["id"].as_str().unwrap();
    let surviving = project["sources"][1]["id"].as_str().unwrap();
    let resource_id = uuid::Uuid::new_v4().to_string();
    let resource = json!({"resourceId":resource_id,"sourceId":legacy,"revision":7});
    let binding = json!({"base":resource,"paths":[f.root.join("AGENTS.md")]});
    db::upsert(&f.db, "projects", id, id, &project).unwrap();
    db::upsert(&f.db, "resources", &resource_id, id, &resource).unwrap();
    db::upsert(&f.db, "bindings", &resource_id, id, &binding).unwrap();

    let mut catalog = project.clone();
    catalog["sources"][0]["mergedIntoSourceId"] = json!(surviving);
    crate::projects::merge_catalog(&f.db, &json!([catalog])).unwrap();
    // A catalog read dispatched before the merge may arrive late.
    crate::projects::merge_catalog(&f.db, &json!([project])).unwrap();
    let saved = crate::governance::project(&f.db, id).unwrap();
    let views = sources::views(&saved);
    assert_eq!(views.len(), 1);
    assert_eq!(views[0]["sourceId"], surviving);
    assert_eq!(saved["sources"][0]["mergedIntoSourceId"], surviving);
    assert!(sources::select(&saved, Some(legacy)).is_err());
    let original = sources::for_resource(&saved, &resource).unwrap();
    assert_eq!(original["sourceId"], legacy);
    assert_eq!(original["path"], json!(f.root));
    assert_eq!(sources::registered(&saved, Some(legacy)).unwrap(), original);
    assert_eq!(f.resources(), vec![resource]);
    assert_eq!(
        db::rows(
            &f.db,
            "SELECT value FROM bindings WHERE id=?",
            &[&resource_id]
        )
        .unwrap(),
        vec![binding],
    );
    let mut pending = saved;
    pending["sources"][0]["firstSyncWaiting"] = json!(true);
    let holds = sources::paused_upload_sources(&pending);
    assert!(holds.contains(&json!(legacy)));
    assert!(!holds.contains(&json!(surviving)));
    assert!(!holds.contains(&Value::Null));

    fs::write(f.root.join("AGENTS.md"), "Historical private instructions").unwrap();
    assert!(indexer::discover(&f.db, &pending, "memory")
        .unwrap()
        .is_empty());
    indexer::discover_library(&f.db, &pending, "memory").unwrap();
    let local = db::rows(&f.db, "SELECT value FROM local_resources", &[]).unwrap();
    assert_eq!(local.len(), 1);
    assert_eq!(local[0]["resource"]["sourceId"], legacy);
    assert!(f.outbox().is_empty());
}

#[test]
fn removed_sources_disconnect_without_deleting_files_or_shared_history() {
    let f = Fixture::new();
    let project = multi_source(&f);
    let project_id = project["id"].as_str().unwrap();
    let source_id = project["sources"][0]["id"].as_str().unwrap();
    fs::write(f.root.join("AGENTS.md"), "Keep local instructions\n").unwrap();
    let resource = json!({"resourceId":uuid::Uuid::new_v4().to_string(),"sourceId":source_id,"projectId":project_id,"kind":"memory","source":"shared","logicalPath":"instructions/AGENTS.md","title":"Instructions","revision":1,"deleted":false,"files":[]});
    let resource_id = resource["resourceId"].as_str().unwrap();
    db::upsert(&f.db, "projects", project_id, project_id, &project).unwrap();
    db::upsert(&f.db, "resources", resource_id, project_id, &resource).unwrap();
    db::upsert(
        &f.db,
        "bindings",
        resource_id,
        project_id,
        &json!({"base":resource,"paths":[f.root.join("AGENTS.md")]}),
    )
    .unwrap();
    let mut remote = project.clone();
    remote["sources"][0]["removedAt"] = json!("2026-11-13T00:00:00Z");
    crate::projects::merge_catalog(&f.db, &json!([remote])).unwrap();
    let saved = db::rows(
        &f.db,
        "SELECT value FROM projects WHERE id=?",
        &[&project_id],
    )
    .unwrap()
    .remove(0);
    assert!(saved["sources"][0]["path"].is_null());
    assert!(saved["sources"][0]["folderIdentity"].is_null());
    assert_eq!(saved["sources"][0]["name"], "desktop");
    assert_eq!(saved["sources"][1]["path"], project["sources"][1]["path"]);
    assert_eq!(sources::views(&saved).len(), 1);
    assert!(sources::select(&saved, Some(source_id)).is_err());
    assert!(sources::validate(&saved["sources"][0]).is_err());
    assert!(db::rows(
        &f.db,
        "SELECT value FROM bindings WHERE id=?",
        &[&resource_id]
    )
    .unwrap()
    .is_empty());
    assert_eq!(f.resources(), vec![resource]);
    assert_eq!(
        fs::read_to_string(f.root.join("AGENTS.md")).unwrap(),
        "Keep local instructions\n"
    );
    indexer::scan(&f.db, &saved).unwrap();
    assert!(f.outbox().is_empty());
    crate::projects::merge_catalog(&f.db, &json!([project])).unwrap();
    let stale_refresh = db::rows(
        &f.db,
        "SELECT value FROM projects WHERE id=?",
        &[&project_id],
    )
    .unwrap()
    .remove(0);
    assert!(stale_refresh["sources"][0]["removedAt"].is_string());
    assert!(stale_refresh["sources"][0]["path"].is_null());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let result = runtime.block_on(sources::connect_sources(
        project_id.into(),
        vec![f.root.to_string_lossy().into()],
        Some(source_id.into()),
        None,
        None,
        sources::FirstSync::AfterDelay,
    ));
    assert!(result.unwrap_err().contains("removed from the project"));
}

#[test]
fn connects_folders_with_git_protected_hooks_without_changing_them() {
    for multi_source in [true, false] {
        let f = Fixture::new();
        let mut project = f.project.clone();
        let id = project["id"].as_str().unwrap().to_owned();
        let path = f.root.to_str().unwrap().to_owned();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("/usr/bin/git")
                .current_dir(&f.root)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "--quiet"]);
        let codex = f.root.join(".codex/hooks.json");
        let claude = f.root.join(".claude/settings.local.json");
        let source_id = Uuid::new_v4().to_string();
        project["path"] = Value::Null;
        if multi_source {
            project["sources"] = json!([{"id":source_id,"name":"project","path":null}]);
            fs::create_dir_all(codex.parent().unwrap()).unwrap();
            fs::write(&codex, "{ invalid foreign config").unwrap();
            git(&["add", "-f", "--", ".codex/hooks.json"]);
        } else {
            fs::write(f.root.join(".gitignore"), "!.claude/settings.local.json\n").unwrap();
            fs::create_dir_all(claude.parent().unwrap()).unwrap();
            fs::write(&claude, "{ invalid foreign config").unwrap();
        }
        db::upsert(&f.db, "projects", &id, &id, &project).unwrap();

        if multi_source {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(sources::connect_project_sources(
                    id.clone(),
                    vec![path.clone()],
                    Some(source_id.clone()),
                ))
                .unwrap();
            assert_eq!(
                fs::read_to_string(&codex).unwrap(),
                "{ invalid foreign config"
            );
            assert!(!codex.with_extension("json.orka-backup").exists());
            assert!(claude.is_file());
        } else {
            crate::commands::connect_project(id.clone(), path.clone()).unwrap();
            assert_eq!(
                fs::read_to_string(&claude).unwrap(),
                "{ invalid foreign config"
            );
            assert!(!claude.with_extension("json.orka-backup").exists());
            assert!(codex.is_file());
        }
        let saved = crate::governance::project(&f.db, &id).unwrap();
        let source = sources::select(&saved, multi_source.then_some(source_id.as_str())).unwrap();
        assert_eq!(source["path"], path);
        assert_eq!(
            source["folderIdentity"],
            indexer::folder_identity(&f.root).unwrap()
        );
    }
}

#[test]
fn source_removal_keeps_queued_changes_until_they_are_synced() {
    let f = Fixture::new();
    let mut project = multi_source(&f);
    project["role"] = json!("owner");
    let id = project["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", id, id, &project).unwrap();
    fs::write(f.root.join("AGENTS.md"), "Queued local instructions\n").unwrap();
    indexer::scan(&f.db, &project).unwrap();
    let before = f.outbox();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let result = runtime.block_on(crate::projects::project_command(
        "remove-source".into(),
        json!({"projectId":id,"sourceId":project["sources"][0]["id"]}),
    ));
    assert!(result.unwrap_err().contains("Sync queued changes"));
    assert_eq!(f.outbox(), before);
    assert_eq!(
        fs::read_to_string(f.root.join("AGENTS.md")).unwrap(),
        "Queued local instructions\n"
    );
}

#[test]
fn remote_source_removal_preserves_unsent_snapshots_and_releases_only_its_queue() {
    let f = Fixture::new();
    let project = multi_source(&f);
    let id = project["id"].as_str().unwrap();
    let removed = project["sources"][0]["id"].as_str().unwrap();
    let other = project["sources"][1]["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", id, id, &project).unwrap();
    let text = "Frozen unsent session snapshot\n";
    let hash = db::blob(text.as_bytes()).unwrap();
    let session = json!({"resourceId":Uuid::new_v4().to_string(),"sourceId":removed,"projectId":id,"kind":"session","source":"codex","logicalPath":"codex/frozen","title":"Unsent session","files":[{"path":"session.jsonl","hash":hash,"size":text.len(),"executable":false}],"revision":1,"deleted":false});
    let selected = json!({"resourceId":Uuid::new_v4().to_string(),"sourceId":removed,"projectId":id,"kind":"memory","source":"shared","logicalPath":"knowledge/frozen.md","title":"Selected memory","files":[{"path":"content.md","hash":hash,"size":text.len(),"executable":false}],"deleted":false});
    let path = f.root.join("unsent-session.jsonl");
    fs::write(&path, text).unwrap();
    db::upsert(
        &f.db,
        "resources",
        session["resourceId"].as_str().unwrap(),
        id,
        &session,
    )
    .unwrap();
    db::upsert(
        &f.db,
        "bindings",
        session["resourceId"].as_str().unwrap(),
        id,
        &json!({"base":session,"paths":[path]}),
    )
    .unwrap();
    let push = json!({"id":Uuid::new_v4().to_string(),"projectId":id,"resource":session});
    let share = json!({"id":Uuid::new_v4().to_string(),"projectId":id,"resource":selected});
    let copy = json!({"id":Uuid::new_v4().to_string(),"projectId":id,"resourceId":session["resourceId"],"expectedRevision":1});
    let active = json!({"id":Uuid::new_v4().to_string(),"projectId":id,"resource":{"resourceId":Uuid::new_v4().to_string(),"sourceId":other,"kind":"session","files":[]}});
    for (endpoint, value) in [
        ("/v2/sync/push", &push),
        (crate::selective_sharing::QUEUE_PATH, &share),
        ("/v2/sessions/copy", &copy),
        ("/v2/sync/push", &active),
    ] {
        f.db.execute(
            "INSERT INTO outbox VALUES(?,?,?,?,NULL)",
            rusqlite::params![value["id"].as_str(), id, endpoint, value.to_string()],
        )
        .unwrap();
    }
    for queued in [&push, &copy, &active] {
        db::set(
            &f.db,
            &format!("sessionOutboxRedaction:{}", queued["id"].as_str().unwrap()),
            &json!({"drop":true}),
        )
        .unwrap();
    }
    f.db.execute(
        "UPDATE outbox SET error='409: Source folder was removed' WHERE id=?",
        [push["id"].as_str().unwrap()],
    )
    .unwrap();
    db::set(
        &f.db,
        &format!("selected-share:{}", share["id"].as_str().unwrap()),
        &json!({"status":"queued","paths":[path]}),
    )
    .unwrap();
    let pending = json!({"header":{"manifest":{"projectId":id,"sourceId":removed}},"mutation":{"version":{"ciphertext":"retained-encrypted-ENV"}}});
    let active_pending = json!({"header":{"manifest":{"projectId":id,"sourceId":other}},"mutation":{"version":{"ciphertext":"other-encrypted-ENV"}}});
    db::set(&f.db, "env:test:pending:removed", &pending).unwrap();
    db::set(&f.db, "env:test:pending:other", &active_pending).unwrap();
    let mut remote = project.clone();
    remote["sources"][0]["removedAt"] = json!("2026-11-13T00:00:00Z");
    crate::projects::merge_catalog(&f.db, &json!([remote.clone()])).unwrap();
    assert_eq!(f.outbox(), vec![active.clone()]);
    for queued in [&push, &copy] {
        assert!(db::get(
            &f.db,
            &format!("sessionOutboxRedaction:{}", queued["id"].as_str().unwrap())
        )
        .unwrap()
        .is_null());
    }
    assert_eq!(
        db::get(
            &f.db,
            &format!("sessionOutboxRedaction:{}", active["id"].as_str().unwrap())
        )
        .unwrap(),
        json!({"drop":true})
    );
    let drafts = db::rows(&f.db, "SELECT value FROM drafts", &[]).unwrap();
    assert_eq!(drafts.len(), 3);
    for queued in [&push, &share, &copy] {
        let draft = drafts
            .iter()
            .find(|draft| draft["sourceRemoval"]["queued"]["value"]["id"] == queued["id"])
            .unwrap();
        assert_eq!(draft["sourceRemoval"]["queued"]["value"], *queued);
        assert_eq!(draft["status"], "local");
        let bytes = db::blob_read(draft["resource"]["files"][0]["hash"].as_str().unwrap()).unwrap();
        assert_eq!(bytes, text.as_bytes());
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let preview = runtime
            .block_on(crate::governance::governance_command(
                "draft".into(),
                json!({"projectId":id,"id":draft["id"]}),
            ))
            .unwrap();
        assert_eq!(preview["draft"]["resource"], draft["resource"]);
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
    assert_eq!(
        db::get(
            &f.db,
            &format!("selected-share:{}", share["id"].as_str().unwrap())
        )
        .unwrap()["status"],
        "conflict"
    );
    let preserved = db::get(&f.db, "env:test:pending:removed").unwrap();
    assert_eq!(preserved["mutation"], pending["mutation"]);
    assert_eq!(preserved["header"], pending["header"]);
    assert_eq!(preserved["sourceRemoval"]["sourceId"], removed);
    assert_eq!(
        db::get(&f.db, "env:test:pending:other").unwrap(),
        active_pending
    );
    crate::projects::merge_catalog(&f.db, &json!([remote])).unwrap();
    assert_eq!(
        db::rows(&f.db, "SELECT value FROM drafts", &[])
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn pending_env_publications_block_local_source_removal_without_discarding_ciphertext() {
    let f = Fixture::new();
    let mut project = multi_source(&f);
    project["role"] = json!("owner");
    let id = project["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", id, id, &project).unwrap();
    let pending = json!({"header":{"manifest":{"projectId":id,"sourceId":project["sources"][0]["id"]}},"mutation":{"version":{"ciphertext":"encrypted-pending-value"}}});
    db::set(&f.db, "env:test:pending:value", &pending).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let error = runtime
        .block_on(crate::projects::project_command(
            "remove-source".into(),
            json!({"projectId":id,"sourceId":project["sources"][0]["id"]}),
        ))
        .unwrap_err();
    assert!(error.contains("The encrypted data remains on this device."));
    assert_eq!(db::get(&f.db, "env:test:pending:value").unwrap(), pending);
}

#[test]
fn imported_resource_ids_are_reused_within_their_source() {
    let f = Fixture::new();
    let project = multi_source(&f);
    let id = uuid::Uuid::new_v4().to_string();
    let text = "Approved remote instructions\n";
    let resource = json!({"resourceId":id,"sourceId":project["sources"][0]["id"],"projectId":project["id"],"kind":"memory","source":"shared","logicalPath":"instructions/AGENTS.md","title":"Instructions","files":[{"path":"content.md","hash":db::blob(text.as_bytes()).unwrap(),"size":text.len(),"executable":false}],"revision":1,"owner":db::get(&f.db,"user").unwrap(),"deleted":false});
    db::upsert(
        &f.db,
        "resources",
        &id,
        project["id"].as_str().unwrap(),
        &resource,
    )
    .unwrap();
    sync::materialize(&f.db, &project, &resource).unwrap();
    indexer::scan(&f.db, &project).unwrap();
    assert_eq!(f.resources().len(), 1);
    assert_eq!(f.resources()[0]["resourceId"], id);
    assert!(f.outbox().is_empty());
}

#[test]
fn permission_reset_never_reads_or_removes_files_in_a_replaced_checkout() {
    let f = Fixture::new();
    let mut project = multi_source(&f);
    project["governed"] = json!(true);
    project["sources"][0]["mergedIntoSourceId"] = project["sources"][1]["id"].clone();
    project["sources"][0]["folderIdentity"] = json!("replaced");
    let id = uuid::Uuid::new_v4().to_string();
    let path = f.root.join(".agents/skills/keep/SKILL.md");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "Unrelated checkout content\n").unwrap();
    let resource = json!({"resourceId":id,"sourceId":project["sources"][0]["id"],"projectId":project["id"],"kind":"skill","source":"shared","logicalPath":"keep","files":[],"revision":1,"deleted":false});
    let project_id = project["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", project_id, project_id, &project).unwrap();
    db::upsert(&f.db, "resources", &id, project_id, &resource).unwrap();
    db::upsert(
        &f.db,
        "bindings",
        &id,
        project_id,
        &json!({"base":resource,"managed":true,"paths":[path.parent().unwrap()]}),
    )
    .unwrap();
    crate::governance::reset(&f.db, project_id, &json!([])).unwrap();
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "Unrelated checkout content\n"
    );
    assert!(f.resources().is_empty());
    assert!(db::rows(&f.db, "SELECT value FROM drafts", &[])
        .unwrap()
        .is_empty());
}

#[test]
fn only_a_folders_own_or_unattributed_uploads_block_disconnecting_it() {
    let f = Fixture::new();
    let project = multi_source(&f);
    let id = project["id"].as_str().unwrap();
    let desktop = project["sources"][0]["id"].as_str().unwrap();
    let backend = project["sources"][1]["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", id, id, &project).unwrap();
    let queue = |value: Value| {
        f.db.execute(
            "INSERT INTO outbox VALUES(?,?,?,?,NULL)",
            rusqlite::params![
                Uuid::new_v4().to_string(),
                id,
                "/v2/sync/push",
                value.to_string()
            ],
        )
        .unwrap();
    };
    assert_eq!(sources::queued_for_source(&f.db, id, desktop).unwrap(), 0);
    queue(json!({"resource":{"sourceId":backend}}));
    assert_eq!(sources::queued_for_source(&f.db, id, desktop).unwrap(), 0);
    assert_eq!(sources::queued_for_source(&f.db, id, backend).unwrap(), 1);
    let resource = Uuid::new_v4().to_string();
    f.db.execute(
        "INSERT INTO resources VALUES(?,?,?)",
        rusqlite::params![resource, id, json!({"sourceId":desktop}).to_string()],
    )
    .unwrap();
    queue(json!({"resourceId":resource}));
    assert_eq!(sources::queued_for_source(&f.db, id, desktop).unwrap(), 1);
    queue(json!({"kind":"memory"}));
    assert_eq!(sources::queued_for_source(&f.db, id, desktop).unwrap(), 2);
    assert_eq!(sources::queued_for_source(&f.db, id, backend).unwrap(), 2);
}

#[test]
fn a_newly_connected_folder_waits_before_sync_scans_or_writes_into_it() {
    use crate::sync_queue::{Priority, SyncQueue};
    let f = Fixture::new();
    let project = multi_source(&f);
    let id = project["id"].as_str().unwrap();
    let desktop = project["sources"][0]["id"].as_str().unwrap();
    let backend = project["sources"][1]["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", id, id, &project).unwrap();
    let index = |source: usize| {
        let root = Path::new(project["sources"][source]["path"].as_str().unwrap());
        let index = root.join(".orka/memory/index.md");
        fs::create_dir_all(index.parent().unwrap()).unwrap();
        fs::write(&index, "Previous memory index").unwrap();
        index
    };
    let waiting_index = index(0);
    let ready_index = index(1);
    let now = chrono::Utc::now().timestamp_millis();
    let at = now + sources::NEW_FOLDER_DELAY_MS;
    db::set(
        &f.db,
        &format!("source-sync-after:{id}:{desktop}"),
        &json!(at),
    )
    .unwrap();

    let (view, earliest) = sources::without_waiting(&f.db, &project).unwrap();
    assert_eq!(earliest, Some(at));
    assert!(view["sources"][0]["path"].is_null());
    assert_eq!(view["sources"][0]["firstSyncWaiting"], true);
    assert!(view["sources"][1]["firstSyncWaiting"].is_null());
    assert_eq!(view["sources"][1]["path"], project["sources"][1]["path"]);
    assert_eq!(
        sources::views(&view)
            .iter()
            .filter(|v| v["path"].is_string())
            .count(),
        1
    );
    assert_eq!(sources::sync_after(&f.db, id, backend).unwrap(), None);
    crate::governance::reset(&f.db, id, &json!([])).unwrap();
    assert!(waiting_index.exists());
    assert!(!ready_index.exists());

    SyncQueue::request_at(&f.db, id, Priority::User, "new folder", at).unwrap();
    let states = SyncQueue::states(&f.db, now).unwrap();
    assert_eq!(states[0]["state"], "scheduled");
    assert!(states[0]["notBefore"].is_string());

    sources::clear_sync_after(&f.db, id, desktop).unwrap();
    assert!(sources::paused_upload_sources(&view).contains(&json!(desktop)));
    let (view, earliest) = sources::without_waiting(&f.db, &project).unwrap();
    assert_eq!(earliest, None);
    assert_eq!(view["sources"][0]["path"], project["sources"][0]["path"]);
    crate::governance::reset(&f.db, id, &json!([])).unwrap();
    assert!(!waiting_index.exists());

    db::set(
        &f.db,
        &format!("source-sync-after:{id}:{desktop}"),
        &json!(now - 1),
    )
    .unwrap();
    assert_eq!(sources::without_waiting(&f.db, &project).unwrap().1, None);
}

#[test]
fn a_folder_reviewed_in_setup_syncs_now_and_others_wait() {
    use crate::sync_queue::SyncQueue;
    for first_sync in [sources::FirstSync::Now, sources::FirstSync::AfterDelay] {
        let f = Fixture::new();
        let mut project = f.project.clone();
        let id = project["id"].as_str().unwrap().to_owned();
        let source_id = Uuid::new_v4().to_string();
        let other_source = Uuid::new_v4().to_string();
        let other_folder = f.root.with_file_name("other");
        fs::create_dir(&other_folder).unwrap();
        project["path"] = Value::Null;
        project["sources"] = json!([
            {"id":source_id,"name":"project","path":null},
            {"id":other_source,"name":"other","path":other_folder}
        ]);
        db::upsert(&f.db, "projects", &id, &id, &project).unwrap();
        let prior_hold = SyncQueue::now() + 60_000;
        for source in [&source_id, &other_source] {
            db::set(
                &f.db,
                &format!("source-sync-after:{id}:{source}"),
                &json!(prior_hold),
            )
            .unwrap();
        }

        let connected = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(sources::connect_sources(
                id.clone(),
                vec![f.root.to_string_lossy().into()],
                Some(source_id.clone()),
                None,
                None,
                first_sync,
            ))
            .unwrap();
        assert!(connected);

        let waiting = sources::sync_after(&f.db, &id, &source_id).unwrap();
        assert_eq!(
            sources::sync_after(&f.db, &id, &other_source).unwrap(),
            Some(prior_hold)
        );
        let state = SyncQueue::states(&f.db, SyncQueue::now()).unwrap()[0]["state"].clone();
        if first_sync == sources::FirstSync::Now {
            assert_eq!(waiting, None);
            assert_eq!(state, "queued");
        } else {
            assert!(waiting.is_some_and(|at| at > prior_hold));
            assert_eq!(state, "scheduled");
        }
    }
}

#[tokio::test]
async fn a_rejected_setup_pin_leaves_linked_worktrees_untouched() {
    use super::worktree_tests::{git, init, worktree};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let f = Fixture::with_home(tempfile::tempdir_in(dirs::home_dir().unwrap()).unwrap());
    init(&f.root);
    git(
        &f.root,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/example/fixture.git",
        ],
    );
    let linked = f._home.path().join("linked");
    worktree(&f.root, &linked);

    let project_id = Uuid::new_v4().to_string();
    let source_id = Uuid::new_v4().to_string();
    let project = json!({"id":project_id,"name":"Test","role":"owner",
        "sources":[{"id":source_id,"name":"project"}]});
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    db::set(&f.db, "config", &json!({"apiUrl":origin})).unwrap();
    crate::test_support::install_memory_keychain();
    let user = db::get(&f.db, "user").unwrap();
    crate::auth::test_session(&json!({"user":{"id":user},"access_token":"fixture-token",
        "refresh_token":"fixture-refresh","expires_at":i64::MAX}))
    .unwrap();

    let server = tokio::spawn(async move {
        for (expected, status, body) in [
            (
                "GET /v2/projects/capabilities",
                "200 OK",
                json!({"sourceRemoteKey":1}),
            ),
            ("GET /v2/projects?", "200 OK", json!([project])),
            (
                "POST /v2/projects/action",
                "403 Forbidden",
                json!({"error":"pin rejected"}),
            ),
        ] {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut request = String::new();
            stream.read_line(&mut request).await.unwrap();
            assert!(request.starts_with(expected), "{request}");
            let mut length = 0;
            let mut header = String::new();
            while stream.read_line(&mut header).await.unwrap() > 2 {
                if let Some((name, value)) = header.split_once(':') {
                    if name.eq_ignore_ascii_case("content-length") {
                        length = value.trim().parse().unwrap();
                    }
                }
                header.clear();
            }
            let mut request_body = vec![0; length];
            stream.read_exact(&mut request_body).await.unwrap();
            if status == "403 Forbidden" {
                let action: Value = serde_json::from_slice(&request_body).unwrap();
                assert_eq!(action["action"], "set-source-remote");
                crate::worktree_integration::reconcile(
                    &db::open().unwrap(),
                    Path::new("/fixture/orka"),
                )
                .unwrap();
            }
            let body = body.to_string();
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });

    let error = tokio::time::timeout(
        std::time::Duration::from_secs(8),
        sources::connect_sources(
            project_id.clone(),
            vec![f.root.to_string_lossy().into()],
            Some(source_id),
            None,
            None,
            sources::FirstSync::Now,
        ),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert!(error.starts_with("403:"), "{error}");
    server.await.unwrap();
    let project = crate::governance::project(&db::open().unwrap(), &project_id).unwrap();
    assert!(project["sources"][0]["path"].is_null());
    for (_, path) in native::Hooks::FILES {
        assert!(
            !linked.join(path).exists(),
            "wrote {path} before pin verification"
        );
    }
}

#[test]
fn a_pinned_source_accepts_any_checkout_of_its_repository_and_nothing_else() {
    let temp = tempfile::tempdir().unwrap();
    let git = |dir: &std::path::Path, args: &[&str]| {
        let output = std::process::Command::new("/usr/bin/git")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.test",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    let main = temp.path().join("api");
    fs::create_dir(&main).unwrap();
    git(&main, &["init", "-q"]);
    git(
        &main,
        &["remote", "add", "origin", "git@github.com:team/api.git"],
    );
    git(&main, &["commit", "-q", "--allow-empty", "-m", "fixture"]);
    use crate::onboarding::discovery::remote_keys;
    let pin = remote_keys(&main).unwrap().remove(0);
    let worktree = temp.path().join("api-feature");
    git(
        &main,
        &["worktree", "add", "-q", worktree.to_str().unwrap()],
    );
    assert_eq!(remote_keys(&worktree).unwrap(), vec![pin.clone()]);
    let https = temp.path().join("https");
    fs::create_dir(&https).unwrap();
    git(&https, &["init", "-q"]);
    git(
        &https,
        &["remote", "add", "origin", "https://github.com/Team/API.git"],
    );
    assert_eq!(remote_keys(&https).unwrap(), vec![pin.clone()]);
    let other = temp.path().join("other");
    fs::create_dir(&other).unwrap();
    git(&other, &["init", "-q"]);
    git(
        &other,
        &["remote", "add", "origin", "git@github.com:someone/api.git"],
    );
    assert_ne!(remote_keys(&other).unwrap(), vec![pin.clone()]);
    let bare = temp.path().join("no-remote");
    fs::create_dir(&bare).unwrap();
    git(&bare, &["init", "-q"]);
    assert!(remote_keys(&bare).unwrap().is_empty());
    let plain = temp.path().join("plain");
    fs::create_dir(&plain).unwrap();
    assert!(remote_keys(&plain).unwrap().is_empty());

    let view = |root: &std::path::Path| json!({"path":root,"folderIdentity":indexer::folder_identity(root).unwrap(),"sourceRemoteKey":pin});
    assert!(sources::validate(&view(&main)).is_ok());
    assert!(sources::validate(&view(&worktree)).is_ok());
    assert!(sources::validate(&view(&other)).is_err());
    assert!(sources::validate(&view(&bare)).is_err());
    let mut verified = view(&bare);
    verified["verifiedRemoteKey"] = json!(pin);
    assert!(sources::validate(&verified).is_ok());
    let mut legacy = view(&other);
    legacy["sourceRemoteKey"] = Value::Null;
    legacy["remoteKey"] = json!(pin);
    assert!(sources::validate(&legacy).is_ok());
    assert_eq!(sources::folder_state(&view(&other)), "repository-conflict");
    let mut linked = view(&other);
    linked["repository"] = json!({"cloneUrl":"https://github.com/team/api.git"});
    assert!(sources::validate(&linked).is_err());
    git(
        &other,
        &["remote", "add", "upstream", "git@github.com:team/api.git"],
    );
    assert!(sources::validate(&linked).is_ok());
    let subfolder = other.join("packages/frontend");
    fs::create_dir_all(&subfolder).unwrap();
    assert!(sources::validate(&view(&subfolder)).is_ok());
    let mut renamed = view(&subfolder);
    renamed["repository"] = json!({"cloneUrl":"https://github.com/team/new-name.git", "previousCloneUrls":["https://github.com/team/api.git"]});
    assert!(sources::validate(&renamed).is_ok());
    renamed["sourceRemoteKey"] = json!(remote_keys(&other).unwrap()[0]);
    assert!(sources::validate(&renamed).is_err());
}

#[test]
fn pin_backfill_only_sends_writes_for_supported_unpinned_sources() {
    let mut f = Fixture::new();
    let git = f.root.join(".git");
    fs::create_dir_all(&git).unwrap();
    fs::write(
        git.join("config"),
        "[remote \"origin\"]\nurl = git@github.com:team/api.git\n",
    )
    .unwrap();
    let key = db::digest(b"orka-remote-v1:github.com/team/api");
    let id = f.project["id"].as_str().unwrap().to_owned();
    f.project["sources"] = json!([{"id":"source","path":f.root}]);
    db::upsert(&f.db, "projects", &id, &id, &f.project).unwrap();

    let supported = json!({"sourceRemoteKey":1});
    tauri::async_runtime::block_on(async {
        sources::backfill_remote_pins(&mut f.db, &json!({}), |_| async {
            panic!("unsupported service received a pin write")
        })
        .await
        .unwrap();

        let mut sent = Vec::new();
        sources::backfill_remote_pins(&mut f.db, &supported, |body| {
            sent.push(body);
            std::future::ready(Ok(json!({"sourceId":"source", "remoteKey":key})))
        })
        .await
        .unwrap();
        assert_eq!(
            sent,
            vec![
                json!({"action":"set-source-remote","projectId":id,"sourceId":"source","remoteKey":key})
            ]
        );

        sources::backfill_remote_pins(&mut f.db, &supported, |_| async {
            panic!("fully pinned project sent another pin write")
        })
        .await
        .unwrap();
    });
}

#[test]
fn connecting_a_folder_with_a_different_git_remote_warns_instead_of_blocking() {
    use super::worktree_tests::{git, init};

    let f = Fixture::with_home(tempfile::tempdir_in(dirs::home_dir().unwrap()).unwrap());
    let fork = f._home.path().join("app-fork");
    fs::create_dir_all(&fork).unwrap();
    init(&fork);
    git(
        &fork,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/member/fork.git",
        ],
    );
    let team_key = crate::onboarding::discovery::key_for_remote("https://github.com/team/app.git")
        .expect("team remote key");
    let project_id = Uuid::new_v4().to_string();
    let source_id = Uuid::new_v4().to_string();
    let project = json!({
        "id": project_id,
        "name": "Team",
        "role": "member",
        "sources": [{
            "id": source_id,
            "name": "app",
            "remoteKey": team_key,
            "repository": {
                "id": "repo-1",
                "fullName": "team/app",
                "cloneUrl": "https://github.com/team/app.git"
            },
            "repositoryRevision": 1
        }]
    });
    db::upsert(&f.db, "projects", &project_id, &project_id, &project).unwrap();

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let connected = runtime
        .block_on(sources::connect_sources_with_options(
            project_id.clone(),
            vec![fork.to_string_lossy().into()],
            None,
            None,
            None,
            sources::FirstSync::AfterDelay,
            sources::FolderOptions {
                allow_remote_mismatch: true,
                ..Default::default()
            },
        ))
        .expect("mismatched remote should connect with a warning");
    assert!(connected);

    let saved = crate::governance::project(&f.db, &project_id).unwrap();
    let source = &saved["sources"][0];
    assert_eq!(sources::source_folder_state(source), "connected");
    let mismatch = sources::source_remote_mismatch(source).expect("mismatch should be recorded");
    assert_eq!(mismatch["checkoutRemote"], "member/fork");

    // Catalog refresh preserves the acknowledged mismatch when the repository binding is unchanged.
    crate::projects::merge_catalog(&f.db, &json!([project])).unwrap();
    let refreshed = crate::governance::project(&f.db, &project_id).unwrap();
    let refreshed_source = &refreshed["sources"][0];
    assert_eq!(sources::source_folder_state(refreshed_source), "connected");
    assert!(sources::source_remote_mismatch(refreshed_source).is_some());

    // Swapping to an unacknowledged third remote still triggers a conflict.
    git(
        &fork,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/other/unrelated.git",
        ],
    );
    assert_eq!(
        sources::source_folder_state(refreshed_source),
        "repository-conflict"
    );
    assert!(sources::source_remote_mismatch(refreshed_source).is_none());

    // Fixing the remote to match the team repo clears the warning.
    git(
        &fork,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/team/app.git",
        ],
    );
    assert_eq!(sources::source_folder_state(refreshed_source), "connected");
    assert!(sources::source_remote_mismatch(refreshed_source).is_none());
}

// Connects the fixture folder the legacy way or as one source, then returns a disconnect action.
#[cfg(unix)]
fn connected_folder(f: &Fixture, multi: bool) -> (PathBuf, Box<dyn Fn()>) {
    let root = f.root.canonicalize().unwrap();
    let id = f.project["id"].as_str().unwrap().to_owned();
    let source = Uuid::new_v4().to_string();
    let mut project = f.project.clone();
    let identity = indexer::folder_identity(&root).unwrap();
    if multi {
        project.as_object_mut().unwrap().remove("path");
        project["sources"] =
            json!([{"id":source,"name":"project","path":root,"folderIdentity":identity}]);
    } else {
        project["path"] = json!(root);
        project["folderIdentity"] = json!(identity);
    }
    db::upsert(&f.db, "projects", &id, &id, &project).unwrap();
    let disconnect = move || {
        if multi {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(sources::disconnect_project_source(
                    id.clone(),
                    source.clone(),
                ))
                .unwrap();
        } else {
            crate::commands::disconnect_project(id.clone()).unwrap();
        }
    };
    (root, Box::new(disconnect))
}

#[test]
#[cfg(unix)]
fn disconnecting_a_folder_removes_only_orka_hooks() {
    for multi in [true, false] {
        let f = Fixture::new();
        let (root, disconnect) = connected_folder(&f, multi);
        super::worktree_tests::init(&root);
        let claude = root.join(".claude/settings.local.json");
        let codex = root.join(".codex/hooks.json");
        let mut user = json!({
            "permissions":{"allow":["Bash(ls)"]},
            "hooks":{
                "Stop":[{"hooks":[{"type":"command","command":"echo done","timeout":7}]}],
                "PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"echo check"}]}]
            }
        });
        fs::create_dir_all(claude.parent().unwrap()).unwrap();
        fs::write(&claude, user.to_string()).unwrap();
        native::Hooks::install(&root).unwrap();
        let original = user.to_string();
        let mut installed: Value = serde_json::from_slice(&fs::read(&claude).unwrap()).unwrap();
        let host = crate::host::get();
        let command = native::Hooks::current_command(&host.executable().unwrap(), "claude");
        let profile_arg = format!(" --profile '{}' ", host.profile());
        let unverified = [
            command.replacen(&profile_arg, " --profile 'other-profile' ", 1),
            command.replacen(&profile_arg, " ", 1),
            format!("'/previous/orka'{profile_arg}--orka-hook claude"),
        ];
        for unknown in unverified {
            assert_ne!(unknown, command);
            let hook = json!({"type":"command","command":unknown});
            installed["hooks"]["Stop"][0]["hooks"]
                .as_array_mut()
                .unwrap()
                .push(hook.clone());
            user["hooks"]["Stop"][0]["hooks"]
                .as_array_mut()
                .unwrap()
                .push(hook);
        }
        fs::write(&claude, installed.to_string()).unwrap();

        disconnect();

        let after: Value = serde_json::from_slice(&fs::read(&claude).unwrap()).unwrap();
        assert_eq!(after, user);
        assert_eq!(fs::read_to_string(&codex).unwrap(), "{}");
        // The original stays, and Git still ignores it.
        let backup = claude.with_extension("json.orka-backup");
        assert_eq!(fs::read_to_string(backup).unwrap(), original);
        super::worktree_tests::git(&root, &["add", "-A"]);
        assert!(super::worktree_tests::git(&root, &["status", "--porcelain"]).is_empty());
    }
}

#[test]
#[cfg(unix)]
fn disconnecting_a_folder_leaves_hook_files_it_cannot_safely_edit() {
    let host = crate::host::get();
    let command = native::Hooks::current_command(&host.executable().unwrap(), "claude");
    let owned =
        json!({"hooks":{"Stop":[{"hooks":[{"type":"command","command":command}]}]}}).to_string();
    let owned = owned.as_str();
    for case in [
        "missing",
        "malformed",
        "tracked",
        "symlinked",
        "symlinked file",
        "gone",
        "replacement checkout",
    ] {
        let f = Fixture::new();
        let (root, disconnect) = connected_folder(&f, true);
        let claude = root.join(".claude/settings.local.json");
        let outside = root.parent().unwrap().join("outside");
        let mut expected = None;
        match case {
            "malformed" => {
                fs::create_dir_all(claude.parent().unwrap()).unwrap();
                fs::write(&claude, "{ invalid").unwrap();
                expected = Some("{ invalid");
            }
            "tracked" => {
                super::worktree_tests::init(&root);
                fs::create_dir_all(claude.parent().unwrap()).unwrap();
                fs::write(&claude, owned).unwrap();
                super::worktree_tests::git(&root, &["add", "-f", ".claude"]);
                expected = Some(owned);
            }
            "symlinked" => {
                fs::create_dir(&outside).unwrap();
                fs::write(outside.join("settings.local.json"), owned).unwrap();
                std::os::unix::fs::symlink(&outside, root.join(".claude")).unwrap();
                expected = Some(owned);
            }
            "symlinked file" => {
                fs::create_dir_all(claude.parent().unwrap()).unwrap();
                fs::write(&outside, owned).unwrap();
                std::os::unix::fs::symlink(&outside, &claude).unwrap();
                expected = Some(owned);
            }
            "gone" => fs::remove_dir_all(&root).unwrap(),
            "replacement checkout" => {
                fs::rename(&root, root.with_file_name("original")).unwrap();
                fs::create_dir_all(claude.parent().unwrap()).unwrap();
                fs::write(&claude, owned).unwrap();
                expected = Some(owned);
            }
            _ => (),
        }

        disconnect();

        assert_eq!(
            fs::read_to_string(&claude).ok().as_deref(),
            expected,
            "{case}"
        );
        let saved = crate::governance::project(&f.db, f.project["id"].as_str().unwrap()).unwrap();
        assert!(saved["sources"][0]["path"].is_null(), "{case}");
    }
}

#[test]
#[cfg(unix)]
fn disconnecting_a_folder_keeps_hooks_another_connected_project_uses() {
    for multi in [true, false] {
        let f = Fixture::new();
        let (root, disconnect) = connected_folder(&f, multi);
        let other = Uuid::new_v4().to_string();
        let mut project = f.project.clone();
        project["id"] = json!(other);
        let path = if multi {
            let alias = root.with_file_name("checkout-alias");
            std::os::unix::fs::symlink(&root, &alias).unwrap();
            alias
        } else {
            root.clone()
        };
        project["path"] = json!(path);
        db::upsert(&f.db, "projects", &other, &other, &project).unwrap();
        native::Hooks::install(&root).unwrap();
        let before = fs::read(root.join(".claude/settings.local.json")).unwrap();

        disconnect();

        assert_eq!(
            fs::read(root.join(".claude/settings.local.json")).unwrap(),
            before
        );
        assert!(root.join(".codex/hooks.json").is_file());
    }
}

#[test]
#[cfg(unix)]
fn disconnect_checks_for_connections_in_other_account_caches() {
    for connected in [true, false] {
        let f = Fixture::new();
        let (root, disconnect) = connected_folder(&f, true);
        let account = Uuid::new_v4().to_string();
        let service = db::digest(b"https://other.example");
        let other_db = db::open_at(
            &db::root()
                .unwrap()
                .join("services")
                .join(service)
                .join(&account),
        )
        .unwrap();
        let path = connected.then_some(&root);
        let other_project = json!({"id":account,"sources":[{"path":path}]});
        db::upsert(&other_db, "projects", &account, &account, &other_project).unwrap();
        native::Hooks::install(&root).unwrap();
        let claude = root.join(".claude/settings.local.json");
        let before = fs::read(&claude).unwrap();

        disconnect();

        let expected = if connected { before.as_slice() } else { b"{}" };
        assert_eq!(fs::read(claude).unwrap(), expected);
        let saved = crate::governance::project(&f.db, f.project["id"].as_str().unwrap()).unwrap();
        assert!(saved["sources"][0]["path"].is_null());
    }
}

#[test]
#[cfg(unix)]
fn disconnecting_a_worktree_keeps_hooks_its_main_checkout_still_serves() {
    let f = Fixture::new();
    super::worktree_tests::init(&f.root);
    let tree = crate::worktrees::home().unwrap().join("sibling");
    super::worktree_tests::worktree(&f.root, &tree);
    let other = Uuid::new_v4().to_string();
    let mut project = f.project.clone();
    project["id"] = json!(other);
    project["path"] = json!(tree);
    db::upsert(&f.db, "projects", &other, &other, &project).unwrap();
    let claude = tree.join(".claude/settings.local.json");
    fs::create_dir_all(claude.parent().unwrap()).unwrap();
    fs::write(&claude, r#"{"permissions":{"allow":["Bash(ls)"]}}"#).unwrap();
    native::Hooks::install(&tree).unwrap();
    let before = fs::read(&claude).unwrap();

    crate::commands::disconnect_project(other).unwrap();

    assert_eq!(fs::read(&claude).unwrap(), before);
    // The main checkout now delivers to this worktree, which needs the Orka entries to adopt it.
    crate::worktree_integration::reconcile(&f.db, &crate::host::get().executable().unwrap())
        .unwrap();
    assert!(fs::read_to_string(&claude).unwrap().contains("--orka-hook"));
}

#[test]
#[cfg(unix)]
fn disconnecting_a_worktree_subfolder_removes_hooks_its_main_checkout_does_not_maintain() {
    let f = Fixture::new();
    super::worktree_tests::init(&f.root);
    let tree = crate::worktrees::home().unwrap().join("sibling");
    super::worktree_tests::worktree(&f.root, &tree);
    // The main checkout delivers to the worktree, but writes hooks only at its top folder.
    let folder = tree.join("nested");
    fs::create_dir(&folder).unwrap();
    let other = Uuid::new_v4().to_string();
    let mut project = f.project.clone();
    project["id"] = json!(other);
    project["path"] = json!(folder);
    db::upsert(&f.db, "projects", &other, &other, &project).unwrap();
    native::Hooks::install(&folder).unwrap();

    crate::commands::disconnect_project(other).unwrap();

    for (_, file) in native::Hooks::FILES {
        assert_eq!(fs::read_to_string(folder.join(file)).unwrap(), "{}");
    }
}

#[test]
#[cfg(unix)]
fn disconnecting_a_folder_reached_through_a_symlink_removes_its_hooks() {
    let f = Fixture::new();
    let (root, disconnect) = connected_folder(&f, false);
    native::Hooks::install(&root).unwrap();
    // The folder moved and left a symlink at the path Orka saved.
    let moved = root.with_file_name("moved");
    fs::rename(&root, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &root).unwrap();

    disconnect();

    for (_, file) in native::Hooks::FILES {
        assert_eq!(fs::read_to_string(moved.join(file)).unwrap(), "{}");
    }
}
