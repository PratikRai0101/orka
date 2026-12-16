//! Background sync refreshes linked checkouts for one saved sign-in. Each
//! scheduler tick is independent, including errors and sign-in changes.

use super::{checkout_of, engine, now, one_line, projects, pull, sync, Output, Signed};
use crate::{
    args::DaemonAction,
    config::{self, Config, Link},
    daemon_service::Scheduler,
    desktop,
    error::{Error, Kind, Result},
    git, paths, pin, sources,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs::{File, OpenOptions, TryLockError},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const RELINK_CHECKOUT: &str =
    "The checkout or its repository binding changed. Run `thencee link` in the intended checkout.";

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Setup {
    server: String,
    account: String,
    device: String,
    /// The program the scheduler runs, which is all an older thencee checks.
    /// While a move is under way, the one it ran before the move.
    binary: PathBuf,
    /// While a move is under way, the program the scheduler moves to. A
    /// pass that either one starts counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next_binary: Option<PathBuf>,
    #[serde(default)]
    engine: bool,
    #[serde(default)]
    publish: bool,
    #[serde(default)]
    engine_connection: Option<String>,
}

impl Setup {
    fn check_sign_in(&self, config: &Config) -> Result<()> {
        let session = config.session.as_ref().ok_or_else(|| {
            Error::sign_in("Background sync is paused. Sign in with thencee again.")
        })?;
        if session.server != self.server || session.account_id != self.account {
            return Err(Error {
                kind: Kind::SignInMismatch,
                message:
                    "The saved account or service changed. Run `thencee daemon install` again."
                        .into(),
            });
        }
        Ok(())
    }

    fn allows(&self, link: &Link, grant: &Value) -> bool {
        link.server == self.server
            && link.account_id.as_deref() == Some(&self.account)
            && grant["projectIds"]
                .as_array()
                .is_some_and(|projects| projects.iter().any(|project| project == &link.project_id))
    }
}

pub fn daemon(action: DaemonAction) -> Result<Output> {
    let root = paths::state_root()?.join("daemon");
    let setup = root.join("setup.json");
    let last = root.join("last-run.json");
    if matches!(action, DaemonAction::Run) {
        return run(&root, &setup, &last);
    }

    let scheduler = Scheduler::user()?;
    if matches!(action, DaemonAction::Status) {
        let registered = scheduler.registered()?;
        let setup: Option<Setup> = paths::read_json(&setup)?;
        let summary: Option<Value> = paths::read_json(&last)?;
        let text = match (registered, setup.is_some()) {
            (true, true) => "Background sync is installed.",
            (false, true) => "Background sync is configured, but its scheduler job is unavailable.",
            (true, false) => {
                "The scheduler job is registered without a background sync configuration."
            }
            (false, false) => "Background sync is not installed.",
        };
        let mut text = format!("{text}\n");
        let reports = summary.as_ref().and_then(|run| run["projects"].as_array());
        for report in reports
            .into_iter()
            .flatten()
            .filter(|report| report["outcome"] == "skipped")
        {
            if let (Some(path), Some(next)) = (report["checkout"].as_str(), report["next"].as_str())
            {
                text.push_str(&format!("{}: {}\n", one_line(path), one_line(next)));
            }
        }
        return Ok(Output::new(
            text,
            json!({"scheduler":scheduler.name(),"registered":registered,"configuration":setup,"lastRun":summary}),
        ));
    }

    let _lock =
        lock(&root, "setup.lock")?.ok_or("Another background sync setup is in progress.")?;
    if matches!(action, DaemonAction::Uninstall) {
        remove(&scheduler, &setup, &last)?;
        return Ok(Output::new(
            "Background sync is uninstalled.\n",
            json!({"scheduler":scheduler.name(),"registered":false}),
        ));
    }

    let DaemonAction::Install { engine, publish } = action else {
        return Err(Error::usage("Use daemon enable, status, or uninstall."));
    };
    desktop::refuse_writes()?;
    let mut signed = Signed::load_saved(config::load()?, true)?;
    let live = signed.refresh()?;
    let session = signed
        .config
        .session
        .as_ref()
        .ok_or_else(|| Error::sign_in("Background sync needs a saved thencee sign-in."))?;
    let account = session.account_id.clone();
    if Uuid::parse_str(&account).is_err() || live["accountId"] != account {
        return Err(Error {
            kind: Kind::SignInMismatch,
            message: "The service returned a different account for the saved thencee sign-in."
                .into(),
        });
    }
    let engine_connection = if engine {
        sync::require_desktop_grant(&signed.grant)?;
        engine::verify_companion()?;
        Some(
            signed.grant["connectionId"]
                .as_str()
                .and_then(|id| Uuid::parse_str(id).ok())
                .ok_or("The service did not confirm an assistant connection for this sign-in.")?
                .to_string(),
        )
    } else {
        None
    };
    // The scheduler runs the pinned copy, which stays where it is when npm
    // moves or removes the copy it ran.
    let pinned = pin::ensure()?;
    if engine {
        engine::check_companion(pinned.engine.clone().ok_or_else(|| {
            Error::failed(format!(
                "The thencee pinned in {} has no engine. Run thencee-full install --force.",
                paths::display(&pinned.binary)
            ))
        })?)?;
    }
    let settings = Setup {
        server: signed.credential.server.clone(),
        account,
        device: signed.device()?,
        binary: pinned.binary,
        next_binary: None,
        engine,
        publish,
        engine_connection,
    };
    settings.check_sign_in(&config::load()?)?;
    let previous: Option<Setup> = paths::read_json(&setup)?;
    schedule(&scheduler, &setup, previous, &settings)?;
    Ok(Output::new(
        "Background sync is installed for your linked checkouts.\n",
        json!({"scheduler":scheduler.name(),"registered":true,"configuration":settings}),
    ))
}

/// Saves `settings` in `path` and has the scheduler run their binary. While
/// it changes, the saved settings name the program the scheduler ran as
/// `binary` and the new one as `nextBinary`, so a pass that either starts
/// counts, an older thencee's too. A change that fails may have changed the
/// job before it failed, so the earlier settings it puts back name both as
/// well. `thencee install` or `daemon enable` finishes the move. With no
/// earlier settings, a failed change also takes down what it can of any job
/// it set up, since `thencee install` and `thencee uninstall` find a job
/// only through its settings.
fn schedule(
    scheduler: &Scheduler,
    path: &Path,
    previous: Option<Setup>,
    settings: &Setup,
) -> Result<()> {
    let ran = previous
        .as_ref()
        .map(|previous| &previous.binary)
        .filter(|ran| **ran != settings.binary);
    let changing = |setup: &Setup| match ran {
        Some(ran) => Setup {
            binary: ran.clone(),
            next_binary: Some(settings.binary.clone()),
            ..setup.clone()
        },
        None => setup.clone(),
    };
    paths::write_json(path, &changing(settings))?;
    if let Err(error) = scheduler.install(&settings.binary) {
        match &previous {
            Some(previous) => paths::write_json(path, &changing(previous))?,
            None => {
                // The change's own error says what went wrong.
                let _ = scheduler.uninstall();
                paths::remove_file(path)?;
            }
        }
        return Err(error);
    }
    if ran.is_some() {
        paths::write_json(path, settings)?;
    }
    Ok(())
}

/// Removes the scheduler job, then what it ran by.
fn remove(scheduler: &Scheduler, setup: &Path, last: &Path) -> Result<()> {
    scheduler.uninstall()?;
    paths::remove_file(setup)?;
    paths::remove_file(last)
}

/// What `retarget` did to background sync.
pub(crate) enum Retarget {
    NotInstalled,
    /// It runs the pinned copy already.
    Current,
    Moved,
    /// It runs the engine, which the pinned copy lacks.
    NeedsEngine,
    /// Its scheduler job was removed or turned off, so it stays that way.
    Inactive,
}

/// Points background sync that runs another thencee, such as one an earlier
/// thencee set up with npm's copy, at the pinned copy, keeping its settings.
pub(crate) fn retarget(pinned: &pin::Pinned) -> Result<Retarget> {
    let root = paths::state_root()?.join("daemon");
    let setup = root.join("setup.json");
    if !setup.exists() {
        return Ok(Retarget::NotInstalled);
    }
    let _lock =
        lock(&root, "setup.lock")?.ok_or("Another background sync setup is in progress.")?;
    let Some(previous): Option<Setup> = paths::read_json(&setup)? else {
        return Ok(Retarget::NotInstalled);
    };
    if previous.binary == pinned.binary {
        return Ok(Retarget::Current);
    }
    if previous.engine && pinned.engine.is_none() {
        return Ok(Retarget::NeedsEngine);
    }
    let scheduler = Scheduler::user()?;
    if !scheduler.active()? {
        return Ok(Retarget::Inactive);
    }
    let settings = Setup {
        binary: pinned.binary.clone(),
        next_binary: None,
        ..previous.clone()
    };
    schedule(&scheduler, &setup, Some(previous), &settings)?;
    Ok(Retarget::Moved)
}

/// Removes background sync when it runs `binary`, as `daemon uninstall`
/// does. Whether it did.
pub(crate) fn remove_if_runs(binary: &Path) -> Result<bool> {
    let root = paths::state_root()?.join("daemon");
    let setup = root.join("setup.json");
    if !setup.exists() {
        return Ok(false);
    }
    let _lock =
        lock(&root, "setup.lock")?.ok_or("Another background sync setup is in progress.")?;
    let runs = paths::read_json::<Setup>(&setup)?.is_some_and(|setup| {
        setup.binary == binary || setup.next_binary.as_deref() == Some(binary)
    });
    if runs {
        remove(&Scheduler::user()?, &setup, &root.join("last-run.json"))?;
    }
    Ok(runs)
}

fn current_binary() -> Result<PathBuf> {
    std::env::current_exe()
        .and_then(|path| paths::canonical(&path))
        .map_err(|e| Error::failed(format!("Can't locate this thencee executable: {e}")))
}

fn lock(root: &Path, name: &str) -> Result<Option<File>> {
    paths::private_dir(root)?;
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options
        .open(root.join(name))
        .map_err(|e| Error::failed(format!("Can't open the background sync lock: {e}")))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(error) => Err(Error::failed(format!(
            "Can't lock background sync: {error}"
        ))),
    }
}

