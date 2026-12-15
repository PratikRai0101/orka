use super::*;
use crate::{db, test_http};
use serde_json::json;
use std::{
    fs,
    sync::{Mutex, MutexGuard, PoisonError},
};
use tokio::io::BufReader;

/// Records each account hook with what `observe` reads when it runs, and
/// refuses every change when `refuse` is set.
struct FakeHost {
    observe: fn() -> String,
    refuse: bool,
    calls: Mutex<Vec<String>>,
}

impl FakeHost {
    fn new(observe: fn() -> String, refuse: bool) -> &'static Self {
        Box::leak(Box::new(Self {
            observe,
            refuse,
            calls: Mutex::default(),
        }))
    }
    fn record(&self, call: &str) {
        let observed = (self.observe)();
        self.calls
            .lock()
            .unwrap()
            .push(format!("{call} {observed}"));
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl TokenSource for FakeHost {
    fn token<'a>(&'a self, _: &'a str, _: &'a str) -> TokenFuture<'a> {
        Box::pin(async { Ok("host-token".to_owned()) })
    }
    fn fresh_token(&self, _: &str, _: &str) -> Result<Option<String>> {
        Ok(Some("host-token".to_owned()))
    }
}

impl Host for FakeHost {
    fn tokens(&self) -> &dyn TokenSource {
        self
    }
    fn account_changing(&self, reason: &str) -> Result<()> {
        self.record("changing");
        if self.refuse {
            return Err(format!("Refused: {reason}"));
        }
        Ok(())
    }
    fn account_changed(&self) {
        self.record("changed");
    }
    fn record_usage(&self, _: &str, _: &str, _: &[&str], _: Option<LimitedSignal>) {}
    fn update_pending(&self) -> bool {
        false
    }
    fn profile(&self) -> &str {
        "fake-profile"
    }
    fn executable(&self) -> std::io::Result<PathBuf> {
        Ok(PathBuf::from("/fake/orka"))
    }
    fn capabilities(&self, _: String) -> CapabilitiesFuture<'_> {
        Box::pin(async { Ok(Value::Null) })
    }
    fn signed_in_user(&self) -> Result<Value> {
        Ok(Value::Null)
    }
    fn record_outcome(&self, _: &str, _: &str, _: &'static str) {}
}

fn serial() -> MutexGuard<'static, ()> {
    crate::tests::SERIAL
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Holds the test lock while Orka's data lives in a new test home.
fn data_home() -> (MutexGuard<'static, ()>, tempfile::TempDir) {
    let serial = serial();
    let home = tempfile::tempdir().unwrap();
    std::env::set_var("ORKA_TEST_HOME", home.path());
    fs::create_dir_all(db::root().unwrap()).unwrap();
    (serial, home)
}

fn saved(name: &str) -> String {
    fs::read_to_string(db::root().unwrap().join(name)).unwrap_or_else(|_| "nothing".into())
}

fn account() -> String {
    saved("account")
}

fn service() -> String {
    saved("config.json")
}

#[test]
fn an_account_change_runs_the_host_before_and_after_the_write() {
    let (_serial, _home) = data_home();
    let first = uuid::Uuid::new_v4().to_string();
    fs::write(db::root().unwrap().join("account"), &first).unwrap();
    let host = FakeHost::new(account, false);
    let _replaced = replace(host);

    let second = uuid::Uuid::new_v4().to_string();
    db::profile(&second).unwrap();
    db::profile(&second).unwrap();
    db::guest().unwrap();
    assert_eq!(
        host.calls(),
        [
            format!("changing {first}"),
            format!("changed {second}"),
            format!("changing {second}"),
            "changed nothing".to_owned(),
        ]
    );
}

#[test]
fn a_service_change_runs_the_host_before_and_after_the_write() {
    let (_serial, _home) = data_home();
    let first = json!({"apiUrl":"https://one.example"}).to_string();
    fs::write(db::root().unwrap().join("config.json"), &first).unwrap();
    let host = FakeHost::new(service, false);
    let _replaced = replace(host);

    let second = json!({"apiUrl":"https://two.example"});
    let database = db::open().unwrap();
    db::set(&database, "config", &second).unwrap();
    db::set(&database, "config", &second).unwrap();
    assert_eq!(
        host.calls(),
        [format!("changing {first}"), format!("changed {second}")]
    );
}

#[test]
fn a_refused_account_or_service_change_writes_nothing() {
    let (_serial, _home) = data_home();
    let root = db::root().unwrap();
    let first = uuid::Uuid::new_v4().to_string();
    fs::write(root.join("account"), &first).unwrap();
    let config = json!({"apiUrl":"https://one.example"}).to_string();
    fs::write(root.join("config.json"), &config).unwrap();
    let host = FakeHost::new(account, true);
    let _replaced = replace(host);

    let second = uuid::Uuid::new_v4().to_string();
    for error in [
        db::profile(&second).unwrap_err(),
        db::guest().unwrap_err(),
        db::set(
            &db::open().unwrap(),
            "config",
            &json!({"apiUrl":"https://two.example"}),
        )
        .unwrap_err(),
    ] {
        assert!(error.starts_with("Refused: "), "{error}");
    }
    assert_eq!(account(), first);
    assert_eq!(service(), config);
    assert_eq!(host.calls(), vec![format!("changing {first}"); 3]);
}

#[test]
fn requests_take_their_bearer_token_from_the_host() {
    let _serial = serial();
    let _replaced = replace(FakeHost::new(account, false));
    let headers = tokio::runtime::Runtime::new().unwrap().block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            let (_, headers) = test_http::read_head(&mut socket).await;
            test_http::respond(socket, 200, &json!({})).await;
            headers
        });
        crate::sync::request_at("owner", &origin, "GET", "/v2/instance")
            .await
            .unwrap()
            .send()
            .await
            .unwrap();
        server.await.unwrap()
    });
    assert!(
        headers.contains(&("authorization".to_owned(), "Bearer host-token".to_owned())),
        "{headers:?}"
    );
}

#[test]
fn hooks_and_background_sync_follow_the_hosts_profile_and_executable() {
    use crate::native::{HookState, Hooks};
    let _serial = serial();
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let states = || Hooks::inspect(&root).unwrap().files.map(|file| file.state);
    {
        let _replaced = replace(FakeHost::new(account, false));
        Hooks::install(&root).unwrap();
        let config: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join(".codex/hooks.json")).unwrap()).unwrap();
        assert_eq!(
            config["hooks"]["Stop"][0]["hooks"][0]["command"],
            "'/fake/orka' --profile 'fake-profile' --orka-hook codex"
        );
        assert_eq!(states(), [HookState::Configured, HookState::Configured]);
        assert!(!crate::sync::background_default());
    }
    assert_eq!(states(), [HookState::WrongProfile, HookState::WrongProfile]);
    assert_eq!(crate::sync::background_default(), cfg!(target_os = "macos"));
}
