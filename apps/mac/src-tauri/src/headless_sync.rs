//! `--orka-sync` with flags: the guarded headless sync that thencee runs when
//! the Orka app is installed, and `--orka-version`, which thencee checks
//! first. Both run before the Tauri builder, so they never open a window. A
//! bare `--orka-sync` keeps its old behaviour in `main`.
use crate::{
    db, projects,
    sync::{self, shorten},
};
#[cfg(feature = "desktop")]
use crate::{session_cleanup, updates};
use serde_json::{json, Value};
#[cfg(feature = "desktop")]
use std::time::Instant;
use std::{collections::HashSet, io::Write, time::Duration};
use uuid::Uuid;

/// The version of the `--orka-sync` contract this app keeps: its flags, exit
/// codes and JSON. thencee reads it with `--orka-version` before delegating.
const SYNC_CONTRACT: u32 = 2;

const USAGE: &str = "Usage: --orka-sync [--json] [--expect-account <uuid>] [--expect-service <url>] [--project <uuid>] [--wait <seconds>]";

/// How long a sync waits for another sync or project operation, in seconds.
const DEFAULT_WAIT: u64 = 300;
const MAX_WAIT: u64 = 3600;

/// How long the run's report may take before the command gives up on it.
const REPORT_TIMEOUT: Duration = Duration::from_secs(10);

/// Runs `--orka-version`, or `--orka-sync` with flags, and returns its exit
/// code, or `None` for any other launch, a bare `--orka-sync` included.
#[cfg(feature = "desktop")]
pub(crate) fn run(args: &mut Vec<String>) -> Option<i32> {
    run_to(args, &mut std::io::stdout(), &mut std::io::stderr())
}

/// [`run`], printing to `out` and `err` in place of stdout and stderr.
#[cfg(feature = "desktop")]
fn run_to(args: &mut Vec<String>, out: &mut impl Write, err: &mut impl Write) -> Option<i32> {
    if args.get(1).is_some_and(|arg| arg == "--orka-version") {
        return Some(print_version(&args[2..], out, err));
    }
    let flags = flags(args)?;
    let result = Request::parse(&flags).and_then(|request| {
        request.execute(|| {
            let storage = session_cleanup::lock_runtime()?;
            Ok(updates::initialize(args)?.map(|launch| (storage, launch)))
        })
    });
    let json = flags.iter().any(|flag| flag == "--json");
    Some(output(json, &result, out, err))
}

/// `--orka-version`: the app's version and the `--orka-sync` contract it
/// keeps, as one JSON line on stdout.
fn print_version(flags: &[String], out: &mut impl Write, err: &mut impl Write) -> i32 {
    if !flags.is_empty() {
        let _ = writeln!(err, "Usage: --orka-version");
        return 2;
    }
    let _ = writeln!(out, "{}", version());
    0
}

fn version() -> Value {
    json!({"version": env!("CARGO_PKG_VERSION"), "syncContract": SYNC_CONTRACT})
}

/// The flags after `--orka-sync`, or `None` when there are none.
/// `--orka-try-launch` belongs to the update check, not to this contract.
fn flags(args: &[String]) -> Option<Vec<String>> {
    if args.get(1)? != "--orka-sync" {
        return None;
    }
    let flags: Vec<String> = args[2..]
        .iter()
        .filter(|flag| *flag != "--orka-try-launch")
        .cloned()
        .collect();
    (!flags.is_empty()).then_some(flags)
}

/// A service URL normalized as thencee's `config::server()` does: checked like
/// `db::validate_url`, with its scheme and host in lowercase, and without a
/// default port or trailing slash.
fn service_url(raw: &str) -> Option<String> {
    db::validate_url(raw.trim())
        .ok()
        .map(|url| url.as_str().trim_end_matches('/').to_owned())
}

/// The app's service URL as `--json` prints it: normalized like
/// `--expect-service`, though settings keep the URL as typed.
fn shown_service(stored: &str) -> String {
    service_url(stored).unwrap_or_else(|| stored.to_owned())
}

