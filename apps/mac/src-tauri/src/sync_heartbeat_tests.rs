use super::*;
use crate::{
    db,
    sync_queue::{Job, Outcome, Priority, SyncQueue, WORKSPACE},
    test_http::{read_request, respond},
    tests::Fixture,
};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    sync::{atomic::Ordering, Arc, Mutex},
};
use tokio::io::BufReader;

/// The device the fixture's account registered.
const DEVICE: &str = "0c8d7f4e-2b1a-4c3d-9e8f-7a6b5c4d3e2f";
const HEARTBEAT: &str = "POST /v2/sync/heartbeat";
const INSTANCE: &str = "GET /v2/instance";
const CAPABILITIES: &str = "GET /v2/projects/capabilities";
const REGISTER: &str = "POST /v2/devices";
const REQUEST: &str = "1679091c-5a88-4faf-afb5-e6087eb1b2dc";
const LATER: &str = "8f14e45f-ceea-467a-9575-2b1f2b5e6c9e";

/// What happens on this Mac while the service handles each of the next
/// requests, in order.
type Meanwhile = Arc<Mutex<VecDeque<Box<dyn FnOnce() + Send>>>>;

/// A loopback service that answers each request with the next reply it was
/// given, or 500 once there is none, and records the requests.
struct Service {
    origin: String,
    seen: Arc<Mutex<Vec<(String, Value)>>>,
    replies: Arc<Mutex<VecDeque<(u16, Value)>>>,
    meanwhile: Meanwhile,
    task: tokio::task::JoinHandle<()>,
}

impl Service {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let replies = Arc::new(Mutex::new(VecDeque::new()));
        let meanwhile: Meanwhile = Arc::new(Mutex::new(VecDeque::new()));
        let (log, queue, event) = (
            Arc::clone(&seen),
            Arc::clone(&replies),
            Arc::clone(&meanwhile),
        );
        let task = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let mut socket = BufReader::new(socket);
                let request = read_request(&mut socket).await;
                log.lock().unwrap().push(request);
                let event = event.lock().unwrap().pop_front();
                if let Some(event) = event {
                    event();
                }
                let next = queue.lock().unwrap().pop_front();
                let (status, reply) = next.unwrap_or((500, json!({"error": "Unexpected request"})));
                if status != 0 {
                    respond(socket, status, &reply).await;
                }
            }
        });
        Self {
            origin,
            seen,
            replies,
            meanwhile,
            task,
        }
    }

    fn reply(&self, status: u16, body: Value) {
        self.replies.lock().unwrap().push_back((status, body));
    }

    /// Makes `event` happen while the service handles a request. Each
    /// request from the next one on takes the earliest event left.
    fn meanwhile(&self, event: impl FnOnce() + Send + 'static) {
        self.meanwhile.lock().unwrap().push_back(Box::new(event));
    }

    /// The service that takes heartbeats, as `GET /v2/instance` answers.
    fn takes_heartbeats(&self) {
        self.reply(200, json!({"version": 1, "auth": {}, "syncHeartbeat": 1}));
    }

    /// A heartbeat's answer with no news.
    fn quiet(&self) {
        self.reply(200, answer(json!({})));
    }

    /// The answer to a heartbeat from a device the account didn't register.
    fn refuse(&self) {
        self.reply(403, json!({"error": "Register this device first"}));
    }

    /// The answers to a device registration: the capabilities, then the
    /// registration.
    fn register(&self) {
        self.reply(200, json!({}));
        self.reply(200, json!({"ok": true}));
    }

    /// The requests since the last call: method and path, and JSON body.
    fn take(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut *self.seen.lock().unwrap())
    }

    fn routes(&self) -> Vec<String> {
        self.take().into_iter().map(|(route, _)| route).collect()
    }

    /// The bodies of the heartbeats since the last call.
    fn heartbeats(&self) -> Vec<Value> {
        self.take()
            .into_iter()
            .filter(|(route, _)| route == HEARTBEAT)
            .map(|(_, body)| body)
            .collect()
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A heartbeat answer: `news` overrides the empty lists and the spacing.
fn answer(news: Value) -> Value {
    let mut answer =
        json!({"changed": [], "joined": [], "requests": [], "nextHeartbeatSeconds": 60});
    for (key, value) in news.as_object().unwrap() {
        answer[key] = value.clone();
    }
    answer
}

/// Signs the fixture in to the service at `origin`, with its project in the
/// account's cache and the device the account registered.
fn sign_in(f: &mut Fixture, origin: &str) {
    let owner = db::get(&f.db, "user").unwrap();
    db::set(&f.db, "config", &json!({"apiUrl": origin})).unwrap();
    crate::test_support::install_memory_keychain();
    start_session(owner.as_str().unwrap());
    f.db = db::open().unwrap();
    let id = f.project["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", id, id, &f.project).unwrap();
    db::set(&f.db, "device", &json!(DEVICE)).unwrap();
}

/// Signs `owner` in to the configured service, which selects its account.
fn start_session(owner: &str) {
    crate::auth::test_session(&json!({
        "user": {"id": owner},
        "access_token": "fixture",
        "refresh_token": "fixture",
        "expires_at": i64::MAX
    }))
    .unwrap();
}

fn project(f: &Fixture) -> String {
    f.project["id"].as_str().unwrap().to_owned()
}

/// Adds a project with `fields` to the account's cache and returns its ID.
fn add_project(f: &Fixture, fields: Value) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let mut value = json!({"id": id, "name": "Another"});
    for (key, field) in fields.as_object().unwrap() {
        value[key] = field.clone();
    }
    db::upsert(&f.db, "projects", &id, &id, &value).unwrap();
    id
}

async fn signed_in() -> (Fixture, Service, Heartbeat) {
    let mut f = Fixture::new();
    let service = Service::start().await;
    sign_in(&mut f, &service.origin);
    (f, service, Heartbeat::new())
}

/// Makes the next heartbeat due now.
fn due(heartbeat: &mut Heartbeat) {
    heartbeat.due = Instant::now();
}

/// Moves the heartbeat's clock `seconds` on.
fn wait(heartbeat: &mut Heartbeat, seconds: u64) {
    let seconds = Duration::from_secs(seconds);
    heartbeat.due -= seconds;
    heartbeat.early -= seconds;
}

#[tokio::test]
async fn a_service_without_heartbeats_gets_presence_only_until_it_takes_them() {
    let (_f, service, mut heartbeat) = signed_in().await;
    service.reply(200, json!({"version": 1, "auth": {}}));
    heartbeat.beat().await;
    assert_eq!(service.routes(), [INSTANCE]);

    // The answer holds for a while, so later beats ask nothing.
    due(&mut heartbeat);
    heartbeat.beat().await;
    assert_eq!(service.routes(), Vec::<String>::new());

    // Then the service is asked again, and an updated one gets heartbeats.
    let advertised = heartbeat.service.as_mut().unwrap();
    assert!(!advertised.accepts);
    assert!(advertised.recheck >= Instant::now() + RECHECK - Duration::from_secs(60));
    advertised.recheck = Instant::now();
    due(&mut heartbeat);
    service.takes_heartbeats();
    service.quiet();
    heartbeat.beat().await;
    assert_eq!(service.routes(), [INSTANCE, HEARTBEAT]);

    // During the next capability cache window there is only a heartbeat.
    due(&mut heartbeat);
    service.quiet();
    heartbeat.beat().await;
    assert_eq!(service.routes(), [HEARTBEAT]);
}

#[tokio::test]
async fn intake_receipt_acknowledgements_survive_restart_and_a_lost_reply() {
    let (fixture, service, mut heartbeat) = signed_in().await;
    let id = uuid::Uuid::new_v4().to_string();
    let token = uuid::Uuid::new_v4().to_string();
    let next_token = uuid::Uuid::new_v4().to_string();
    let mut receipt = json!({
        "id": id,
        "projectId": project(&fixture),
        "requestId": uuid::Uuid::new_v4().to_string(),
        "resourceId": uuid::Uuid::new_v4().to_string(),
        "audience": "team",
        "kind": "memory",
        "outcome": "held",
        "reason": "review",
        "decidedAt": "2026-12-11T01:00:00Z",
        "ackToken": token,
    });
    let capability = json!({"version": 1, "auth": {}, "syncHeartbeat": 1, "intake": 1});
    let path = "POST /v2/sync/heartbeat?intake=1";
    service.reply(200, capability.clone());
    service.reply(200, answer(json!({"receipts": [receipt]})));
    heartbeat.beat().await;
    let first = service.take();
    assert_eq!(first[0].0, INSTANCE);
    assert_eq!(first[1].0, path);
    assert!(first[1].1["receiptAcks"].is_null());
    assert_eq!(
        intake_receipts::pending(&fixture.db).unwrap().as_slice(),
        std::slice::from_ref(&token)
    );

    // A reply that never confirms delivery must leave the prior token pending,
    // including after recreating the heartbeat worker.
    let mut heartbeat = Heartbeat::new();
    service.reply(200, capability);
    service.reply(0, Value::Null);
    heartbeat.beat().await;
    let retry = service.take();
    assert_eq!(retry[0].0, INSTANCE);
    assert_eq!(retry[1].0, path);
    assert_eq!(retry[1].1["receiptAcks"], json!([token]));
    assert_eq!(
        intake_receipts::pending(&fixture.db).unwrap().as_slice(),
        std::slice::from_ref(&token)
    );

    receipt["ackToken"] = json!(next_token);
    receipt["outcome"] = json!("kept");
    receipt["reason"] = Value::Null;
    receipt["decidedAt"] = json!("2026-12-11T01:00:01Z");
    service.reply(200, answer(json!({"receipts": [receipt]})));
    due(&mut heartbeat);
    heartbeat.beat().await;
    let confirmed = service.take();
    assert_eq!(confirmed[0].0, path);
    assert_eq!(confirmed[0].1["receiptAcks"], json!([token]));
    assert_eq!(
        intake_receipts::pending(&fixture.db).unwrap().as_slice(),
        std::slice::from_ref(&next_token)
    );

    service.reply(200, answer(json!({"receipts": []})));
    due(&mut heartbeat);
    heartbeat.beat().await;
    assert_eq!(service.take()[0].1["receiptAcks"], json!([next_token]));
    assert!(intake_receipts::pending(&fixture.db).unwrap().is_empty());
    let stored = db::rows(
        &fixture.db,
        "SELECT value FROM intake_receipts WHERE id=?1",
        &[&id],
    )
    .unwrap();
    assert_eq!(stored[0]["outcome"], "kept");
    assert!(stored[0].get("ackToken").is_none());
}

#[tokio::test]
async fn a_heartbeat_lists_each_synced_project_with_its_cursor_and_policy_revision() {
    let (f, service, mut heartbeat) = signed_in().await;
    let first = project(&f);
    let fresh = add_project(&f, json!({}));
    let unknown = add_project(&f, json!({}));
    for hidden in [
        json!({"hidden": true}),
        json!({"revoked": true}),
        json!({"archivedAt": "2026-12-01T00:00:00Z"}),
        json!({"deletedAt": "2026-12-01T00:00:00Z", "purgeAfter": "2026-12-31T00:00:00Z"}),
    ] {
        add_project(&f, hidden);
    }
    // Only IDs the service's schema takes: UUIDs of version 1 to 8 and the
    // RFC 9562 variant, and the nil and max UUIDs.
    let taken = [
        "00000000-0000-0000-0000-000000000000",
        "1679091c-5a88-8faf-bfb5-e6087eb1b2dc",
        "ffffffff-ffff-ffff-ffff-ffffffffffff",
    ];
    for id in [
        "local",
        "1679091c5a884fafafb5e6087eb1b2dc",
        "1679091c-5a88-0faf-afb5-e6087eb1b2dc",
        "1679091c-5a88-9faf-afb5-e6087eb1b2dc",
        "1679091c-5a88-4faf-cfb5-e6087eb1b2dc",
        "1679091c-5a88-4faf-7fb5-e6087eb1b2dc",
    ]
    .into_iter()
    .chain(taken)
    {
        db::upsert(&f.db, "projects", id, id, &json!({"id": id})).unwrap();
    }
    f.db.execute("INSERT INTO cursors VALUES(?,12)", [&first])
        .unwrap();
    db::set(&f.db, &format!("policyRevision:{first}"), &json!(3)).unwrap();
    db::set(&f.db, &format!("policyRevision:{fresh}"), &Value::Null).unwrap();
    // A pull asks with -1 while the revision is unknown.
    db::set(&f.db, &format!("policyRevision:{unknown}"), &json!(-1)).unwrap();

    service.takes_heartbeats();
    service.quiet();
    heartbeat.beat().await;
    let mut listed = vec![
        json!({"projectId": first, "cursor": 12, "policyRevision": 3}),
        json!({"projectId": fresh, "cursor": 0}),
        json!({"projectId": unknown, "cursor": 0}),
    ];
    listed.extend(taken.map(|id| json!({"projectId": id, "cursor": 0})));
    listed.sort_by_key(|project| project["projectId"].as_str().unwrap().to_owned());
    assert_eq!(
        service.heartbeats(),
        [json!({
            "deviceId": DEVICE,
            "appVersion": env!("CARGO_PKG_VERSION"),
            "projects": listed,
        })]
    );
}

