//! Non-secret state in `~/.thencee`: the sign-in in `config.json` and the
//! linked checkouts in `links.json`. The credential itself never goes here.

use crate::error::{self, Error, Result};
use crate::paths;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// The managed service, as the desktop app's account settings use it.
pub const DEFAULT_SERVER: &str = "https://api.thencee.com";

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<Session>,
    /// This machine's device ID for each server and account, kept across
    /// sign-ins so the account sees one device for it.
    #[serde(default)]
    pub devices: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub server: String,
    pub account_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_id: Option<String>,
    pub expires_at: String,
    #[serde(default)]
    pub grant: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub store: Store,
    pub signed_in_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<String>,
}

impl Session {
    pub fn same_sign_in(&self, other: &Self) -> bool {
        self.server == other.server
            && self.account_id == other.account_id
            && self.credential_id == other.credential_id
            && self.signed_in_at == other.signed_in_at
            && self.store == other.store
    }

    pub fn matches_confirmation(&self, credential: &Value) -> bool {
        credential["accountId"] == self.account_id
            && credential["credentialId"].as_str().is_none_or(|id| {
                self.credential_id
                    .as_deref()
                    .is_none_or(|stored| stored == id)
            })
    }
}

/// Where the credential is kept.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Store {
    Keychain,
    File,
}

impl Store {
    pub fn describe(self) -> String {
        match self {
            Store::Keychain => "the system keychain".into(),
            Store::File => match credentials_path() {
                Ok(path) => format!("{} (readable only by you)", paths::display(&path)),
                Err(_) => "an owner-only file".into(),
            },
        }
    }
}

fn config_path() -> Result<PathBuf> {
    Ok(paths::state_root()?.join("config.json"))
}

pub fn credentials_path() -> Result<PathBuf> {
    Ok(paths::state_root()?.join("credentials.json"))
}

fn links_path() -> Result<PathBuf> {
    Ok(paths::state_root()?.join("links.json"))
}

pub fn load() -> Result<Config> {
    Ok(paths::read_json(&config_path()?)?.unwrap_or_default())
}

pub fn save(config: &Config) -> Result<()> {
    let _lock = hold_config()?;
    paths::write_json(&config_path()?, config)
}

pub fn update<T>(change: impl FnOnce(&mut Config) -> (T, bool)) -> Result<T> {
    let _lock = hold_config()?;
    let mut config = load()?;
    let (value, changed) = change(&mut config);
    if changed {
        paths::write_json(&config_path()?, &config)?;
    }
    Ok(value)
}

fn hold_config() -> Result<crate::exclude::Lock> {
    let root = paths::state_root()?;
    paths::private_dir(&root)?;
    crate::exclude::Lock::on(
        &root.join("config.lock"),
        crate::exclude::WAIT,
        false,
        "Another command is updating thencee's sign-in settings",
    )?
    .ok_or_else(|| {
        Error::failed("Thencee's sign-in settings need a file system that supports locking.")
    })
}

impl Config {
    /// The device ID for this server and account, created on first use.
    pub fn device(&mut self, server: &str, account: &str) -> String {
        self.devices
            .entry(format!("{server} {account}"))
            .or_insert_with(|| uuid::Uuid::new_v4().to_string())
            .clone()
    }
}

