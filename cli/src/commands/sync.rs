//! A one-shot sync delegates to Orka when it owns sync on this machine.
//! Otherwise we use the same checkout-safe receiver as `thencee pull`.

use super::{current_checkout, linked_here, one_line, pull, Output, Signed};
use crate::config;
use crate::desktop::{self, Found, APP};
use crate::error::{may_hold_secret, Error, Kind, Result};
use crate::{approvals, snapshot};
use serde_json::{json, Value};
use std::{process::Command, time::Instant};
use uuid::Uuid;

pub struct SyncOptions {
    pub project: Option<String>,
    pub server: Option<String>,
    pub account: Option<String>,
    pub full: bool,
    pub engine: bool,
    pub publish: bool,
    pub wait: Option<String>,
}

pub fn sync(mut options: SyncOptions, json: bool) -> Result<Output> {
    options.project = id(options.project, "project")?;
    options.account = id(options.account, "account")?;
    options.server = options.server.as_deref().map(config::server).transpose()?;
    let wait = options
        .wait
        .as_deref()
        .map(|value| {
            value
                .parse::<u16>()
                .ok()
                .filter(|seconds| *seconds <= 3600)
                .ok_or_else(|| Error::usage("--wait needs a number of seconds from 0 to 3600."))
        })
        .transpose()?;

    if options.engine {
        if options.full {
            return Err(Error::usage(
                "Use --full for a checkout refresh or --engine for the standalone sync engine.",
            ));
        }
        return super::engine::run(&options, wait, json);
    }
    if options.publish {
        return Err(Error::usage("--publish requires --engine."));
    }

    if let Some(found) = desktop::installed() {
        return delegate(found, options, wait, json);
    }
    if wait.is_some() {
        return Err(Error::usage("--wait applies to sync through the Orka app."));
    }
    let root = current_checkout()?;
    let link = pull::need_link(&root)?;
    if options
        .project
        .as_ref()
        .is_some_and(|id| id != &link.project_id)
    {
        return Err(Error::failed("This checkout is linked to a different project. Open a checkout linked to the requested project and try again."));
    }
    let mut signed = Signed::load(Some(&link.server))?;
    let (account, server) = scope(&mut signed, &options)?;
    let grant = live_grant(&mut signed, &account)?;
    if !grant["projectIds"]
        .as_array()
        .is_some_and(|projects| projects.iter().any(|project| project == &link.project_id))
    {
        return Err(Error::failed(
            "This thencee sign-in has no matching project to sync.",
        ));
    }
    let started = Instant::now();
    let mut output = pull::receive(&root, &link, &signed, &account, json, options.full, || {
        Ok(())
    })?;
    output.json["service"] = json!(server);
    output.json["account"] = json!(account);
    output.json["mode"] = json!("checkout");
    output.json["durationMs"] = json!(elapsed(started));
    if report_supported(&signed) {
        if let Ok(device) = signed.device() {
            report_checkout(&signed, &device, &link.project_id, &output);
        }
    }
    Ok(output)
}

/// A report is informational. Older servers and devices that cannot register
/// still finish their local sync. It does not turn a pull into a contribution.
pub(super) fn report_supported(signed: &Signed) -> bool {
    signed
        .api
        .get("/v2/instance")
        .is_ok_and(|instance| instance["syncHeartbeat"] == 1)
}

pub(super) fn report_checkout(signed: &Signed, device: &str, project: &str, output: &Output) {
    if super::share::register_device(signed, device).is_err() {
        return;
    }
    let held = output.json["held"].as_array().map_or(0, Vec::len);
    let count = |field: &str| {
        output.json["kinds"]
            .as_object()
            .into_iter()
            .flat_map(|rows| rows.values())
            .filter_map(|row| row[field].as_u64())
            .sum::<u64>()
    };
    let error = output
        .error
        .as_ref()
        .map(|error| error.message.chars().take(250).collect::<String>());
    let outcome = if error.is_some() {
        "failed"
    } else if held > 0 {
        "held"
    } else {
        "synced"
    };
    let body = json!({"deviceId":device,"outcome":outcome,"projects":[{
        "projectId":project,"written":count("added") + count("updated"),"unchanged":count("unchanged"),
        "held":held,"failed":count("failed"),
    }],"error":error});
    let _ = signed.api.post("/v2/sync/report", &body);
}

fn id(value: Option<String>, name: &str) -> Result<Option<String>> {
    value
        .map(|value| {
            Uuid::parse_str(&value)
                .map(|id| id.to_string())
                .map_err(|_| Error::usage(format!("--{name} needs a {name} ID.")))
        })
        .transpose()
}

