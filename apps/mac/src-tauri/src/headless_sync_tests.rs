use super::*;
use crate::tests::Fixture;
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

fn args(flags: &[&str]) -> Vec<String> {
    ["Orka", "--orka-sync"]
        .iter()
        .chain(flags)
        .map(|flag| flag.to_string())
        .collect()
}

fn parse(flags: &[&str]) -> Result<Request, Failure> {
    Request::parse(&args(flags)[2..])
}

/// Runs the app with `launch` the way `main` does, and gives the exit code
/// with what it printed on stdout and stderr.
fn printed(launch: &[&str]) -> (Option<i32>, String, String) {
    let mut launch: Vec<String> = std::iter::once(&"Orka")
        .chain(launch)
        .map(|arg| arg.to_string())
        .collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run_to(&mut launch, &mut out, &mut err);
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

/// A launch gate that fails the test if anything gets as far as the locks.
fn no_launch() -> db::Result<Option<()>> {
    panic!("the launch gate took the storage and update locks")
}

fn proceed() -> db::Result<Option<()>> {
    Ok(Some(()))
}

/// Every file under `root`, with its size and modification time.
fn files(root: &Path) -> Vec<(PathBuf, u64, std::time::SystemTime)> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory).unwrap() {
            let entry = entry.unwrap();
            let metadata = fs::symlink_metadata(entry.path()).unwrap();
            if metadata.is_dir() {
                pending.push(entry.path());
            }
            found.push((entry.path(), metadata.len(), metadata.modified().unwrap()));
        }
    }
    found.sort();
    found
}

/// A request the fake service received: method, path and JSON body.
type Received = (String, String, Value);

