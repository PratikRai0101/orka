//! Automatic sharing of Pi, OpenCode and Antigravity sessions, end to end
//! against a loopback service that stores what this Mac sends.
use super::handoff_tests::signed_in;
use super::selective_sharing_tests::{
    bindings_for, prepare, queued_for, released_deletion, share_sessions_automatically,
    AgentSession,
};
use super::*;
use crate::{agent_sessions, team_compact_session};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

const PUSH: &str = "POST /v2/sync/push";
const SHARE: &str = "POST /v2/sharing/selected";

/// A loopback Orka service that stores each pushed or selected session as the
/// revision after its base, as the service does when nothing else changed it. A
/// push it cannot store fails with a server error.
struct Echo {
    url: String,
    capabilities: Arc<Mutex<Value>>,
    pushed: Arc<Mutex<Vec<Value>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Echo {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Echo {
    async fn start(owner: &Value, capabilities: Value) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let capabilities = Arc::new(Mutex::new(capabilities));
        let pushed = Arc::new(Mutex::new(Vec::new()));
        let (current, stored, owner) = (capabilities.clone(), pushed.clone(), owner.clone());
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                if stream.read_line(&mut line).await.unwrap_or(0) == 0 {
                    continue;
                }
                let route = line.trim_end().trim_end_matches(" HTTP/1.1").to_owned();
                let mut length = 0;
                loop {
                    line.clear();
                    if stream.read_line(&mut line).await.unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("content-length") {
                            length = value.trim().parse().unwrap();
                        }
                    }
                }
                let mut body = vec![0; length];
                stream.read_exact(&mut body).await.unwrap();
                let body = serde_json::from_slice(&body).unwrap_or_default();
                let capabilities = current.lock().unwrap().clone();
                let (status, value) = answer(&route, &body, &capabilities, &owner, &stored);
                let payload = value.to_string();
                let response = format!("HTTP/1.1 {status} Test\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}", payload.len());
                let _ = stream.get_mut().write_all(response.as_bytes()).await;
                let _ = stream.get_mut().shutdown().await;
            }
        });
        Self {
            url,
            capabilities,
            pushed,
            task,
        }
    }

    fn update(&self, capabilities: Value) {
        *self.capabilities.lock().unwrap() = capabilities;
    }

    /// Every push of this source's sessions, stored or not.
    fn pushed(&self, source: &str) -> Vec<Value> {
        self.pushed
            .lock()
            .unwrap()
            .iter()
            .filter(|resource| resource["source"] == source)
            .cloned()
            .collect()
    }
}

fn answer(
    route: &str,
    body: &Value,
    capabilities: &Value,
    owner: &Value,
    pushed: &Mutex<Vec<Value>>,
) -> (u16, Value) {
    match route {
        "GET /v2/projects/capabilities" => (200, capabilities.clone()),
        "GET /v2/cloud/session-preferences" => (200, json!({"includeToolCalls":false})),
        "POST /v2/sessions/reconcile" => (200, json!({"status":"cancelled"})),
        "POST /v2/cloud/team-session-blobs" => {
            let bytes = STANDARD.decode(body["content"].as_str().unwrap()).unwrap();
            let file = json!({"path":"transcript.json.gz","size":bytes.len(),"hash":db::digest(&bytes),"executable":false});
            (
                200,
                json!({"sessionFormat":"orka-transcript-v1","file":file}),
            )
        }
        _ if route == PUSH || route.starts_with(SHARE) => {
            let mut resource = body["resource"].clone();
            pushed.lock().unwrap().push(resource.clone());
            if !agent_sessions::accepted(&resource, capabilities) {
                return (500, json!({"error":"Unknown tool"}));
            }
            resource["revision"] = json!(body["baseRevision"].as_u64().unwrap() + 1);
            resource["projectId"] = body["projectId"].clone();
            resource["owner"] = owner.clone();
            let event = json!({"resource":resource,"conflicts":[]});
            if route == PUSH {
                (200, json!({"event":event,"conflict":false}))
            } else {
                (200, json!({"status":"published","receipt":{"event":event}}))
            }
        }
        _ if route == "POST /v2/devices" || route.starts_with("PUT /v2/blobs/") => (200, json!({})),
        _ => (404, json!({"error":"Not found"})),
    }
}

/// A service that stores this source's sessions in the form sync sends them.
fn service_for(source: &str, compact: bool) -> Value {
    let mut capabilities = json!({"selectedSharing":1});
    capabilities[agent_sessions::capability(source).unwrap()] = json!(1);
    if compact {
        capabilities["teamCompactSessions"] = json!(1);
        capabilities["sessionUploadReconcile"] = json!(1);
        capabilities["assistantSources"] = json!(1);
    }
    capabilities
}

/// A signed-in Mac whose project shares sessions automatically.
async fn connected(capabilities: Value) -> (Fixture, Echo, String) {
    let mut f = Fixture::new();
    prepare(&mut f);
    f.db = db::open().unwrap();
    // A Codex session with a conversation a compact transcript can read.
    let codex = native::codex_home().unwrap().join("sessions");
    for entry in fs::read_dir(&codex).unwrap() {
        let path = entry.unwrap().path();
        let mut records = native::complete_records(&fs::read(&path).unwrap()).unwrap();
        for record in &mut records[1..] {
            let kind = if record["payload"]["role"] == "user" {
                "input_text"
            } else {
                "output_text"
            };
            record["payload"]["content"][0]["type"] = json!(kind);
        }
        fs::write(&path, native::encode(&records)).unwrap();
    }
    let owner = db::get(&f.db, "user").unwrap();
    let service = Echo::start(&owner, capabilities).await;
    signed_in(&mut f, &service.url);
    share_sessions_automatically(&mut f);
    // A sync connected to the service and learned what it stores.
    reconnect(&f, &service);
    (f, service, owner.as_str().unwrap().to_owned())
}

/// What a sync learns about the service each time it connects.
fn reconnect(f: &Fixture, service: &Echo) {
    let origin = db::get(&f.db, "config").unwrap()["apiUrl"].clone();
    let capabilities = service.capabilities.lock().unwrap().clone();
    agent_sessions::remember_service(&f.db, origin.as_str().unwrap(), &capabilities).unwrap();
}

/// One sync of the project: its scan, then its uploads. True while an upload
/// waits for a later pass.
async fn sync_once(f: &Fixture, owner: &str) -> bool {
    indexer::scan(&f.db, &f.project).unwrap();
    sync::drain_outbox_once(owner, &f.project).await.unwrap()
}

/// Let the sync interval pass, so the next sync refreshes the OpenCode and
/// Antigravity mirrors.
fn later(f: &Fixture) {
    f.db.execute(
        "DELETE FROM meta WHERE key LIKE 'sessionMirrorsRefreshed:%'",
        [],
    )
    .unwrap();
}

fn shared(f: &Fixture, id: &str) -> Value {
    f.resources()
        .into_iter()
        .find(|resource| resource["resourceId"] == id)
        .unwrap()
}

#[tokio::test]
async fn automatic_sharing_sends_each_change_of_an_agent_session_once() {
    for source in agent_sessions::SOURCES {
        let case = source;
        let (mut f, service, owner) = connected(service_for(source, true)).await;
        let session = AgentSession::start(&f, source);
        let id = session.resource_id(&f);
        if source == "pi" {
            // Another folder's Pi session belongs to another project.
            let elsewhere = f._home.path().join("elsewhere");
            fs::create_dir_all(&elsewhere).unwrap();
            let other = uuid::Uuid::new_v4().to_string();
            fs::write(
                    crate::pi_sessions::directory()
                        .unwrap()
                        .join(format!("{other}.jsonl")),
                    native::encode(&[
                        json!({"type":"session","version":3,"id":other,"cwd":elsewhere}),
                        json!({"type":"message","id":"root","parentId":null,"message":{"role":"user","content":"Elsewhere"}}),
                    ]),
                )
                .unwrap();
        }
        assert!(!sync_once(&f, &owner).await, "{case}");
        assert_eq!(f.outbox(), Vec::<Value>::new(), "{case}");
        let pushed = service.pushed(source);
        assert_eq!(pushed.len(), 1, "{case}");
        assert_eq!(pushed[0]["resourceId"], id, "{case}");
        assert!(team_compact_session::compact(&pushed[0]), "{case}");
        let first = shared(&f, &id);
        assert_eq!(first["revision"], 1, "{case}");
        let binding = indexer::binding(&f.db, &id).unwrap();
        assert_eq!(binding["base"], first, "{case}");
        assert_eq!(binding["nativeId"], session.id, "{case}");
        assert_eq!(binding["paths"], json!([]), "{case}");
        let row = session.listed(&f).unwrap();
        assert_eq!(row["revision"], 1, "{case}");
        assert!(row["localChanges"].is_null(), "{case}");
        assert_eq!(
            indexer::binding(&f.db, &id).unwrap()["lastSeenHash"],
            session.native_manifest(&f),
            "{case}"
        );

        // An unchanged session is not sent again by later syncs, a pull of
        // what was shared or a restart.
        for _ in 0..2 {
            later(&f);
            sync::materialize(&f.db, &f.project, &first).unwrap();
            f.db = db::open().unwrap();
            assert!(!sync_once(&f, &owner).await, "{case}");
        }
        assert_eq!(service.pushed(source).len(), 1, "{case}");
        assert_eq!(indexer::binding(&f.db, &id).unwrap(), binding, "{case}");

        // A new turn is the next revision of the same session.
        session.write(&f, &["First turn", "Second turn"]);
        later(&f);
        assert!(!sync_once(&f, &owner).await, "{case}");
        let pushed = service.pushed(source);
        assert_eq!(pushed.len(), 2, "{case}");
        let second = shared(&f, &id);
        assert_eq!(second["revision"], 2, "{case}");
        assert_eq!(second["logicalPath"], first["logicalPath"], "{case}");
        assert_ne!(second["files"], first["files"], "{case}");
        let bindings = bindings_for(&f, source);
        assert_eq!(bindings.len(), 1, "{case}");
        assert_eq!(bindings[0]["base"], second, "{case}");
        let row = session.listed(&f).unwrap();
        assert_eq!(row["revision"], 2, "{case}");
        assert!(row["localChanges"].is_null(), "{case}");
        later(&f);
        assert!(!sync_once(&f, &owner).await, "{case}");
        assert_eq!(service.pushed(source).len(), 2, "{case}");
        // Codex sessions are shared as before.
        assert_eq!(service.pushed("codex").len(), 1, "{case}");
    }
}