fn mismatch(message: &str) -> Error {
    Error {
        kind: Kind::SignInMismatch,
        message: message.to_owned(),
    }
}

pub(super) fn scope(signed: &mut Signed, options: &SyncOptions) -> Result<(String, String)> {
    let server = signed.credential.server.clone();
    if options
        .server
        .as_ref()
        .is_some_and(|wanted| !config::same_service(wanted, &server))
    {
        return Err(mismatch(
            "Thencee is signed in to a different server. Switch to the requested server first.",
        ));
    }
    let account = signed
        .account()?
        .and_then(|id| Uuid::parse_str(&id).ok())
        .ok_or_else(|| Error::failed("The sign-in did not identify an account."))?
        .to_string();
    if options
        .account
        .as_ref()
        .is_some_and(|wanted| wanted != &account)
    {
        return Err(mismatch(
            "Thencee is signed in to a different account. Switch to the requested account first.",
        ));
    }
    Ok((account, server))
}

fn delegate(found: Found, options: SyncOptions, wait: Option<u16>, json: bool) -> Result<Output> {
    let started = Instant::now();
    let mut signed = Signed::load(linked_here()?.as_deref())?;
    let (account, server) = scope(&mut signed, &options)?;
    // Desktop authenticates with a different credential. Use the live grant,
    // including for explicit targets, before starting any part of its pass.
    let grant = live_grant(&mut signed, &account)?;
    let projects = grant["projectIds"]
        .as_array()
        .ok_or("The server did not return this sign-in's projects.")?
        .iter()
        .filter_map(Value::as_str)
        .filter_map(|id| Uuid::parse_str(id).ok())
        .map(|id| id.to_string())
        .filter(|id| {
            options
                .project
                .as_ref()
                .is_none_or(|requested| requested == id)
        })
        .collect::<std::collections::BTreeSet<_>>();
    if projects.is_empty() {
        return Err(Error::failed(
            "This thencee sign-in has no matching project to sync.",
        ));
    }
    require_desktop_grant(&grant)?;
    let binary = found.headless_binary()?;
    let version = Command::new(&binary)
        .env_remove("THENCEE_TOKEN")
        .arg("--orka-version")
        .output()
        .ok()
        .filter(|result| result.status.success())
        .and_then(|result| serde_json::from_slice::<Value>(&result.stdout).ok());
    if version
        .as_ref()
        .and_then(|value| value["syncContract"].as_u64())
        != Some(2)
    {
        return Err(Error::desktop(format!(
            "Update {APP} before running guarded sync."
        )));
    }

    super::only_me::review_before_full_sync(&signed.api, &grant, json)?;

    let mut reports = Vec::new();
    let mut failure = None;
    let mut held = Vec::new();
    let mut notice = Vec::new();
    for project in projects {
        // Waiting for a terminal choice or an earlier pass can take time. The
        // desktop uses its own credential, so the CLI must check before each pass.
        if let Err(error) = check_project_grant(&mut signed, &account, &project) {
            failure = Some(error);
            break;
        }
        let mut command = Command::new(&binary);
        command.env_remove("THENCEE_TOKEN").args([
            "--orka-sync",
            "--json",
            "--expect-account",
            &account,
            "--expect-service",
            &server,
            "--project",
            &project,
        ]);
        if let Some(wait) = wait {
            command.arg("--wait").arg(wait.to_string());
        }
        // The application's headless contract always runs a full sync.
        let result = command
            .output()
            .map_err(|error| Error::desktop(format!("Can't start {APP} sync: {error}")))?;
        let body = serde_json::from_slice::<Value>(&result.stdout).unwrap_or_default();
        if !result.status.success() || body["ok"] != true {
            failure = Some(desktop_failure(result.status.code(), &body["error"]));
            break;
        }
        let per_project = body["projects"]
            .as_array()
            .ok_or("Orka returned an invalid sync report.")?;
        if per_project.iter().any(|row| row["id"] != project) {
            return Err(Error::failed(
                "Orka returned a report for a different project.",
            ));
        }
        for row in per_project {
            let Some(pending) = row["held"].as_array().filter(|entries| !entries.is_empty()) else {
                continue;
            };
            let approved = if approvals::terminal(json) {
                snapshot::fetch(&signed.api, &project, signed.saved_session())
                    .and_then(|snapshot| {
                        approvals::prompt_for_desktop(
                            &server,
                            &account,
                            &project,
                            pending,
                            &snapshot.resources,
                        )
                    })
                    .unwrap_or_else(|error| {
                        notice.push(safe_message(
                            Some(&error.message),
                            "Couldn't open the current script approval.",
                        ));
                        Default::default()
                    })
            } else {
                Default::default()
            };
            held.extend(pending.iter().filter_map(|skill| {
                let id = Uuid::parse_str(skill["resourceId"].as_str()?).ok()?;
                let name = one_line(skill["title"].as_str().unwrap_or("Shared skill"));
                let scripts = skill["scripts"].as_array()?.iter().filter_map(Value::as_str)
                    .map(one_line).collect::<Vec<_>>();
                let id = id.to_string();
                let next = if approved.contains(&id) {
                    format!("Scripts approved. Run `thencee sync --project {project}` again to install the skill.")
                } else {
                    format!("Ask the user to run `thencee approve {id} --project {project}` in their own terminal.")
                };
                Some(json!({"projectId":project,"resourceId":id,"title":name,"scripts":scripts,"next":next}))
            }));
        }
        reports.extend(per_project.iter().map(project_report));
    }
    let mut text = String::new();
    for row in &reports {
        text.push_str(&format!(
            "{}: {} pulled, {} pushed, {} conflicts.\n",
            row["name"].as_str().unwrap_or("Project"),
            row["pulled"],
            row["pushed"],
            row["conflicts"]
        ));
        text.push_str(&held_back(row));
    }
    for skill in &held {
        if let (Some(title), Some(next)) = (skill["title"].as_str(), skill["next"].as_str()) {
            text.push_str(&format!("Held skill “{title}”. {next}\n"));
        }
    }
    for line in notice {
        text.push_str(&format!("{line}\n"));
    }
    if let Some(error) = &failure {
        text.push_str(&format!("{}\n", error.message));
    } else if text.is_empty() {
        text.push_str("Orka found no connected project folders to sync.\n");
    }
    let output = Output::new(
        text,
        json!({"mode":"desktop", "account":account,"service":server,
        "projects":reports,"durationMs":elapsed(started),"held":held}),
    );
    Ok(match failure {
        Some(error) => output.failing(error),
        None => output,
    })
}