/// A fixed response's method and path prefix, status and JSON body.
type Answer = (&'static str, u16, Value);

/// What the fake service does when a request arrives, before it answers: a
/// method and path prefix, and what to run.
type Hook = (&'static str, Box<dyn FnMut() + Send>);

/// A fake Orka service for whole sync passes. It lists `catalog`, accepts
/// every upload into its first project, serves blobs back, takes sync reports,
/// and records each request. A teammate's edit of the last upload arrives with
/// the next pull.
///
/// Like the service, it keeps one item at each kind, path and source, and
/// refuses to create another there. It takes an edit of a skill, and of a plan
/// or instructions in a governed project, only at the item's current
/// revision. A governed project's first pull, which names no permission
/// revision, resets the cache to the items the team has.
pub(crate) struct Service {
    pub(crate) origin: String,
    received: Arc<Mutex<Vec<Received>>>,
    teammate: Arc<Mutex<Option<Vec<u8>>>>,
    /// The items the team has, the ones this Mac created too, which a first
    /// pull brings.
    team: Arc<Mutex<Vec<Value>>>,
    /// Items a teammate published since, which the next pull brings.
    published: Arc<Mutex<Vec<Value>>>,
    /// Routes that fail: a path prefix and the status it answers with.
    failing: Arc<Mutex<Vec<(&'static str, u16)>>>,
    answers: Arc<Mutex<Vec<Answer>>>,
    hooks: Arc<Mutex<Vec<Hook>>>,
    /// Whether `GET /v2/instance` advertises `syncHeartbeat: 1`.
    heartbeat: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Service {
    pub(crate) fn start(catalog: Vec<Value>) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let received = Arc::new(Mutex::new(Vec::new()));
        let teammate = Arc::new(Mutex::new(None::<Vec<u8>>));
        let team = Arc::new(Mutex::new(Vec::<Value>::new()));
        let published = Arc::new(Mutex::new(Vec::<Value>::new()));
        let failing = Arc::new(Mutex::new(Vec::<(&'static str, u16)>::new()));
        let answers = Arc::new(Mutex::new(Vec::<Answer>::new()));
        let hooks = Arc::new(Mutex::new(Vec::<Hook>::new()));
        let heartbeat = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let (log, edit, items, news, fails, set, hooked, beats, stopped) = (
            Arc::clone(&received),
            Arc::clone(&teammate),
            Arc::clone(&team),
            Arc::clone(&published),
            Arc::clone(&failing),
            Arc::clone(&answers),
            Arc::clone(&hooks),
            Arc::clone(&heartbeat),
            Arc::clone(&stop),
        );
        let governed = catalog
            .first()
            .is_some_and(|project| project["governed"] == true);
        let thread = std::thread::spawn(move || {
            let mut blobs = HashMap::<String, Vec<u8>>::new();
            let mut uploaded = Value::Null;
            while !stopped.load(Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                let (method, path, body) = read(&mut stream);
                let json_body = serde_json::from_slice(&body).unwrap_or(Value::Null);
                log.lock()
                    .unwrap()
                    .push((method.clone(), path.clone(), json_body.clone()));
                let route = format!("{method} {path}");
                for (prefix, hook) in hooked.lock().unwrap().iter_mut() {
                    if route.starts_with(*prefix) {
                        hook();
                    }
                }
                let reply = |stream: &mut std::net::TcpStream, status: u16, bytes: &[u8]| {
                    let head = format!(
                        "HTTP/1.1 {status} Response\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        bytes.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(bytes);
                };
                let failure = fails
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|(prefix, _)| path.starts_with(prefix))
                    .map(|(_, status)| *status);
                if let Some(status) = failure {
                    let error = match status {
                        401 => br#"{"error":"Session expired"}"#.as_slice(),
                        403 => br#"{"error":"Sharing isn't allowed in this project"}"#.as_slice(),
                        _ => br#"{"error":"Service unavailable"}"#.as_slice(),
                    };
                    reply(&mut stream, status, error);
                    continue;
                }
                let answer = set
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|(prefix, _, _)| route.starts_with(prefix))
                    .map(|(_, status, answer)| (*status, answer.clone()));
                if let Some((status, answer)) = answer {
                    reply(&mut stream, status, answer.to_string().as_bytes());
                    continue;
                }
                let hash = path.rsplit('/').next().unwrap_or("").to_owned();
                let response = match (method.as_str(), path.as_str()) {
                    ("PUT", p) if p.starts_with("/v2/blobs/") => {
                        blobs.insert(hash, body);
                        json!({"ok": true})
                    }
                    ("GET", p) if p.starts_with("/v2/blobs/") => {
                        match blobs.get(&hash) {
                            Some(bytes) => reply(&mut stream, 200, bytes),
                            None => reply(&mut stream, 404, b"{}"),
                        }
                        continue;
                    }
                    ("GET", p) if p.starts_with("/v2/projects/capabilities") => json!({}),
                    ("GET", p) if p.starts_with("/v2/projects") => json!(catalog),
                    ("GET", "/v2/devices") => json!([]),
                    ("GET", "/v2/instance") => {
                        let mut instance = json!({"version": 1, "auth": {"password": true}});
                        if beats.load(Ordering::Relaxed) {
                            instance["syncHeartbeat"] = json!(1);
                        }
                        instance
                    }
                    ("POST", "/v2/sync/report") => json!({"ok": true}),
                    ("GET", p) if p.starts_with("/v2/sync/pull") => {
                        let query = |name: &str| {
                            p.split(['?', '&'])
                                .find_map(|pair| pair.strip_prefix(name))
                                .map(str::to_owned)
                        };
                        let cursor: u64 = query("cursor=")
                            .and_then(|cursor| cursor.parse().ok())
                            .unwrap_or(0);
                        // A permission revision other than the project's
                        // resets the cache to the team's items, as a first
                        // pull of a governed project does.
                        let reset = governed && query("policyRevision=").as_deref() != Some("1");
                        let first = (cursor == 0 || reset).then(|| items.lock().unwrap().clone());
                        let later = std::mem::take(&mut *news.lock().unwrap());
                        let mut events: Vec<_> = first
                            .into_iter()
                            .flatten()
                            .chain(later.into_iter().filter(|_| !reset && cursor != 0))
                            .map(|resource| json!({"resource": resource, "conflicts": [], "related": [], "activity": null}))
                            .collect();
                        if let Some(bytes) = edit.lock().unwrap().take() {
                            let hash = db::digest(&bytes);
                            uploaded["revision"] =
                                json!(uploaded["revision"].as_u64().unwrap() + 1);
                            uploaded["files"][0]["hash"] = json!(hash);
                            uploaded["files"][0]["size"] = json!(bytes.len());
                            blobs.insert(hash, bytes);
                            for item in items.lock().unwrap().iter_mut() {
                                if item["resourceId"] == uploaded["resourceId"] {
                                    *item = uploaded.clone();
                                }
                            }
                            events.push(json!({"resource": uploaded, "conflicts": [], "related": [], "activity": null}));
                        }
                        json!({"events": events, "cursor": cursor + events.len() as u64, "hasMore": false, "reset": reset, "policyRevision": 1, "requests": [], "presence": []})
                    }
                    ("POST", "/v2/sync/push") => {
                        let mut resource = json_body["resource"].clone();
                        resource["revision"] = json!(1);
                        resource["projectId"] = catalog[0]["id"].clone();
                        let mut team = items.lock().unwrap();
                        let at_path = team.iter_mut().find(|item| {
                            item["kind"] == resource["kind"]
                                && item["logicalPath"] == resource["logicalPath"]
                                && item["sourceId"].as_str().unwrap_or("")
                                    == resource["sourceId"].as_str().unwrap_or("")
                        });
                        if let Some(item) = at_path {
                            if item["resourceId"] != resource["resourceId"] {
                                reply(
                                    &mut stream,
                                    409,
                                    br#"{"error":"Resource path already exists; edit the accepted resource"}"#,
                                );
                                continue;
                            }
                            let instructions = item["kind"] == "memory"
                                && item["source"] == "shared"
                                && item["logicalPath"]
                                    .as_str()
                                    .is_some_and(|path| path.starts_with("instructions/"));
                            let exact = item["kind"] == "skill"
                                || (governed && (item["kind"] == "plan" || instructions));
                            if exact && json_body["baseRevision"] != item["revision"] {
                                reply(
                                    &mut stream,
                                    409,
                                    br#"{"error":"Resource changed; refresh and review the exact version again"}"#,
                                );
                                continue;
                            }
                            resource["revision"] = json!(item["revision"].as_u64().unwrap() + 1);
                            *item = resource.clone();
                        } else {
                            team.push(resource.clone());
                        }
                        uploaded = resource;
                        json!({"conflict": false, "event": {"resource": uploaded, "conflicts": [], "related": [], "activity": null}})
                    }
                    _ => json!({}),
                };
                reply(&mut stream, 200, response.to_string().as_bytes());
            }
        });
        Self {
            origin,
            received,
            teammate,
            team,
            published,
            failing,
            answers,
            hooks,
            heartbeat,
            stop,
            thread: Some(thread),
        }
    }

    /// Requests whose method and path start with `route` run `hook` before
    /// the service answers them.
    pub(crate) fn before(&self, route: &'static str, hook: impl FnMut() + Send + 'static) {
        self.hooks.lock().unwrap().push((route, Box::new(hook)));
    }

    /// Requests whose path starts with `prefix` fail with `status`.
    pub(crate) fn fail(&self, prefix: &'static str, status: u16) {
        self.failing.lock().unwrap().push((prefix, status));
    }

    fn recover(&self) {
        self.failing.lock().unwrap().clear();
    }

    /// Requests whose method and path start with `route`, such as
    /// `"POST /v2/sessions/reconcile"`, get `answer`.
    fn answer(&self, route: &'static str, answer: Value) {
        self.answer_with_status(route, 200, answer);
    }

    fn answer_with_status(&self, route: &'static str, status: u16, answer: Value) {
        self.answers.lock().unwrap().push((route, status, answer));
    }

    pub(crate) fn advertise_heartbeat(&self) {
        self.heartbeat.store(true, Ordering::Relaxed);
    }

    /// The bodies of the sync reports sent so far.
    fn reports(&self) -> Vec<Value> {
        self.received
            .lock()
            .unwrap()
            .iter()
            .filter(|(method, path, _)| method == "POST" && path == "/v2/sync/report")
            .map(|(_, _, body)| body.clone())
            .collect()
    }

    /// A teammate replaces the last uploaded file with `bytes`.
    fn teammate_edits(&self, bytes: &[u8]) {
        *self.teammate.lock().unwrap() = Some(bytes.to_vec());
    }

    /// The team has `resource` already.
    fn team_has(&self, resource: &Value) {
        self.team.lock().unwrap().push(resource.clone());
    }

    /// A teammate publishes `resource`, which the next pull brings.
    fn teammate_publishes(&self, resource: &Value) {
        self.team_has(resource);
        self.published.lock().unwrap().push(resource.clone());
    }

    pub(crate) fn routes(&self) -> Vec<String> {
        self.received
            .lock()
            .unwrap()
            .iter()
            .map(|(method, path, _)| format!("{method} {path}"))
            .collect()
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Reads one request: method, path and body.
fn read(stream: &mut std::net::TcpStream) -> (String, String, Vec<u8>) {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    let end = loop {
        let read = stream.read(&mut chunk).unwrap_or(0);
        if read == 0 {
            break buffer.len();
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(at) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break at + 4;
        }
    };
    let head = String::from_utf8_lossy(&buffer[..end]).to_string();
    let length = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    while buffer.len() < end + length {
        let read = stream.read(&mut chunk).unwrap_or(0);
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
    let mut line = head.lines().next().unwrap_or("").split_whitespace();
    let method = line.next().unwrap_or("").to_owned();
    let path = line.next().unwrap_or("").to_owned();
    (
        method,
        path,
        buffer[end..(end + length).min(buffer.len())].to_vec(),
    )
}

/// The fixture signed in to `origin`, with its project in the account's cache.
fn sign_in(f: &mut Fixture, origin: &str) -> String {
    let owner = db::get(&f.db, "user").unwrap().as_str().unwrap().to_owned();
    db::set(&f.db, "config", &json!({"apiUrl": origin})).unwrap();
    crate::test_support::install_memory_keychain();
    crate::auth::test_session(&json!({
        "user": {"id": owner},
        "access_token": "test-token",
        "refresh_token": "test-refresh",
        "expires_at": i64::MAX
    }))
    .unwrap();
    f.db = db::open().unwrap();
    let id = f.project["id"].as_str().unwrap().to_owned();
    db::upsert(&f.db, "projects", &id, &id, &f.project).unwrap();
    owner
}

/// The test host, with an app update installing while `installing` is set.
/// Only the thread that puts it in place sees it.
pub(crate) struct Updates {
    pub(crate) installing: AtomicBool,
    start_after_check: AtomicBool,
}

impl Updates {
    pub(crate) fn replace() -> (&'static Self, crate::host::Replaced) {
        let updates: &'static Self = Box::leak(Box::new(Self {
            installing: AtomicBool::new(false),
            start_after_check: AtomicBool::new(false),
        }));
        (updates, crate::host::replace(updates))
    }
}

impl crate::host::Host for Updates {
    fn tokens(&self) -> &dyn crate::host::TokenSource {
        crate::test_host().tokens()
    }
    fn account_changing(&self, reason: &str) -> db::Result<()> {
        crate::test_host().account_changing(reason)
    }
    fn account_changed(&self) {
        crate::test_host().account_changed();
    }
    fn record_usage(
        &self,
        account: &str,
        origin: &str,
        names: &[&str],
        limited: Option<crate::host::LimitedSignal>,
    ) {
        crate::test_host().record_usage(account, origin, names, limited);
    }
    fn update_pending(&self) -> bool {
        let pending = self.installing.load(Ordering::Relaxed);
        if self.start_after_check.swap(false, Ordering::Relaxed) {
            self.installing.store(true, Ordering::Relaxed);
        }
        pending
    }
    fn profile(&self) -> &str {
        crate::test_host().profile()
    }
    fn executable(&self) -> std::io::Result<PathBuf> {
        crate::test_host().executable()
    }
    fn capabilities(&self, origin: String) -> crate::host::CapabilitiesFuture<'_> {
        crate::test_host().capabilities(origin)
    }
    fn signed_in_user(&self) -> db::Result<Value> {
        crate::test_host().signed_in_user()
    }
    fn record_outcome(&self, account: &str, origin: &str, name: &'static str) {
        crate::test_host().record_outcome(account, origin, name);
    }
}

fn exit(result: &Result<Value, Failure>) -> (i32, Value) {
    match result {
        Ok(synced) => (0, synced.clone()),
        Err(failure) => (failure.exit_code(), failure.json()),
    }
}

#[test]
fn a_bare_orka_sync_keeps_its_old_behaviour() {
    assert_eq!(flags(&args(&[])), None);
    assert_eq!(flags(&args(&["--orka-try-launch"])), None);
    assert_eq!(
        flags(&["Orka".into(), "--orka-agent".into(), "--json".into()]),
        None
    );
    assert_eq!(flags(&args(&["--json"])), Some(vec!["--json".to_string()]));
    assert_eq!(
        flags(&args(&["--orka-try-launch", "--json"])),
        Some(vec!["--json".to_string()])
    );
}

#[test]
fn flags_parse_and_bad_usage_exits_2() {
    let (account, project) = (Uuid::new_v4(), Uuid::new_v4());
    assert_eq!(
        parse(&[
            "--json",
            "--expect-account",
            &account.to_string().to_uppercase(),
            "--expect-service",
            "https://API.example.com:443/",
            "--project",
            &project.to_string().to_uppercase(),
        ])
        .unwrap(),
        Request {
            json: true,
            account: Some(account),
            service: Some("https://api.example.com".into()),
            project: Some(project.to_string()),
            wait: None,
        }
    );
    assert_eq!(
        parse(&["--expect-service", "http://localhost:8787"])
            .unwrap()
            .service
            .as_deref(),
        Some("http://localhost:8787")
    );
    for (flags, problem) in [
        (vec!["--verbose"], "--verbose isn't an option."),
        (vec!["--project", "nope"], "nope isn't a project ID."),
        (vec!["--json", "--json"], "--json is given twice."),
        (vec!["--expect-account"], "--expect-account needs a value."),
        (vec!["--expect-account", "me"], "me isn't an account ID."),
        (
            vec!["--expect-service", "http://example.com"],
            "http://example.com isn't a service URL.",
        ),
        (
            vec!["--expect-service", "https://example.com/?q=1"],
            "https://example.com/?q=1 isn't a service URL.",
        ),
        (
            vec![
                "--expect-account",
                &account.to_string(),
                "--expect-account",
                &account.to_string(),
            ],
            "--expect-account is given twice.",
        ),
    ] {
        let failure = parse(&flags).unwrap_err();
        assert_eq!(failure, Failure::Usage(problem.into()), "{flags:?}");
        assert_eq!(failure.exit_code(), 2);
        assert_eq!(failure.json()["error"]["code"], "usage");
        assert_eq!(
            failure.json()["error"]["message"],
            format!("{problem} {USAGE}")
        );
    }
}

#[test]
fn an_app_without_a_signed_in_account_exits_3_before_any_lock() {
    let f = Fixture::new();
    db::set(
        &f.db,
        "config",
        &json!({"apiUrl": "https://api.example.com"}),
    )
    .unwrap();
    let request = parse(&["--json", "--expect-account", &Uuid::new_v4().to_string()]).unwrap();
    let (code, output) = exit(&request.execute(no_launch));
    assert_eq!(code, 3);
    assert_eq!(output["error"]["code"], "not_signed_in");
}

#[test]
fn a_mismatched_account_or_service_exits_4_without_a_lock_or_a_write() {
    let mut f = Fixture::new();
    let owner = sign_in(&mut f, "https://api.example.com");
    let home = PathBuf::from(std::env::var_os("ORKA_TEST_HOME").unwrap());
    let before = files(&home);
    let other = Uuid::new_v4().to_string();

    let request = parse(&["--json", "--expect-account", &other]).unwrap();
    let (code, output) = exit(&request.execute(no_launch));
    assert_eq!(code, 4);
    assert_eq!(output["error"]["code"], "account_mismatch");
    assert_eq!(output["error"]["appAccount"], owner);
    assert_eq!(output["error"]["expected"], other);

    let request = parse(&[
        "--expect-account",
        &owner,
        "--expect-service",
        "https://other.example.com",
    ])
    .unwrap();
    let (code, output) = exit(&request.execute(no_launch));
    assert_eq!(code, 4);
    assert_eq!(output["error"]["code"], "service_mismatch");
    assert_eq!(output["error"]["appService"], "https://api.example.com");
    assert_eq!(output["error"]["expected"], "https://other.example.com");

    assert_eq!(
        files(&home),
        before,
        "a mismatch must not create or change a file"
    );
    assert!(!home.join("orka/sync-slot.lock").exists());
}

#[test]
fn a_service_url_as_settings_keep_it_matches_and_prints_normalized() {
    let mut f = Fixture::new();
    // Settings keep the URL as typed, less a trailing slash.
    let owner = sign_in(&mut f, "https://API.example.com:443");
    let expect = |service: &str| {
        parse(&[
            "--json",
            "--expect-account",
            &owner,
            "--expect-service",
            service,
        ])
        .unwrap()
    };
    assert!(expect("https://api.example.com").guard().is_ok());
    let (code, output) = exit(&expect("https://other.example.com").execute(no_launch));
    assert_eq!(code, 4, "{output}");
    assert_eq!(output["error"]["appService"], "https://api.example.com");
}

#[test]
fn a_pass_prints_the_service_normalized() {
    let mut f = Fixture::new();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin.replace("http://", "HTTP://"));
    let request = parse(&[
        "--json",
        "--expect-account",
        &owner,
        "--expect-service",
        &service.origin,
    ])
    .unwrap();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 0, "{output}");
    assert_eq!(output["service"], service.origin);
}

#[test]
fn only_an_installing_update_exits_5() {
    let mut f = Fixture::new();
    let owner = sign_in(&mut f, "https://api.example.com");
    let request = parse(&["--json", "--expect-account", &owner]).unwrap();
    let (updates, _host) = Updates::replace();

    // The launch gate refused with no update installing: the launcher
    // withdrew this version, or it crashed twice in ten minutes.
    let (code, output) = exit(&request.execute(|| Ok(None::<()>)));
    assert_eq!(code, 1, "{output}");
    assert_eq!(output["error"]["code"], "launch_refused");
    assert_eq!(
        output["error"]["message"],
        "Open Thencee to update or recover it."
    );

    updates.installing.store(true, Ordering::Relaxed);
    let (code, output) = exit(&request.execute(|| Ok(None::<()>)));
    assert_eq!(code, 5, "{output}");
    assert_eq!(output["error"]["code"], "update_in_progress");
    // Without flags, main keeps the old silent exit 0 either way.
    assert_eq!(flags(&args(&[])), None);
}

#[test]
fn a_matching_account_syncs_and_summarizes_each_project() {
    let mut f = Fixture::new();
    let project = f.project["id"].as_str().unwrap().to_owned();
    let agents = f.root.join("AGENTS.md");
    fs::write(&agents, "# Agents\n").unwrap();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    let request = parse(&[
        "--json",
        "--expect-account",
        &owner,
        "--expect-service",
        &service.origin,
    ])
    .unwrap();
    let summary = |pulled: usize, pushed: usize| json!([{"id": project, "name": "test", "pulled": pulled, "pushed": pushed, "conflicts": 0, "errors": []}]);

    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 0, "{output}");
    assert_eq!(output["ok"], true);
    assert_eq!(output["account"], owner);
    assert_eq!(output["service"], service.origin);
    assert!(output["durationMs"].is_u64());
    assert_eq!(
        output["projects"],
        summary(0, 1),
        "the upload isn't counted as pulled"
    );
    assert!(service.routes().contains(&"POST /v2/sync/push".to_string()));

    service.teammate_edits(b"# Agents, edited by a teammate\n");
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 0, "{output}");
    assert_eq!(output["projects"], summary(1, 0));
    assert_eq!(
        fs::read_to_string(&agents).unwrap(),
        "# Agents, edited by a teammate\n"
    );

    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 0, "{output}");
    assert_eq!(output["projects"], summary(0, 0));
}

#[test]
fn intake_push_of_an_unchanged_upload_needs_no_event() {
    let mut f = Fixture::new();
    let project = f.project["id"].as_str().unwrap().to_owned();
    fs::write(f.root.join("AGENTS.md"), "# Agent instructions\n").unwrap();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    service.answer("GET /v2/projects/capabilities", json!({"intake": 1}));
    let id = uuid::Uuid::new_v4().to_string();
    let route = "POST /v2/sync/push?intake=1";
    service.answer(
        route,
        json!({"id":id,"conflict":false,"outcome":"dropped","reason":"unchanged"}),
    );
    let request = parse(&["--json", "--expect-account", &owner]).unwrap();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 0, "{output}");
    assert_eq!(output["projects"][0]["pushed"], 1);
    assert!(service.routes().contains(&route.to_owned()));
    assert!(db::rows(&f.db, "SELECT value FROM outbox", &[])
        .unwrap()
        .is_empty());
    let receipts = db::rows(&f.db, "SELECT value FROM intake_receipts", &[]).unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0]["id"], id);
    assert_eq!(receipts[0]["projectId"], project);
    assert_eq!(receipts[0]["outcome"], "dropped");
}

