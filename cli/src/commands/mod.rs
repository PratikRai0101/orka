//! The commands and what they share: output, times and the signed-in client.

mod approve;
mod daemon;
mod engine;
mod hook;
mod install;
mod join;
mod link;
mod login;
mod logout;
mod native_destination;
mod native_open;
mod only_me;
mod open;
mod pull;
mod share;
mod status;
mod sync;

pub use approve::approve;
pub use daemon::daemon;
pub use hook::hook;
pub use install::{install, uninstall};
pub use join::{is_invite, join};
pub use link::link;
pub use login::login;
pub use logout::logout;
pub use only_me::{only_me, OnlyMeAction};
pub use open::open;
pub use pull::pull;
pub use share::share;
pub use status::status;
pub use sync::{sync, SyncOptions};

use crate::api::Api;
use crate::config::{self, Config};
use crate::credentials::{self, Credential, Origin, SIGN_IN};
use crate::error::{Error, Result};
use crate::git;
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Value};
use std::path::PathBuf;

/// What a command prints: text for people, JSON for `--json`, and, when it
/// failed although it has a report to show, why.
pub struct Output {
    pub text: String,
    pub json: Value,
    /// Sets the exit code, and the `error` that `--json` adds.
    pub error: Option<Error>,
}

impl Output {
    pub fn new(text: impl Into<String>, json: Value) -> Self {
        Self {
            text: text.into(),
            json,
            error: None,
        }
    }

    pub fn failing(mut self, error: Error) -> Self {
        self.error = Some(error);
        self
    }
}

/// The server a link's origin names, checked as `config::server` checks it.
/// A fully qualified host's final dot goes, so `https://orka.example.com./`
/// names `https://orka.example.com`.
pub fn link_server(url: &reqwest::Url) -> Option<String> {
    let mut url = url.clone();
    if let Some(host) = url.host_str().and_then(|host| host.strip_suffix('.')) {
        let host = host.to_owned();
        url.set_host(Some(&host)).ok()?;
    }
    config::server(&url.origin().ascii_serialization()).ok()
}

/// A title or name someone else set, on one line: line breaks and tabs
/// become spaces, so it can't start a line of its own. Printing drops other
/// control and hidden characters.
pub fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect()
}

pub fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

pub fn parse_time(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

/// "8 Jan 2027 at 18:10 UTC", or the raw text if it isn't a time.
pub fn describe_date(text: &str) -> String {
    parse_time(text)
        .map(|time| time.format("%-d %b %Y at %H:%M UTC").to_string())
        .unwrap_or_else(|| text.to_owned())
}

/// "8 Jan 2027 at 18:10 UTC (in 30 days)", or the raw text if it isn't a time.
pub fn describe_expiry(expires_at: &str) -> String {
    match days_left(expires_at) {
        Some(days) => format!("{} ({})", describe_date(expires_at), in_days(days)),
        None => expires_at.to_owned(),
    }
}

/// "in 3 days", "in less than a day" or "expired", for `days_left`.
pub fn in_days(days: i64) -> String {
    match days {
        ..=0 => "expired".into(),
        1 => "in less than a day".into(),
        days => format!("in {days} days"),
    }
}

/// Days left before `expires_at`, rounded up so a fresh 30-day sign-in has
/// 30 and its last day has 1; -1 once it has passed.
pub fn days_left(expires_at: &str) -> Option<i64> {
    parse_time(expires_at).map(|time| {
        let seconds = (time - Utc::now()).num_seconds();
        if seconds <= 0 {
            -1
        } else {
            (seconds + 86_399) / 86_400
        }
    })
}

/// Where you sign out a thencee sign-in yourself: the Dashboard for Orka
/// Cloud, or the server's own page.
pub fn connections_page(server: &str) -> &'static str {
    if config::is_cloud(server) {
        "Orka Dashboard under Account → Cloud connections"
    } else {
        "your server's connections page"
    }
}

/// Whether the grant can save changes. `None` when there is no grant to read.
pub fn writable(grant: &Value) -> Option<bool> {
    grant["write"].as_bool()
}

