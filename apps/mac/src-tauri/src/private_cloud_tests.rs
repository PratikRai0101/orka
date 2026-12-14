use super::*;
use crate::test_http::{read_request, respond, serve};
use crate::{local_resources, private_cloud};

struct Service {
    owner: String,
    origin: String,
    /// The signed-in account's own database on this service.
    db: rusqlite::Connection,
    listener: tokio::net::TcpListener,
}

impl Service {
    async fn start(f: &Fixture) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        db::set(&f.db, "config", &json!({"apiUrl":origin})).unwrap();
        crate::test_support::install_memory_keychain();
        let owner = db::get(&f.db, "user").unwrap().as_str().unwrap().to_owned();
        crate::auth::test_session(
            &json!({"user":{"id":owner},"access_token":"fixture","refresh_token":"fixture"}),
        )
        .unwrap();
        let db = db::open().unwrap();
        db::set(&db, "user", &json!(owner)).unwrap();
        let service = Self {
            owner,
            origin,
            db,
            listener,
        };
        service.project(&f.project);
        service
    }

    fn project(&self, project: &Value) {
        db::upsert(
            &self.db,
            "projects",
            project["id"].as_str().unwrap(),
            "",
            project,
        )
        .unwrap();
    }

    /// Answers the expected requests in order, then stops.
    fn expect(
        self,
        requests: Vec<(&'static str, Value, u16, Value)>,
    ) -> (rusqlite::Connection, tokio::task::JoinHandle<()>) {
        (self.db, tokio::spawn(serve(self.listener, requests)))
    }
}

async fn finished(server: tokio::task::JoinHandle<()>) {
    tokio::time::timeout(std::time::Duration::from_secs(10), server)
        .await
        .expect("The service is still waiting for a request")
        .unwrap();
}

fn route(route: String) -> &'static str {
    Box::leak(route.into_boxed_str())
}

fn write_plan(f: &Fixture, db: &rusqlite::Connection) -> Value {
    fs::create_dir_all(f.root.join(".codex/plans")).unwrap();
    fs::write(f.root.join(".codex/plans/feature.md"), "# File plan").unwrap();
    let catalog = local_resources::catalog(db, &f.project, "plan").unwrap();
    catalog["resources"][0].clone()
}

fn plan_body(plan: &Value) -> Value {
    json!({
        "id":plan["resourceId"],"kind":"plan","title":plan["title"],
        "content":{"text":"# File plan"},
    })
}

/// A project that shares nothing automatically, so its local items stay on
/// this Mac until someone shares them or saves them as Only me.
fn local_only() -> Fixture {
    let mut f = Fixture::new();
    f.project["sharing"] = json!({"memory":false,"skill":false,"session":false,"plan":false});
    f
}

fn capabilities(one_space: bool) -> (&'static str, Value, u16, Value) {
    (
        "GET /v2/projects/capabilities",
        Value::Null,
        200,
        json!({"oneSpace":u8::from(one_space)}),
    )
}

fn automatic_capabilities() -> (&'static str, Value, u16, Value) {
    (
        "GET /v2/projects/capabilities",
        Value::Null,
        200,
        json!({"oneSpace":1,"automaticItemCapture":1}),
    )
}

fn automatic_settings(enabled: bool, noticed: bool) -> (&'static str, Value, u16, Value) {
    (
        "GET /v2/cloud/private-cloud-settings",
        Value::Null,
        200,
        json!({
            "captureItems":enabled,"captureKinds":["skill"],
            "captureNoticeAt":noticed.then_some("2026-12-10T09:00:00Z"),
        }),
    )
}

fn write_capture_skill(f: &Fixture, content: &str) {
    let folder = f.root.join(".agents/skills/only-me");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("SKILL.md"), content).unwrap();
}

#[tokio::test]
async fn automatic_capture_never_scans_before_the_notice_and_rechecks_opt_out_before_post() {
    for noticed in [true, false] {
        let f = local_only();
        let service = Service::start(&f).await;
        write_capture_skill(
            &f,
            "---\nname: only-me\ndescription: A local skill.\n---\n\nTest",
        );
        let (owner, origin) = (service.owner.clone(), service.origin.clone());
        let mut requests = vec![automatic_capabilities(), automatic_settings(true, noticed)];
        if noticed {
            requests.push((
                "GET /v2/cloud/private-items?limit=100&cursor=",
                Value::Null,
                200,
                json!({"items":[]}),
            ));
            requests.push(automatic_settings(false, true));
        }
        let (_db, server) = service.expect(requests);
        private_cloud::capture::save_due(&owner, &origin)
            .await
            .unwrap();
        finished(server).await;
    }
}

#[tokio::test]
async fn automatic_capture_stops_before_post_when_a_skill_contains_a_credential() {
    let f = local_only();
    let service = Service::start(&f).await;
    let token = format!("ghp_{}", "x".repeat(30));
    write_capture_skill(
        &f,
        &format!("---\nname: only-me\ndescription: A local skill.\n---\n\n{token}"),
    );
    let (owner, origin) = (service.owner.clone(), service.origin.clone());
    let (_db, server) = service.expect(vec![
        automatic_capabilities(),
        automatic_settings(true, true),
        (
            "GET /v2/cloud/private-items?limit=100&cursor=",
            Value::Null,
            200,
            json!({"items":[]}),
        ),
    ]);
    private_cloud::capture::save_due(&owner, &origin)
        .await
        .unwrap();
    finished(server).await;
}