/// Checks a server origin the way the desktop app's `db::validate_url` does
/// and drops a trailing slash.
pub fn server(raw: &str) -> Result<String> {
    let invalid = || {
        let address = if error::may_hold_secret(raw) {
            "That"
        } else {
            raw
        };
        Error::usage(format!(
            "{address} isn't a valid server address. Use an https:// address, such as {DEFAULT_SERVER}."
        ))
    };
    let url = reqwest::Url::parse(raw.trim()).map_err(|_| invalid())?;
    if url.scheme() != "https"
        && !(url.scheme() == "http" && matches!(url.host_str(), Some("127.0.0.1" | "localhost")))
    {
        return Err(Error::usage(
            "Use an https:// server address. Plain http is only allowed for localhost.",
        ));
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid());
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

/// Whether `server` is Orka Cloud, at its address or its former one, as the
/// desktop app's `db::is_managed_origin` decides. Sign-ins and checkouts saved
/// on the former address keep it.
pub fn is_cloud(server: &str) -> bool {
    matches!(server, DEFAULT_SERVER | "https://api.tryorka.ai")
}

/// Whether two servers are one service: the same address, or Orka Cloud at
/// either of its addresses.
pub fn same_service(left: &str, right: &str) -> bool {
    left == right || (is_cloud(left) && is_cloud(right))
}

/// One checkout bound to a project.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    pub root: String,
    pub server: String,
    /// Unknown only when `THENCEE_TOKEN` signed in and the server didn't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    pub project_id: String,
    pub project_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_name: Option<String>,
    /// Older links have only a path and need explicit confirmation before a
    /// background worker can start writing into them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout_binding: Option<CheckoutBinding>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remote_mismatch: bool,
    pub linked_at: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutBinding {
    pub fingerprint: String,
    pub primary_remote: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
struct Links {
    #[serde(default)]
    links: Vec<Link>,
}

pub fn links() -> Result<Vec<Link>> {
    Ok(paths::read_json::<Links>(&links_path()?)?
        .unwrap_or_default()
        .links)
}

pub fn link_for(root: &Path) -> Result<Option<Link>> {
    let root = root.to_string_lossy();
    Ok(links()?.into_iter().find(|link| link.root == root))
}

/// Records `link`, replacing any earlier link for the same checkout.
pub fn save_link(link: Link) -> Result<()> {
    let root = paths::state_root()?;
    paths::private_dir(&root)?;
    let _lock = crate::exclude::Lock::on(
        &root.join("links.lock"),
        crate::exclude::WAIT,
        false,
        "Another command is saving a thencee link",
    )?
    .ok_or("Linked checkout settings need a file system that supports locking.")?;
    let mut links = links()?;
    links.retain(|existing| existing.root != link.root);
    links.push(link);
    links.sort_by(|a, b| a.root.cmp(&b.root));
    paths::write_json(&links_path()?, &Links { links })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_follow_the_app_rules() {
        assert_eq!(
            server("https://api.tryorka.ai/").unwrap(),
            "https://api.tryorka.ai"
        );
        assert_eq!(
            server("https://orka.example.com/base/").unwrap(),
            "https://orka.example.com/base"
        );
        assert_eq!(
            server("http://127.0.0.1:8080").unwrap(),
            "http://127.0.0.1:8080"
        );
        for bad in [
            "http://example.com",
            "https://user:pass@example.com",
            "https://example.com/?a=1",
            "https://example.com/#x",
            "not a url",
        ] {
            assert_eq!(
                server(bad).unwrap_err().kind,
                crate::error::Kind::Usage,
                "{bad}"
            );
        }
    }

    #[test]
    fn orka_cloud_is_one_service_at_either_address() {
        const FORMER: &str = "https://api.tryorka.ai";
        const OTHER: &str = "https://orka.example.com";
        assert!(is_cloud(DEFAULT_SERVER) && is_cloud(FORMER));
        assert!(!is_cloud(OTHER) && !is_cloud("https://app.thencee.com"));
        assert!(same_service(FORMER, DEFAULT_SERVER));
        assert!(same_service(OTHER, OTHER));
        assert!(!same_service(OTHER, DEFAULT_SERVER) && !same_service(FORMER, OTHER));
    }

    #[test]
    fn bad_servers_are_repeated_only_without_secrets() {
        const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef";
        assert_eq!(
            server("api.tryorka.ai").unwrap_err().message,
            "api.tryorka.ai isn't a valid server address. Use an https:// address, such as https://api.thencee.com."
        );
        for bad in [
            "https://user:secret@example.com".to_owned(),
            format!("https://dashboard.tryorka.ai/join/{TOKEN}#"),
            format!("https://example.com/?key={TOKEN}"),
            TOKEN.to_owned(),
        ] {
            let message = server(&bad).unwrap_err().message;
            assert_eq!(
                message,
                "That isn't a valid server address. Use an https:// address, such as https://api.thencee.com.",
                "{bad}"
            );
        }
    }

    #[test]
    fn devices_are_kept_per_server_and_account() {
        let mut config = Config::default();
        let first = config.device("https://a", "one");
        assert_eq!(config.device("https://a", "one"), first);
        assert_ne!(config.device("https://a", "two"), first);
        assert_ne!(config.device("https://b", "one"), first);
    }

    #[test]
    fn sessions_round_trip_without_secrets() {
        let session = Session {
            server: DEFAULT_SERVER.into(),
            account_id: "acct".into(),
            display_name: None,
            credential_id: Some("cred".into()),
            expires_at: "2027-01-08T18:10:00Z".into(),
            grant: serde_json::json!({"write":false}),
            label: None,
            store: Store::File,
            signed_in_at: "2026-12-09T18:10:00Z".into(),
            checked_at: None,
        };
        let config = Config {
            session: Some(session),
            devices: BTreeMap::new(),
        };
        let text = serde_json::to_string(&config).unwrap();
        assert!(text.contains("\"store\":\"file\""));
        assert!(!text.contains("thencee_cli_"));
        let back: Config = serde_json::from_str(&text).unwrap();
        assert_eq!(back.session.unwrap().credential_id.as_deref(), Some("cred"));
    }
}