/// The spacing the service asks for is held between 10 seconds and an hour.
/// An answer that names none, or none this Mac reads, gets a minute.
#[test]
fn the_spacing_the_service_asks_for_is_held_between_10_seconds_and_an_hour() {
    let asked = [0, 9, 10, 120, 3600, 3601, u64::MAX]
        .map(|seconds| json!(seconds))
        .into_iter()
        .chain([json!(-5), json!(1.5), json!("120"), Value::Null]);
    assert_eq!(
        asked
            .map(|seconds| spacing(&json!({"nextHeartbeatSeconds": seconds})).as_secs())
            .collect::<Vec<_>>(),
        [10, 10, 10, 120, 3600, 3600, 3600, 60, 60, 60, 60]
    );
}

#[tokio::test]
async fn the_next_heartbeat_waits_as_long_as_the_service_asks() {
    let (_f, service, mut heartbeat) = signed_in().await;
    service.takes_heartbeats();
    service.reply(200, answer(json!({"nextHeartbeatSeconds": 120})));
    let sent = Instant::now();
    heartbeat.beat().await;
    assert!(heartbeat.due >= sent + Duration::from_secs(120));
    assert!(heartbeat.due <= Instant::now() + Duration::from_secs(120));
    heartbeat.beat().await;
    assert_eq!(service.routes(), [INSTANCE, HEARTBEAT]);

    // A failed heartbeat waits a minute.
    due(&mut heartbeat);
    service.reply(503, json!({"error": "Service unavailable"}));
    let sent = Instant::now();
    heartbeat.beat().await;
    assert!(heartbeat.due >= sent + SPACING);
    assert!(heartbeat.due <= Instant::now() + SPACING);
}

#[tokio::test]
async fn a_service_rolled_back_to_one_without_heartbeats_is_asked_again() {
    let (_f, service, mut heartbeat) = signed_in().await;
    service.takes_heartbeats();
    service.reply(404, json!({"error": "Not found"}));
    heartbeat.beat().await;
    due(&mut heartbeat);
    service.reply(200, json!({"version": 1, "auth": {}}));
    heartbeat.beat().await;
    assert_eq!(service.routes(), [INSTANCE, HEARTBEAT, INSTANCE]);
}

/// A new profile has no device ID, and the account has no device for it
/// until the first sync registers one. The first heartbeat stores the ID the
/// worker uses, and when the service refuses it, registers the device as a
/// sync does and goes again, so the service hears from this Mac right away.
#[tokio::test]
async fn a_new_profile_heartbeats_within_seconds() {
    let (f, service, _) = signed_in().await;
    f.db.execute("DELETE FROM meta WHERE key='device'", [])
        .unwrap();
    service.takes_heartbeats();
    service.refuse();
    service.register();
    service.quiet();
    let heartbeats = Heartbeats::start();
    let started = Instant::now();
    while service.seen.lock().unwrap().len() < 5 {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{:?}",
            service.seen.lock().unwrap()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    drop(heartbeats);

    let device = db::get(&f.db, "device").unwrap();
    assert!(device.is_string() && device != DEVICE);
    let (routes, bodies): (Vec<_>, Vec<_>) = service.take().into_iter().unzip();
    assert_eq!(
        routes,
        [INSTANCE, HEARTBEAT, CAPABILITIES, REGISTER, HEARTBEAT]
    );
    for (at, field) in [(1, "deviceId"), (3, "id"), (4, "deviceId")] {
        assert_eq!(bodies[at][field], device);
    }
}

/// The worker and the heartbeat each store a new profile's device ID when
/// they find none. When the worker stores one after the heartbeat found
/// none, the worker's stays and the heartbeat uses it too, so the account
/// registers one device.
#[tokio::test]
async fn a_device_id_the_worker_stores_meanwhile_is_the_one_the_heartbeat_uses() {
    let (f, _service, _) = signed_in().await;
    f.db.execute("DELETE FROM meta WHERE key='device'", [])
        .unwrap();
    let (worker, mut heartbeat) = (db::open().unwrap(), db::open().unwrap());
    worker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let stored = db::device(&worker).unwrap();
    // The heartbeat finds no ID, then waits to store its own until the
    // worker's write ends.
    heartbeat
        .busy_handler(Some(move |attempt| {
            attempt == 0 && worker.execute_batch("COMMIT").is_ok()
        }))
        .unwrap();
    assert_eq!(db::device(&heartbeat).unwrap(), stored);
    assert_eq!(db::get(&f.db, "device").unwrap(), stored);
}

/// A heartbeat registers the device at most once until the service takes a
/// heartbeat. One the service still refuses, or one whose registration
/// fails, waits a minute for the next, as after any failure.
#[tokio::test]
async fn a_heartbeat_refused_again_after_registering_waits_for_the_next() {
    let (_f, service, mut heartbeat) = signed_in().await;
    service.takes_heartbeats();
    service.refuse();
    service.register();
    service.refuse();
    let sent = Instant::now();
    heartbeat.beat().await;
    assert_eq!(
        service.routes(),
        [INSTANCE, HEARTBEAT, CAPABILITIES, REGISTER, HEARTBEAT]
    );
    assert!(heartbeat.due >= sent + SPACING);
    due(&mut heartbeat);
    service.refuse();
    heartbeat.beat().await;
    assert_eq!(service.routes(), [HEARTBEAT]);

    // Once the service takes one, the next refusal registers again. This
    // registration fails, so the heartbeat doesn't go again, and the next
    // refusal registers nothing either.
    due(&mut heartbeat);
    service.quiet();
    heartbeat.beat().await;
    due(&mut heartbeat);
    service.refuse();
    service.reply(200, json!({}));
    service.reply(503, json!({"error": "Service unavailable"}));
    let sent = Instant::now();
    heartbeat.beat().await;
    assert_eq!(
        service.routes(),
        [HEARTBEAT, HEARTBEAT, CAPABILITIES, REGISTER]
    );
    assert!(heartbeat.due >= sent + SPACING);
    due(&mut heartbeat);
    service.refuse();
    heartbeat.beat().await;
    assert_eq!(service.routes(), [HEARTBEAT]);
}

/// No heartbeat goes while no account is signed in, or during onboarding,
/// as the worker doesn't sync then either. Signed out, the heartbeat looks
/// only at which account is selected, which needs no database, so it hears
/// a sign-in at once. During onboarding it looks again a minute later.
#[tokio::test]
async fn no_heartbeat_goes_while_signed_out_or_during_onboarding() {
    let (f, service, mut heartbeat) = signed_in().await;
    let owner = db::get(&f.db, "user").unwrap().as_str().unwrap().to_owned();
    db::guest().unwrap();
    service.takes_heartbeats();
    service.quiet();
    heartbeat.beat().await;
    assert_eq!(service.routes(), Vec::<String>::new());
    start_session(&owner);
    heartbeat.beat().await;
    assert_eq!(service.routes(), [INSTANCE, HEARTBEAT]);

    // An account that has just signed in onboards.
    start_session(&uuid::Uuid::new_v4().to_string());
    due(&mut heartbeat);
    heartbeat.beat().await;
    assert_eq!(service.routes(), Vec::<String>::new());
    db::set(&db::open().unwrap(), "onboardingComplete", &json!(true)).unwrap();
    heartbeat.beat().await;
    assert_eq!(service.routes(), Vec::<String>::new());
    wait(&mut heartbeat, 60);
    service.quiet();
    heartbeat.beat().await;
    assert_eq!(service.routes(), [HEARTBEAT]);
}

/// Signed out, the heartbeat opens no database, not even to look for a
/// request a job finished, so it never creates the guest's.
#[tokio::test]
async fn signed_out_the_heartbeat_opens_no_database() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    collect(
        &mut heartbeat,
        &service,
        vec![notice(REQUEST, &[&id], false)],
    )
    .await;
    db::guest().unwrap();
    let guest = db::root().unwrap().join("guest");
    std::fs::remove_dir_all(&guest).unwrap();
    heartbeat.beat().await;
    assert!(!guest.exists());
    assert_eq!(service.routes(), Vec::<String>::new());
}

/// A sign-in, or a switch to another account, is heard on the next beat,
/// however long the last heartbeat asked the next to wait.
#[tokio::test]
async fn a_heartbeat_goes_at_once_after_a_sign_in_or_an_account_switch() {
    let (f, service, mut heartbeat) = signed_in().await;
    let owner = db::get(&f.db, "user").unwrap().as_str().unwrap().to_owned();
    collect(&mut heartbeat, &service, vec![]).await;
    db::guest().unwrap();
    heartbeat.beat().await;
    start_session(&owner);
    service.quiet();
    heartbeat.beat().await;
    assert_eq!(service.routes(), [HEARTBEAT]);

    // An account past onboarding.
    start_session(&uuid::Uuid::new_v4().to_string());
    db::set(&db::open().unwrap(), "onboardingComplete", &json!(true)).unwrap();
    service.quiet();
    heartbeat.beat().await;
    assert_eq!(service.routes(), [HEARTBEAT]);
}

/// A sign-in names the account before it writes the account's `user` row.
/// A beat between the two waits for the row without pausing a minute, so
/// the heartbeat goes on the beat after the row is written.
#[tokio::test]
async fn a_heartbeat_waits_for_a_sign_in_to_finish_without_pausing() {
    let (_f, service, mut heartbeat) = signed_in().await;
    collect(&mut heartbeat, &service, vec![]).await;
    start_session(&uuid::Uuid::new_v4().to_string());
    let signing_in = db::open().unwrap();
    db::set(&signing_in, "onboardingComplete", &json!(true)).unwrap();
    let user = db::get(&signing_in, "user").unwrap();
    db::set(&signing_in, "user", &Value::Null).unwrap();
    heartbeat.beat().await;
    assert_eq!(service.routes(), Vec::<String>::new());

    db::set(&signing_in, "user", &user).unwrap();
    service.quiet();
    heartbeat.beat().await;
    assert_eq!(service.routes(), [HEARTBEAT]);
}

/// A refusal that arrives after a switch to another account registers
/// nothing for the account that sent the heartbeat. The account switched to
/// registers its own device when the service refuses its first heartbeat.
#[tokio::test]
async fn a_heartbeat_refused_after_an_account_switch_registers_nothing() {
    let (_f, service, mut heartbeat) = signed_in().await;
    collect(&mut heartbeat, &service, vec![]).await;
    due(&mut heartbeat);
    service.meanwhile(|| start_session(&uuid::Uuid::new_v4().to_string()));
    service.refuse();
    heartbeat.beat().await;
    assert_eq!(service.routes(), [HEARTBEAT]);

    // The new account is past onboarding, so it heartbeats.
    let switched = db::open().unwrap();
    db::set(&switched, "onboardingComplete", &json!(true)).unwrap();
    due(&mut heartbeat);
    service.refuse();
    service.register();
    service.quiet();
    heartbeat.beat().await;
    let device = db::get(&switched, "device").unwrap();
    assert!(device.is_string() && device != DEVICE);
    let (routes, bodies): (Vec<_>, Vec<_>) = service.take().into_iter().unzip();
    assert_eq!(routes, [HEARTBEAT, CAPABILITIES, REGISTER, HEARTBEAT]);
    assert_eq!(bodies[2]["id"], device);
}

