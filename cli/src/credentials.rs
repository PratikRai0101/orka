//! The thencee credential: kept in the system keychain when one is usable,
//! otherwise in `~/.thencee/credentials.json`, readable only by its owner.
//! `THENCEE_TOKEN` overrides both. Nothing here prints or logs the secret.

use crate::config::{self, Config, Store};
use crate::error::{Error, Result};
use crate::paths;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::io::{self, Write};
use std::sync::Once;

pub const TOKEN_VARIABLE: &str = "THENCEE_TOKEN";
pub const SERVER_VARIABLE: &str = "THENCEE_SERVER";
const CREDENTIAL_PREFIX: &str = "thencee_cli_";
const TICKET_PREFIX: &str = "thencee_ticket_";

pub const SIGN_IN: &str =
    "Ask your assistant for a thencee sign-in ticket, then run `thencee login --ticket <ticket>`.";

/// A credential that never shows up in output, logs or debug text.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Secret(redacted)")
    }
}

/// A prefix followed by 32 random bytes in unpadded base64url.
fn token_shaped(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(|rest| {
        rest.len() == 43
            && rest
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    })
}

pub fn is_credential(value: &str) -> bool {
    token_shaped(value, CREDENTIAL_PREFIX)
}

pub fn is_ticket(value: &str) -> bool {
    token_shaped(value, TICKET_PREFIX)
}

/// A place the operating system keeps secrets.
pub trait Keyring {
    fn get(&self) -> std::result::Result<Option<String>, String>;
    fn get_quietly(&self) -> std::result::Result<Option<String>, String> {
        self.get()
    }
    fn set(&self, secret: &str) -> std::result::Result<(), String>;
    fn delete(&self) -> std::result::Result<(), String>;
}

/// The system keychain: macOS Keychain, Windows Credential Manager or the
/// Secret Service on Linux.
pub struct SystemKeyring;

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
impl SystemKeyring {
    fn entry() -> std::result::Result<keyring::Entry, String> {
        keyring::Entry::new("thencee", "cli").map_err(|error| error.to_string())
    }

    /// Secret Service calls can wait on a locked or missing D-Bus service, so
    /// Linux gives up after a few seconds and uses the file instead.
    fn call<T: Send + 'static>(
        work: impl FnOnce(keyring::Entry) -> std::result::Result<T, String> + Send + 'static,
    ) -> std::result::Result<T, String> {
        let entry = Self::entry()?;
        if !cfg!(target_os = "linux") {
            return work(entry);
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(work(entry));
        });
        receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .map_err(|_| "The Secret Service didn't answer".to_owned())?
    }
}

/// Why a keychain read failed when the keychain had to ask first.
const CANT_ASK: &str = "the keychain is locked or wants your permission, and macOS can't ask for it in this session, for example over SSH. Run a thencee command once in a desktop session and choose Always Allow, or set THENCEE_TOKEN to use a credential without the keychain.";

/// What a keychain read found.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn found(read: keyring::Result<String>) -> std::result::Result<Option<String>, String> {
    match read {
        Ok(secret) => Ok(Some(secret)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) if cant_ask(&error) => Err(CANT_ASK.into()),
        Err(error) => Err(error.to_string()),
    }
}

