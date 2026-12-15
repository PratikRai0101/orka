use super::{connections_page, describe_expiry, Output};
use crate::api::{self, Api};
use crate::config;
use crate::credentials::{self, Vault};
use crate::error::Result;
use reqwest::Method;
use serde_json::json;

pub fn logout() -> Result<Output> {
    let mut config = config::load()?;
    let token_set = credentials::token_variable_set();
    let token_server =
        credentials::server_variable()?.unwrap_or_else(|| config::DEFAULT_SERVER.into());
    let token_note = format!(
        "{} is set; thencee doesn't revoke it. Unset it to stop using it, or sign it out in {}.",
        credentials::TOKEN_VARIABLE,
        connections_page(&token_server)
    );
    let Some(session) = config.session.take() else {
        let mut text = String::from("thencee isn't signed in on this machine.\n");
        let mut warnings = Vec::new();
        if token_set {
            text.push_str(&format!("Note: {token_note}\n"));
            warnings.push(token_note);
        }
        return Ok(Output::new(
            text,
            json!({"signedOut":false,"revoked":false,"warnings":warnings}),
        ));
    };
    let keyring = credentials::system_keyring();
    let vault = Vault::new(keyring.as_ref());
    let mut warnings = Vec::new();
    let page = connections_page(&session.server);
    let stays = format!(
        "It stays valid until {} unless you sign it out in {page}.",
        describe_expiry(&session.expires_at)
    );
    // Whether the service revoked the credential now, and whether it had
    // already expired or been revoked.
    let (revoked, already) = match vault.stored(session.store) {
        Ok(Some((secret, Some(server)))) if server == session.server => {
            match Api::new(&session.server, Some(&secret))?.send(
                Method::DELETE,
                "/v2/cli/credential",
                None,
            ) {
                Ok(reply) if reply.status < 300 => (true, false),
                Ok(reply) if reply.status == 401 => (true, true),
                // While the server has turned thencee sign-in off, the
                // credential can only leave this machine.
                Ok(reply) if reply.body["code"] == "cli_login_unavailable" => {
                    warnings.push(format!(
                        "{} The credential was removed from this machine only. {stays}",
                        api::server_text(&reply.body)
                    ));
                    (false, false)
                }
                Ok(reply) => {
                    warnings.push(format!(
                        "{} refused to revoke the credential: {} {stays}",
                        session.server,
                        api::failure(reply.status, &reply.body).message
                    ));
                    (false, false)
                }
                Err((_, error)) => {
                    warnings.push(format!("{error} {stays}"));
                    (false, false)
                }
            }
        }
        // Stored for another server, as a sign-in interrupted before it saved
        // the settings leaves it. It never goes to this one, so neither
        // sign-in is revoked.
        Ok(Some((_, Some(stored)))) => {
            warnings.push(format!(
                "{} It was removed from this machine without being revoked; sign it out on {stored} if you no longer use it. The sign-in on {} stays valid until {} unless you sign it out in {page}.",
                credentials::elsewhere(&stored, &session.server),
                session.server,
                describe_expiry(&session.expires_at)
            ));
            (false, false)
        }
        // An earlier build stored it without its server, so it isn't sent.
        Ok(Some((_, None))) => {
            warnings.push(format!(
                "{}, so thencee couldn't revoke it and removed it from this machine only. {stays}",
                credentials::EARLIER
            ));
            (false, false)
        }
        Ok(None) => (false, false),
        Err(error) => {
            warnings.push(error.message);
            (false, false)
        }
    };
    warnings.extend(vault.delete()?);
    config::save(&config)?;
    if token_set {
        warnings.push(token_note);
    }
    let mut text = format!("Signed out of {}.\n", session.server);
    if already {
        text.push_str("The sign-in had already expired or been signed out.\n");
    } else if revoked {
        text.push_str("The credential was revoked.\n");
    }
    for warning in &warnings {
        text.push_str(&format!("Note: {warning}\n"));
    }
    Ok(Output::new(
        text,
        json!({"signedOut":true,"server":session.server,"revoked":revoked,"alreadySignedOut":already,"warnings":warnings}),
    ))
}