/// Why `--orka-sync` with flags didn't sync. Each kind has its own exit code.
#[derive(Debug, PartialEq, Eq)]
enum Failure {
    /// 1: the sync failed.
    Failed(String),
    /// 2: the flags are wrong.
    Usage(String),
    /// 3: the app has no signed-in account.
    NotSignedIn,
    /// 4: the app is signed in to another account.
    AccountMismatch { app: String, expected: String },
    /// 4: the app is connected to another service.
    ServiceMismatch { app: String, expected: String },
    /// 5: an update is installing.
    UpdateInProgress,
    /// 1: the launcher refused this version, with no update installing: it
    /// was withdrawn, or it crashed twice in ten minutes.
    LaunchRefused,
    /// 6: another sync or project operation outlasted `--wait`, or session
    /// storage maintenance is running. It carries which, as its message.
    Busy(&'static str),
}

impl Failure {
    fn exit_code(&self) -> i32 {
        match self {
            Self::Failed(_) | Self::LaunchRefused => 1,
            Self::Usage(_) => 2,
            Self::NotSignedIn => 3,
            Self::AccountMismatch { .. } | Self::ServiceMismatch { .. } => 4,
            Self::UpdateInProgress => 5,
            Self::Busy(_) => 6,
        }
    }

    fn message(&self) -> String {
        match self {
            Self::Failed(message) => message.clone(),
            Self::Usage(problem) => format!("{problem} {USAGE}"),
            Self::NotSignedIn => {
                "Thencee isn't signed in on this computer. Open Thencee and sign in.".into()
            }
            Self::AccountMismatch { app, expected } => {
                format!("Thencee is signed in to account {app}, not {expected}.")
            }
            Self::ServiceMismatch { app, expected } => {
                format!("Thencee is connected to {app}, not {expected}.")
            }
            Self::UpdateInProgress => sync::UPDATE_PENDING.into(),
            Self::LaunchRefused => "Open Thencee to update or recover it.".into(),
            Self::Busy(message) => (*message).into(),
        }
    }

    fn json(&self) -> Value {
        let code = match self {
            Self::Failed(_) => "sync_failed",
            Self::Usage(_) => "usage",
            Self::NotSignedIn => "not_signed_in",
            Self::AccountMismatch { .. } => "account_mismatch",
            Self::ServiceMismatch { .. } => "service_mismatch",
            Self::UpdateInProgress => "update_in_progress",
            Self::LaunchRefused => "launch_refused",
            Self::Busy(_) => "busy",
        };
        let mut error = json!({"code": code, "message": self.message()});
        match self {
            Self::AccountMismatch { app, expected } => {
                error["appAccount"] = json!(app);
                error["expected"] = json!(expected);
            }
            Self::ServiceMismatch { app, expected } => {
                error["appService"] = json!(app);
                error["expected"] = json!(expected);
            }
            _ => {}
        }
        json!({"ok": false, "error": error})
    }
}

/// The account and service the app has selected.
struct Scope {
    cache: db::CacheScope,
    account: String,
    service: String,
}

/// What `--orka-sync` was asked to do.
#[derive(Debug, Default, PartialEq, Eq)]
struct Request {
    json: bool,
    account: Option<Uuid>,
    service: Option<String>,
    /// The one project to sync.
    project: Option<String>,
    /// Seconds to wait for another sync or project operation.
    wait: Option<u64>,
}

#[cfg(feature = "desktop")]
impl Request {
    fn parse(flags: &[String]) -> Result<Self, Failure> {
        let mut request = Self::default();
        let mut flags = flags.iter();
        while let Some(flag) = flags.next() {
            let mut value = || {
                flags
                    .next()
                    .ok_or_else(|| Failure::Usage(format!("{flag} needs a value.")))
            };
            let repeated = match flag.as_str() {
                "--json" => std::mem::replace(&mut request.json, true),
                "--expect-account" => {
                    let raw = value()?;
                    let account = Uuid::parse_str(raw)
                        .map_err(|_| Failure::Usage(format!("{raw} isn't an account ID.")))?;
                    request.account.replace(account).is_some()
                }
                "--expect-service" => {
                    let raw = value()?;
                    let service = service_url(raw)
                        .ok_or_else(|| Failure::Usage(format!("{raw} isn't a service URL.")))?;
                    request.service.replace(service).is_some()
                }
                "--project" => {
                    let raw = value()?;
                    let project = Uuid::parse_str(raw)
                        .map_err(|_| Failure::Usage(format!("{raw} isn't a project ID.")))?;
                    request.project.replace(project.to_string()).is_some()
                }
                "--wait" => {
                    let raw = value()?;
                    let seconds = raw
                        .parse()
                        .ok()
                        .filter(|seconds| *seconds <= MAX_WAIT)
                        .ok_or_else(|| {
                            Failure::Usage(format!(
                                "{raw} isn't a number of seconds from 0 to {MAX_WAIT}."
                            ))
                        })?;
                    request.wait.replace(seconds).is_some()
                }
                _ => return Err(Failure::Usage(format!("{flag} isn't an option."))),
            };
            if repeated {
                return Err(Failure::Usage(format!("{flag} is given twice.")));
            }
        }
        Ok(request)
    }

