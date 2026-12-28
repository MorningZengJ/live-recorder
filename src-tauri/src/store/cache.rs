use crate::error::{AppError, AppResult};
use crate::store::github::StoreSearchResult;
use crate::util;
use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const CACHE_VERSION: u32 = 1;
const MAX_CACHE_ENTRIES: usize = 100;
/// Automatic refreshes for one (auth scope, query, page) are throttled to this interval.
/// Explicit `force` refreshes (app startup, retry, token change) bypass it.
pub const REFRESH_MIN_INTERVAL_MS: i64 = 5 * 60 * 1000;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CacheKey {
    pub auth_scope: String,
    pub query: String,
    pub page: u32,
}

impl CacheKey {
    pub fn new(auth_scope: &str, query: &str, page: u32) -> Self {
        Self {
            auth_scope: auth_scope.to_string(),
            query: query.trim().to_string(),
            page: page.max(1),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoreCacheEntry {
    query: String,
    page: u32,
    auth_scope: String,
    fetched_at_ms: i64,
    last_access_ms: i64,
    result: StoreSearchResult,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoreCacheFile {
    version: u32,
    entries: Vec<StoreCacheEntry>,
}

struct CacheState {
    entries: Vec<StoreCacheEntry>,
    generation: u64,
}

struct Flight {
    outcome: Mutex<Option<AppResult<StoreSearchResult>>>,
    done: Condvar,
}

impl Flight {
    fn new() -> Self {
        Self {
            outcome: Mutex::new(None),
            done: Condvar::new(),
        }
    }

    fn wait(&self) -> AppResult<StoreSearchResult> {
        let mut guard = self.outcome.lock();
        loop {
            if let Some(outcome) = guard.as_ref() {
                return outcome.clone();
            }
            self.done.wait(&mut guard);
        }
    }

    fn complete(&self, outcome: AppResult<StoreSearchResult>) {
        *self.outcome.lock() = Some(outcome);
        self.done.notify_all();
    }
}

#[derive(Default)]
struct FlightState {
    in_flight: HashMap<CacheKey, Arc<Flight>>,
    last_attempt_ms: HashMap<CacheKey, i64>,
    last_error: HashMap<CacheKey, AppError>,
}

enum FlightAction {
    Wait(Arc<Flight>),
    Throttled(Option<AppError>),
    Fetch(Arc<Flight>, u64),
}

pub struct StoreCache {
    path: Option<PathBuf>,
    state: Mutex<CacheState>,
    flights: Mutex<FlightState>,
}

impl StoreCache {
    /// Loads cached entries for the current auth scope. A missing or corrupt cache file is
    /// treated as an empty cache.
    pub fn new(path: Option<PathBuf>, auth_scope: &str) -> Self {
        let entries = path
            .as_deref()
            .and_then(load_file)
            .into_iter()
            .flat_map(|file| file.entries)
            .filter(|entry| entry.auth_scope == auth_scope)
            .map(|mut entry| {
                sanitize_result(&mut entry.result);
                entry
            })
            .collect::<Vec<_>>();
        let mut flights = FlightState::default();
        for entry in &entries {
            flights.last_attempt_ms.insert(
                CacheKey::new(&entry.auth_scope, &entry.query, entry.page),
                entry.fetched_at_ms,
            );
        }
        Self {
            path,
            state: Mutex::new(CacheState {
                entries,
                generation: 0,
            }),
            flights: Mutex::new(flights),
        }
    }

    pub fn generation(&self) -> u64 {
        self.state.lock().generation
    }

    pub fn cached(&self, key: &CacheKey) -> Option<StoreSearchResult> {
        self.get(key)
    }

    /// Returns a cached result if present, otherwise fetches and caches it.
    ///
    /// - Concurrent calls for the same key share one fetch and its outcome.
    /// - Without `force`, the key is refreshed at most once per
    ///   `REFRESH_MIN_INTERVAL_MS` (failed attempts included).
    /// - A failed refresh with cached data returns the cached result silently.
    pub fn get_or_refresh<F>(
        &self,
        key: &CacheKey,
        force: bool,
        now_ms: i64,
        fetch: F,
    ) -> AppResult<StoreSearchResult>
    where
        F: FnOnce() -> AppResult<StoreSearchResult>,
    {
        let action = {
            let mut flights = self.flights.lock();
            if let Some(flight) = flights.in_flight.get(key).cloned() {
                FlightAction::Wait(flight)
            } else if !force
                && flights
                    .last_attempt_ms
                    .get(key)
                    .is_some_and(|last| now_ms.saturating_sub(*last) < REFRESH_MIN_INTERVAL_MS)
            {
                let last_error = flights.last_error.get(key).cloned();
                FlightAction::Throttled(last_error)
            } else {
                let flight = Arc::new(Flight::new());
                flights.in_flight.insert(key.clone(), flight.clone());
                flights.last_attempt_ms.insert(key.clone(), now_ms);
                flights.last_error.remove(key);
                let generation = self.state.lock().generation;
                FlightAction::Fetch(flight, generation)
            }
        };

        match action {
            FlightAction::Wait(flight) => flight.wait(),
            FlightAction::Throttled(last_error) => {
                if let Some(cached) = self.get(key) {
                    Ok(cached)
                } else {
                    Err(last_error.unwrap_or_else(|| {
                        AppError::new(
                            "STORE_REFRESH_THROTTLED",
                            t!("store.refresh_throttled").to_string(),
                        )
                    }))
                }
            }
            FlightAction::Fetch(flight, generation) => {
                let fetched = fetch();
                let outcome = match fetched {
                    Ok(mut result) => {
                        sanitize_result(&mut result);
                        if generation == self.generation() {
                            if let Err(err) = self.put(key, result.clone(), generation, now_ms) {
                                tracing::warn!(
                                    code = %err.code,
                                    message = %err.message,
                                    "failed to write plugin store cache"
                                );
                            }
                            let mut flights = self.flights.lock();
                            if generation == self.state.lock().generation {
                                flights.last_error.remove(key);
                            }
                        }
                        Ok(result)
                    }
                    Err(err) => {
                        let mut flights = self.flights.lock();
                        if generation == self.state.lock().generation {
                            flights.last_error.insert(key.clone(), err.clone());
                        }
                        drop(flights);
                        if let Some(cached) = self.get(key) {
                            Ok(cached)
                        } else {
                            Err(err)
                        }
                    }
                };

                {
                    let mut flights = self.flights.lock();
                    if flights
                        .in_flight
                        .get(key)
                        .is_some_and(|current| Arc::ptr_eq(current, &flight))
                    {
                        flights.in_flight.remove(key);
                    }
                }
                flight.complete(outcome.clone());
                outcome
            }
        }
    }

    fn get(&self, key: &CacheKey) -> Option<StoreSearchResult> {
        let mut state = self.state.lock();
        let now = util::now_ms();
        let entry = state.entries.iter_mut().find(|entry| {
            entry.auth_scope == key.auth_scope && entry.query == key.query && entry.page == key.page
        })?;
        entry.last_access_ms = now;
        let mut result = entry.result.clone();
        sanitize_result(&mut result);
        Some(result)
    }

    /// Stores a result only if the cache has not been cleared since `generation` was read.
    fn put(
        &self,
        key: &CacheKey,
        mut result: StoreSearchResult,
        generation: u64,
        now_ms: i64,
    ) -> AppResult<bool> {
        sanitize_result(&mut result);
        let mut state = self.state.lock();
        if state.generation != generation {
            return Ok(false);
        }
        state.entries.retain(|entry| {
            !(entry.auth_scope == key.auth_scope
                && entry.query == key.query
                && entry.page == key.page)
        });
        state.entries.push(StoreCacheEntry {
            query: key.query.clone(),
            page: key.page,
            auth_scope: key.auth_scope.clone(),
            fetched_at_ms: now_ms,
            last_access_ms: now_ms,
            result,
        });
        while state.entries.len() > MAX_CACHE_ENTRIES {
            if let Some((idx, _)) = state
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| entry.last_access_ms)
            {
                state.entries.remove(idx);
            } else {
                break;
            }
        }
        if let Some(path) = &self.path {
            let file = StoreCacheFile {
                version: CACHE_VERSION,
                entries: state.entries.clone(),
            };
            util::write_json(path, &file)?;
        }
        Ok(true)
    }

    /// Drops all cached data and invalidates any in-flight refreshes started before now.
    pub fn clear(&self) {
        {
            let mut state = self.state.lock();
            state.entries.clear();
            state.generation = state.generation.wrapping_add(1);
            if let Some(path) = &self.path {
                remove_file_if_exists(path);
            }
        }
        let mut flights = self.flights.lock();
        flights.last_attempt_ms.clear();
        flights.last_error.clear();
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.state.lock().entries.len()
    }
}

fn load_file(path: &Path) -> Option<StoreCacheFile> {
    let file: StoreCacheFile = util::read_json(path)?;
    (file.version == CACHE_VERSION).then_some(file)
}

fn remove_file_if_exists(path: &Path) {
    if path.is_file() {
        let _ = fs::remove_file(path);
    }
}

fn sanitize_result(result: &mut StoreSearchResult) {
    for item in result
        .items
        .iter_mut()
        .chain(result.private_items.iter_mut())
    {
        item.installed = false;
        item.installed_version = None;
        item.latest_tag = None;
        item.update_available = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::github::StoreListing;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier};
    use std::thread;

    fn listing(repo: &str) -> StoreListing {
        StoreListing {
            repo: repo.to_string(),
            name: repo.split('/').next_back().unwrap_or(repo).to_string(),
            owner: repo.split('/').next().unwrap_or("acme").to_string(),
            description: Some("demo".into()),
            stars: 1,
            downloads: None,
            updated_at: None,
            url: format!("https://github.com/{repo}"),
            avatar_url: None,
            topics: vec!["live-recorder-plugin".into()],
            is_private: false,
            installed: true,
            installed_version: Some("1.0.0".into()),
            update_available: true,
            latest_tag: Some("v1.0.0".into()),
        }
    }

    fn result(repo: &str) -> StoreSearchResult {
        StoreSearchResult {
            private_items: Vec::new(),
            private_total: 0,
            items: vec![listing(repo)],
            total: 1,
            page: 1,
            page_size: 20,
            total_pages: 1,
            has_more: false,
            downloads_ranked: false,
            limited: false,
        }
    }

    fn key(query: &str, page: u32) -> CacheKey {
        CacheKey::new("scope-a", query, page)
    }

    #[test]
    fn cache_round_trip_strips_installed_and_isolates_scope() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store-cache.json");
        let cache = StoreCache::new(Some(path.clone()), "scope-a");
        let generation = cache.generation();

        assert!(cache
            .put(&key(" demo ", 1), result("acme/demo"), generation, 1_000)
            .unwrap());
        assert_eq!(cache.len(), 1);
        assert!(path.is_file());

        let raw = fs::read_to_string(&path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let stored = &value["entries"][0]["result"]["items"][0];
        assert_eq!(stored["installed"], serde_json::json!(false));
        assert!(stored["installedVersion"].is_null());
        assert!(stored["latestTag"].is_null());
        assert_eq!(stored["updateAvailable"], serde_json::json!(false));

        let loaded = StoreCache::new(Some(path.clone()), "scope-a");
        let cached = loaded.cached(&key("demo", 1)).expect("cache hit");
        assert_eq!(cached.items[0].repo, "acme/demo");
        assert!(!cached.items[0].installed);
        assert!(cached.items[0].installed_version.is_none());
        assert!(loaded.cached(&key("other", 1)).is_none());
        assert!(loaded.cached(&key("demo", 2)).is_none());

        // A different auth scope must never observe entries from another scope.
        let other_scope = StoreCache::new(Some(path), "scope-b");
        assert!(other_scope
            .cached(&CacheKey::new("scope-b", "demo", 1))
            .is_none());
    }

    #[test]
    fn corrupt_cache_file_is_treated_as_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store-cache.json");
        fs::write(&path, "{not json").unwrap();
        let cache = StoreCache::new(Some(path), "scope-a");
        assert!(cache.cached(&key("demo", 1)).is_none());
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn clear_bumps_generation_and_blocks_stale_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store-cache.json");
        let cache = StoreCache::new(Some(path.clone()), "scope-a");
        let old_generation = cache.generation();
        cache
            .put(&key("demo", 1), result("acme/demo"), old_generation, 1_000)
            .unwrap();
        assert!(path.is_file());

        cache.clear();
        assert!(cache.cached(&key("demo", 1)).is_none());
        assert!(!path.is_file());
        assert_ne!(cache.generation(), old_generation);
        assert!(!cache
            .put(&key("demo", 1), result("acme/demo"), old_generation, 2_000)
            .unwrap());
        assert!(cache.cached(&key("demo", 1)).is_none());
    }

    #[test]
    fn evicts_least_recently_used_entries() {
        let cache = StoreCache::new(None, "scope-a");
        let generation = cache.generation();
        for idx in 0..=MAX_CACHE_ENTRIES {
            let query = format!("q{idx}");
            cache
                .put(
                    &key(&query, 1),
                    result("acme/demo"),
                    generation,
                    1_000 + idx as i64,
                )
                .unwrap();
        }
        assert_eq!(cache.len(), MAX_CACHE_ENTRIES);
        assert!(cache.cached(&key("q0", 1)).is_none());
        assert!(cache.cached(&key("q1", 1)).is_some());
        assert!(cache
            .cached(&key(&format!("q{MAX_CACHE_ENTRIES}"), 1))
            .is_some());
    }

    #[test]
    fn throttles_refreshes_for_five_minutes_and_force_bypasses() {
        let cache = StoreCache::new(None, "scope-a");
        let calls = AtomicUsize::new(0);
        let fetch = |label: &str| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(result(label))
        };

        let first = cache
            .get_or_refresh(&key("demo", 1), false, 10_000, || fetch("acme/first"))
            .unwrap();
        assert_eq!(first.items[0].repo, "acme/first");

        let second = cache
            .get_or_refresh(&key("demo", 1), false, 10_000 + 60_000, || {
                fetch("acme/second")
            })
            .unwrap();
        assert_eq!(second.items[0].repo, "acme/first");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Exactly at the five minute boundary the cache is allowed to refresh again.
        let third = cache
            .get_or_refresh(
                &key("demo", 1),
                false,
                10_000 + REFRESH_MIN_INTERVAL_MS,
                || fetch("acme/third"),
            )
            .unwrap();
        assert_eq!(third.items[0].repo, "acme/third");
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        let forced = cache
            .get_or_refresh(
                &key("demo", 1),
                true,
                10_000 + REFRESH_MIN_INTERVAL_MS + 1,
                || fetch("acme/forced"),
            )
            .unwrap();
        assert_eq!(forced.items[0].repo, "acme/forced");
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn loaded_cache_seeds_throttle_timestamp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store-cache.json");
        let cache = StoreCache::new(Some(path.clone()), "scope-a");
        let generation = cache.generation();
        cache
            .put(&key("demo", 1), result("acme/demo"), generation, 5_000)
            .unwrap();

        let loaded = StoreCache::new(Some(path), "scope-a");
        let calls = AtomicUsize::new(0);
        let cached = loaded
            .get_or_refresh(&key("demo", 1), false, 6_000, || {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(result("acme/fresh"))
            })
            .unwrap();
        assert_eq!(cached.items[0].repo, "acme/demo");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn failed_refresh_keeps_cache_silently_and_throttles_missing_cache() {
        let cache = StoreCache::new(None, "scope-a");
        let generation = cache.generation();
        cache
            .put(&key("demo", 1), result("acme/cached"), generation, 10_000)
            .unwrap();

        let cached = cache
            .get_or_refresh(&key("demo", 1), true, 20_000, || {
                Err(AppError::new("GITHUB_NETWORK", "offline"))
            })
            .unwrap();
        assert_eq!(cached.items[0].repo, "acme/cached");

        let missing_key = key("missing", 1);
        let error = cache
            .get_or_refresh(&missing_key, false, 30_000, || {
                Err(AppError::new("GITHUB_NETWORK", "offline"))
            })
            .unwrap_err();
        assert_eq!(error.code, "GITHUB_NETWORK");

        let calls = AtomicUsize::new(0);
        let throttled = cache
            .get_or_refresh(&missing_key, false, 31_000, || {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(result("acme/never"))
            })
            .unwrap_err();
        assert_eq!(throttled.code, "GITHUB_NETWORK");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn concurrent_callers_share_one_fetch() {
        let cache = Arc::new(StoreCache::new(None, "scope-a"));
        let calls = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(Barrier::new(8));

        let handles: Vec<_> = (0..8)
            .map(|_| {
                let cache = cache.clone();
                let calls = calls.clone();
                let barrier = barrier.clone();
                thread::spawn(move || {
                    barrier.wait();
                    cache
                        .get_or_refresh(&key("demo", 1), false, 10_000, || {
                            calls.fetch_add(1, Ordering::SeqCst);
                            thread::sleep(std::time::Duration::from_millis(80));
                            Ok(result("acme/shared"))
                        })
                        .unwrap()
                })
            })
            .collect();

        for handle in handles {
            let value = handle.join().unwrap();
            assert_eq!(value.items[0].repo, "acme/shared");
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
