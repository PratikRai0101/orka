use super::{
    days_left, describe_date, describe_expiry, describe_grant, in_days, now, one_line, Output,
};
use crate::api::{self, Api};
use crate::config::{self, Link};
use crate::credentials::{self, Origin, SIGN_IN};
use crate::desktop::{self, Found};
use crate::error::{Error, Kind, Result};
use crate::paths::display;
use crate::pin;
use reqwest::Method;
use serde_json::{json, Value};

pub fn status() -> Result<Output> {
    let config = config::load()?;
    let links = config::links()?;
    let desktop = desktop::installed();
    let keyring = credentials::system_keyring();
    let mut lines = Vec::new();
    let mut json = json!({"links":links,"desktop":{
        "installed":desktop.is_some(),
        "path":desktop.as_ref().map(|found| display(&found.path)),
        "dataFolderOnly":desktop.as_ref().is_some_and(|found| !found.app),
    }});
    let linked = super::linked_here()?;
    let Some(credential) = credentials::current(&config, keyring.as_ref(), linked.as_deref())?
    else {
        let problem = if config.session.is_some() {
            format!("The stored thencee credential is missing. {SIGN_IN}")
        } else {
            format!("Not signed in. {SIGN_IN}")
        };
        lines.push(problem.clone());
        json["signedIn"] = json!(false);
        json["state"] = json!("signed_out");
        return Ok(finish(lines, json, &links, desktop.as_ref()).failing(Error::sign_in(problem)));
    };
    let session = config
        .session
        .clone()
        .filter(|_| credential.origin != Origin::Environment);
    let api = Api::new(&credential.server, Some(&credential.secret))?;
    let live = api
        .send(Method::GET, "/v2/cli/credential", None)
        .map_err(|(_, error)| error);
    if let (Some(session), Ok(reply)) = (&session, &live) {
        crate::hook_context::observe(session, None, reply)?;
    }
    let mut account = session.as_ref().map(|session| session.account_id.clone());
    let mut expires_at = session.as_ref().map(|session| session.expires_at.clone());
    let mut grant = session
        .as_ref()
        .map(|session| session.grant.clone())
        .unwrap_or(Value::Null);
    let mut checked_at = session
        .as_ref()
        .and_then(|session| session.checked_at.clone());
    // What the service said when it refused the credential.
    let mut said = String::new();
    let state = match &live {
        Ok(reply) if reply.status == 200 => {
            let live = &reply.body;
            if let Some(id) = live["accountId"].as_str() {
                account = Some(id.to_owned());
            }
            if let Some(expiry) = live["expiresAt"].as_str() {
                expires_at = Some(expiry.to_owned());
            }
            if !live["grant"].is_null() {
                grant = live["grant"].clone();
            }
            checked_at = Some(now());
            "live"
        }
        Ok(reply) if reply.status == 401 => {
            said = api::sign_in_again(&api::server_text(&reply.body));
            "revoked"
        }
        // The sign-in still holds, but the server has turned thencee off.
        Ok(reply) if reply.body["code"] == "cli_login_unavailable" => {
            said = api::server_text(&reply.body);
            "unavailable"
        }
        // `THENCEE_TOKEN` has nothing cached to show, whether the server
        // gave an answer that says nothing about the credential or none.
        Ok(_) if session.is_none() => "unchecked",
        Err(_) if session.is_none() => "unreachable",
        _ => "cached",
    };
    let expired = expires_at
        .as_deref()
        .and_then(days_left)
        .is_some_and(|days| days < 0);
    // Why the credential couldn't be checked: no answer, or one that says
    // nothing about it.
    let unchecked = || match &live {
        Ok(reply) => {
            let said = api::server_text(&reply.body);
            if said.is_empty() {
                format!("{} answered with HTTP {}", credential.server, reply.status)
            } else {
                format!(
                    "{} answered with HTTP {} ({})",
                    credential.server,
                    reply.status,
                    one_line(&said)
                )
            }
        }
        Err(_) => format!("Couldn't reach {}", credential.server),
    };
    // A sign-in past its expiry has expired, even when the server refuses it
    // the same way it refuses a revoked one.
    let state = if expired { "expired" } else { state };
    if state == "live" {
        if let (Some(previous), Ok(confirmed)) = (&session, &live) {
            if previous.matches_confirmation(&confirmed.body) {
                config::update(|config| {
                    let Some(current) = config
                        .session
                        .as_mut()
                        .filter(|current| current.same_sign_in(previous))
                    else {
                        return ((), false);
                    };
                    current.expires_at = expires_at.clone().unwrap_or_default();
                    current.grant = grant.clone();
                    current.checked_at = checked_at.clone();
                    ((), true)
                })?;
            }
        }
    }

    lines.push(format!("Server: {}", credential.server));
    if let Some(account) = &account {
        let name = session
            .as_ref()
            .and_then(|session| session.display_name.as_deref());
        lines.push(match name {
            Some(name) => format!("Account: {} ({account})", one_line(name)),
            None => format!("Account: {account}"),
        });
    }
    // A sign-in that ended has no access left to describe.
    let ended = matches!(state, "revoked" | "expired");
    if !grant.is_null() && !ended {
        lines.push(format!("Access: {}", describe_grant(&grant)));
    }
    if let Some(expiry) = expires_at.as_deref().filter(|_| !ended) {
        lines.push(format!("Expires: {}", describe_expiry(expiry)));
    }
    lines.push(format!("Credential: {}", credential.origin.describe()));
    // What the state means, which is also why status failed, if it did.
    let note = match state {
        "live" => None,
        "revoked" | "unavailable" => Some(said.clone()),
        "expired" => Some(format!(
            "This sign-in expired on {}. {SIGN_IN}",
            describe_date(expires_at.as_deref().unwrap_or_default())
        )),
        "unchecked" | "unreachable" => Some(format!(
            "{}, so thencee couldn't check the credential in {}.",
            unchecked(),
            credentials::TOKEN_VARIABLE
        )),
        _ => Some(match &checked_at {
            Some(at) => format!("{}; this is the cached state from {at}.", unchecked()),
            None => format!("{}; this is the cached state from sign-in.", unchecked()),
        }),
    };
    lines.extend(note.clone());
    let days = expires_at.as_deref().and_then(days_left);
    if state == "live" || state == "cached" {
        if let Some(days) = days.filter(|days| (1..=3).contains(days)) {
            lines.push(format!(
                "Warning: this sign-in expires {}. Ask your assistant for a new ticket and sign in again.",
                in_days(days)
            ));
        }
    }
    json["signedIn"] = json!(matches!(state, "live" | "cached" | "unavailable"));
    json["state"] = json!(state);
    json["server"] = json!(credential.server);
    json["accountId"] = json!(account);
    json["displayName"] = json!(session
        .as_ref()
        .and_then(|session| session.display_name.clone()));
    // As in the text, an ended sign-in has no access or expiry left.
    let (expires_at, days, grant) = if ended {
        (None, None, Value::Null)
    } else {
        (expires_at, days, grant)
    };
    json["expiresAt"] = json!(expires_at);
    json["expiresInDays"] = json!(days);
    json["grant"] = grant;
    json["credential"] = json!(credential.origin.key());
    json["checkedAt"] = json!(checked_at);
    let output = finish(lines, json, &links, desktop.as_ref());
    let kind = match state {
        "revoked" | "expired" => Some(Kind::SignIn),
        "unavailable" | "unchecked" | "unreachable" => Some(Kind::Failed),
        _ => None,
    };
    Ok(match (kind, note) {
        (Some(kind), Some(message)) => output.failing(Error { kind, message }),
        _ => output,
    })
}