/// A sync request as a heartbeat's answer hands it out.
fn notice(id: &str, projects: &[&str], full: bool) -> Value {
    json!({
        "id": id,
        "projectIds": projects,
        "full": full,
        "requestedAt": "2026-12-10T10:00:00.000Z",
        "client": "Claude Code"
    })
}

/// The queued jobs: project, priority and reason.
fn queue(f: &Fixture) -> Vec<(String, i64, String)> {
    let mut query =
        f.db.prepare("SELECT project,priority,reason FROM sync_queue ORDER BY project")
            .unwrap();
    query
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// A job for `project`, queued for `reason`, as the worker claims it.
fn job(project: &str, priority: Priority, reason: &str) -> Job {
    let scratch = tempfile::tempdir().unwrap();
    let db = db::open_at(scratch.path()).unwrap();
    SyncQueue::request(&db, project, priority, reason).unwrap();
    SyncQueue::next(&db, SyncQueue::now()).unwrap().unwrap()
}

/// Records how `job`, started just now, ended, as the queue does when it
/// settles the job.
fn record(db: &rusqlite::Connection, job: &Job, result: &Result<Outcome>) {
    finished(db, job, &Start::of(db, job).unwrap(), result).unwrap();
}

/// Finishes `project`'s requested job with `result`, as the worker does, and
/// settles its queued row as `settle` would.
fn finish(f: &Fixture, project: &str, result: Result<Outcome>) {
    let job = job(project, Priority::User, REQUESTED);
    record(&f.db, &job, &result);
    if matches!(
        result,
        Ok(Outcome::Synced | Outcome::Skipped | Outcome::Captured | Outcome::Cancelled)
    ) {
        f.db.execute("DELETE FROM sync_queue WHERE project=?", [project])
            .unwrap();
    }
}

/// Sends the next heartbeat, answered with `news`, and returns its body.
async fn next(heartbeat: &mut Heartbeat, service: &Service, news: Value) -> Value {
    service.take();
    due(heartbeat);
    service.reply(200, answer(news));
    heartbeat.beat().await;
    let mut sent = service.heartbeats();
    assert_eq!(sent.len(), 1);
    sent.remove(0)
}

/// Collects `notices` with a first heartbeat.
async fn collect(heartbeat: &mut Heartbeat, service: &Service, notices: Vec<Value>) {
    service.takes_heartbeats();
    service.reply(200, answer(json!({"requests": notices})));
    heartbeat.beat().await;
    assert_eq!(service.routes(), [INSTANCE, HEARTBEAT]);
}

#[tokio::test]
async fn a_request_queues_its_projects_and_is_reported_once_they_sync() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    let unknown = uuid::Uuid::new_v4().to_string();
    let hidden = add_project(&f, json!({"hidden": true}));
    let other = add_project(&f, json!({}));
    let projects = [id.as_str(), &unknown, &hidden, &id];
    collect(
        &mut heartbeat,
        &service,
        vec![notice(REQUEST, &projects, false)],
    )
    .await;
    assert_eq!(queue(&f), [(id.clone(), 2, "remote".to_owned())]);

    // Until its project syncs, the request isn't reported.
    finish(&f, &id, Ok(Outcome::Yielded));
    finish(&f, &other, Ok(Outcome::Synced));
    assert_eq!(
        next(&mut heartbeat, &service, json!({}))
            .await
            .get("completed"),
        None
    );

    finish(&f, &id, Ok(Outcome::Synced));
    assert_eq!(
        next(&mut heartbeat, &service, json!({})).await["completed"],
        json!([{
            "requestId": REQUEST,
            "outcome": "synced",
            "error": "This Mac doesn't sync 2 of the 3 requested projects."
        }])
    );
    // The service took it, so no later heartbeat repeats it.
    assert_eq!(
        next(&mut heartbeat, &service, json!({}))
            .await
            .get("completed"),
        None
    );
    assert_eq!(db::get(&f.db, REQUESTS).unwrap(), Value::Null);
}

#[tokio::test]
async fn a_finished_request_waits_for_a_heartbeat_the_service_takes() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    collect(
        &mut heartbeat,
        &service,
        vec![notice(REQUEST, &[&id], false)],
    )
    .await;
    finish(&f, &id, Err("503: Service unavailable".into()));
    let failed =
        json!([{"requestId": REQUEST, "outcome": "failed", "error": "503: Service unavailable"}]);

    due(&mut heartbeat);
    service.reply(503, json!({"error": "Service unavailable"}));
    heartbeat.beat().await;
    assert_eq!(service.heartbeats()[0]["completed"], failed);
    assert_eq!(
        next(&mut heartbeat, &service, json!({})).await["completed"],
        failed
    );
    assert_eq!(
        next(&mut heartbeat, &service, json!({}))
            .await
            .get("completed"),
        None
    );
}

#[tokio::test]
async fn a_request_whose_sync_was_stopped_says_so() {
    let (f, service, mut heartbeat) = signed_in().await;
    let (id, other) = (project(&f), add_project(&f, json!({})));
    collect(
        &mut heartbeat,
        &service,
        vec![
            notice(REQUEST, &[&id], false),
            notice(LATER, &[&other], false),
        ],
    )
    .await;
    // One is stopped while it waits, the other while it runs.
    SyncQueue::cancel(&f.db, &id).unwrap();
    finish(&f, &other, Ok(Outcome::Cancelled));
    let stopped = |request| json!({"requestId": request, "outcome": "failed", "error": "Sync was stopped on this Mac."});
    assert_eq!(
        next(&mut heartbeat, &service, json!({})).await["completed"],
        json!([stopped(REQUEST), stopped(LATER)])
    );
}

#[tokio::test]
async fn a_request_says_what_this_mac_could_not_sync() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    let unknown = uuid::Uuid::new_v4().to_string();
    collect(
        &mut heartbeat,
        &service,
        vec![
            notice(REQUEST, &[&id], true),
            notice(LATER, &[&unknown], false),
        ],
    )
    .await;
    // A project removed from this Mac before its job ran doesn't sync.
    finish(&f, &id, Ok(Outcome::Skipped));
    assert_eq!(
        next(&mut heartbeat, &service, json!({})).await["completed"],
        json!([
            {
                "requestId": REQUEST,
                "outcome": "failed",
                "error": format!("This Mac doesn't sync the requested project. {FULL}")
            },
            {
                "requestId": LATER,
                "outcome": "failed",
                "error": "This Mac doesn't sync the requested project."
            }
        ])
    );
}

#[tokio::test]
async fn a_full_request_is_reported_as_the_sync_this_mac_ran() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    collect(
        &mut heartbeat,
        &service,
        vec![notice(REQUEST, &[&id], true)],
    )
    .await;
    finish(&f, &id, Ok(Outcome::Deferred));
    assert_eq!(
        next(&mut heartbeat, &service, json!({})).await["completed"],
        json!([{
            "requestId": REQUEST,
            "outcome": "synced",
            "error": FULL
        }])
    );
}

#[tokio::test]
async fn a_failure_fits_the_protocol_and_a_timed_out_request_is_dropped() {
    let (f, service, mut heartbeat) = signed_in().await;
    let (id, other) = (project(&f), add_project(&f, json!({})));
    collect(
        &mut heartbeat,
        &service,
        vec![
            notice(REQUEST, &[&id], false),
            notice(LATER, &[&other], false),
        ],
    )
    .await;
    // 499 one-unit characters, then emoji of two units each.
    let long = format!("{}😀😀", "é".repeat(499));
    finish(&f, &id, Err(long));

    // The service times out a request it heard nothing about for an hour.
    let mut requests = db::get(&f.db, REQUESTS).unwrap();
    requests[LATER]["receivedAt"] = json!(SyncQueue::now() - LIFETIME);
    db::set(&f.db, REQUESTS, &requests).unwrap();

    let completed = next(&mut heartbeat, &service, json!({})).await["completed"].clone();
    let error = completed[0]["error"].as_str().unwrap();
    assert_eq!(error, format!("{}…", "é".repeat(499)));
    assert_eq!(error.encode_utf16().count(), 500);
    assert_eq!(completed.as_array().unwrap().len(), 1);
    assert_eq!(db::get(&f.db, REQUESTS).unwrap(), Value::Null);
}

#[tokio::test]
async fn the_worker_answers_a_request_when_its_job_finishes() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    collect(
        &mut heartbeat,
        &service,
        vec![notice(REQUEST, &[&id], false)],
    )
    .await;
    // The project is hidden on this Mac before its job runs.
    let mut hidden = f.project.clone();
    hidden["hidden"] = json!(true);
    db::upsert(&f.db, "projects", &id, &id, &hidden).unwrap();
    let interval = crate::sync_schedule::Interval::from_config(&json!({}));
    let mut queue = SyncQueue::new(SyncQueue::now());
    assert!(queue
        .run_next(&interval, crate::sync::run_job)
        .await
        .unwrap());
    assert_eq!(
        next(&mut heartbeat, &service, json!({})).await["completed"],
        json!([{
            "requestId": REQUEST,
            "outcome": "failed",
            "error": "This Mac doesn't sync the requested project."
        }])
    );
}

#[tokio::test]
async fn a_change_on_the_service_queues_its_project_unless_a_job_waits() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    let retrying = add_project(&f, json!({}));
    let later = SyncQueue::now() + 10 * 60 * 1000;
    SyncQueue::request_at(&f.db, &retrying, Priority::Local, "retry", later).unwrap();
    let unknown = uuid::Uuid::new_v4().to_string();
    service.takes_heartbeats();
    service.reply(200, answer(json!({"changed": [id, retrying, unknown]})));
    heartbeat.beat().await;

    let mut expected = vec![
        (id, 1, "remote-change".to_owned()),
        (retrying.clone(), 1, "retry".to_owned()),
    ];
    expected.sort();
    assert_eq!(queue(&f), expected);
    // The waiting job keeps its time, so a change doesn't cut a retry's wait.
    let not_before: i64 =
        f.db.query_row(
            "SELECT not_before FROM sync_queue WHERE project=?",
            [&retrying],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(not_before, later);
}

/// Cancel holds a project back from syncs nobody asked for, as long as the
/// timer waits after it, and a change on the service is one of those.
#[tokio::test]
async fn a_change_on_the_service_doesnt_restart_a_cancelled_sync() {
    let (f, service, mut heartbeat) = signed_in().await;
    let queued = project(&f);
    SyncQueue::request(&f.db, &queued, Priority::User, "sync now").unwrap();
    SyncQueue::cancel(&f.db, &queued).unwrap();
    let running = add_project(&f, json!({}));
    SyncQueue::request(&f.db, &running, Priority::User, "sync now").unwrap();
    let app = db::open().unwrap();
    let interval = crate::sync_schedule::Interval::from_config(&json!({}));
    let mut worker = SyncQueue::new(SyncQueue::now());
    assert!(worker
        .run_next(&interval, async |_, job| {
            SyncQueue::cancel(&app, &job.project)?;
            Ok(Outcome::Synced)
        })
        .await
        .unwrap());
    assert_eq!(queue(&f), []);

    collect(&mut heartbeat, &service, vec![]).await;
    let changed = json!({"changed": [queued, running]});
    next(&mut heartbeat, &service, changed.clone()).await;
    assert_eq!(queue(&f), []);

    // Once the timer would sync them again, so does a change.
    let over = SyncQueue::now() - interval.duration().as_millis() as i64 - 1000;
    for project in [&queued, &running] {
        db::set(&f.db, &format!("syncCancelledAt:{project}"), &json!(over)).unwrap();
    }
    next(&mut heartbeat, &service, changed).await;
    let mut expected = vec![
        (queued, 1, "remote-change".to_owned()),
        (running, 1, "remote-change".to_owned()),
    ];
    expected.sort();
    assert_eq!(queue(&f), expected);
}