/// The service's grant, `{connectionId, clientName, projectIds, personal,
/// kinds, write}`, in words: read-only or not, its projects, the kinds of
/// items, and whether Only me items are included.
pub fn describe_grant(grant: &Value) -> String {
    let mut parts = vec![match writable(grant) {
        Some(true) => "read and write".to_owned(),
        Some(false) => "read-only".to_owned(),
        None => "as granted by your Hosted MCP connection".to_owned(),
    }];
    if let Some(projects) = grant["projectIds"].as_array() {
        let count = projects.len();
        parts.push(format!(
            "{count} project{}",
            if count == 1 { "" } else { "s" }
        ));
    }
    if let Some(kinds) = grant["kinds"].as_array() {
        let names: Vec<&str> = kinds
            .iter()
            .filter_map(Value::as_str)
            .map(|kind| match kind {
                "plan" => "plans",
                "skill" => "skills",
                "session" => "sessions",
                other => other,
            })
            .collect();
        parts.push(match names.as_slice() {
            [] => "no items".to_owned(),
            [one] => (*one).to_owned(),
            [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
        });
    }
    match grant["personal"].as_bool() {
        Some(true) => parts.push("Only me items included".into()),
        Some(false) => parts.push("no Only me items".into()),
        None => {}
    }
    parts.join("; ")
}

/// A credential ready to call the service, with what thencee knows about it.
pub struct Signed {
    pub credential: Credential,
    pub api: Api,
    pub config: Config,
    /// From the stored sign-in, or from the server for `THENCEE_TOKEN`.
    pub account: Option<String>,
    pub grant: Value,
}

impl Signed {
    /// Loads the credential and refuses a stored sign-in that has expired.
    /// `linked` is the server the checkout at hand is linked on, if any.
    pub fn load(linked: Option<&str>) -> Result<Self> {
        let config = config::load()?;
        let keyring = credentials::system_keyring();
        let credential = credentials::require(&config, keyring.as_ref(), linked)?;
        Self::from_credential(config, credential)
    }

    pub fn load_saved(config: Config, interactive: bool) -> Result<Self> {
        let credential = credentials::require_saved(&config, interactive)?;
        Self::from_credential(config, credential)
    }

    fn from_credential(config: Config, credential: Credential) -> Result<Self> {
        let api = Api::new(&credential.server, Some(&credential.secret))?;
        let (account, grant) = match (&config.session, credential.origin) {
            (Some(session), Origin::Stored(_)) => {
                if days_left(&session.expires_at).is_some_and(|days| days < 0) {
                    return Err(Error::sign_in(format!(
                        "Your thencee sign-in expired on {}. {SIGN_IN}",
                        describe_date(&session.expires_at)
                    )));
                }
                (Some(session.account_id.clone()), session.grant.clone())
            }
            _ => (None, Value::Null),
        };
        Ok(Self {
            credential,
            api,
            config,
            account,
            grant,
        })
    }

    /// Asks the server for the live grant; fills in the account and grant for
    /// `THENCEE_TOKEN`.
    pub fn refresh(&mut self) -> Result<Value> {
        let reply = self
            .api
            .send(reqwest::Method::GET, "/v2/cli/credential", None)
            .map_err(|(_, error)| error)?;
        if let Some(session) = self.saved_session() {
            crate::hook_context::observe(session, None, &reply)?;
        }
        if !(200..300).contains(&reply.status) {
            return Err(crate::api::failure(reply.status, &reply.body));
        }
        let live = reply.body;
        if let Some(account) = live["accountId"].as_str() {
            self.account = Some(account.to_owned());
        }
        if !live["grant"].is_null() {
            self.grant = live["grant"].clone();
        }
        Ok(live)
    }

    pub(super) fn saved_session(&self) -> Option<&config::Session> {
        self.config
            .session
            .as_ref()
            .filter(|_| matches!(self.credential.origin, Origin::Stored(_)))
    }

    /// The account, asking the server when only `THENCEE_TOKEN` is known.
    pub fn account(&mut self) -> Result<Option<String>> {
        if self.account.is_none() {
            self.refresh()?;
        }
        Ok(self.account.clone())
    }

    /// This machine's device ID for the signed-in account.
    pub fn device(&mut self) -> Result<String> {
        let account = self.account()?.unwrap_or_default();
        config::update(|config| {
            let known = config.devices.len();
            let device = config.device(&self.credential.server, &account);
            (device, config.devices.len() != known)
        })
    }
}

/// The server the checkout around the current folder is linked on. Outside a
/// checkout there is none.
pub fn linked_here() -> Result<Option<String>> {
    match current_checkout() {
        Ok(root) => Ok(config::link_for(&root)?.map(|link| link.server)),
        Err(_) => Ok(None),
    }
}

/// The Git checkout around the current folder, refusing folders that are too broad.
pub fn current_checkout() -> Result<PathBuf> {
    let folder = std::env::current_dir()
        .map_err(|error| Error::failed(format!("Can't read the current folder: {error}")))?;
    checkout_of(&folder)
}

pub fn checkout_of(folder: &std::path::Path) -> Result<PathBuf> {
    let home = git::canonical_home();
    // The search stops below the home folder, as the app's does. When the
    // home folder or one above it is a Git repository, that is the reason.
    let root = match git::checkout_root(folder, home.as_deref())? {
        Some(root) => root,
        None => git::checkout_root(folder, None)?.ok_or_else(|| {
            Error::failed("This folder isn't inside a Git checkout. Run thencee from a checkout.")
        })?,
    };
    if let Some(reason) = git::too_broad(&root, home.as_deref()) {
        return Err(Error::failed(format!(
            "thencee won't use {} for a project. {reason}",
            crate::paths::display(&root)
        )));
    }
    Ok(root)
}

/// The project rows this sign-in may use.
pub fn projects(api: &Api) -> Result<Vec<Value>> {
    let projects = api.get("/v2/projects")?;
    Ok(projects
        .as_array()
        .ok_or("The server returned an invalid project list")?
        .iter()
        .filter(|project| crate::sources::available(project))
        .cloned()
        .collect())
}

/// How an error names the project given as `id`: by its ID, unless that may
/// hold a secret, as a token pasted in its place would.
pub fn project_named(id: &str) -> String {
    if crate::error::may_hold_secret(id) {
        "That project".to_owned()
    } else {
        format!("Project {id}")
    }
}

pub fn project_summary(project: &Value) -> Value {
    json!({"id":project["id"],"name":project["name"]})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orka_cloud_sign_ins_are_signed_out_in_the_dashboard() {
        for server in [config::DEFAULT_SERVER, "https://api.tryorka.ai"] {
            assert_eq!(
                connections_page(server),
                "Orka Dashboard under Account → Cloud connections"
            );
        }
        assert_eq!(
            connections_page("https://self-hosted.example"),
            "your server's connections page"
        );
    }

    #[test]
    fn grants_are_described() {
        let fixture: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/cli-login.json")).unwrap();
        assert_eq!(
            describe_grant(&fixture["loginResponse"]["grant"]),
            "read-only; 2 projects; memory, instructions, plans and skills; Only me items included"
        );
        assert_eq!(
            describe_grant(&fixture["credentialStatus"]["grant"]),
            "read-only; 1 project; memory, instructions and plans; no Only me items"
        );
        assert_eq!(
            describe_grant(
                &json!({"write":true,"projectIds":[],"kinds":["skill"],"personal":false})
            ),
            "read and write; 0 projects; skills; no Only me items"
        );
        assert_eq!(writable(&Value::Null), None);
    }

    #[test]
    fn expiry_is_readable() {
        let later = |hours: i64| (Utc::now() + chrono::Duration::hours(hours)).to_rfc3339();
        // A fresh 30-day sign-in, a moment later.
        let fresh =
            (Utc::now() + chrono::Duration::days(30) - chrono::Duration::seconds(5)).to_rfc3339();
        assert!(describe_expiry(&fresh).ends_with("(in 30 days)"));
        assert_eq!(days_left(&fresh), Some(30));
        assert!(describe_expiry(&later(49)).ends_with("(in 3 days)"));
        assert!(describe_expiry(&later(5)).ends_with("(in less than a day)"));
        assert_eq!(days_left(&later(5)), Some(1));
        assert!(describe_expiry(&later(-1)).ends_with("(expired)"));
        assert_eq!(days_left(&later(-1)), Some(-1));
        assert_eq!(describe_expiry("soon"), "soon");
        assert_eq!(
            describe_date("2026-12-01T00:00:00Z"),
            "1 Dec 2026 at 00:00 UTC"
        );
    }
}