#[tokio::test]
async fn automatic_capture_posts_an_owned_project_item_once_in_the_interval() {
    let f = local_only();
    let service = Service::start(&f).await;
    let content = "---\nname: only-me\ndescription: A local skill.\n---\n\nTest";
    write_capture_skill(&f, content);
    let (owner, origin) = (service.owner.clone(), service.origin.clone());
    let project = f.project["id"].clone();
    let (listener, db) = (service.listener, service.db);
    let server = tokio::spawn(async move {
        for (path, body, status, answer) in [
            automatic_capabilities(),
            automatic_settings(true, true),
            (
                "GET /v2/cloud/private-items?limit=100&cursor=",
                Value::Null,
                200,
                json!({"items":[]}),
            ),
            automatic_settings(true, true),
        ] {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = tokio::io::BufReader::new(socket);
            let (line, actual) = read_request(&mut socket).await;
            assert_eq!(line, path);
            assert_eq!(actual, body);
            respond(socket, status, &answer).await;
        }
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = tokio::io::BufReader::new(socket);
        let (route, body) = read_request(&mut socket).await;
        assert_eq!(route, "POST /v2/cloud/private-items?metadata=1&automatic=1");
        assert_eq!(body["projectId"], project);
        assert_eq!(body["kind"], "skill");
        assert_eq!(body["expectedRevision"], 0);
        assert_eq!(body["content"]["files"][0]["content"], content);
        let item = body["id"].clone();
        respond(
            socket,
            200,
            &json!({"id":item,"projectId":project,"revision":1}),
        )
        .await;
        item
    });
    private_cloud::capture::save_due(&owner, &origin)
        .await
        .unwrap();
    let id = tokio::time::timeout(std::time::Duration::from_secs(10), server)
        .await
        .expect("Capture did not post its owned skill")
        .unwrap();
    assert_eq!(private_cloud::saved(&db).unwrap(), json!([id]));
    private_cloud::capture::save_due(&owner, &origin)
        .await
        .unwrap();
}

