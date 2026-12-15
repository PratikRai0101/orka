use crate::db::CacheScope;
use serde_json::Value;
use std::{
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

const CACHE_TTL: Duration = Duration::from_secs(30);

struct CacheEntry {
    scope: CacheScope,
    key: String,
    created: Instant,
    payload: Value,
}

struct Cache {
    generation: u64,
    entry: Option<CacheEntry>,
}

fn lock() -> MutexGuard<'static, Cache> {
    static CACHE: Mutex<Cache> = Mutex::new(Cache {
        generation: 0,
        entry: None,
    });
    CACHE.lock().unwrap_or_else(|error| error.into_inner())
}

pub(super) fn generation() -> u64 {
    lock().generation
}

pub(super) fn get(scope: &CacheScope, key: &str, generation: u64) -> Option<Value> {
    let cache = lock();
    let entry = cache.entry.as_ref()?;
    (cache.generation == generation
        && entry.scope == *scope
        && entry.key == key
        && entry.created.elapsed() < CACHE_TTL)
        .then(|| entry.payload.clone())
}

pub(super) fn set(scope: CacheScope, key: String, generation: u64, payload: Value) {
    let mut cache = lock();
    // A scan that started before an invalidation cannot repopulate the cache.
    if cache.generation == generation {
        cache.entry = Some(CacheEntry {
            scope,
            key,
            created: Instant::now(),
            payload,
        });
    }
}

pub(super) fn invalidate() {
    let mut cache = lock();
    cache.generation = cache.generation.wrapping_add(1);
    cache.entry = None;
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::{db, tests::Fixture};
    use serde_json::json;
    use uuid::Uuid;

    #[test]
    fn discovery_cache_follows_account_and_service_changes() {
        let fixture = Fixture::new();
        let first = Uuid::new_v4().to_string();
        let second = Uuid::new_v4().to_string();
        let service = json!({"apiUrl": "https://one.example.test"});
        db::set(&fixture.db, "config", &service).unwrap();
        db::profile(&first).unwrap();
        let scope = CacheScope::current().unwrap();
        let previous_scan = generation();
        let key = "fixture";
        let result = json!({"projects": []});
        set(scope, key.into(), previous_scan, result.clone());
        assert_eq!(
            get(&CacheScope::current().unwrap(), key, previous_scan),
            Some(result.clone()),
        );

        db::profile(&second).unwrap();
        assert!(get(&CacheScope::current().unwrap(), key, generation()).is_none());
        let scan = generation();
        set(
            CacheScope::current().unwrap(),
            key.into(),
            scan,
            result.clone(),
        );
        assert_eq!(
            get(&CacheScope::current().unwrap(), key, scan),
            Some(result.clone())
        );

        db::set(
            &fixture.db,
            "config",
            &json!({"apiUrl": "https://two.example.test"}),
        )
        .unwrap();
        assert!(get(&CacheScope::current().unwrap(), key, generation()).is_none());

        db::set(&fixture.db, "config", &service).unwrap();
        db::profile(&first).unwrap();
        let scope = CacheScope::current().unwrap();
        set(scope, key.into(), previous_scan, result);
        assert!(get(&CacheScope::current().unwrap(), key, generation()).is_none());
    }
}