/// macOS asks before an app it doesn't trust for the item reads it, which
/// includes a thencee update with another signature, and asks to unlock a
/// locked keychain. Without a desktop session it refuses instead, with
/// errSecInteractionNotAllowed.
#[cfg(target_os = "macos")]
fn cant_ask(error: &keyring::Error) -> bool {
    matches!(error, keyring::Error::PlatformFailure(inner)
        if inner
            .downcast_ref::<security_framework::base::Error>()
            .is_some_and(|inner| inner.code() == -25308))
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn cant_ask(_: &keyring::Error) -> bool {
    false
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
impl Keyring for SystemKeyring {
    fn get(&self) -> std::result::Result<Option<String>, String> {
        Self::call(|entry| found(entry.get_password()))
    }

    #[cfg(target_os = "macos")]
    fn get_quietly(&self) -> std::result::Result<Option<String>, String> {
        use security_framework::os::macos::keychain::SecKeychain;
        let _interaction = SecKeychain::disable_user_interaction().map_err(|e| e.to_string())?;
        self.get()
    }

    #[cfg(target_os = "linux")]
    fn get_quietly(&self) -> std::result::Result<Option<String>, String> {
        use secret_service::{blocking::SecretService, EncryptionType};
        Self::call(|_| {
            // keyring's regular read unlocks items and can open a prompt.
            let service = SecretService::connect(EncryptionType::Dh).map_err(|e| e.to_string())?;
            let matches = service
                .search_items(
                    [
                        ("service", "thencee"),
                        ("username", "cli"),
                        ("target", "default"),
                    ]
                    .into(),
                )
                .map_err(|e| e.to_string())?;
            if !matches.locked.is_empty() {
                return Err("The thencee credential is locked.".into());
            }
            match matches.unlocked.as_slice() {
                [] => Ok(None),
                [item] => String::from_utf8(item.get_secret().map_err(|e| e.to_string())?)
                    .map(Some)
                    .map_err(|_| "The thencee credential is unreadable.".into()),
                _ => Err("Multiple thencee credentials were found.".into()),
            }
        })
    }

    fn set(&self, secret: &str) -> std::result::Result<(), String> {
        let secret = secret.to_owned();
        Self::call(move |entry| {
            entry
                .set_password(&secret)
                .map_err(|error| error.to_string())
        })
    }

    fn delete(&self) -> std::result::Result<(), String> {
        Self::call(|entry| match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error.to_string()),
        })
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
impl Keyring for SystemKeyring {
    fn get(&self) -> std::result::Result<Option<String>, String> {
        Ok(None)
    }

    fn set(&self, _: &str) -> std::result::Result<(), String> {
        Err("No system keychain on this platform".into())
    }

    fn delete(&self) -> std::result::Result<(), String> {
        Ok(())
    }
}

/// Used under `THENCEE_TEST_HOME`, so tests never touch the real keychain.
struct NoKeyring;

impl Keyring for NoKeyring {
    fn get(&self) -> std::result::Result<Option<String>, String> {
        Ok(None)
    }

    fn set(&self, _: &str) -> std::result::Result<(), String> {
        Err("The keychain is off for tests".into())
    }

    fn delete(&self) -> std::result::Result<(), String> {
        Ok(())
    }
}

pub fn system_keyring() -> Box<dyn Keyring> {
    if paths::test_home().is_some() {
        Box::new(NoKeyring)
    } else {
        Box::new(SystemKeyring)
    }
}

/// Why a credential stored for another server than the settings name wasn't
/// sent.
pub fn elsewhere(stored: &str, server: &str) -> String {
    format!("The stored thencee credential is for {stored}, but thencee's settings name {server}, so thencee didn't send it.")
}

/// A credential that an earlier build stored, without its server, which
/// thencee never sends.
pub const EARLIER: &str = "The stored thencee credential is from an earlier thencee, which didn't store the server it is for";

/// The credential as stored, with the server it is for. The two are kept
/// together, so a sign-in interrupted between storing its credential and
/// saving the settings can't pair the credential with another server.
#[derive(Deserialize, Serialize)]
struct Stored {
    credential: String,
    /// Empty in what earlier builds stored.
    #[serde(default)]
    server: String,
}

/// Saves and loads the credential in a keychain or, failing that, the file.
pub struct Vault<'a> {
    keyring: &'a dyn Keyring,
}

impl<'a> Vault<'a> {
    pub fn new(keyring: &'a dyn Keyring) -> Self {
        Self { keyring }
    }

    /// Stores the secret for `server` and says where. The file is only used
    /// when the keychain refuses, and is removed once the keychain holds the
    /// secret.
    pub fn save(&self, secret: &Secret, server: &str) -> Result<Store> {
        if self.put(Store::Keychain, secret, server).is_ok() {
            paths::remove_file(&config::credentials_path()?)?;
            return Ok(Store::Keychain);
        }
        self.put(Store::File, secret, server)?;
        Ok(Store::File)
    }

    /// Stores the secret for `server` in `store` only.
    pub fn put(&self, store: Store, secret: &Secret, server: &str) -> Result<()> {
        let stored = Stored {
            credential: secret.expose().to_owned(),
            server: server.to_owned(),
        };
        match store {
            Store::Keychain => {
                let text = serde_json::to_string(&stored).map_err(|error| error.to_string())?;
                Ok(self.keyring.set(&text)?)
            }
            Store::File => paths::write_json(&config::credentials_path()?, &stored),
        }
    }

    /// The credential stored for `server`. One stored for another server, or
    /// by an earlier build that didn't store its server, is refused, so it is
    /// never sent to a server it wasn't made for.
    pub fn load(&self, store: Store, server: &str) -> Result<Option<Secret>> {
        self.load_with(store, server, true)
    }

    fn load_with(&self, store: Store, server: &str, interactive: bool) -> Result<Option<Secret>> {
        match self.stored_with(store, interactive)? {
            Some((_, None)) => Err(Error::sign_in(format!(
                "{EARLIER}, so thencee didn't send it. Sign in again. {SIGN_IN}"
            ))),
            Some((_, Some(stored))) if stored != server => Err(Error::sign_in(format!(
                "{} {SIGN_IN}",
                elsewhere(&stored, server)
            ))),
            found => Ok(found.map(|(secret, _)| secret)),
        }
    }

    /// The credential in `store`, with the server it is for: `None` for one
    /// an earlier build stored.
    pub fn stored(&self, store: Store) -> Result<Option<(Secret, Option<String>)>> {
        self.stored_with(store, true)
    }

    fn stored_with(
        &self,
        store: Store,
        interactive: bool,
    ) -> Result<Option<(Secret, Option<String>)>> {
        let stored = match store {
            Store::Keychain => (if interactive {
                self.keyring.get()
            } else {
                self.keyring.get_quietly()
            })
            .map_err(|error| {
                Error::failed(format!(
                    "Can't read the thencee credential from the system keychain: {error}"
                ))
            })?
            .map(|text| {
                // Earlier builds kept the credential alone.
                serde_json::from_str::<Stored>(&text).unwrap_or(Stored {
                    credential: text,
                    server: String::new(),
                })
            }),
            Store::File => paths::read_json::<Stored>(&config::credentials_path()?)?,
        };
        Ok(stored
            .filter(|stored| is_credential(&stored.credential))
            .map(|stored| {
                let server = Some(stored.server).filter(|server| !server.is_empty());
                (Secret(stored.credential), server)
            }))
    }

    /// Removes the secret from both places. Returns a warning when the
    /// keychain couldn't be cleared.
    pub fn delete(&self) -> Result<Option<String>> {
        paths::remove_file(&config::credentials_path()?)?;
        Ok(self.keyring.delete().err().map(|error| {
            format!("Couldn't remove the credential from the system keychain: {error}")
        }))
    }
}

/// Where the credential in use came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Stored(Store),
    Environment,
}

