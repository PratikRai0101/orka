//! The calls the sync engine makes into the app that runs it. Each entry
//! point registers its host once at startup, before any data access.

use crate::db::Result;
use serde_json::Value;
use std::{future::Future, path::PathBuf, pin::Pin, sync::OnceLock};

/// Receives progress updates from a long-running command.
pub(crate) trait Progress: Send + Sync {
    fn report(&self, update: Value);
}

/// Tells the app, once, that a step it waits for has finished.
pub(crate) type Completion = Box<dyn FnOnce() + Send>;

/// The connection an assistant's request came through, such as one of the
/// app's plugin connections. The app can revoke it while the request runs.
pub(crate) trait AssistantConnection: Sync {
    /// Fails once the connection is no longer approved for the signed-in
    /// account and service.
    fn check_current(&self) -> Result<()>;
}

/// A bearer token on its way from a `TokenSource`.
pub(crate) type TokenFuture<'a> = Pin<Box<dyn Future<Output = Result<String>> + Send + 'a>>;

/// A usage event sent at most once per account, key and window:
/// `(name, key, window)`.
pub(crate) type LimitedSignal = (String, String, std::time::Duration);

/// Supplies the bearer token for an account at a service origin.
pub(crate) trait TokenSource: Sync {
    /// A current token, refreshed first when it is about to expire.
    fn token<'a>(&'a self, owner: &'a str, origin: &'a str) -> TokenFuture<'a>;
    /// The saved token while it is current. Never refreshes it.
    fn fresh_token(&self, owner: &str, origin: &str) -> Result<Option<String>>;
}

/// A service's capabilities on their way from the host.
pub(crate) type CapabilitiesFuture<'a> = Pin<Box<dyn Future<Output = Result<Value>> + Send + 'a>>;

pub(crate) const CHECKOUT_CHANGED: &str =
    "The linked Git checkout or its primary remote changed before sync.";

pub(crate) trait Host: Sync {
    fn tokens(&self) -> &dyn TokenSource;
    /// The standalone host holds a scoped CLI credential and an isolated cache.
    fn standalone_project(&self) -> Option<&str> {
        None
    }
    /// A scoped checkout must still match the identity its launcher approved.
    fn check_checkout(&self) -> Result<()> {
        Ok(())
    }
    fn service_error_text(&self, message: &str) -> String {
        message.to_owned()
    }
    /// A scoped host may remember a definitive denial from an access route.
    fn observe_service_refusal(&self, _path: &str, _status: u16, _body: &Value) {}
    /// Runs before the signed-in account or the service changes. An error
    /// stops the change.
    fn account_changing(&self, reason: &str) -> Result<()>;
    /// Runs after the signed-in account or the service changed.
    fn account_changed(&self);
    /// Records usage events for `account` at the service `origin` in one batch.
    fn record_usage(
        &self,
        account: &str,
        origin: &str,
        names: &[&str],
        limited: Option<LimitedSignal>,
    );
    /// Whether an app update is being installed, so background sync waits.
    /// Whether a newer build is taking over: the app installs an update, or
    /// thencee pinned another copy in place of the engine that runs. Background
    /// sync then stops waiting, so the new one can run.
    fn update_pending(&self) -> bool;
    /// The profile this process runs. Hook and agent commands pass it back
    /// with `--profile`, and device IDs and service names include it.
    fn profile(&self) -> &str;
    /// The program that hooks and agents run to call back into the app, or
    /// for the thencee engine into thencee.
    fn executable(&self) -> std::io::Result<PathBuf>;
    /// What the service at `origin` supports, as its `/v2/instance` reports.
    /// A service that answers 401 or 404 there predates that route, and gets
    /// version 0 with password sign-in only.
    fn capabilities(&self, origin: String) -> CapabilitiesFuture<'_>;
    /// The signed-in user as the sign-in service describes them, with their
    /// email and `user_metadata`.
    fn signed_in_user(&self) -> Result<Value>;
    /// Records a usage event for the outcome of a governance action, such as a
    /// saved memory candidate. Unlike `record_usage`, the host may hold it
    /// until the action ends, so that a process that runs one action for an
    /// agent can send it before exiting.
    fn record_outcome(&self, account: &str, origin: &str, name: &'static str);
    /// Turns on background sync. Only the app runs a background agent.
    fn turn_on_background_sync(&self) -> Result<Background> {
        Err("Only the app can turn on background sync.".into())
    }
}

/// What turning background sync on or off came to. macOS can refuse to start the
/// agent until the person allows it under Login Items.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Background {
    Set,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    NeedsLoginItem,
}

static HOST: OnceLock<&'static dyn Host> = OnceLock::new();

#[cfg(test)]
thread_local! {
    /// The host a test put in place of the registered one on this thread.
    static REPLACED: std::cell::Cell<Option<&'static dyn Host>> =
        const { std::cell::Cell::new(None) };
}

pub(crate) fn register(host: &'static dyn Host) {
    let _ = HOST.set(host);
}

fn registered_host() -> Option<&'static dyn Host> {
    #[cfg(test)]
    {
        if let Some(host) = REPLACED.with(std::cell::Cell::get) {
            return Some(host);
        }
        // Tests have no entry point, so the crate supplies their host.
        HOST.get_or_init(crate::test_host);
    }
    HOST.get().copied()
}

/// Uses `host` in place of the registered host until the guard is dropped.
/// Only the calling thread sees it, so tests running in parallel keep the
/// registered host, and code that should see `host` must run on this thread.
#[cfg(test)]
pub(crate) fn replace(host: &'static dyn Host) -> Replaced {
    Replaced(
        REPLACED.with(|replaced| replaced.replace(Some(host))),
        std::marker::PhantomData,
    )
}

/// Restores the host that `replace` took the place of. It can't move to
/// another thread, whose host it would restore instead.
#[cfg(test)]
pub(crate) struct Replaced(
    Option<&'static dyn Host>,
    std::marker::PhantomData<*const ()>,
);

#[cfg(test)]
impl Drop for Replaced {
    fn drop(&mut self) {
        REPLACED.with(|replaced| replaced.set(self.0));
    }
}

pub(crate) fn registered() -> bool {
    registered_host().is_some()
}

pub(crate) fn get() -> &'static dyn Host {
    registered_host().expect("Register the host before running the sync engine")
}

#[cfg(test)]
#[path = "host_tests.rs"]
mod host_tests;
