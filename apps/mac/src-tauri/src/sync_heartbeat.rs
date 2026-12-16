//! The sync heartbeat. While Orka runs, it tells a service that advertises
//! `syncHeartbeat: 1`, about once a minute and whatever the syncs are doing,
//! which projects this Mac syncs and how far each has pulled. The answer names the projects that changed since
//! and those the account joined, and hands out the sync requests made for
//! this Mac. Each queues the jobs that bring this Mac up to date, and the next
//! heartbeats report how each request ended and the jobs that ran since. One
//! goes early, at most every 10 seconds, when a job finishes a request. The
//! bodies are `syncHeartbeatRequest` and `syncHeartbeatResponse` in orka-api's
//! `packages/protocol/src/sync.ts`.

use crate::{
    db::{self, Result},
    intake_receipts,
    sync::{api_at, shorten, SyncError},
    sync_queue::{Job, Outcome, Priority, SyncQueue, WORKSPACE},
};
use rusqlite::{Connection, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    time::{Duration, Instant},
};

const PATH: &str = "/v2/sync/heartbeat";
/// How the service refuses a heartbeat from a device the account didn't
/// register: `errors.unregisteredDevice` in orka-api's
/// `packages/protocol/fixtures/sync.json`.
const UNREGISTERED: &str = "403: Register this device first";
/// The spacing before the service names one, and after a heartbeat fails.
const SPACING: Duration = Duration::from_secs(60);
/// The least spacing from one early heartbeat to the next.
const EARLY: Duration = Duration::from_secs(10);
/// How long to believe a service without heartbeats or intake before checking again.
const RECHECK: Duration = Duration::from_secs(10 * 60);
/// How long a stopping worker waits for a heartbeat that is out: past the 15
/// seconds a session refresh may take, and well within the 30 seconds the
/// app's installer gives Orka to quit before it gives up on an update.
const STOP_WAIT: Duration = Duration::from_secs(20);
/// How long a heartbeat waits for another process's writes. Each connection
/// it opens waits only for what is left, not counting the time the
/// heartbeat waits for the service, so one that finds the database held
/// waits about this long in all. A heartbeat goes without what it couldn't
/// record, and records it with a later one.
const PATIENCE: Duration = Duration::from_secs(1);
/// The most projects a heartbeat lists, and the most outcomes it reports.
const MAX_PROJECTS: usize = 1000;
const MAX_COMPLETED: usize = 100;
/// The sync requests collected and not yet reported, by ID.
const REQUESTS: &str = "remoteSyncRequests";
/// The jobs finished since the last heartbeat the service took, as one run.
const RUN: &str = "syncHeartbeatRun";
/// The run a heartbeat sent, until the service takes it.
const SENT: &str = "syncHeartbeatSentRun";
/// The failures that aren't over, whichever run they happened in.
const FAILURES: &str = "syncHeartbeatFailures";
/// The reason a sync request queues its projects with.
const REQUESTED: &str = "remote";
/// How long the service waits for a request's outcome before it times it out.
const LIFETIME: i64 = 60 * 60 * 1000;
/// The protocol's limit on an outcome's error, in UTF-16 code units.
const ERROR_LIMIT: usize = 500;
const STOPPED: &str = "Sync was stopped on this Mac.";
const FULL: &str = "The Thencee app syncs what its settings choose; it doesn't run full syncs.";