#[test]
fn queued_intake_replays_frozen_bytes_without_reuploading_blobs() {
    let mut f = Fixture::new();
    let project = f.project["id"].as_str().unwrap().to_owned();
    fs::write(f.root.join("AGENTS.md"), "# Agent instructions\n").unwrap();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    let queued_route = "POST /v2/sync/push?intake=2";
    let replay_route = "POST /v2/sync/push?intake=1";
    let caps = json!({"intake": 1, "intakeQueue": 1});
    let id = uuid::Uuid::new_v4().to_string();
    service.answer("GET /v2/projects/capabilities", caps.clone());
    service.answer_with_status(
        queued_route,
        202,
        json!({"id":id,"outcome":"queued","reason":null}),
    );
    let request = parse(&["--json", "--expect-account", &owner]).unwrap();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 0, "{output}");
    assert_eq!(output["projects"][0]["pushed"], 1);
    let queued = db::rows(&f.db, "SELECT value FROM outbox", &[]).unwrap();
    assert_eq!(queued.len(), 1);
    let saved =
        crate::intake_receipts::Dispatch::load(&f.db, &project, queued[0]["id"].as_str().unwrap())
            .unwrap()
            .unwrap();

    let make_event = || {
        let mut resource = saved.change["resource"].clone();
        resource["revision"] = json!(1);
        resource["projectId"] = json!(project);
        json!({
            "id": id, "outcome": "kept", "reason": null, "conflict": false,
            "event": {"revision": 1, "resource": resource, "conflicts": [], "activity": null},
        })
    };
    service.answers.lock().unwrap().clear();
    service.answer("GET /v2/projects/capabilities", json!({"intake":1}));
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 0, "{output}");
    assert_eq!(
        db::rows(&f.db, "SELECT value FROM outbox", &[]).unwrap(),
        queued
    );

    service.answers.lock().unwrap().clear();
    service.answer("GET /v2/projects/capabilities", caps);
    service.answer(
        queued_route,
        json!({"id":id,"outcome":"kept","reason":null}),
    );
    service.answer(replay_route, make_event());
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 0, "{output}");
    assert!(db::rows(&f.db, "SELECT value FROM outbox", &[])
        .unwrap()
        .is_empty());
    let requests = service.received.lock().unwrap();
    let sent: Vec<_> = requests
        .iter()
        .filter(|(method, path, _)| method == "POST" && path.starts_with("/v2/sync/push"))
        .map(|(_, path, body)| (path.as_str(), body))
        .collect();
    let expected = [
        ("/v2/sync/push?intake=2", &saved.change),
        ("/v2/sync/push?intake=2", &saved.change),
        ("/v2/sync/push?intake=1", &saved.change),
    ];
    assert_eq!(sent, expected);
    assert_eq!(
        requests
            .iter()
            .filter(|(method, _, _)| method == "PUT")
            .count(),
        1
    );
}

#[test]
fn pushed_counts_only_uploads_sent_to_the_service() {
    let mut f = Fixture::new();
    let project = f.project["id"].as_str().unwrap().to_owned();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    // A queued session upload whose redacted replacement drops it: the
    // service cancels the reconcile, and the pass removes the row unsent.
    db::set(&f.db, "sessionOutboxRedactionPrepared", &json!(true)).unwrap();
    service.answer(
        "GET /v2/projects/capabilities",
        json!({"sessionUploadReconcile": 1}),
    );
    service.answer(
        "POST /v2/sessions/reconcile",
        json!({"status": "cancelled"}),
    );
    let id = Uuid::new_v4().to_string();
    let resource = json!({"resourceId": Uuid::new_v4().to_string(), "projectId": project, "kind": "session", "title": "Session", "files": []});
    f.db.execute(
        "INSERT INTO outbox(id,project,path,value) VALUES(?1,?2,'/v2/sync/push',?3)",
        rusqlite::params![
            id,
            project,
            json!({"id": id, "projectId": project, "resource": resource}).to_string()
        ],
    )
    .unwrap();
    db::set(
        &f.db,
        &format!("sessionOutboxRedaction:{id}"),
        &json!({"drop": true}),
    )
    .unwrap();

    let request = parse(&["--json", "--expect-account", &owner]).unwrap();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 0, "{output}");
    assert!(service
        .routes()
        .contains(&"POST /v2/sessions/reconcile".to_string()));
    assert!(!service.routes().contains(&"POST /v2/sync/push".to_string()));
    assert_eq!(
        db::rows(&f.db, "SELECT value FROM outbox", &[]).unwrap(),
        Vec::<Value>::new()
    );
    assert_eq!(output["projects"][0]["pushed"], 0, "{output}");
}

#[test]
fn an_upload_waiting_for_the_owner_s_review_counts_as_pushed() {
    let mut f = Fixture::new();
    let project = f.project["id"].as_str().unwrap().to_owned();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    // An edit of a shared memory that the project's owner reviews first.
    service.answer(
        "GET /v2/projects/capabilities",
        json!({"memoryDecisionPush": 1}),
    );
    let id = Uuid::new_v4().to_string();
    let memory = Uuid::new_v4().to_string();
    let bytes = b"# Launch\nShip on Friday.\n";
    let resource = json!({"resourceId": memory, "projectId": project, "kind": "memory", "source": "shared", "logicalPath": "knowledge/launch.md", "title": "Launch", "deleted": false, "files": [{"path": "content.md", "executable": false, "size": bytes.len(), "hash": db::blob(bytes).unwrap()}]});
    f.db.execute(
        "INSERT INTO outbox(id,project,path,value) VALUES(?1,?2,'/v2/sync/push',?3)",
        rusqlite::params![
            id,
            project,
            json!({"id": id, "projectId": project, "resource": resource}).to_string()
        ],
    )
    .unwrap();
    service.answer(
        "POST /v2/sync/push?memoryDecision=1",
        json!({"status": "approval_required", "request": {"id": id, "projectId": project, "resourceId": memory, "decisionKind": "memory_conflict", "status": "pending"}}),
    );

    let request = parse(&["--json", "--expect-account", &owner]).unwrap();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 0, "{output}");
    assert_eq!(output["projects"][0]["pushed"], 1, "{output}");
    assert_eq!(output["projects"][0]["errors"], json!([]), "{output}");
    let waiting: i64 =
        f.db.query_row(
            "SELECT count(*) FROM outbox WHERE id=?1 AND error=?2",
            rusqlite::params![id, crate::selective_sharing::OWNER_DECISION_PENDING],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(waiting, 1, "the edit waits for the owner's decision");
}

/// A fixture signed in to a service, whose project the service governs with
/// the account as its owner, and which shares new memories and skills, as
/// `--publish` sets it. It gives the account too.
fn governed_fixture() -> (Fixture, Service, String) {
    let mut f = Fixture::new();
    f.project["governed"] = json!(true);
    f.project["sharing"] = json!({"memory": true, "skill": true});
    let service = Service::start(vec![f.project.clone()]);
    service.answer(
        "POST /v2/governance/action",
        json!({"owner": true, "policyRevision": 1, "requests": []}),
    );
    let owner = sign_in(&mut f, &service.origin);
    (f, service, owner)
}

/// Runs `each` once for each way a headless pass reaches a project: over the
/// workspace, and over the project alone as the thencee engine syncs. The
/// fixture is a [`governed_fixture`].
fn governed_passes(mut each: impl FnMut(&Fixture, &Service, &Request)) {
    for project_only in [false, true] {
        let (f, service, owner) = governed_fixture();
        let project = f.project["id"].as_str().unwrap().to_owned();
        let mut flags = vec!["--json", "--expect-account", &owner];
        if project_only {
            flags.extend(["--project", &project]);
        }
        each(&f, &service, &parse(&flags).unwrap());
    }
}

/// Writes a skill called `name` into the fixture's checkout.
fn checkout_skill(f: &Fixture, name: &str, text: &str) {
    let skill = f.root.join(".agents/skills").join(name).join("SKILL.md");
    fs::create_dir_all(skill.parent().unwrap()).unwrap();
    fs::write(&skill, text).unwrap();
}

/// Adds a skill and a Claude memory to the fixture's project.
fn add_skill_and_memory(f: &Fixture) {
    checkout_skill(f, "release", "# Release\nTag, then publish.\n");
    let memory = crate::indexer::claude_memory(&f.root).unwrap();
    fs::create_dir_all(&memory).unwrap();
    fs::write(memory.join("MEMORY.md"), "Releases ship on Fridays.\n").unwrap();
}

/// The kinds of the resources uploaded to the service, sorted.
fn uploaded_kinds(service: &Service) -> Vec<String> {
    let mut kinds: Vec<String> = service
        .received
        .lock()
        .unwrap()
        .iter()
        .filter(|(method, path, _)| method == "POST" && path == "/v2/sync/push")
        .map(|(_, _, body)| body["resource"]["kind"].as_str().unwrap().to_owned())
        .collect();
    kinds.sort();
    kinds
}

#[test]
fn a_governed_project_publishes_a_new_skill_and_memory_in_one_pass() {
    governed_passes(|f, service, request| {
        let (code, output) = exit(&request.execute(proceed));
        assert_eq!(code, 0, "{output}");
        assert_eq!(output["projects"][0]["pushed"], 0, "{output}");

        add_skill_and_memory(f);
        let (code, output) = exit(&request.execute(proceed));
        assert_eq!(code, 0, "{output}");
        assert_eq!(output["projects"][0]["pushed"], 2, "{output}");
        assert_eq!(uploaded_kinds(service), ["memory", "skill"]);
    });
}

#[test]
fn a_fresh_cache_publishes_a_new_skill_and_memory_on_its_first_pass() {
    governed_passes(|f, service, request| {
        add_skill_and_memory(f);
        let (code, output) = exit(&request.execute(proceed));
        assert_eq!(code, 0, "{output}");
        assert_eq!(output["projects"][0]["pushed"], 2, "{output}");
        assert_eq!(uploaded_kinds(service), ["memory", "skill"]);
    });
}

/// A consumer reads the team's items and shares nothing of its own: neither a
/// new skill or memory, nor a checkout's edited copy of a team skill.
#[test]
fn a_consumer_publishes_nothing() {
    for project_only in [false, true] {
        let mut f = Fixture::new();
        f.project["governed"] = json!(true);
        f.project["sharing"] =
            json!({"memory": true, "skill": true, "plan": true, "session": true});
        f.project["role"] = json!("member");
        f.project["knowledgeRoles"] = json!(true);
        f.project["knowledgeRole"] = json!("consumer");
        let service = Service::start(vec![f.project.clone()]);
        let read = json!({"mode": "read", "create": "hidden"});
        let access: serde_json::Map<String, Value> =
            ["instructions", "memory", "skill", "session", "plan"]
                .into_iter()
                .map(|category| (category.to_owned(), read.clone()))
                .collect();
        service.answer(
            "POST /v2/governance/action",
            json!({"owner": false, "role": "member", "governed": true, "knowledgeRoles": true, "knowledgeRole": "consumer", "policyRevision": 1, "requests": [], "access": access}),
        );
        let owner = sign_in(&mut f, &service.origin);
        let project = f.project["id"].as_str().unwrap().to_owned();
        let mut lint = team_skill(&project, "lint", "# Lint\nRun the linter.\n");
        lint["access"] = read.clone();
        service.team_has(&lint);
        checkout_skill(&f, "lint", "# Lint\nRun the linter, then fix it.\n");
        add_skill_and_memory(&f);
        let mut flags = vec!["--json", "--expect-account", &owner];
        if project_only {
            flags.extend(["--project", &project]);
        }
        let request = parse(&flags).unwrap();
        for _ in 0..2 {
            let (code, output) = exit(&request.execute(proceed));
            assert_eq!(code, 0, "{output}");
            assert_eq!(output["projects"][0]["errors"], json!([]), "{output}");
            assert_eq!(output["projects"][0]["pushed"], 0, "{output}");
        }
        assert!(uploaded_kinds(&service).is_empty());
    }
}

