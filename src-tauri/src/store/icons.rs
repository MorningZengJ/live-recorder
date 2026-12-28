use crate::util;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// How long a positive or negative icon lookup is reused before re-fetching.
pub const ICON_CACHE_TTL_MS: i64 = 24 * 60 * 60 * 1000;
const MAX_ICON_ENTRIES: usize = 400;
const CACHE_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IconCacheEntry {
    repo: String,
    icon_data_url: Option<String>,
    fetched_at_ms: i64,
    last_access_ms: i64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IconCacheFile {
    version: u32,
    entries: Vec<IconCacheEntry>,
}

/// Disk-backed cache of plugin store icons, keyed by `owner/repo`.
/// Missing icons are cached too so repositories without an icon are not re-fetched.
pub struct StoreIconCache {
    path: Option<PathBuf>,
    entries: Mutex<Vec<IconCacheEntry>>,
}

impl StoreIconCache {
    pub fn new(path: Option<PathBuf>) -> Self {
        let entries = path
            .as_deref()
            .and_then(load_file)
            .map(|file| file.entries)
            .unwrap_or_default();
        Self {
            path,
            entries: Mutex::new(entries),
        }
    }

    /// Returns a cached value when it is younger than `ICON_CACHE_TTL_MS`.
    /// `Some(None)` means a recent lookup found no icon for the repository.
    pub fn lookup_fresh(&self, repo: &str, now_ms: i64) -> Option<Option<String>> {
        let mut entries = self.entries.lock();
        let entry = entries.iter_mut().find(|entry| entry.repo == repo)?;
        if now_ms.saturating_sub(entry.fetched_at_ms) >= ICON_CACHE_TTL_MS {
            return None;
        }
        entry.last_access_ms = now_ms;
        Some(entry.icon_data_url.clone())
    }

    /// Stores fetch outcomes (including `None` for repositories without an icon).
    pub fn put_many(&self, results: &[(String, Option<String>)], now_ms: i64) {
        if results.is_empty() {
            return;
        }
        let mut entries = self.entries.lock();
        for (repo, value) in results {
            if let Some(entry) = entries.iter_mut().find(|entry| &entry.repo == repo) {
                entry.icon_data_url = value.clone();
                entry.fetched_at_ms = now_ms;
                entry.last_access_ms = now_ms;
            } else {
                entries.push(IconCacheEntry {
                    repo: repo.clone(),
                    icon_data_url: value.clone(),
                    fetched_at_ms: now_ms,
                    last_access_ms: now_ms,
                });
            }
        }
        if entries.len() > MAX_ICON_ENTRIES {
            entries.sort_by_key(|entry| entry.last_access_ms);
            let excess = entries.len() - MAX_ICON_ENTRIES;
            entries.drain(0..excess);
        }
        if let Some(path) = &self.path {
            let file = IconCacheFile {
                version: CACHE_VERSION,
                entries: entries.clone(),
            };
            if let Err(err) = util::write_json(path, &file) {
                tracing::warn!(
                    code = %err.code,
                    message = %err.message,
                    "failed to write plugin store icon cache"
                );
            }
        }
    }
}

fn load_file(path: &Path) -> Option<IconCacheFile> {
    let file: IconCacheFile = util::read_json(path)?;
    (file.version == CACHE_VERSION).then_some(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caches_positive_and_negative_lookups_with_ttl() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store-icons.json");
        let cache = StoreIconCache::new(Some(path.clone()));
        assert!(cache.lookup_fresh("acme/demo", 1_000).is_none());

        cache.put_many(
            &[
                (
                    "acme/demo".to_string(),
                    Some("data:image/png;base64,AAA".into()),
                ),
                ("acme/none".to_string(), None),
            ],
            10_000,
        );
        assert_eq!(
            cache.lookup_fresh("acme/demo", 10_500),
            Some(Some("data:image/png;base64,AAA".into()))
        );
        assert_eq!(cache.lookup_fresh("acme/none", 10_500), Some(None));
        assert!(cache
            .lookup_fresh("acme/demo", 10_000 + ICON_CACHE_TTL_MS)
            .is_none());

        let reloaded = StoreIconCache::new(Some(path));
        assert_eq!(
            reloaded.lookup_fresh("acme/demo", 11_000),
            Some(Some("data:image/png;base64,AAA".into()))
        );
        assert_eq!(reloaded.lookup_fresh("acme/none", 11_000), Some(None));
    }
}