/// The heartbeats of one background worker, on a thread of their own, so a
/// long sync, or another profile holding the sync slot, doesn't hold them
/// up. Dropping it stops them between beats: one that is out makes no new
/// request and finishes the one it has out, so a session refresh that
/// request started saves the rotated token. The worker waits for that up to
/// `STOP_WAIT`, then leaves the beat to finish on its own.
pub(crate) struct Heartbeats {
    stop: tokio::sync::watch::Sender<bool>,
    /// Disconnects as the thread ends.
    ended: std::sync::mpsc::Receiver<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Heartbeats {
    pub(crate) fn start() -> Self {
        let (stop, mut stopped) = tokio::sync::watch::channel(false);
        let (ending, ended) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("sync heartbeat".into())
            .spawn(move || {
                let _ending = ending;
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                runtime.block_on(async {
                    let mut heartbeat = Heartbeat {
                        stopped: stopped.clone(),
                        ..Heartbeat::new()
                    };
                    while !heartbeat.stopping() {
                        heartbeat.beat().await;
                        let wake = stopped.changed();
                        let _ = tokio::time::timeout(Duration::from_secs(1), wake).await;
                    }
                });
            })
            .ok();
        Self {
            stop,
            ended,
            thread,
        }
    }
}

impl Drop for Heartbeats {
    fn drop(&mut self) {
        self.stop.send_replace(true);
        if let Some(thread) = self.thread.take() {
            let waited = self.ended.recv_timeout(STOP_WAIT);
            if waited == Err(std::sync::mpsc::RecvTimeoutError::Disconnected) {
                let _ = thread.join();
            }
        }
    }
}

/// Whether the worker syncs the selected account: `None` until its sign-in
/// names it in its database, `Some(false)` during onboarding.
fn syncs(scope: &db::CacheScope) -> Option<bool> {
    let db = scope.open().ok()?;
    db::get(&db, "user")
        .ok()?
        .as_str()
        .filter(|id| !id.is_empty())?;
    Some(!crate::onboarding::snapshot(&db).is_ok_and(|state| state["active"] == true))
}

/// The heartbeat of one background worker.
struct Heartbeat {
    /// The account and service last selected, or nothing while signed out.
    account: Option<(String, String)>,
    due: Instant,
    /// The earliest the next early heartbeat may go. One goes when a job
    /// finished a sync request, so its outcome doesn't wait for `due`.
    early: Instant,
    /// Whether this Mac held sync requests after its last heartbeat. Only
    /// then does it look for one a job finished.
    holding: bool,
    service: Option<HeartbeatService>,
    /// The account and service whose device a refused heartbeat registered
    /// since the service last took one.
    registered: Option<(String, String)>,
    /// Each account's joined projects that refreshed the project list.
    joined: HashSet<(String, String)>,
    /// The answers this Mac couldn't record yet, for any account, in the
    /// order they came.
    unsaved: Vec<Unsaved>,
    /// How heartbeats fail, while they do.
    failing: Option<String>,
    /// Whether the worker stopped the heartbeats.
    stopped: tokio::sync::watch::Receiver<bool>,
}

struct HeartbeatService {
    origin: String,
    accepts: bool,
    intake: bool,
    recheck: Instant,
}

/// An answer to a heartbeat, kept until this Mac records it and refreshes
/// the project list for the projects it names as joined.
struct Unsaved {
    owner: String,
    origin: String,
    at: Instant,
    /// What the heartbeat reported, which the answer says the service took.
    sent: Value,
    answer: Value,
    /// Whether this Mac recorded the answer, and only the refresh is left.
    recorded: bool,
}

impl Heartbeat {
    fn new() -> Self {
        Self {
            account: None,
            due: Instant::now(),
            early: Instant::now(),
            holding: false,
            service: None,
            registered: None,
            joined: HashSet::new(),
            unsaved: Vec::new(),
            failing: None,
            stopped: tokio::sync::watch::channel(false).1,
        }
    }

    fn stopping(&self) -> bool {
        *self.stopped.borrow()
    }

    /// The line to note on this Mac when heartbeats start to fail, fail
    /// another way, or go again, which is when the service takes one, as
    /// other background work notes failures on stderr. It says only how one
    /// failed, never what the service said or anything else an error carries.
    fn note(&mut self, error: Option<&str>) -> Option<String> {
        let failing = error.map(|error| match SyncError(error).status() {
            Some(status) => format!("the service answered {status}"),
            None if crate::sync::offline_error(error) => "this Mac is offline".to_owned(),
            None => "on this Mac".to_owned(),
        });
        if failing == self.failing {
            return None;
        }
        self.failing = failing;
        Some(match &self.failing {
            Some(how) => format!("Thencee sync heartbeat failed: {how}"),
            None => "Thencee sync heartbeat: sent again".to_owned(),
        })
    }

    /// Sends a heartbeat when one is due, or early, at most every 10 seconds,
    /// when a job finished a sync request. A heartbeat that fails waits for
    /// the next regular one. None goes while no account is signed in, or
    /// during onboarding. Signed out, it looks only at which account is
    /// selected, which needs no database. A sign-in, or a switch to another
    /// account, makes one due at once, and it goes as soon as the sign-in
    /// has named the account in its database. During onboarding it looks
    /// again a minute later.
    async fn beat(&mut self) {
        let Ok(scope) = db::CacheScope::current() else {
            return;
        };
        let account = scope
            .account()
            .map(|owner| (owner.to_owned(), scope.origin().to_owned()));
        if account != self.account {
            self.account = account;
            self.due = Instant::now();
            self.early = self.due;
        }
        if self.account.is_none() {
            return;
        }
        let early = Instant::now() < self.due;
        if early && (Instant::now() < self.early || !self.outcome_ready(&scope)) {
            return;
        }
        match syncs(&scope) {
            Some(true) => {}
            Some(false) => {
                self.due = Instant::now() + SPACING;
                self.early = self.due;
                return;
            }
            None => return,
        }
        let sent = self.send().await;
        let noted = match &sent {
            Ok(Some(_)) => self.note(None),
            Ok(None) => None,
            Err(error) => self.note(Some(error)),
        };
        if let Some(line) = noted {
            eprintln!("{line}");
        }
        match sent {
            Ok(Some(spacing)) => {
                self.due = Instant::now() + spacing;
                if early {
                    self.early = Instant::now() + EARLY;
                }
            }
            _ if early => self.early = self.due,
            _ => self.due = Instant::now() + SPACING,
        }
    }