/// The account keeps `ids` as Only me, as the service last listed them.
fn keep_only_me(f: &Fixture, owner: &str, ids: Value) {
    let origin = db::get(&f.db, "config").unwrap()["apiUrl"]
        .as_str()
        .unwrap()
        .trim_end_matches('/')
        .to_owned();
    let listing = json!({"scope": [owner, origin], "ids": ids});
    db::set(&f.db, "privateItems", &listing).unwrap();
}

/// An item the account keeps as Only me never reaches the service, also once
/// a teammate publishes an item at its path, which gives the file that item's
/// ID: a plan, a skill or a Claude memory.
#[test]
fn an_only_me_item_stays_on_this_mac_when_a_teammate_publishes_at_its_path() {
    let items = [
        ("plan", "codex", "codex/files/rollout.md", "content.md"),
        ("skill", "shared", "rollout", "SKILL.md"),
        ("memory", "claude", "claude/MEMORY.md", "content.md"),
    ];
    for (kind, source, logical, package) in items {
        for governed in [false, true] {
            let mut f = Fixture::new();
            f.project["governed"] = json!(governed);
            f.project["sharing"] = json!({"memory": true, "skill": true, "plan": true});
            let service = Service::start(vec![f.project.clone()]);
            service.answer(
                "POST /v2/governance/action",
                json!({"owner": true, "policyRevision": 1, "requests": []}),
            );
            let owner = sign_in(&mut f, &service.origin);
            let project = f.project["id"].as_str().unwrap().to_owned();
            let mine = "# Rollout\nMy own notes on who to ask.\n";
            match kind {
                "plan" => {
                    let plans = f.root.join(".codex/plans");
                    fs::create_dir_all(&plans).unwrap();
                    fs::write(plans.join("rollout.md"), mine).unwrap();
                }
                "skill" => checkout_skill(&f, "rollout", mine),
                _ => {
                    let memory = crate::indexer::claude_memory(&f.root).unwrap();
                    fs::create_dir_all(&memory).unwrap();
                    fs::write(memory.join("MEMORY.md"), mine).unwrap();
                }
            }
            let own = crate::sources::resource_id(&f.project, kind, logical).unwrap();
            keep_only_me(&f, &owner, json!([own]));
            let request = parse(&["--json", "--expect-account", &owner]).unwrap();
            exit(&request.execute(proceed));

            let theirs = "# Rollout\nShip on Monday.\n";
            service.teammate_publishes(&json!({"resourceId": Uuid::new_v4().to_string(), "projectId": project, "kind": kind, "source": source, "logicalPath": logical, "title": "rollout", "revision": 1, "deleted": false, "access": {"mode": "publish"}, "files": [{"path": package, "hash": db::blob(theirs.as_bytes()).unwrap(), "size": theirs.len(), "executable": false}]}));
            for _ in 0..2 {
                exit(&request.execute(proceed));
            }
            let sent = db::digest(mine.as_bytes());
            let routes = service.routes();
            assert!(
                !routes.iter().any(|route| route.ends_with(&sent)),
                "{kind}, governed {governed}: {routes:?}"
            );
            assert!(
                !uploaded_kinds(&service).contains(&kind.to_owned()),
                "{kind}, governed {governed}: {routes:?}"
            );
        }
    }
}

/// A skill called `name` that the team has, published from elsewhere with an
/// ID that a checkout's path doesn't give.
fn team_skill(project: &str, name: &str, text: &str) -> Value {
    json!({"resourceId": Uuid::new_v4().to_string(), "projectId": project, "kind": "skill", "source": "shared", "logicalPath": name, "title": name, "revision": 1, "deleted": false, "access": {"mode": "publish"}, "files": [{"path": "SKILL.md", "hash": db::blob(text.as_bytes()).unwrap(), "size": text.len(), "executable": false}]})
}

/// The skills uploaded to the service: each one's name, ID and base revision.
fn uploaded_skills(service: &Service) -> Vec<(String, String, u64)> {
    let mut skills: Vec<_> = service
        .received
        .lock()
        .unwrap()
        .iter()
        .filter(|(method, path, body)| {
            method == "POST" && path == "/v2/sync/push" && body["resource"]["kind"] == "skill"
        })
        .map(|(_, _, body)| {
            let resource = &body["resource"];
            (
                resource["logicalPath"].as_str().unwrap().to_owned(),
                resource["resourceId"].as_str().unwrap().to_owned(),
                body["baseRevision"].as_u64().unwrap(),
            )
        })
        .collect();
    skills.sort();
    skills
}

/// The team has the skills `format` and `lint`, published from elsewhere, and
/// the fixture's checkout holds a copy of each, `lint` edited, with a new
/// skill, `release`. It gives the team's two.
fn copies_of_team_skills(f: &Fixture, service: &Service) -> (Value, Value) {
    let project = f.project["id"].as_str().unwrap();
    let format = team_skill(project, "format", "# Format\nRun the formatter.\n");
    let lint = team_skill(project, "lint", "# Lint\nRun the linter.\n");
    service.team_has(&format);
    service.team_has(&lint);
    checkout_skill(f, "format", "# Format\nRun the formatter.\n");
    checkout_skill(
        f,
        "lint",
        "# Lint\nRun the linter, then fix what it finds.\n",
    );
    checkout_skill(f, "release", "# Release\nTag, then publish.\n");
    (format, lint)
}

/// A pass that can't pull a governed project for the first time checks only
/// its folders, and says that the project waits for its first pull.
#[test]
fn a_pass_says_a_project_waits_for_its_first_pull() {
    governed_passes(|_, service, request| {
        service.fail("/v2/sync/pull", 404);
        let (_, output) = exit(&request.execute(proceed));
        assert_eq!(
            output["projects"][0]["waitingForFirstPull"], true,
            "{output}"
        );

        service.failing.lock().unwrap().clear();
        let (code, output) = exit(&request.execute(proceed));
        assert_eq!(code, 0, "{output}");
        assert_eq!(
            output["projects"][0].get("waitingForFirstPull"),
            None,
            "{output}"
        );
    });
}

/// A governed project's first scan is noted once it scanned after its first
/// pull, not when a pass only checked its folders.
#[test]
fn a_first_scan_is_noted_once_the_scan_after_the_first_pull_ran() {
    governed_passes(|f, service, request| {
        let project = f.project["id"].as_str().unwrap();
        let first_scan = || db::get(&f.db, &format!("firstScan:{project}")).unwrap();
        service.fail("/v2/sync/pull", 404);
        exit(&request.execute(proceed));
        assert_eq!(first_scan(), Value::Null);

        service.failing.lock().unwrap().clear();
        let (code, output) = exit(&request.execute(proceed));
        assert_eq!(code, 0, "{output}");
        assert!(first_scan().is_string());
    });
}

/// A pass lists the local edits of team items that it holds for someone to
/// review: an edited copy of a team skill, and edited team instructions.
#[test]
fn a_pass_lists_the_local_edits_of_team_items_it_holds() {
    governed_passes(|f, service, request| {
        let project = f.project["id"].as_str().unwrap();
        let (_, lint) = copies_of_team_skills(f, service);
        let text = "Run the tests first.\n";
        let instructions = json!({"resourceId": Uuid::new_v4().to_string(), "projectId": project, "kind": "memory", "source": "shared", "logicalPath": "instructions/AGENTS.md", "title": "AGENTS.md", "revision": 1, "deleted": false, "access": {"mode": "publish"}, "files": [{"path": "content.md", "hash": db::blob(text.as_bytes()).unwrap(), "size": text.len(), "executable": false}]});
        service.team_has(&instructions);
        fs::write(
            f.root.join("AGENTS.md"),
            "Run the tests first, then lint.\n",
        )
        .unwrap();

        let (code, output) = exit(&request.execute(proceed));
        assert_eq!(code, 0, "{output}");
        let held = |item: &Value| json!({"resourceId": item["resourceId"], "kind": item["kind"], "logicalPath": item["logicalPath"]});
        assert_eq!(
            output["projects"][0]["heldEdits"],
            json!([held(&instructions), held(&lint)]),
            "{output}"
        );
    });
}

/// A fresh cache's first pass takes a checkout's copies of the team's skills
/// for those skills: it leaves an identical copy as it is, holds an edited one
/// for review as an edit of the team's skill, and publishes only the new one.
#[test]
fn a_fresh_cache_takes_checkout_copies_of_team_skills_for_those_skills() {
    governed_passes(|f, service, request| {
        let (format, lint) = copies_of_team_skills(f, service);
        let (code, output) = exit(&request.execute(proceed));
        assert_eq!(code, 0, "{output}");
        assert_eq!(output["projects"][0]["errors"], json!([]), "{output}");
        let sent = uploaded_skills(service);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!((sent[0].0.as_str(), sent[0].2), ("release", 0));
        let id = |skill: &Value| skill["resourceId"].as_str().unwrap().to_owned();
        let state = |skill: &Value| {
            crate::indexer::binding(&f.db, &id(skill)).unwrap()["installationState"].clone()
        };
        assert_eq!(state(&format), "current");
        assert_eq!(state(&lint), "locally_modified");
        assert_eq!(
            db::rows(
                &f.db,
                "SELECT json_quote(error) FROM errors WHERE source=?",
                &[&id(&lint)]
            )
            .unwrap(),
            [json!(crate::skill_reconciliation::LOCAL_EDITS)]
        );
        let drafted = db::rows(
            &f.db,
            "SELECT json_quote(json_extract(value,'$.resource.resourceId')) FROM drafts
             WHERE json_extract(value,'$.resource.logicalPath') IN ('format','lint')",
            &[],
        )
        .unwrap();
        assert!(
            drafted
                .iter()
                .all(|draft| [id(&format), id(&lint)].iter().any(|team| draft == team)),
            "no draft takes a copy for a new item: {drafted:?}"
        );

        let (code, output) = exit(&request.execute(proceed));
        assert_eq!(code, 0, "{output}");
        assert_eq!(uploaded_skills(service), sent, "nothing is sent twice");
    });
}

/// The app's first sync of such a checkout, and the sync after it, which
/// sends what the first queued, take the copies for the team's skills too.
#[test]
fn the_app_takes_checkout_copies_of_team_skills_for_those_skills() {
    let (f, service, _) = governed_fixture();
    copies_of_team_skills(&f, &service);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    for _ in 0..2 {
        runtime.block_on(crate::sync::once()).unwrap();
    }
    let sent = uploaded_skills(&service);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!((sent[0].0.as_str(), sent[0].2), ("release", 0));
    let project = f.project["id"].as_str().unwrap();
    assert_eq!(
        crate::sync::project_failures(&f.db, project).unwrap(),
        Vec::<String>::new()
    );
}

/// A cache that has pulled the project scans its files before it pulls: it
/// sends an edit of a team skill as an edit of that skill, with a new skill,
/// in one pass.
#[test]
fn a_warm_cache_scans_before_it_pulls_and_sends_an_edit_of_a_team_skill() {
    governed_passes(|f, service, request| {
        let project = f.project["id"].as_str().unwrap();
        let format = team_skill(project, "format", "# Format\nRun the formatter.\n");
        service.team_has(&format);
        let (code, output) = exit(&request.execute(proceed));
        assert_eq!(code, 0, "{output}");
        assert!(uploaded_skills(service).is_empty());

        let drafted_at_pull = Arc::new(Mutex::new(Vec::new()));
        let drafted = Arc::clone(&drafted_at_pull);
        service.before("GET /v2/sync/pull", move || {
            *drafted.lock().unwrap() = db::rows(
                &db::open().unwrap(),
                "SELECT json_quote(json_extract(value,'$.resource.logicalPath')) FROM drafts ORDER BY 1",
                &[],
            )
            .unwrap();
        });
        checkout_skill(f, "format", "# Format\nRun the formatter, then commit.\n");
        checkout_skill(f, "release", "# Release\nTag, then publish.\n");
        let (code, output) = exit(&request.execute(proceed));
        assert_eq!(code, 0, "{output}");
        assert_eq!(
            *drafted_at_pull.lock().unwrap(),
            [json!("format"), json!("release")]
        );
        let sent = uploaded_skills(service);
        assert_eq!(sent.len(), 2, "{sent:?}");
        assert_eq!(
            sent[0],
            (
                "format".into(),
                format["resourceId"].as_str().unwrap().into(),
                1
            )
        );
        assert_eq!((sent[1].0.as_str(), sent[1].2), ("release", 0));
    });
}