/// A sync request is a new ask, so it syncs a project whose sync someone
/// cancelled.
#[tokio::test]
async fn a_sync_request_syncs_a_cancelled_project() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    SyncQueue::request(&f.db, &id, Priority::User, "sync now").unwrap();
    SyncQueue::cancel(&f.db, &id).unwrap();
    collect(
        &mut heartbeat,
        &service,
        vec![notice(REQUEST, &[&id], false)],
    )
    .await;
    assert_eq!(queue(&f), [(id, 2, REQUESTED.to_owned())]);
}

#[tokio::test]
async fn a_project_the_account_joined_refreshes_the_project_list_once() {
    let (f, service, mut heartbeat) = signed_in().await;
    // The service lists a project hidden on this Mac as joined, but this
    // Mac already knows it.
    let hidden = add_project(&f, json!({"hidden": true}));
    service.takes_heartbeats();
    service.reply(200, answer(json!({"joined": [hidden]})));
    heartbeat.beat().await;
    assert_eq!(queue(&f), []);

    let joined = uuid::Uuid::new_v4().to_string();
    next(
        &mut heartbeat,
        &service,
        json!({"joined": [hidden, joined]}),
    )
    .await;
    assert_eq!(queue(&f), [(WORKSPACE.to_owned(), 1, "joined".to_owned())]);

    // A project the refresh didn't bring doesn't refresh the list again.
    f.db.execute("DELETE FROM sync_queue", []).unwrap();
    next(&mut heartbeat, &service, json!({"joined": [joined]})).await;
    assert_eq!(queue(&f), []);
}

#[tokio::test]
async fn a_heartbeat_reports_the_jobs_finished_since_the_last_one_as_a_run() {
    let (f, service, mut heartbeat) = signed_in().await;
    let (id, other) = (project(&f), add_project(&f, json!({})));
    service.takes_heartbeats();
    service.quiet();
    heartbeat.beat().await;
    assert_eq!(service.heartbeats()[0].get("lastRun"), None);

    let run = |project: &str, priority, reason, result| {
        record(&f.db, &job(project, priority, reason), &result);
    };
    let started = db::now();
    run(WORKSPACE, Priority::Timer, "timer", Ok(Outcome::Synced));
    run(&id, Priority::Timer, "timer", Ok(Outcome::Synced));
    run(&id, Priority::Local, "remote-change", Ok(Outcome::Deferred));
    let sent = next(&mut heartbeat, &service, json!({})).await;
    let finished_at = sent["lastRun"]["finishedAt"].as_str().unwrap().to_owned();
    assert!(finished_at >= started && finished_at <= db::now());
    assert_eq!(
        sent["lastRun"],
        json!({
            "finishedAt": finished_at,
            "outcome": "synced",
            "trigger": "timer",
            "projects": 1,
            "error": null
        })
    );
    // The service keeps the run it took, so later heartbeats don't repeat it.
    assert_eq!(
        next(&mut heartbeat, &service, json!({}))
            .await
            .get("lastRun"),
        None
    );

    // A job that was stopped or had nothing to sync isn't a run.
    run(&id, Priority::User, "sync now", Ok(Outcome::Cancelled));
    run(&other, Priority::Timer, "timer", Ok(Outcome::Skipped));
    run(&other, Priority::Timer, "timer", Ok(Outcome::Yielded));
    assert_eq!(
        next(&mut heartbeat, &service, json!({}))
            .await
            .get("lastRun"),
        None
    );

    // A run says what asked for it and its first error, until a heartbeat
    // takes it. The service is back once a later job syncs.
    run(
        &id,
        Priority::User,
        "sync now",
        Err("Folder unavailable".into()),
    );
    run(
        &other,
        Priority::User,
        REQUESTED,
        Err("503: Service unavailable".into()),
    );
    run(WORKSPACE, Priority::Timer, "timer", Ok(Outcome::Synced));
    due(&mut heartbeat);
    service.reply(503, json!({"error": "Service unavailable"}));
    heartbeat.beat().await;
    let failed = service.heartbeats()[0]["lastRun"].clone();
    assert_eq!(failed["outcome"], "failed");
    assert_eq!(failed["trigger"], "request");
    assert_eq!(failed["projects"], 2);
    assert_eq!(failed["error"], "Folder unavailable");
    assert_eq!(
        next(&mut heartbeat, &service, json!({})).await["lastRun"],
        failed
    );
    assert_eq!(
        next(&mut heartbeat, &service, json!({}))
            .await
            .get("lastRun"),
        None
    );

    // Someone asking in the app is a manual run.
    run(&id, Priority::User, "sync now", Ok(Outcome::Synced));
    assert_eq!(
        next(&mut heartbeat, &service, json!({})).await["lastRun"]["trigger"],
        "manual"
    );
}

/// Claims `project`'s job, as the worker does when it starts one.
fn claim(f: &Fixture, project: &str) {
    let claim = json!(uuid::Uuid::new_v4().to_string());
    db::set(&f.db, &format!("syncClaim:{project}"), &claim).unwrap();
}

/// A request collected while its project's job runs waits for the next job,
/// since the running one may be past what the request asks it to sync.
#[tokio::test]
async fn a_request_collected_during_its_projects_job_waits_for_the_next() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    claim(&f, &id);
    collect(
        &mut heartbeat,
        &service,
        vec![notice(REQUEST, &[&id], false)],
    )
    .await;
    let job = job(&id, Priority::User, REQUESTED);
    record(&f.db, &job, &Ok(Outcome::Synced));
    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert!(sent.get("completed").is_none(), "{sent}");

    claim(&f, &id);
    record(&f.db, &job, &Ok(Outcome::Synced));
    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(
        sent["completed"],
        json!([{"requestId": REQUEST, "outcome": "synced"}])
    );
}

/// Whether a job ran before a request came is told by the job's claim, not
/// by the clock. A clock set back since the request came doesn't make it
/// wait for a job that never comes and report its sync as stopped.
#[tokio::test]
async fn a_clock_set_back_doesnt_make_a_request_report_a_stop() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    collect(
        &mut heartbeat,
        &service,
        vec![notice(REQUEST, &[&id], false)],
    )
    .await;
    let mut requests = load(&f.db).unwrap();
    requests.get_mut(REQUEST).unwrap().received_at += LIFETIME;
    store(&f.db, &requests).unwrap();
    finish(&f, &id, Ok(Outcome::Synced));
    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(
        sent["completed"],
        json!([{"requestId": REQUEST, "outcome": "synced"}])
    );
}

/// A failing heartbeat is noted on this Mac once until it fails another way
/// or goes again, with only how it failed: never what the service said, nor
/// anything else an error carries.
#[test]
fn a_failing_heartbeat_is_noted_once_with_only_how_it_failed() {
    let mut heartbeat = Heartbeat::new();
    let offline = "Cloud unavailable; local work stays queued";
    let noted = [
        heartbeat.note(Some(
            "400: Invalid project 1679091c-5a88-4faf-afb5-e6087eb1b2dc",
        )),
        heartbeat.note(Some("400: Invalid request")),
        heartbeat.note(Some(offline)),
        heartbeat.note(Some(offline)),
        heartbeat.note(Some("unable to open database file: /Users/someone/Orka")),
        heartbeat.note(None),
        heartbeat.note(None),
    ];
    assert_eq!(
        noted.map(|line| line.unwrap_or_default()),
        [
            "Thencee sync heartbeat failed: the service answered 400",
            "",
            "Thencee sync heartbeat failed: this Mac is offline",
            "",
            "Thencee sync heartbeat failed: on this Mac",
            "Thencee sync heartbeat: sent again",
            "",
        ]
    );
}

/// Heartbeats go again only once the service takes one, so a failure stays
/// noted while none goes, as while the service takes none.
#[tokio::test]
async fn a_failing_heartbeat_is_noted_as_sent_again_only_once_one_goes() {
    let (_f, service, mut heartbeat) = signed_in().await;
    service.takes_heartbeats();
    service.reply(404, json!({"error": "Not found"}));
    heartbeat.beat().await;
    let failed = Some("the service answered 404".to_owned());
    assert_eq!(heartbeat.failing, failed);

    // The service was rolled back to one without heartbeats.
    due(&mut heartbeat);
    service.reply(200, json!({"version": 1, "auth": {}}));
    heartbeat.beat().await;
    assert_eq!(service.routes(), [INSTANCE, HEARTBEAT, INSTANCE]);
    assert_eq!(heartbeat.failing, failed);

    due(&mut heartbeat);
    heartbeat.service = None;
    service.takes_heartbeats();
    service.quiet();
    heartbeat.beat().await;
    assert_eq!(service.routes(), [INSTANCE, HEARTBEAT]);
    assert_eq!(heartbeat.failing, None);
}

/// Another process holding the database doesn't stop a heartbeat: it goes
/// without the outcomes and the run it would record, which go with the next.
#[tokio::test]
async fn a_heartbeat_goes_while_another_process_holds_the_database() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    collect(
        &mut heartbeat,
        &service,
        vec![notice(REQUEST, &[&id], false)],
    )
    .await;
    finish(&f, &id, Ok(Outcome::Synced));
    let other = db::open().unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(sent["projects"][0]["projectId"], id);
    assert!(sent.get("completed").is_none(), "{sent}");
    assert!(sent.get("lastRun").is_none(), "{sent}");

    other.execute_batch("COMMIT").unwrap();
    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(
        sent["completed"],
        json!([{"requestId": REQUEST, "outcome": "synced"}])
    );
    assert_eq!(sent["lastRun"]["outcome"], "synced");
}

/// While another process holds the database, a heartbeat waits for it a
/// second in all, not a second for each thing it records, and goes without
/// what it couldn't record. The answer it couldn't record goes in with the
/// next heartbeat. SQLite counts a wait as the time it sleeps, which a busy
/// machine stretches, so the test reads how long each connection the
/// heartbeat opens may wait rather than time the heartbeat.
#[tokio::test]
async fn a_heartbeat_waits_for_another_processs_writes_a_second_in_all() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    collect(
        &mut heartbeat,
        &service,
        vec![notice(REQUEST, &[&id], false)],
    )
    .await;
    finish(&f, &id, Ok(Outcome::Synced));
    let other = db::open().unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    // The first heartbeat can't record its answer, so the next one has
    // something to write with each connection it opens, and each write waits
    // as long as its connection may: that answer, then the outcomes and the
    // run, then that answer again before its own.
    let news = json!({"requests": [notice(LATER, &[&id], false)]});
    next(&mut heartbeat, &service, news).await;
    WAITS.take();
    let sent = next(&mut heartbeat, &service, json!({})).await;
    let waits = WAITS.take();
    assert!(sent.get("completed").is_none(), "{sent}");
    let patience = PATIENCE.as_millis() as i64;
    assert_eq!(waits.len(), 3, "{waits:?}");
    assert!(waits[0] > patience / 2, "{waits:?}");
    assert!(waits.iter().sum::<i64>() <= patience, "{waits:?}");

    other.execute_batch("COMMIT").unwrap();
    next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(queue(&f), [(id, 2, REQUESTED.to_owned())]);
}

/// A heartbeat's second of patience doesn't count the time it waits for the
/// service. One that asks a slow service whether it takes heartbeats, then
/// finds the database held for a moment, still records the answer.
#[tokio::test]
async fn a_slow_service_leaves_a_heartbeat_its_patience() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    let other = db::open().unwrap();
    service.meanwhile(move || {
        // Another process starts a write, and the service answers after the
        // heartbeat's second. The write ends a moment later.
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        std::thread::sleep(PATIENCE + Duration::from_millis(100));
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            other.execute_batch("COMMIT").unwrap();
        });
    });
    service.takes_heartbeats();
    let news = json!({"requests": [notice(REQUEST, &[&id], false)]});
    service.reply(200, answer(news));
    WAITS.take();
    heartbeat.beat().await;
    let waits = WAITS.take();
    assert_eq!(service.routes(), [INSTANCE, HEARTBEAT]);
    assert!(waits[1] > PATIENCE.as_millis() as i64 / 2, "{waits:?}");
    assert_eq!(queue(&f), [(id, 2, REQUESTED.to_owned())]);
}