    /// Whether a job finished a sync request this Mac holds.
    fn outcome_ready(&self, scope: &db::CacheScope) -> bool {
        self.holding
            && scope
                .open()
                .and_then(|db| load(&db))
                .is_ok_and(|requests| requests.values().any(|request| request.waiting.is_empty()))
    }

    /// Sends one heartbeat for the selected account and returns the spacing
    /// the service asked for, or nothing when it took no heartbeat. One the
    /// service refuses because the account hasn't registered this Mac's
    /// device, as before a new profile's first sync, registers it and goes
    /// again. Once the heartbeats stop, it makes no new request.
    async fn send(&mut self) -> Result<Option<Duration>> {
        if self.stopping() {
            return Ok(None);
        }
        let scope = db::CacheScope::current()?;
        let (Some(owner), origin) = (scope.account(), scope.origin()) else {
            return Ok(None);
        };
        // The patience runs only while the heartbeat is on this Mac, not
        // while it waits for the service.
        let until = Instant::now() + PATIENCE;
        self.save(&scope, owner, origin, until);
        let left = until.saturating_duration_since(Instant::now());
        if origin.is_empty() {
            return Ok(None);
        }
        let Some(intake) = self.accepts(owner, origin).await? else {
            return Ok(None);
        };
        let until = Instant::now() + left;
        let (device, body) = {
            let db = patient(&scope, until)?;
            let device = db::device(&db)?;
            let mut body = json!({
                "deviceId": device,
                "appVersion": env!("CARGO_PKG_VERSION"),
                "projects": listed(&db)?,
            });
            // The outcomes and the run need a write. While another process
            // holds the database, this heartbeat goes without them, and a
            // later one takes them.
            if let Ok((completed, run)) = bookkeeping(&db, SyncQueue::now()) {
                if !completed.is_empty() {
                    body["completed"] = json!(completed);
                }
                if let Some(run) = run {
                    body["lastRun"] = run;
                }
            }
            if intake {
                let acks = intake_receipts::pending(&db).unwrap_or_default();
                if !acks.is_empty() {
                    body["receiptAcks"] = json!(acks);
                }
            }
            (device, body)
        };
        if self.stopping() {
            return Ok(None);
        }
        let left = until.saturating_duration_since(Instant::now());
        let path = intake_receipts::path(PATH, intake);
        let mut answer = api_at(owner, origin, "POST", &path, Some(&body)).await;
        if answer.as_ref().is_err_and(|error| error == UNREGISTERED)
            && self.register(owner, origin, &device).await
            && !self.stopping()
        {
            answer = api_at(owner, origin, "POST", &path, Some(&body)).await;
        }
        let answer = answer.inspect_err(|error| {
            match SyncError(error).status() {
                // Older servers can reject the receipt acknowledgement body
                // even while they still accept ordinary heartbeats.
                Some(404) => self.service = None,
                Some(400) if intake => self.service = None,
                _ => {}
            }
        })?;
        self.registered = None;
        let intake_accepted = intake && answer["receipts"].is_array();
        if intake && !intake_accepted {
            self.service = None;
        }
        let sent = ["completed", "lastRun", "receiptAcks"]
            .into_iter()
            .filter_map(|key| Some((key.to_owned(), body.get(key)?.clone())))
            .collect();
        let mut sent = Value::Object(sent);
        sent["intakeService"] = json!({"origin": origin, "enabled": intake_accepted});
        self.unsaved.push(Unsaved {
            owner: owner.to_owned(),
            origin: origin.to_owned(),
            at: Instant::now(),
            sent,
            answer: answer.clone(),
            recorded: false,
        });
        // The answer is about the account that sent the heartbeat.
        if db::CacheScope::current()?.matches_account(owner, origin) {
            self.save(&scope, owner, origin, Instant::now() + left);
        }
        Ok(Some(spacing(&answer)))
    }

