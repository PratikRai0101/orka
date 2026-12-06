use serde_json::Value;
use std::{
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const CACHE_TTL: Duration = Duration::from_secs(30);

struct CacheEntry {
    key: String,
    created: Instant,
    payload: Value,
}

fn slot() -> &'static Mutex<Option<CacheEntry>> {
    static CACHE: OnceLock<Mutex<Option<CacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

pub(super) fn get(key: &str) -> Option<Value> {
    let guard = slot().lock().ok()?;
    let entry = guard.as_ref()?;
    if entry.key == key && entry.created.elapsed() < CACHE_TTL {
        Some(entry.payload.clone())
    } else {
        None
    }
}

pub(super) fn set(key: String, payload: Value) {
    if let Ok(mut guard) = slot().lock() {
        *guard = Some(CacheEntry {
            key,
            created: Instant::now(),
            payload,
        });
    }
}

pub(crate) fn invalidate() {
    if let Ok(mut guard) = slot().lock() {
        *guard = None;
    }
}
