use crate::follows::FollowService;
use crate::library::{Follow, Library};
use crate::recorder::manager::RecorderManager;
use crate::recorder::models::{SessionView, StopReason};
use crate::util;
use parking_lot::Mutex;
use std::collections::HashSet;
use std::sync::Arc;

/// Coordinates per-streamer "record when live" switches with the watchlist refresh loop.
/// Starts are driven by refresh results (plus an explicit sweep at startup and when the
/// switch is enabled) so the regular refresh interval controls detection latency.
pub struct AutoRecordService {
    follows: Arc<FollowService>,
    library: Arc<Library>,
    recorder: Arc<RecorderManager>,
    pending: Mutex<HashSet<String>>,
}

impl AutoRecordService {
    pub fn new(
        follows: Arc<FollowService>,
        library: Arc<Library>,
        recorder: Arc<RecorderManager>,
    ) -> Arc<Self> {
        Arc::new(Self {
            follows,
            library,
            recorder,
            pending: Mutex::new(HashSet::new()),
        })
    }

    /// Refresh every auto-record follow once at startup so streams that are already live
    /// start recording without waiting for the next interval tick.
    pub fn startup_sweep(&self) {
        let Ok(follows) = self.library.follow_list() else {
            return;
        };
        for follow in follows {
            // Suppressed follows are refreshed too so an offline state observed at startup
            // re-arms them before the next broadcast.
            if !follow.auto_record || follow.refresh_interval_seconds <= 0 {
                continue;
            }
            match self.follows.refresh_status(&follow.id) {
                Ok(result) => self.on_follow_refreshed(&result.follow),
                Err(e) => {
                    tracing::warn!(
                        follow_id = %follow.id,
                        code = %e.code,
                        error = %e.message,
                        "auto-record startup refresh failed"
                    );
                }
            }
        }
    }

    pub fn on_follow_refreshed(&self, follow: &Follow) {
        if follow.status == "offline" && follow.auto_record_suppressed {
            if self
                .library
                .follow_set_auto_suppressed(&follow.id, false, &util::now_iso())
                .is_ok()
            {
                tracing::info!(
                    follow_id = %follow.id,
                    "auto-record re-armed after streamer went offline"
                );
            }
        }
        let has_active = self
            .recorder
            .has_active_session_for_follow(&follow.id, &follow.url);
        if !should_start(follow, has_active) {
            self.pending.lock().remove(&follow.id);
            return;
        }
        self.try_start(follow);
    }

    /// Retry starts that previously hit the concurrency limit.
    pub fn tick(&self) {
        let ids: Vec<String> = self.pending.lock().iter().cloned().collect();
        for id in ids {
            let Some(follow) = self.library.follow_get(&id).ok().flatten() else {
                self.pending.lock().remove(&id);
                continue;
            };
            let has_active = self
                .recorder
                .has_active_session_for_follow(&follow.id, &follow.url);
            if !should_start(&follow, has_active) {
                self.pending.lock().remove(&id);
                continue;
            }
            self.try_start(&follow);
        }
    }

    fn try_start(&self, follow: &Follow) {
        match self.recorder.start_follow_recording(
            &follow.id,
            &follow.url,
            follow.plugin_id.as_deref(),
            true,
        ) {
            Ok(_) => {
                self.pending.lock().remove(&follow.id);
            }
            Err(e) if e.code == "CONCURRENCY_LIMIT" => {
                self.pending.lock().insert(follow.id.clone());
            }
            Err(e) => {
                self.pending.lock().remove(&follow.id);
                tracing::warn!(
                    follow_id = %follow.id,
                    code = %e.code,
                    error = %e.message,
                    "auto-record could not start"
                );
            }
        }
    }

    pub fn on_follow_disabled(&self, id: &str) {
        self.pending.lock().remove(id);
    }

    pub fn on_follow_removed(&self, id: &str) {
        self.pending.lock().remove(id);
    }

    /// Called when a session finishes. Manually stopping a recording tied to a follow
    /// suppresses automatic restart until the streamer goes offline or the switch is
    /// toggled back on. Returns true when the follow row changed.
    pub fn on_session_finished(&self, view: &SessionView) -> bool {
        let Some(follow_id) = view.follow_id.as_deref() else {
            return false;
        };
        self.pending.lock().remove(follow_id);
        if view.stop_reason != Some(StopReason::User) {
            return false;
        }
        let Some(follow) = self.library.follow_get(follow_id).ok().flatten() else {
            return false;
        };
        if follow.auto_record_suppressed {
            return false;
        }
        if self
            .library
            .follow_set_auto_suppressed(follow_id, true, &util::now_iso())
            .is_ok()
        {
            tracing::info!(
                follow_id,
                "auto-record suppressed after manual stop until the streamer goes offline"
            );
            true
        } else {
            false
        }
    }
}