    fn wait(&self) -> Duration {
        Duration::from_secs(self.wait.unwrap_or(DEFAULT_WAIT))
    }

    /// Checks the selected account and service against the expected ones.
    /// It only reads, so a mismatch takes no lock and writes nothing.
    fn guard(&self) -> Result<Scope, Failure> {
        let cache = db::CacheScope::current().map_err(Failure::Failed)?;
        let (Some(account), service) = (cache.account(), cache.origin()) else {
            return Err(Failure::NotSignedIn);
        };
        if service.is_empty() {
            return Err(Failure::NotSignedIn);
        }
        let (account, service) = (account.to_owned(), service.to_owned());
        if let Some(expected) = &self.service {
            if service_url(&service).as_ref() != Some(expected) {
                return Err(Failure::ServiceMismatch {
                    app: shown_service(&service),
                    expected: expected.clone(),
                });
            }
        }
        if let Some(expected) = self.account {
            if Uuid::parse_str(&account).ok() != Some(expected) {
                return Err(Failure::AccountMismatch {
                    app: account,
                    expected: expected.to_string(),
                });
            }
        }
        Ok(Scope {
            cache,
            account,
            service,
        })
    }

    /// Checks the account and service, passes the launch gate, then syncs.
    /// `launch` takes the storage and update locks, and gives `None` when the
    /// update check refuses the launch: while an update installs, or when the
    /// launcher withdrew this version or it crashed twice in ten minutes.
    fn execute<G>(&self, launch: impl FnOnce() -> db::Result<Option<G>>) -> Result<Value, Failure> {
        let scope = self.guard()?;
        let _launch = match launch().map_err(|error| self.failure(error))? {
            Some(launch) => launch,
            // An update that starts or finishes after the refusal swaps 5 and 1.
            None if crate::host::get().update_pending() => {
                return Err(Failure::UpdateInProgress);
            }
            None => return Err(Failure::LaunchRefused),
        };
        let started = Instant::now();
        let mut headless = sync::Headless::waiting(self.wait());
        let runtime =
            tokio::runtime::Runtime::new().map_err(|error| Failure::Failed(error.to_string()))?;
        let project = self.project.as_deref();
        let pass = runtime
            .block_on(sync::headless_once(
                (&scope.account, &scope.service),
                project,
                &mut headless,
            ))
            .map_err(|error| self.failure(error));
        let duration = started.elapsed();
        // A pass that never started, or lost its sign-in, has no run to report.
        let error = match pass {
            Ok(()) => None,
            Err(Failure::Failed(error)) => Some(error),
            Err(failure) => return Err(failure),
        };
        // A summary that fails fails the run, in the report as in the exit.
        let (projects, error) = match summary(&scope, project, &headless) {
            Ok(projects) => (projects, error),
            Err(failed) => (Vec::new(), Some(error.unwrap_or(failed))),
        };
        runtime.block_on(report(&scope, &projects, error.as_deref()));
        if let Some(error) = error {
            return Err(Failure::Failed(error));
        }
        Ok(json!({
            "ok": true,
            "account": scope.account,
            "service": shown_service(&scope.service),
            "projects": projects.into_iter().map(|run| run.summary).collect::<Vec<_>>(),
            "durationMs": u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        }))
    }

