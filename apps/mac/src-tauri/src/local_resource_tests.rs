use super::*;
use crate::{commands, history, local_resources};

pub(super) fn prepare(f: &mut Fixture) {
    f.project["sharing"] =
        json!({"memory":false,"skill":false,"plan":false,"session":false,"env":false});
    db::upsert(
        &f.db,
        "projects",
        f.project["id"].as_str().unwrap(),
        "",
        &f.project,
    )
    .unwrap();
    sharing_tests::seed(f);
    for entry in fs::read_dir(native::codex_home().unwrap().join("sessions")).unwrap() {
        let path = entry.unwrap().path();
        let mut records = native::complete_records(&fs::read(&path).unwrap()).unwrap();
        for record in &mut records {
            if let Some(content) = record["payload"]["content"].as_array_mut() {
                for part in content {
                    part["type"] = json!("text");
                }
            }
        }
        fs::write(path, native::encode(&records)).unwrap();
    }
}

#[test]
fn private_cloud_discovers_owned_local_skill_with_companion_files() {
    let f = Fixture::new();
    let skill = f.root.join(".agents/skills/local-guide");
    fs::create_dir_all(&skill).unwrap();
    fs::write(skill.join("SKILL.md"), "See checklist.md.\n").unwrap();
    fs::write(skill.join("checklist.md"), "Run the checks.\n").unwrap();
    let discoveries = indexer::discover(&f.db, &f.project, "skill").unwrap();
    let id = discoveries[0]["resource"]["resourceId"].as_str().unwrap();
    let skill = local_resources::discovered_skill(&f.db, &f.project, id)
        .unwrap()
        .unwrap();
    assert_eq!(skill["owner"], db::get(&f.db, "user").unwrap());
    assert_eq!(skill["files"].as_array().unwrap().len(), 2);
    let mut disconnected = f.project.clone();
    disconnected["path"] = Value::Null;
    assert!(local_resources::discovered_skill(&f.db, &disconnected, id)
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn private_session_refresh_read_and_export_leave_transcripts_in_the_native_store() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let catalog = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    let resource = &catalog["resources"][0];
    let id = resource["resourceId"].as_str().unwrap();
    let stored = local_resources::resource(&f.db, id).unwrap();
    let original = PathBuf::from(stored["paths"][0].as_str().unwrap());
    let first = commands::session_messages(id.into(), None, Some(0), Some(1))
        .await
        .unwrap();
    assert_eq!(first["messages"][0]["text"], "Private conversation");
    let first_snapshot = &first["sessionSnapshot"];
    assert_eq!(
        first_snapshot["snapshotHash"],
        commands::session_snapshot_hash(&stored)
    );
    let cached_page = commands::session_messages(id.into(), None, Some(1), Some(1))
        .await
        .unwrap();
    assert_eq!(cached_page["sessionSnapshot"], *first_snapshot);
    let archive = native::codex_home().unwrap().join("archived_sessions");
    fs::create_dir_all(&archive).unwrap();
    let archived = archive.join(original.file_name().unwrap());
    let mut data = fs::read(&original).unwrap();
    data.extend(native::encode(&[json!({"type":"event_msg","payload":{"type":"user_message","message":"A later private turn"}})]));
    fs::write(&original, &data).unwrap();
    // The reader follows the live bytes even before the catalog is refreshed.
    let live = commands::session_messages(id.into(), None, Some(0), Some(200))
        .await
        .unwrap();
    assert_ne!(live["sessionSnapshot"], *first_snapshot);
    let previous = serde_json::from_value(first_snapshot.clone()).unwrap();
    assert_eq!(
        crate::handoffs::candidates_with(&f.db, id, Some(&previous), false).unwrap_err(),
        crate::handoffs::REVIEW_CHANGED
    );
    let shown = serde_json::from_value(live["sessionSnapshot"].clone()).unwrap();
    let candidate = crate::handoffs::candidates_with(&f.db, id, Some(&shown), false).unwrap();
    assert_eq!(
        candidate["sessionSnapshot"]["snapshotHash"],
        live["sessionSnapshot"]["snapshotHash"]
    );
    let refreshed = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    fs::rename(&original, &archived).unwrap();
    let updated = commands::session_messages(id.into(), None, Some(0), Some(200))
        .await
        .unwrap();
    assert_eq!(updated["sessionSnapshot"], live["sessionSnapshot"]);
    assert!(updated["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|turn| turn["text"] == "A later private turn"));
    let zip = f._home.path().join("private.zip");
    bundles::export(&f.db, id, &zip).unwrap();
    let mut zip = zip::ZipArchive::new(fs::File::open(zip).unwrap()).unwrap();
    let mut transcript = String::new();
    zip.by_name("transcript.md")
        .unwrap()
        .read_to_string(&mut transcript)
        .unwrap();
    assert!(transcript.contains("A later private turn"));
    assert_ne!(resource["files"], refreshed["resources"][0]["files"]);
    for row in [resource, &refreshed["resources"][0]] {
        for file in row["files"].as_array().unwrap() {
            assert!(!db::blob_path(file["hash"].as_str().unwrap())
                .unwrap()
                .exists());
        }
    }
    assert!(f.outbox().is_empty());
    assert!(f.resources().is_empty());
    assert_eq!(fs::read(&archived).unwrap(), data);
}

#[tokio::test]
async fn local_session_titles_follow_codex_thread_names_without_publishing() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let title = |f: &Fixture| {
        local_resources::catalog(&f.db, &f.project, "session").unwrap()["resources"][0]["title"]
            .clone()
    };
    assert_eq!(title(&f), "Private conversation");
    let entry = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .remove(0);
    let id = entry["resource"]["resourceId"].as_str().unwrap();
    let thread = entry["nativeId"].as_str().unwrap();
    let rollout = fs::read(entry["paths"][0].as_str().unwrap()).unwrap();
    let index = native::codex_home().unwrap().join("session_index.jsonl");
    // An earlier import can leave Orka's untitled placeholder as the Codex name.
    let mut names = format!(
        "{}\n",
        json!({"id":thread,"thread_name":"Imported session (copy)"})
    );
    fs::write(&index, &names).unwrap();
    assert_eq!(title(&f), "Private conversation");
    names.push_str(&format!(
        "{}\n",
        json!({"id":thread,"thread_name":"Review held uploads"})
    ));
    fs::write(&index, &names).unwrap();
    assert_eq!(title(&f), "Review held uploads");
    // A rename only appends to the Codex index; the unchanged rollout stays cached.
    names.push_str(&format!(
        "{}\n",
        json!({"id":thread,"thread_name":"Restore held uploads"})
    ));
    fs::write(&index, &names).unwrap();
    assert_eq!(title(&f), "Restore held uploads");
    assert_eq!(
        commands::session_display_title(id.into()).await.unwrap(),
        Some("Restore held uploads".into())
    );
    assert_eq!(
        fs::read(entry["paths"][0].as_str().unwrap()).unwrap(),
        rollout
    );
    assert!(f.outbox().is_empty());
    assert!(f.resources().is_empty());
}

#[tokio::test]
async fn private_reader_and_exports_use_an_exact_frozen_share_when_unavailable() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let entry = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .remove(0);
    let id = entry["resource"]["resourceId"].as_str().unwrap();
    let path = entry["paths"][0].as_str().unwrap();
    let input = json!({"kind":"session","resourceId":id,"accountId":db::get(&f.db,"user").unwrap(),"serviceOrigin":"https://fixture.invalid"});
    let preview =
        crate::selective_sharing::preview_from_local(&f.db, &f.project, &input, &entry).unwrap();
    assert_eq!(preview["files"], entry["resource"]["files"]);
    use std::os::unix::fs::PermissionsExt;
    let native_directory = Path::new(path).parent().unwrap();
    let permissions = fs::metadata(native_directory).unwrap().permissions();
    fs::set_permissions(native_directory, fs::Permissions::from_mode(0o000)).unwrap();
    let unreadable_directory = commands::session_messages(id.into(), None, Some(0), Some(1)).await;
    fs::set_permissions(native_directory, permissions).unwrap();
    assert_eq!(
        unreadable_directory.unwrap()["messages"][0]["text"],
        "Private conversation"
    );
    let original = native::complete_records(&fs::read(path).unwrap()).unwrap();
    let mut malformed = original.clone();
    malformed[0]["payload"]["history_mode"] = json!([]);
    let mut wrong_thread = malformed.clone();
    wrong_thread[0]["payload"]["id"] = json!(uuid::Uuid::new_v4());
    fs::write(path, native::encode(&wrong_thread)).unwrap();
    let wrong_thread = commands::session_messages(id.into(), None, Some(0), Some(1)).await;
    assert_eq!(
        wrong_thread.unwrap_err(),
        "The session's native identity changed. Open the collection again."
    );
    let mut wrong_checkout = malformed.clone();
    wrong_checkout[0]["payload"]["cwd"] = json!(f._home.path());
    fs::write(path, native::encode(&wrong_checkout)).unwrap();
    let wrong_checkout = commands::session_messages(id.into(), None, Some(0), Some(1)).await;
    assert_eq!(
        wrong_checkout.unwrap_err(),
        "The session is no longer in this repository."
    );
    for corrupt_header in ["{malformed Codex header\n", "{}\n"] {
        fs::write(path, corrupt_header).unwrap();
        let corrupt = commands::session_messages(id.into(), None, Some(0), Some(1))
            .await
            .unwrap();
        assert_eq!(corrupt["messages"][0]["text"], "Private conversation");
    }
    let mut missing_ordinal = original.clone();
    missing_ordinal[0]["payload"]["history_mode"] = json!("paginated");
    missing_ordinal[0]
        .as_object_mut()
        .unwrap()
        .remove("ordinal");
    let mut malformed_record = original;
    malformed_record[1]["payload"] = Value::Null;
    for records in [malformed, missing_ordinal, malformed_record] {
        fs::write(path, native::encode(&records)).unwrap();
        let recovered = commands::session_messages(id.into(), None, Some(0), Some(1))
            .await
            .unwrap();
        assert_eq!(recovered["messages"][0]["text"], "Private conversation");
    }
    let project_zip = f._home.path().join("project.zip");
    bundles::export_project(
        &db::CacheScope::current().unwrap(),
        f.project["id"].as_str().unwrap(),
        &project_zip,
    )
    .unwrap();
    let mut zip = zip::ZipArchive::new(fs::File::open(project_zip).unwrap()).unwrap();
    let hash = preview["files"][0]["hash"].as_str().unwrap();
    let mut exported = Vec::new();
    zip.by_name(&format!("local-resources/{id}/blobs/{hash}"))
        .unwrap()
        .read_to_end(&mut exported)
        .unwrap();
    assert_eq!(db::digest(&exported), hash);

    fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
    let unreadable = commands::session_messages(id.into(), None, Some(0), Some(1))
        .await
        .unwrap();
    assert_eq!(unreadable["messages"][0]["text"], "Private conversation");
    fs::remove_file(path).unwrap();
    let page = commands::session_messages(id.into(), None, Some(0), Some(1))
        .await
        .unwrap();
    assert_eq!(page["messages"][0]["text"], "Private conversation");
    fs::rename(&f.root, f._home.path().join("unplugged")).unwrap();
    let unplugged = commands::session_messages(id.into(), None, Some(0), Some(1))
        .await
        .unwrap();
    assert_eq!(unplugged["messages"][0]["text"], "Private conversation");
    bundles::export(&f.db, id, &f._home.path().join("session.zip")).unwrap();
    assert!(f.outbox().is_empty());
}

#[tokio::test]
async fn private_codex_reader_can_reconstruct_only_the_exact_cataloged_snapshot() {
    use std::os::unix::fs::PermissionsExt;

    let mut f = Fixture::new();
    prepare(&mut f);
    let archive = native::codex_home().unwrap().join("archived_sessions");
    fs::create_dir(&archive).unwrap();
    let entry = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .remove(0);
    let id = entry["resource"]["resourceId"].as_str().unwrap();
    let path = entry["paths"][0].as_str().unwrap();
    let read = || commands::session_messages(id.into(), None, Some(0), Some(200));
    let permissions = fs::metadata(&archive).unwrap().permissions();
    fs::set_permissions(&archive, fs::Permissions::from_mode(0o000)).unwrap();
    let exact = read().await;
    let resource = local_resources::resource(&f.db, id).unwrap();
    let binding = local_resources::native_binding(&f.db, &resource);
    let mut data = fs::read(path).unwrap();
    data.extend(native::encode(&[json!({"type":"event_msg","payload":{"type":"user_message","message":"An uncataloged turn"}})]));
    fs::write(path, data).unwrap();
    let changed = read().await;
    fs::set_permissions(&archive, permissions).unwrap();

    assert_eq!(
        exact.unwrap()["messages"][0]["text"],
        "Private conversation"
    );
    assert!(binding.is_err());
    assert_eq!(
        changed.unwrap_err(),
        crate::history::NATIVE_READ_UNAVAILABLE
    );
    let current = read().await.unwrap();
    assert!(current["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|turn| turn["text"] == "An uncataloged turn"));
    fs::copy(path, archive.join(Path::new(path).file_name().unwrap())).unwrap();
    assert_eq!(
        read().await.unwrap_err(),
        "Ambiguous native history segments; source preserved"
    );
    let hash = entry["resource"]["files"][0]["hash"].as_str().unwrap();
    assert!(db::blob_read(hash).is_err());
}

#[test]
fn private_codex_reader_requires_complete_ancestry_when_a_history_tree_is_unavailable() {
    use std::os::unix::fs::PermissionsExt;

    let mut f = Fixture::new();
    f.project["sharing"]["session"] = json!(false);
    let project = f.project["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", project, project, &f.project).unwrap();
    let (frozen, paths) = paginated_chain(&f);
    let archive = native::codex_home().unwrap().join("archived_sessions");
    fs::create_dir(&archive).unwrap();
    let entry = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .into_iter()
        .find(|entry| entry["paths"][0] == json!(paths[2]))
        .unwrap();
    assert_eq!(entry["resource"]["files"], frozen["files"]);
    let id = entry["resource"]["resourceId"].as_str().unwrap();
    let inspect = || commands::inspect_resource(id.into(), "session.jsonl".into(), None, None);
    let hash = frozen["files"][1]["hash"].as_str().unwrap();
    let bytes = db::blob_read(hash).unwrap();
    fs::remove_file(db::blob_path(hash).unwrap()).unwrap();
    let permissions = fs::metadata(&archive).unwrap().permissions();
    fs::set_permissions(&archive, fs::Permissions::from_mode(0o000)).unwrap();
    let reconstructed = inspect();
    fs::set_permissions(&archive, permissions.clone()).unwrap();
    fs::rename(&paths[0], archive.join(paths[0].file_name().unwrap())).unwrap();
    fs::set_permissions(&archive, fs::Permissions::from_mode(0o000)).unwrap();
    let incomplete = inspect();
    assert_eq!(db::blob(&bytes).unwrap(), hash);
    let cached = inspect();
    fs::set_permissions(&archive, permissions).unwrap();

    assert_eq!(
        incomplete.unwrap_err(),
        crate::history::ANCESTOR_BOUNDARY_UNAVAILABLE
    );
    for snapshot in [reconstructed.unwrap(), cached.unwrap()] {
        let content = snapshot["content"].as_str().unwrap();
        assert!(content.contains("Ancestor α 🌊") && content.contains("Leaf γ"));
    }
}

#[tokio::test]
async fn private_codex_session_accepts_a_configured_home_alias_but_rejects_child_links() {
    use std::os::unix::fs::symlink;

    let mut f = Fixture::new();
    prepare(&mut f);
    let home = native::codex_home().unwrap();
    let relocated = f._home.path().join("relocated-codex");
    fs::rename(&home, &relocated).unwrap();
    symlink(&relocated, &home).unwrap();
    let entry = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .remove(0);
    let id = entry["resource"]["resourceId"].as_str().unwrap();
    let read = || commands::session_messages(id.into(), None, Some(0), Some(1));
    assert_eq!(
        read().await.unwrap()["messages"][0]["text"],
        "Private conversation"
    );
    let resource = local_resources::resource(&f.db, id).unwrap();
    assert!(local_resources::native_binding(&f.db, &resource)
        .unwrap()
        .is_some());
    let path = Path::new(entry["paths"][0].as_str().unwrap());
    let elsewhere = relocated.join("not-a-session-path.jsonl");
    fs::rename(path, &elsewhere).unwrap();
    symlink(elsewhere, path).unwrap();
    assert_eq!(
        read().await.unwrap_err(),
        "Symlinked item locations are unavailable"
    );
}

#[tokio::test]
async fn local_library_restores_every_persistent_collection_while_sync_is_busy() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let origin = "https://library.example";
    db::set(&f.db, "config", &json!({"apiUrl":origin})).unwrap();
    let user = db::get(&f.db, "user").unwrap().as_str().unwrap().to_owned();
    let mut catalogs = Vec::new();
    for kind in ["memory", "session", "plan"] {
        let catalog = local_resources::catalog(&f.db, &f.project, kind).unwrap();
        assert!(
            !catalog["resources"].as_array().unwrap().is_empty(),
            "{kind}"
        );
        catalogs.push((kind, catalog));
    }
    f.db = db::open().unwrap();
    fs::remove_dir_all(&f.root).unwrap();
    fs::remove_dir_all(native::codex_home().unwrap()).unwrap();
    let claude = native::claude_home().unwrap();
    if claude.exists() {
        fs::remove_dir_all(claude).unwrap();
    }
    let lock = crate::projects::lock().unwrap();
    f.db.execute_batch("BEGIN IMMEDIATE").unwrap();
    db::set(&f.db, "uncommitted-discovery", &json!(true)).unwrap();
    for (kind, expected) in &catalogs {
        for refresh in [false, true] {
            let actual = local_resources::local_resource_catalog(
                f.project["id"].as_str().unwrap().into(),
                (*kind).into(),
                user.clone(),
                origin.into(),
                Some(refresh),
            )
            .await
            .unwrap();
            assert_eq!(actual["resources"], expected["resources"], "{kind}");
            assert_eq!(actual["errors"], json!([]));
            assert_eq!(actual["refreshPending"], refresh);
        }
    }
    f.db.execute_batch("ROLLBACK").unwrap();
    drop(lock);
    assert!(f.outbox().is_empty());
    assert!(f.resources().is_empty());
}

#[tokio::test]
async fn local_library_cached_reads_are_read_only_and_preserve_scope_and_ownership() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let origin = "https://library.example";
    db::set(&f.db, "config", &json!({"apiUrl":origin})).unwrap();
    let user = db::get(&f.db, "user").unwrap().as_str().unwrap().to_owned();
    let first = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    let mut published = first["resources"][0].clone();
    published["revision"] = json!(1);
    published["local"] = Value::Null;
    published["owner"] = json!(uuid::Uuid::new_v4().to_string());
    let id = published["resourceId"].as_str().unwrap();
    db::upsert(
        &f.db,
        "resources",
        id,
        f.project["id"].as_str().unwrap(),
        &published,
    )
    .unwrap();
    let before: i64 =
        f.db.pragma_query_value(None, "data_version", |row| row.get(0))
            .unwrap();
    let project_id = f.project["id"].as_str().unwrap().to_owned();
    let read = |refresh| {
        local_resources::local_resource_catalog(
            project_id.clone(),
            "session".into(),
            user.clone(),
            origin.into(),
            Some(refresh),
        )
    };
    let cached = read(false).await.unwrap();
    assert!(cached["resources"].as_array().unwrap().contains(&published));
    let after: i64 =
        f.db.pragma_query_value(None, "data_version", |row| row.get(0))
            .unwrap();
    assert_eq!(before, after, "cached reads must not write provenance");
    read(true).await.unwrap();
    f.db.execute("DELETE FROM resources WHERE id=?", [id])
        .unwrap();
    let revoked = read(false).await.unwrap();
    assert!(!revoked["resources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|resource| resource["resourceId"] == id));
    f.project["path"] = json!(f.root.join("different-folder"));
    db::upsert(
        &f.db,
        "projects",
        f.project["id"].as_str().unwrap(),
        "",
        &f.project,
    )
    .unwrap();
    assert_eq!(read(false).await.unwrap()["resources"], json!([]));
}

#[test]
fn local_library_lists_and_reads_private_categories_without_publishing() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let sharing = f.project["sharing"].clone();
    for kind in ["memory", "plan", "session"] {
        let catalog = local_resources::catalog(&f.db, &f.project, kind).unwrap();
        assert_eq!(catalog["errors"], json!([]));
        let resources = catalog["resources"].as_array().unwrap();
        assert!(!resources.is_empty(), "{kind}");
        for resource in resources {
            assert_eq!(resource["local"], true);
            assert_eq!(resource["revision"], 0);
            assert_eq!(resource["owner"], db::get(&f.db, "user").unwrap());
            assert!(resource.get("paths").is_none());
            let read = commands::inspect_resource(
                resource["resourceId"].as_str().unwrap().into(),
                resource["files"][0]["path"].as_str().unwrap().into(),
                None,
                None,
            )
            .unwrap();
            assert!(read["content"]
                .as_str()
                .is_some_and(|content| !content.is_empty()));
        }
        let next = local_resources::catalog(&f.db, &f.project, kind).unwrap();
        assert_eq!(
            catalog["resources"], next["resources"],
            "unchanged discovery must not change timestamps"
        );
    }
    assert!(f.resources().is_empty());
    assert!(f.outbox().is_empty());
    for table in ["bindings", "drafts"] {
        assert!(db::rows(&f.db, &format!("SELECT value FROM {table}"), &[])
            .unwrap()
            .is_empty());
    }
    let project = crate::governance::project(&f.db, f.project["id"].as_str().unwrap()).unwrap();
    assert_eq!(project["sharing"], sharing);
    assert!(!f.root.join(".orka/plans").exists());
}

#[test]
fn local_library_groups_native_forks_without_changing_session_identity() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let codex = native::codex_home().unwrap().join("sessions");
    let claude = native::claude_home().unwrap().join("projects/test");
    fs::create_dir_all(&claude).unwrap();
    let codex_parent = uuid::Uuid::new_v4().to_string();
    let codex_child = uuid::Uuid::new_v4().to_string();
    let claude_parent = uuid::Uuid::new_v4().to_string();
    let claude_child = uuid::Uuid::new_v4().to_string();
    let claude_resumed_fork = uuid::Uuid::new_v4().to_string();
    let orphan = uuid::Uuid::new_v4().to_string();
    let codex_file = |id: &str, parent: Option<&str>| {
        let mut meta =
            json!({"type":"session_meta","payload":{"id":id,"cwd":f.root,"source":"vscode"}});
        if let Some(parent) = parent {
            meta["payload"]["forked_from_id"] = json!(parent);
        }
        let path = codex.join(format!("rollout-{id}.jsonl"));
        fs::write(&path, native::encode(&[meta])).unwrap();
        path
    };
    let claude_file = |id: &str, parent: Option<&str>| {
        let message_id = uuid::Uuid::new_v4().to_string();
        let mut turn = json!({"type":"user","uuid":message_id,"sessionId":id,"cwd":f.root,"message":{"role":"user","content":"Example Claude session"}});
        if let Some(parent) = parent {
            turn["forkedFrom"] = json!({"sessionId":parent,"messageUuid":message_id});
        }
        let path = claude.join(format!("{id}.jsonl"));
        fs::write(&path, native::encode(&[turn])).unwrap();
    };
    codex_file(&codex_parent, None);
    codex_file(&codex_child, None);
    claude_file(&claude_parent, None);
    claude_file(&claude_child, None);
    claude_file(&claude_resumed_fork, None);
    let before = local_resources::catalog(&f.db, &f.project, "session").unwrap();

    let codex_fork_path = codex_file(&codex_child, Some(&codex_parent));
    claude_file(&claude_child, Some(&claude_parent));
    let assistant = |origin: Option<&str>| {
        let uuid = uuid::Uuid::new_v4().to_string();
        let mut record = json!({"type":"assistant","uuid":uuid,"sessionId":claude_resumed_fork,"cwd":f.root,"message":{"role":"assistant","content":"Example Claude reply"}});
        if let Some(origin) = origin {
            record["requestSessionId"] = json!(origin);
        }
        record
    };
    let mut inherited = assistant(Some(&orphan));
    inherited["forkedFrom"] = json!({"sessionId":orphan,"messageUuid":inherited["uuid"]});
    fs::write(
        claude.join(format!("{claude_resumed_fork}.jsonl")),
        native::encode(&[inherited, assistant(Some(&claude_parent)), assistant(None)]),
    )
    .unwrap();
    claude_file(&orphan, Some(&codex_parent));
    let after = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    assert_eq!(after["errors"], json!([]));
    let find = |catalog: &Value, tool: &str, id: &str| {
        let path = format!("{tool}/{id}");
        catalog["resources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|resource| resource["logicalPath"] == path)
            .unwrap()
            .clone()
    };
    for (tool, parent, child) in [
        ("codex", &codex_parent, &codex_child),
        ("claude", &claude_parent, &claude_child),
        ("claude", &claude_parent, &claude_resumed_fork),
    ] {
        let resource = find(&after, tool, child);
        assert_eq!(
            resource["resourceId"],
            find(&before, tool, child)["resourceId"]
        );
        assert_eq!(
            resource["nativeForkParentId"],
            find(&after, tool, parent)["resourceId"]
        );
        let id = resource["resourceId"].as_str().unwrap();
        let reading = local_resources::resource(&f.db, id).unwrap();
        assert_eq!(
            crate::session_forks::binding(&f.db, &reading).unwrap()["nativeId"],
            *child
        );
    }
    assert!(find(&after, "claude", &orphan)
        .get("nativeForkParentId")
        .is_none());
    assert!(f.outbox().is_empty());
    assert!(f.resources().is_empty());
    assert!(codex_fork_path.is_file());
}

#[tokio::test]
async fn local_library_private_sessions_page_export_and_resume_without_shared_bindings() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let catalog = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    let resource = &catalog["resources"][0];
    let id = resource["resourceId"].as_str().unwrap();
    let page = commands::session_messages(id.into(), None, Some(0), Some(1))
        .await
        .unwrap();
    assert_eq!(page["messages"].as_array().unwrap().len(), 1);
    assert!(page["total"].as_u64().unwrap() >= 2);
    assert!(commands::session_display_title(id.into())
        .await
        .unwrap()
        .is_some());
    let reading = local_resources::resource(&f.db, id).unwrap();
    let binding = crate::session_forks::binding(&f.db, &reading).unwrap();
    assert!(binding["nativeId"].is_string());
    assert_eq!(
        crate::session_forks::resumable(&f.db, &reading)
            .unwrap()
            .unwrap()["resourceId"],
        id
    );
    let path = f._home.path().join("private-session.zip");
    bundles::export(&f.db, id, &path).unwrap();
    assert!(path.is_file());
    assert!(commands::session_action(id.into(), "delete".into(), None, None).is_err());
    assert!(f.outbox().is_empty());
    assert!(f.resources().is_empty());
    assert!(db::rows(&f.db, "SELECT value FROM bindings", &[])
        .unwrap()
        .is_empty());
}

#[test]
fn local_library_browsing_enabled_categories_does_not_publish_for_owners() {
    let mut f = Fixture::new();
    prepare(&mut f);
    f.project["governed"] = json!(true);
    f.project["sharing"] =
        json!({"memory":true,"skill":true,"session":true,"plan":true,"env":false});
    let project = f.project["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", project, "", &f.project).unwrap();
    db::set(
        &f.db,
        &format!("governance:{project}"),
        &json!({"owner":true}),
    )
    .unwrap();
    for kind in ["memory", "session", "plan"] {
        let catalog = local_resources::catalog(&f.db, &f.project, kind).unwrap();
        assert!(
            !catalog["resources"].as_array().unwrap().is_empty(),
            "{kind}"
        );
        assert_eq!(catalog["errors"], json!([]));
    }
    assert!(f.outbox().is_empty());
    assert!(f.resources().is_empty());
    for table in ["bindings", "drafts"] {
        assert!(db::rows(&f.db, &format!("SELECT value FROM {table}"), &[])
            .unwrap()
            .is_empty());
    }
}

#[test]
fn local_library_reuses_legacy_promoted_memory_identity_and_reads_private_edits() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let directory = indexer::claude_memory(&f.root).unwrap();
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join("MEMORY.md");
    fs::write(&path, "Original learning\n").unwrap();
    let catalog = local_resources::catalog(&f.db, &f.project, "memory").unwrap();
    let native = catalog["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["source"] == "claude")
        .unwrap();
    let project = f.project["id"].as_str().unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let draft_id = uuid::Uuid::new_v4().to_string();
    let mut published = native.clone();
    published.as_object_mut().unwrap().remove("local");
    published["resourceId"] = json!(id);
    published["source"] = json!("shared");
    published["logicalPath"] = json!(format!("knowledge/{id}.md"));
    published["revision"] = json!(3);
    db::upsert(&f.db, "resources", &id, project, &published).unwrap();
    let draft = json!({"id":draft_id,"projectId":project,"resource":native,"status":"published","submission":{"resource":published}});
    db::upsert(&f.db, "drafts", &draft_id, project, &draft).unwrap();
    let catalog = local_resources::catalog(&f.db, &f.project, "memory").unwrap();
    assert!(catalog["resources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["resourceId"] == id));
    assert!(!catalog["resources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["resourceId"] == native["resourceId"]));
    fs::write(&path, "Later private learning\n").unwrap();
    let catalog = local_resources::catalog(&f.db, &f.project, "memory").unwrap();
    let edited = catalog["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["resourceId"] == id)
        .unwrap();
    assert_eq!(edited["revision"], 3);
    assert_eq!(edited["localChanges"], true);
    let reading = local_resources::resource(&f.db, &id).unwrap();
    assert_eq!(
        db::blob_read(reading["files"][0]["hash"].as_str().unwrap()).unwrap(),
        b"Later private learning\n"
    );
    assert_eq!(crate::governance::resource(&f.db, &id).unwrap(), published);
    assert_eq!(
        db::rows(&f.db, "SELECT value FROM drafts", &[]).unwrap(),
        vec![draft]
    );
    assert!(f.outbox().is_empty());
}

#[test]
fn local_library_keeps_native_memory_private_beside_a_teammates_promoted_alias() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let directory = indexer::claude_memory(&f.root).unwrap();
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("MEMORY.md"), "My private learning\n").unwrap();
    let first = local_resources::catalog(&f.db, &f.project, "memory").unwrap();
    let native = first["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["source"] == "claude")
        .unwrap();
    let project = f.project["id"].as_str().unwrap();
    let mut published =
        crate::context_sharing::publication_resource(&f.db, project, native).unwrap();
    let id = published["resourceId"].as_str().unwrap().to_owned();
    published["owner"] = json!(uuid::Uuid::new_v4().to_string());
    published["revision"] = json!(1);
    published["files"][0]["hash"] = json!(db::blob(b"Teammate learning\n").unwrap());
    db::upsert(&f.db, "resources", &id, project, &published).unwrap();
    let catalog = local_resources::catalog(&f.db, &f.project, "memory").unwrap();
    let private = catalog["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["resourceId"] == native["resourceId"])
        .expect("teammate publication must not replace native private memory");
    assert_eq!(private["local"], true);
    assert_eq!(private["owner"], db::get(&f.db, "user").unwrap());
    assert_eq!(local_resources::resource(&f.db, &id).unwrap(), published);
    f.db.execute("DELETE FROM resources WHERE id=?", [&id])
        .unwrap();
    let catalog = local_resources::catalog(&f.db, &f.project, "memory").unwrap();
    assert!(catalog["resources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["resourceId"] == native["resourceId"]));
    assert!(f.outbox().is_empty());
}

#[test]
fn local_library_keeps_last_complete_scan_on_source_failure() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let before = local_resources::catalog(&f.db, &f.project, "memory").unwrap();
    let moved = f._home.path().join("unmounted");
    fs::rename(&f.root, &moved).unwrap();
    let failed = local_resources::catalog(&f.db, &f.project, "memory").unwrap();
    assert_eq!(failed["resources"], before["resources"]);
    assert!(!failed["errors"].as_array().unwrap().is_empty());
    fs::rename(&moved, &f.root).unwrap();
    fs::remove_file(f.root.join("AGENTS.md")).unwrap();
    let removed = local_resources::catalog(&f.db, &f.project, "memory").unwrap();
    assert_eq!(removed["errors"], json!([]));
    assert!(removed["resources"].as_array().unwrap().is_empty());
    assert!(f.outbox().is_empty());
}

#[test]
fn local_library_missing_history_provider_preserves_sessions_and_embedded_plans() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let sessions = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    let plans = local_resources::catalog(&f.db, &f.project, "plan").unwrap();
    assert_eq!(
        sessions["errors"],
        json!([]),
        "a provider that was never installed is not an error"
    );
    let directory = native::codex_home().unwrap().join("sessions");
    let moved = f._home.path().join("unavailable-history");
    fs::rename(&directory, &moved).unwrap();
    for (kind, before) in [("session", sessions), ("plan", plans)] {
        let after = local_resources::catalog(&f.db, &f.project, kind).unwrap();
        assert_eq!(after["resources"], before["resources"]);
        assert!(!after["errors"].as_array().unwrap().is_empty());
    }
    assert!(f.outbox().is_empty());
}

#[test]
fn local_library_first_discovery_keeps_healthy_sessions_beside_corrupt_unrelated_history() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let path = native::codex_home()
        .unwrap()
        .join("sessions/unrelated-corrupt.jsonl");
    fs::write(path, b"not valid native JSON\n").unwrap();
    let catalog = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    assert_eq!(catalog["resources"].as_array().unwrap().len(), 1);
    assert!(!catalog["errors"].as_array().unwrap().is_empty());
    assert!(f.outbox().is_empty());
}

#[test]
fn local_library_discovers_oversized_claude_without_creating_a_snapshot() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let native_id = uuid::Uuid::new_v4().to_string();
    let directory = native::claude_home().unwrap().join("projects/fixture");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("{native_id}.jsonl"));
    let prefix = native::encode(&[json!({
        "type":"user", "cwd":f.root, "sessionId":native_id,
        "message":{"role":"user", "content":"Open the native Claude history"}
    })]);
    fs::write(&path, &prefix).unwrap();
    let size = history::MAX_FILE + 1;
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(size)
        .unwrap();
    let result = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    assert_eq!(result["errors"], json!([]));
    let resource = result["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["source"] == "claude")
        .unwrap();
    assert_eq!(resource["title"], "Open the native Claude history");
    assert_eq!(resource["oversizedLocalSession"], json!({"sizeBytes":size}));
    assert_eq!(resource["files"], json!([]));
    assert_eq!(resource["local"], true);
    let source = local_resources::open_oversized_transcript(&f.db, resource).unwrap();
    assert_eq!(source.path, path.canonicalize().unwrap());
    assert_eq!(source.native_id, native_id);
    assert_eq!(source.tool, "claude");
    assert_eq!(source.stamp.length, size);
    let mut read = vec![0; prefix.len()];
    (&source.file).read_exact(&mut read).unwrap();
    assert_eq!(read, prefix);
    assert!(f.outbox().is_empty());
    assert!(f.resources().is_empty());
    assert!(indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .iter()
        .all(|entry| entry["resource"]["source"] != "claude"));
}

#[test]
fn local_library_streams_oversized_claude_with_metadata_beyond_the_fast_prefix() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let directory = native::claude_home().unwrap().join("projects/fixture");
    fs::create_dir_all(&directory).unwrap();
    let size = history::MAX_FILE + 1;
    let large = "a".repeat(history::MAX_ATTRIBUTION_PREFIX as usize + 1);
    let headings = [
        "Claude with a large first message",
        "Claude after tool output",
    ];
    for (preceded, heading) in headings.into_iter().enumerate() {
        let native_id = uuid::Uuid::new_v4().to_string();
        let path = directory.join(format!("{native_id}.jsonl"));
        let mut message = json!({
            "type":"user", "cwd":f.root, "sessionId":native_id,
            "message":{"role":"user", "content":format!("{heading}\n{}", "more ".repeat(32))}
        });
        let records = if preceded == 0 {
            message["padding"] = json!(large);
            vec![message]
        } else {
            vec![
                json!({"type":"progress","data":"Starting"}),
                json!({"type":"progress","data":large}),
                message,
            ]
        };
        fs::write(&path, native::encode(&records)).unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_len(size)
            .unwrap();
    }

    let catalog = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    assert_eq!(catalog["errors"], json!([]));
    let rows = catalog["resources"].as_array().unwrap();
    for heading in headings {
        let resource = rows.iter().find(|row| row["title"] == heading).unwrap();
        assert_eq!(resource["oversizedLocalSession"], json!({"sizeBytes":size}));
        assert_eq!(resource["files"], json!([]));
        let id = resource["resourceId"].as_str().unwrap();
        let opened = tauri::async_runtime::block_on(crate::transcript::open_transcript(
            id.into(),
            None,
            Some(true),
        ))
        .unwrap();
        let opened = serde_json::to_value(opened).unwrap();
        assert!(opened["sessionSnapshot"].is_null());
        let reader = opened["readerId"].as_str().unwrap();
        let page = tauri::async_runtime::block_on(crate::transcript::read_transcript(
            reader.into(),
            Some(0),
            96,
            None,
        ))
        .unwrap();
        let page = serde_json::to_value(page).unwrap();
        assert!(page["text"].as_str().unwrap().contains(heading), "{page}");
        crate::transcript::close_transcript(reader.into()).unwrap();
    }
    assert!(f.outbox().is_empty());
    assert!(f.resources().is_empty());
}

#[test]
fn local_library_routes_oversized_claude_to_dialogue_instead_of_progress() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let other = f._home.path().join("unrelated-project");
    fs::create_dir(&other).unwrap();
    let other = other.canonicalize().unwrap();
    let mut wrong_project = f.project.clone();
    wrong_project["id"] = json!(uuid::Uuid::new_v4().to_string());
    wrong_project["path"] = json!(other);
    db::upsert(
        &f.db,
        "projects",
        wrong_project["id"].as_str().unwrap(),
        "",
        &wrong_project,
    )
    .unwrap();

    let native_id = uuid::Uuid::new_v4().to_string();
    let directory = native::claude_home().unwrap().join("projects/fixture");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("{native_id}.jsonl"));
    let progress = json!({"type":"progress","cwd":other,"sessionId":native_id});
    let title = "Dialogue belongs to the connected repository";
    let padding = "a".repeat(history::MAX_ATTRIBUTION_PREFIX as usize);
    let dialogue = json!({"type":"user","cwd":f.root,"sessionId":native_id,"message":{"role":"user","content":title},"padding":padding});
    fs::write(&path, native::encode(&[progress, dialogue])).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(history::MAX_FILE + 1)
        .unwrap();

    let wrong = local_resources::catalog(&f.db, &wrong_project, "session").unwrap();
    assert_eq!(wrong["resources"], json!([]));
    assert_eq!(wrong["errors"], json!([]));
    let right = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    let row = right["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["source"] == "claude")
        .unwrap();
    assert_eq!(right["errors"], json!([]));
    assert_eq!(row["title"], title);
    assert_eq!(row["projectId"], f.project["id"]);
    assert!(local_resources::open_oversized_transcript(&f.db, row).is_ok());
}

#[test]
fn local_library_keeps_oversized_codex_identity_and_last_published_version() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let catalog = || local_resources::catalog(&f.db, &f.project, "session").unwrap();
    let initial = catalog();
    let id = initial["resources"][0]["resourceId"].as_str().unwrap();
    let entry = local_resources::resource(&f.db, id).unwrap();
    let path = PathBuf::from(entry["paths"][0].as_str().unwrap());
    let original = fs::read(&path).unwrap();
    let mut published = initial["resources"][0].clone();
    published.as_object_mut().unwrap().remove("local");
    published["revision"] = json!(7);
    let project_id = f.project["id"].as_str().unwrap();
    db::upsert(&f.db, "resources", id, project_id, &published).unwrap();

    let set_size = |size: u64| {
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(size)
            .unwrap();
    };
    set_size(history::MAX_FILE + 1);
    let grown = catalog();
    assert_eq!(grown["resources"].as_array().unwrap().len(), 1);
    let current = &grown["resources"][0];
    assert_eq!(current["resourceId"], id);
    assert_eq!(current["revision"], 7);
    assert_eq!(current["sharedRevision"], 7);
    assert_eq!(current["localChanges"], true);
    assert_eq!(current["files"], json!([]));
    assert_eq!(
        current["oversizedLocalSession"]["sizeBytes"],
        history::MAX_FILE + 1
    );
    assert_eq!(f.resources(), vec![published.clone()]);
    assert!(f.outbox().is_empty());
    assert!(local_resources::open_oversized_transcript(&f.db, current).is_ok());

    // A different inode with the same path and metadata cannot replace the
    // cataloged original before a fresh discovery.
    let previous = f._home.path().join("previous.jsonl");
    fs::rename(&path, &previous).unwrap();
    fs::write(&path, &original).unwrap();
    set_size(history::MAX_FILE + 1);
    assert!(local_resources::open_oversized_transcript(&f.db, current).is_err());
    fs::rename(&previous, &path).unwrap();

    set_size(original.len() as u64);
    let recovered = catalog();
    assert_eq!(recovered["resources"][0]["resourceId"], id);
    assert_eq!(recovered["resources"][0]["files"], published["files"]);
    assert!(recovered["resources"][0]["oversizedLocalSession"].is_null());
    assert_eq!(f.resources(), vec![published]);
    assert!(f.outbox().is_empty());
}

#[test]
fn local_library_lists_oversized_pi_and_compressed_codex() {
    use std::io::Write;

    let mut f = Fixture::new();
    prepare(&mut f);
    let smaller = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    let mut published = smaller["resources"][0].clone();
    published.as_object_mut().unwrap().remove("local");
    published["revision"] = json!(1);
    let resource_id = published["resourceId"].as_str().unwrap();
    let original = local_resources::resource(&f.db, resource_id).unwrap();
    let rollout = PathBuf::from(original["paths"][0].as_str().unwrap());
    let compressed = rollout.with_extension("jsonl.zst");
    let mut encoder =
        zstd::stream::write::Encoder::new(fs::File::create(&compressed).unwrap(), 1).unwrap();
    encoder.write_all(&fs::read(&rollout).unwrap()).unwrap();
    let padding = vec![b'\n'; 64 * 1024];
    for _ in 0..=history::MAX_FILE / padding.len() as u64 {
        encoder.write_all(&padding).unwrap();
    }
    encoder.finish().unwrap();
    fs::remove_file(rollout).unwrap();
    assert!(fs::metadata(compressed).unwrap().len() < history::MAX_FILE);
    let project_id = f.project["id"].as_str().unwrap();
    db::upsert(&f.db, "resources", resource_id, project_id, &published).unwrap();
    db::upsert(
        &f.db,
        "bindings",
        resource_id,
        project_id,
        &json!({"base":published,"nativeId":original["nativeId"],"paths":original["paths"]}),
    )
    .unwrap();
    f.db.execute("DELETE FROM local_resources WHERE id=?", [resource_id])
        .unwrap();
    assert!(local_resources::has_oversized_native_session(&f.db, &published).unwrap());

    let pi_id = uuid::Uuid::new_v4().to_string();
    let pi_dir = crate::pi_sessions::directory().unwrap();
    fs::create_dir_all(&pi_dir).unwrap();
    let pi = pi_dir.join(format!("{pi_id}.jsonl"));
    let pi_records = [
        json!({"type":"session","version":3,"id":pi_id,"cwd":f.root}),
        json!({"type":"message","id":"start","parentId":null,"message":{"role":"user","content":"Prompt from the prefix branch"}}),
    ];
    assert_eq!(
        native::session_info("pi", &pi_records).unwrap().2,
        "Prompt from the prefix branch"
    );
    fs::write(&pi, native::encode(&pi_records)).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&pi)
        .unwrap()
        .set_len(history::MAX_FILE + 1)
        .unwrap();

    let catalog = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    assert_eq!(catalog["errors"], json!([]));
    let resources = catalog["resources"].as_array().unwrap();
    assert_eq!(resources.len(), 2);
    let codex = resources
        .iter()
        .find(|row| row["source"] == "codex")
        .unwrap();
    assert_eq!(
        codex["oversizedLocalSession"],
        json!({"sizeBytes":history::MAX_FILE + 1,"sizeIsLowerBound":true})
    );
    assert_eq!(codex["files"], json!([]));
    assert_eq!(
        local_resources::open_oversized_transcript(&f.db, codex)
            .err()
            .as_deref(),
        Some("oversized_transcript_compressed")
    );
    let pi = resources.iter().find(|row| row["source"] == "pi").unwrap();
    assert_eq!(pi["title"], format!("Pi session {}", &pi_id[..8]));
    assert_eq!(
        pi["oversizedLocalSession"],
        json!({"sizeBytes":history::MAX_FILE + 1})
    );
    assert_eq!(pi["files"], json!([]));
    let original = local_resources::open_oversized_transcript(&f.db, pi).unwrap();
    assert_eq!((original.tool, original.native_id), ("pi".into(), pi_id));
    assert!(f.outbox().is_empty());
    assert_eq!(f.resources(), vec![published]);
}

