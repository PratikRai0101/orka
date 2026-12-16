//! Sharing local items against a fake service. Payloads are compared with
//! `fixtures/share-payload.json`, which copies of the desktop app's own code
//! produced for the same files.

// Release builds ignore THENCEE_TEST_HOME, so these tests would use your
// real ~/.thencee and keychain. They build only without --release.
#![cfg(debug_assertions)]

mod common;

use common::*;
use serde_json::{json, Value};
use std::{
    fs,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

/// What the fake service answers to a selected share.
#[derive(Clone)]
enum Answer {
    Publish,
    Fail(u16, Value),
}

struct Service {
    server: Server,
    fixture: Value,
    /// The sign-in's live grant, in the API's shape.
    grant: Arc<Mutex<Value>>,
    /// The governance catalog: the project's rules for this member.
    catalog: Arc<Mutex<Value>>,
    /// Whether device registration is refused.
    refuse_devices: Arc<AtomicBool>,
    /// Whether uploads are refused, with a long answer.
    refuse_uploads: Arc<AtomicBool>,
    /// The project list.
    projects: Arc<Mutex<Value>>,
}

impl Service {
    fn start(governed: bool, role: &'static str, answer: Answer) -> Self {
        let fixture = fixture("share-payload.json");
        let project = fixture["projectId"].as_str().unwrap().to_owned();
        let mut live = common::fixture("cli-login.json")["credentialStatus"]["grant"].clone();
        live["projectIds"] = json!([project]);
        live["kinds"] = json!(["memory", "instructions", "plan", "skill"]);
        let grant = Arc::new(Mutex::new(live));
        let catalog = Arc::new(Mutex::new(
            json!({"owner":false,"access":{"plan":{"create":"suggest"},"skill":{"create":"publish"}}}),
        ));
        let refuse_devices = Arc::new(AtomicBool::new(false));
        let refuse_uploads = Arc::new(AtomicBool::new(false));
        let (granted, rules, refused) = (grant.clone(), catalog.clone(), refuse_devices.clone());
        let uploads_refused = refuse_uploads.clone();
        let source = fixture["sourceId"].clone();
        // The project already has AGENTS.md at revision 2. A published share
        // becomes the item's next revision.
        let existing: Vec<Value> = fixture["cases"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|case| !case["existingRevision"].is_null())
            .map(|case| {
                let local = &case["local"];
                json!({"resource":{"resourceId":local["resourceId"],"kind":local["kind"],"source":local["source"],"logicalPath":local["logicalPath"],"title":local["title"],"sourceId":source,"revision":case["existingRevision"],"files":[],"deleted":false,"access":{"mode":"publish"}}})
            })
            .collect();
        let feed = Arc::new(Mutex::new(existing));
        let submitted: Arc<Mutex<Option<Value>>> = Arc::default();
        let projects = Arc::new(Mutex::new(
            json!([{"id":project,"name":"Team","governed":governed,"role":role,"sources":[{"id":source,"name":"app","remoteKey":remote_key("github.com/org/app")}]}]),
        ));
        let listed = projects.clone();
        let server = Server::start(move |request| {
            let path = request.path();
            match (request.method.as_str(), path) {
                ("GET", "/v2/projects") => reply(200, listed.lock().unwrap().clone()),
                ("GET", "/v2/projects/capabilities") => {
                    reply(200, json!({"selectedSharing":1,"memoryHold":1}))
                }
                ("GET", "/v2/sync/pull") => reply(
                    200,
                    json!({"reset":true,"events":*feed.lock().unwrap(),"hasMore":false,"cursor":1,"governed":governed}),
                ),
                ("POST", "/v2/devices") if refused.load(Ordering::SeqCst) => {
                    reply(400, json!({"error":"Invalid request"}))
                }
                ("POST", "/v2/devices") => reply(200, json!({})),
                ("GET", "/v2/cli/credential") => reply(
                    200,
                    json!({"accountId":ACCOUNT,"expiresAt":"2099-01-01T00:00:00Z","grant":*granted.lock().unwrap()}),
                ),
                // Words past the first 64 KiB of an answer aren't read.
                ("PUT", _) if uploads_refused.load(Ordering::SeqCst) => reply(
                    500,
                    json!({"padding":"x".repeat(80 * 1024),"error":"Upload refused"}),
                ),
                ("PUT", _) if path.starts_with(&format!("/v2/blobs/{project}/")) => {
                    reply(200, json!({}))
                }
                ("POST", "/v2/sharing/selected") => match &answer {
                    Answer::Fail(status, body) => reply(*status, body.clone()),
                    Answer::Publish => {
                        let change = request.json();
                        let resource = &change["resource"];
                        let mut feed = feed.lock().unwrap();
                        let sources = match kept_sources(&feed, resource) {
                            Ok(sources) => sources,
                            Err(refusal) => return reply(400, json!({"error":refusal})),
                        };
                        let mut published = resource.clone();
                        published["revision"] = json!(change["baseRevision"].as_u64().unwrap() + 1);
                        published["access"] = json!({"mode":"publish"});
                        published["contextSources"] = json!(sources);
                        feed.retain(|event| {
                            event["resource"]["resourceId"] != resource["resourceId"]
                        });
                        feed.push(json!({"resource":published}));
                        if request.query("memoryDecision").as_deref() == Some("2")
                            && resource["kind"] == "memory"
                        {
                            reply(
                                200,
                                json!({"status":"published","receipt":{
                                    "memoryDecision":{"requestId":change["id"],"status":"approved"},
                                    "event":{"resource":{"kind":"memory","projectId":change["projectId"],"resourceId":resource["resourceId"],"deleted":false}}
                                }}),
                            )
                        } else {
                            reply(200, json!({"status":"published"}))
                        }
                    }
                },
                ("POST", "/v2/governance/action") => {
                    let body = request.json();
                    match body["action"].as_str() {
                        Some("catalog") => reply(200, rules.lock().unwrap().clone()),
                        Some("submit") => {
                            let change = body["input"]["change"].clone();
                            *submitted.lock().unwrap() = Some(change.clone());
                            reply(200, json!({"id":change["id"],"status":"pending"}))
                        }
                        Some("requests") => {
                            let requests: Vec<Value> = submitted
                                .lock()
                                .unwrap()
                                .iter()
                                .map(|change| {
                                    json!({"id":change["id"],"author":ACCOUNT,"projectId":change["projectId"],"resourceId":change["resource"]["resourceId"],"status":"pending"})
                                })
                                .collect();
                            reply(200, json!(requests))
                        }
                        _ => reply(400, json!({"error":"Unknown action"})),
                    }
                }
                _ => reply(404, json!({"error":"Not found"})),
            }
        });
        Self {
            server,
            fixture,
            grant,
            catalog,
            refuse_devices,
            refuse_uploads,
            projects,
        }
    }

    fn case(&self, kind: &str) -> Value {
        self.fixture["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["local"]["kind"] == kind && case["local"]["source"] != "claude")
            .or_else(|| {
                self.fixture["cases"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|case| case["local"]["kind"] == kind)
            })
            .unwrap()
            .clone()
    }
}

/// The sources the service keeps for a share of `resource`, or why it
/// refuses them, as `sourcePermissions` in `server/internal/server/permissions.go`
/// checks them: with those the item already has, at most 100, never the item
/// itself, and none that names the item, directly or through others.
fn kept_sources(feed: &[Value], resource: &Value) -> Result<Vec<Value>, &'static str> {
    let id = &resource["resourceId"];
    let named = |item: &Value| -> Vec<Value> {
        feed.iter()
            .map(|event| &event["resource"])
            .find(|stored| stored["resourceId"] == *item)
            .and_then(|stored| stored["contextSources"].as_array().cloned())
            .unwrap_or_default()
    };
    let mut sources = named(id);
    for source in resource["contextSources"].as_array().into_iter().flatten() {
        if !sources.contains(source) {
            sources.push(source.clone());
        }
    }
    if sources.len() > 100 {
        return Err("Too many context references");
    }
    if sources.contains(id) {
        return Err("A resource cannot derive from itself");
    }
    let mut next = sources.clone();
    let mut seen = Vec::new();
    while let Some(source) = next.pop() {
        if source == *id {
            return Err("Context references cannot form a cycle");
        }
        if !seen.contains(&source) {
            next.extend(named(&source));
            seen.push(source);
        }
    }
    Ok(sources)
}

/// A signed-in home whose device ID for the service is the fixture's, and a
/// linked checkout.
fn setup(service: &Service, write: bool) -> (Home, Checkout) {
    let home = Home::new();
    let grant = {
        let mut grant = service.grant.lock().unwrap();
        grant["write"] = json!(write);
        grant.clone()
    };
    home.sign_in(&service.server.origin, grant);
    let mut config = home.read_state("config.json");
    config["devices"] = json!({
        format!("{} {ACCOUNT}", service.server.origin): service.fixture["device"]
    });
    fs::write(home.state("config.json"), config.to_string()).unwrap();
    let checkout = Checkout::new("app", Some("https://github.com/org/app"));
    let run = home.run(&checkout.root, &["link"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    (home, checkout)
}

/// Puts a case's files where the app would discover them and returns the
/// path to share.
fn place(home: &Home, checkout: &Checkout, case: &Value) -> String {
    let local = &case["local"];
    let logical = local["logicalPath"].as_str().unwrap();
    let text = |name: &str| case["contents"][name].as_str().unwrap().to_owned();
    match (
        local["kind"].as_str().unwrap(),
        local["source"].as_str().unwrap(),
    ) {
        ("skill", _) => {
            for file in local["files"].as_array().unwrap() {
                let name = file["path"].as_str().unwrap();
                let relative = format!(".claude/skills/{logical}/{name}");
                checkout.write(&relative, &text(name));
                #[cfg(unix)]
                if file["executable"] == true {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(
                        checkout.root.join(&relative),
                        fs::Permissions::from_mode(0o755),
                    )
                    .unwrap();
                }
            }
            format!(".claude/skills/{logical}")
        }
        ("plan", source) => {
            let relative = logical.strip_prefix(&format!("{source}/files/")).unwrap();
            let path = format!(".{source}/plans/{relative}");
            checkout.write(&path, &text("content.md"));
            path
        }
        ("memory", "claude") => {
            // Claude Code's folder name for a project: every character that
            // isn't an ASCII letter or digit becomes a dash.
            let name = checkout
                .root
                .to_string_lossy()
                .replace(|c: char| !c.is_ascii_alphanumeric(), "-");
            let path = home
                .path
                .join(".claude/projects")
                .join(name)
                .join("memory")
                .join(logical.strip_prefix("claude/").unwrap());
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text("content.md")).unwrap();
            path.to_string_lossy().into_owned()
        }
        _ => {
            let relative = logical.strip_prefix("instructions/").unwrap();
            checkout.write(relative, &text("content.md"));
            relative.to_owned()
        }
    }
}

#[test]
fn shares_send_the_apps_payload() {
    let service = Service::start(false, "member", Answer::Publish);
    let (home, checkout) = setup(&service, true);
    let project = service.fixture["projectId"].as_str().unwrap();
    for case in service.fixture["cases"].as_array().unwrap() {
        // tests/pull.rs shares the case with sources after pulling them.
        if case["exposedSources"] != json!([]) {
            continue;
        }
        // Windows has no executable bit, so the app and thencee both send false.
        let files = case["local"]["files"].as_array().unwrap();
        if cfg!(windows) && files.iter().any(|file| file["executable"] == true) {
            continue;
        }
        let path = place(&home, &checkout, case);
        let run = home.run(&checkout.root, &["share", &path, "--json"]);
        assert_eq!(run.code, 0, "{path}: {}{}", run.stdout, run.stderr);
        run.shows_no_secret();
        let output = run.json();
        let sent = service.server.find("POST", "/v2/sharing/selected");
        let request = sent.last().unwrap();
        let mut change = request.json();

        // The ID depends on the server address, so it is checked on its own.
        let base = case["existingRevision"].as_u64().unwrap_or(0);
        let id = uuid::Uuid::new_v5(
            &uuid::Uuid::NAMESPACE_URL,
            json!({"account":ACCOUNT,"service":service.server.origin,"project":project,"resource":case["resource"],"base":base})
                .to_string()
                .as_bytes(),
        )
        .to_string();
        assert_eq!(change["id"], id, "{path}");
        change["id"] = case["changeId"].clone();
        let expected: Value = serde_json::from_str(case["change"].as_str().unwrap()).unwrap();
        assert_eq!(change, expected, "{path}");
        assert_eq!(output["payloadHash"], digest(&request.body), "{path}");
        assert_eq!(output["requestId"], id);
        assert_eq!(output["status"], "published");
        assert_eq!(output["baseRevision"], base);
        assert_eq!(output["publicationMode"], Value::Null);

        for file in case["resource"]["files"].as_array().unwrap() {
            let hash = file["hash"].as_str().unwrap();
            let put = service
                .server
                .find("PUT", &format!("/v2/blobs/{project}/{hash}"));
            assert_eq!(digest(&put[0].body), hash, "{path}");
        }
        if case["local"]["source"] == "claude" {
            let modified = fs::metadata(&path)
                .unwrap()
                .modified()
                .unwrap()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis();
            assert_eq!(request.query("memoryConflict").as_deref(), Some("newest"));
            assert_eq!(
                request.query("memoryEditedAtMs"),
                Some(modified.to_string())
            );
        } else {
            assert_eq!(request.target, "/v2/sharing/selected?memoryDecision=2");
        }
    }
    let devices = service.server.find("POST", "/v2/devices");
    let registration = devices[0].json();
    assert_eq!(registration["id"], service.fixture["device"]);
    assert_eq!(registration["platform"], std::env::consts::OS);
    assert!(registration["name"]
        .as_str()
        .unwrap()
        .starts_with("thencee on "));
}

/// Files you wrote here are never sources of a share, even once shared:
/// thencee didn't pull them. So you can share AGENTS.md, then CLAUDE.md, then
/// an edit of AGENTS.md. Naming CLAUDE.md as a source of AGENTS.md, which
/// is CLAUDE.md's, would be a cycle the service refuses every time.
#[test]
fn your_files_are_never_sources_of_each_other() {
    let service = Service::start(false, "member", Answer::Publish);
    let (home, checkout) = setup(&service, true);
    checkout.write("AGENTS.md", "Run the tests first.\n");
    checkout.write("CLAUDE.md", "Read AGENTS.md first.\n");
    for (path, edit) in [
        ("AGENTS.md", None),
        ("CLAUDE.md", None),
        ("AGENTS.md", Some("Run the tests twice.\n")),
    ] {
        if let Some(text) = edit {
            checkout.write(path, text);
        }
        let run = home.run(&checkout.root, &["share", path, "--json"]);
        assert_eq!(run.code, 0, "{path}: {}{}", run.stdout, run.stderr);
        assert_eq!(run.json()["status"], "published", "{path}");
        let sent = service.server.find("POST", "/v2/sharing/selected");
        assert_eq!(
            sent.last().unwrap().json()["resource"]["contextSources"],
            json!([]),
            "{path}"
        );
    }
}

#[test]
fn governed_shares_wait_for_review() {
    let service = Service::start(true, "member", Answer::Publish);
    let (home, checkout) = setup(&service, true);
    let case = service.case("plan");
    let path = place(&home, &checkout, &case);
    let run = home.run(&checkout.root, &["share", &path, "--json"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let output = run.json();
    assert_eq!(output["status"], "approval_required");
    assert_eq!(output["publicationMode"], "suggest");
    let actions = service.server.find("POST", "/v2/governance/action");
    let submit = actions
        .iter()
        .map(Request::json)
        .find(|body| body["action"] == "submit")
        .unwrap();
    let change = &submit["input"]["change"];
    assert_eq!(change["resource"], case["resource"]);
    assert_eq!(
        output["payloadHash"],
        digest(
            json!(["submit-for-approval", change])
                .to_string()
                .as_bytes()
        )
    );
    assert!(service
        .server
        .find("POST", "/v2/sharing/selected")
        .is_empty());

    // Running it again sends the same request, which is still waiting.
    let run = home.run(&checkout.root, &["share", &path]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains(&format!(
        "“Ship it” is waiting for a project owner's review in Team. Request {}.",
        change["id"].as_str().unwrap()
    )));
}

#[test]
fn read_only_sign_ins_cannot_share() {
    let service = Service::start(false, "member", Answer::Publish);
    let (home, checkout) = setup(&service, true);
    let case = service.case("memory");
    let path = place(&home, &checkout, &case);
    // The connection turned read-only after sign-in. The stored grant is
    // stale and `THENCEE_TOKEN` has none, so both ask the service.
    service.grant.lock().unwrap()["write"] = json!(false);
    let before = service.server.requests().len();
    let origin = service.server.origin.clone();
    for variables in [
        vec![],
        vec![
            ("THENCEE_TOKEN", OTHER_CREDENTIAL),
            ("THENCEE_SERVER", origin.as_str()),
        ],
    ] {
        let run = home.run_with(&checkout.root, &["share", &path], &variables);
        assert_eq!(run.code, 1, "{}", run.stdout);
        assert!(
            run.stderr.contains("This thencee sign-in is read-only.")
                && run.stderr.contains("Save changes from the thencee CLI"),
            "{}",
            run.stderr
        );
    }
    // Only the grant was read; nothing was sent.
    let sent: Vec<_> = service.server.requests()[before..]
        .iter()
        .map(|request| format!("{} {}", request.method, request.path()))
        .collect();
    assert_eq!(sent, ["GET /v2/cli/credential", "GET /v2/cli/credential"]);
}

#[test]
fn unchanged_items_are_not_shared_again() {
    let service = Service::start(false, "member", Answer::Publish);
    let (home, checkout) = setup(&service, true);
    let case = service.case("skill");
    let path = place(&home, &checkout, &case);
    let run = home.run(&checkout.root, &["share", &path]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("Shared “review” with Team."));
    let before = service.server.requests().len();

    // The shared revision now has these files, so there's nothing to send.
    for _ in 0..2 {
        let run = home.run(&checkout.root, &["share", &path, "--json"]);
        assert_eq!(run.code, 0, "{}", run.stderr);
        let output = run.json();
        assert_eq!(output["status"], "already_shared");
        assert_eq!(output["baseRevision"], 1);
    }
    let run = home.run(&checkout.root, &["share", &path]);
    assert_eq!(
        run.stdout,
        "Already shared; no changes to “review” in Team.\n"
    );
    // Nor is the metadata that Finder, Explorer and archives leave behind,
    // `Icon\r` included where the file system allows its name.
    let mut metadata = vec![".DS_Store", "Thumbs.db", "__MACOSX/._SKILL.md"];
    if cfg!(unix) {
        metadata.push("Icon\r");
    }
    for name in metadata {
        checkout.write(&format!("{path}/{name}"), "metadata");
    }
    let run = home.run(&checkout.root, &["share", &path, "--json"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.json()["status"], "already_shared");
    assert!(service.server.requests()[before..]
        .iter()
        .all(|request| request.method == "GET"));

    // A changed file is shared as the next revision.
    checkout.write(
        &format!("{path}/SKILL.md"),
        "---\nname: review\ndescription: Review a change\n---\nRead the tests first.\n",
    );
    let run = home.run(&checkout.root, &["share", &path, "--json"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.json()["status"], "published");
    assert_eq!(run.json()["baseRevision"], 1);
}

#[test]
fn unanswered_shares_are_safe_to_repeat() {
    let service = Service::start(
        false,
        "member",
        Answer::Fail(
            502,
            json!({"error":"Service unavailable","code":"unavailable"}),
        ),
    );
    let (home, checkout) = setup(&service, true);
    let case = service.case("memory");
    let path = place(&home, &checkout, &case);
    let run = home.run(&checkout.root, &["share", &path, "--json"]);
    assert_eq!(run.code, 1);
    let message = run.json()["error"]["message"].as_str().unwrap().to_owned();
    assert!(
        message.contains("It's safe to run the same command again; the request ID stays"),
        "{message}"
    );
}

#[test]
fn refusals_say_what_the_service_said() {
    let contract = fixture("cli-login.json");
    let refusals = [
        ("readOnly", "Save changes from the thencee CLI"),
        ("projectNotGranted", "Project access denied"),
        (
            "kindNotGranted",
            "This thencee sign-in can't save this kind of item.",
        ),
    ];
    for (name, message) in refusals {
        let error = &contract["errors"][name];
        let status = error["status"].as_u64().unwrap() as u16;
        let service = Service::start(false, "member", Answer::Fail(status, error["body"].clone()));
        let (home, checkout) = setup(&service, true);
        let path = place(&home, &checkout, &service.case("memory"));
        let run = home.run(&checkout.root, &["share", &path]);
        assert_eq!(run.code, 1);
        assert!(run.stderr.contains(message), "{name}: {}", run.stderr);
        assert!(!run.stderr.contains("HTTP 403"), "{}", run.stderr);
        assert!(!run.stderr.contains("safe to run"));
    }

    // A refusal without a code shows the service's words, not a status.
    let service = Service::start(
        false,
        "member",
        Answer::Fail(403, json!({"error":"Resource access denied"})),
    );
    let (home, checkout) = setup(&service, true);
    let path = place(&home, &checkout, &service.case("memory"));
    let run = home.run(&checkout.root, &["share", &path]);
    assert_eq!(run.code, 1);
    assert_eq!(run.stderr.trim_end(), "thencee: Resource access denied");

    // The service's words can't drive the terminal.
    let service = Service::start(
        false,
        "member",
        Answer::Fail(
            403,
            json!({"error":"\u{1b}[2J\u{1b}]0;Owned\u{7}Resource \u{1b}[31maccess\u{1b}[0m denied\r"}),
        ),
    );
    let (home, checkout) = setup(&service, true);
    let path = place(&home, &checkout, &service.case("memory"));
    let run = home.run(&checkout.root, &["share", &path]);
    assert_eq!(run.code, 1);
    assert_eq!(run.stderr, "thencee: Resource access denied\n");
}

#[test]
fn a_refused_device_is_not_registered_again() {
    let service = Service::start(false, "member", Answer::Publish);
    let (home, checkout) = setup(&service, true);
    let path = place(&home, &checkout, &service.case("memory"));
    service.refuse_devices.store(true, Ordering::SeqCst);
    let run = home.run(&checkout.root, &["share", &path]);
    assert_eq!(run.code, 1);
    assert!(
        run.stderr.contains("Invalid request (HTTP 400)"),
        "{}",
        run.stderr
    );
    assert_eq!(service.server.find("POST", "/v2/devices").len(), 1);
    assert!(service
        .server
        .find("POST", "/v2/sharing/selected")
        .is_empty());
}

/// A refused upload's answer is read only up to 64 KiB, as every error
/// answer is.
#[test]
fn a_refused_upload_is_read_only_so_far() {
    let service = Service::start(false, "member", Answer::Publish);
    let (home, checkout) = setup(&service, true);
    let path = place(&home, &checkout, &service.case("memory"));
    service.refuse_uploads.store(true, Ordering::SeqCst);
    let run = home.run(&checkout.root, &["share", &path]);
    assert_eq!(run.code, 1);
    assert_eq!(
        run.stderr,
        "thencee: The server refused the request (HTTP 500).\n"
    );
    assert!(service
        .server
        .find("POST", "/v2/sharing/selected")
        .is_empty());
}

#[test]
fn project_rules_are_checked_before_sending() {
    let service = Service::start(true, "member", Answer::Publish);
    *service.catalog.lock().unwrap() =
        json!({"owner":false,"access":{"plan":{"create":"read"},"skill":{"create":"hidden"}}});
    let (home, checkout) = setup(&service, true);
    for (kind, words) in [("plan", "plans"), ("skill", "skills")] {
        let path = place(&home, &checkout, &service.case(kind));
        let run = home.run(&checkout.root, &["share", &path]);
        assert_eq!(run.code, 1);
        assert!(
            run.stderr.contains(&format!(
                "Team doesn't let you share {words}. Ask a project owner for access."
            )),
            "{}",
            run.stderr
        );
    }
    assert!(service
        .server
        .requests()
        .iter()
        .all(|request| request.method != "PUT"
            && request.path() != "/v2/sharing/selected"
            && request.json()["action"] != "submit"));
}

/// The service caps a project's rules at the sign-in's grant, so a kind the
/// grant leaves out is the sign-in's doing, not the project's.
#[test]
fn kinds_outside_the_grant_are_the_sign_ins() {
    let refusal = fixture("cli-login.json")["errors"]["kindNotGranted"].clone();
    let service = Service::start(true, "member", Answer::Fail(403, refusal["body"].clone()));
    service.grant.lock().unwrap()["kinds"] = json!(["skill"]);
    *service.catalog.lock().unwrap() = json!({"owner":false,"access":{
        "plan":{"mode":"read","create":"hidden"},
        "skill":{"mode":"publish","create":"publish"}}});
    let (home, checkout) = setup(&service, true);
    let path = place(&home, &checkout, &service.case("plan"));
    let run = home.run(&checkout.root, &["share", &path]);
    assert_eq!(run.code, 1);
    assert!(
        run.stderr.contains(
            "This thencee sign-in can't share plans, because its Hosted MCP connection leaves them out."
        ),
        "{}",
        run.stderr
    );
    assert!(!run.stderr.contains("Team"), "{}", run.stderr);
    assert!(service
        .server
        .requests()
        .iter()
        .all(|request| request.method != "PUT"
            && request.path() != "/v2/sharing/selected"
            && request.json()["action"] != "submit"));
}

/// A consumer is told so, whether the project list or the service says it.
#[test]
fn consumers_are_told_to_ask_for_contributor() {
    let member = "You're a consumer in Team, so you can pull its shared items but can't share. Ask its Owner or an Admin to make you a contributor.";
    let admin = "You're a consumer in Team, so you can pull its shared items but can't share. Ask its Owner to make you a contributor.";
    for (role, message) in [("member", member), ("admin", admin)] {
        // The service refuses with its unchanged words and a code.
        let refusal = json!({"error":"Resource access denied","code":"knowledge_role_consumer"});
        let service = Service::start(true, role, Answer::Fail(403, refusal));
        let (home, checkout) = setup(&service, true);
        let path = place(&home, &checkout, &service.case("skill"));
        let run = home.run(&checkout.root, &["share", &path]);
        assert_eq!(run.code, 1);
        assert_eq!(run.stderr.trim_end(), format!("thencee: {message}"));
        assert_eq!(service.server.find("POST", "/v2/sharing/selected").len(), 1);

        // A project list that names the role stops the share before sending.
        let service = Service::start(true, role, Answer::Publish);
        service.projects.lock().unwrap()[0]["knowledgeRole"] = json!("consumer");
        let (home, checkout) = setup(&service, true);
        let path = place(&home, &checkout, &service.case("skill"));
        let run = home.run(&checkout.root, &["share", &path, "--json"]);
        assert_eq!(run.code, 1);
        assert_eq!(run.json()["error"]["message"], message);
        assert!(service
            .server
            .requests()
            .iter()
            .all(|request| request.method != "PUT"
                && request.path() != "/v2/sharing/selected"
                && request.json()["action"] != "submit"));
    }
}

#[test]
fn only_known_kinds_of_files_are_shared() {
    let service = Service::start(false, "member", Answer::Publish);
    let (home, checkout) = setup(&service, true);
    checkout.write("README.md", "Hello\n");
    let run = home.run(&checkout.root, &["share", "README.md"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("This path isn't one of them."));

    checkout.write(".claude/skills/secret/SKILL.md", "A skill\n");
    checkout.write(".claude/skills/secret/.env", "TOKEN=1\n");
    let run = home.run(&checkout.root, &["share", ".claude/skills/secret"]);
    assert_eq!(run.code, 1);
    assert!(
        run.stderr.contains("Secret files cannot be included"),
        "{}",
        run.stderr
    );

    checkout.write(".gitignore", "CLAUDE.md\n");
    checkout.write("CLAUDE.md", "Ignored\n");
    let run = home.run(&checkout.root, &["share", "CLAUDE.md"]);
    assert_eq!(run.code, 1);
    assert!(
        run.stderr.contains("Git ignores CLAUDE.md"),
        "{}",
        run.stderr
    );
    assert!(service
        .server
        .find("POST", "/v2/sharing/selected")
        .is_empty());
}

#[test]
fn files_git_takes_back_with_a_negated_rule_are_shared() {
    let service = Service::start(false, "member", Answer::Publish);
    let (home, checkout) = setup(&service, true);
    checkout.write(".gitignore", "*.md\n!CLAUDE.md\n");
    checkout.write("CLAUDE.md", "Run the tests first.\n");
    let run = home.run(&checkout.root, &["share", "CLAUDE.md"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert_eq!(service.server.find("POST", "/v2/sharing/selected").len(), 1);

    checkout.write("AGENTS.md", "Ignored\n");
    let run = home.run(&checkout.root, &["share", "AGENTS.md"]);
    assert_eq!(run.code, 1);
    assert!(
        run.stderr.contains("Git ignores AGENTS.md"),
        "{}",
        run.stderr
    );
}

#[test]
fn paths_and_projects_that_may_hold_secrets_arent_repeated() {
    let service = Service::start(false, "member", Answer::Publish);
    let (home, checkout) = setup(&service, true);
    let token = "a1".repeat(32);
    for path in [
        format!("https://dashboard.tryorka.ai/handoff/{token}"),
        format!("dashboard.tryorka.ai/handoff/{token}"),
    ] {
        let run = home.run(&checkout.root, &["share", &path]);
        assert_eq!(run.code, 1);
        assert!(
            run.stderr.contains("Can't find that file or folder."),
            "{}",
            run.stderr
        );
        assert!(!run.stderr.contains(&token), "{}", run.stderr);
    }
    // A path without one still shows, to point at the typo.
    let run = home.run(&checkout.root, &["share", "READNE.md"]);
    assert!(
        run.stderr.contains("Can't find READNE.md."),
        "{}",
        run.stderr
    );

    checkout.write("CLAUDE.md", "Instructions\n");
    let run = home.run(&checkout.root, &["share", "CLAUDE.md", "--project", &token]);
    assert_eq!(run.code, 1);
    assert!(
        run.stderr
            .contains("That project isn't available to this sign-in."),
        "{}",
        run.stderr
    );
    assert!(!run.stderr.contains(&token), "{}", run.stderr);
    assert!(service
        .server
        .find("POST", "/v2/sharing/selected")
        .is_empty());
}