#[tokio::test]
async fn automatic_capture_recovers_a_saved_item_after_losing_the_response() {
    for (file_changed, remote_changed, enabled) in [
        (false, false, true),
        (true, false, true),
        (true, true, true),
        (false, false, false),
    ] {
        let f = local_only();
        let service = Service::start(&f).await;
        let original = "---\nname: only-me\ndescription: A local skill.\n---\n\nOriginal";
        let updated = "---\nname: only-me\ndescription: A local skill.\n---\n\nUpdated";
        write_capture_skill(&f, original);
        let (owner, origin) = (service.owner.clone(), service.origin.clone());
        let project = f.project["id"].clone();
        let (listener, db) = (service.listener, service.db);
        let server = tokio::spawn(async move {
            async fn answer(
                listener: &tokio::net::TcpListener,
                (path, body, status, response): (&str, Value, u16, Value),
            ) {
                let mut socket = tokio::io::BufReader::new(listener.accept().await.unwrap().0);
                let (line, actual) = read_request(&mut socket).await;
                assert_eq!(line, path);
                assert_eq!(actual, body);
                respond(socket, status, &response).await;
            }

            const LIST: &str = "GET /v2/cloud/private-items?limit=100&cursor=";
            const SAVE: &str = "POST /v2/cloud/private-items?metadata=1&automatic=1";
            for request in [
                automatic_capabilities(),
                automatic_settings(true, true),
                (LIST, Value::Null, 200, json!({"items":[]})),
                automatic_settings(true, true),
            ] {
                answer(&listener, request).await;
            }
            let mut socket = tokio::io::BufReader::new(listener.accept().await.unwrap().0);
            let (line, first) = read_request(&mut socket).await;
            assert_eq!(line, SAVE);
            assert_eq!(first["expectedRevision"], 0);
            assert_eq!(first["content"]["files"][0]["content"], original);
            let id = first["id"].clone();
            let metadata = json!({"id":id,"projectId":project,"revision":1});
            // The service committed the item and lost its response.
            drop(socket);

            answer(&listener, automatic_capabilities()).await;
            answer(&listener, automatic_settings(enabled, true)).await;
            if !enabled {
                return id;
            }
            answer(
                &listener,
                (LIST, Value::Null, 200, json!({"items":[metadata]})),
            )
            .await;
            answer(&listener, automatic_settings(true, true)).await;
            if file_changed {
                let mut item = metadata.clone();
                item["title"] = first["title"].clone();
                item["kind"] = first["kind"].clone();
                item["content"] = first["content"].clone();
                item["content"]["files"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("executable");
                if remote_changed {
                    item["title"] = json!("Independent update");
                }
                let path = format!(
                    "GET /v2/cloud/private-items/{}?expectedRevision=1",
                    id.as_str().unwrap()
                );
                answer(&listener, (&path, Value::Null, 200, item)).await;
                if remote_changed {
                    return id;
                }
            }
            let mut socket = tokio::io::BufReader::new(listener.accept().await.unwrap().0);
            let (line, replay) = read_request(&mut socket).await;
            assert_eq!(line, SAVE);
            if file_changed {
                assert_eq!(replay["expectedRevision"], 1);
                assert_eq!(replay["id"], id);
                assert_eq!(replay["projectId"], project);
                assert_eq!(replay["content"]["files"][0]["content"], updated);
            } else {
                assert_eq!(replay, first);
            }
            let revision = if file_changed { 2 } else { 1 };
            respond(
                socket,
                200,
                &json!({"id":id,"projectId":project,"revision":revision}),
            )
            .await;
            id
        });

        let error = private_cloud::capture::save_due(&owner, &origin)
            .await
            .unwrap_err();
        assert!(crate::sync::temporary_service_failure(&error), "{error}");
        assert_eq!(private_cloud::saved(&db).unwrap(), json!([]));
        let scope = db::digest(json!([owner, origin]).to_string().as_bytes());
        db::set(&db, &format!("private-capture-cycle:{scope}"), &json!(0)).unwrap();
        if file_changed {
            write_capture_skill(&f, updated);
        }
        private_cloud::capture::save_due(&owner, &origin)
            .await
            .unwrap();
        let id = tokio::time::timeout(std::time::Duration::from_secs(10), server)
            .await
            .unwrap()
            .unwrap();
        let recovered = enabled && !remote_changed;
        assert_eq!(
            private_cloud::saved(&db).unwrap(),
            if recovered { json!([id]) } else { json!([]) }
        );
        let key = format!(
            "private-capture:{scope}:{}:{}",
            f.project["id"].as_str().unwrap(),
            id.as_str().unwrap()
        );
        let recorded = db::get(&db, &key).unwrap();
        assert_eq!(recorded["pending"].is_null(), recovered);
        if recovered {
            assert_eq!(recorded["revision"], if file_changed { 2 } else { 1 });
        }
    }
}

#[tokio::test]
async fn an_only_me_save_names_its_project_when_the_service_files_items() {
    for one_space in [true, false] {
        let f = local_only();
        let service = Service::start(&f).await;
        let plan = write_plan(&f, &service.db);
        let id = plan["resourceId"].as_str().unwrap();
        let mut input = json!({
            "accountId":service.owner,"serviceOrigin":service.origin,
            "projectId":f.project["id"],"resourceId":id,
        });
        let mut body = plan_body(&plan);
        body["expectedRevision"] = json!(0);
        if one_space {
            body["projectId"] = f.project["id"].clone();
        }
        let (db, server) = service.expect(vec![
            (
                route(format!("GET /v2/cloud/private-items/{id}?metadata=1")),
                Value::Null,
                404,
                json!({"error":"Private cloud item not found"}),
            ),
            capabilities(one_space),
            (
                "POST /v2/cloud/private-items?metadata=1",
                body,
                200,
                json!({"id":id,"revision":1}),
            ),
        ]);
        let preview = private_cloud::run("preview-private-cloud", &input)
            .await
            .unwrap();
        assert_eq!(preview["saved"], false);
        input["snapshotHash"] = preview["snapshotHash"].clone();
        input["expectedRevision"] = preview["expectedRevision"].clone();
        let saved = private_cloud::run("save-private-cloud", &input)
            .await
            .unwrap();
        finished(server).await;
        assert_eq!(saved, json!({"id":id,"revision":1}));
        // The Library shows the item as Only me before the next sync lists it.
        assert_eq!(private_cloud::saved(&db).unwrap(), json!([id]));
    }
}

#[tokio::test]
async fn a_refused_save_reads_in_plain_words() {
    for (response, words) in [
        (
            json!({"error":"The project owner turned off Only me saving for this project","code":"private_saving_disabled"}),
            "The project owner turned off Only me saving for this project",
        ),
        (
            json!({"error":"Project access denied","code":"not_member"}),
            "You’re no longer a member of this project.",
        ),
        (
            json!({"error":"Project access denied","code":"project_archived"}),
            "This project was archived.",
        ),
    ] {
        let f = local_only();
        let service = Service::start(&f).await;
        let plan = write_plan(&f, &service.db);
        let mut body = plan_body(&plan);
        let input = json!({
            "accountId":service.owner,"serviceOrigin":service.origin,
            "projectId":f.project["id"],"resourceId":plan["resourceId"],"expectedRevision":0,
            "snapshotHash":db::digest(&serde_json::to_vec(&body).unwrap()),
        });
        body["expectedRevision"] = json!(0);
        body["projectId"] = f.project["id"].clone();
        let (db, server) = service.expect(vec![
            capabilities(true),
            (
                "POST /v2/cloud/private-items?metadata=1",
                body,
                403,
                response,
            ),
        ]);
        let error = private_cloud::run("save-private-cloud", &input)
            .await
            .unwrap_err();
        finished(server).await;
        assert_eq!(error, words);
        assert_eq!(private_cloud::saved(&db).unwrap(), json!([]));
        let id = f.project["id"].as_str().unwrap();
        let project = db::rows(&db, "SELECT value FROM projects WHERE id=?", &[&id]).unwrap();
        let switched_off = words.starts_with("The project owner");
        assert_eq!(project[0]["privateSaving"] == false, switched_off);
    }
}

#[tokio::test]
async fn an_unanswered_capability_check_stops_the_save() {
    let f = local_only();
    let service = Service::start(&f).await;
    let plan = write_plan(&f, &service.db);
    let body = plan_body(&plan);
    let input = json!({
        "accountId":service.owner,"serviceOrigin":service.origin,
        "projectId":f.project["id"],"resourceId":plan["resourceId"],"expectedRevision":0,
        "snapshotHash":db::digest(&serde_json::to_vec(&body).unwrap()),
    });
    // Without the check the item would go out with no project, past the Owner switch.
    let (db, server) = service.expect(vec![(
        "GET /v2/projects/capabilities",
        Value::Null,
        503,
        json!({"error":"Unavailable"}),
    )]);
    let error = private_cloud::run("save-private-cloud", &input)
        .await
        .unwrap_err();
    finished(server).await;
    assert!(error.starts_with("503:"), "{error}");
    assert_eq!(private_cloud::saved(&db).unwrap(), json!([]));
}

#[tokio::test]
async fn sync_files_earlier_items_and_lists_only_me_items_for_the_library() {
    let f = Fixture::new();
    let service = Service::start(&f).await;
    let project = f.project["id"].as_str().unwrap();
    let [here, filed, elsewhere, archived, twice, other, closed] =
        std::array::from_fn(|_| uuid::Uuid::new_v4().to_string());
    service.project(&json!({"id":other}));
    service.project(&json!({"id":closed,"archivedAt":"2026-12-01T00:00:00Z"}));
    for (table, id, holder) in [
        ("local_resources", &here, project),
        ("local_resources", &filed, project),
        ("local_resources", &archived, closed.as_str()),
        ("local_resources", &twice, project),
        ("resources", &twice, other.as_str()),
    ] {
        db::upsert(&service.db, table, id, holder, &json!({})).unwrap();
    }
    let item = |id: &str, project: Value| json!({"id":id,"kind":"plan","projectId":project});
    let (owner, origin) = (service.owner.clone(), service.origin.clone());
    let (db, server) = service.expect(vec![
        (
            "GET /v2/cloud/private-items?limit=100&cursor=",
            Value::Null,
            200,
            json!({"items":[
                item(&here, Value::Null),
                item(&filed, json!(other)),
                item(&elsewhere, Value::Null),
                item(&archived, Value::Null),
                item(&twice, Value::Null),
            ]}),
        ),
        (
            "POST /v2/cloud/private-items/projects",
            json!({"projectId":project,"ids":[here]}),
            200,
            json!({"projectId":project,"updated":1}),
        ),
    ]);
    // An earlier service is asked for nothing. A request here would fail the next one.
    private_cloud::reconcile(&db, &capabilities(false).3, &owner, &origin)
        .await
        .unwrap();
    assert_eq!(private_cloud::saved(&db).unwrap(), json!([]));
    let files_items = capabilities(true).3;
    private_cloud::reconcile(&db, &files_items, &owner, &origin)
        .await
        .unwrap();
    finished(server).await;
    let mut listed = [here, filed, elsewhere, archived, twice];
    listed.sort();
    assert_eq!(private_cloud::saved(&db).unwrap(), json!(listed));
    // The list is reused between syncs. The service is gone, so a request would fail.
    private_cloud::reconcile(&db, &files_items, &owner, &origin)
        .await
        .unwrap();
    // Another account on this Mac starts with no Only me items.
    db::set(&db, "user", &json!(uuid::Uuid::new_v4().to_string())).unwrap();
    assert_eq!(private_cloud::saved(&db).unwrap(), json!([]));
}

#[tokio::test]
async fn save_all_leaves_team_items_and_switched_off_projects_alone() {
    for (switched_off, publisher) in [(false, None), (false, Some("teammate")), (true, None)] {
        let mut f = Fixture::new();
        f.project["sharing"] = json!({"plan":true});
        if switched_off {
            f.project["privateSaving"] = json!(false);
        }
        let service = Service::start(&f).await;
        write_plan(&f, &service.db);
        if !switched_off {
            // The team already has the plan, published here or by a teammate.
            indexer::scan(&service.db, &f.project).unwrap();
            for mut plan in db::rows(&service.db, "SELECT value FROM resources", &[]).unwrap() {
                plan["revision"] = json!(1);
                if let Some(publisher) = publisher {
                    plan["owner"] = json!(publisher);
                }
                let id = plan["resourceId"].as_str().unwrap();
                let project = f.project["id"].as_str().unwrap();
                db::upsert(&service.db, "resources", id, project, &plan).unwrap();
            }
            service.db.execute("DELETE FROM outbox", []).unwrap();
        }
        let (owner, origin) = (service.owner.clone(), service.origin.clone());
        let (_db, server) = service.expect(vec![
            (
                "GET /v2/cloud/private-items?limit=100&cursor=",
                Value::Null,
                200,
                json!({"items":[]}),
            ),
            capabilities(true),
            (
                "GET /v2/cloud/session-preferences",
                Value::Null,
                200,
                json!({"includeToolCalls":false}),
            ),
        ]);
        let result = private_cloud::bulk_command("save-all-private-cloud", &owner, &origin, None)
            .await
            .unwrap();
        finished(server).await;
        assert_eq!(result["saved"], 0);
        assert_eq!(result["failed"], 0);
        assert_eq!(result["skipped"], u8::from(!switched_off));
    }
}

#[tokio::test]
async fn the_owner_switch_reaches_this_mac_before_the_next_sync() {
    let f = Fixture::new();
    let service = Service::start(&f).await;
    let project = f.project["id"].as_str().unwrap();
    let (db, server) = service.expect(vec![(
        "POST /v2/governance/action",
        json!({"action":"private-saving","input":{"projectId":project,"enabled":false}}),
        200,
        json!({"privateSaving":false}),
    )]);
    let result = crate::governance::governance_command(
        "private-saving".into(),
        json!({"projectId":project,"enabled":false}),
    )
    .await
    .unwrap();
    finished(server).await;
    assert_eq!(result, json!({"privateSaving":false}));
    let saved = db::rows(&db, "SELECT value FROM projects WHERE id=?", &[&project]).unwrap();
    assert_eq!(saved[0]["privateSaving"], false);
    assert_eq!(saved[0]["name"], f.project["name"]);
}

#[tokio::test]
async fn only_the_kinds_chosen_for_a_project_are_saved_without_asking() {
    for (kinds, saves) in [
        (vec![], false),
        (vec!["skill"], false),
        (vec!["plan"], true),
    ] {
        let f = local_only();
        let service = Service::start(&f).await;
        let plan = write_plan(&f, &service.db);
        let id = plan["resourceId"].as_str().unwrap().to_owned();
        let mut body = plan_body(&plan);
        body["projectId"] = f.project["id"].clone();
        private_cloud::choose(&service.db, f.project["id"].as_str().unwrap(), &kinds).unwrap();
        let (owner, origin) = (service.owner.clone(), service.origin.clone());
        let mut expected = vec![];
        if !kinds.is_empty() {
            expected.extend([
                (
                    "GET /v2/cloud/private-items?limit=100&cursor=",
                    Value::Null,
                    200,
                    json!({"items":[]}),
                ),
                capabilities(true),
                (
                    "GET /v2/cloud/session-preferences",
                    Value::Null,
                    200,
                    json!({"includeToolCalls":false}),
                ),
            ]);
        }
        if saves {
            expected.push((
                "POST /v2/cloud/private-items?metadata=1",
                body,
                200,
                json!({"id":id,"revision":1}),
            ));
        }
        let (db, server) = service.expect(expected);
        private_cloud::save_onboarding_choices(
            &owner,
            &origin,
            &[f.project["id"].as_str().unwrap()],
        )
        .await
        .unwrap();
        finished(server).await;
        assert_eq!(
            private_cloud::saved(&db).unwrap(),
            if saves { json!([id]) } else { json!([]) },
            "{kinds:?}"
        );
    }
}

#[tokio::test]
async fn save_all_saves_local_items_under_their_project() {
    let f = local_only();
    let service = Service::start(&f).await;
    let plan = write_plan(&f, &service.db);
    let id = plan["resourceId"].as_str().unwrap().to_owned();
    let mut body = plan_body(&plan);
    body["projectId"] = f.project["id"].clone();
    let (owner, origin) = (service.owner.clone(), service.origin.clone());
    let (db, server) = service.expect(vec![
        (
            "GET /v2/cloud/private-items?limit=100&cursor=",
            Value::Null,
            200,
            json!({"items":[]}),
        ),
        capabilities(true),
        (
            "GET /v2/cloud/session-preferences",
            Value::Null,
            200,
            json!({"includeToolCalls":false}),
        ),
        (
            "POST /v2/cloud/private-items?metadata=1",
            body,
            200,
            json!({"id":id,"revision":1}),
        ),
    ]);
    let result = private_cloud::bulk_command("save-all-private-cloud", &owner, &origin, None)
        .await
        .unwrap();
    finished(server).await;
    assert_eq!(
        result,
        json!({"saved":1,"skipped":0,"failed":0,"scanErrors":0})
    );
    assert_eq!(private_cloud::saved(&db).unwrap(), json!([id]));
}

#[tokio::test]
async fn an_item_waiting_to_be_shared_stays_out_of_only_me() {
    let mut f = Fixture::new();
    f.project["sharing"] = json!({"plan":true});
    let service = Service::start(&f).await;
    let plan = write_plan(&f, &service.db);
    let id = plan["resourceId"].as_str().unwrap().to_owned();
    // The project shares plans automatically, so the scan queues this one.
    indexer::scan(&service.db, &f.project).unwrap();
    let input = json!({
        "accountId":service.owner,"serviceOrigin":service.origin,
        "projectId":f.project["id"],"resourceId":id,
    });
    let (owner, origin) = (service.owner.clone(), service.origin.clone());
    let (db, server) = service.expect(vec![
        (
            "GET /v2/cloud/private-items?limit=100&cursor=",
            Value::Null,
            200,
            json!({"items":[]}),
        ),
        capabilities(true),
        (
            "GET /v2/cloud/session-preferences",
            Value::Null,
            200,
            json!({"includeToolCalls":false}),
        ),
        (
            route(format!("GET /v2/cloud/private-items/{id}?metadata=1")),
            Value::Null,
            404,
            json!({"error":"Not found"}),
        ),
    ]);
    // The next sync publishes the plan for the first time, and the team's copy
    // would then replace an Only me copy, or a private copy, saved now.
    let refused = private_cloud::run("preview-private-cloud", &input)
        .await
        .unwrap_err();
    assert!(refused.contains("waiting to be shared"), "{refused}");
    let result = private_cloud::bulk_command("save-all-private-cloud", &owner, &origin, None)
        .await
        .unwrap();
    assert_eq!(
        result,
        json!({"saved":0,"skipped":1,"failed":0,"scanErrors":0})
    );
    // An upload that failed for good no longer waits. A draft held for
    // automatic sharing does.
    db.execute("UPDATE outbox SET error='413: Too large'", [])
        .unwrap();
    let project = f.project["id"].as_str().unwrap();
    let draft =
        json!({"id":"draft","status":"local","automaticSharing":true,"resource":{"resourceId":id}});
    db::upsert(&db, "drafts", "draft", project, &draft).unwrap();
    let refused = private_cloud::run("preview-private-cloud", &input)
        .await
        .unwrap_err();
    assert!(refused.contains("waiting to be shared"), "{refused}");
    // With nothing waiting, sharing plans automatically doesn't stop the save.
    db.execute("DELETE FROM drafts", []).unwrap();
    let preview = private_cloud::run("preview-private-cloud", &input)
        .await
        .unwrap();
    finished(server).await;
    assert_eq!(preview["saved"], false);
}

#[test]
fn automatic_sharing_leaves_an_unshared_only_me_item_on_this_mac() {
    let f = Fixture::new();
    let origin = "https://orka.example";
    db::set(&f.db, "config", &json!({"apiUrl":origin})).unwrap();
    let owner = db::get(&f.db, "user").unwrap();
    let plan = write_plan(&f, &f.db);
    let id = plan["resourceId"].as_str().unwrap();
    let only_me = |ids: Value| {
        let listing = json!({"scope":[owner, origin],"ids":ids});
        db::set(&f.db, "privateItems", &listing).unwrap();
    };
    let queued = || db::rows(&f.db, "SELECT value FROM outbox", &[]).unwrap();
    // The project shares plans automatically, but this one is kept as Only me.
    only_me(json!([id]));
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(queued(), Vec::<Value>::new());
    only_me(json!([]));
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(queued().len(), 1);
    // Once the team has it, a private copy doesn't hold back its changes.
    let mut binding = indexer::binding(&f.db, id).unwrap();
    binding["base"]["revision"] = json!(1);
    let project = f.project["id"].as_str().unwrap();
    db::upsert(&f.db, "bindings", id, project, &binding).unwrap();
    f.db.execute("DELETE FROM outbox", []).unwrap();
    only_me(json!([id]));
    fs::write(
        f.root.join(".codex/plans/feature.md"),
        "# File plan, revised",
    )
    .unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let queued = queued();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0]["baseRevision"], 1);
}