#[test]
fn local_library_unattributed_oversized_history_preserves_last_known_sessions() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let before = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    let directory = native::codex_home().unwrap().join("sessions");
    for entry in fs::read_dir(&directory).unwrap() {
        fs::remove_file(entry.unwrap().path()).unwrap();
    }
    let oversized = fs::File::create(directory.join("unattributed.jsonl")).unwrap();
    oversized.set_len(crate::history::MAX_FILE + 1).unwrap();
    let after = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    assert_eq!(after["resources"], before["resources"]);
    assert!(!after["errors"].as_array().unwrap().is_empty());
    assert!(f.outbox().is_empty());
}

#[test]
fn local_library_removed_unattributed_error_recovers_without_sync_and_does_not_affect_memories() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let memories = local_resources::catalog(&f.db, &f.project, "memory").unwrap();
    assert_eq!(memories["resources"].as_array().unwrap().len(), 1);
    let oversized_path = native::codex_home()
        .unwrap()
        .join("sessions/unattributed.jsonl");
    fs::File::create(&oversized_path)
        .unwrap()
        .set_len(crate::history::MAX_FILE + 1)
        .unwrap();
    let sessions = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    assert!(!sessions["errors"].as_array().unwrap().is_empty());
    fs::remove_file(f.root.join("AGENTS.md")).unwrap();
    let memories = local_resources::catalog(&f.db, &f.project, "memory").unwrap();
    assert_eq!(
        memories["errors"],
        json!([]),
        "memory discovery must ignore unrelated history errors"
    );
    assert!(memories["resources"].as_array().unwrap().is_empty());
    fs::remove_file(oversized_path).unwrap();
    let recovered = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    assert_eq!(
        recovered["errors"],
        json!([]),
        "local refresh alone must clear errors for deleted oversized histories"
    );
    assert_eq!(recovered["resources"].as_array().unwrap().len(), 1);
    assert!(f.outbox().is_empty());
}