    /// Records the answers for `owner` at `origin` this Mac hasn't recorded
    /// yet, in the order they came, and keeps those it can't record, as while
    /// another process holds the database, for the next heartbeat. An answer
    /// is about the account that sent its heartbeat, so one for another
    /// account waits until that account is selected again. One older than
    /// the service waits for a request's outcome is dropped. Its writes wait
    /// for another process's only until `until`.
    fn save(&mut self, scope: &db::CacheScope, owner: &str, origin: &str, until: Instant) {
        let lifetime = Duration::from_millis(LIFETIME as u64);
        self.unsaved.retain(|kept| kept.at.elapsed() < lifetime);
        let Ok(db) = patient(scope, until) else {
            return;
        };
        let mut at = 0;
        while let Some(kept) = self.unsaved.get_mut(at) {
            if kept.owner != owner || kept.origin != origin {
                at += 1;
                continue;
            }
            // First, as the service hands out each request once.
            if !kept.recorded && answered(&db, &kept.sent, &kept.answer).is_err() {
                break;
            }
            kept.recorded = true;
            let joined = kept.answer["joined"].clone();
            if self.refresh(&db, owner, &joined).is_err() {
                break;
            }
            self.unsaved.remove(at);
        }
        if let Ok(requests) = load(&db) {
            self.holding = !requests.is_empty();
        }
    }

    /// Registers this Mac's device as the worker does before each sync, and
    /// returns whether it did. It registers only for the account that is
    /// still selected, and once until the service takes a heartbeat: a
    /// service that keeps refusing gets a heartbeat a minute, as after any
    /// failure. Stopped heartbeats register nothing.
    async fn register(&mut self, owner: &str, origin: &str, device: &str) -> bool {
        let account = Some((owner.to_owned(), origin.to_owned()));
        if self.registered == account
            || self.stopping()
            || !db::CacheScope::current().is_ok_and(|scope| scope.matches_account(owner, origin))
        {
            return false;
        }
        self.registered = account;
        crate::sync::register_device(owner, origin, device)
            .await
            .is_ok()
    }

    /// Refreshes the project list for projects the account joined that this
    /// Mac doesn't know. Each project refreshes it once a workspace sync that
    /// starts after the join is queued, so one the list doesn't bring can't
    /// refresh it every minute. A workspace sync that runs may have listed
    /// the projects before the join, so another follows it.
    fn refresh(&mut self, db: &Connection, owner: &str, joined: &Value) -> Result<()> {
        let mut unknown = Vec::new();
        for project in ids(joined) {
            let key = (owner.to_owned(), project.to_owned());
            if !known(db, project)? && !self.joined.contains(&key) {
                unknown.push(key);
            }
        }
        if !unknown.is_empty() {
            if SyncQueue::running(db, WORKSPACE)? || !SyncQueue::queued(db, WORKSPACE)? {
                SyncQueue::request(db, WORKSPACE, Priority::Local, "joined")?;
            }
            self.joined.extend(unknown);
        }
        Ok(())
    }

