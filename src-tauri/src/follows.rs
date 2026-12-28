use crate::covers::{cover_due, fetch_cover};
use crate::error::{AppError, AppResult};
use crate::library::{Follow, Library};
use crate::plugins::manager::PluginManager;
use crate::state::AppState;
use crate::util;
use parking_lot::Mutex;
use serde::Serialize;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter};

pub const DEFAULT_REFRESH_SECONDS: i64 = 30 * 60;
pub const MIN_REFRESH_SECONDS: i64 = 60;
pub const MAX_REFRESH_SECONDS: i64 = 7 * 24 * 60 * 60;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FollowMutationResult {
    pub follow: Follow,
    pub created: bool,
    pub warning: Option<String>,
}

pub struct FollowService {
    plugins: Arc<PluginManager>,
    library: Arc<Library>,
    covers_dir: PathBuf,
    inflight: Mutex<HashSet<String>>,
}

impl FollowService {
    pub fn new(plugins: Arc<PluginManager>, library: Arc<Library>, covers_dir: PathBuf) -> Self {
        Self {
            plugins,
            library,
            covers_dir,
            inflight: Mutex::new(HashSet::new()),
        }
    }

    fn begin_inflight(&self, id: &str) -> bool {
        self.inflight.lock().insert(id.to_string())
    }

    fn end_inflight(&self, id: &str) {
        self.inflight.lock().remove(id);
    }

    /// Add a link to the local watchlist and try to resolve it immediately.
    /// Resolution failures still keep the link persisted, with a warning for the UI.
    pub fn add(&self, raw_url: &str) -> AppResult<FollowMutationResult> {
        let url = normalize_url(raw_url)?;
        let now_iso = util::now_iso();
        let (follow, created) = match self.library.follow_get_by_url(&url)? {
            Some(existing) => (existing, false),
            None => {
                let fresh = Follow {
                    id: uuid::Uuid::new_v4().to_string(),
                    url: url.clone(),
                    title: default_title(&url),
                    author: None,
                    avatar_url: None,
                    cover_path: None,
                    cover_updated_ms: 0,
                    cover_checked_ms: 0,
                    plugin_id: None,
                    plugin_name: None,
                    status: "unknown".to_string(),
                    last_error: None,
                    refresh_interval_seconds: DEFAULT_REFRESH_SECONDS,
                    last_checked_ms: 0,
                    last_checked_at: None,
                    added_at: now_iso.clone(),
                    updated_at: now_iso.clone(),
                    cover_url: None,
                };
                self.library.follow_insert(&fresh)?;
                match self.library.follow_get_by_url(&url)? {
                    Some(stored) => {
                        let created = stored.id == fresh.id;
                        (stored, created)
                    }
                    None => (fresh, true),
                }
            }
        };
        if !self.begin_inflight(&follow.id) {
            return Ok(FollowMutationResult {
                follow,
                created,
                warning: Some(t!("follows.refresh_in_progress_retry").to_string()),
            });
        }
        let follow_id = follow.id.clone();
        let result = self.refresh_inner(follow, true);
        self.end_inflight(&follow_id);
        let (follow, warning) = result?;
        Ok(FollowMutationResult {
            follow,
            created,
            warning,
        })
    }

    /// Manual refresh from the watchlist page.
    pub fn refresh(&self, id: &str) -> AppResult<FollowMutationResult> {
        let follow = self
            .library
            .follow_get(id)?
            .ok_or_else(|| AppError::not_found(t!("nouns.follow_item")))?;
        if !self.begin_inflight(id) {
            return Ok(FollowMutationResult {
                follow,
                created: false,
                warning: Some(t!("follows.refresh_in_progress").to_string()),
            });
        }
        let result = self.refresh_inner(follow, true);
        self.end_inflight(id);
        let (follow, warning) = result?;
        Ok(FollowMutationResult {
            follow,
            created: false,
            warning,
        })
    }

    pub fn set_interval(&self, id: &str, seconds: i64) -> AppResult<Follow> {
        if seconds != 0 && !(MIN_REFRESH_SECONDS..=MAX_REFRESH_SECONDS).contains(&seconds) {
            return Err(AppError::invalid_input(
                t!("follows.invalid_interval").to_string(),
            ));
        }
        if self.library.follow_get(id)?.is_none() {
            return Err(AppError::not_found(t!("nouns.follow_item")));
        }
        self.library
            .follow_set_interval(id, seconds, &util::now_iso())?;
        self.library
            .follow_get(id)?
            .ok_or_else(|| AppError::not_found(t!("nouns.follow_item")))
    }