#[test]
fn local_library_preserves_published_owner_and_private_session_updates() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let first = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    let mut published = first["resources"][0].clone();
    published.as_object_mut().unwrap().remove("local");
    published["revision"] = json!(7);
    let id = published["resourceId"].as_str().unwrap().to_owned();
    db::upsert(
        &f.db,
        "resources",
        &id,
        f.project["id"].as_str().unwrap(),
        &published,
    )
    .unwrap();
    let native = local_resources::resource(&f.db, &id).unwrap();
    let entry = db::rows(
        &f.db,
        "SELECT value FROM local_resources WHERE id=?",
        &[&id],
    )
    .unwrap()
    .remove(0);
    let path = Path::new(entry["paths"][0].as_str().unwrap());
    let mut bytes = fs::read(path).unwrap();
    bytes.extend(native::encode(&[json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"text":"Later private turn"}]}})]));
    fs::write(path, bytes).unwrap();
    let grown = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    assert_eq!(grown["resources"].as_array().unwrap().len(), 1);
    assert_eq!(grown["resources"][0]["revision"], 7);
    assert_eq!(grown["resources"][0]["localChanges"], true);
    assert_ne!(grown["resources"][0]["files"], native["files"]);
    assert_eq!(
        crate::governance::resource(&f.db, &id).unwrap()["files"],
        published["files"]
    );
    published["owner"] = json!(uuid::Uuid::new_v4().to_string());
    db::upsert(
        &f.db,
        "resources",
        &id,
        f.project["id"].as_str().unwrap(),
        &published,
    )
    .unwrap();
    let teammate = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    assert_eq!(teammate["resources"][0], published);
    assert_eq!(local_resources::resource(&f.db, &id).unwrap(), published);
    f.db.execute("DELETE FROM resources WHERE id=?", [&id])
        .unwrap();
    f.db.execute("DELETE FROM bindings WHERE id=?", [&id])
        .unwrap();
    fs::write(path,[fs::read(path).unwrap(),native::encode(&[json!({"type":"event_msg","payload":{"type":"user_message","message":"Still a teammate source"}})])].concat()).unwrap();
    let revoked = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    assert!(
        revoked["resources"].as_array().unwrap().is_empty(),
        "revoked imported content must not become Mine"
    );
    assert!(local_resources::resource(&f.db, &id).is_err());
    assert!(f.outbox().is_empty());
}