/// An answer this Mac can't record while another process holds the
/// database is kept and recorded with the next heartbeat, so a request the
/// service handed out once isn't lost.
#[tokio::test]
async fn an_answer_recorded_while_the_database_is_held_is_recorded_later() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    collect(&mut heartbeat, &service, vec![]).await;
    let other = Arc::new(Mutex::new(db::open().unwrap()));
    let holding = Arc::clone(&other);
    service.meanwhile(move || {
        holding
            .lock()
            .unwrap()
            .execute_batch("BEGIN IMMEDIATE")
            .unwrap();
    });
    let news = json!({"requests": [notice(REQUEST, &[&id], false)]});
    next(&mut heartbeat, &service, news).await;
    assert_eq!(queue(&f), []);

    other.lock().unwrap().execute_batch("COMMIT").unwrap();
    next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(queue(&f), [(id, 2, REQUESTED.to_owned())]);
}

/// An answer is recorded before the project list refreshes, as the service
/// hands out each request once. A refresh that fails goes again with the
/// next heartbeat, which doesn't record the answer a second time.
#[tokio::test]
async fn an_answer_is_recorded_before_the_project_list_refreshes() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    let other = add_project(&f, json!({}));
    collect(&mut heartbeat, &service, vec![]).await;
    f.db.execute_batch(&format!(
        "CREATE TRIGGER busy BEFORE INSERT ON sync_queue WHEN NEW.project='{WORKSPACE}'
         BEGIN SELECT RAISE(ABORT,'database is locked'); END"
    ))
    .unwrap();
    let news = json!({
        "requests": [notice(REQUEST, &[&id], false)],
        "changed": [other],
        "joined": [uuid::Uuid::new_v4().to_string()],
    });
    next(&mut heartbeat, &service, news).await;
    let mut queued = vec![
        (id.clone(), 2, REQUESTED.to_owned()),
        (other.clone(), 1, "remote-change".to_owned()),
    ];
    queued.sort();
    assert_eq!(queue(&f), queued);

    // The jobs ran before the next heartbeat.
    f.db.execute_batch("DROP TRIGGER busy").unwrap();
    finish(&f, &id, Ok(Outcome::Synced));
    f.db.execute("DELETE FROM sync_queue WHERE project=?", [&other])
        .unwrap();
    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(
        sent["completed"],
        json!([{"requestId": REQUEST, "outcome": "synced"}])
    );
    assert_eq!(queue(&f), [(WORKSPACE.to_owned(), 1, "joined".to_owned())]);
}

/// An answer recorded late forgets the run its heartbeat sent, but not one
/// that later jobs joined since, which the service hasn't taken.
#[tokio::test]
async fn an_answer_forgets_only_the_run_its_heartbeat_sent() {
    let (f, _service, _) = signed_in().await;
    let run = |finished: &str| json!({"finishedAt": finished, "trigger": "timer", "projects": []});
    db::set(&f.db, SENT, &run("2026-12-10T10:01:00.000Z")).unwrap();
    let sent = json!({"lastRun": run("2026-12-10T10:00:00.000Z")});
    answered(&f.db, &sent, &answer(json!({}))).unwrap();
    assert_eq!(
        db::get(&f.db, SENT).unwrap()["finishedAt"],
        "2026-12-10T10:01:00.000Z"
    );
    let sent = json!({"lastRun": run("2026-12-10T10:01:00.000Z")});
    answered(&f.db, &sent, &answer(json!({}))).unwrap();
    assert_eq!(db::get(&f.db, SENT).unwrap(), Value::Null);
}

/// The answer to a heartbeat is about the account that sent it. One that
/// arrives after a switch to another account changes neither account, and
/// is recorded once its account is selected again.
#[tokio::test]
async fn an_answer_that_arrives_after_an_account_switch_waits_for_its_account() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    let owner = db::get(&f.db, "user").unwrap().as_str().unwrap().to_owned();
    collect(&mut heartbeat, &service, vec![]).await;
    service.meanwhile(|| start_session(&uuid::Uuid::new_v4().to_string()));
    let news = json!({"requests": [notice(REQUEST, &[&id], false)], "changed": [id]});
    next(&mut heartbeat, &service, news).await;

    let switched = db::open().unwrap();
    for db in [&f.db, &switched] {
        assert!(load(db).unwrap().is_empty());
        assert!(!SyncQueue::queued(db, &id).unwrap());
    }

    start_session(&owner);
    next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(queue(&f), [(id, 2, REQUESTED.to_owned())]);
}

/// An answer this Mac couldn't record before a switch to another account
/// waits for its account through the other account's heartbeats.
#[tokio::test]
async fn an_answer_kept_through_an_account_switch_is_recorded_for_its_account() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    let owner = db::get(&f.db, "user").unwrap().as_str().unwrap().to_owned();
    collect(&mut heartbeat, &service, vec![]).await;
    let other = Arc::new(Mutex::new(db::open().unwrap()));
    let holding = Arc::clone(&other);
    service.meanwhile(move || {
        holding
            .lock()
            .unwrap()
            .execute_batch("BEGIN IMMEDIATE")
            .unwrap();
    });
    let news = json!({"requests": [notice(REQUEST, &[&id], false)]});
    next(&mut heartbeat, &service, news).await;
    other.lock().unwrap().execute_batch("COMMIT").unwrap();

    start_session(&uuid::Uuid::new_v4().to_string());
    let switched = db::open().unwrap();
    db::set(&switched, "onboardingComplete", &json!(true)).unwrap();
    service.quiet();
    heartbeat.beat().await;
    assert_eq!(service.routes(), [HEARTBEAT]);
    assert!(load(&switched).unwrap().is_empty());
    assert!(!SyncQueue::queued(&switched, &id).unwrap());

    start_session(&owner);
    next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(queue(&f), [(id, 2, REQUESTED.to_owned())]);
}

/// A request waiting on a job someone cancelled reports the stop, also when
/// the cancel lands after the job's last check.
#[tokio::test]
async fn a_request_reports_a_sync_cancelled_after_the_jobs_last_check() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    collect(
        &mut heartbeat,
        &service,
        vec![notice(REQUEST, &[&id], false)],
    )
    .await;
    // A job for a project this Mac no longer syncs ends without a check.
    f.db.execute(
        "UPDATE projects SET value=json_set(value,'$.revoked',1) WHERE id=?",
        [&id],
    )
    .unwrap();
    let app = db::open().unwrap();
    let interval = crate::sync_schedule::Interval::from_config(&json!({}));
    let mut worker = SyncQueue::new(SyncQueue::now());
    assert!(worker
        .run_next(&interval, async |db, job| {
            SyncQueue::cancel(&app, &job.project)?;
            crate::sync::run_job(db, job).await
        })
        .await
        .unwrap());

    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(
        sent["completed"],
        json!([{"requestId": REQUEST, "outcome": "failed", "error": STOPPED}])
    );
}

/// A request for a project the account just joined waits while the
/// workspace sync adds the project to this Mac, then for the project's sync.
#[tokio::test]
async fn a_request_for_a_just_joined_project_waits_for_its_first_sync() {
    let (f, service, mut heartbeat) = signed_in().await;
    let joined = uuid::Uuid::new_v4().to_string();
    service.takes_heartbeats();
    service.reply(
        200,
        answer(json!({
            "requests": [notice(REQUEST, &[&joined], false)],
            "joined": [joined],
        })),
    );
    heartbeat.beat().await;
    assert_eq!(service.routes(), [INSTANCE, HEARTBEAT]);
    let mut expected = vec![
        (WORKSPACE.to_owned(), 2, REQUESTED.to_owned()),
        (joined.clone(), 2, REQUESTED.to_owned()),
    ];
    expected.sort();
    assert_eq!(queue(&f), expected);
    let workspace = job(WORKSPACE, Priority::User, REQUESTED);
    record(&f.db, &workspace, &Ok(Outcome::Synced));
    let sent = next(&mut heartbeat, &service, json!({"joined": [joined]})).await;
    assert!(sent.get("completed").is_none(), "{sent}");

    let value = json!({"id": joined, "name": "Joined"});
    db::upsert(&f.db, "projects", &joined, &joined, &value).unwrap();
    let job = job(&joined, Priority::User, REQUESTED);
    record(&f.db, &job, &Ok(Outcome::Synced));
    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(
        sent["completed"],
        json!([{"requestId": REQUEST, "outcome": "synced"}])
    );
}

/// A request for a project the account just joined fails with the error of
/// the workspace sync that would have added the project, when that failed.
#[tokio::test]
async fn a_request_for_a_just_joined_project_says_why_the_workspace_sync_failed() {
    let (f, service, mut heartbeat) = signed_in().await;
    let joined = uuid::Uuid::new_v4().to_string();
    service.takes_heartbeats();
    service.reply(
        200,
        answer(json!({
            "requests": [notice(REQUEST, &[&joined], false)],
            "joined": [joined],
        })),
    );
    heartbeat.beat().await;
    let offline = "Cloud unavailable; local work stays queued";
    let workspace = job(WORKSPACE, Priority::User, REQUESTED);
    record(&f.db, &workspace, &Err(offline.into()));
    finish(&f, &joined, Ok(Outcome::Skipped));
    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(
        sent["completed"],
        json!([{"requestId": REQUEST, "outcome": "failed", "error": offline}])
    );
}

/// Teammates' changes can keep the queue ready for good. Between jobs the
/// background worker still stops for an update waiting to install, and the
/// foreground worker once the background one takes over.
#[tokio::test]
async fn steady_changes_on_the_service_dont_keep_a_worker_from_stopping() {
    let (f, _service, _) = signed_in().await;
    let (first, second) = (project(&f), add_project(&f, json!({})));
    let (updates, _host) = crate::headless_sync::tests::Updates::replace();
    let interval = crate::sync_schedule::Interval::from_config(&json!({}));
    let stop: [&dyn Fn(); 2] = [
        &|| updates.installing.store(true, Ordering::Relaxed),
        &|| db::set(&f.db, "background", &json!(true)).unwrap(),
    ];
    for (foreground, stop) in [false, true].into_iter().zip(stop) {
        db::set(&f.db, "background", &json!(!foreground)).unwrap();
        hint(&f.db, &first, "remote-change").unwrap();
        let jobs = std::cell::Cell::new(0);
        let mut worker = SyncQueue::new(SyncQueue::now());
        let until = std::time::Instant::now() + Duration::from_secs(60);
        crate::sync::drain_queue(&mut worker, &interval, foreground, until, async |_, job| {
            jobs.set(jobs.get() + 1);
            if jobs.get() == 3 {
                stop();
            }
            // Each heartbeat brings a change to the other project, up to a
            // point, so a worker that doesn't stop still ends this test.
            let other = if job.project == first {
                &second
            } else {
                &first
            };
            if jobs.get() < 10 {
                hint(&f.db, other, "remote-change")?;
            }
            Ok(Outcome::Synced)
        })
        .await;
        assert_eq!(jobs.get(), 3, "foreground: {foreground}");
        f.db.execute("DELETE FROM sync_queue", []).unwrap();
    }
}