/// Make the agent's files look as if it last wrote the session a year ago.
fn written_long_ago(f: &Fixture, session: &AgentSession, source: &str) {
    let file = match source {
        "pi" => crate::pi_sessions::directory()
            .unwrap()
            .join(format!("{}.jsonl", session.id)),
        "antigravity" => f
            ._home
            .path()
            .join(".gemini/antigravity-cli/conversations")
            .join(format!("{}.db", session.id)),
        // The OpenCode fixture is stamped a moment after 1970.
        _ => return,
    };
    let year_ago = std::time::SystemTime::now() - Duration::from_secs(365 * 24 * 60 * 60);
    fs::File::options()
        .write(true)
        .open(file)
        .unwrap()
        .set_modified(year_ago)
        .unwrap();
}

#[tokio::test]
async fn the_first_sync_with_automatic_sharing_on_shares_existing_agent_sessions() {
    for source in agent_sessions::SOURCES {
        // Written long before this version first syncs the project.
        let (mut f, service, owner) = connected(service_for(source, true)).await;
        let session = AgentSession::start(&f, source);
        written_long_ago(&f, &session, source);
        assert!(!sync_once(&f, &owner).await, "{source}");
        assert_eq!(service.pushed(source).len(), 1, "{source}");
        assert_eq!(
            shared(&f, &session.resource_id(&f))["revision"],
            1,
            "{source}"
        );

        // A turn written while automatic sharing is off is shared once it is
        // turned on again.
        f.project["sharing"]["session"] = json!(false);
        let project = f.project["id"].as_str().unwrap().to_owned();
        db::upsert(&f.db, "projects", &project, "", &f.project).unwrap();
        session.write(&f, &["First turn", "While off"]);
        written_long_ago(&f, &session, source);
        later(&f);
        sync_once(&f, &owner).await;
        assert_eq!(service.pushed(source).len(), 1, "{source}");
        share_sessions_automatically(&mut f);
        later(&f);
        assert!(!sync_once(&f, &owner).await, "{source}");
        assert_eq!(service.pushed(source).len(), 2, "{source}");
        assert_eq!(
            shared(&f, &session.resource_id(&f))["revision"],
            2,
            "{source}"
        );
    }
}

#[tokio::test]
async fn only_when_asked_sync_shares_no_agent_session() {
    for source in agent_sessions::SOURCES {
        let (mut f, service, owner) = connected(service_for(source, true)).await;
        f.project["sharing"]["session"] = json!(false);
        db::upsert(
            &f.db,
            "projects",
            f.project["id"].as_str().unwrap(),
            "",
            &f.project,
        )
        .unwrap();
        let session = AgentSession::start(&f, source);
        for _ in 0..2 {
            later(&f);
            sync_once(&f, &owner).await;
        }
        assert_eq!(service.pushed(source), Vec::<Value>::new(), "{source}");
        assert_eq!(queued_for(&f, source), Vec::<Value>::new(), "{source}");
        assert!(session.listed(&f).is_some(), "{source}");
    }
}

/// The issues Sync shows: uploads that failed or wait, and scan errors.
fn issues(f: &Fixture) -> Vec<Value> {
    db::rows(
        &f.db,
        "SELECT json_object('source',source,'error',error) FROM errors UNION ALL SELECT json_object('source',id,'error',error) FROM outbox WHERE error IS NOT NULL",
        &[],
    )
    .unwrap()
}

#[tokio::test]
async fn an_older_service_leaves_agent_sessions_private_and_unqueued_until_it_stores_them() {
    // A service that compacts sessions but doesn't know the agent, and one
    // that keeps only full snapshots, as a self-hosted server does today.
    for (source, compact) in agent_sessions::SOURCES
        .into_iter()
        .flat_map(|source| [(source, false), (source, true)])
    {
        let released = service_for(source, true);
        let mut older = released.clone();
        if compact {
            older[agent_sessions::capability(source).unwrap()] = json!(0);
            older["assistantSources"] = json!(0);
        } else {
            older["teamCompactSessions"] = json!(0);
        }
        let case = format!("{source}, compacting service {compact}");
        let (f, service, owner) = connected(older.clone()).await;
        // No sync has learned what the service stores yet.
        f.db.execute("DELETE FROM meta WHERE key='automaticSessionService'", [])
            .unwrap();
        let session = AgentSession::start(&f, source);
        let id = session.resource_id(&f);
        // Neither the first sync nor a later one queues, sends or reports
        // anything for the agent, nothing waits, and the rest of the project
        // syncs.
        for _ in 0..2 {
            later(&f);
            indexer::scan(&f.db, &f.project).unwrap();
            assert_eq!(queued_for(&f, source), Vec::<Value>::new(), "{case}");
            assert!(
                !sync::drain_outbox_once(&owner, &f.project).await.unwrap(),
                "{case}"
            );
        }
        assert_eq!(service.pushed(source), Vec::<Value>::new(), "{case}");
        assert_eq!(issues(&f), Vec::<Value>::new(), "{case}");
        assert_eq!(service.pushed("codex").len(), 1, "{case}");
        assert!(session.listed(&f).unwrap()["local"] == true, "{case}");

        // A sync that learns the service now stores the agent's sessions
        // shares them.
        service.update(released.clone());
        reconnect(&f, &service);
        later(&f);
        assert!(!sync_once(&f, &owner).await, "{case}");
        assert_eq!(service.pushed(source).len(), 1, "{case}");
        assert_eq!(shared(&f, &id)["revision"], 1, "{case}");

        // A session queued while the service seemed to store it, which it no
        // longer does, is dropped instead of sent and left as it was.
        session.write(&f, &["First turn", "Second turn"]);
        later(&f);
        indexer::scan(&f.db, &f.project).unwrap();
        assert_eq!(queued_for(&f, source).len(), 1, "{case}");
        service.update(older.clone());
        assert!(
            !sync::drain_outbox_once(&owner, &f.project).await.unwrap(),
            "{case}"
        );
        assert_eq!(service.pushed(source).len(), 1, "{case}");
        assert_eq!(f.outbox(), Vec::<Value>::new(), "{case}");
        assert_eq!(issues(&f), Vec::<Value>::new(), "{case}");
        assert_eq!(shared(&f, &id)["revision"], 1, "{case}");
        later(&f);
        assert!(!sync_once(&f, &owner).await, "{case}");
        assert_eq!(queued_for(&f, source), Vec::<Value>::new(), "{case}");

        // Its turn is shared once the service stores it again.
        service.update(released);
        reconnect(&f, &service);
        later(&f);
        assert!(!sync_once(&f, &owner).await, "{case}");
        assert_eq!(service.pushed(source).len(), 2, "{case}");
        assert_eq!(shared(&f, &id)["revision"], 2, "{case}");
    }
}

#[tokio::test]
async fn a_session_never_shared_is_left_local_when_its_upload_is_dropped() {
    let (f, service, owner) = connected(service_for("opencode", true)).await;
    let session = AgentSession::start(&f, "opencode");
    let id = session.resource_id(&f);
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(queued_for(&f, "opencode").len(), 1);
    service.update(json!({"selectedSharing":1}));
    assert!(!sync::drain_outbox_once(&owner, &f.project).await.unwrap());
    assert_eq!(service.pushed("opencode"), Vec::<Value>::new());
    assert_eq!(f.outbox(), Vec::<Value>::new());
    assert_eq!(indexer::binding(&f.db, &id).unwrap(), json!({}));
    assert!(f
        .resources()
        .iter()
        .all(|resource| resource["resourceId"] != id));
    assert_eq!(session.listed(&f).unwrap()["local"], true);
}