#[test]
fn local_library_source_failures_do_not_block_other_repositories() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let other = f._home.path().join("second-repository");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("AGENTS.md"), "Second repository instructions").unwrap();
    f.project["sources"] = json!([
        {"id":uuid::Uuid::new_v4().to_string(),"name":"First","path":f.root},
        {"id":uuid::Uuid::new_v4().to_string(),"name":"Second","path":other}
    ]);
    db::upsert(
        &f.db,
        "projects",
        f.project["id"].as_str().unwrap(),
        "",
        &f.project,
    )
    .unwrap();
    let before = local_resources::catalog(&f.db, &f.project, "memory").unwrap();
    assert_eq!(before["resources"].as_array().unwrap().len(), 2);
    fs::remove_dir_all(&other).unwrap();
    fs::write(f.root.join("AGENTS.md"), "Updated first repository").unwrap();
    let after = local_resources::catalog(&f.db, &f.project, "memory").unwrap();
    assert_eq!(after["resources"].as_array().unwrap().len(), 2);
    assert_eq!(after["errors"].as_array().unwrap().len(), 1);
    let first = after["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["sourceId"] == f.project["sources"][0]["id"])
        .unwrap();
    assert_eq!(
        db::blob_read(first["files"][0]["hash"].as_str().unwrap()).unwrap(),
        b"Updated first repository"
    );
    assert!(f.outbox().is_empty());
}