#[test]
fn what_keeps_an_item_waiting_to_be_shared() {
    let f = Fixture::new();
    let plan = write_plan(&f, &f.db);
    let id = plan["resourceId"].as_str().unwrap();
    let project = f.project["id"].as_str().unwrap();
    let waiting = || private_cloud::waiting_to_share(&f.db, &f.project, &plan).unwrap();
    assert!(!waiting());
    // The project shares plans automatically, so the scan queues this one.
    indexer::scan(&f.db, &f.project).unwrap();
    for (error, waits) in [
        (None, true),
        // Sync sends these again.
        (Some("401: Session expired"), true),
        (Some("429: Too many requests"), true),
        (Some(crate::memory_upload_review::LOCAL_REVIEW), true),
        (Some("413: Too large"), false),
    ] {
        f.db.execute("UPDATE outbox SET error=?", [error]).unwrap();
        assert_eq!(waiting(), waits, "{error:?}");
    }
    // With the upload failed for good, a draft can still be on its way.
    for (draft, waits) in [
        (json!({"status":"local","automaticSharing":true}), true),
        (json!({"status":"local","memoryUploadReview":true}), true),
        (json!({"status":"proposed"}), true),
        // Its upload is the one that failed.
        (
            json!({"status":"local","automaticSharing":true,"submission":{"id":"sent"}}),
            false,
        ),
        (json!({"status":"dismissed"}), false),
    ] {
        let mut draft = draft;
        draft["resource"] = json!({"resourceId":id});
        db::upsert(&f.db, "drafts", "draft", project, &draft).unwrap();
        assert_eq!(waiting(), waits, "{draft}");
    }
    // So can a request from Share with team… waiting for the Owner, as the last
    // sync listed it. A teammate's request for the same item doesn't count.
    let user = db::get(&f.db, "user").unwrap();
    for (request, waits) in [
        (json!({"status":"pending","author":user}), true),
        (json!({"status":"pending","author":"teammate"}), false),
        (json!({"status":"rejected","author":user}), false),
    ] {
        let mut request = request;
        request["resourceId"] = json!(id);
        db::set(&f.db, &format!("requests:{project}"), &json!([request])).unwrap();
        assert_eq!(waiting(), waits, "{request}");
    }
    // Once the team holds this account's plan, a queued update doesn't hold back
    // a private copy. A teammate's item under the same ID doesn't count.
    f.db.execute("UPDATE outbox SET error=NULL", []).unwrap();
    let publish = |owner: &str| {
        f.db.execute(
            "UPDATE resources SET value=json_set(value,'$.revision',1,'$.owner',?1) WHERE id=?2",
            [owner, id],
        )
        .unwrap();
    };
    publish("teammate");
    assert!(waiting());
    publish(db::get(&f.db, "user").unwrap().as_str().unwrap());
    assert!(!waiting());
}