/// The IDs that the paths of the skills `names` give in the fixture's project,
/// which a scan gives them while the cache doesn't know the team's skills.
fn path_ids(f: &Fixture, names: &[&str]) -> Vec<String> {
    names
        .iter()
        .map(|name| crate::sources::resource_id(&f.project, "skill", name).unwrap())
        .collect()
}

/// The drafts, uploads, items and bindings of this cache that name one of `ids`.
fn rows_naming(db: &rusqlite::Connection, ids: &[String]) -> Vec<Value> {
    ids.iter()
        .flat_map(|id| {
            db::rows(
                db,
                "SELECT value FROM drafts WHERE json_extract(value,'$.resource.resourceId')=?1
                 UNION ALL SELECT value FROM outbox WHERE json_extract(value,'$.resource.resourceId')=?1
                 UNION ALL SELECT value FROM resources WHERE id=?1
                 UNION ALL SELECT value FROM bindings WHERE id=?1",
                &[id],
            )
            .unwrap()
        })
        .collect()
}

/// Scans the fixture's governed project as a pass did before its first pull
/// until now: it takes the checkout's skills for new skills, which sharing
/// queues after the pull.
fn scan_before_the_first_pull(f: &Fixture) {
    let project = f.project["id"].as_str().unwrap();
    db::set(
        &f.db,
        &format!("governance:{project}"),
        &json!({"owner": true, "policyRevision": 1, "requests": []}),
    )
    .unwrap();
    let mut view = f.project.clone();
    view["deferAutomaticSharing"] = json!(true);
    crate::indexer::scan_with_progress(&f.db, &view).unwrap();
}

/// Asserts that a pass took the checkout's copies of the team's skills
/// `format`, identical, and `lint`, edited, for those skills, sent neither,
/// and left nothing that names the IDs their paths give.
fn assert_copies_taken(f: &Fixture, service: &Service, format: &Value, lint: &Value) {
    let id = |skill: &Value| skill["resourceId"].as_str().unwrap().to_owned();
    let state = |skill: &Value| {
        crate::indexer::binding(&f.db, &id(skill)).unwrap()["installationState"].clone()
    };
    assert_eq!(state(format), "current");
    assert_eq!(state(lint), "locally_modified");
    let ids = path_ids(f, &["format", "lint"]);
    let sent = uploaded_skills(service);
    assert!(
        sent.iter()
            .all(|(name, id, _)| name == "release" && !ids.contains(id)),
        "{sent:?}"
    );
    assert_eq!(rows_naming(&f.db, &ids), Vec::<Value>::new());
}

/// A cache that scanned a governed project before its first pull, as passes
/// did until now, and never pulled it, holds the checkout's copies of team
/// skills as new skills. Its pass takes them for the team's skills instead.
#[test]
fn a_cache_that_scanned_before_its_first_pull_sends_no_copy_of_a_team_skill() {
    governed_passes(|f, service, request| {
        let (format, lint) = copies_of_team_skills(f, service);
        scan_before_the_first_pull(f);
        let ids = path_ids(f, &["format", "lint"]);
        assert!(!rows_naming(&f.db, &ids).is_empty());

        let (code, output) = exit(&request.execute(proceed));
        assert_eq!(code, 0, "{output}");
        assert_eq!(output["projects"][0]["errors"], json!([]), "{output}");
        let sent = uploaded_skills(service);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!((sent[0].0.as_str(), sent[0].2), ("release", 0));
        assert_copies_taken(f, service, &format, &lint);
    });
}

/// Makes the fixture's cache one that sent the checkout's copies of the
/// team's skills `format`, identical, and `lint`, edited, as new skills, and
/// holds the service's refusals of them, which named the project failed in
/// every pass. Returns the team's skills.
fn hold_refused_copies(f: &Fixture, service: &Service) -> (Value, Value) {
    let project = f.project["id"].as_str().unwrap();
    let format = team_skill(project, "format", "# Format\nRun the formatter.\n");
    let lint = team_skill(project, "lint", "# Lint\nRun the linter.\n");
    checkout_skill(f, "format", "# Format\nRun the formatter.\n");
    checkout_skill(f, "lint", "# Lint\nRun the linter, then fix it.\n");
    scan_before_the_first_pull(f);
    crate::context_sharing::queue_waiting(&f.db, &f.project).unwrap();
    for skill in [&format, &lint] {
        service.team_has(skill);
        let id = skill["resourceId"].as_str().unwrap();
        db::upsert(&f.db, "resources", id, project, skill).unwrap();
    }
    f.db.execute("INSERT INTO cursors VALUES(?,2)", [project])
        .unwrap();
    db::set(&f.db, &format!("policyRevision:{project}"), &json!(1)).unwrap();
    let refusal = "409: Resource path already exists; edit the accepted resource";
    f.db.execute("UPDATE outbox SET error=?", [refusal])
        .unwrap();
    assert_eq!(
        crate::sync::project_failures(&f.db, project).unwrap(),
        [refusal, refusal]
    );
    (format, lint)
}

/// A cache holding the service's refusals of copies of team skills drops them
/// in its next pass and takes the copies for the team's skills.
#[test]
fn a_cache_holding_refused_copies_of_team_skills_drops_them() {
    governed_passes(|f, service, request| {
        let (format, lint) = hold_refused_copies(f, service);

        let (code, output) = exit(&request.execute(proceed));
        assert_eq!(code, 0, "{output}");
        assert_eq!(output["projects"][0]["errors"], json!([]), "{output}");
        assert_copies_taken(f, service, &format, &lint);
        assert!(uploaded_skills(service).is_empty());
    });
}

/// The app drops such refusals in its next sync too.
#[test]
fn the_app_drops_refused_copies_of_team_skills() {
    let (f, service, _) = governed_fixture();
    let (format, lint) = hold_refused_copies(&f, &service);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(crate::sync::once()).unwrap();
    let project = f.project["id"].as_str().unwrap();
    assert_eq!(
        crate::sync::project_failures(&f.db, project).unwrap(),
        Vec::<String>::new()
    );
    assert_copies_taken(&f, &service, &format, &lint);
    assert!(uploaded_skills(&service).is_empty());
}

/// A teammate can publish a skill after a warm cache scans and before it
/// pulls, so the scan takes the checkout's copy of it for a new skill. The
/// pass takes the copy for the team's skill once the pull brings it.
#[test]
fn a_skill_published_while_a_warm_cache_scans_is_taken_for_the_team_s() {
    governed_passes(|f, service, request| {
        let (code, output) = exit(&request.execute(proceed));
        assert_eq!(code, 0, "{output}");
        let project = f.project["id"].as_str().unwrap();
        let format = team_skill(project, "format", "# Format\nRun the formatter.\n");
        let lint = team_skill(project, "lint", "# Lint\nRun the linter.\n");
        checkout_skill(f, "format", "# Format\nRun the formatter.\n");
        checkout_skill(f, "lint", "# Lint\nRun the linter, then fix it.\n");
        service.teammate_publishes(&format);
        service.teammate_publishes(&lint);

        let (code, output) = exit(&request.execute(proceed));
        assert_eq!(code, 0, "{output}");
        assert_eq!(output["projects"][0]["errors"], json!([]), "{output}");
        assert_copies_taken(f, service, &format, &lint);
        assert!(uploaded_skills(service).is_empty());
    });
}

/// Queues an upload of `logical_path`, a shared memory or instructions.
fn queue_upload(db: &rusqlite::Connection, project: &str, logical_path: &str) {
    let id = Uuid::new_v4().to_string();
    let bytes = b"Ship on Friday.\n";
    let resource = json!({"resourceId": Uuid::new_v4().to_string(), "projectId": project, "kind": "memory", "source": "shared", "logicalPath": logical_path, "title": "Launch", "deleted": false, "files": [{"path": "content.md", "executable": false, "size": bytes.len(), "hash": db::blob(bytes).unwrap()}]});
    db.execute(
        "INSERT INTO outbox(id,project,path,value) VALUES(?1,?2,'/v2/sync/push',?3)",
        rusqlite::params![
            id,
            project,
            json!({"id": id, "projectId": project, "resource": resource}).to_string()
        ],
    )
    .unwrap();
}

/// Writes a Claude Code session in the fixture's project, as Claude keeps it.
fn claude_session(f: &Fixture) {
    let id = Uuid::new_v4().to_string();
    let directory = crate::native::claude_home().unwrap().join("projects/test");
    fs::create_dir_all(&directory).unwrap();
    let record = json!({"type": "user", "cwd": f.root, "sessionId": id, "version": "2.1.286", "message": {"role": "user", "content": "Build this feature"}});
    fs::write(
        directory.join(format!("{id}.jsonl")),
        crate::native::encode(&[record]),
    )
    .unwrap();
}

/// The app's first sync of a governed project scans it only after the pull,
/// and sends what that scan queued, such as a new session, in the same sync.
#[test]
fn the_app_sends_a_new_session_in_its_first_sync_of_a_governed_project() {
    let (f, service, _) = governed_fixture();
    let project = f.project["id"].as_str().unwrap();
    f.db.execute(
        "UPDATE projects SET value=json_set(value,'$.sharing.session',json('true')) WHERE id=?",
        [project],
    )
    .unwrap();
    claude_session(&f);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(crate::sync::once()).unwrap();
    assert_eq!(uploaded_kinds(&service), ["session"]);
}

/// The app's sync of a project it scans before the pull drains the project
/// once: an upload queued while it pulls waits for the project's next sync.
#[test]
fn the_app_drains_a_project_scanned_before_its_pull_once() {
    let mut f = Fixture::new();
    let project = f.project["id"].as_str().unwrap().to_owned();
    let service = Service::start(vec![f.project.clone()]);
    sign_in(&mut f, &service.origin);
    let mut pulling = Some(project);
    service.before("GET /v2/sync/pull", move || {
        if let Some(project) = pulling.take() {
            queue_upload(&db::open().unwrap(), &project, "knowledge/launch.md");
        }
    });
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(crate::sync::once()).unwrap();
    assert!(uploaded_kinds(&service).is_empty());
    runtime.block_on(crate::sync::once()).unwrap();
    assert_eq!(uploaded_kinds(&service), ["memory"]);
}

/// A pass drains a project again after its pull only for an upload it would
/// send: an upload held for the owner's decision, or of a kind this Mac
/// doesn't share, doesn't make it check the project's reviews again.
#[test]
fn a_pass_drains_again_only_for_an_upload_it_would_send() {
    let mut f = Fixture::new();
    f.project["sharing"] = json!({"memory": true, "skill": true});
    let project = f.project["id"].as_str().unwrap().to_owned();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    queue_upload(&f.db, &project, "knowledge/launch.md");
    f.db.execute(
        "UPDATE outbox SET error=?",
        [crate::selective_sharing::OWNER_DECISION_PENDING],
    )
    .unwrap();
    let id = Uuid::new_v4().to_string();
    let plan = json!({"resourceId": Uuid::new_v4().to_string(), "projectId": project, "kind": "plan", "source": "codex", "logicalPath": "codex/files/rollout.md", "title": "Rollout", "deleted": false, "files": []});
    f.db.execute(
        "INSERT INTO outbox(id,project,path,value) VALUES(?1,?2,'/v2/sync/push',?3)",
        rusqlite::params![
            id,
            project,
            json!({"id": id, "projectId": project, "resource": plan}).to_string()
        ],
    )
    .unwrap();

    let request = parse(&["--json", "--expect-account", &owner]).unwrap();
    let (_, output) = exit(&request.execute(proceed));
    let reviews = service
        .received
        .lock()
        .unwrap()
        .iter()
        .filter(|(method, path, body)| {
            method == "POST" && path == "/v2/governance/action" && body["action"] == "requests"
        })
        .count();
    assert_eq!(reviews, 1, "{output}");
    assert!(uploaded_kinds(&service).is_empty(), "{output}");
}

/// A pass sends at most a batch of a project's uploads, also when it drains
/// the project again after its pull.
#[test]
fn a_pass_sends_at_most_a_batch_of_uploads() {
    let mut f = Fixture::new();
    let project = f.project["id"].as_str().unwrap().to_owned();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    for index in 0..150 {
        queue_upload(&f.db, &project, &format!("knowledge/launch-{index}.md"));
    }
    let request = parse(&["--json", "--expect-account", &owner]).unwrap();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 0, "{output}");
    assert_eq!(uploaded_kinds(&service).len(), 100, "{output}");
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 0, "{output}");
    assert_eq!(uploaded_kinds(&service).len(), 150, "{output}");
}