    /// Whether `origin` takes heartbeats and offers intake receipt delivery.
    async fn accepts(&mut self, owner: &str, origin: &str) -> Result<Option<bool>> {
        if let Some(service) = &self.service {
            if service.origin == origin && (service.intake || Instant::now() < service.recheck) {
                return Ok(service.accepts.then_some(service.intake));
            }
        }
        let instance = api_at(owner, origin, "GET", "/v2/instance", None).await?;
        let accepts = instance["syncHeartbeat"] == 1;
        let intake = accepts && instance["intake"] == 1;
        self.service = Some(HeartbeatService {
            origin: origin.to_owned(),
            accepts,
            intake,
            recheck: Instant::now() + RECHECK,
        });
        Ok(accepts.then_some(intake))
    }
}

/// How a job started: whether a folder of its project newly connected on
/// this Mac still waited for its first sync, so the job may leave it out.
#[derive(Default)]
pub(crate) struct Start {
    folder_waits: bool,
}

impl Start {
    pub(crate) fn of(db: &Connection, job: &Job) -> Result<Self> {
        Ok(Self {
            folder_waits: first_sync_waits(db, &job.project)?,
        })
    }
}

/// Records how `job` ended for each sync request waiting on its project,
/// adds a job that ran to the run the next heartbeat reports, and records
/// the failures that last. The queue calls it in the transaction that
/// settles the job, while the job still holds its claim, so a job whose
/// ending isn't recorded leaves the requests on its project waiting, and
/// runs again: while another process holds the database, it stays claimed
/// and the next tick's recovery queues it again, and otherwise it waits as
/// a failed job does. A request collected while the job ran, as its claim
/// tells, waits for the project's next job, which collecting it queued,
/// since this one may be past what the request asks it to sync.
pub(crate) fn finished(
    db: &Connection,
    job: &Job,
    start: &Start,
    result: &Result<Outcome>,
) -> Result<()> {
    let Some(verdict) = Verdict::of(db, job, start, result)? else {
        return Ok(());
    };
    // A project the account just joined is missing when the workspace sync
    // that would add it failed, and that failure says why.
    let unlisted = match verdict {
        Verdict::Missing => Failure::lasting(db)?
            .into_iter()
            .find(|failure| failure.project == WORKSPACE)
            .map(|failure| Verdict::Failed(failure.error)),
        _ => None,
    };
    let claim = SyncQueue::claim_of(db, &job.project)?;
    let mut requests = load(db)?;
    let mut waited = false;
    for request in requests.values_mut() {
        if claim.is_some() && request.running.get(&job.project) == claim.as_ref() {
            continue;
        }
        if let Some(at) = request.waiting.iter().position(|id| *id == job.project) {
            request.waiting.remove(at);
            request.running.remove(&job.project);
            match &unlisted {
                Some(failed) if request.joining.contains(&job.project) => request.count(failed),
                _ => request.count(&verdict),
            }
            waited = true;
        }
    }
    if waited {
        store(db, &requests)?;
    }
    if let Verdict::Synced | Verdict::Failed(_) = verdict {
        let mut run = stored::<Run>(db, RUN)?.unwrap_or_default();
        run.merge(Run::job(job, waited));
        db::set(db, RUN, &json!(run))?;
        Failure::record(db, &job.project, &verdict)?;
    }
    Ok(())
}

/// What a finished job tells the sync requests waiting on its project.
enum Verdict {
    Synced,
    Failed(String),
    /// Someone stopped the project's sync on this Mac.
    Stopped,
    /// This Mac doesn't sync the project.
    Missing,
}

impl Verdict {
    /// The verdict of a job's result, or nothing when the job runs again. A
    /// job that left its project with a failure, as a headless sync's report
    /// counts one, failed with the first. One that left out a folder still
    /// waiting for its first sync runs again when the wait ends: the job
    /// leaves a folder out only while it waits, and then queues the project
    /// again for when the wait ends. A folder that waited as the job started
    /// and whose wait ended before the job came to it was synced.
    fn of(
        db: &Connection,
        job: &Job,
        start: &Start,
        result: &Result<Outcome>,
    ) -> Result<Option<Self>> {
        Ok(Some(match result {
            Ok(Outcome::Synced | Outcome::Deferred) if job.project != WORKSPACE => {
                match crate::sync::project_failures(db, &job.project)?
                    .into_iter()
                    .next()
                {
                    Some(error) => Self::Failed(error),
                    None if start.folder_waits && SyncQueue::queued_again(db, &job.project)? => {
                        return Ok(None)
                    }
                    None => Self::Synced,
                }
            }
            Ok(Outcome::Synced | Outcome::Deferred) => Self::Synced,
            Err(error) => Self::Failed(error.clone()),
            Ok(Outcome::Cancelled) => Self::Stopped,
            Ok(Outcome::Skipped | Outcome::Captured) => Self::Missing,
            Ok(Outcome::Yielded) => return Ok(None),
        }))
    }
}

/// Whether a folder of `project` newly connected on this Mac still waits for
/// its first sync. The wait lets someone disconnect a folder chosen by
/// mistake before anything scans or uploads it, so the project hasn't synced
/// until then.
fn first_sync_waits(db: &Connection, project: &str) -> Result<bool> {
    Ok(
        match db::rows(db, "SELECT value FROM projects WHERE id=?", &[&project])?.first() {
            Some(project) => crate::sources::without_waiting(db, project)?.1.is_some(),
            None => false,
        },
    )
}

/// What asked for a run, from the least to the most specific.
#[derive(Clone, Copy, Default, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
enum Trigger {
    /// The schedule, or a change here or on the service.
    #[default]
    Timer,
    /// Someone in the app.
    Manual,
    /// A sync request.
    Request,
}

/// The jobs that ran since the last heartbeat the service took.
#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Run {
    finished_at: String,
    trigger: Trigger,
    /// The projects whose jobs ran.
    projects: Vec<String>,
}

impl Run {
    /// The run of one finished job. One that `answered` a sync request ran
    /// for it, even when it kept the reason of a job that already waited,
    /// since the queue keeps the first reason at a priority.
    fn job(job: &Job, answered: bool) -> Self {
        Self {
            finished_at: db::now(),
            trigger: if answered || job.reason() == REQUESTED {
                Trigger::Request
            } else if job.asked() {
                Trigger::Manual
            } else {
                Trigger::Timer
            },
            projects: (job.project != WORKSPACE)
                .then(|| job.project.clone())
                .into_iter()
                .collect(),
        }
    }

    /// Adds the jobs of a `later` run.
    fn merge(&mut self, later: Run) {
        self.finished_at = later.finished_at;
        self.trigger = self.trigger.max(later.trigger);
        for project in later.projects {
            if self.projects.len() < MAX_PROJECTS && !self.projects.contains(&project) {
                self.projects.push(project);
            }
        }
    }