#[test]
fn a_memory_published_under_another_id_keeps_reaching_the_team() {
    let mut f = Fixture::new();
    let project = f.project["id"].as_str().unwrap().to_owned();
    f.project["governed"] = json!(true);
    f.project["sharing"] = json!({"memory":true});
    db::upsert(&f.db, "projects", &project, "", &f.project).unwrap();
    let access = json!({"create":"owner"});
    let governance = json!({"owner":true,"access":{"memory":access,"instructions":access}});
    db::set(&f.db, &format!("governance:{project}"), &governance).unwrap();
    let origin = "https://orka.example";
    db::set(&f.db, "config", &json!({"apiUrl":origin})).unwrap();
    let owner = db::get(&f.db, "user").unwrap();
    let directory = indexer::claude_memory(&f.root).unwrap();
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("MEMORY.md"), "Original learning\n").unwrap();
    let queued = || {
        db::rows(&f.db, "SELECT json_object('id',id,'project',project,'path',path,'value',json(value)) FROM outbox", &[])
            .unwrap()
    };
    // An Owner's memory reaches the team under the ID it is published as.
    indexer::scan(&f.db, &f.project).unwrap();
    let first = queued().remove(0);
    let memory = db::rows(&f.db, "SELECT value FROM drafts", &[]).unwrap()[0]["resource"].clone();
    let mut published = first["value"]["resource"].clone();
    assert_ne!(published["resourceId"], memory["resourceId"]);
    let waiting = || private_cloud::waiting_to_share(&f.db, &f.project, &memory).unwrap();
    assert!(waiting());
    published["projectId"] = json!(project);
    published["revision"] = json!(1);
    published["owner"] = owner.clone();
    published["updatedBy"] = owner.clone();
    let receipt = json!({"event":{"resource":published,"conflicts":[]}});
    crate::context_sharing::complete(&f.db, &first, &receipt).unwrap();
    f.db.execute("DELETE FROM outbox", []).unwrap();
    assert!(!waiting());
    // Saved as Only me too, the memory still sends its edits to the team's copy.
    let listing = json!({"scope":[owner, origin],"ids":[memory["resourceId"]]});
    db::set(&f.db, "privateItems", &listing).unwrap();
    fs::write(directory.join("MEMORY.md"), "Updated learning\n").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    let update = queued().remove(0);
    assert_eq!(
        update["value"]["resource"]["resourceId"],
        published["resourceId"]
    );
    assert_eq!(update["value"]["baseRevision"], 1);
    assert!(!waiting());
}

