use super::*;
use std::{
    fs,
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    time::{Duration, Instant},
};

/// This test profile's broker folder, removed when the test ends, even when it
/// fails.
struct BrokerFolder(PathBuf);

impl BrokerFolder {
    fn create() -> Self {
        let path = plugin_broker::directory().unwrap();
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
}

impl Drop for BrokerFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn initialize() -> Value {
    json!({"version":1,"sessionId":uuid::Uuid::new_v4().to_string(),"secret":"e".repeat(64),"operation":"initialize","clientName":"Fixture"})
}

#[test]
fn a_full_broker_has_the_helper_try_again() {
    let _f = crate::tests::Fixture::new();
    let folder = BrokerFolder::create();
    let _broker = plugin_broker::start().unwrap();
    // Requests that haven't arrived yet take every place the broker serves.
    let socket = folder.0.join("broker.sock");
    let waiting = (0..16)
        .map(|_| UnixStream::connect(&socket).unwrap())
        .collect::<Vec<_>>();
    let message = initialize();
    // The helper's status gives the broker's reason, not a sync's.
    assert!(matches!(
        register(&message),
        Registration::Busy(plugin_broker::FULL)
    ));
    drop(waiting);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut registration = register(&message);
    while matches!(registration, Registration::Busy(_)) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
        registration = register(&message);
    }
    assert!(matches!(registration, Registration::Ready));
}

#[test]
fn a_broker_that_closes_without_answering_fails_the_registration() {
    let _f = crate::tests::Fixture::new();
    let folder = BrokerFolder::create();
    let socket = folder.0.join("broker.sock");
    let broker = UnixListener::bind(&socket).unwrap();
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
    // As the broker does with a helper it can't verify.
    let closing = std::thread::spawn(move || drop(broker.accept().unwrap()));
    let registration = register(&initialize());
    closing.join().unwrap();
    assert!(matches!(registration, Registration::Failed(_)));
}