#[test]
fn local_library_keeps_imported_session_provenance_after_binding_removal() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let catalog = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    let original_id = catalog["resources"][0]["resourceId"].as_str().unwrap();
    let entry = db::rows(
        &f.db,
        "SELECT value FROM local_resources WHERE id=?",
        &[&original_id],
    )
    .unwrap()
    .remove(0);
    let mut imported = catalog["resources"][0].clone();
    let imported_id = uuid::Uuid::new_v4().to_string();
    imported["resourceId"] = json!(imported_id);
    imported["owner"] = json!(uuid::Uuid::new_v4().to_string());
    imported["revision"] = json!(3);
    imported.as_object_mut().unwrap().remove("local");
    db::upsert(
        &f.db,
        "resources",
        &imported_id,
        f.project["id"].as_str().unwrap(),
        &imported,
    )
    .unwrap();
    db::upsert(
        &f.db,
        "bindings",
        &imported_id,
        f.project["id"].as_str().unwrap(),
        &json!({"base":imported,"paths":entry["paths"],"nativeId":entry["nativeId"]}),
    )
    .unwrap();
    let found = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    assert_eq!(found["resources"][0]["resourceId"], imported_id);
    f.db.execute("DELETE FROM resources", []).unwrap();
    f.db.execute("DELETE FROM bindings", []).unwrap();
    let selected = indexer::discover(&f.db, &f.project, "session").unwrap();
    assert_eq!(selected[0]["resource"]["resourceId"], imported_id);
    let found = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    assert!(found["resources"].as_array().unwrap().is_empty());
    assert!(local_resources::resource(&f.db, &imported_id).is_err());
    assert!(f.outbox().is_empty());
}