#[tokio::test]
async fn an_agent_session_cached_without_its_native_identity_is_adopted_without_a_loop() {
    for source in agent_sessions::SOURCES {
        // What the earlier version shared: a full snapshot or a compact one.
        for compact in [false, true] {
            let case = format!("{source}, compact {compact}");
            let (f, service, owner) = connected(service_for(source, true)).await;
            sync_once(&f, &owner).await;
            let session = AgentSession::start(&f, source);
            let id = session.resource_id(&f);
            // An earlier version shared the session and cached it on its next
            // pull without recording which session it came from.
            let found = session.discovered(&f).unwrap();
            let path = PathBuf::from(found["paths"][0].as_str().unwrap());
            let files = crate::history::session_content(source, &path, Some(&f.root))
                .unwrap()
                .persist()
                .unwrap();
            let mut earlier = json!({"resourceId":id,"projectId":f.project["id"],"kind":"session","source":source,"logicalPath":found["resource"]["logicalPath"],"title":"Agent session","owner":owner,"revision":1,"deleted":false,"files":files});
            if compact {
                let records = native::complete_records(&fs::read(&path).unwrap()).unwrap();
                team_compact_session::prepare(&mut earlier, &records, false, None).unwrap();
            }
            sync::apply_event(&f.db, &json!({"resource":earlier,"conflicts":[]})).unwrap();
            sync::materialize(&f.db, &f.project, &earlier).unwrap();
            assert!(indexer::binding(&f.db, &id).unwrap()["nativeId"].is_null());

            // A full snapshot that matches the session is kept as it is. A
            // compact one cannot be compared, so the session is sent once.
            let mut adopted = Value::Null;
            for pass in 0..3 {
                later(&f);
                assert!(!sync_once(&f, &owner).await, "{case}");
                let latest = shared(&f, &id);
                sync::materialize(&f.db, &f.project, &latest).unwrap();
                let binding = indexer::binding(&f.db, &id).unwrap();
                if pass > 0 {
                    assert_eq!(binding, adopted, "{case}");
                }
                adopted = binding;
            }
            let sent = usize::from(compact);
            assert_eq!(service.pushed(source).len(), sent, "{case}");
            assert_eq!(adopted["nativeId"].is_string(), compact, "{case}");

            // Its next turn is the next revision, and the session is adopted.
            session.write(&f, &["First turn", "Second turn"]);
            for _ in 0..3 {
                later(&f);
                assert!(!sync_once(&f, &owner).await, "{case}");
                sync::materialize(&f.db, &f.project, &shared(&f, &id)).unwrap();
            }
            assert_eq!(service.pushed(source).len(), sent + 1, "{case}");
            assert_eq!(shared(&f, &id)["revision"], 2 + sent, "{case}");
            let binding = indexer::binding(&f.db, &id).unwrap();
            assert_eq!(binding["nativeId"], session.id, "{case}");
            assert_eq!(binding["paths"], json!([]), "{case}");
            assert!(session.listed(&f).unwrap()["localChanges"].is_null());
        }
    }
}

#[tokio::test]
async fn an_opencode_copy_of_a_teammates_session_is_shared_once_continued_from_its_cached_revision()
{
    let (f, service, owner) = connected(service_for("opencode", true)).await;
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
    crate::session_forks::record(
        &f.db,
        &parent,
        &json!({"base":base,"nativeId":copy.id,"paths":[mirror]}),
        "terminal",
    )
    .unwrap();
    let id = copy.resource_id(&f);
    let opened = indexer::binding(&f.db, &id).unwrap();

    // The copy is only read so far, so nothing is shared.
    for _ in 0..2 {
        later(&f);
        assert!(!sync_once(&f, &owner).await);
    }
    assert_eq!(service.pushed("opencode"), Vec::<Value>::new());

    // Continued here, it is this person's own session, never the teammate's.
    copy.write(&f, &["First turn", "Continued here"]);
    later(&f);
    assert!(!sync_once(&f, &owner).await);
    let pushed = service.pushed("opencode");
    assert_eq!(pushed.len(), 1);
    assert_eq!(pushed[0]["resourceId"], id);
    assert_eq!(pushed[0]["logicalPath"], format!("opencode/{}", copy.id));
    assert_eq!(shared(&f, &id)["revision"], 1);
    assert_eq!(
        shared(&f, parent["resourceId"].as_str().unwrap())["revision"],
        3
    );

    // The next turn continues from the revision this Mac received, while the
    // binding keeps the base and mirror it was opened with.
    copy.write(&f, &["First turn", "Continued here", "Again"]);
    later(&f);
    assert!(!sync_once(&f, &owner).await);
    assert_eq!(service.pushed("opencode").len(), 2);
    assert_eq!(shared(&f, &id)["revision"], 2);
    let binding = indexer::binding(&f.db, &id).unwrap();
    assert_eq!(binding["base"], opened["base"]);
    assert_eq!(binding["paths"], json!([mirror]));

    // Losing the copy deletes nothing. After a downgrade, Orka 0.3.34 still
    // sends only the deletion it sent before the copy was shared, which the
    // service refuses.
    copy.remove(&f);
    later(&f);
    assert!(!sync_once(&f, &owner).await);
    assert!(!mirror.exists());
    assert_eq!(service.pushed("opencode").len(), 2);
    assert_eq!(f.outbox(), Vec::<Value>::new());
    assert_eq!(shared(&f, &id)["deleted"], false);
    let released = released_deletion(&f, &binding).unwrap();
    assert_eq!(Some(released), released_deletion(&f, &opened));
}

#[tokio::test]
async fn a_failing_opencode_export_is_retried_at_a_later_refresh_without_holding_the_project() {
    let (f, service, owner) = connected(service_for("opencode", true)).await;
    let session = AgentSession::start(&f, "opencode");
    let fixtures = f._home.path().join("opencode-fixtures");
    fs::write(fixtures.join(format!("{}.fail", session.id)), "").unwrap();
    let errors = || {
        db::rows(
            &f.db,
            "SELECT json_object('source',source,'error',error) FROM errors",
            &[],
        )
        .unwrap()
    };

    // The session is skipped for this sync. Nothing records an error that
    // would hold the project, and the rest of it syncs.
    assert!(!sync_once(&f, &owner).await);
    assert_eq!(service.pushed("opencode"), Vec::<Value>::new());
    assert_eq!(service.pushed("codex").len(), 1);
    assert_eq!(errors(), Vec::<Value>::new());

    // The export is tried again at the next refresh, not on every sync.
    fs::remove_file(fixtures.join(format!("{}.fail", session.id))).unwrap();
    assert!(!sync_once(&f, &owner).await);
    assert_eq!(service.pushed("opencode"), Vec::<Value>::new());
    later(&f);
    assert!(!sync_once(&f, &owner).await);
    assert_eq!(service.pushed("opencode").len(), 1);
    assert_eq!(errors(), Vec::<Value>::new());
}

#[test]
fn a_slow_opencode_export_cannot_hold_a_refresh_past_its_deadline() {
    let f = Fixture::new();
    let template = AgentSession::start(&f, "opencode");
    let fixtures = f._home.path().join("opencode-fixtures");
    let export = fs::read_to_string(fixtures.join(format!("{}.json", template.id))).unwrap();
    let listed: Vec<Value> =
        serde_json::from_slice(&fs::read(fixtures.join("list.json")).unwrap()).unwrap();
    // A slow session listed before a quick one.
    let [slow, quick] = [(); 2].map(|_| format!("ses_{}", uuid::Uuid::new_v4().simple()));
    let mut list = Vec::new();
    for id in [&slow, &quick] {
        fs::write(
            fixtures.join(format!("{id}.json")),
            export.replace(&template.id, id),
        )
        .unwrap();
        let mut entry = listed[0].clone();
        entry["id"] = json!(id);
        list.push(entry);
    }
    fs::write(fixtures.join("list.json"), json!(list).to_string()).unwrap();
    template.touch_opencode(&f, "two sessions");
    fs::write(fixtures.join(format!("{slow}.sleep")), "10").unwrap();
    let mirrored = |id: &str| {
        crate::opencode_sessions::directory()
            .unwrap()
            .join(format!("{id}.jsonl"))
            .exists()
    };
    let refresh = || {
        let started = Instant::now();
        let result = crate::opencode_sessions::refresh(
            &f.db,
            &f.root,
            &|_: &Path| true,
            Some(started + Duration::from_secs(2)),
        );
        (result, started.elapsed())
    };

    // The slow export is stopped at the deadline with everything it started,
    // and no other export starts. The refresh is not finished.
    let (result, took) = refresh();
    assert_eq!(result, Ok(false));
    assert!(took < Duration::from_secs(5), "{took:?}");
    assert!(!mirrored(&slow) && !mirrored(&quick));
    let sleeping: i32 = fs::read_to_string(fixtures.join(format!("{slow}.sleeping")))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let stopped = Instant::now();
    // SAFETY: signal 0 only checks that the process exists.
    while unsafe { libc::kill(sleeping, 0) } == 0 {
        assert!(stopped.elapsed() < Duration::from_secs(3), "still running");
        std::thread::sleep(Duration::from_millis(20));
    }

    // The next refresh exports the other session. The slow one had a whole
    // sync's time, so it waits for the next interval and the refresh is done.
    let (result, took) = refresh();
    assert_eq!(result, Ok(true));
    assert!(took < Duration::from_secs(5), "{took:?}");
    assert!(mirrored(&quick) && !mirrored(&slow));

    // Once it answers in time, the session is mirrored too.
    fs::remove_file(fixtures.join(format!("{slow}.sleep"))).unwrap();
    assert_eq!(refresh().0, Ok(true));
    assert!(mirrored(&slow));
}