fn live_grant(signed: &mut Signed, account: &str) -> Result<Value> {
    let live = signed.refresh()?;
    if live["accountId"]
        .as_str()
        .and_then(|id| Uuid::parse_str(id).ok())
        != Uuid::parse_str(account).ok()
    {
        return Err(mismatch(
            "The live thencee sign-in is for a different account.",
        ));
    }
    if signed
        .saved_session()
        .is_some_and(|saved| !saved.matches_confirmation(&live))
    {
        return Err(mismatch(
            "The live thencee credential differs from the saved sign-in.",
        ));
    }
    Ok(live["grant"].clone())
}

pub(super) fn check_project_grant(signed: &mut Signed, account: &str, project: &str) -> Result<()> {
    let grant = live_grant(signed, account)?;
    if let Some(previous) = signed.saved_session() {
        if !config::load()?
            .session
            .as_ref()
            .is_some_and(|current| current.same_sign_in(previous))
        {
            return Err(mismatch(
                "The saved thencee sign-in changed before the desktop pass.",
            ));
        }
    }
    let target =
        Uuid::parse_str(project).map_err(|_| Error::failed("Invalid desktop project ID."))?;
    if !grant["projectIds"].as_array().is_some_and(|ids| {
        ids.iter()
            .any(|id| id.as_str().and_then(|id| Uuid::parse_str(id).ok()) == Some(target))
    }) {
        return Err(Error::failed(
            "This thencee sign-in no longer grants access to the project.",
        ));
    }
    require_desktop_grant(&grant)
}

pub(super) fn require_desktop_grant(grant: &Value) -> Result<()> {
    // The native pass can drain queued writes. It also uses the desktop's
    // unfiltered Team feed and Only me state.
    if grant["write"] != true {
        return Err(Error::failed(
            "This thencee sign-in is read-only. A full Orka desktop sync can send queued edits. In Orka, open this project and choose Sync now.",
        ));
    }
    if grant["personal"] != true
        || !grant["kinds"].as_array().is_some_and(|kinds| {
            ["memory", "skill", "session", "plan"]
                .iter()
                .all(|kind| kinds.iter().any(|allowed| allowed == *kind))
        })
    {
        return Err(Error::failed(
            "This thencee sign-in cannot authorize the full Orka desktop sync. The pass reads Team sessions, skills, memories, plans, and Only me items. In Orka, open this project and choose Sync now.",
        ));
    }
    Ok(())
}