#[test]
fn another_copy_under_a_memory_s_published_id_keeps_it_only_me() {
    for governed in [false, true] {
        let mut f = Fixture::new();
        let project = f.project["id"].as_str().unwrap().to_owned();
        f.project["sharing"] = json!({"memory":true});
        if governed {
            f.project["governed"] = json!(true);
            let access = json!({"create":"owner"});
            let governance = json!({"owner":true,"access":{"memory":access,"instructions":access}});
            db::set(&f.db, &format!("governance:{project}"), &governance).unwrap();
        }
        db::upsert(&f.db, "projects", &project, "", &f.project).unwrap();
        let origin = "https://orka.example";
        db::set(&f.db, "config", &json!({"apiUrl":origin})).unwrap();
        let user = db::get(&f.db, "user").unwrap();
        let directory = indexer::claude_memory(&f.root).unwrap();
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("MEMORY.md"), "Kept to myself\n").unwrap();
        let catalog = local_resources::catalog(&f.db, &f.project, "memory").unwrap();
        let memory = catalog["resources"][0].clone();
        let published = crate::context_sharing::publication_id(&f.db, &project, &memory).unwrap();
        assert_ne!(memory["resourceId"], published);
        // Without governance, Share with team… published this account's memory
        // under that ID, but automatic sharing writes to the memory's own ID. In
        // a governed project, a teammate's memory holds the same ID.
        let owner = if governed {
            json!("teammate")
        } else {
            user.clone()
        };
        let team = json!({"resourceId":published,"projectId":project,"kind":"memory","source":"shared","revision":1,"owner":owner});
        db::upsert(&f.db, "resources", &published, &project, &team).unwrap();
        let listing = json!({"scope":[user, origin],"ids":[memory["resourceId"]]});
        db::set(&f.db, "privateItems", &listing).unwrap();
        indexer::scan(&f.db, &f.project).unwrap();
        let queued = db::rows(&f.db, "SELECT value FROM outbox", &[]).unwrap();
        assert_eq!(queued, Vec::<Value>::new(), "governed: {governed}");
        // This account's own upload under that ID is still on its way.
        let upload = json!({"id":"queued","projectId":project,"resource":{"resourceId":published,"kind":"memory"}});
        indexer::queue(&f.db, &project, "/v2/sync/push", &upload).unwrap();
        assert!(
            private_cloud::waiting_to_share(&f.db, &f.project, &memory).unwrap(),
            "governed: {governed}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn save_all_lists_each_item_as_soon_as_it_is_saved() {
    let f = local_only();
    let service = Service::start(&f).await;
    fs::create_dir_all(f.root.join(".codex/plans")).unwrap();
    fs::write(f.root.join(".codex/plans/second.md"), "# Second plan").unwrap();
    write_plan(&f, &service.db);
    let catalog = local_resources::catalog(&service.db, &f.project, "plan").unwrap();
    // Save all takes items in ID order.
    let mut ids: Vec<String> = catalog["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|plan| plan["resourceId"].as_str().unwrap().to_owned())
        .collect();
    ids.sort();
    let (arrived, second_save) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    let saved = ids.clone();
    let listener = service.listener;
    let server = tokio::spawn(async move {
        let mut hold = Some((arrived, released));
        let mut saves = saved.iter();
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = tokio::io::BufReader::new(socket);
            let (route, _) = read_request(&mut socket).await;
            let answer = match route.as_str() {
                "GET /v2/projects/capabilities" => json!({"oneSpace":1}),
                "GET /v2/cloud/session-preferences" => json!({"includeToolCalls":false}),
                "POST /v2/cloud/private-items?metadata=1" => {
                    let id = saves.next().unwrap();
                    if id == &saved[1] {
                        let (arrived, released) = hold.take().unwrap();
                        arrived.send(()).unwrap();
                        released.await.unwrap();
                    }
                    json!({"id":id,"revision":1})
                }
                _ => json!({"items":[]}),
            };
            respond(socket, 200, &answer).await;
        }
    });
    let (owner, origin) = (service.owner.clone(), service.origin.clone());
    let bulk = private_cloud::bulk_command("save-all-private-cloud", &owner, &origin, None);
    tokio::pin!(bulk);
    tokio::select! {
        result = &mut bulk => panic!("Save all ended before the second save: {result:?}"),
        arrived = second_save => arrived.unwrap(),
    }
    // A sync while the second plan saves leaves the first one out.
    let db = db::open().unwrap();
    assert!(private_cloud::kept_only_me(&db, &ids[0]).unwrap());
    release.send(()).unwrap();
    let result = bulk.await;
    server.abort();
    assert_eq!(
        result.unwrap(),
        json!({"saved":2,"skipped":0,"failed":0,"scanErrors":0})
    );
}

#[tokio::test]
async fn save_all_learns_the_owner_switch_from_a_refusal() {
    let f = local_only();
    let service = Service::start(&f).await;
    fs::create_dir_all(f.root.join(".codex/plans")).unwrap();
    fs::write(f.root.join(".codex/plans/second.md"), "# Second plan").unwrap();
    write_plan(&f, &service.db);
    let catalog = local_resources::catalog(&service.db, &f.project, "plan").unwrap();
    // Save all takes items in ID order, so the first one asks the service.
    let first = catalog["resources"]
        .as_array()
        .unwrap()
        .iter()
        .min_by_key(|plan| plan["resourceId"].as_str().unwrap().to_owned())
        .unwrap();
    let text = if first["title"] == "Second plan" {
        "# Second plan"
    } else {
        "# File plan"
    };
    let body = json!({
        "id":first["resourceId"],"kind":"plan","title":first["title"],
        "content":{"text":text},"projectId":f.project["id"],
    });
    // Another project, listed after this one, still takes Only me saves.
    let other_root = f.root.with_file_name("other");
    fs::create_dir_all(other_root.join(".codex/plans")).unwrap();
    fs::write(other_root.join(".codex/plans/other.md"), "# Other plan").unwrap();
    let other = json!({
        "id":"ffffffff-ffff-4fff-bfff-ffffffffffff","name":"other",
        "path":other_root.canonicalize().unwrap(),"sharing":f.project["sharing"],
    });
    service.project(&other);
    let other_plan =
        local_resources::catalog(&service.db, &other, "plan").unwrap()["resources"][0].clone();
    let other_id = other_plan["resourceId"].as_str().unwrap().to_owned();
    let other_body = json!({
        "id":other_id,"kind":"plan","title":other_plan["title"],
        "content":{"text":"# Other plan"},"projectId":other["id"],
    });
    let (owner, origin) = (service.owner.clone(), service.origin.clone());
    let (db, server) = service.expect(vec![
        (
            "GET /v2/cloud/private-items?limit=100&cursor=",
            Value::Null,
            200,
            json!({"items":[]}),
        ),
        capabilities(true),
        (
            "GET /v2/cloud/session-preferences",
            Value::Null,
            200,
            json!({"includeToolCalls":false}),
        ),
        (
            "POST /v2/cloud/private-items?metadata=1",
            body,
            403,
            json!({"error":"The project owner turned off Only me saving for this project","code":"private_saving_disabled"}),
        ),
        (
            "POST /v2/cloud/private-items?metadata=1",
            other_body,
            200,
            json!({"id":other_id,"revision":1}),
        ),
    ]);
    let result = private_cloud::bulk_command("save-all-private-cloud", &owner, &origin, None)
        .await
        .unwrap();
    finished(server).await;
    assert_eq!(
        result,
        json!({"saved":1,"skipped":2,"failed":0,"scanErrors":0})
    );
    let saving = |id: &Value| {
        let id = id.as_str().unwrap();
        let project = db::rows(&db, "SELECT value FROM projects WHERE id=?", &[&id]).unwrap();
        project[0]["privateSaving"].clone()
    };
    assert_eq!(saving(&f.project["id"]), false);
    assert_eq!(saving(&other["id"]), Value::Null);
}

type Answer = std::sync::Arc<dyn Fn(&str) -> Value + Send + Sync>;
type Hold = (
    &'static str,
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
);

/// Answers each request by its route, as a whole sync pass needs. The first
/// request starting with the held route says it arrived, then waits.
async fn serve_routes(listener: tokio::net::TcpListener, answer: Answer, hold: Option<Hold>) {
    let hold = std::sync::Arc::new(tokio::sync::Mutex::new(hold));
    loop {
        let (socket, _) = listener.accept().await.unwrap();
        let (answer, hold) = (answer.clone(), hold.clone());
        tokio::spawn(async move {
            let mut socket = tokio::io::BufReader::new(socket);
            let (route, _) = read_request(&mut socket).await;
            let mut slot = hold.lock().await;
            let held = slot
                .as_ref()
                .is_some_and(|(prefix, ..)| route.starts_with(prefix));
            let waiting = if held { slot.take() } else { None };
            drop(slot);
            if let Some((_, arrived, release)) = waiting {
                arrived.send(()).unwrap();
                release.await.unwrap();
            }
            respond(socket, 200, &answer(&route)).await;
        });
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sync_pass_lists_only_me_items_for_the_library() {
    let f = Fixture::new();
    let service = Service::start(&f).await;
    let id = uuid::Uuid::new_v4().to_string();
    let (project, listed) = (f.project.clone(), id.clone());
    let answer: Answer = std::sync::Arc::new(move |route| {
        let path = route.split_once(' ').map_or("", |(_, path)| path);
        match path {
            "/v2/devices/register" => json!({"capabilities":{}}),
            "/v2/projects/capabilities" => json!({"oneSpace":1}),
            "/v2/devices" => json!([]),
            path if path.starts_with("/v2/cloud/private-items?") => {
                json!({"items":[{"id":listed,"kind":"plan","projectId":project["id"]}]})
            }
            path if path.starts_with("/v2/sync/pull") => json!({
                "events":[],"cursor":1,"hasMore":false,"policyRevision":1,"requests":[],"presence":[]
            }),
            path if path.starts_with("/v2/projects") => json!([project]),
            _ => json!({}),
        }
    });
    let server = tokio::spawn(serve_routes(service.listener, answer, None));
    // The pass's later stages don't matter here, only that it listed the items.
    let _ = sync::once().await;
    server.abort();
    assert_eq!(private_cloud::saved(&service.db).unwrap(), json!([id]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_save_during_a_relist_keeps_its_only_me_label() {
    let f = local_only();
    let service = Service::start(&f).await;
    let plan = write_plan(&f, &service.db);
    let id = plan["resourceId"].as_str().unwrap().to_owned();
    let body = plan_body(&plan);
    let input = json!({
        "accountId":service.owner,"serviceOrigin":service.origin,
        "projectId":f.project["id"],"resourceId":id,"expectedRevision":0,
        "snapshotHash":db::digest(&serde_json::to_vec(&body).unwrap()),
    });
    let saved_id = id.clone();
    let answer: Answer = std::sync::Arc::new(move |route| match route {
        "GET /v2/projects/capabilities" => json!({"oneSpace":1}),
        "POST /v2/cloud/private-items?metadata=1" => json!({"id":saved_id,"revision":1}),
        // The list was read before the save landed.
        _ => json!({"items":[]}),
    });
    let (arrived, listing_started) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    let hold = ("GET /v2/cloud/private-items?", arrived, released);
    let server = tokio::spawn(serve_routes(service.listener, answer, Some(hold)));
    let (owner, origin) = (service.owner.clone(), service.origin.clone());
    let one_space = json!({"oneSpace":1});
    let (listed, saved) = tokio::join!(
        private_cloud::reconcile(&service.db, &one_space, &owner, &origin),
        async {
            listing_started.await.unwrap();
            let saved = private_cloud::run("save-private-cloud", &input).await;
            release.send(()).unwrap();
            saved
        }
    );
    server.abort();
    listed.unwrap();
    assert_eq!(saved.unwrap(), json!({"id":id,"revision":1}));
    assert_eq!(private_cloud::saved(&service.db).unwrap(), json!([id]));
}

#[tokio::test]
async fn a_failed_relist_waits_before_trying_again() {
    let f = Fixture::new();
    let service = Service::start(&f).await;
    let (owner, origin) = (service.owner.clone(), service.origin.clone());
    let unavailable = (
        "GET /v2/cloud/private-items?limit=100&cursor=",
        Value::Null,
        503,
        json!({"error":"Unavailable"}),
    );
    let listed = (
        "GET /v2/cloud/private-items?limit=100&cursor=",
        Value::Null,
        200,
        json!({"items":[]}),
    );
    let (db, server) = service.expect(vec![unavailable.clone(), listed, unavailable]);
    let one_space = json!({"oneSpace":1});
    // Until a first listing succeeds, the next sync tries again.
    private_cloud::reconcile(&db, &one_space, &owner, &origin)
        .await
        .unwrap_err();
    private_cloud::reconcile(&db, &one_space, &owner, &origin)
        .await
        .unwrap();
    let mut listing = db::get(&db, "privateItems").unwrap();
    listing["listedAt"] = json!("2026-01-01T00:00:00Z");
    db::set(&db, "privateItems", &listing).unwrap();
    private_cloud::reconcile(&db, &one_space, &owner, &origin)
        .await
        .unwrap_err();
    finished(server).await;
    // The service is gone, so another try now would fail.
    private_cloud::reconcile(&db, &one_space, &owner, &origin)
        .await
        .unwrap();
}

#[tokio::test]
async fn automatic_sharing_waits_for_the_first_list_of_only_me_items() {
    let f = Fixture::new();
    let service = Service::start(&f).await;
    let (owner, origin) = (service.owner.clone(), service.origin.clone());
    let (db, server) = service.expect(vec![
        (
            "GET /v2/cloud/private-items?limit=100&cursor=",
            Value::Null,
            503,
            json!({"error":"Unavailable"}),
        ),
        (
            "GET /v2/cloud/private-items?limit=100&cursor=",
            Value::Null,
            200,
            json!({"items":[]}),
        ),
    ]);
    write_plan(&f, &db);
    let queued = || {
        db::rows(&db, "SELECT value FROM outbox", &[])
            .unwrap()
            .len()
    };
    // Another Mac may have saved this plan as Only me, and nothing says so yet.
    let one_space = json!({"oneSpace":1});
    private_cloud::reconcile(&db, &one_space, &owner, &origin)
        .await
        .unwrap_err();
    indexer::scan(&db, &f.project).unwrap();
    assert_eq!(queued(), 0);
    private_cloud::reconcile(&db, &one_space, &owner, &origin)
        .await
        .unwrap();
    finished(server).await;
    indexer::scan(&db, &f.project).unwrap();
    assert_eq!(queued(), 1);
}

#[tokio::test]
async fn a_service_without_only_me_items_shares_automatically_at_once() {
    let f = Fixture::new();
    let origin = "https://orka.example";
    db::set(&f.db, "config", &json!({"apiUrl":origin})).unwrap();
    let owner = db::get(&f.db, "user").unwrap();
    write_plan(&f, &f.db);
    private_cloud::reconcile(&f.db, &json!({}), owner.as_str().unwrap(), origin)
        .await
        .unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(
        db::rows(&f.db, "SELECT value FROM outbox", &[])
            .unwrap()
            .len(),
        1
    );
}