fn finish(
    mut lines: Vec<String>,
    mut json: Value,
    links: &[Link],
    desktop: Option<&Found>,
) -> Output {
    if links.is_empty() {
        lines.push("Linked checkouts: none".into());
    } else {
        lines.push("Linked checkouts:".into());
        for link in links {
            lines.push(format!(
                "  {} → {} ({}){}",
                link.root,
                one_line(&link.project_name),
                link.project_id,
                if link.server == json["server"].as_str().unwrap_or(&link.server) {
                    String::new()
                } else {
                    format!(" on {}", link.server)
                }
            ));
        }
    }
    let app = desktop::APP;
    lines.push(match desktop {
        Some(found) if found.app => format!(
            "{app}: installed ({}). It keeps folders in sync here, so `thencee link` and `thencee pull` are turned off.",
            display(&found.path)
        ),
        Some(found) => format!(
            "{app}: its data folder is at {}, so `thencee link` and `thencee pull` are turned off. {}",
            display(&found.path),
            found.uninstalled()
        ),
        None => format!("{app}: not installed"),
    });
    let (line, pinned) = pinned();
    lines.push(line);
    json["pinned"] = pinned;
    let mut text = lines.join("\n");
    text.push('\n');
    Output::new(text, json)
}

/// The copy of thencee that prompt hooks and background sync run, whether
/// it is whole, and whether this thencee is newer.
fn pinned() -> (String, Value) {
    let status = match pin::status() {
        Ok(Some(status)) => status,
        Ok(None) => {
            return (
                "Pinned copy: none. thencee install, hook install and daemon enable pin one in ~/.thencee/bin.".into(),
                Value::Null,
            )
        }
        Err(error) => {
            return (
                format!("Pinned copy: {}", error.message),
                json!({"error":error.message}),
            )
        }
    };
    let path = display(&status.binary);
    let version = status
        .record
        .as_ref()
        .map(|record| record.thencee.version.as_str());
    let running = &status.running;
    let engine = status
        .record
        .as_ref()
        .and_then(|record| record.engine.as_ref())
        .map(|engine| engine.version.as_str());
    let with_engine = engine.map_or_else(String::new, |engine| {
        format!(", with the engine from thencee {engine}")
    });
    let at_least = |version: &str| pin::compare(running, version) != Some(std::cmp::Ordering::Less);
    let line = match (version, status.intact, engine) {
        (None, ..) => {
            format!("Pinned copy: at {path}, with no record of its version. Run thencee install.")
        }
        (Some(version), false, _) if at_least(version) => {
            format!("Pinned copy: thencee {version} at {path}, damaged. Run thencee install.")
        }
        (Some(version), false, _) => format!(
            "Pinned copy: thencee {version} at {path}, damaged. Run thencee install with thencee {version} or later, or thencee install --force."
        ),
        // Only `@thencee/full` brings an engine.
        (Some(version), true, Some(engine)) if !status.engine_intact => format!(
            "Pinned copy: thencee {version} at {path}, with a damaged engine. Run thencee-full install with thencee {engine} or later, or thencee-full install --force."
        ),
        (Some(version), true, _) if status.outdated => format!(
            "Pinned copy: thencee {version} at {path}{with_engine}. Run thencee install to update it to {running}."
        ),
        (Some(version), true, _) => {
            format!("Pinned copy: thencee {version} at {path}{with_engine}")
        }
    };
    let json = json!({
        "path":path,
        "version":version,
        "engine":engine,
        "intact":status.intact && status.engine_intact,
        "running":running,
        "outdated":status.outdated,
    });
    (line, json)
}