fn should_start(follow: &Follow, has_active_session: bool) -> bool {
    follow.auto_record
        && follow.status == "live"
        && !follow.auto_record_suppressed
        && follow.refresh_interval_seconds > 0
        && !has_active_session
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppPaths;
    use crate::ffmpeg::manager::FfmpegManager;
    use crate::media::MediaServer;
    use crate::plugins::manager::PluginManager;

    fn follow(id: &str, status: &str) -> Follow {
        Follow {
            id: id.into(),
            url: format!("https://example.com/{id}"),
            title: "Host".into(),
            author: None,
            avatar_url: None,
            cover_path: None,
            cover_updated_ms: 0,
            cover_checked_ms: 0,
            plugin_id: None,
            plugin_name: None,
            status: status.into(),
            last_error: None,
            refresh_interval_seconds: 60,
            auto_record: true,
            auto_record_suppressed: false,
            last_checked_ms: 0,
            last_checked_at: None,
            added_at: "2026-01-01T00:00:00.000Z".into(),
            updated_at: "2026-01-01T00:00:00.000Z".into(),
            cover_url: None,
        }
    }

    fn service(tmp: &tempfile::TempDir) -> (Arc<Library>, Arc<AutoRecordService>) {
        let paths = AppPaths::new(tmp.path().join("data"), tmp.path().join("out"));
        paths.ensure_dirs().unwrap();
        let library = Arc::new(Library::new(&paths.db_path, paths.thumbnails_dir.clone()).unwrap());
        let media = MediaServer::start(library.clone()).unwrap();
        let plugins = PluginManager::new(paths.clone(), false, crate::net::NetworkConfig::direct()).unwrap();
        let follows = Arc::new(FollowService::new(
            plugins.clone(),
            library.clone(),
            paths.covers_dir.clone(),
            crate::net::NetworkConfig::direct(),
        ));
        let settings = Arc::new(parking_lot::RwLock::new(crate::config::Settings {
            output_dir: paths.default_output_dir.to_string_lossy().to_string(),
            ..crate::config::Settings::default()
        }));
        let ffmpeg = Arc::new(FfmpegManager::new(paths.clone(), None, None));
        let recorder = RecorderManager::new(
            paths,
            settings,
            plugins,
            ffmpeg,
            library.clone(),
            media,
            crate::net::NetworkConfig::direct(),
        );
        let auto = AutoRecordService::new(follows, library.clone(), recorder);
        (library, auto)
    }

    #[test]
    fn start_decision_requires_live_armed_and_idle() {
        let base = follow("f1", "live");
        assert!(should_start(&base, false));
        assert!(
            !should_start(&base, true),
            "active session blocks duplicates"
        );

        let mut offline = base.clone();
        offline.status = "offline".into();
        assert!(!should_start(&offline, false));

        let mut suppressed = base.clone();
        suppressed.auto_record_suppressed = true;
        assert!(!should_start(&suppressed, false));

        let mut disabled = base.clone();
        disabled.auto_record = false;
        assert!(!should_start(&disabled, false));

        let mut no_interval = base;
        no_interval.refresh_interval_seconds = 0;
        assert!(!should_start(&no_interval, false));
    }

    #[test]
    fn offline_refresh_rearms_suppressed_follow() {
        let tmp = tempfile::tempdir().unwrap();
        let (library, auto) = service(&tmp);
        let mut f = follow("f1", "live");
        library.follow_insert(&f).unwrap();
        library
            .follow_set_auto_record("f1", true, "2026-01-01T00:00:00.000Z")
            .unwrap();
        library
            .follow_set_auto_suppressed("f1", true, "2026-01-01T00:00:01.000Z")
            .unwrap();
        f.auto_record_suppressed = true;
        f.status = "offline".into();
        auto.on_follow_refreshed(&f);
        let stored = library.follow_get("f1").unwrap().unwrap();
        assert!(stored.auto_record);
        assert!(!stored.auto_record_suppressed);
    }

    #[test]
    fn manual_stop_suppresses_until_offline() {
        let tmp = tempfile::tempdir().unwrap();
        let (library, auto) = service(&tmp);
        let f = follow("f1", "live");
        library.follow_insert(&f).unwrap();
        library
            .follow_set_auto_record("f1", true, "2026-01-01T00:00:00.000Z")
            .unwrap();
        let view = SessionView {
            id: "s1".into(),
            url: f.url.clone(),
            title: "Host".into(),
            author: None,
            plugin_id: "p".into(),
            plugin_name: "P".into(),
            plugin_version: "1".into(),
            quality_id: "q".into(),
            quality_label: "Q".into(),
            status: crate::recorder::models::SessionStatus::Completed,
            started_at: "2026-01-01T00:00:00.000Z".into(),
            started_at_ms: 0,
            elapsed_ms: 0,
            size_bytes: 0,
            speed: None,
            bitrate_kbps: None,
            runs: 1,
            reconnect_attempt: 0,
            preview_url: None,
            output_path: None,
            recording_id: None,
            playback_url: None,
            error: None,
            error_details: None,
            ended_at: None,
            follow_id: Some("f1".into()),
            auto_started: true,
            stop_reason: Some(StopReason::User),
            skipped_segments: 0,
            finalize_progress: None,
        };
        assert!(auto.on_session_finished(&view));
        assert!(
            library
                .follow_get("f1")
                .unwrap()
                .unwrap()
                .auto_record_suppressed
        );

        // Natural finalization does not suppress.
        let mut natural = view.clone();
        natural.stop_reason = Some(StopReason::Natural);
        library
            .follow_set_auto_suppressed("f1", false, "2026-01-01T00:00:02.000Z")
            .unwrap();
        assert!(!auto.on_session_finished(&natural));
        assert!(
            !library
                .follow_get("f1")
                .unwrap()
                .unwrap()
                .auto_record_suppressed
        );
    }
}