    pub fn remove(&self, id: &str) -> AppResult<()> {
        let removed = self.library.follow_delete(id)?;
        if let Some(follow) = removed {
            if let Some(path) = &follow.cover_path {
                remove_file_if_exists(Path::new(path));
            }
        }
        for ext in ["jpg", "png", "webp", "gif"] {
            remove_file_if_exists(&self.covers_dir.join(format!("{id}.{ext}")));
        }
        Ok(())
    }

    /// Called by the scheduler. Refreshes due live-status checks first, then due covers.
    /// Returns the number of changes so the caller can emit a UI event.
    pub fn refresh_due(&self, now_ms: i64) -> usize {
        let mut changed = 0usize;
        let Ok(follows) = self.library.follow_list() else {
            return 0;
        };
        for follow in follows {
            if !interval_due(
                follow.refresh_interval_seconds,
                follow.last_checked_ms,
                now_ms,
            ) {
                continue;
            }
            if !self.begin_inflight(&follow.id) {
                continue;
            }
            let follow_id = follow.id.clone();
            let result = self.refresh_inner(follow, false);
            self.end_inflight(&follow_id);
            if result.is_ok() {
                changed += 1;
            }
        }
        // Re-read after status refreshes: cover checks are independent of the status interval.
        let Ok(follows) = self.library.follow_list() else {
            return changed;
        };
        for follow in follows {
            if follow.avatar_url.is_none() || follow.plugin_id.is_none() {
                continue;
            }
            if !cover_due(follow.cover_checked_ms, now_ms) {
                continue;
            }
            if !self.begin_inflight(&follow.id) {
                continue;
            }
            let result = self.refresh_cover_only(&follow, now_ms);
            self.end_inflight(&follow.id);
            if result.is_ok() {
                changed += 1;
            }
        }
        changed
    }

    fn refresh_inner(
        &self,
        mut follow: Follow,
        force_cover: bool,
    ) -> AppResult<(Follow, Option<String>)> {
        let now = util::now_ms();
        let now_iso = util::now_iso();
        let previous_avatar = follow.avatar_url.clone();
        let previous_cover = follow.cover_path.clone();
        let mut approved_network: Vec<String> = Vec::new();
        let mut warning: Option<String> = None;

        match self.plugins.resolve_profile(&follow.url) {
            Ok(profile) => {
                approved_network = profile.approved_network;
                if !profile.title.trim().is_empty() {
                    follow.title = profile.title.trim().to_string();
                }
                if profile.author.is_some() {
                    follow.author = profile.author;
                }
                if profile.avatar_url.is_some() {
                    follow.avatar_url = profile.avatar_url;
                }
                follow.plugin_id = Some(profile.plugin_id);
                follow.plugin_name = Some(profile.plugin_name);
                if profile.is_live {
                    follow.status = "live".to_string();
                    follow.last_error = None;
                } else {
                    follow.status = "offline".to_string();
                    follow.last_error = None;
                    warning = Some(
                        profile
                            .message
                            .unwrap_or_else(|| t!("follows.not_live").to_string()),
                    );
                }
            }
            Err(err) => {
                if err.code == "NOT_LIVE" {
                    follow.status = "offline".to_string();
                    follow.last_error = None;
                    warning =
                        Some(t!("follows.not_live_link_saved", error = err.message).to_string());
                } else {
                    follow.status = "unknown".to_string();
                    follow.last_error = Some(err.message.clone());
                    warning = Some(t!("follows.resolve_failed", error = err.message).to_string());
                }
            }
        }
        follow.last_checked_ms = now;
        follow.last_checked_at = Some(now_iso.clone());
        follow.updated_at = now_iso.clone();
        self.library.follow_update_status(&follow)?;

        // Covers are cached for offline/private channels too: offline pages still carry the
        // channel avatar in the plugin's metadata-only result.
        if let Some(avatar) = follow.avatar_url.clone() {
            let avatar_changed = previous_avatar.as_deref() != Some(avatar.as_str());
            let cover_missing = previous_cover
                .as_deref()
                .map(|path| !Path::new(path).is_file())
                .unwrap_or(true);
            let stale = cover_due(follow.cover_checked_ms, now);
            if force_cover || avatar_changed || cover_missing || stale {
                match fetch_cover(
                    &avatar,
                    &approved_network,
                    Some(&follow.url),
                    &self.covers_dir,
                    &follow.id,
                ) {
                    Ok(path) => {
                        let path_text = path.to_string_lossy().to_string();
                        self.library
                            .follow_set_cover(&follow.id, &path_text, now, now, &now_iso)?;
                        follow.cover_path = Some(path_text);
                        follow.cover_updated_ms = now;
                        follow.cover_checked_ms = now;
                    }
                    Err(_) => {
                        self.library.follow_set_cover_checked(&follow.id, now)?;
                        follow.cover_checked_ms = now;
                    }
                }
            }
        }
        Ok((follow, warning))
    }