fn run(root: &Path, setup_path: &Path, last: &Path) -> Result<Output> {
    // The pinned copy as this pass found it. When another lands, the pass
    // stops so the scheduler starts it again on that one.
    let pinned = pin::Watch::start();
    let Some(_lock) = lock(root, "worker.lock")? else {
        return Ok(Output::new(
            "Background sync is already running.\n",
            json!({"outcome":"already_running"}),
        ));
    };
    let Some(setup): Option<Setup> = paths::read_json(setup_path)? else {
        return Ok(Output::new(
            "Background sync is not installed.\n",
            json!({"outcome":"not_installed"}),
        ));
    };
    let current = current_binary()?;
    if setup.binary != current && setup.next_binary.as_ref() != Some(&current) {
        return Err(Error::failed(
            "Background sync was installed from a different executable. Run `thencee daemon install` again.",
        ));
    }

    // Only a pass that runs the pinned copy runs an old one once another
    // lands.
    let pinned_here = current == pin::binary()?;
    let result = refresh(&setup, setup_path, &|| pinned_here && pinned.changed());
    let mut summary = match &result {
        Ok(output) => output.json.clone(),
        Err(error) => json!({"outcome":"failed","code":error.kind.code()}),
    };
    summary["finishedAt"] = json!(now());
    // An uninstall or replacement may have stopped this job while an HTTP
    // request was in flight. It owns no status in the new setup.
    if paths::read_json::<Setup>(setup_path)?.as_ref() == Some(&setup) {
        paths::write_json(last, &summary)?;
    }
    result
}