#[test]
fn local_library_first_discovery_after_governed_revocation_keeps_native_session_foreign() {
    let mut f = Fixture::new();
    prepare(&mut f);
    f.project["governed"] = json!(true);
    db::upsert(
        &f.db,
        "projects",
        f.project["id"].as_str().unwrap(),
        "",
        &f.project,
    )
    .unwrap();
    let path = fs::read_dir(native::codex_home().unwrap().join("sessions"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let bytes = fs::read(&path).unwrap();
    let records = native::complete_records(&bytes).unwrap();
    let (native_id, _, _) = native::session_info("codex", &records).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let resource = json!({"resourceId":id,"projectId":f.project["id"],"owner":uuid::Uuid::new_v4().to_string(),"updatedBy":"teammate","updatedAt":db::now(),"revision":5,"kind":"session","source":"codex","logicalPath":format!("codex/{native_id}"),"title":"Teammate session","files":crate::history::session_files("codex",&path,Some(&f.root)).unwrap(),"deleted":false,"access":{"mode":"read"}});
    db::upsert(
        &f.db,
        "resources",
        &id,
        f.project["id"].as_str().unwrap(),
        &resource,
    )
    .unwrap();
    db::upsert(
        &f.db,
        "bindings",
        &id,
        f.project["id"].as_str().unwrap(),
        &json!({"base":resource,"nativeId":native_id,"paths":[path]}),
    )
    .unwrap();
    assert!(db::rows(&f.db, "SELECT value FROM local_resources", &[])
        .unwrap()
        .is_empty());

    crate::governance::reset(&f.db, f.project["id"].as_str().unwrap(), &json!([])).unwrap();
    assert!(f.resources().is_empty());
    assert!(db::rows(&f.db, "SELECT value FROM bindings", &[])
        .unwrap()
        .is_empty());
    assert_eq!(
        fs::read(&path).unwrap(),
        bytes,
        "native history outside the project remains intact"
    );

    let catalog = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    assert_eq!(catalog["errors"], json!([]));
    assert!(
        catalog["resources"].as_array().unwrap().is_empty(),
        "first-ever discovery must not relabel a revoked teammate session as Mine"
    );
    assert!(local_resources::resource(&f.db, &id).is_err());
    assert!(f.outbox().is_empty());
}

#[test]
fn local_library_archived_revoked_session_keeps_origin_after_cache_pruning_and_plugin_refresh() {
    let mut f = Fixture::new();
    prepare(&mut f);
    f.project["governed"] = json!(true);
    db::upsert(
        &f.db,
        "projects",
        f.project["id"].as_str().unwrap(),
        "",
        &f.project,
    )
    .unwrap();
    let path = fs::read_dir(native::codex_home().unwrap().join("sessions"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let records = native::complete_records(&fs::read(&path).unwrap()).unwrap();
    let (native_id, _, _) = native::session_info("codex", &records).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let resource = json!({"resourceId":id,"projectId":f.project["id"],"owner":uuid::Uuid::new_v4().to_string(),"updatedBy":"teammate","updatedAt":db::now(),"revision":5,"kind":"session","source":"codex","logicalPath":format!("codex/{native_id}"),"title":"Teammate session","files":crate::history::session_files("codex",&path,Some(&f.root)).unwrap(),"deleted":false,"access":{"mode":"read"}});
    db::upsert(
        &f.db,
        "resources",
        &id,
        f.project["id"].as_str().unwrap(),
        &resource,
    )
    .unwrap();
    db::upsert(
        &f.db,
        "bindings",
        &id,
        f.project["id"].as_str().unwrap(),
        &json!({"base":resource,"nativeId":native_id,"paths":[path]}),
    )
    .unwrap();
    crate::governance::reset(&f.db, f.project["id"].as_str().unwrap(), &json!([])).unwrap();
    let archived = native::codex_home().unwrap().join("archived_sessions");
    fs::create_dir(&archived).unwrap();
    let archived_path = archived.join(path.file_name().unwrap());
    fs::rename(&path, &archived_path).unwrap();
    let absent = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    assert!(absent["resources"].as_array().unwrap().is_empty());
    assert!(db::rows(&f.db, "SELECT value FROM local_resources", &[])
        .unwrap()
        .is_empty());
    assert!(indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .is_empty());
    fs::rename(&archived_path, &path).unwrap();
    let restored = indexer::discover(&f.db, &f.project, "session").unwrap();
    assert_eq!(
        restored[0]["resource"]["resourceId"], id,
        "native identity must survive pruning of every listing entry"
    );
    let restored = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    assert!(
        restored["resources"].as_array().unwrap().is_empty(),
        "unarchiving cannot turn a revoked teammate session into Mine"
    );
    assert!(f.outbox().is_empty());
}

#[test]
fn local_library_reads_saved_memory_candidates_and_selected_memory_aliases() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let memory = crate::indexer::claude_memory(&f.root).unwrap();
    fs::create_dir_all(&memory).unwrap();
    fs::write(memory.join("MEMORY.md"), "Personal learning").unwrap();
    let catalog = local_resources::catalog(&f.db, &f.project, "memory").unwrap();
    let local = catalog["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["source"] == "claude")
        .unwrap();
    let alias = uuid::Uuid::new_v5(
        &uuid::Uuid::NAMESPACE_URL,
        format!(
            "selected-memory:{}:{}",
            f.project["id"], local["resourceId"]
        )
        .as_bytes(),
    )
    .to_string();
    let mut shared = local.clone();
    shared["resourceId"] = json!(alias);
    shared["source"] = json!("shared");
    shared["logicalPath"] = json!(format!("knowledge/{alias}.md"));
    shared["revision"] = json!(4);
    shared.as_object_mut().unwrap().remove("local");
    db::upsert(
        &f.db,
        "resources",
        &alias,
        f.project["id"].as_str().unwrap(),
        &shared,
    )
    .unwrap();
    let after = local_resources::catalog(&f.db, &f.project, "memory").unwrap();
    assert!(after["resources"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["resourceId"] != local["resourceId"]));
    assert_eq!(
        local_resources::resource(&f.db, &alias).unwrap()["files"],
        shared["files"]
    );
    let candidate_id = uuid::Uuid::new_v4().to_string();
    let bytes = b"Saved private candidate";
    let candidate = json!({"resourceId":candidate_id,"kind":"memory","source":"shared","logicalPath":format!("knowledge/{candidate_id}.md"),"title":"Private candidate","files":[{"path":"content.md","hash":db::blob(bytes).unwrap(),"size":bytes.len(),"executable":false}],"deleted":false});
    let draft = json!({"id":uuid::Uuid::new_v4().to_string(),"projectId":f.project["id"],"resource":candidate,"paths":[],"status":"local","createdAt":db::now()});
    db::upsert(
        &f.db,
        "drafts",
        draft["id"].as_str().unwrap(),
        f.project["id"].as_str().unwrap(),
        &draft,
    )
    .unwrap();
    let after = local_resources::catalog(&f.db, &f.project, "memory").unwrap();
    assert!(after["resources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["resourceId"] == candidate_id));
    assert_eq!(
        commands::inspect_resource(candidate_id, "content.md".into(), None, None).unwrap()
            ["content"],
        "Saved private candidate"
    );
}

#[tokio::test]
async fn local_library_rejects_stale_account_and_service_before_discovery() {
    let mut f = Fixture::new();
    prepare(&mut f);
    db::set(
        &f.db,
        "config",
        &json!({"apiUrl":"https://library.example"}),
    )
    .unwrap();
    for (account, origin) in [
        (uuid::Uuid::new_v4().to_string(), "https://library.example"),
        (
            db::get(&f.db, "user").unwrap().as_str().unwrap().to_owned(),
            "https://other.example",
        ),
    ] {
        for refresh in [false, true] {
            assert!(local_resources::local_resource_catalog(
                f.project["id"].as_str().unwrap().into(),
                "session".into(),
                account.clone(),
                origin.into(),
                Some(refresh),
            )
            .await
            .is_err());
        }
    }
    assert!(db::rows(&f.db, "SELECT value FROM local_resources", &[])
        .unwrap()
        .is_empty());
    assert!(f.outbox().is_empty());
}

#[test]
fn plugin_discovery_preserves_incomplete_library_cache_without_previewing_stale_resources() {
    for failure in ["missing-provider", "corrupt-history"] {
        let mut f = Fixture::new();
        prepare(&mut f);
        let sessions = local_resources::catalog(&f.db, &f.project, "session").unwrap();
        let plans = local_resources::catalog(&f.db, &f.project, "plan").unwrap();
        let session_id = sessions["resources"][0]["resourceId"].as_str().unwrap();
        let plan_id = plans["resources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|resource| {
                resource["logicalPath"]
                    .as_str()
                    .is_some_and(|path| path.contains("/sessions/"))
            })
            .unwrap()["resourceId"]
            .as_str()
            .unwrap();
        let directory = native::codex_home().unwrap().join("sessions");
        if failure == "missing-provider" {
            fs::rename(&directory, f._home.path().join("missing-history")).unwrap();
        } else {
            let path = fs::read_dir(&directory)
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            fs::write(path, "Incomplete native history\n").unwrap();
        }
        assert!(
            indexer::discover(&f.db, &f.project, "session")
                .unwrap()
                .is_empty(),
            "{failure}"
        );
        let fresh_plans = indexer::discover(&f.db, &f.project, "plan").unwrap();
        assert_eq!(
            fresh_plans.len(),
            1,
            "the current file plan remains discoverable"
        );
        assert_eq!(
            fresh_plans[0]["resource"]["logicalPath"],
            "codex/files/feature.md"
        );
        for (kind, id) in [("session", session_id), ("plan", plan_id)] {
            assert!(
                crate::selective_sharing::preview(
                    &f.db,
                    &f.project,
                    &json!({"kind":kind,"resourceId":id})
                )
                .is_err(),
                "{failure}: {kind}"
            );
            assert!(
                !db::rows(
                    &f.db,
                    "SELECT value FROM local_resources WHERE id=?",
                    &[&id]
                )
                .unwrap()
                .is_empty(),
                "private reading cache must survive plugin discovery"
            );
        }
        for (kind, before) in [("session", &sessions), ("plan", &plans)] {
            let after = local_resources::catalog(&f.db, &f.project, kind).unwrap();
            assert_eq!(after["resources"], before["resources"], "{failure}: {kind}");
            assert!(!after["errors"].as_array().unwrap().is_empty());
        }
        assert!(f.outbox().is_empty());
        assert!(f.resources().is_empty());
        assert!(db::rows(&f.db, "SELECT value FROM bindings", &[])
            .unwrap()
            .is_empty());
    }
}

#[test]
fn plugin_discovery_returns_only_healthy_current_sessions_beside_incomplete_cached_history() {
    let mut f = Fixture::new();
    prepare(&mut f);
    let previous = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    let old_id = previous["resources"][0]["resourceId"].as_str().unwrap();
    let directory = native::codex_home().unwrap().join("sessions");
    let old_path = fs::read_dir(&directory)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut records = native::complete_records(&fs::read(&old_path).unwrap()).unwrap();
    let native_id = uuid::Uuid::new_v4().to_string();
    records[0]["payload"]["id"] = json!(native_id);
    let fresh_path = directory.join(format!("rollout-{native_id}.jsonl"));
    fs::write(&fresh_path, native::encode(&records)).unwrap();
    fs::write(&old_path, "Incomplete old native history\n").unwrap();
    let discovered = indexer::discover(&f.db, &f.project, "session").unwrap();
    assert_eq!(discovered.len(), 1);
    assert_eq!(discovered[0]["nativeId"], native_id);
    assert_ne!(discovered[0]["resource"]["resourceId"], old_id);
    let cached = local_resources::catalog(&f.db, &f.project, "session").unwrap();
    assert_eq!(cached["resources"].as_array().unwrap().len(), 2);
    assert!(cached["resources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|resource| resource["resourceId"] == old_id));
    assert!(!cached["errors"].as_array().unwrap().is_empty());
    fs::remove_file(old_path).unwrap();
    let complete = indexer::discover(&f.db, &f.project, "session").unwrap();
    assert_eq!(complete.len(), 1);
    assert!(
        db::rows(
            &f.db,
            "SELECT value FROM local_resources WHERE id=?",
            &[&old_id]
        )
        .unwrap()
        .is_empty(),
        "a complete scan still retires genuinely removed resources"
    );
    assert!(f.outbox().is_empty());
}