    fn refresh_cover_only(&self, follow: &Follow, now: i64) -> AppResult<()> {
        let Some(avatar) = follow.avatar_url.as_deref() else {
            return Ok(());
        };
        let Some(plugin_id) = follow.plugin_id.as_deref() else {
            return Ok(());
        };
        let Some(plugin) = self.plugins.get_loaded(plugin_id) else {
            self.library.follow_set_cover_checked(&follow.id, now)?;
            return Ok(());
        };
        match fetch_cover(
            avatar,
            &plugin.approved_network,
            Some(&follow.url),
            &self.covers_dir,
            &follow.id,
        ) {
            Ok(path) => {
                let path_text = path.to_string_lossy().to_string();
                self.library.follow_set_cover(
                    &follow.id,
                    &path_text,
                    now,
                    now,
                    &util::now_iso(),
                )?;
            }
            Err(_) => {
                self.library.follow_set_cover_checked(&follow.id, now)?;
            }
        }
        Ok(())
    }
}

/// True when a follow's configured live-status interval has elapsed.
pub fn interval_due(interval_seconds: i64, last_checked_ms: i64, now_ms: i64) -> bool {
    if interval_seconds <= 0 {
        return false;
    }
    if last_checked_ms <= 0 {
        return true;
    }
    now_ms.saturating_sub(last_checked_ms) >= interval_seconds.saturating_mul(1000)
}

fn normalize_url(raw: &str) -> AppResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input(
            t!("follows.url_required").to_string(),
        ));
    }
    let parsed = url::Url::parse(trimmed)
        .map_err(|_| AppError::invalid_input(t!("follows.url_invalid").to_string()))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(AppError::invalid_input(
            t!("follows.url_scheme").to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

fn default_title(url: &str) -> String {
    if let Ok(parsed) = url::Url::parse(url) {
        if let Some(segments) = parsed.path_segments() {
            if let Some(last) = segments.rev().find(|s| !s.is_empty()) {
                let title: String = last.chars().take(80).collect();
                if !title.trim().is_empty() {
                    return title;
                }
            }
        }
        if let Some(host) = parsed.host_str() {
            if !host.is_empty() {
                return host.to_string();
            }
        }
    }
    url.chars().take(80).collect()
}

fn remove_file_if_exists(path: &Path) {
    if path.is_file() {
        let _ = fs::remove_file(path);
    }
}

/// Background scheduler: every 15 seconds refreshes due live statuses and 24h-stale covers.
/// It runs while the app process (including the tray) is alive; on next launch due items catch up.
pub fn spawn_scheduler(app: AppHandle, state: Arc<AppState>) {
    let _ = std::thread::Builder::new()
        .name("follows-scheduler".into())
        .spawn(move || loop {
            if state.quitting.load(Ordering::SeqCst) {
                break;
            }
            let changed = state.follows.refresh_due(util::now_ms());
            if changed > 0 {
                let _ = app.emit("follows://changed", ());
            }
            std::thread::sleep(Duration::from_secs(15));
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_due_handles_off_and_elapsed() {
        let now = 10_000_000i64;
        assert!(!interval_due(0, 0, now));
        assert!(interval_due(60, 0, now));
        assert!(!interval_due(60, now - 59_000, now));
        assert!(interval_due(60, now - 60_000, now));
        assert!(interval_due(1800, now - 1_800_000, now));
    }

    #[test]
    fn title_and_url_normalization() {
        assert_eq!(
            default_title("https://zh.stripchat.com/yuer_your/"),
            "yuer_your"
        );
        assert_eq!(
            default_title("https://zh.stripchat.com/"),
            "zh.stripchat.com"
        );
        assert_eq!(
            normalize_url("  https://zh.stripchat.com/yuer_your  ").unwrap(),
            "https://zh.stripchat.com/yuer_your"
        );
        assert!(normalize_url("").is_err());
        assert!(normalize_url("ftp://example.com/a").is_err());
        assert!(normalize_url("not a url").is_err());
    }
}
