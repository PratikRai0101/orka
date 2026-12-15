//! Helpers for unit tests.

use std::path::Path;

const VARIABLES: [&str; 4] = [
    "THENCEE_TOKEN",
    "THENCEE_SERVER",
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_PROJECT_DIR_NAME",
];

/// Runs `work` with a throwaway home folder and none of the variables that
/// would point thencee elsewhere. Tests that change the environment take turns.
pub fn with_home(work: impl FnOnce(&Path)) {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let home = tempfile::tempdir().unwrap();
    let saved: Vec<_> = VARIABLES
        .iter()
        .map(|name| (*name, std::env::var_os(name)))
        .collect();
    std::env::set_var("THENCEE_TEST_HOME", home.path());
    for name in VARIABLES {
        std::env::remove_var(name);
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(home.path())));
    std::env::remove_var("THENCEE_TEST_HOME");
    for (name, value) in saved {
        match value {
            Some(value) => std::env::set_var(name, value),
            None => std::env::remove_var(name),
        }
    }
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}