/// However many jobs stay ready, a worker drains the queue only until the
/// time it was given passes, then goes on with the rest of its tick.
#[tokio::test]
async fn a_drain_ends_when_its_time_is_up() {
    let (f, _service, _) = signed_in().await;
    let (first, second) = (project(&f), add_project(&f, json!({})));
    let interval = crate::sync_schedule::Interval::from_config(&json!({}));
    db::set(&f.db, "background", &json!(true)).unwrap();
    hint(&f.db, &first, "remote-change").unwrap();
    let jobs = std::cell::Cell::new(0);
    let mut worker = SyncQueue::new(SyncQueue::now());
    let until = std::time::Instant::now() + Duration::from_millis(500);
    crate::sync::drain_queue(&mut worker, &interval, false, until, async |_, job| {
        jobs.set(jobs.get() + 1);
        tokio::time::sleep(Duration::from_millis(100)).await;
        let other = if job.project == first {
            &second
        } else {
            &first
        };
        if jobs.get() < 30 {
            hint(&f.db, other, "remote-change")?;
        }
        Ok(Outcome::Synced)
    })
    .await;
    // Each job takes 100 ms, and none starts once the 500 ms are up.
    assert!((1..=5).contains(&jobs.get()), "{} jobs", jobs.get());
}

/// Teammates' changes can keep jobs for them ready for good. A job the
/// timer queued, as for this Mac's own edits it hasn't sent, still runs
/// once it has waited a minute behind them. One the timer just queued
/// waits its turn.
#[tokio::test]
async fn steady_changes_on_the_service_dont_keep_a_timed_sync_waiting() {
    let (f, _service, _) = signed_in().await;
    let (first, second) = (project(&f), add_project(&f, json!({})));
    let (waited, queued) = (add_project(&f, json!({})), add_project(&f, json!({})));
    let interval = crate::sync_schedule::Interval::from_config(&json!({}));
    db::set(&f.db, "background", &json!(true)).unwrap();
    let now = SyncQueue::now();
    SyncQueue::enqueue(&f.db, &waited, Priority::Timer, "timer", now - 61_000).unwrap();
    SyncQueue::enqueue(&f.db, &queued, Priority::Timer, "timer", now).unwrap();
    hint(&f.db, &first, "remote-change").unwrap();
    let ran = std::cell::RefCell::new(Vec::new());
    let mut worker = SyncQueue::new(now);
    let until = std::time::Instant::now() + Duration::from_millis(500);
    crate::sync::drain_queue(&mut worker, &interval, false, until, async |_, job| {
        ran.borrow_mut().push(job.project.clone());
        tokio::time::sleep(Duration::from_millis(50)).await;
        let other = if job.project == first {
            &second
        } else {
            &first
        };
        hint(&f.db, other, "remote-change")?;
        Ok(Outcome::Synced)
    })
    .await;
    let ran = ran.into_inner();
    assert!(ran.contains(&waited), "{ran:?}");
    assert!(!ran.contains(&queued), "{ran:?}");
}

/// A workspace sync that runs when the answer names a joined project may
/// have listed the projects before the join, so another follows it.
#[tokio::test]
async fn a_project_joined_while_the_workspace_syncs_refreshes_the_list_after() {
    let (f, service, mut heartbeat) = signed_in().await;
    let joined = uuid::Uuid::new_v4().to_string();
    SyncQueue::request(&f.db, WORKSPACE, Priority::Timer, "timer").unwrap();
    service.takes_heartbeats();
    service.reply(200, answer(json!({"joined": [joined]})));
    let interval = crate::sync_schedule::Interval::from_config(&json!({}));
    let mut worker = SyncQueue::new(SyncQueue::now());
    assert!(worker
        .run_next(&interval, async |_, job| {
            assert_eq!(job.project, WORKSPACE);
            heartbeat.beat().await;
            Ok(Outcome::Synced)
        })
        .await
        .unwrap());
    assert_eq!(service.routes(), [INSTANCE, HEARTBEAT]);
    let next = SyncQueue::next(&f.db, SyncQueue::now()).unwrap();
    assert_eq!(next.map(|job| job.project), Some(WORKSPACE.to_owned()));
}

/// A joined project counts as handled only once the workspace sync that
/// adds it is queued.
#[tokio::test]
async fn a_joined_project_is_tried_again_when_its_workspace_sync_cant_queue() {
    let (f, _service, mut heartbeat) = signed_in().await;
    let owner = db::get(&f.db, "user").unwrap().as_str().unwrap().to_owned();
    let joined = json!([uuid::Uuid::new_v4().to_string()]);
    let read_only = db::CacheScope::current().unwrap().open_read_only().unwrap();
    assert!(heartbeat.refresh(&read_only, &owner, &joined).is_err());
    assert_eq!(queue(&f), []);

    heartbeat.refresh(&f.db, &owner, &joined).unwrap();
    assert_eq!(queue(&f), [(WORKSPACE.to_owned(), 1, "joined".to_owned())]);
}

/// A crash leaves the jobs it claimed. Recovery, by the worker or a headless
/// pass, queues each again, and their requests wait for it, but drops one
/// someone cancelled, whose requests then stopped. The cancel still holds
/// back a change on the service, as it does the timer.
#[tokio::test]
async fn requests_on_jobs_a_crash_left_wait_for_recovery() {
    let (f, service, mut heartbeat) = signed_in().await;
    let (kept, stopped) = (project(&f), add_project(&f, json!({})));
    let notices = vec![
        notice(REQUEST, &[&kept], false),
        notice(LATER, &[&stopped], false),
    ];
    collect(&mut heartbeat, &service, notices).await;
    for project in [&kept, &stopped] {
        f.db.execute(
            "UPDATE sync_queue SET not_before=?1 WHERE project=?2",
            rusqlite::params![i64::MAX, project],
        )
        .unwrap();
        let claim = json!(uuid::Uuid::new_v4().to_string());
        db::set(&f.db, &format!("syncClaim:{project}"), &claim).unwrap();
    }
    SyncQueue::cancel(&f.db, &stopped).unwrap();
    SyncQueue::recover(&f.db, SyncQueue::now()).unwrap();

    let sent = next(&mut heartbeat, &service, json!({"changed": [stopped]})).await;
    assert_eq!(
        sent["completed"],
        json!([{"requestId": LATER, "outcome": "failed", "error": STOPPED}])
    );
    assert_eq!(queue(&f), [(kept.clone(), 2, REQUESTED.to_owned())]);

    let job = job(&kept, Priority::User, REQUESTED);
    record(&f.db, &job, &Ok(Outcome::Synced));
    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(
        sent["completed"],
        json!([{"requestId": REQUEST, "outcome": "synced"}])
    );
}

/// A job that finishes while a heartbeat is out is in the next heartbeat's
/// run, and the run the service took isn't reported again.
#[tokio::test]
async fn a_job_that_finishes_during_a_heartbeat_is_in_the_next_run() {
    let (f, service, mut heartbeat) = signed_in().await;
    let (id, other) = (project(&f), add_project(&f, json!({})));
    collect(&mut heartbeat, &service, vec![]).await;
    record(
        &f.db,
        &job(&id, Priority::Timer, "timer"),
        &Ok(Outcome::Synced),
    );
    service.meanwhile(move || {
        let db = db::open().unwrap();
        let job = job(&other, Priority::User, "sync now");
        record(&db, &job, &Ok(Outcome::Synced));
    });
    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(sent["lastRun"]["trigger"], "timer");

    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(sent["lastRun"]["trigger"], "manual");
    assert_eq!(sent["lastRun"]["projects"], 1);
}

/// A run reports a failure only while it lasts: a project's until a later
/// job for it syncs, and being offline until any later job syncs.
#[tokio::test]
async fn a_run_stops_reporting_a_failure_that_is_over() {
    let (f, service, mut heartbeat) = signed_in().await;
    let (id, other) = (project(&f), add_project(&f, json!({})));
    collect(&mut heartbeat, &service, vec![]).await;
    let run = |project: &str, result| {
        record(&f.db, &job(project, Priority::Timer, "timer"), &result);
    };
    let offline = "Cloud unavailable; local work stays queued";

    // The Mac was offline, and the first sync after it reconnected worked.
    run(&id, Err(offline.into()));
    run(WORKSPACE, Err(offline.into()));
    run(&other, Ok(Outcome::Synced));
    let reconnected = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(reconnected["lastRun"]["outcome"], "synced");
    assert_eq!(reconnected["lastRun"]["error"], Value::Null);

    // Another project's sync doesn't end a project's own failure.
    run(&id, Err("Folder unavailable".into()));
    run(&other, Ok(Outcome::Synced));
    run(&other, Err(offline.into()));
    let failed = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(failed["lastRun"]["error"], "Folder unavailable");

    run(&id, Err("Folder unavailable".into()));
    run(&id, Ok(Outcome::Synced));
    let synced = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(synced["lastRun"]["outcome"], "synced");
}

/// A sync the service timed out or turned away for too many requests may
/// fail for its project alone, so its failure lasts until that project
/// syncs, not until any project does.
#[tokio::test]
async fn a_timeout_or_rate_limit_lasts_until_its_project_syncs() {
    let (f, service, mut heartbeat) = signed_in().await;
    let (id, other) = (project(&f), add_project(&f, json!({})));
    collect(&mut heartbeat, &service, vec![]).await;
    let run = |project: &str, result| {
        record(&f.db, &job(project, Priority::Timer, "timer"), &result);
    };
    for error in ["429: Too many requests", "408: Request timed out"] {
        run(&id, Err(error.into()));
        run(&other, Ok(Outcome::Synced));
        let failed = next(&mut heartbeat, &service, json!({})).await;
        assert_eq!(failed["lastRun"]["error"], error);

        run(&id, Ok(Outcome::Synced));
        let synced = next(&mut heartbeat, &service, json!({})).await;
        assert_eq!(synced["lastRun"]["outcome"], "synced");
    }
}

/// The service keeps the last run it took until a heartbeat brings another,
/// so each run says whether a failure lasts, also one from an earlier run or
/// before a restart.
#[tokio::test]
async fn a_failure_lasts_across_heartbeats_and_restarts_until_it_is_over() {
    let (f, service, mut heartbeat) = signed_in().await;
    let (id, other) = (project(&f), add_project(&f, json!({})));
    collect(&mut heartbeat, &service, vec![]).await;
    let run = |project: &str, result| {
        record(&f.db, &job(project, Priority::Timer, "timer"), &result);
    };
    let outcome = |sent: &Value| {
        let run = &sent["lastRun"];
        (run["outcome"].clone(), run["error"].clone())
    };
    let failed = |error: &str| (json!("failed"), json!(error));
    let synced = (json!("synced"), Value::Null);
    run(&id, Err("Folder unavailable".into()));
    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(outcome(&sent), failed("Folder unavailable"));

    // Another project's sync doesn't end it.
    run(&other, Ok(Outcome::Synced));
    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(outcome(&sent), failed("Folder unavailable"));
    assert_eq!(sent["lastRun"]["projects"], 1);

    // Nor does a restart.
    let mut heartbeat = Heartbeat::new();
    service.takes_heartbeats();
    run(&other, Ok(Outcome::Synced));
    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(outcome(&sent), failed("Folder unavailable"));

    run(&id, Ok(Outcome::Synced));
    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(outcome(&sent), synced);

    // A service that was unavailable is back once any later job syncs.
    run(&other, Err("503: Service unavailable".into()));
    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(outcome(&sent), failed("503: Service unavailable"));
    run(&id, Ok(Outcome::Synced));
    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(outcome(&sent), synced);
}

#[tokio::test]
async fn a_job_that_answers_a_request_is_a_request_run() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    // A folder connected moments ago waits a minute for its first sync.
    let later = SyncQueue::now() + 60_000;
    SyncQueue::request_at(&f.db, &id, Priority::User, "new folder", later).unwrap();
    collect(
        &mut heartbeat,
        &service,
        vec![notice(REQUEST, &[&id], false)],
    )
    .await;
    // The request runs that job now, and the job keeps its own reason.
    let job = SyncQueue::next(&f.db, SyncQueue::now()).unwrap().unwrap();
    assert_eq!(job.reason(), "new folder");
    record(&f.db, &job, &Ok(Outcome::Synced));
    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(
        sent["completed"],
        json!([{"requestId": REQUEST, "outcome": "synced"}])
    );
    assert_eq!(sent["lastRun"]["trigger"], "request");
}