    /// The run as the protocol's `syncRun`. The service keeps it until it
    /// takes another, so it fails while any failure lasts, with the first,
    /// even one from an earlier run.
    fn report(&self, failures: &[Failure]) -> Value {
        let error = failures.first().map(|failure| &failure.error);
        json!({
            "finishedAt": self.finished_at,
            "outcome": if error.is_some() { "failed" } else { "synced" },
            "trigger": self.trigger,
            "projects": self.projects.len(),
            "error": error,
        })
    }
}

/// A job's failure. It lasts until a later job for its project syncs, and,
/// when the service was unavailable or this Mac offline, until any later job
/// syncs. A 408 or 429 answer may be the project's alone, so it lasts until
/// the project syncs.
#[derive(Deserialize, Serialize)]
struct Failure {
    project: String,
    error: String,
}

impl Failure {
    /// The failures that last, in the order they happened, for the projects
    /// this Mac still syncs and the workspace.
    fn lasting(db: &Connection) -> Result<Vec<Self>> {
        let mut lasting = Vec::new();
        for failure in stored::<Vec<Self>>(db, FAILURES)?.unwrap_or_default() {
            if failure.project == WORKSPACE || crate::projects::is_active(db, &failure.project)? {
                lasting.push(failure);
            }
        }
        Ok(lasting)
    }

    /// Records how a job for `project` that ran ended: one that failed keeps
    /// its project's place with its latest error, and one that synced ends
    /// the failures it shows are over.
    fn record(db: &Connection, project: &str, verdict: &Verdict) -> Result<()> {
        let mut failures = Self::lasting(db)?;
        match verdict {
            Verdict::Failed(error) => {
                let error = shorten(error, ERROR_LIMIT);
                match failures.iter_mut().find(|f| f.project == project) {
                    Some(kept) => kept.error = error,
                    None => failures.push(Self {
                        project: project.to_owned(),
                        error,
                    }),
                }
            }
            _ => failures
                .retain(|failure| failure.project != project && !unavailable(&failure.error)),
        }
        failures.truncate(MAX_PROJECTS);
        if failures.is_empty() {
            forget(db, FAILURES)
        } else {
            db::set(db, FAILURES, &json!(failures))
        }
    }
}

/// Whether `error` says this Mac was offline or the service unavailable,
/// which every project's job meets alike.
fn unavailable(error: &str) -> bool {
    crate::sync::offline_error(error) || matches!(SyncError(error).status(), Some(500..=599))
}