/// One pass over the linked checkouts. It stops before the next checkout
/// once `updated` says another thencee was pinned.
fn refresh(setup: &Setup, setup_path: &Path, updated: &dyn Fn() -> bool) -> Result<Output> {
    desktop::refuse_writes()?;
    let config = config::load()?;
    setup.check_sign_in(&config)?;
    let mut signed = Signed::load_saved(config, false)?;
    let live = signed.refresh()?;
    if live["accountId"] != setup.account {
        return Err(Error {
            kind: Kind::SignInMismatch,
            message: "The service returned a different account for background sync.".into(),
        });
    }
    if !live["grant"]["projectIds"].is_array() {
        return Err(Error::failed(
            "The service did not return a live project grant.",
        ));
    }
    if setup.engine
        && (setup.engine_connection.is_none()
            || live["grant"]["connectionId"].as_str() != setup.engine_connection.as_deref())
    {
        return Err(Error {
            kind: Kind::SignInMismatch,
            message: "The assistant connection changed. Run thencee daemon enable --engine again."
                .into(),
        });
    }

    let links: Vec<_> = config::links()?
        .into_iter()
        .filter(|link| setup.allows(link, &signed.grant))
        .collect();
    let catalog = if links.is_empty() {
        Vec::new()
    } else {
        projects(&signed.api)?
    };
    let mut reports = Vec::new();
    let mut failure = None;
    let mut report_supported = None;
    let stopped = |reports: Vec<Value>| {
        Output::new(
            "thencee was updated, so background sync stopped. The scheduler starts it again on the new version.\n",
            json!({"outcome":"updated","projects":reports}),
        )
        .failing(Error {
            kind: Kind::Updated,
            message: "thencee was updated. The scheduler starts background sync again on the new version.".into(),
        })
    };
    for link in links {
        if updated() {
            return Ok(stopped(reports));
        }
        let Some(project) = catalog
            .iter()
            .find(|project| project["id"] == link.project_id)
        else {
            reports.push(skipped(
                &link,
                "project_unavailable",
                "Wait until the linked project is available again.",
            ));
            continue;
        };
        let root = Path::new(&link.root);
        if !root.exists() {
            reports.push(skipped(
                &link,
                "checkout_unavailable",
                "Reconnect the original checkout to resume background sync.",
            ));
            continue;
        }
        let owner_mismatch = if setup.engine {
            !engine::is_managed(root)?
        } else {
            engine::has_claim(root)?
        };
        if checkout_matches(&link, root, project) && owner_mismatch {
            let (code, next) = if setup.engine {
                (
                    "engine_checkout_required",
                    "Run thencee sync --engine in this checkout to enable its full sync.",
                )
            } else {
                (
                    "engine_sync_required",
                    "Use thencee daemon enable --engine to schedule this checkout.",
                )
            };
            reports.push(skipped(&link, code, next));
            continue;
        }
        let check = || -> Result<()> {
            desktop::refuse_writes()?;
            setup.check_sign_in(&config::load()?)?;
            if paths::read_json::<Setup>(setup_path)?.as_ref() != Some(setup)
                || config::link_for(root)?.as_ref() != Some(&link)
            {
                return Err(Error::failed(
                    "The background sync setup or checkout link changed.",
                ));
            }
            if checkout_matches(&link, root, project) {
                Ok(())
            } else {
                Err(Error::failed(RELINK_CHECKOUT))
            }
        };
        let output = check().and_then(|()| {
            if setup.engine {
                engine::run_link(&link, &mut signed, setup.publish, 300, false, true, check)
            } else {
                pull::receive(root, &link, &signed, &setup.account, true, false, check)
            }
        });
        // The pinned engine stops waiting for another sync once another copy
        // lands, so the new one runs this checkout.
        if setup.engine
            && output
                .as_ref()
                .map_or(true, |output| output.error.is_some())
            && updated()
        {
            return Ok(stopped(reports));
        }
        match output {
            Ok(output) => {
                if output.error.is_some() {
                    failure.get_or_insert(Kind::Failed);
                }
                if !setup.engine
                    && *report_supported.get_or_insert_with(|| sync::report_supported(&signed))
                {
                    sync::report_checkout(&signed, &setup.device, &link.project_id, &output);
                }
                let held = if setup.engine {
                    &output.json["projects"][0]["held"]
                } else {
                    &output.json["held"]
                };
                reports.push(json!({
                    "projectId":link.project_id,
                    "outcome":if output.error.is_some() {"failed"} else if held.as_array().is_some_and(|items| !items.is_empty()) {"held"} else {"synced"},
                    "held":held.as_array().map_or(0, Vec::len),
                }));
            }
            Err(error) if error.message == RELINK_CHECKOUT => {
                reports.push(skipped(&link, "checkout_relink_required", RELINK_CHECKOUT));
            }
            Err(error) => {
                failure.get_or_insert(error.kind);
                reports.push(json!({"projectId":link.project_id,"outcome":"failed","code":error.kind.code()}));
            }
        }
    }
    let outcome = match (failure, reports.is_empty()) {
        (Some(_), _) => "failed",
        (None, true) => "idle",
        (None, false) => "finished",
    };
    let mut output = Output::new(
        format!(
            "Background sync checked {} linked checkouts.\n",
            reports.len()
        ),
        json!({"outcome":outcome,"projects":reports}),
    );
    if let Some(kind) = failure {
        output = output.failing(Error {
            kind,
            message: "At least one linked checkout could not sync. The scheduler will retry."
                .into(),
        });
    }
    Ok(output)
}