/// A folder newly connected on this Mac waits a few minutes before its first
/// sync, so that one chosen by mistake can be disconnected before anything
/// scans or uploads it. A request for its project stays open until then.
#[tokio::test]
async fn a_request_waits_for_a_new_folders_first_sync() {
    let (f, service, mut heartbeat) = signed_in().await;
    let folder = uuid::Uuid::new_v4().to_string();
    let id = add_project(&f, json!({"sources": [{"id": folder, "path": f.root}]}));
    let wait = format!("source-sync-after:{id}:{folder}");
    let at = SyncQueue::now() + crate::sources::NEW_FOLDER_DELAY_MS;
    db::set(&f.db, &wait, &json!(at)).unwrap();
    SyncQueue::request_at(&f.db, &id, Priority::User, "new folder", at).unwrap();
    collect(
        &mut heartbeat,
        &service,
        vec![notice(REQUEST, &[&id], false)],
    )
    .await;

    // The request syncs the rest of the project now, and the job runs again
    // for the folder once its wait ends.
    let job = SyncQueue::next(&f.db, SyncQueue::now()).unwrap().unwrap();
    record(&f.db, &job, &Ok(Outcome::Synced));
    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert!(sent.get("completed").is_none(), "{sent}");
    assert!(sent.get("lastRun").is_none(), "{sent}");

    db::set(&f.db, &wait, &json!(SyncQueue::now() - 1)).unwrap();
    record(&f.db, &job, &Ok(Outcome::Synced));
    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(
        sent["completed"],
        json!([{"requestId": REQUEST, "outcome": "synced"}])
    );
    assert_eq!(sent["lastRun"]["trigger"], "request");
}

/// Runs the next job as the worker does.
fn work(queue: &mut SyncQueue, runtime: &tokio::runtime::Runtime) -> Result<bool> {
    let interval = crate::sync_schedule::Interval::from_config(&json!({}));
    runtime.block_on(queue.run_next(&interval, crate::sync::run_job))
}

/// Connects a second folder to the fixture's project, as newly connected on
/// this Mac, whose first sync waits until `wait`. Returns the folder's ID.
fn add_new_folder(f: &Fixture, wait: i64) -> String {
    let id = project(f);
    let (folder, added) = (
        uuid::Uuid::new_v4().to_string(),
        f.root.with_file_name("added"),
    );
    std::fs::create_dir(&added).unwrap();
    let source = |id: &str, path: &std::path::Path| {
        json!({
            "id": id,
            "name": path.file_name().unwrap().to_str().unwrap(),
            "path": path,
            "folderIdentity": crate::indexer::folder_identity(path).unwrap(),
        })
    };
    let mut value = f.project.clone();
    value.as_object_mut().unwrap().remove("path");
    value["sources"] = json!([
        source(&uuid::Uuid::new_v4().to_string(), &f.root),
        source(&folder, &added),
    ]);
    db::upsert(&f.db, "projects", &id, &id, &value).unwrap();
    db::set(
        &f.db,
        &format!("source-sync-after:{id}:{folder}"),
        &json!(wait),
    )
    .unwrap();
    folder
}

/// A job that left a new folder out, as its first sync still waited, doesn't
/// finish a request, even when the wait ends while it runs, as when someone
/// chooses Start now. The job Start now queues does.
#[test]
fn a_request_waits_for_a_new_folder_whose_wait_ends_during_the_job() {
    let mut f = Fixture::new();
    let service = crate::headless_sync::tests::Service::start(vec![f.project.clone()]);
    sign_in(&mut f, &service.origin);
    let id = project(&f);
    let folder = add_new_folder(&f, SyncQueue::now() + crate::sources::NEW_FOLDER_DELAY_MS);
    let handed_out = answer(json!({"requests": [notice(REQUEST, &[&id], false)]}));
    answered(&f.db, &json!({}), &handed_out).unwrap();
    let (project_id, source_id) = (id.clone(), folder.clone());
    service.before("GET /v2/sync/pull", move || {
        crate::sources::start_source_sync(project_id.clone(), source_id.clone()).unwrap();
    });

    let mut queue = SyncQueue::new(SyncQueue::now());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    assert!(work(&mut queue, &runtime).unwrap());
    assert!(service
        .routes()
        .iter()
        .any(|route| route.starts_with("GET /v2/sync/pull")));
    assert_eq!(
        completions(&f.db, SyncQueue::now()).unwrap(),
        Vec::<Value>::new()
    );

    assert!(work(&mut queue, &runtime).unwrap());
    assert_eq!(
        completions(&f.db, SyncQueue::now()).unwrap(),
        [json!({"requestId": REQUEST, "outcome": "synced"})]
    );
}

/// A new folder's wait that ends after its project's job starts, but before
/// the job looks at the folder, doesn't leave the folder out, so the job
/// finishes a request for the project rather than leave it stopped.
#[test]
fn a_request_finishes_when_a_new_folders_wait_ends_as_its_job_starts() {
    let mut f = Fixture::new();
    let service = crate::headless_sync::tests::Service::start(vec![f.project.clone()]);
    sign_in(&mut f, &service.origin);
    let id = project(&f);
    let folder = add_new_folder(&f, SyncQueue::now() + crate::sources::NEW_FOLDER_DELAY_MS);
    let handed_out = answer(json!({"requests": [notice(REQUEST, &[&id], false)]}));
    answered(&f.db, &json!({}), &handed_out).unwrap();

    let interval = crate::sync_schedule::Interval::from_config(&json!({}));
    let mut queue = SyncQueue::new(SyncQueue::now());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let wait = format!("source-sync-after:{id}:{folder}");
    let ran = runtime.block_on(queue.run_next(&interval, async |db, job| {
        // The wait ends once the job has started.
        db::set(db, &wait, &json!(SyncQueue::now() - 1))?;
        crate::sync::run_job(db, job).await
    }));
    assert!(ran.unwrap());
    assert_eq!(
        completions(&f.db, SyncQueue::now()).unwrap(),
        [json!({"requestId": REQUEST, "outcome": "synced"})]
    );
}

/// A job's ending is recorded with its queued row. When it can't be, as
/// when another process holds the database longer than a write waits, the
/// job stays claimed and runs again after recovery. A request waiting on it
/// isn't reported stopped meanwhile, and the run has the job once it's
/// recorded.
#[test]
fn a_job_whose_ending_cant_be_recorded_runs_again() {
    let mut f = Fixture::new();
    let service = crate::headless_sync::tests::Service::start(vec![f.project.clone()]);
    sign_in(&mut f, &service.origin);
    let id = project(&f);
    let handed_out = answer(json!({"requests": [notice(REQUEST, &[&id], false)]}));
    answered(&f.db, &json!({}), &handed_out).unwrap();
    // The run can't be written, as while the database is busy.
    f.db.execute_batch(&format!(
        "CREATE TRIGGER busy BEFORE INSERT ON meta WHEN NEW.key='{RUN}'
         BEGIN SELECT RAISE(ABORT,'database is locked'); END"
    ))
    .unwrap();

    let mut queue = SyncQueue::new(SyncQueue::now());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _ = work(&mut queue, &runtime);
    assert!(service
        .routes()
        .iter()
        .any(|route| route.starts_with("GET /v2/sync/pull")));
    assert_eq!(
        completions(&f.db, SyncQueue::now()).unwrap(),
        Vec::<Value>::new()
    );
    assert_eq!(sending(&f.db).unwrap(), None);

    f.db.execute_batch("DROP TRIGGER busy").unwrap();
    SyncQueue::recover(&f.db, SyncQueue::now()).unwrap();
    assert!(work(&mut queue, &runtime).unwrap());
    assert_eq!(
        completions(&f.db, SyncQueue::now()).unwrap(),
        [json!({"requestId": REQUEST, "outcome": "synced"})]
    );
    let run = sending(&f.db).unwrap().unwrap();
    assert_eq!(
        (run["outcome"].clone(), run["projects"].clone()),
        (json!("synced"), json!(1))
    );
}

/// Runs `ticks` ticks of the worker: each recovers the queue, as `run_mode`
/// does, then runs jobs until none is ready or one fails to run. Each job
/// syncs, and `ran` lists their projects.
async fn tick(f: &Fixture, ticks: usize, ran: &std::cell::RefCell<Vec<String>>) {
    let interval = crate::sync_schedule::Interval::from_config(&json!({}));
    let mut queue = SyncQueue::new(SyncQueue::now());
    for _ in 0..ticks {
        SyncQueue::recover(&f.db, SyncQueue::now()).unwrap();
        while let Ok(true) = queue
            .run_next(&interval, async |_, job| {
                ran.borrow_mut().push(job.project.clone());
                Ok(Outcome::Synced)
            })
            .await
        {}
    }
}

/// A job that can't start, for a reason that doesn't pass by itself, waits
/// as a failed job does, so it doesn't fail again at each tick ahead of the
/// jobs after it.
#[tokio::test]
async fn a_job_that_cant_start_waits_and_lets_later_jobs_run() {
    let (f, _service, _) = signed_in().await;
    let (stuck, later) = (project(&f), add_project(&f, json!({})));
    SyncQueue::request(&f.db, &stuck, Priority::User, "sync now").unwrap();
    SyncQueue::request(&f.db, &later, Priority::Timer, "timer").unwrap();
    // The project's saved value can't be read.
    f.db.execute("INSERT OR REPLACE INTO projects VALUES(?,'{')", [&stuck])
        .unwrap();
    let ran = std::cell::RefCell::new(Vec::new());
    tick(&f, 3, &ran).await;
    assert_eq!(ran.into_inner(), [later]);
    let waiting = SyncQueue::next(&f.db, i64::MAX - 1).unwrap().unwrap();
    assert_eq!(waiting.project, stuck);
    assert!(SyncQueue::next(&f.db, SyncQueue::now()).unwrap().is_none());
}

/// A job whose ending can't be recorded, for a reason that doesn't pass by
/// itself, waits as a failed job does rather than run again at each tick.
/// Its request keeps waiting.
#[tokio::test]
async fn a_job_whose_ending_can_never_be_recorded_waits_to_run_again() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    collect(
        &mut heartbeat,
        &service,
        vec![notice(REQUEST, &[&id], false)],
    )
    .await;
    f.db.execute_batch(&format!(
        "CREATE TRIGGER broken BEFORE INSERT ON meta WHEN NEW.key='{RUN}'
         BEGIN SELECT RAISE(ABORT,'malformed'); END"
    ))
    .unwrap();
    let ran = std::cell::RefCell::new(Vec::new());
    tick(&f, 3, &ran).await;
    assert_eq!(ran.into_inner(), [id]);
    assert!(SyncQueue::next(&f.db, SyncQueue::now()).unwrap().is_none());
    assert_eq!(
        completions(&f.db, SyncQueue::now()).unwrap(),
        Vec::<Value>::new()
    );
}

/// A job someone cancelled while it ran stays cancelled when its ending
/// can't be recorded, for a reason that doesn't pass by itself: it doesn't
/// wait to run again as a failed job does.
#[tokio::test]
async fn a_cancelled_job_whose_ending_can_never_be_recorded_stays_cancelled() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    collect(
        &mut heartbeat,
        &service,
        vec![notice(REQUEST, &[&id], false)],
    )
    .await;
    f.db.execute_batch(&format!(
        "CREATE TRIGGER broken BEFORE INSERT ON meta WHEN NEW.key='{RUN}'
         BEGIN SELECT RAISE(ABORT,'malformed'); END"
    ))
    .unwrap();
    let interval = crate::sync_schedule::Interval::from_config(&json!({}));
    let mut queue = SyncQueue::new(SyncQueue::now());
    let ran = queue
        .run_next(&interval, async |db, job| {
            SyncQueue::cancel(db, &job.project)?;
            Ok(Outcome::Synced)
        })
        .await;
    assert!(ran.unwrap());
    assert!(!SyncQueue::queued(&f.db, &id).unwrap());
    assert!(!SyncQueue::running(&f.db, &id).unwrap());
}