fn project_report(row: &Value) -> Value {
    let mut report = json!({
        "id": row["id"],
        "name": one_line(row["name"].as_str().unwrap_or("Project")),
        "pulled": row["pulled"].as_u64().unwrap_or_default(),
        "pushed": row["pushed"].as_u64().unwrap_or_default(),
        "conflicts": row["conflicts"].as_u64().unwrap_or_default(),
        "errors": row["errors"].as_array().into_iter().flatten().map(|error| {
            safe_message(error.as_str(), "Orka reported a project error.")
        }).collect::<Vec<_>>(),
    });
    if row["waitingForFirstPull"] == true {
        report["waitingForFirstPull"] = json!(true);
    }
    let held = row["heldEdits"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|edit| {
            let id = Uuid::parse_str(edit["resourceId"].as_str()?).ok()?;
            Some(json!({"resourceId":id.to_string(),
                "kind":one_line(edit["kind"].as_str()?),
                "logicalPath":one_line(edit["logicalPath"].as_str()?)}))
        })
        .collect::<Vec<_>>();
    if !held.is_empty() {
        report["heldEdits"] = json!(held);
    }
    report
}

/// The lines that say what a project's sync held back: a project that shares
/// its local edits only after its first complete pull, and each local edit of
/// a team item kept for review.
pub(super) fn held_back(row: &Value) -> String {
    let mut text = String::new();
    if row["waitingForFirstPull"] == true {
        text.push_str("Local edits are shared after this project's first complete pull.\n");
    }
    for edit in row["heldEdits"].as_array().into_iter().flatten() {
        if let Some(path) = edit["logicalPath"].as_str() {
            text.push_str(&format!(
                "Held your edit of “{}” for review. It wasn't sent.\n",
                one_line(path)
            ));
        }
    }
    text
}

fn desktop_failure(status: Option<i32>, error: &Value) -> Error {
    let (kind, fallback) = match (status, error["code"].as_str()) {
        (Some(2), _) => (Kind::Usage, "Orka refused the sync options."),
        (Some(3), _) => (Kind::DesktopSignIn, "Open Orka and sign in before syncing."),
        (Some(4), Some("account_mismatch" | "service_mismatch")) => (
            Kind::DesktopMismatch, "Orka is signed in to a different account or server. Switch accounts in Orka and try again.",
        ),
        (Some(4), _) => (Kind::Desktop, "Orka refused the sync. Check its current account."),
        (Some(5), _) => (Kind::DesktopUpdate, "Orka is updating. Try again after the update."),
        (Some(6), _) => (Kind::DesktopBusy, "Orka is busy. Try again after the current operation."),
        _ => (Kind::Failed, "Orka could not finish the guarded sync."),
    };
    let message = if kind == Kind::DesktopMismatch {
        fallback.to_owned()
    } else {
        safe_message(error["message"].as_str(), fallback)
    };
    Error { kind, message }
}

fn safe_message(message: Option<&str>, fallback: &str) -> String {
    message
        .filter(|message| !message.is_empty() && !may_hold_secret(message))
        .map_or_else(|| fallback.to_owned(), one_line)
}

fn elapsed(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ITEM: &str = "6f1c9a52-3d4e-4b8a-9c21-7e5d0f3a8b14";

    #[test]
    fn a_report_says_what_a_project_s_sync_held_back() {
        let row = json!({"id":ITEM,"name":"Work","pulled":1,"waitingForFirstPull":true,
            "heldEdits":[{"resourceId":ITEM,"kind":"skill","logicalPath":"lint\nNext"},
                {"resourceId":"not an ID","kind":"skill","logicalPath":"format"}]});
        let report = project_report(&row);
        assert_eq!(report["waitingForFirstPull"], true);
        assert_eq!(
            report["heldEdits"],
            json!([{"resourceId":ITEM,"kind":"skill","logicalPath":"lint Next"}])
        );
        assert_eq!(
            held_back(&report),
            "Local edits are shared after this project's first complete pull.\n\
             Held your edit of “lint Next” for review. It wasn't sent.\n"
        );

        let synced = project_report(&json!({"id":ITEM,"heldEdits":[]}));
        assert_eq!(synced.get("waitingForFirstPull"), None);
        assert_eq!(synced.get("heldEdits"), None);
        assert_eq!(held_back(&synced), "");
    }
}