pub(super) fn checkout_matches(link: &Link, root: &Path, project: &Value) -> bool {
    let Some(bound) = &link.checkout_binding else {
        return false;
    };
    if !checkout_of(root).is_ok_and(|top| top == root)
        || !git::checkout_fingerprint(root)
            .is_ok_and(|fingerprint| fingerprint == bound.fingerprint)
    {
        return false;
    }
    let remotes = git::remotes(root);
    if remotes.keys.is_err() || remotes.primary != bound.primary_remote {
        return false;
    }
    let matched = if link.remote_mismatch {
        sources::matching_source_or_mismatch(project, root, &remotes.keys).map(|m| m.source)
    } else {
        sources::matching_source(project, root, &remotes.keys)
    };
    match matched {
        Ok(Some(source)) => source["id"]
            .as_str()
            .is_some_and(|id| Some(id) == link.source_id.as_deref()),
        Ok(None) => link.source_id.is_none(),
        Err(_) => false,
    }
}

fn skipped(link: &Link, code: &str, next: &str) -> Value {
    json!({"projectId":link.project_id,"checkout":link.root,"outcome":"skipped","code":code,"next":next})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_linked_checkouts_in_the_live_grant_are_eligible() {
        let setup = Setup {
            account: "me".into(),
            server: "https://orka.example".into(),
            device: "device".into(),
            binary: PathBuf::new(),
            next_binary: None,
            engine: false,
            publish: false,
            engine_connection: None,
        };
        let mut link = Link {
            root: "/checkout".into(),
            server: setup.server.clone(),
            account_id: Some(setup.account.clone()),
            project_id: "team".into(),
            project_name: "Team".into(),
            source_id: None,
            source_name: None,
            checkout_binding: None,
            remote_mismatch: false,
            linked_at: String::new(),
        };
        let grant = json!({"projectIds":["team"]});
        assert!(setup.allows(&link, &grant));
        assert!(!setup.allows(&link, &json!({"projectIds":["different"]})));
        link.account_id = None;
        assert!(!setup.allows(&link, &grant));
        link.account_id = Some(setup.account.clone());
        link.server = "https://other.example".into();
        assert!(!setup.allows(&link, &grant));
    }

    #[test]
    fn another_worker_cannot_take_the_running_lock() {
        let home = tempfile::tempdir().unwrap();
        let first = lock(home.path(), "worker.lock").unwrap().unwrap();
        assert!(lock(home.path(), "worker.lock").unwrap().is_none());
        drop(first);
        assert!(lock(home.path(), "worker.lock").unwrap().is_some());
    }
}