/// A request's outcome goes as soon as a job finishes it, not with the next
/// heartbeat a minute later, but at most one heartbeat goes early every 10
/// seconds.
#[tokio::test]
async fn a_job_that_finishes_a_request_sends_a_heartbeat_early() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    let other = add_project(&f, json!({}));
    collect(
        &mut heartbeat,
        &service,
        vec![notice(REQUEST, &[&id, &other], false)],
    )
    .await;

    // A job that leaves the request waiting on another project sends nothing.
    finish(&f, &id, Ok(Outcome::Synced));
    heartbeat.beat().await;
    assert!(service.routes().is_empty());

    finish(&f, &other, Ok(Outcome::Synced));
    service.reply(
        200,
        answer(json!({"requests": [notice(LATER, &[&id], false)]})),
    );
    heartbeat.beat().await;
    let sent = service.heartbeats();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0]["completed"],
        json!([{"requestId": REQUEST, "outcome": "synced"}])
    );

    // The clock runs on meanwhile, so each check keeps clear of the spacing.
    finish(&f, &id, Ok(Outcome::Synced));
    wait(&mut heartbeat, 5);
    heartbeat.beat().await;
    assert!(service.routes().is_empty());
    wait(&mut heartbeat, 5);
    service.quiet();
    heartbeat.beat().await;
    let sent = service.heartbeats();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0]["completed"],
        json!([{"requestId": LATER, "outcome": "synced"}])
    );
}

/// An early heartbeat that fails leaves the outcome to the next regular one.
#[tokio::test]
async fn an_early_heartbeat_that_fails_waits_for_the_next_one() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    collect(
        &mut heartbeat,
        &service,
        vec![notice(REQUEST, &[&id], false)],
    )
    .await;
    finish(&f, &id, Ok(Outcome::Synced));
    service.reply(503, json!({"error": "Service unavailable"}));
    heartbeat.beat().await;
    assert_eq!(service.routes(), [HEARTBEAT]);

    // Long past the early spacing, and clear of the regular one, as the
    // clock runs on meanwhile.
    wait(&mut heartbeat, 50);
    heartbeat.beat().await;
    assert!(service.routes().is_empty());
    wait(&mut heartbeat, 10);
    service.quiet();
    heartbeat.beat().await;
    let sent = service.heartbeats();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0]["completed"],
        json!([{"requestId": REQUEST, "outcome": "synced"}])
    );
}

#[tokio::test]
async fn a_sync_that_left_its_project_with_errors_failed() {
    let (f, service, mut heartbeat) = signed_in().await;
    let id = project(&f);
    collect(
        &mut heartbeat,
        &service,
        vec![notice(REQUEST, &[&id], false)],
    )
    .await;
    // The job finished, but the project's pull failed, as a headless sync's
    // report counts it.
    f.db.execute(
        "INSERT INTO errors(source,error) VALUES(?1||':pull','Folder unavailable')",
        [&id],
    )
    .unwrap();
    finish(&f, &id, Ok(Outcome::Deferred));
    let sent = next(&mut heartbeat, &service, json!({})).await;
    assert_eq!(
        sent["completed"],
        json!([{"requestId": REQUEST, "outcome": "failed", "error": "Folder unavailable"}])
    );
    assert_eq!(sent["lastRun"]["outcome"], "failed");
    assert_eq!(sent["lastRun"]["error"], "Folder unavailable");
}

#[test]
fn the_worker_counts_an_upload_the_service_refused_as_a_failure() {
    let mut f = Fixture::new();
    std::fs::write(f.root.join("AGENTS.md"), "# Agents\n").unwrap();
    let service = crate::headless_sync::tests::Service::start(vec![f.project.clone()]);
    sign_in(&mut f, &service.origin);
    service.fail("/v2/sync/push", 403);
    let id = project(&f);
    let handed_out = answer(json!({"requests": [notice(REQUEST, &[&id], false)]}));
    answered(&f.db, &json!({}), &handed_out).unwrap();

    let interval = crate::sync_schedule::Interval::from_config(&json!({}));
    let mut queue = SyncQueue::new(SyncQueue::now());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    assert!(runtime
        .block_on(queue.run_next(&interval, crate::sync::run_job))
        .unwrap());
    assert!(service.routes().contains(&"POST /v2/sync/push".to_owned()));
    let refused = "403: Sharing isn't allowed in this project";
    assert_eq!(
        completions(&f.db, SyncQueue::now()).unwrap(),
        [json!({"requestId": REQUEST, "outcome": "failed", "error": refused})]
    );
    assert_eq!(sending(&f.db).unwrap().unwrap()["error"], refused);
}

/// Heartbeats keep their own schedule, so the service hears from this Mac
/// while a sync runs long or waits for the sync slot. Here another profile
/// holds the slot the whole time.
#[test]
fn heartbeats_go_out_while_another_profile_holds_the_sync_slot() {
    use fs2::FileExt;
    let mut f = Fixture::new();
    let service = crate::headless_sync::tests::Service::start(vec![f.project.clone()]);
    sign_in(&mut f, &service.origin);
    service.advertise_heartbeat();
    db::set(&f.db, "background", &json!(false)).unwrap();
    SyncQueue::request(&f.db, &project(&f), Priority::User, "sync now").unwrap();
    let slot = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(db::base_root().unwrap().join("sync-slot.lock"))
        .unwrap();
    slot.lock_exclusive().unwrap();
    // Turning background sync on stops the worker, even when an assertion
    // fails, after the slot is released.
    struct Stop<'a>(&'a rusqlite::Connection);
    impl Drop for Stop<'_> {
        fn drop(&mut self) {
            let _ = db::set(self.0, "background", &json!(true));
        }
    }
    let stop = Stop(&f.db);
    let worker = std::thread::spawn(|| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(crate::sync::run_mode(true));
    });

    let waited = Instant::now();
    while !service.routes().iter().any(|route| route == HEARTBEAT) {
        assert!(
            waited.elapsed() < Duration::from_secs(10),
            "{:?}",
            service.routes()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    // The project's sync still waits for the slot.
    assert!(!service
        .routes()
        .iter()
        .any(|route| route.contains("/v2/sync/p")));

    drop(stop);
    drop(slot);
    worker.join().unwrap();
}

/// Stopping the heartbeats, as the worker does when it stops, never cuts a
/// session refresh short. The beat that is out finishes the request it has
/// out, so the rotated token is saved, and makes no other.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_during_a_session_refresh_still_saves_the_rotated_token() {
    let (f, service, _) = signed_in().await;
    let owner = db::get(&f.db, "user").unwrap().as_str().unwrap().to_owned();
    // The session is about to expire, so the first request refreshes it.
    crate::auth::test_session(&json!({
        "user": {"id": owner},
        "access_token": "fixture",
        "refresh_token": "fixture",
        "expires_at": 0
    }))
    .unwrap();
    let (refreshing, refresh) = std::sync::mpsc::channel();
    let (stopping, stop) = std::sync::mpsc::channel();
    service.meanwhile(move || {
        refreshing.send(()).unwrap();
        // The service answers once the heartbeats have stopped.
        stop.recv().unwrap();
    });
    service.reply(
        200,
        json!({
            "access_token": "refreshed",
            "refresh_token": "rotated",
            "expires_in": 3600,
            "user": {"id": owner}
        }),
    );
    service.takes_heartbeats();
    service.quiet();
    let heartbeats = Heartbeats::start();
    tokio::task::spawn_blocking(move || {
        refresh.recv().unwrap();
        heartbeats.stop.send_replace(true);
        stopping.send(()).unwrap();
        drop(heartbeats);
    })
    .await
    .unwrap();
    assert_eq!(crate::auth::session().unwrap()["refresh_token"], "rotated");
    assert_eq!(
        service.routes(),
        ["POST /auth/token?grant_type=refresh_token", INSTANCE]
    );
}

/// The app's installer gives Orka 30 seconds to quit before it gives up on
/// an update (apps/mac/recovery/Installation.swift:198), so a stopping
/// worker leaves a heartbeat that is still out well before then.
#[test]
fn a_stopping_worker_waits_for_a_heartbeat_well_within_the_installers_wait() {
    let installer = Duration::from_secs(30);
    assert!(
        STOP_WAIT + Duration::from_secs(10) <= installer,
        "{STOP_WAIT:?}"
    );
}

/// A worker that stops for an update sends no presence on its way out, so a
/// slow service can't keep the installer waiting.
#[test]
fn a_worker_stopping_for_an_update_sends_no_presence() {
    let mut f = Fixture::new();
    let service = crate::headless_sync::tests::Service::start(vec![f.project.clone()]);
    sign_in(&mut f, &service.origin);
    SyncQueue::request(&f.db, &project(&f), Priority::User, "sync now").unwrap();
    let (updates, _host) = crate::headless_sync::tests::Updates::replace();
    // The update starts while the project syncs.
    service.before("GET /v2/sync/pull", || {
        updates.installing.store(true, Ordering::Relaxed);
    });
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(crate::sync::run_mode(false));
    let routes = service.routes();
    assert!(
        routes
            .iter()
            .any(|route| route.starts_with("GET /v2/sync/pull")),
        "{routes:?}"
    );
    assert!(
        !routes.iter().any(|route| route == "POST /v2/presence"),
        "{routes:?}"
    );
}

/// Once the heartbeats stop, a beat makes no new request: none at all when
/// they stopped before it, and no heartbeat when they stopped while it asked
/// the service whether it takes heartbeats.
#[tokio::test]
async fn a_stopped_heartbeat_makes_no_new_request() {
    let (_f, service, _) = signed_in().await;
    let (stop, stopped) = tokio::sync::watch::channel(true);
    let mut heartbeat = Heartbeat {
        stopped,
        ..Heartbeat::new()
    };
    heartbeat.beat().await;
    assert_eq!(service.routes(), Vec::<String>::new());

    stop.send_replace(false);
    service.meanwhile(move || {
        stop.send_replace(true);
    });
    service.takes_heartbeats();
    due(&mut heartbeat);
    heartbeat.beat().await;
    assert_eq!(service.routes(), [INSTANCE]);
}

/// A heartbeat refused for a device the account didn't register registers
/// nothing once the heartbeats stopped while it was out, and goes no further
/// once they stopped while it registered.
#[tokio::test]
async fn a_heartbeat_that_stops_as_it_registers_goes_no_further() {
    let (_f, service, mut heartbeat) = signed_in().await;
    collect(&mut heartbeat, &service, vec![]).await;
    let (stop, stopped) = tokio::sync::watch::channel(false);
    heartbeat.stopped = stopped;
    service.meanwhile(move || {
        stop.send_replace(true);
    });
    service.refuse();
    due(&mut heartbeat);
    heartbeat.beat().await;
    assert_eq!(service.routes(), [HEARTBEAT]);

    let (stop, stopped) = tokio::sync::watch::channel(false);
    heartbeat.stopped = stopped;
    // The heartbeat is refused, then the stop comes as the device registers.
    service.meanwhile(|| {});
    service.meanwhile(move || {
        stop.send_replace(true);
    });
    service.refuse();
    service.register();
    due(&mut heartbeat);
    heartbeat.beat().await;
    assert_eq!(service.routes(), [HEARTBEAT, CAPABILITIES, REGISTER]);
}

#[test]
fn a_sync_outside_the_daemon_sends_no_heartbeat() {
    let mut f = Fixture::new();
    std::fs::write(f.root.join("AGENTS.md"), "# Agents\n").unwrap();
    let service = crate::headless_sync::tests::Service::start(vec![f.project.clone()]);
    sign_in(&mut f, &service.origin);
    service.advertise_heartbeat();
    // A bare `--orka-sync` syncs once and exits, so it never collects a
    // request it couldn't report.
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(crate::sync::once()).unwrap();
    let routes = service.routes();
    assert!(
        routes.contains(&"POST /v2/sync/push".to_owned()),
        "{routes:?}"
    );
    assert!(!routes.iter().any(|route| route == HEARTBEAT), "{routes:?}");
}