#[test]
fn a_pass_sends_an_upload_queued_while_it_pulls_but_no_upload_twice() {
    let mut f = Fixture::new();
    let project = f.project["id"].as_str().unwrap().to_owned();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    // The service defers every memory upload, which stays queued for a later
    // pass to retry.
    service.answer_with_status(
        "POST /v2/sync/push",
        503,
        json!({"error": "Memory consolidation pending: jev_network"}),
    );
    queue_upload(&f.db, &project, "knowledge/launch.md");
    // Instructions queued while the pass pulls.
    let mut pulling = Some(project.clone());
    service.before("GET /v2/sync/pull", move || {
        if let Some(project) = pulling.take() {
            queue_upload(&db::open().unwrap(), &project, "instructions/AGENTS.md");
        }
    });

    let request = parse(&["--json", "--expect-account", &owner]).unwrap();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 0, "{output}");
    let pushes = service
        .routes()
        .iter()
        .filter(|r| *r == "POST /v2/sync/push")
        .count();
    assert_eq!(pushes, 2, "one try for each upload");
    let queued: i64 =
        f.db.query_row("SELECT count(*) FROM outbox", [], |row| row.get(0))
            .unwrap();
    assert_eq!(queued, 2);
}

#[test]
fn a_failed_pass_exits_1() {
    let mut f = Fixture::new();
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let owner = sign_in(&mut f, &origin);
    let request = parse(&["--json", "--expect-account", &owner]).unwrap();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 1, "{output}");
    assert_eq!(output["error"]["code"], "sync_failed");
    assert_eq!(
        output["error"]["message"],
        "Cloud unavailable; local work stays queued"
    );
}

#[test]
fn a_pass_the_service_signs_out_exits_3() {
    let mut f = Fixture::new();
    let service = Service::start(vec![f.project.clone()]);
    service.fail("/", 401);
    let owner = sign_in(&mut f, &service.origin);
    let request = parse(&["--expect-account", &owner]).unwrap();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 3, "{output}");
    assert_eq!(output["error"]["code"], "not_signed_in");
}

#[test]
fn an_account_switch_before_the_pass_is_named_by_the_guard() {
    let mut f = Fixture::new();
    let owner = sign_in(&mut f, "https://api.example.com");
    let request = parse(&["--expect-account", &owner]).unwrap();
    let other = Uuid::new_v4().to_string();
    fs::write(db::root().unwrap().join("account"), &other).unwrap();
    assert_eq!(
        request.failure(sync::SCOPE_CHANGED.into()),
        Failure::AccountMismatch {
            app: other,
            expected: owner
        }
    );
}

/// Holds the sync slot every profile shares, as another sync would.
fn hold_sync_slot() -> fs::File {
    use fs2::FileExt;
    let slot = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(db::base_root().unwrap().join("sync-slot.lock"))
        .unwrap();
    slot.try_lock_exclusive().unwrap();
    slot
}

#[test]
fn wait_defaults_to_300_seconds_and_takes_0_to_3600() {
    assert_eq!(parse(&["--json"]).unwrap().wait(), Duration::from_secs(300));
    assert_eq!(parse(&["--wait", "0"]).unwrap().wait(), Duration::ZERO);
    assert_eq!(
        parse(&["--wait", "3600"]).unwrap().wait(),
        Duration::from_secs(3600)
    );
    for raw in ["3601", "-1", "1.5", "soon"] {
        assert_eq!(
            parse(&["--wait", raw]).unwrap_err(),
            Failure::Usage(format!("{raw} isn't a number of seconds from 0 to 3600.")),
        );
    }
    assert_eq!(
        parse(&["--wait", "1", "--wait", "2"]).unwrap_err(),
        Failure::Usage("--wait is given twice.".into())
    );
}

#[test]
fn a_sync_kept_busy_past_wait_exits_6() {
    let mut f = Fixture::new();
    let owner = sign_in(&mut f, "https://api.example.com");
    let request = parse(&["--json", "--expect-account", &owner, "--wait", "1"]).unwrap();

    let slot = hold_sync_slot();
    let started = Instant::now();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 6, "{output}");
    assert_eq!(output["error"]["code"], "busy");
    assert_eq!(output["error"]["message"], sync::SYNC_BUSY);
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert!(started.elapsed() < Duration::from_secs(10));
    drop(slot);

    // A project operation holding the workspace keeps it busy too.
    let workspace = projects::try_lock().unwrap().unwrap();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 6, "{output}");
    drop(workspace);
}

#[test]
fn a_sync_waiting_for_its_workspace_leaves_the_slot_to_other_profiles() {
    use fs2::FileExt;
    let mut f = Fixture::new();
    let owner = sign_in(&mut f, "https://api.example.com");
    let workspace = projects::try_lock().unwrap().unwrap();
    // Another profile's sync tries the slot that every profile shares, while
    // this pass waits for its own profile's workspace.
    let slot = db::base_root().unwrap().join("sync-slot.lock");
    let other_profile = std::thread::spawn(move || {
        let slot = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(slot)
            .unwrap();
        std::thread::sleep(Duration::from_millis(250));
        (0..20)
            .filter(|_| {
                std::thread::sleep(Duration::from_millis(50));
                let free = slot.try_lock_exclusive().is_ok();
                if free {
                    FileExt::unlock(&slot).unwrap();
                }
                free
            })
            .count()
    });
    let request = parse(&["--json", "--expect-account", &owner, "--wait", "2"]).unwrap();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 6, "{output}");
    let free = other_profile.join().unwrap();
    assert!(free >= 15, "the slot was free {free} of 20 times");
    drop(workspace);
}

/// A project operation waiting for the workspace, as `wait_for_lock` waits.
fn wait_for_workspace() -> fs::File {
    use fs2::FileExt;
    let waiter = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(db::root().unwrap().join("workspace-waiters.lock"))
        .unwrap();
    FileExt::lock_shared(&waiter).unwrap();
    waiter
}

#[test]
fn an_update_that_starts_while_a_sync_waits_exits_5() {
    let mut f = Fixture::new();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    service.advertise_heartbeat();
    db::set(&f.db, "device", &json!(Uuid::new_v4().to_string())).unwrap();
    let (updates, _host) = Updates::replace();
    let request = parse(&["--json", "--expect-account", &owner, "--wait", "3"]).unwrap();
    // Another sync holds the slot, a project operation holds the workspace,
    // or one waits for it.
    let holds: [fn() -> fs::File; 3] = [
        hold_sync_slot,
        || projects::try_lock().unwrap().unwrap(),
        wait_for_workspace,
    ];
    for hold in holds {
        let held = hold();
        // The first wait check sees no update. It starts installing before the
        // retry while the same lock still blocks the pass.
        updates.installing.store(false, Ordering::Relaxed);
        updates.start_after_check.store(true, Ordering::Relaxed);
        let (code, output) = exit(&request.execute(proceed));
        assert_eq!(code, 5, "{output}");
        assert_eq!(output["error"]["code"], "update_in_progress");
        assert_eq!(output["error"]["message"], sync::UPDATE_PENDING);
        assert!(service.reports().is_empty());
        drop(held);
        // The pass let go of the slot and the workspace.
        drop(hold_sync_slot());
        drop(projects::try_lock().unwrap().unwrap());
    }
}

#[test]
fn session_storage_maintenance_keeps_a_sync_busy() {
    use fs2::FileExt;
    let mut f = Fixture::new();
    let owner = sign_in(&mut f, "https://api.example.com");
    // `--orka-clean-session-blobs --apply` holds the storage lock exclusively.
    let cleanup = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(db::root().unwrap().join("session-storage.lock"))
        .unwrap();
    cleanup.try_lock_exclusive().unwrap();
    let request = parse(&["--json", "--expect-account", &owner]).unwrap();
    let (code, output) = exit(&request.execute(|| session_cleanup::lock_runtime().map(Some)));
    assert_eq!(code, 6, "{output}");
    assert_eq!(output["error"]["code"], "busy");
    assert_eq!(
        output["error"]["message"],
        "Thencee session storage maintenance is running. Try again shortly."
    );
}

#[test]
fn a_pass_yields_to_a_waiting_project_operation_until_wait() {
    use fs2::FileExt;
    let mut f = Fixture::new();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    // A project operation waiting for the workspace, as `wait_for_lock` waits.
    let waiter = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(db::root().unwrap().join("workspace-waiters.lock"))
        .unwrap();
    FileExt::lock_shared(&waiter).unwrap();
    let request = parse(&["--json", "--expect-account", &owner, "--wait", "1"]).unwrap();
    let started = Instant::now();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 6, "{output}");
    assert!(started.elapsed() >= Duration::from_secs(1));

    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        drop(waiter);
    });
    let request = parse(&["--expect-account", &owner, "--wait", "30"]).unwrap();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 0, "{output}");
    release.join().unwrap();
}

/// A project operation that starts waiting for the workspace, as
/// `wait_for_lock` waits, while the pass refreshes the project list, `after`
/// that request has taken that long. It holds the workspace for 200 ms once
/// it gets it, and gives when it got it.
fn an_operation_starts_waiting(
    service: &Service,
    after: Duration,
) -> Arc<Mutex<Option<std::thread::JoinHandle<Instant>>>> {
    use fs2::FileExt;
    let root = db::root().unwrap();
    let operation = Arc::new(Mutex::new(None));
    let started = Arc::clone(&operation);
    service.before("GET /v2/projects?", move || {
        let mut started = started.lock().unwrap();
        if started.is_some() {
            return;
        }
        std::thread::sleep(after);
        let open = |name| {
            fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .open(root.join(name))
                .unwrap()
        };
        let (waiting, workspace) = (open("workspace-waiters.lock"), open("workspace.lock"));
        FileExt::lock_shared(&waiting).unwrap();
        *started = Some(std::thread::spawn(move || {
            while workspace.try_lock_exclusive().is_err() {
                std::thread::sleep(Duration::from_millis(10));
            }
            drop(waiting);
            let got = Instant::now();
            std::thread::sleep(Duration::from_millis(200));
            got
        }));
    });
    operation
}

#[test]
fn a_pass_yields_to_an_operation_that_starts_waiting_and_connects_once() {
    let mut f = Fixture::new();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    let operation = an_operation_starts_waiting(&service, Duration::ZERO);
    let request = parse(&["--json", "--expect-account", &owner, "--wait", "30"]).unwrap();
    let (code, output) = exit(&request.execute(proceed));
    let finished = Instant::now();
    assert_eq!(code, 0, "{output}");
    let operation = operation.lock().unwrap().take().unwrap();
    assert!(
        operation.join().unwrap() < finished,
        "the pass didn't yield"
    );
    let routes = service.routes();
    for route in ["POST /v2/devices", "GET /v2/projects?"] {
        assert_eq!(
            routes.iter().filter(|sent| sent.starts_with(route)).count(),
            1,
            "{routes:?}"
        );
    }
}

#[test]
fn wait_counts_only_the_time_spent_waiting() {
    let mut f = Fixture::new();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    // The pass works for longer than it may wait before an operation makes it
    // yield, so it still has all of its wait for the operation.
    let operation = an_operation_starts_waiting(&service, Duration::from_millis(1500));
    let request = parse(&["--json", "--expect-account", &owner, "--wait", "1"]).unwrap();
    let (code, output) = exit(&request.execute(proceed));
    let finished = Instant::now();
    assert_eq!(code, 0, "{output}");
    let operation = operation.lock().unwrap().take().unwrap();
    assert!(
        operation.join().unwrap() < finished,
        "the pass didn't yield"
    );
}