/// A sync request this Mac collected and hasn't reported yet.
#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    received_at: i64,
    full: bool,
    /// How many projects it names.
    total: usize,
    /// The projects whose jobs haven't finished.
    waiting: Vec<String>,
    /// The claims of the jobs that ran for its projects when this Mac
    /// collected it, by project.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    running: BTreeMap<String, String>,
    /// The projects the account joined that this Mac didn't know yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    joining: Vec<String>,
    synced: usize,
    /// The projects this Mac doesn't sync.
    missing: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl Request {
    fn count(&mut self, verdict: &Verdict) {
        match verdict {
            Verdict::Synced => self.synced += 1,
            Verdict::Missing => self.missing += 1,
            Verdict::Failed(error) => {
                self.error.get_or_insert_with(|| error.clone());
            }
            Verdict::Stopped => {
                self.error.get_or_insert_with(|| STOPPED.to_owned());
            }
        }
    }

    /// The outcome the service takes once every project's job finished.
    fn outcome(&self, id: &str) -> Value {
        let failed = self.error.is_some() || (self.synced == 0 && self.missing > 0);
        let missing = match (self.missing, self.total) {
            (0, _) => None,
            (1, 1) => Some("This Mac doesn't sync the requested project.".to_owned()),
            (missing, total) if missing == total => Some(format!(
                "This Mac doesn't sync any of the {total} requested projects."
            )),
            (missing, total) => Some(format!(
                "This Mac doesn't sync {missing} of the {total} requested projects."
            )),
        };
        let notes = [
            self.error.clone(),
            missing,
            self.full.then(|| FULL.to_owned()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        let mut outcome = json!({
            "requestId": id,
            "outcome": if failed { "failed" } else { "synced" },
        });
        if !notes.is_empty() {
            outcome["error"] = json!(shorten(&sentences(notes), ERROR_LIMIT));
        }
        outcome
    }
}

/// The outcomes and the run a heartbeat reports, in one write.
fn bookkeeping(db: &Connection, now: i64) -> Result<(Vec<Value>, Option<Value>)> {
    let tx = immediate(db)?;
    let completed = completions(&tx, now)?;
    let run = sending(&tx)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok((completed, run))
}

/// Drops the requests the service has timed out, finishes those whose sync
/// was stopped before their jobs ran, and returns the outcomes to report.
fn completions(db: &Connection, now: i64) -> Result<Vec<Value>> {
    let mut requests = load(db)?;
    requests.retain(|_, request| request.received_at > now - LIFETIME);
    for request in requests.values_mut() {
        for project in std::mem::take(&mut request.waiting) {
            if SyncQueue::queued(db, &project)? {
                request.waiting.push(project);
            } else {
                request.count(&Verdict::Stopped);
            }
        }
    }
    store(db, &requests)?;
    let mut done = requests
        .iter()
        .filter(|(_, request)| request.waiting.is_empty())
        .collect::<Vec<_>>();
    done.sort_by_key(|(id, request)| (request.received_at, *id));
    Ok(done
        .into_iter()
        .take(MAX_COMPLETED)
        .map(|(id, request)| request.outcome(id))
        .collect())
}

/// Forgets the outcomes and the run the service took with `sent`, queues the
/// projects of each request the answer hands out, and syncs the projects that
/// changed. A requested project the account joined and this Mac doesn't know
/// yet syncs after the workspace sync that adds it.
fn answered(db: &Connection, sent: &Value, answer: &Value) -> Result<()> {
    let tx = immediate(db)?;
    if let Some(origin) = sent["intakeService"]["origin"].as_str() {
        let enabled = sent["intakeService"]["enabled"] == true;
        intake_receipts::remember_service(&tx, origin, enabled)?;
        if enabled {
            for project in intake_receipts::answered(&tx, sent, answer)? {
                if crate::projects::is_active(&tx, &project)? {
                    hint(&tx, &project, "remote-intake")?;
                }
            }
        }
    }
    let mut requests = load(&tx)?;
    for outcome in sent["completed"].as_array().into_iter().flatten() {
        requests.remove(outcome["requestId"].as_str().unwrap_or_default());
    }
    // The run the service took, unless later jobs joined it since.
    if let Some(run) = sent.get("lastRun") {
        if stored::<Run>(&tx, SENT)?.is_some_and(|kept| run["finishedAt"] == kept.finished_at) {
            forget(&tx, SENT)?;
        }
    }
    for project in ids(&answer["changed"]) {
        if crate::projects::is_active(&tx, project)? {
            hint(&tx, project, "remote-change")?;
        }
    }
    let joined = ids(&answer["joined"]).collect::<BTreeSet<_>>();
    for notice in answer["requests"].as_array().into_iter().flatten() {
        let Some(id) = notice["id"]
            .as_str()
            .filter(|id| !requests.contains_key(*id))
        else {
            continue;
        };
        let projects = ids(&notice["projectIds"]).collect::<BTreeSet<_>>();
        let mut request = Request {
            received_at: SyncQueue::now(),
            full: notice["full"] == true,
            total: projects.len(),
            ..Request::default()
        };
        for project in projects {
            let joining = joined.contains(project) && !known(&tx, project)?;
            if joining {
                // At the same priority, the workspace sync goes first.
                SyncQueue::request(&tx, WORKSPACE, Priority::User, REQUESTED)?;
                request.joining.push(project.to_owned());
            }
            if joining || crate::projects::is_active(&tx, project)? {
                SyncQueue::request(&tx, project, Priority::User, REQUESTED)?;
                request.waiting.push(project.to_owned());
                if let Some(claim) = SyncQueue::claim_of(&tx, project)? {
                    request.running.insert(project.to_owned(), claim);
                }
            } else {
                request.missing += 1;
            }
        }
        requests.insert(id.to_owned(), request);
    }
    store(&tx, &requests)?;
    tx.commit().map_err(|e| e.to_string())
}

/// Takes the run for a heartbeat to send, as the protocol's `syncRun`: the
/// jobs finished since the last heartbeat the service took. Jobs that finish
/// while it's out start the next run.
fn sending(db: &Connection) -> Result<Option<Value>> {
    let mut run = stored::<Run>(db, SENT)?;
    if let Some(later) = stored::<Run>(db, RUN)? {
        match &mut run {
            Some(run) => run.merge(later),
            None => run = Some(later),
        }
        forget(db, RUN)?;
        db::set(db, SENT, &json!(run))?;
    }
    match run {
        Some(run) => Ok(Some(run.report(&Failure::lasting(db)?))),
        None => Ok(None),
    }
}

/// The value stored at `key`, or nothing.
fn stored<T: serde::de::DeserializeOwned>(db: &Connection, key: &str) -> Result<Option<T>> {
    Ok(serde_json::from_value(db::get(db, key)?).ok())
}

fn load(db: &Connection) -> Result<BTreeMap<String, Request>> {
    Ok(serde_json::from_value(db::get(db, REQUESTS)?).unwrap_or_default())
}

fn store(db: &Connection, requests: &BTreeMap<String, Request>) -> Result<()> {
    if requests.is_empty() {
        forget(db, REQUESTS)
    } else {
        db::set(db, REQUESTS, &json!(requests))
    }
}

fn forget(db: &Connection, key: &str) -> Result<()> {
    db.execute("DELETE FROM meta WHERE key=?", [key])
        .map(drop)
        .map_err(|e| e.to_string())
}

/// Queues `project` unless a job for it waits already, or someone cancelled
/// its sync and the timer still holds it back. A waiting job brings the same
/// changes, and joining it would cut a retry's wait short.
fn hint(db: &Connection, project: &str, reason: &str) -> Result<()> {
    if SyncQueue::queued(db, project)? || SyncQueue::held(db, project, SyncQueue::now())? {
        return Ok(());
    }
    SyncQueue::request(db, project, Priority::Local, reason)
}

/// The IDs in a list of the answer.
fn ids(list: &Value) -> impl Iterator<Item = &str> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// Whether this Mac's project list has `project`, in any state.
fn known(db: &Connection, project: &str) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?)",
        [project],
        |row| row.get(0),
    )
    .map_err(|e| e.to_string())
}