    /// The failure for an error of the launch or the pass. When the account or
    /// service changed before the pass started, the guard names the new one.
    fn failure(&self, error: String) -> Failure {
        for busy in [sync::SYNC_BUSY, session_cleanup::MAINTENANCE_RUNNING] {
            if error == busy {
                return Failure::Busy(busy);
            }
        }
        if error == sync::UPDATE_PENDING {
            return Failure::UpdateInProgress;
        }
        if error == sync::SCOPE_CHANGED {
            return self.guard().err().unwrap_or(Failure::Failed(error));
        }
        if sync::signed_out(&error) {
            return Failure::NotSignedIn;
        }
        Failure::Failed(error)
    }
}

/// Reports a finished pass with `POST /v2/sync/report`, so the account's sync
/// status shows it. Only a service that advertises `syncHeartbeat: 1` takes
/// reports, and only from a device it registered. This is best effort: a report
/// that fails or takes too long changes nothing.
async fn report(scope: &Scope, projects: &[ProjectRun], error: Option<&str>) {
    let send = async {
        let instance = crate::host::get()
            .capabilities(scope.service.clone())
            .await?;
        if instance["syncHeartbeat"] != 1 {
            return Ok(());
        }
        let device = db::get(&scope.cache.open()?, "device")?;
        let Some(device) = device.as_str() else {
            return Ok(());
        };
        let body = report_body(device, projects, error);
        sync::api_at(
            &scope.account,
            &scope.service,
            "POST",
            "/v2/sync/report",
            Some(&body),
        )
        .await
        .map(drop)
    };
    let _: Result<db::Result<()>, _> = tokio::time::timeout(REPORT_TIMEOUT, send).await;
}

/// The report of a run: the API's `syncReportRequest`, in
/// `packages/protocol/src/sync.ts` of orka-api. `written` counts what the pull
/// brought and applied, and `failed` the project's items with an error. The
/// app keeps no count of unchanged files, so that count stays 0. A pass
/// that left a project with errors failed too, and reports the first of them.
fn report_body(device: &str, projects: &[ProjectRun], error: Option<&str>) -> Value {
    let error = error.or_else(|| {
        projects
            .iter()
            .find_map(|run| run.summary["errors"].get(0)?.as_str())
    });
    let projects = projects
        .iter()
        .take(1000)
        .map(|run| {
            json!({
                "projectId": run.summary["id"],
                "written": run.summary["pulled"],
                "unchanged": 0,
                "held": run.summary["held"].as_array().map_or(0, Vec::len),
                "failed": run.failed,
            })
        })
        .collect::<Vec<_>>();
    let held = projects
        .iter()
        .any(|project| project["held"].as_u64().unwrap_or_default() > 0);
    json!({
        "deviceId": device,
        "outcome": if error.is_some() { "failed" } else if held { "held" } else { "synced" },
        "projects": projects,
        "error": error.map(|error| shorten(error, 500)),
    })
}

/// One project's part in a pass: the summary that `--json` prints, and how
/// many of its items failed, which the report counts.
struct ProjectRun {
    summary: Value,
    failed: usize,
}

/// Each active project the pass covered, `project` or all of them: what it
/// moved, its open conflicts, and its errors, each named once.
fn summary(
    scope: &Scope,
    project: Option<&str>,
    headless: &sync::Headless,
) -> db::Result<Vec<ProjectRun>> {
    let db = scope.cache.open()?;
    let projects = db::rows(
        &db,
        &format!(
            "SELECT value FROM projects WHERE {} AND (?1 IS NULL OR id=?1) ORDER BY rowid",
            projects::ACTIVE
        ),
        &[&project],
    )?;
    projects
        .iter()
        .map(|project| {
            let id = project["id"].as_str().ok_or("Missing project")?;
            let moved = headless.moved.get(id).cloned().unwrap_or_default();
            let conflicts: i64 = db
                .query_row(
                    "SELECT count(*) FROM conflicts WHERE project=?",
                    [id],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            let failing = sync::project_failures(&db, id)?;
            let failed = failing.len();
            let mut seen = HashSet::new();
            let errors: Vec<Value> = failing
                .into_iter()
                .filter(|error| seen.insert(error.clone()))
                .map(Value::from)
                .collect();
            let held = db::rows(&db, "SELECT json_extract(b.value,'$.pendingSkillScripts')
                FROM bindings b JOIN resources r ON r.id=b.id AND r.project=b.project
                WHERE b.project=? AND json_extract(r.value,'$.access.mode') IS NOT 'hidden'
                  AND json_extract(r.value,'$.deleted') IS NOT 1
                  AND json_extract(b.value,'$.pendingSkillScripts.revision')=json_extract(r.value,'$.revision')
                ORDER BY b.id", &[&id])?;
            // Team items whose local copy holds edits that wait for someone's
            // review: a copy of a skill, or instructions, that a scan found
            // edited. A pass doesn't send them.
            let held_edits = db::rows(&db, "SELECT json_object('resourceId',r.id,'kind',json_extract(r.value,'$.kind'),'logicalPath',json_extract(r.value,'$.logicalPath'))
                FROM resources r
                WHERE r.project=?1 AND coalesce(json_extract(r.value,'$.revision'),0)>0
                  AND json_extract(r.value,'$.access.mode') IS NOT 'hidden'
                  AND json_extract(r.value,'$.deleted') IS NOT 1
                  AND (EXISTS(SELECT 1 FROM errors e WHERE e.source=r.id AND e.error IN (?2,?3))
                    OR EXISTS(SELECT 1 FROM drafts d WHERE d.project=?1
                      AND json_extract(d.value,'$.resource.resourceId')=r.id
                      AND json_extract(d.value,'$.status')='local'
                      AND json_extract(d.value,'$.conflictReview')=1))
                ORDER BY json_extract(r.value,'$.logicalPath'), r.id", &[&id, &crate::skill_reconciliation::LOCAL_EDITS, &crate::indexer::SKILL_MIRROR_REVIEW])?;
            let mut summary = json!({
                    "id": id,
                    "name": projects::display_name(project),
                    "pulled": moved.pulled,
                    "pushed": moved.pushed,
                    "conflicts": conflicts,
                    "errors": errors,
            });
            if !held.is_empty() {
                summary["held"] = json!(held);
            }
            if !held_edits.is_empty() {
                summary["heldEdits"] = json!(held_edits);
            }
            // A governed project that no pass pulled yet had only its folders
            // checked, and is scanned after its first complete pull.
            if sync::scan_awaits_pull(&db, project)? {
                summary["waitingForFirstPull"] = json!(true);
            }
            Ok(ProjectRun { summary, failed })
        })
        .collect()
}

pub(crate) async fn standalone_summary(
    account: &str,
    origin: &str,
    project: &str,
    headless: &sync::Headless,
) -> db::Result<Value> {
    let scope = Scope {
        cache: db::CacheScope::current()?,
        account: account.to_owned(),
        service: origin.to_owned(),
    };
    let projects = summary(&scope, Some(project), headless)?;
    let ok = !projects.is_empty() && projects.iter().all(|run| run.failed == 0);
    report(&scope, &projects, None).await;
    Ok(json!({"ok":ok,"projects":projects.into_iter().map(|run| run.summary).collect::<Vec<_>>() }))
}

/// Prints the result, as one JSON line on stdout with `--json`, and returns
/// the exit code. A print that fails leaves the exit code as it is.
fn output(
    json: bool,
    result: &Result<Value, Failure>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> i32 {
    let _ = match result {
        Ok(synced) if json => writeln!(out, "{synced}"),
        Ok(_) => writeln!(out, "Thencee sync completed"),
        Err(failure) if json => writeln!(out, "{}", failure.json()),
        Err(failure) => writeln!(err, "Thencee sync: {}", failure.message()),
    };
    result.as_ref().map_or_else(Failure::exit_code, |_| 0)
}

#[cfg(all(test, unix))]
#[path = "headless_sync_tests.rs"]
pub(crate) mod tests;