#[test]
fn a_cancel_left_by_a_crash_doesn_t_keep_a_sync_waiting() {
    use crate::sync_queue::{Priority, SyncQueue};
    let mut f = Fixture::new();
    let project = f.project["id"].as_str().unwrap().to_owned();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    let catalog = format!("GET {}", projects::CATALOG_PATH);
    for scope in [None, Some(project.as_str())] {
        // The app claimed a sync of the project, its user cancelled it, and
        // the app quit before the job settled. `i64::MAX` marks a claimed row.
        SyncQueue::request(&f.db, &project, Priority::User, "sync now").unwrap();
        f.db.execute(
            "UPDATE sync_queue SET not_before=?1 WHERE project=?2",
            rusqlite::params![i64::MAX, project],
        )
        .unwrap();
        SyncQueue::mark_cancelled(&f.db, &project).unwrap();
        let before = service.routes().len();
        let mut flags = vec!["--json", "--expect-account", &owner, "--wait", "2"];
        flags.extend(scope.into_iter().flat_map(|id| ["--project", id]));
        let (code, output) = exit(&parse(&flags).unwrap().execute(proceed));
        assert_eq!(code, 0, "{output}");
        let routes = service.routes()[before..].to_vec();
        for route in ["POST /v2/devices", catalog.as_str()] {
            assert_eq!(
                routes.iter().filter(|sent| *sent == route).count(),
                1,
                "{routes:?}"
            );
        }
        // The cancelled job stays cancelled: its claimed row is gone.
        assert_eq!(
            db::get(&f.db, &format!("syncClaim:{project}")).unwrap(),
            Value::Null
        );
        let claimed: i64 =
            f.db.query_row(
                "SELECT count(*) FROM sync_queue WHERE not_before=?",
                [i64::MAX],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(claimed, 0);
    }
}

#[test]
fn a_sync_waits_for_another_to_finish_then_runs() {
    let mut f = Fixture::new();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    let slot = hold_sync_slot();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        drop(slot);
    });
    let request = parse(&["--expect-account", &owner, "--wait", "30"]).unwrap();
    let started = Instant::now();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 0, "{output}");
    assert!(started.elapsed() >= Duration::from_millis(500));
    release.join().unwrap();
}

#[test]
fn project_syncs_only_that_project() {
    let mut f = Fixture::new();
    let project = f.project["id"].as_str().unwrap().to_owned();
    fs::write(f.root.join("AGENTS.md"), "# Agents\n").unwrap();
    let folder = f.root.parent().unwrap().join("other");
    fs::create_dir(&folder).unwrap();
    let other_id = Uuid::new_v4().to_string();
    let other = json!({"id": other_id, "name": "other", "path": folder.canonicalize().unwrap()});
    let service = Service::start(vec![f.project.clone(), other.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    db::upsert(&f.db, "projects", &other_id, &other_id, &other).unwrap();
    let (code, output) = exit(
        &parse(&["--expect-account", &owner])
            .unwrap()
            .execute(proceed),
    );
    assert_eq!(code, 0, "{output}");
    assert_eq!(output["projects"].as_array().unwrap().len(), 2);
    let before = service.routes().len();
    let workspace = db::get(&f.db, "sync").unwrap();

    service.teammate_edits(b"# Agents\nFrom a teammate.\n");
    let request = parse(&[
        "--json",
        "--expect-account",
        &owner,
        "--project",
        &project.to_uppercase(),
    ])
    .unwrap();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 0, "{output}");
    assert_eq!(
        output["projects"],
        json!([{"id": project, "name": "test", "pulled": 1, "pushed": 0, "conflicts": 0, "errors": []}])
    );
    let routes = service.routes()[before..].to_vec();
    assert!(
        routes
            .iter()
            .any(|route| route.contains(&format!("projectId={project}"))),
        "{routes:?}"
    );
    assert!(
        !routes.iter().any(|route| route.contains(&other_id)),
        "{routes:?}"
    );
    // Like the plugin's project sync, it records its own status, not the workspace's.
    assert_eq!(
        db::get(&f.db, &format!("plugin-sync:{project}")).unwrap()["online"],
        true
    );
    assert_eq!(db::get(&f.db, "sync").unwrap(), workspace);

    let missing = Uuid::new_v4().to_string();
    let request = parse(&["--expect-account", &owner, "--project", &missing]).unwrap();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 1, "{output}");
    assert_eq!(
        output["error"]["message"],
        "Project is removed, archived, or unavailable. Restore it in Settings → Projects first."
    );
}

#[test]
fn project_sends_an_edit_made_after_a_full_pass() {
    let mut f = Fixture::new();
    let project = f.project["id"].as_str().unwrap().to_owned();
    let agents = f.root.join("AGENTS.md");
    fs::write(&agents, "# Agents\n").unwrap();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    let full = parse(&["--expect-account", &owner]).unwrap();
    assert_eq!(exit(&full.execute(proceed)).0, 0);
    let pushes = || {
        service
            .routes()
            .iter()
            .filter(|route| *route == "POST /v2/sync/push")
            .count()
    };
    let before = pushes();

    fs::write(&agents, "# Agents\nEdited on this Mac.\n").unwrap();
    let request = parse(&["--json", "--expect-account", &owner, "--project", &project]).unwrap();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 0, "{output}");
    assert_eq!(output["projects"][0]["pushed"], 1, "{output}");
    assert_eq!(pushes(), before + 1);
    assert_eq!(
        db::rows(&f.db, "SELECT value FROM outbox", &[]).unwrap(),
        Vec::<Value>::new()
    );
}

#[test]
fn project_queues_its_local_edits_while_the_service_is_unreachable() {
    let mut f = Fixture::new();
    let project = f.project["id"].as_str().unwrap().to_owned();
    fs::write(f.root.join("AGENTS.md"), "# Agents\n").unwrap();
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let owner = sign_in(&mut f, &origin);
    let request = parse(&["--json", "--expect-account", &owner, "--project", &project]).unwrap();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 1, "{output}");
    assert_eq!(
        output["error"]["message"],
        "Cloud unavailable; local work stays queued"
    );
    assert_eq!(
        db::rows(
            &f.db,
            "SELECT json_quote(json_extract(value,'$.resource.logicalPath')) FROM outbox WHERE project=?",
            &[&project]
        )
        .unwrap(),
        [json!("instructions/AGENTS.md")]
    );

    // A project this Mac doesn't have may be one joined since the last pass,
    // so the pass names what stopped it from refreshing the project list.
    let joined = Uuid::new_v4().to_string();
    let request = parse(&["--json", "--expect-account", &owner, "--project", &joined]).unwrap();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 1, "{output}");
    assert_eq!(
        output["error"]["message"],
        "Cloud unavailable; local work stays queued"
    );
}

#[test]
fn project_finds_a_project_joined_since_the_last_full_pass() {
    let mut f = Fixture::new();
    let joined = Uuid::new_v4().to_string();
    let service = Service::start(vec![
        f.project.clone(),
        json!({"id": joined, "name": "joined"}),
    ]);
    let owner = sign_in(&mut f, &service.origin);
    let request = parse(&["--json", "--expect-account", &owner, "--project", &joined]).unwrap();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 0, "{output}");
    assert_eq!(
        output["projects"],
        json!([{"id": joined, "name": "joined", "pulled": 0, "pushed": 0, "conflicts": 0, "errors": []}])
    );
}

#[test]
fn project_refuses_a_project_left_removed_or_archived() {
    for state in ["left", "removed from this Mac", "archived"] {
        let mut f = Fixture::new();
        let project = f.project["id"].as_str().unwrap().to_owned();
        fs::write(f.root.join("AGENTS.md"), "# Agents\n").unwrap();
        let mut listed = f.project.clone();
        if state == "archived" {
            listed["archivedAt"] = json!("2026-12-01T00:00:00Z");
        }
        let service = Service::start(if state == "left" {
            Vec::new()
        } else {
            vec![listed]
        });
        let owner = sign_in(&mut f, &service.origin);
        if state == "removed from this Mac" {
            projects::remove_local(&f.db, &project).unwrap();
        }
        let request =
            parse(&["--json", "--expect-account", &owner, "--project", &project]).unwrap();
        let (code, output) = exit(&request.execute(proceed));
        assert_eq!(code, 1, "{state}: {output}");
        assert_eq!(
            output["error"]["message"],
            "Project is removed, archived, or unavailable. Restore it in Settings → Projects first.",
            "{state}"
        );
        let routes = service.routes();
        assert!(
            !routes
                .iter()
                .any(|route| route.contains(&project) || route.starts_with("POST /v2/sync/push")),
            "{state}: {routes:?}"
        );
    }
}

#[test]
fn project_leaves_onboarding_s_pending_folders_to_a_full_pass() {
    let mut f = Fixture::new();
    let project = f.project["id"].as_str().unwrap().to_owned();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    // Setup finished without connecting a folder it was asked to connect.
    let folder = f.root.parent().unwrap().join("pending");
    fs::create_dir(&folder).unwrap();
    let scope = format!("{}:{}", json!(service.origin), json!(owner));
    let draft = db::root()
        .unwrap()
        .join("onboarding-drafts")
        .join(format!("{}.json", db::digest(scope.as_bytes())));
    fs::create_dir_all(draft.parent().unwrap()).unwrap();
    let pending = json!({"owner": owner, "service": service.origin, "draft": {"completedAt": "2026-12-10T00:00:00Z", "reviewed": true, "selected": [folder], "projects": [{"path": folder, "status": "error"}]}});
    fs::write(&draft, pending.to_string()).unwrap();

    let request = parse(&["--json", "--expect-account", &owner, "--project", &project]).unwrap();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 0, "{output}");
    assert_eq!(fs::read(&draft).unwrap(), pending.to_string().into_bytes());

    let request = parse(&["--json", "--expect-account", &owner]).unwrap();
    exit(&request.execute(proceed));
    assert_ne!(fs::read(&draft).unwrap(), pending.to_string().into_bytes());
}

#[test]
fn a_pass_reports_its_run_when_the_service_takes_reports() {
    let mut f = Fixture::new();
    let project = f.project["id"].as_str().unwrap().to_owned();
    fs::write(f.root.join("AGENTS.md"), "# Agents\n").unwrap();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    let request = parse(&["--expect-account", &owner]).unwrap();

    // A service without sync heartbeats takes no report.
    assert_eq!(exit(&request.execute(proceed)).0, 0);
    assert_eq!(service.reports(), Vec::<Value>::new());

    service.advertise_heartbeat();
    service.teammate_edits(b"# Agents\nFrom a teammate.\n");
    assert_eq!(exit(&request.execute(proceed)).0, 0);
    assert_eq!(
        service.reports(),
        vec![json!({
            "deviceId": db::get(&f.db, "device").unwrap(),
            "outcome": "synced",
            "projects": [{"projectId": project, "written": 1, "unchanged": 0, "held": 0, "failed": 0}],
            "error": null,
        })]
    );

    // A project's error leaves the pass done, but the report says it failed
    // and gives the first project error.
    service.fail("/v2/sync/pull", 404);
    let (code, output) = exit(
        &parse(&["--json", "--expect-account", &owner])
            .unwrap()
            .execute(proceed),
    );
    assert_eq!(code, 0, "{output}");
    let errors = output["projects"][0]["errors"].as_array().unwrap().clone();
    assert_eq!(errors.len(), 1, "{output}");
    let failed = service.reports().pop().unwrap();
    assert_eq!(failed["projects"][0]["failed"], 1);
    assert_eq!(failed["outcome"], "failed");
    assert_eq!(failed["error"], errors[0]);
    service.recover();

    service.fail("/v2/sync/pull", 503);
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 1, "{output}");
    let failed = service.reports().pop().unwrap();
    assert_eq!(failed["outcome"], "failed");
    assert_eq!(failed["error"], output["error"]["message"]);

    // A report the service refuses leaves the exit code alone.
    service.recover();
    service.fail("/v2/sync/report", 500);
    assert_eq!(exit(&request.execute(proceed)).0, 0);
    assert_eq!(service.reports().len(), 4);
}

#[test]
fn a_held_script_is_reported_without_counting_an_unwritten_skill_as_pulled() {
    let mut f = Fixture::new();
    let project = f.project["id"].as_str().unwrap().to_owned();
    f.project["governed"] = json!(false);
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    service.advertise_heartbeat();
    let docs = b"# Review skill\n";
    let script = b"#!/bin/sh\necho fixture\n";
    let id = uuid::Uuid::new_v4().to_string();
    let resource = json!({
        "resourceId":id,"projectId":project,"kind":"skill","source":"shared",
        "logicalPath":"fixture","revision":1,"deleted":false,"access":{"mode":"read"},
        "files":[
            {"path":"SKILL.md","hash":db::blob(docs).unwrap(),"size":docs.len(),"executable":false},
            {"path":"scripts/check.sh","hash":db::blob(script).unwrap(),"size":script.len(),"executable":true}
        ]
    });
    service.answer(
        "GET /v2/sync/pull",
        json!({
            "events":[{"resource":resource,"conflicts":[],"related":[],"activity":null}],
            "cursor":1,"hasMore":false,"policyRevision":1,"requests":[],"presence":[]
        }),
    );

    let request = parse(&["--json", "--expect-account", &owner, "--project", &project]).unwrap();
    let (code, result) = exit(&request.execute(proceed));
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["projects"][0]["pulled"], 0);
    let held = &result["projects"][0]["held"][0];
    assert_eq!(held["resourceId"], id);
    assert_eq!(held["scripts"], json!(["scripts/check.sh"]));
    assert!(!f.root.join(".agents/skills/fixture").exists());
    let report = service.reports().pop().unwrap();
    assert_eq!(report["outcome"], "held");
    assert_eq!(report["projects"][0]["written"], 0);
    assert_eq!(report["projects"][0]["held"], 1);
}