/// A write transaction that waits for the sync worker's own.
fn immediate(db: &Connection) -> Result<Transaction<'_>> {
    Transaction::new_unchecked(db, TransactionBehavior::Immediate).map_err(|e| e.to_string())
}

#[cfg(test)]
thread_local! {
    /// How long, in milliseconds, each connection the heartbeat opened on
    /// this thread may wait for another process's writes, in the order it
    /// opened them.
    static WAITS: std::cell::RefCell<Vec<i64>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A connection for the heartbeat, whose writes wait for another process's
/// only until `until`.
fn patient(scope: &db::CacheScope, until: Instant) -> Result<Connection> {
    let db = scope.open()?;
    db.busy_timeout(until.saturating_duration_since(Instant::now()))
        .map_err(|e| e.to_string())?;
    #[cfg(test)]
    WAITS.with_borrow_mut(|waits| {
        waits.push(
            db.pragma_query_value(None, "busy_timeout", |row| row.get(0))
                .unwrap(),
        )
    });
    Ok(db)
}

/// Each project this Mac syncs, with its pull cursor and, once known, its
/// policy revision.
fn listed(db: &Connection) -> Result<Vec<Value>> {
    let mut query = db
        .prepare(&format!(
            "SELECT id,(SELECT cursor FROM cursors WHERE project=projects.id),
                    (SELECT value FROM meta WHERE key='policyRevision:'||projects.id)
             FROM projects WHERE {} ORDER BY id",
            crate::projects::ACTIVE
        ))
        .map_err(|e| e.to_string())?;
    let rows = query
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
        .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
        .map_err(|e| e.to_string())?;
    let mut projects = Vec::new();
    for (id, cursor, policy) in rows
        .into_iter()
        .filter(|(id, _, _)| takes(id))
        .take(MAX_PROJECTS)
    {
        let mut project = json!({"projectId": id, "cursor": cursor.unwrap_or(0).max(0)});
        let revision = policy
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|revision| revision.as_i64())
            .filter(|revision| *revision >= 0);
        if let Some(revision) = revision {
            project["policyRevision"] = json!(revision);
        }
        projects.push(project);
    }
    Ok(projects)
}

/// Whether the service's schema takes `id` as a project ID: a hyphenated
/// UUID of version 1 to 8 and the RFC 9562 variant, or the nil or max UUID.
/// One it doesn't take would fail the whole heartbeat.
fn takes(id: &str) -> bool {
    id.len() == 36
        && uuid::Uuid::parse_str(id).is_ok_and(|uuid| {
            (1..=8).contains(&uuid.get_version_num())
                && uuid.get_variant() == uuid::Variant::RFC4122
                || uuid.is_nil()
                || id == "ffffffff-ffff-ffff-ffff-ffffffffffff"
        })
}

/// The spacing the service asks for, held between 10 seconds and an hour.
fn spacing(answer: &Value) -> Duration {
    answer["nextHeartbeatSeconds"]
        .as_u64()
        .map_or(SPACING, |seconds| {
            Duration::from_secs(seconds.clamp(10, 3600))
        })
}

/// Joins notes into one text, ending each note before the last as a sentence.
fn sentences(notes: Vec<String>) -> String {
    let last = notes.len().saturating_sub(1);
    notes
        .into_iter()
        .enumerate()
        .map(|(at, note)| {
            if at < last && !note.ends_with(['.', '!', '?']) {
                format!("{note}.")
            } else {
                note
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(all(test, unix))]
#[path = "sync_heartbeat_tests.rs"]
mod tests;