impl Origin {
    pub fn describe(self) -> String {
        match self {
            Origin::Stored(store) => store.describe(),
            Origin::Environment => TOKEN_VARIABLE.into(),
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Origin::Stored(Store::Keychain) => "keychain",
            Origin::Stored(Store::File) => "file",
            Origin::Environment => "environment",
        }
    }
}

/// The credential thencee signs requests with.
#[derive(Debug)]
pub struct Credential {
    pub secret: Secret,
    pub server: String,
    pub origin: Origin,
}

fn variable(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// The server named by `THENCEE_SERVER`, if set. A bad one is named, so it
/// doesn't read as a bad link or option, and its value isn't repeated, since
/// it may hold a secret.
pub fn server_variable() -> Result<Option<String>> {
    variable(SERVER_VARIABLE)
        .map(|raw| {
            config::server(&raw).map_err(|_| {
                Error::usage(format!(
                    "{SERVER_VARIABLE} isn't a valid server address. Set it to an https:// address, such as {}.",
                    config::DEFAULT_SERVER
                ))
            })
        })
        .transpose()
}

pub fn token_variable_set() -> bool {
    variable(TOKEN_VARIABLE).is_some()
}

/// The credential to use: `THENCEE_TOKEN` first, then the stored sign-in.
/// `linked` is the server the checkout at hand is linked on, if any.
pub fn current(
    config: &Config,
    keyring: &dyn Keyring,
    linked: Option<&str>,
) -> Result<Option<Credential>> {
    if let Some(token) = variable(TOKEN_VARIABLE) {
        if !is_credential(&token) {
            return Err(Error::sign_in(format!(
                "{TOKEN_VARIABLE} doesn't hold a thencee credential, which is {CREDENTIAL_PREFIX} followed by 43 letters, digits, dashes or underscores. Check that the whole credential was copied."
            )));
        }
        // Without THENCEE_SERVER the token's server is unknown. Orka Cloud is
        // the default only when nothing here points elsewhere: a credential
        // for a self-hosted server isn't sent to Orka Cloud when this machine
        // is signed in there or the checkout is linked there, nor one for
        // Orka Cloud to a self-hosted server.
        let elsewhere = |server: &str| !config::is_cloud(server);
        let session_server = config
            .session
            .as_ref()
            .map(|session| session.server.as_str());
        let server = match server_variable()? {
            Some(server) => server,
            None if session_server.is_some_and(elsewhere) => {
                return Err(Error::usage(format!(
                    "{TOKEN_VARIABLE} is set without {SERVER_VARIABLE}, and this machine is signed in to another server. Set {SERVER_VARIABLE} to the server the credential is for."
                )))
            }
            None => match linked.filter(|server| elsewhere(server)) {
                Some(server) => {
                    return Err(Error::usage(format!(
                        "{TOKEN_VARIABLE} is set without {SERVER_VARIABLE}, and this checkout is linked on {server}. Set {SERVER_VARIABLE} to the server the credential is for."
                    )))
                }
                // Orka Cloud at the address the checkout, or else the
                // sign-in, uses, so the token matches what was saved there.
                None => match linked.or(session_server) {
                    Some(server) => server.to_owned(),
                    // Nothing here names a server, so say where the token goes.
                    None => {
                        cloud_note();
                        config::DEFAULT_SERVER.into()
                    }
                },
            },
        };
        return Ok(Some(Credential {
            secret: Secret(token),
            server,
            origin: Origin::Environment,
        }));
    }
    let Some(session) = &config.session else {
        return Ok(None);
    };
    Ok(Vault::new(keyring)
        .load(session.store, &session.server)?
        .map(|secret| Credential {
            secret,
            server: session.server.clone(),
            origin: Origin::Stored(session.store),
        }))
}

/// Says once that `THENCEE_TOKEN` goes to Orka Cloud, on stderr, so that
/// `--json` output stays as it is.
fn cloud_note() {
    static SAID: Once = Once::new();
    SAID.call_once(|| {
        let _ = writeln!(
            io::stderr(),
            "Using Orka Cloud. Set {SERVER_VARIABLE} for a self-hosted server."
        );
    });
}

/// Like `current`, but a missing credential is a sign-in error.
pub fn require(config: &Config, keyring: &dyn Keyring, linked: Option<&str>) -> Result<Credential> {
    match current(config, keyring, linked)? {
        Some(credential) => Ok(credential),
        None if config.session.is_some() => Err(Error::sign_in(format!(
            "The stored thencee credential is missing. {SIGN_IN}"
        ))),
        None => Err(Error::sign_in(format!(
            "thencee isn't signed in. {SIGN_IN}"
        ))),
    }
}

/// The signed-in user's credential only. Scheduled runs ignore shell overrides.
pub fn require_saved(config: &Config, interactive: bool) -> Result<Credential> {
    let session = config.session.as_ref().ok_or_else(|| {
        Error::sign_in(format!(
            "Background sync needs a saved thencee sign-in. {SIGN_IN}"
        ))
    })?;
    let keyring = system_keyring();
    let secret = Vault::new(keyring.as_ref())
        .load_with(session.store, &session.server, interactive)?
        .ok_or_else(|| {
            Error::sign_in(format!(
                "The saved thencee credential is missing. {SIGN_IN}"
            ))
        })?;
    Ok(Credential {
        secret,
        server: session.server.clone(),
        origin: Origin::Stored(session.store),
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A keyring that keeps the secret in memory, or refuses every call.
    pub struct FakeKeyring {
        pub secret: RefCell<Option<String>>,
        pub works: bool,
    }

    impl FakeKeyring {
        pub fn working() -> Self {
            Self {
                secret: RefCell::new(None),
                works: true,
            }
        }

        pub fn broken() -> Self {
            Self {
                secret: RefCell::new(None),
                works: false,
            }
        }
    }

    impl Keyring for FakeKeyring {
        fn get(&self) -> std::result::Result<Option<String>, String> {
            if !self.works {
                return Err("locked".into());
            }
            Ok(self.secret.borrow().clone())
        }

        fn set(&self, secret: &str) -> std::result::Result<(), String> {
            if !self.works {
                return Err("locked".into());
            }
            *self.secret.borrow_mut() = Some(secret.to_owned());
            Ok(())
        }

        fn delete(&self) -> std::result::Result<(), String> {
            if !self.works {
                return Err("locked".into());
            }
            *self.secret.borrow_mut() = None;
            Ok(())
        }
    }

    pub const CREDENTIAL: &str = "thencee_cli_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

    use crate::testing::with_home;

    /// Errors made up here, so no test touches the real keychain.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_keychain_that_cant_ask_says_so() {
        let failure = |code| {
            keyring::Error::PlatformFailure(Box::new(security_framework::base::Error::from_code(
                code,
            )))
        };
        let read = found(Err(failure(-25308))).unwrap_err();
        assert_eq!(read, CANT_ASK);
        let message = Vault::new(&Refusing(read))
            .load(Store::Keychain, SERVER)
            .unwrap_err()
            .message;
        assert!(
            message.starts_with("Can't read the thencee credential from the system keychain: the keychain is locked or wants your permission")
                && message.ends_with("or set THENCEE_TOKEN to use a credential without the keychain."),
            "{message}"
        );
        // Other failures keep the keychain's words.
        assert_ne!(found(Err(failure(-25293))).unwrap_err(), CANT_ASK);
        assert_eq!(found(Err(keyring::Error::NoEntry)), Ok(None));
    }

    #[cfg(target_os = "macos")]
    struct Refusing(String);

    #[cfg(target_os = "macos")]
    impl Keyring for Refusing {
        fn get(&self) -> std::result::Result<Option<String>, String> {
            Err(self.0.clone())
        }

        fn set(&self, _: &str) -> std::result::Result<(), String> {
            Err(self.0.clone())
        }

        fn delete(&self) -> std::result::Result<(), String> {
            Err(self.0.clone())
        }
    }

    const SERVER: &str = "https://example.com";

    fn session(store: Store) -> Config {
        Config {
            session: Some(config::Session {
                server: SERVER.into(),
                account_id: "account".into(),
                display_name: None,
                credential_id: None,
                expires_at: "2027-01-08T00:00:00Z".into(),
                grant: serde_json::Value::Null,
                label: None,
                store,
                signed_in_at: "2026-12-09T00:00:00Z".into(),
                checked_at: None,
            }),
            ..Config::default()
        }
    }

    #[test]
    fn token_shapes_are_checked() {
        assert!(is_credential(CREDENTIAL));
        assert!(!is_credential("thencee_cli_short"));
        assert!(!is_credential(&format!("{CREDENTIAL}A")));
        assert!(is_ticket(
            &CREDENTIAL.replace("thencee_cli_", "thencee_ticket_")
        ));
        assert!(!is_ticket(CREDENTIAL));
        assert_eq!(
            format!("{:?}", Secret::new(CREDENTIAL.into())),
            "Secret(redacted)"
        );
    }

    #[test]
    fn keychain_is_preferred() {
        with_home(|home| {
            let keyring = FakeKeyring::working();
            let vault = Vault::new(&keyring);
            let secret = Secret::new(CREDENTIAL.into());
            assert_eq!(vault.save(&secret, SERVER).unwrap(), Store::Keychain);
            assert!(!home.join(".thencee/credentials.json").exists());
            assert_eq!(vault.load(Store::Keychain, SERVER).unwrap(), Some(secret));
            assert_eq!(vault.delete().unwrap(), None);
            assert_eq!(vault.load(Store::Keychain, SERVER).unwrap(), None);
        });
    }

    #[test]
    fn file_is_used_when_the_keychain_refuses() {
        with_home(|home| {
            let keyring = FakeKeyring::broken();
            let vault = Vault::new(&keyring);
            let secret = Secret::new(CREDENTIAL.into());
            assert_eq!(vault.save(&secret, SERVER).unwrap(), Store::File);
            let file = home.join(".thencee/credentials.json");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = |path: &std::path::Path| {
                    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
                };
                assert_eq!(mode(&file), 0o600);
                assert_eq!(mode(file.parent().unwrap()), 0o700);
            }
            assert_eq!(
                vault.load(Store::File, SERVER).unwrap(),
                Some(secret.clone())
            );
            let config = session(Store::File);
            let current = current(&config, &keyring, None).unwrap().unwrap();
            assert_eq!(current.secret, secret);
            assert_eq!(current.origin, Origin::Stored(Store::File));
            // The keychain can't be cleared, which is a warning, not an error.
            assert!(vault.delete().unwrap().is_some());
            assert!(!file.exists());
        });
    }

    #[test]
    fn environment_overrides_the_stored_sign_in() {
        with_home(|_| {
            let keyring = FakeKeyring::working();
            Vault::new(&keyring)
                .save(&Secret::new(CREDENTIAL.replace('A', "B")), SERVER)
                .unwrap();
            let config = session(Store::Keychain);
            std::env::set_var(TOKEN_VARIABLE, CREDENTIAL);
            std::env::set_var(SERVER_VARIABLE, "https://self-hosted.example/");
            let current = current(&config, &keyring, None).unwrap().unwrap();
            assert_eq!(current.secret.expose(), CREDENTIAL);
            assert_eq!(current.server, "https://self-hosted.example");
            assert_eq!(current.origin, Origin::Environment);

            // A wrong start and a wrong length get the same explanation.
            for wrong in ["not-a-token", "thencee_cli_short"] {
                std::env::set_var(TOKEN_VARIABLE, wrong);
                let error = super::current(&config, &keyring, None).unwrap_err();
                assert_eq!(error.kind, crate::error::Kind::SignIn);
                assert_eq!(
                    error.message,
                    "THENCEE_TOKEN doesn't hold a thencee credential, which is thencee_cli_ followed by 43 letters, digits, dashes or underscores. Check that the whole credential was copied."
                );
            }
        });
    }

    /// Orka Cloud's former address is still Orka Cloud, so without
    /// `THENCEE_SERVER` the token goes to the address the checkout, or else
    /// the sign-in, already uses. A self-hosted sign-in or link still refuses
    /// it.
    #[test]
    fn a_token_goes_to_orka_cloud_at_the_address_used_here() {
        const FORMER: &str = "https://api.tryorka.ai";
        with_home(|_| {
            let keyring = FakeKeyring::working();
            std::env::set_var(TOKEN_VARIABLE, CREDENTIAL);
            let server = |config: &Config, linked: Option<&str>| {
                current(config, &keyring, linked).unwrap().unwrap().server
            };
            let mut config = session(Store::Keychain);
            config.session.as_mut().unwrap().server = FORMER.into();
            assert_eq!(server(&config, None), FORMER);
            assert_eq!(server(&Config::default(), Some(FORMER)), FORMER);
            config.session.as_mut().unwrap().server = config::DEFAULT_SERVER.into();
            assert_eq!(server(&config, Some(FORMER)), FORMER);
            assert_eq!(server(&config, None), config::DEFAULT_SERVER);

            let refused = |config: &Config, linked: Option<&str>| {
                current(config, &keyring, linked).unwrap_err().kind == crate::error::Kind::Usage
            };
            let other = "https://self-hosted.example";
            config.session.as_mut().unwrap().server = FORMER.into();
            assert!(refused(&config, Some(other)));
            config.session.as_mut().unwrap().server = other.into();
            assert!(refused(&config, Some(FORMER)));
        });
    }

    /// A credential stored for another server than the settings name, as a
    /// sign-in interrupted before saving them leaves it, is never used. Nor
    /// is one stored without its server.
    #[test]
    fn a_credential_for_another_server_is_refused() {
        with_home(|_| {
            for store in [Store::Keychain, Store::File] {
                let keyring = if store == Store::Keychain {
                    FakeKeyring::working()
                } else {
                    FakeKeyring::broken()
                };
                let vault = Vault::new(&keyring);
                let secret = Secret::new(CREDENTIAL.into());
                vault.put(store, &secret, "https://other.example").unwrap();
                let error = require(&session(store), &keyring, None).unwrap_err();
                assert_eq!(error.kind, crate::error::Kind::SignIn);
                assert!(
                    error.message.starts_with(&format!(
                        "The stored thencee credential is for https://other.example, but thencee's settings name {SERVER}, so thencee didn't send it."
                    )),
                    "{}",
                    error.message
                );
                vault.put(store, &secret, SERVER).unwrap();
                assert_eq!(vault.load(store, SERVER).unwrap(), Some(secret));
            }
        });
    }

    /// Earlier builds stored the credential alone in the keychain, and
    /// without its server in the file. It is never sent: you sign in again.
    #[test]
    fn a_credential_from_an_earlier_thencee_is_refused() {
        with_home(|_| {
            let keyring = FakeKeyring::working();
            keyring.set(CREDENTIAL).unwrap();
            let broken = FakeKeyring::broken();
            paths::write_json(
                &config::credentials_path().unwrap(),
                &serde_json::json!({"credential": CREDENTIAL}),
            )
            .unwrap();
            for (store, keyring) in [(Store::Keychain, &keyring), (Store::File, &broken)] {
                let vault = Vault::new(keyring);
                assert_eq!(
                    vault.stored(store).unwrap(),
                    Some((Secret::new(CREDENTIAL.into()), None))
                );
                let error = require(&session(store), keyring, None).unwrap_err();
                assert_eq!(error.kind, crate::error::Kind::SignIn);
                assert_eq!(
                    error.message,
                    format!("{EARLIER}, so thencee didn't send it. Sign in again. {SIGN_IN}")
                );
            }
        });
    }

    #[test]
    fn missing_sign_in_needs_a_ticket() {
        with_home(|_| {
            let keyring = FakeKeyring::working();
            let error = require(&Config::default(), &keyring, None).unwrap_err();
            assert_eq!(error.kind, crate::error::Kind::SignIn);
            let error = require(&session(Store::Keychain), &keyring, None).unwrap_err();
            assert!(error.message.contains("missing"));
        });
    }
}