#[tokio::test]
async fn a_sync_refreshes_agent_mirrors_at_most_once_per_interval_and_the_library_always_does() {
    let (f, _service, _owner) = connected(service_for("opencode", true)).await;
    let session = AgentSession::start(&f, "opencode");
    let calls = || {
        fs::read_to_string(f._home.path().join("opencode-fixtures/calls.log"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    indexer::scan(&f.db, &f.project).unwrap();
    let after_first = calls();
    assert!(after_first > 0);
    assert_eq!(queued_for(&f, "opencode").len(), 1);

    // OpenCode wrote its database again, but the interval has not passed.
    session.touch_opencode(&f, "changed");
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(calls(), after_first);
    // The Library refreshes whenever it lists sessions.
    session.listed(&f).unwrap();
    assert_eq!(calls(), after_first + 1);
    session.touch_opencode(&f, "changed again");
    later(&f);
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(calls(), after_first + 2);
}

/// Run with `--ignored --nocapture`: an automatic sync of a project with 200
/// OpenCode sessions, 5 of which changed, against the fake OpenCode CLI.
#[tokio::test]
#[ignore]
async fn timing_an_automatic_sync_with_200_opencode_sessions() {
    let (f, service, owner) = connected(service_for("opencode", true)).await;
    let first = AgentSession::start(&f, "opencode");
    let fixtures = f._home.path().join("opencode-fixtures");
    let export = fs::read_to_string(fixtures.join(format!("{}.json", first.id))).unwrap();
    let ids: Vec<_> = (0..200).map(|n| format!("ses_timing{n:03}")).collect();
    let write = |updated: &[usize]| {
        let mut list = Vec::new();
        for (n, id) in ids.iter().enumerate() {
            let turn = if updated.contains(&n) { 2 } else { 1 };
            list.push(json!({"id":id,"title":"Listed","updated":turn,"directory":f.root}));
            let text = export
                .replace(&first.id, id)
                .replace("First turn", &format!("Turn {turn} of {id}"));
            fs::write(fixtures.join(format!("{id}.json")), text).unwrap();
        }
        fs::write(fixtures.join("list.json"), json!(list).to_string()).unwrap();
        first.touch_opencode(&f, &format!("{updated:?}"));
    };
    let calls = || {
        fs::read_to_string(fixtures.join("calls.log"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    let timed = |label: &str| {
        let before = calls();
        let started = Instant::now();
        indexer::scan(&f.db, &f.project).unwrap();
        println!(
            "{label}: {:?}, {} OpenCode calls, {} queued",
            started.elapsed(),
            calls() - before,
            queued_for(&f, "opencode").len()
        );
    };

    write(&[]);
    timed("first automatic scan, 200 new sessions");
    let started = Instant::now();
    while !f.outbox().is_empty() {
        assert!(!sync::drain_outbox_once(&owner, &f.project).await.unwrap());
    }
    println!(
        "uploading 200 sessions: {:?} ({} pushed)",
        started.elapsed(),
        service.pushed("opencode").len()
    );
    timed("automatic scan within the interval, nothing changed");
    later(&f);
    timed("automatic scan after the interval, nothing changed");
    write(&[3, 50, 99, 150, 199]);
    timed("automatic scan within the interval, 5 changed");
    later(&f);
    timed("automatic scan after the interval, 5 changed");
    assert_eq!(queued_for(&f, "opencode").len(), 5);
    let started = Instant::now();
    session_list(&f);
    println!("Library refresh, nothing changed: {:?}", started.elapsed());
}

fn session_list(f: &Fixture) {
    crate::local_resources::catalog(&f.db, &f.project, "session").unwrap();
}

#[tokio::test]
async fn an_agent_session_removed_from_the_team_or_hidden_from_this_person_stays_private() {
    for change in ["deleted", "hidden"] {
        let (mut f, service, owner) = connected(service_for("opencode", true)).await;
        if change == "hidden" {
            f.project["governed"] = json!(true);
            f.project["role"] = json!("member");
            db::upsert(
                &f.db,
                "projects",
                f.project["id"].as_str().unwrap(),
                "",
                &f.project,
            )
            .unwrap();
        }
        let session = AgentSession::start(&f, "opencode");
        let id = session.resource_id(&f);
        assert!(!sync_once(&f, &owner).await, "{change}");
        assert_eq!(service.pushed("opencode").len(), 1, "{change}");

        // The next pull removes the session from the team, or hides it.
        let mut pulled = shared(&f, &id);
        pulled["revision"] = json!(2);
        if change == "deleted" {
            pulled["deleted"] = json!(true);
            pulled["files"] = json!([]);
        } else {
            pulled["access"] = json!({"mode":"hidden"});
        }
        sync::apply_event(&f.db, &json!({"resource":pulled,"conflicts":[]})).unwrap();
        // A pull leaves a hidden session's local files where they are.
        if change == "deleted" {
            sync::materialize(&f.db, &f.project, &pulled).unwrap();
        }

        // Later turns stay on this Mac.
        session.write(&f, &["First turn", "Second turn"]);
        for _ in 0..2 {
            later(&f);
            sync_once(&f, &owner).await;
        }
        assert_eq!(service.pushed("opencode").len(), 1, "{change}");
        assert_eq!(queued_for(&f, "opencode"), Vec::<Value>::new(), "{change}");
        assert_eq!(
            f.db.query_row("SELECT count(*) FROM drafts", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0,
            "{change}"
        );
    }
}

#[tokio::test]
async fn a_consumers_agent_sessions_stay_on_this_mac() {
    for source in agent_sessions::SOURCES {
        let (mut f, service, owner) = connected(service_for(source, true)).await;
        govern(&mut f);
        f.project["knowledgeRoles"] = json!(true);
        f.project["knowledgeRole"] = json!("consumer");
        db::upsert(
            &f.db,
            "projects",
            f.project["id"].as_str().unwrap(),
            "",
            &f.project,
        )
        .unwrap();
        AgentSession::start(&f, source);
        sync_once(&f, &owner).await;
        assert_eq!(service.pushed(source), Vec::<Value>::new(), "{source}");
        assert_eq!(queued_for(&f, source), Vec::<Value>::new(), "{source}");
    }
}

#[test]
fn a_scan_shares_an_agent_automatically_only_once_a_sync_saw_the_service_store_it() {
    let f = Fixture::new();
    db::set(&f.db, "config", &json!({"apiUrl": "https://orka.test"})).unwrap();
    let shared = |source: &str| agent_sessions::shared_automatically(&f.db, source).unwrap();
    assert!(agent_sessions::SOURCES.iter().all(|source| !shared(source)));
    let current = json!({"piSessions": 1, "openCodeSessions": 1, "antigravitySessions": 1, "teamCompactSessions": 1, "assistantSources": 1});
    agent_sessions::remember_service(&f.db, "https://orka.test", &current).unwrap();
    assert!(agent_sessions::SOURCES.iter().all(|source| shared(source)));
    // Another service's capabilities say nothing about the configured one.
    agent_sessions::remember_service(&f.db, "https://other.test", &current).unwrap();
    assert!(agent_sessions::SOURCES.iter().all(|source| !shared(source)));
    // A service that keeps only full snapshots shares none of them.
    agent_sessions::remember_service(
        &f.db,
        "https://orka.test",
        &json!({"piSessions": 1, "openCodeSessions": 1, "antigravitySessions": 1, "assistantSources": 1}),
    )
    .unwrap();
    assert!(agent_sessions::SOURCES.iter().all(|source| !shared(source)));
}

/// A teammate's session cached on this Mac, itself made from a source this
/// person may not be allowed to read.
fn teammates_session(f: &Fixture, source: &str) -> Value {
    let project = f.project["id"].as_str().unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let parent = json!({"resourceId":id,"projectId":project,"kind":"session","source":source,"logicalPath":format!("{source}/teammate"),"title":"Teammate session","owner":uuid::Uuid::new_v4().to_string(),"revision":3,"deleted":false,"files":[],"contextSources":["restricted-plan"]});
    db::upsert(&f.db, "resources", &id, project, &parent).unwrap();
    parent
}

/// Record `session` as the copy of `parent` the session launcher opened here.
fn open_copy(f: &Fixture, parent: &Value, session: &AgentSession) {
    let path = session.discovered(f).unwrap()["paths"][0].clone();
    let mut base = parent.clone();
    base["resourceId"] = json!(uuid::Uuid::new_v4());
    let binding = json!({"base":base,"nativeId":session.id,"paths":[path]});
    crate::session_forks::record(&f.db, parent, &binding, "terminal").unwrap();
}

fn govern(f: &mut Fixture) {
    f.project["governed"] = json!(true);
    f.project["role"] = json!("member");
    db::upsert(
        &f.db,
        "projects",
        f.project["id"].as_str().unwrap(),
        "",
        &f.project,
    )
    .unwrap();
}

/// The resource a selected share of this session would send.
fn selected_share(f: &Fixture, id: &str) -> Value {
    let request = json!({"accountId":db::get(&f.db,"user").unwrap(),"serviceOrigin":"https://selected.example","projectId":f.project["id"],"kind":"session","resourceId":id,"compactSession":true});
    let preview = crate::selective_sharing::preview(&f.db, &f.project, &request).unwrap();
    let token = preview["previewToken"].as_str().unwrap();
    db::get(&f.db, &format!("share-preview:{token}")).unwrap()["change"]["resource"].clone()
}

/// Another OpenCode session in the same folder, exported with these fields.
fn another_opencode_session(f: &Fixture, id: &str, info: Value) {
    let fixtures = f._home.path().join("opencode-fixtures");
    let mut export: Value =
        serde_json::from_slice(&fs::read(fixtures.join("ses_shared1.json")).unwrap()).unwrap();
    let updated = chrono::Utc::now().timestamp_millis();
    export["info"]["id"] = json!(id);
    for (key, value) in info.as_object().unwrap() {
        export["info"][key] = value.clone();
    }
    fs::write(fixtures.join(format!("{id}.json")), export.to_string()).unwrap();
    let mut list: Vec<Value> =
        serde_json::from_slice(&fs::read(fixtures.join("list.json")).unwrap()).unwrap();
    list.push(json!({"id":id,"title":"Listed","updated":updated,"directory":f.root}));
    fs::write(fixtures.join("list.json"), json!(list).to_string()).unwrap();
    fs::write(
        f._home.path().join(".local/share/opencode/opencode.db"),
        format!("{id} {updated}"),
    )
    .unwrap();
}

/// A Pi session file in Pi's own folder with these header fields.
fn pi_session(f: &Fixture, header: Value) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let mut first = json!({"type":"session","version":3,"id":id,"cwd":f.root});
    for (key, value) in header.as_object().unwrap() {
        first[key] = value.clone();
    }
    fs::write(
        crate::pi_sessions::directory()
            .unwrap()
            .join(format!("{id}.jsonl")),
        native::encode(&[
            first,
            json!({"type":"message","id":"user-0","parentId":null,"message":{"role":"user","content":"Forked turn"}}),
            json!({"type":"message","id":"assistant-0","parentId":"user-0","message":{"role":"assistant","content":"Forked answer"}}),
        ]),
    )
    .unwrap();
    id
}

#[tokio::test]
async fn a_continued_copy_names_the_session_it_was_opened_from_however_it_is_shared() {
    let (mut f, service, owner) = connected(service_for("opencode", true)).await;
    govern(&mut f);
    let parent = teammates_session(&f, "opencode");
    let copy = AgentSession::start(&f, "opencode");
    open_copy(&f, &parent, &copy);
    let id = copy.resource_id(&f);
    // The service hides the copy from anyone who cannot read the teammate's
    // session or what it was made from.
    let lineage = json!([parent["resourceId"], "restricted-plan"]);
    assert_eq!(selected_share(&f, &id)["contextSources"], lineage);
    // Opened, then continued.
    assert!(!sync_once(&f, &owner).await);
    copy.write(&f, &["First turn", "Continued here"]);
    later(&f);
    assert!(!sync_once(&f, &owner).await);
    let pushed = service.pushed("opencode");
    assert_eq!(pushed.len(), 1);
    assert_eq!(pushed[0]["resourceId"], id);
    assert_eq!(pushed[0]["contextSources"], lineage);
}

#[tokio::test]
async fn an_opencode_fork_is_shared_automatically_only_when_its_lineage_is_known() {
    let (f, service, owner) = connected(service_for("opencode", true)).await;
    let parent = teammates_session(&f, "opencode");
    let copy = AgentSession::start(&f, "opencode");
    open_copy(&f, &parent, &copy);
    // Forked in OpenCode from the copy, from a session it no longer lists, and
    // a subagent's session.
    another_opencode_session(
        &f,
        "ses_forked1",
        json!({"fork":{"sessionID":copy.id,"boundary":{"type":"before","messageID":"msg_reply0"}}}),
    );
    another_opencode_session(
        &f,
        "ses_orphan1",
        json!({"fork":{"sessionID":"ses_unknown1","boundary":{"type":"before","messageID":"msg_reply0"}}}),
    );
    another_opencode_session(&f, "ses_child01", json!({"parentID":copy.id}));
    for _ in 0..2 {
        later(&f);
        assert!(!sync_once(&f, &owner).await);
    }
    let pushed = service.pushed("opencode");
    assert_eq!(pushed.len(), 1, "{pushed:?}");
    assert_eq!(pushed[0]["logicalPath"], "opencode/ses_forked1");
    assert_eq!(
        pushed[0]["contextSources"],
        json!([parent["resourceId"], "restricted-plan"])
    );
    assert_eq!(f.outbox(), Vec::<Value>::new());
    // The session forked from one OpenCode no longer lists can still be
    // shared by hand.
    let orphan = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .into_iter()
        .find(|item| item["nativeId"] == "ses_orphan1")
        .unwrap();
    let orphan = orphan["resource"]["resourceId"].as_str().unwrap();
    assert_eq!(selected_share(&f, orphan)["contextSources"], json!([]));
}

#[tokio::test]
async fn a_pi_fork_of_a_private_copy_stays_private_and_a_fork_of_an_own_session_is_shared() {
    let (f, service, owner) = connected(service_for("pi", true)).await;
    let parent = teammates_session(&f, "pi");
    // A private copy of the teammate's session, kept outside Pi's folder.
    let copies = crate::pi_sessions::copy_directory().unwrap();
    fs::create_dir_all(&copies).unwrap();
    let copy_id = uuid::Uuid::new_v4().to_string();
    let copy_path = copies.join(format!("{copy_id}.jsonl"));
    fs::write(
        &copy_path,
        native::encode(&[json!({"type":"session","version":3,"id":copy_id,"cwd":f.root})]),
    )
    .unwrap();
    let copy_binding = json!({"base":{"resourceId":uuid::Uuid::new_v4(),"kind":"session","source":"pi","owner":owner,"revision":0},"nativeId":copy_id,"paths":[copy_path],"piCopyOrigin":parent["resourceId"]});
    db::upsert(
        &f.db,
        "bindings",
        copy_binding["base"]["resourceId"].as_str().unwrap(),
        f.project["id"].as_str().unwrap(),
        &copy_binding,
    )
    .unwrap();
    let own = AgentSession::start(&f, "pi");
    let own_path = own.discovered(&f).unwrap()["paths"][0].clone();
    let from_copy = pi_session(&f, json!({"parentSession":copy_path}));
    let from_own = pi_session(&f, json!({"parentSession":own_path}));
    for _ in 0..2 {
        later(&f);
        assert!(!sync_once(&f, &owner).await);
    }
    let pushed = service.pushed("pi");
    let sent = |native: &str| {
        let id = indexer::discover(&f.db, &f.project, "session")
            .unwrap()
            .into_iter()
            .find(|item| item["nativeId"] == native)
            .unwrap()["resource"]["resourceId"]
            .clone();
        pushed
            .iter()
            .find(|resource| resource["resourceId"] == id)
            .cloned()
    };
    assert!(sent(&own.id).is_some());
    assert_eq!(sent(&from_own).unwrap()["contextSources"], json!([]));
    assert!(sent(&from_copy).is_none(), "{pushed:?}");
    assert_eq!(pushed.len(), 2);
    // Shared by hand, it names the session the copy was made from.
    let id = indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .into_iter()
        .find(|item| item["nativeId"] == from_copy)
        .unwrap()["resource"]["resourceId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        selected_share(&f, &id)["contextSources"],
        json!([parent["resourceId"], "restricted-plan"])
    );
}

#[tokio::test]
async fn sessions_kept_private_or_owned_by_a_teammate_are_never_shared_automatically() {
    for case in ["private copy", "teammate's binding", "teammate's revision"] {
        let (f, service, owner) = connected(service_for("pi", true)).await;
        let session = AgentSession::start(&f, "pi");
        let id = session.resource_id(&f);
        let project = f.project["id"].as_str().unwrap();
        let teammate = uuid::Uuid::new_v4().to_string();
        let mut resource = json!({"resourceId":id,"projectId":project,"kind":"session","source":"pi","logicalPath":format!("pi/{}", session.id),"title":"Pi session","owner":owner,"revision":0,"deleted":false,"files":[]});
        let path = session.discovered(&f).unwrap()["paths"][0].clone();
        match case {
            "private copy" => {
                let binding = json!({"base":resource,"nativeId":session.id,"paths":[path],"piCopyOrigin":null});
                db::upsert(&f.db, "bindings", &id, project, &binding).unwrap();
            }
            "teammate's binding" => {
                resource["owner"] = json!(teammate);
                resource["revision"] = json!(2);
                let binding = json!({"base":resource,"nativeId":session.id,"paths":[]});
                db::upsert(&f.db, "bindings", &id, project, &binding).unwrap();
            }
            _ => {
                resource["owner"] = json!(teammate);
                resource["revision"] = json!(2);
                db::upsert(&f.db, "resources", &id, project, &resource).unwrap();
            }
        }
        for _ in 0..2 {
            later(&f);
            sync_once(&f, &owner).await;
        }
        assert_eq!(service.pushed("pi"), Vec::<Value>::new(), "{case}");
        assert_eq!(queued_for(&f, "pi"), Vec::<Value>::new(), "{case}");
    }
}

/// The identity the Library lists an agent's session with.
fn library_id(f: &Fixture, native: &str) -> String {
    indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .into_iter()
        .find(|item| item["nativeId"] == native)
        .unwrap()["resource"]["resourceId"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// What the service received for one Pi session.
fn pushed_pi(service: &Echo, native: &str) -> Vec<Value> {
    service
        .pushed("pi")
        .into_iter()
        .filter(|resource| resource["logicalPath"] == format!("pi/{native}"))
        .collect()
}

fn pi_path(native: &str) -> PathBuf {
    crate::pi_sessions::directory()
        .unwrap()
        .join(format!("{native}.jsonl"))
}

/// The lineage a sync finds for a Pi session of this folder.
fn pi_lineage(f: &Fixture, native: &str, logical: &str) -> agent_sessions::Lineage {
    let id = indexer::agent_session_id(&f.db, &f.project, "pi", native, logical).unwrap();
    let header = agent_sessions::header(&pi_path(native));
    agent_sessions::lineage(&f.db, &f.project, &id, "pi", logical, native, &header, true).unwrap()
}

#[tokio::test]
async fn a_fork_of_a_session_removed_from_the_team_or_hidden_is_shared_only_by_hand() {
    for change in ["removed", "hidden"] {
        let (mut f, service, owner) = connected(service_for("pi", true)).await;
        if change == "hidden" {
            govern(&mut f);
        }
        let own = AgentSession::start(&f, "pi");
        let id = own.resource_id(&f);
        let own_path = own.discovered(&f).unwrap()["paths"][0].clone();
        assert!(!sync_once(&f, &owner).await, "{change}");
        assert_eq!(service.pushed("pi").len(), 1, "{change}");
        let mut pulled = shared(&f, &id);
        pulled["revision"] = json!(2);
        if change == "removed" {
            pulled["deleted"] = json!(true);
            pulled["files"] = json!([]);
        } else {
            pulled["access"] = json!({"mode":"hidden"});
        }
        sync::apply_event(&f.db, &json!({"resource":pulled,"conflicts":[]})).unwrap();
        if change == "removed" {
            sync::materialize(&f.db, &f.project, &pulled).unwrap();
        }

        let fork = pi_session(&f, json!({"parentSession": own_path}));
        for _ in 0..2 {
            later(&f);
            sync_once(&f, &owner).await;
        }
        assert_eq!(service.pushed("pi").len(), 1, "{change}");
        assert_eq!(queued_for(&f, "pi"), Vec::<Value>::new(), "{change}");
        // Shared by hand, it names the session it was forked from.
        assert_eq!(
            selected_share(&f, &library_id(&f, &fork))["contextSources"],
            json!([id]),
            "{change}"
        );
    }
}

/// The account's Only me items as this Mac last listed them from a service that
/// keeps them. Until a listing is `complete`, any item may be one of them.
fn list_only_me(f: &Fixture, owner: &str, ids: Value, complete: bool) {
    let origin = db::get(&f.db, "config").unwrap()["apiUrl"]
        .as_str()
        .unwrap()
        .trim_end_matches('/')
        .to_owned();
    let mut listing = json!({"scope":[owner, origin],"oneSpace":true,"ids":ids});
    if complete {
        listing["complete"] = json!(true);
    }
    db::set(&f.db, "privateItems", &listing).unwrap();
}

#[tokio::test]
async fn an_agent_session_kept_as_only_me_is_not_shared_by_the_first_sync() {
    for source in agent_sessions::SOURCES {
        let (f, service, owner) = connected(service_for(source, true)).await;
        let session = AgentSession::start(&f, source);
        let id = session.resource_id(&f);
        list_only_me(&f, &owner, json!([id]), true);
        for _ in 0..2 {
            later(&f);
            assert!(!sync_once(&f, &owner).await, "{source}");
        }
        assert_eq!(service.pushed(source), Vec::<Value>::new(), "{source}");
        assert_eq!(queued_for(&f, source), Vec::<Value>::new(), "{source}");
        // Once the listing no longer has it, it is shared.
        list_only_me(&f, &owner, json!([]), true);
        later(&f);
        assert!(!sync_once(&f, &owner).await, "{source}");
        assert_eq!(service.pushed(source).len(), 1, "{source}");
    }
}

#[tokio::test]
async fn a_fork_of_a_session_kept_as_only_me_is_shared_only_by_hand() {
    let (f, service, owner) = connected(service_for("pi", true)).await;
    let own = AgentSession::start(&f, "pi");
    let id = own.resource_id(&f);
    let own_path = own.discovered(&f).unwrap()["paths"][0].clone();
    let fork = pi_session(&f, json!({"parentSession": own_path}));
    // Nothing is shared before the first listing of Only me items, then the
    // listing keeps the session as Only me, and the team does not have it.
    for complete in [false, true] {
        list_only_me(&f, &owner, json!([id]), complete);
        for _ in 0..2 {
            later(&f);
            assert!(!sync_once(&f, &owner).await, "complete: {complete}");
        }
        assert_eq!(
            service.pushed("pi"),
            Vec::<Value>::new(),
            "complete: {complete}"
        );
        assert_eq!(
            queued_for(&f, "pi"),
            Vec::<Value>::new(),
            "complete: {complete}"
        );
    }
    // It can still be shared by hand.
    assert_eq!(
        selected_share(&f, &library_id(&f, &fork))["contextSources"],
        json!([])
    );
}

/// Share a session by hand with the connected service, and upload it.
async fn share_by_hand(f: &Fixture, owner: &str, id: &str) {
    let origin = db::get(&f.db, "config").unwrap()["apiUrl"].clone();
    let mut request = json!({"accountId":owner,"serviceOrigin":origin,"projectId":f.project["id"],"kind":"session","resourceId":id,"compactSession":true});
    request["previewToken"] = crate::selective_sharing::preview(&f.db, &f.project, &request)
        .unwrap()["previewToken"]
        .clone();
    crate::selective_sharing::queue(&f.db, &f.project, &request).unwrap();
    assert!(!sync::drain_outbox_once(owner, &f.project).await.unwrap());
}

#[tokio::test]
async fn a_fork_of_a_session_in_another_folder_is_shared_only_by_hand() {
    let (f, service, owner) = connected(service_for("pi", true)).await;
    fs::create_dir_all(crate::pi_sessions::directory().unwrap()).unwrap();
    // A Pi session of a folder this project is not connected to, never shared.
    let elsewhere = f._home.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let parent = pi_session(&f, json!({"cwd": elsewhere}));
    let fork = pi_session(&f, json!({"parentSession": pi_path(&parent)}));
    for _ in 0..2 {
        later(&f);
        assert!(!sync_once(&f, &owner).await);
    }
    assert_eq!(service.pushed("pi"), Vec::<Value>::new());
    assert_eq!(queued_for(&f, "pi"), Vec::<Value>::new());
    assert_eq!(
        selected_share(&f, &library_id(&f, &fork))["contextSources"],
        json!([])
    );
}

#[tokio::test]
async fn a_shared_fork_whose_parent_can_no_longer_be_traced_keeps_updating_with_its_sources() {
    let (f, service, owner) = connected(service_for("pi", true)).await;
    let first = AgentSession::start(&f, "pi");
    let first_id = first.resource_id(&f);
    let first_path = first.discovered(&f).unwrap()["paths"][0].clone();
    assert!(!sync_once(&f, &owner).await);
    // Forked in another folder, then forked again here and shared by hand.
    let elsewhere = f._home.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let parent = pi_session(&f, json!({"cwd": elsewhere, "parentSession": first_path}));
    let fork = pi_session(&f, json!({"parentSession": pi_path(&parent)}));
    later(&f);
    assert!(!sync_once(&f, &owner).await);
    assert_eq!(pushed_pi(&service, &fork), Vec::<Value>::new());
    share_by_hand(&f, &owner, &library_id(&f, &fork)).await;
    let pushed = pushed_pi(&service, &fork);
    assert_eq!(pushed.len(), 1, "{pushed:?}");
    assert_eq!(pushed[0]["contextSources"], json!([first_id]));

    // Pi no longer has the parent, and the fork gets a new turn.
    fs::remove_file(pi_path(&parent)).unwrap();
    let mut text = fs::read_to_string(pi_path(&fork)).unwrap();
    text.push_str(
        &String::from_utf8(native::encode(&[
            json!({"type":"message","id":"user-1","parentId":"assistant-0","message":{"role":"user","content":"Later turn"}}),
            json!({"type":"message","id":"assistant-1","parentId":"user-1","message":{"role":"assistant","content":"Later answer"}}),
        ]))
        .unwrap(),
    );
    fs::write(pi_path(&fork), text).unwrap();
    // A fork of it that was never shared waits to be shared by hand.
    let orphan = pi_session(&f, json!({"parentSession": pi_path(&parent)}));
    for _ in 0..2 {
        later(&f);
        assert!(!sync_once(&f, &owner).await);
    }
    let pushed = pushed_pi(&service, &fork);
    assert_eq!(pushed.len(), 2, "{pushed:?}");
    assert_eq!(pushed[1]["contextSources"], json!([first_id]));
    assert_eq!(pushed_pi(&service, &orphan), Vec::<Value>::new());
    assert_eq!(issues(&f), Vec::<Value>::new());
}

#[tokio::test]
async fn a_session_naming_more_sources_than_the_service_accepts_is_not_shared_automatically() {
    let (f, service, owner) = connected(service_for("pi", true)).await;
    let record = |session: &AgentSession, count: usize| {
        let sources = (0..count)
            .map(|n| format!("source-{n}"))
            .collect::<Vec<_>>();
        db::set(
            &f.db,
            &format!(
                "sessionSources:{}:{}",
                f.project["id"].as_str().unwrap(),
                session.id
            ),
            &json!(sources),
        )
        .unwrap();
        sources
    };
    let within = AgentSession::start(&f, "pi");
    let sources = record(&within, 100);
    let beyond = AgentSession::start(&f, "pi");
    record(&beyond, 101);
    for _ in 0..2 {
        later(&f);
        assert!(!sync_once(&f, &owner).await);
    }
    let pushed = service.pushed("pi");
    assert_eq!(pushed.len(), 1, "{pushed:?}");
    assert_eq!(pushed[0]["logicalPath"], format!("pi/{}", within.id));
    assert_eq!(pushed[0]["contextSources"], json!(sources));

    // Once a shared session would name more, its new turns stay on this Mac
    // and its row shows them as local edits.
    record(&within, 101);
    within.write(&f, &["First turn", "Second turn"]);
    for _ in 0..2 {
        later(&f);
        assert!(!sync_once(&f, &owner).await);
    }
    assert_eq!(service.pushed("pi").len(), 1);
    assert_eq!(queued_for(&f, "pi"), Vec::<Value>::new());
    let id = within.resource_id(&f);
    let row = crate::local_resources::catalog(&f.db, &f.project, "session").unwrap()["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["resourceId"] == id)
        .cloned()
        .unwrap();
    assert_eq!(row["localChanges"], true, "{row}");
}

/// Another session the fake OpenCode lists, exported like `template` after
/// `sleep` seconds, and listed first when it is the newest.
fn listed_opencode(f: &Fixture, template: &AgentSession, id: &str, sleep: &str, newest: bool) {
    let fixtures = f._home.path().join("opencode-fixtures");
    let export = fs::read_to_string(fixtures.join(format!("{}.json", template.id))).unwrap();
    fs::write(
        fixtures.join(format!("{id}.json")),
        export.replace(&template.id, id),
    )
    .unwrap();
    fs::write(fixtures.join(format!("{id}.sleep")), sleep).unwrap();
    let mut list: Vec<Value> =
        serde_json::from_slice(&fs::read(fixtures.join("list.json")).unwrap()).unwrap();
    let mut entry = list
        .iter()
        .find(|entry| entry["id"] == template.id)
        .unwrap()
        .clone();
    entry["id"] = json!(id);
    if newest {
        list.insert(0, entry);
    } else {
        list.push(entry);
    }
    fs::write(fixtures.join("list.json"), json!(list).to_string()).unwrap();
    template.touch_opencode(f, id);
}

/// How many times the fake OpenCode has run.
fn opencode_calls(f: &Fixture) -> usize {
    fs::read_to_string(f._home.path().join("opencode-fixtures/calls.log"))
        .unwrap_or_default()
        .lines()
        .count()
}

fn opencode_mirrored(id: &str) -> bool {
    crate::opencode_sessions::directory()
        .unwrap()
        .join(format!("{id}.jsonl"))
        .exists()
}

fn new_opencode_id() -> String {
    format!("ses_{}", uuid::Uuid::new_v4().simple())
}

#[tokio::test]
async fn an_opencode_backlog_a_sync_ran_out_of_time_for_continues_at_the_next_sync() {
    let (f, _service, _owner) = connected(service_for("opencode", true)).await;
    let template = AgentSession::start(&f, "opencode");
    indexer::scan(&f.db, &f.project).unwrap();
    // Each export takes two seconds, and a sync has three for them.
    let ids = [(); 4].map(|_| new_opencode_id());
    for id in &ids[..3] {
        listed_opencode(&f, &template, id, "2", false);
    }
    crate::opencode_sessions::TEST_EXPORTS.with(|time| time.set(Some(Duration::from_secs(3))));
    let mirrored = || ids.clone().map(|id| opencode_mirrored(&id));
    later(&f);

    // The first sync exports one session and runs out of time during the
    // next. Each following sync starts with the session the last one stopped,
    // even when OpenCode lists a newer session first.
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(mirrored(), [true, false, false, false]);
    listed_opencode(&f, &template, &ids[3], "2", true);
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(mirrored(), [true, true, false, false]);
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(mirrored(), [true, true, false, true]);
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(mirrored(), [true, true, true, true]);

    // Finished, the mirror waits for the sync interval again.
    let before = opencode_calls(&f);
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(opencode_calls(&f), before);
}

#[tokio::test]
async fn opencode_exports_that_time_out_with_a_whole_sync_wait_for_the_next_interval() {
    let (f, _service, _owner) = connected(service_for("opencode", true)).await;
    let template = AgentSession::start(&f, "opencode");
    indexer::scan(&f.db, &f.project).unwrap();
    // Two sessions that OpenCode never exports in a sync's time.
    let stuck = [(); 2].map(|_| new_opencode_id());
    for id in &stuck {
        listed_opencode(&f, &template, id, "10", false);
    }
    crate::opencode_sessions::TEST_EXPORTS.with(|time| time.set(Some(Duration::from_secs(2))));
    let timeouts = || {
        stuck
            .clone()
            .map(|id| crate::opencode_sessions::timeouts(&id))
    };
    later(&f);

    // Each has one sync's whole time, then the refresh is finished. Another
    // folder's refresh finishing in between does not end this one's interval.
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(timeouts(), [1, 0]);
    let elsewhere = f._home.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    assert_eq!(
        crate::opencode_sessions::refresh(
            &f.db,
            &elsewhere,
            &|_: &Path| false,
            Some(Instant::now() + Duration::from_secs(2)),
        ),
        Ok(true)
    );
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(timeouts(), [1, 1]);
    let before = opencode_calls(&f);
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(opencode_calls(&f), before);

    // The next interval tries them again.
    later(&f);
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(timeouts(), [2, 1]);
}

#[tokio::test]
async fn an_opencode_export_waiting_when_a_refresh_fails_is_tried_in_the_next_interval() {
    let (f, _service, _owner) = connected(service_for("opencode", true)).await;
    let template = AgentSession::start(&f, "opencode");
    indexer::scan(&f.db, &f.project).unwrap();
    let stuck = [(); 2].map(|_| new_opencode_id());
    for id in &stuck {
        listed_opencode(&f, &template, id, "10", false);
    }
    crate::opencode_sessions::TEST_EXPORTS.with(|time| time.set(Some(Duration::from_secs(2))));
    let timeouts = || {
        stuck
            .clone()
            .map(|id| crate::opencode_sessions::timeouts(&id))
    };
    later(&f);
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(timeouts(), [1, 0]);

    // The next sync cannot list OpenCode's sessions, which ends the interval.
    let fail = f._home.path().join("opencode-fixtures/fail");
    fs::write(&fail, "").unwrap();
    indexer::scan(&f.db, &f.project).unwrap();
    fs::remove_file(&fail).unwrap();

    // The next interval tries each again.
    later(&f);
    for _ in 0..2 {
        indexer::scan(&f.db, &f.project).unwrap();
    }
    assert_eq!(timeouts(), [2, 1]);
}

#[tokio::test]
async fn a_stuck_opencode_export_is_counted_while_other_sessions_keep_changing() {
    let (f, _service, _owner) = connected(service_for("opencode", true)).await;
    let template = AgentSession::start(&f, "opencode");
    indexer::scan(&f.db, &f.project).unwrap();
    let stuck = new_opencode_id();
    listed_opencode(&f, &template, &stuck, "10", false);
    crate::opencode_sessions::TEST_EXPORTS.with(|time| time.set(Some(Duration::from_secs(2))));
    later(&f);
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(crate::opencode_sessions::timeouts(&stuck), 1);

    // In the next interval a new session changes before each sync. The first
    // uses all of its sync's time, so that sync never starts the stuck session.
    // The next sync starts with it, so its timeout is counted.
    later(&f);
    for sleep in ["10", "0"] {
        listed_opencode(&f, &template, &new_opencode_id(), sleep, true);
        indexer::scan(&f.db, &f.project).unwrap();
    }
    assert_eq!(crate::opencode_sessions::timeouts(&stuck), 2);
}

#[tokio::test]
async fn a_lineage_walk_stops_at_a_cycle_and_after_64_steps() {
    let (f, _service, _owner) = connected(service_for("pi", true)).await;
    fs::create_dir_all(crate::pi_sessions::directory().unwrap()).unwrap();
    let chain = |length: usize| {
        let mut last = pi_session(&f, json!({}));
        for _ in 0..length {
            last = pi_session(&f, json!({"parentSession": pi_path(&last)}));
        }
        last
    };
    let short = chain(63);
    assert!(pi_lineage(&f, &short, &format!("pi/{short}")).known);
    let long = chain(64);
    assert!(!pi_lineage(&f, &long, &format!("pi/{long}")).known);

    // Two sessions that name each other as parent.
    let [a, b] = [(); 2].map(|_| uuid::Uuid::new_v4().to_string());
    for (id, parent) in [(&a, &b), (&b, &a)] {
        fs::write(
            pi_path(id),
            native::encode(&[
                json!({"type":"session","version":3,"id":id,"cwd":f.root,"parentSession":pi_path(parent)}),
            ]),
        )
        .unwrap();
    }
    let cycle = pi_lineage(&f, &a, &format!("pi/{a}"));
    assert!(cycle.known);
    assert_eq!(cycle.sources, Vec::<Value>::new());
}

#[tokio::test]
async fn a_handoff_names_the_session_it_continues_only_from_a_well_formed_path() {
    let (f, _service, _owner) = connected(service_for("pi", true)).await;
    fs::create_dir_all(crate::pi_sessions::directory().unwrap()).unwrap();
    let parent = teammates_session(&f, "pi");
    let parent_id = parent["resourceId"].as_str().unwrap();
    let native = pi_session(&f, json!({}));
    for (logical, sources) in [
        (
            format!("pi/forks/{parent_id}/terminal/{native}"),
            json!([parent_id, "restricted-plan"]),
        ),
        (format!("pi/forks/not-a-uuid/terminal/{native}"), json!([])),
        (format!("pi/forks/{parent_id}/{native}"), json!([])),
    ] {
        let lineage = pi_lineage(&f, &native, &logical);
        assert_eq!(json!(lineage.sources), sources, "{logical}");
        assert!(lineage.known, "{logical}");
    }
}

#[tokio::test]
async fn an_antigravity_session_names_the_sessions_it_was_opened_with() {
    let (f, service, owner) = connected(service_for("antigravity", true)).await;
    let parent = teammates_session(&f, "antigravity");
    let session = AgentSession::start(&f, "antigravity");
    db::set(
        &f.db,
        &format!(
            "sessionSources:{}:{}",
            f.project["id"].as_str().unwrap(),
            session.id
        ),
        &json!([parent["resourceId"]]),
    )
    .unwrap();
    for _ in 0..2 {
        later(&f);
        assert!(!sync_once(&f, &owner).await);
    }
    let pushed = service.pushed("antigravity");
    assert_eq!(pushed.len(), 1, "{pushed:?}");
    assert_eq!(
        pushed[0]["contextSources"],
        json!([parent["resourceId"], "restricted-plan"])
    );
}

#[tokio::test]
async fn a_pi_fork_of_a_shared_session_names_it() {
    let (f, service, owner) = connected(service_for("pi", true)).await;
    let own = AgentSession::start(&f, "pi");
    let id = own.resource_id(&f);
    let own_path = own.discovered(&f).unwrap()["paths"][0].clone();
    assert!(!sync_once(&f, &owner).await);
    let fork = pi_session(&f, json!({"parentSession": own_path}));
    for _ in 0..2 {
        later(&f);
        assert!(!sync_once(&f, &owner).await);
    }
    let pushed = pushed_pi(&service, &fork);
    assert_eq!(pushed.len(), 1, "{pushed:?}");
    assert_eq!(pushed[0]["contextSources"], json!([id]));
}

/// A Pi session here that continues a handoff from `parent`.
fn handoff_continuation(f: &Fixture, parent: &Value) -> String {
    let handoff = f._home.path().join("handoff.md");
    fs::write(&handoff, "Handoff").unwrap();
    crate::session_forks::handoff(
        &f.db,
        parent,
        "pi",
        "terminal",
        &handoff,
        std::slice::from_ref(&parent["resourceId"]),
    )
    .unwrap();
    let continued = uuid::Uuid::new_v4().to_string();
    fs::write(
        pi_path(&continued),
        native::encode(&[
            json!({"type":"session","version":3,"id":continued,"cwd":f.root}),
            json!({"type":"message","id":"user-0","parentId":null,"message":{"role":"user","content":format!("Continue from {}", handoff.display())}}),
            json!({"type":"message","id":"assistant-0","parentId":"user-0","message":{"role":"assistant","content":"Continued"}}),
        ]),
    )
    .unwrap();
    continued
}

#[tokio::test]
async fn a_fork_of_a_handoff_continuation_is_checked_at_the_id_the_library_lists() {
    let (f, service, owner) = connected(service_for("pi", true)).await;
    fs::create_dir_all(crate::pi_sessions::directory().unwrap()).unwrap();
    let teammate = teammates_session(&f, "pi");
    let teammate_id = teammate["resourceId"].as_str().unwrap();
    let continued = handoff_continuation(&f, &teammate);
    // The continuation, at the id a scan gives it, was removed from the team.
    let logical = format!("pi/forks/{teammate_id}/terminal/{continued}");
    let id = indexer::agent_session_id(&f.db, &f.project, "pi", &continued, &logical).unwrap();
    let project = f.project["id"].as_str().unwrap();
    db::upsert(
        &f.db,
        "resources",
        &id,
        project,
        &json!({"resourceId":id,"projectId":project,"kind":"session","source":"pi","logicalPath":logical,"title":"Continued","owner":owner,"revision":2,"deleted":true,"files":[]}),
    )
    .unwrap();

    // A fork of it is not shared automatically.
    pi_session(&f, json!({"parentSession": pi_path(&continued)}));
    for _ in 0..2 {
        later(&f);
        sync_once(&f, &owner).await;
    }
    assert_eq!(service.pushed("pi"), Vec::<Value>::new());
    assert_eq!(library_id(&f, &continued), id);
}

#[tokio::test]
async fn a_fork_of_a_held_handoff_continuation_is_held_too() {
    for change in ["removed", "hidden"] {
        let (f, service, owner) = connected(service_for("pi", true)).await;
        fs::create_dir_all(crate::pi_sessions::directory().unwrap()).unwrap();
        let teammate = teammates_session(&f, "pi");
        let teammate_id = teammate["resourceId"].as_str().unwrap();
        let continued = handoff_continuation(&f, &teammate);
        // The teammate's session is then removed from the team, or hidden.
        let mut pulled = teammate.clone();
        pulled["revision"] = json!(4);
        if change == "removed" {
            pulled["deleted"] = json!(true);
        } else {
            pulled["access"] = json!({"mode":"hidden"});
        }
        sync::apply_event(&f.db, &json!({"resource":pulled,"conflicts":[]})).unwrap();

        // Neither the continuation nor a fork of it is shared automatically.
        let fork = pi_session(&f, json!({"parentSession": pi_path(&continued)}));
        for _ in 0..2 {
            later(&f);
            sync_once(&f, &owner).await;
        }
        assert_eq!(service.pushed("pi"), Vec::<Value>::new(), "{change}");
        assert_eq!(queued_for(&f, "pi"), Vec::<Value>::new(), "{change}");
        // Shared by hand, the fork names the teammate's session.
        assert_eq!(
            selected_share(&f, &library_id(&f, &fork))["contextSources"],
            json!([teammate_id, "restricted-plan"]),
            "{change}"
        );
    }
}

#[tokio::test]
async fn a_removed_memory_a_session_was_opened_with_is_named_without_holding_it() {
    let (mut f, service, owner) = connected(service_for("pi", true)).await;
    govern(&mut f);
    let project = f.project["id"].as_str().unwrap().to_owned();
    let memory = uuid::Uuid::new_v4().to_string();
    db::upsert(
        &f.db,
        "resources",
        &memory,
        &project,
        &json!({"resourceId":memory,"projectId":project,"kind":"memory","source":"shared","logicalPath":format!("knowledge/{memory}.md"),"title":"Removed memory","owner":owner,"revision":2,"deleted":true,"files":[]}),
    )
    .unwrap();
    let session = AgentSession::start(&f, "pi");
    db::set(
        &f.db,
        &format!("sessionSources:{project}:{}", session.id),
        &json!([memory]),
    )
    .unwrap();
    for _ in 0..2 {
        later(&f);
        assert!(!sync_once(&f, &owner).await);
    }
    let pushed = service.pushed("pi");
    assert_eq!(pushed.len(), 1, "{pushed:?}");
    assert_eq!(pushed[0]["contextSources"], json!([memory]));
}
