use super::{connections_page, describe_expiry, describe_grant, now, one_line, Output};
use crate::api::{self, Api};
use crate::config::{self, Session};
use crate::credentials::{self, Secret, Vault};
use crate::error::{Error, Result};
use reqwest::Method;
use serde_json::json;
use std::io::Write;

const TICKET_REFUSED: &str =
    "That ticket is used, expired or unknown. Ask your assistant for a new one.";

const INCOMPLETE: &str = "The server's answer left out the account or the expiry, so thencee signed the new sign-in out again. The ticket is used up; ask your assistant for a new one.";

/// The service's name for this system. It accepts only these three, so
/// thencee never sends another.
pub fn platform() -> Option<&'static str> {
    platform_of(std::env::consts::OS)
}

fn platform_of(os: &str) -> Option<&'static str> {
    match os {
        "macos" => Some("macos"),
        "linux" => Some("linux"),
        "windows" => Some("windows"),
        _ => None,
    }
}

pub const UNSUPPORTED: &str = "thencee supports macOS, Linux and Windows.";

pub fn login(
    ticket: String,
    server: Option<String>,
    label: Option<String>,
    replace: bool,
) -> Result<Output> {
    let ticket = ticket.trim().to_owned();
    if !credentials::is_ticket(&ticket) {
        return Err(Error::usage(
            "That isn't a thencee ticket. Tickets start with thencee_ticket_; ask your assistant for one.",
        ));
    }
    let named = match server {
        Some(raw) => Some(config::server(&raw)?),
        None => credentials::server_variable()?,
    };
    let label = label.map(|label| label.trim().to_owned());
    if label
        .as_ref()
        .is_some_and(|label| label.chars().count() > 64)
    {
        return Err(Error::usage("--label can be at most 64 characters."));
    }
    let mut config = config::load()?;
    // Orka Cloud at either address is one service, so a sign-in there keeps
    // its address, the former one included, unless --replace comes with
    // --server or THENCEE_SERVER.
    let moving = replace && named.is_some();
    let wanted = named.unwrap_or_else(|| config::DEFAULT_SERVER.into());
    let server = match &config.session {
        Some(current) if !moving && config::same_service(&current.server, &wanted) => {
            current.server.clone()
        }
        _ => wanted,
    };
    if let Some(current) = &config.session {
        if current.server != server && !replace {
            return Err(Error::failed(format!(
                "thencee is signed in to {} already. To sign in to {server} instead, run the command again with --replace.",
                current.server
            )));
        }
    }

    let mut body = json!({"ticket":ticket,"clientVersion":env!("CARGO_PKG_VERSION")});
    // The sign-in's platform is optional; on another system it's left out.
    if let Some(platform) = platform() {
        body["platform"] = json!(platform);
    }
    if let Some(label) = label.as_ref().filter(|label| !label.is_empty()) {
        body["label"] = json!(label);
    }
    let reply = Api::new(&server, None)?
        .send(Method::POST, "/v2/cli/login", Some(&body))
        .map_err(|(_, error)| error)?;
    let said = api::server_text(&reply.body);
    match (reply.status, reply.body["code"].as_str()) {
        (200 | 201, _) => {}
        // The service says whether the ticket was unknown, expired or used,
        // and when a replayed ticket signed its sign-in out.
        (400, Some("invalid_ticket")) if !said.is_empty() => return Err(Error::sign_in(said)),
        (400, Some("invalid_ticket")) => return Err(Error::sign_in(TICKET_REFUSED)),
        // The exchange is missing where sign-in is turned off, and on servers
        // from before it.
        (404, _) => {
            return Err(Error::failed(
                "This server doesn't offer thencee sign-in: it is turned off there, or the server is too old for it.",
            ))
        }
        // Too many sign-ins on the connection or account; the ticket stays
        // unused. Servers before the `sign_in_limit` code say so in words,
        // without saying the ticket still works.
        (429, code) if code == Some("sign_in_limit") || said.contains("thencee sign-ins") => {
            return Err(Error::failed(if said.contains("ticket") {
                said
            } else {
                format!("{said} The ticket stays valid until it expires.")
            }))
        }
        (429, _) => return Err(Error::failed("Too many sign-ins; try again later.")),
        (status, _) => return Err(api::failure(status, &reply.body)),
    }
    let granted = &reply.body;
    let credential = granted["credential"]
        .as_str()
        .filter(|credential| credentials::is_credential(credential))
        .ok_or("The server returned an invalid credential")?;
    let secret = Secret::new(credential.to_owned());
    // From here on, a credential nobody keeps is revoked.
    let signed_in = Api::new(&server, Some(&secret))?;
    let revoke_new = || {
        let _ = signed_in.send(Method::DELETE, "/v2/cli/credential", None);
    };
    let (Some(account), Some(expires_at)) = (
        granted["accountId"].as_str().map(str::to_owned),
        granted["expiresAt"].as_str().map(str::to_owned),
    ) else {
        revoke_new();
        return Err(Error::failed(INCOMPLETE));
    };

    let keyring = credentials::system_keyring();
    let vault = Vault::new(keyring.as_ref());
    let mut warnings = Vec::new();
    if let Some(current) = &config.session {
        if current.server == server && current.account_id != account && !replace {
            revoke_new();
            return Err(Error::failed(format!(
                "thencee is signed in to {server} as account {} already, and this ticket was for account {account}. thencee signed the new sign-in out, so the ticket is used up. To switch accounts, ask your assistant for a new ticket and run `thencee login --ticket <ticket> --server {server} --replace`.",
                current.account_id
            )));
        }
    }
    // The new credential is stored first, so the old sign-in keeps working
    // when it can't be. Only then is the old one revoked, if its credential
    // can be read.
    let old = config
        .session
        .clone()
        .map(|current| {
            let old = vault.load(current.store, &current.server).ok().flatten();
            (current, old)
        })
        .filter(|(_, old)| old.as_ref() != Some(&secret));
    // After a failed sign-in, puts the previous sign-in's credential back
    // where its settings say it is, in case the new one replaced it. Says
    // whether that sign-in still works.
    let restore = || match &old {
        Some((current, Some(old))) => {
            vault
                .load(current.store, &current.server)
                .ok()
                .flatten()
                .as_ref()
                == Some(old)
                || vault.put(current.store, old, &current.server).is_ok()
        }
        _ => false,
    };
    let still_works = |restored: bool| {
        if restored {
            "; the previous sign-in still works"
        } else {
            ""
        }
    };
    let store = match vault.save(&secret, &server) {
        Ok(store) => store,
        Err(error) => {
            revoke_new();
            return Err(Error::failed(format!(
                "Couldn't store the new credential, so thencee signed it out again{}. {}",
                still_works(restore()),
                error.message
            )));
        }
    };
    // The settings name the server the stored credential is for, so they're
    // saved at once: a slow or interrupted revoke below never leaves the new
    // credential paired with the old server.
    let grant = granted["grant"].clone();
    config.session = Some(Session {
        server: server.clone(),
        account_id: account.clone(),
        display_name: None,
        credential_id: granted["credentialId"].as_str().map(str::to_owned),
        expires_at: expires_at.clone(),
        grant: grant.clone(),
        label: label.filter(|label| !label.is_empty()),
        store,
        signed_in_at: now(),
        checked_at: Some(now()),
    });
    if let Err(error) = config::save(&config) {
        revoke_new();
        return Err(Error::failed(format!(
            "Couldn't save thencee's settings, so thencee signed the new sign-in out again{}. {}",
            still_works(restore()),
            error.message
        )));
    }
    if let Some((current, old)) = old {
        let problem = match old {
            None => Some(
                "Couldn't read the previous sign-in's credential, so thencee couldn't revoke it",
            ),
            Some(old) => {
                // A slow server can keep this waiting, so it says why. As in
                // `fail`, a closed stderr isn't worth a panic.
                let _ = writeln!(
                    std::io::stderr().lock(),
                    "Signing out the previous sign-in on {}…",
                    current.server
                );
                let revoked = Api::new(&current.server, Some(&old))
                    .ok()
                    .and_then(|api| api.send(Method::DELETE, "/v2/cli/credential", None).ok());
                (!revoked.is_some_and(|reply| reply.status < 300 || reply.status == 401))
                    .then_some("Couldn't revoke the previous sign-in")
            }
        };
        if let Some(problem) = problem {
            warnings.push(format!(
                "{problem} on {}. It stays valid until {} unless you sign it out in {}.",
                current.server,
                describe_expiry(&current.expires_at),
                connections_page(&current.server)
            ));
        }
    }
    let display_name = signed_in
        .get("/v2/profile")
        .ok()
        .and_then(|profile| profile["displayName"].as_str().map(str::to_owned));
    // The name only labels the account, so failing to save it doesn't undo
    // a sign-in that worked.
    if let (Some(session), Some(_)) = (config.session.as_mut(), &display_name) {
        session.display_name = display_name.clone();
        if let Err(error) = config::save(&config) {
            warnings.push(format!(
                "Couldn't save your name to thencee's settings, so `thencee status` shows only your account ID: {}",
                error.message
            ));
        }
    }
    if credentials::token_variable_set() {
        warnings.push(format!(
            "{} is set, so thencee keeps using it instead of this sign-in until you unset it.",
            credentials::TOKEN_VARIABLE
        ));
    }

    let who = display_name
        .as_deref()
        .map(|name| format!("{} ({account})", one_line(name)))
        .unwrap_or_else(|| format!("account {account}"));
    let mut text = format!(
        "Signed in to {server} as {who}.\nAccess: {}.\nExpires {}. thencee doesn't renew it; ask your assistant for a new ticket before then.\nThe credential is stored in {}.\n",
        describe_grant(&grant),
        describe_expiry(&expires_at),
        store.describe()
    );
    for warning in &warnings {
        text.push_str(&format!("Note: {warning}\n"));
    }
    Ok(Output::new(
        text,
        json!({
            "server": server,
            "accountId": account,
            "displayName": display_name,
            "credentialId": granted["credentialId"],
            "expiresAt": expires_at,
            "grant": grant,
            "store": store,
            "warnings": warnings,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::platform_of;

    #[test]
    fn platforms_use_the_services_names() {
        assert_eq!(platform_of("macos"), Some("macos"));
        assert_eq!(platform_of("linux"), Some("linux"));
        assert_eq!(platform_of("windows"), Some("windows"));
        for other in [
            "freebsd", "openbsd", "netbsd", "ios", "android", "illumos", "",
        ] {
            assert_eq!(platform_of(other), None, "{other}");
        }
        // Every system thencee is built for has one.
        assert!(super::platform().is_some());
    }
}