#[test]
fn a_refused_upload_is_an_error_of_its_project() {
    let mut f = Fixture::new();
    fs::write(f.root.join("AGENTS.md"), "# Agents\n").unwrap();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    service.advertise_heartbeat();
    service.fail("/v2/sync/push", 403);
    let request = parse(&["--json", "--expect-account", &owner]).unwrap();
    let pushes = || {
        service
            .routes()
            .iter()
            .filter(|route| *route == "POST /v2/sync/push")
            .count()
    };
    // The refusal stays on the queued upload, which later passes don't send
    // again, so each pass names it until someone retries or discards it.
    for sent in [1, 1] {
        let (code, output) = exit(&request.execute(proceed));
        assert_eq!(code, 0, "{output}");
        assert_eq!(pushes(), sent);
        assert_eq!(output["projects"][0]["pushed"], 0, "{output}");
        assert_eq!(
            output["projects"][0]["errors"],
            json!(["403: Sharing isn't allowed in this project"]),
            "{output}"
        );
        let report = service.reports().pop().unwrap();
        assert_eq!(report["outcome"], "failed");
        assert_eq!(
            report["error"],
            "403: Sharing isn't allowed in this project"
        );
        assert_eq!(report["projects"][0]["failed"], 1);
    }
}

#[test]
fn a_project_waiting_only_for_a_review_reports_synced() {
    let mut f = Fixture::new();
    let project = f.project["id"].as_str().unwrap().to_owned();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    service.advertise_heartbeat();
    // The service answered this Mac's edit of a shared plan with a conflict,
    // and a teammate's version of the plan waits behind the edit, which
    // needs its author's review.
    let plan = Uuid::new_v4().to_string();
    let bytes = b"# Launch\nThe teammate's version.\n";
    let shared = json!({"resourceId": plan, "projectId": project, "kind": "plan", "source": "claude", "logicalPath": "claude/launch.md", "title": "Launch", "revision": 2, "deleted": false, "files": [{"path": "content.md", "executable": false, "size": bytes.len(), "hash": db::blob(bytes).unwrap()}]});
    db::upsert(&f.db, "resources", &plan, &project, &shared).unwrap();
    let mut edit = shared.clone();
    edit["title"] = json!("Launch, edited");
    let upload = Uuid::new_v4().to_string();
    f.db.execute(
        "INSERT INTO outbox(id,project,path,value,error) VALUES(?1,?2,'/v2/sync/push',?3,?4)",
        rusqlite::params![
            upload,
            project,
            json!({"id": upload, "projectId": project, "baseRevision": 1, "resource": edit})
                .to_string(),
            sync::EXACT_REVISION_CONFLICT
        ],
    )
    .unwrap();

    let request = parse(&["--json", "--expect-account", &owner]).unwrap();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 0, "{output}");
    assert_eq!(output["projects"][0]["errors"], json!([]), "{output}");
    assert_eq!(
        service.reports().pop().unwrap(),
        json!({
            "deviceId": db::get(&f.db, "device").unwrap(),
            "outcome": "synced",
            "projects": [{"projectId": project, "written": 0, "unchanged": 0, "held": 0, "failed": 0}],
            "error": null,
        })
    );
    // The pass left the plan waiting for the review.
    assert_eq!(
        db::rows(
            &f.db,
            "SELECT json_quote(error) FROM errors WHERE source=?",
            &[&plan]
        )
        .unwrap(),
        [json!("Queued plan upload needs review")]
    );
    let queued: i64 =
        f.db.query_row(
            "SELECT count(*) FROM outbox WHERE id=?1 AND error=?2",
            rusqlite::params![upload, sync::EXACT_REVISION_CONFLICT],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(queued, 1);
}

#[test]
fn a_pass_that_never_ran_sends_no_report() {
    let mut f = Fixture::new();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    service.advertise_heartbeat();
    let slot = hold_sync_slot();
    let request = parse(&["--expect-account", &owner, "--wait", "0"]).unwrap();
    assert_eq!(exit(&request.execute(proceed)).0, 6);
    drop(slot);
    service.fail("/", 401);
    assert_eq!(exit(&request.execute(proceed)).0, 3);
    assert_eq!(service.reports(), Vec::<Value>::new());
}

#[test]
fn a_summary_that_fails_after_the_pass_fails_the_report_too() {
    let mut f = Fixture::new();
    let service = Service::start(vec![f.project.clone()]);
    let owner = sign_in(&mut f, &service.origin);
    service.advertise_heartbeat();
    // As the pass makes its last request, a project the summary can't read
    // appears.
    service.before("GET /v2/devices", || {
        db::open()
            .unwrap()
            .execute(
                "INSERT INTO projects(id,value) VALUES('unreadable','{}')",
                [],
            )
            .unwrap();
    });
    let request = parse(&["--json", "--expect-account", &owner]).unwrap();
    let (code, output) = exit(&request.execute(proceed));
    assert_eq!(code, 1, "{output}");
    let error = output["error"]["message"].clone();
    assert_eq!(error, "Missing project", "{output}");
    assert_eq!(
        service.reports(),
        [json!({
            "deviceId": db::get(&f.db, "device").unwrap(),
            "outcome": "failed",
            "projects": [],
            "error": error,
        })]
    );
}

#[test]
fn the_summary_counts_each_project_s_own_conflicts() {
    let mut f = Fixture::new();
    let owner = sign_in(&mut f, "https://api.example.com");
    let project = f.project["id"].as_str().unwrap().to_owned();
    let other = Uuid::new_v4().to_string();
    db::upsert(
        &f.db,
        "projects",
        &other,
        &other,
        &json!({"id": other, "name": "other"}),
    )
    .unwrap();
    let conflict = Uuid::new_v4().to_string();
    db::upsert(&f.db, "conflicts", &conflict, &project, &json!({})).unwrap();
    let scope = parse(&["--expect-account", &owner])
        .unwrap()
        .guard()
        .unwrap();
    let projects = summary(&scope, None, &sync::Headless::waiting(Duration::ZERO)).unwrap();
    let conflicts: HashMap<String, Value> = projects
        .iter()
        .map(|run| {
            let id = run.summary["id"].as_str().unwrap().to_owned();
            (id, run.summary["conflicts"].clone())
        })
        .collect();
    assert_eq!(
        conflicts,
        HashMap::from([(project, json!(1)), (other, json!(0))])
    );
}

#[test]
fn the_report_counts_failed_items_and_the_summary_names_each_error_once() {
    let mut f = Fixture::new();
    let owner = sign_in(&mut f, "https://api.example.com");
    let project = f.project["id"].as_str().unwrap().to_owned();
    for resource in ["one", "two"] {
        f.db.execute(
            "INSERT INTO resources(id,project,value) VALUES(?1,?2,'{}')",
            [resource, &project],
        )
        .unwrap();
        f.db.execute(
            "INSERT INTO errors(source,error) VALUES(?1,'404: Not found')",
            [resource],
        )
        .unwrap();
    }
    let scope = parse(&["--expect-account", &owner])
        .unwrap()
        .guard()
        .unwrap();
    let projects = summary(&scope, None, &sync::Headless::waiting(Duration::ZERO)).unwrap();
    assert_eq!(projects[0].summary["errors"], json!(["404: Not found"]));
    let report = report_body("device", &projects, None);
    assert_eq!(report["projects"][0]["failed"], 2);
}

#[test]
fn a_report_fits_the_protocol_limits() {
    assert_eq!(shorten("Cloud unavailable", 500), "Cloud unavailable");
    let exact = "e".repeat(500);
    assert_eq!(shorten(&exact, 500), exact);
    // 499 one-unit characters, then emoji of two units each.
    let long = format!("{}😀😀", "é".repeat(499));
    let short = shorten(&long, 500);
    assert_eq!(short, format!("{}…", "é".repeat(499)));
    assert_eq!(short.encode_utf16().count(), 500);
    let body = report_body("device", &[], Some(&long));
    assert_eq!(body["error"], json!(short));
    assert_eq!(body["outcome"], "failed");
    let projects: Vec<ProjectRun> = (0..1001)
        .map(|_| ProjectRun {
            summary: json!({"id": Uuid::new_v4().to_string(), "pulled": 0, "errors": []}),
            failed: 0,
        })
        .collect();
    assert_eq!(
        report_body("device", &projects, None)["projects"]
            .as_array()
            .unwrap()
            .len(),
        1000
    );
}

#[test]
fn orka_version_names_the_app_version_and_sync_contract() {
    assert_eq!(
        version(),
        json!({"version": env!("CARGO_PKG_VERSION"), "syncContract": 2})
    );
    assert_eq!(
        printed(&["--orka-version"]),
        (
            Some(0),
            format!(
                "{{\"syncContract\":2,\"version\":\"{}\"}}\n",
                env!("CARGO_PKG_VERSION")
            ),
            String::new()
        )
    );
    assert_eq!(
        printed(&["--orka-version", "--json"]),
        (Some(2), String::new(), "Usage: --orka-version\n".into())
    );
}

#[test]
fn each_failure_prints_one_json_line_on_stdout_and_exits_with_its_code() {
    let failures = [
        (Failure::Failed("Service unavailable".into()), 1),
        (Failure::LaunchRefused, 1),
        (Failure::Usage("--json is given twice.".into()), 2),
        (Failure::NotSignedIn, 3),
        (
            Failure::AccountMismatch {
                app: Uuid::new_v4().to_string(),
                expected: Uuid::new_v4().to_string(),
            },
            4,
        ),
        (
            Failure::ServiceMismatch {
                app: "https://api.example.com".into(),
                expected: "https://other.example.com".into(),
            },
            4,
        ),
        (Failure::UpdateInProgress, 5),
        (Failure::Busy(sync::SYNC_BUSY), 6),
        (Failure::Busy(session_cleanup::MAINTENANCE_RUNNING), 6),
    ];
    for (failure, code) in failures {
        let json = failure.json();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(
            output(true, &Err(failure), &mut out, &mut err),
            code,
            "{json}"
        );
        assert_eq!(String::from_utf8(out).unwrap(), format!("{json}\n"));
        assert!(err.is_empty(), "{json}");
    }

    // Without --json, the message goes to stderr.
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(
        output(false, &Err(Failure::NotSignedIn), &mut out, &mut err),
        3
    );
    assert!(out.is_empty());
    assert_eq!(
        String::from_utf8(err).unwrap(),
        "Thencee sync: Thencee isn't signed in on this computer. Open Thencee and sign in.\n"
    );

    let synced = json!({"ok": true, "projects": []});
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(output(true, &Ok(synced.clone()), &mut out, &mut err), 0);
    assert_eq!(String::from_utf8(out).unwrap(), format!("{synced}\n"));
    assert!(err.is_empty());
}

#[test]
fn orka_sync_with_flags_prints_its_result_on_stdout() {
    let mut f = Fixture::new();
    let owner = sign_in(&mut f, "https://api.example.com");
    let other = Uuid::new_v4().to_string();
    let (code, out, err) = printed(&["--orka-sync", "--json", "--expect-account", &other]);
    assert_eq!(code, Some(4), "{out}");
    assert_eq!(out.lines().count(), 1, "{out}");
    let printed_json: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(printed_json["error"]["code"], "account_mismatch");
    assert_eq!(printed_json["error"]["appAccount"], owner);
    assert!(err.is_empty(), "{err}");

    let (code, out, err) = printed(&["--orka-sync", "--json", "--wait"]);
    assert_eq!(code, Some(2), "{out}");
    let printed_json: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(printed_json["error"]["code"], "usage");
    assert!(err.is_empty(), "{err}");

    // A bare --orka-sync is left to main.
    assert_eq!(
        printed(&["--orka-sync"]),
        (None, String::new(), String::new())
    );
}
