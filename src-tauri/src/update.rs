use crate::error::{AppError, AppResult};
use crate::state::AppState;
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::json;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::{Update, UpdaterExt};

const CHECK_DEBOUNCE: Duration = Duration::from_secs(5 * 60);
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
const AUTO_INSTALL_POLL: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateInfo {
    pub current_version: String,
    pub version: String,
    pub date: Option<String>,
    pub body: Option<String>,
}

impl AppUpdateInfo {
    fn from_update(update: &Update) -> Self {
        Self {
            current_version: update.current_version.clone(),
            version: update.version.clone(),
            date: update.date.map(|date| date.to_string()),
            body: update.body.clone(),
        }
    }
}

struct CachedCheck {
    at: Instant,
    info: Option<AppUpdateInfo>,
}

pub struct UpdateService {
    last_check: Mutex<Option<CachedCheck>>,
    install_running: AtomicBool,
}

impl Default for UpdateService {
    fn default() -> Self {
        Self::new()
    }
}

impl UpdateService {
    pub fn new() -> Self {
        Self {
            last_check: Mutex::new(None),
            install_running: AtomicBool::new(false),
        }
    }

    /// Check for an application update. Non-forced checks are cached for five minutes
    /// so entering the settings page does not hammer the release endpoint.
    pub async fn check(&self, app: &AppHandle, force: bool) -> AppResult<Option<AppUpdateInfo>> {
        if !force {
            let cached = self.last_check.lock();
            if let Some(snapshot) = cached.as_ref() {
                if snapshot.at.elapsed() < CHECK_DEBOUNCE {
                    return Ok(snapshot.info.clone());
                }
            }
        }

        let info = self.fetch_info(app).await?;
        *self.last_check.lock() = Some(CachedCheck {
            at: Instant::now(),
            info: info.clone(),
        });
        Ok(info)
    }

    /// Return the most recent check result only while it is still fresh.
    pub fn cached_info(&self) -> Option<AppUpdateInfo> {
        let cached = self.last_check.lock();
        cached
            .as_ref()
            .filter(|snapshot| snapshot.at.elapsed() < CHECK_DEBOUNCE)
            .and_then(|snapshot| snapshot.info.clone())
    }

    async fn fetch_info(&self, app: &AppHandle) -> AppResult<Option<AppUpdateInfo>> {
        let update = self.fetch_update(app).await?;
        Ok(update.as_ref().map(AppUpdateInfo::from_update))
    }

    async fn fetch_update(&self, app: &AppHandle) -> AppResult<Option<Update>> {
        let mut builder = app.updater_builder().timeout(CHECK_TIMEOUT);
        if let Some(proxy) = crate::net::proxy() {
            let parsed = url::Url::parse(&proxy).map_err(|error| {
                AppError::new(
                    "UPDATE_CHECK_FAILED",
                    t!("app_update.check_failed", error = error.to_string()).to_string(),
                )
            })?;
            builder = builder.proxy(parsed);
        }
        let updater = builder.build().map_err(check_error)?;
        updater.check().await.map_err(check_error)
    }

    /// Start the one-at-a-time automatic install task when the setting is enabled
    /// and a fresh check has found an update.
    pub fn maybe_schedule_auto_install(
        self: &Arc<Self>,
        app: &AppHandle,
        state: &Arc<AppState>,
        info: Option<&AppUpdateInfo>,
    ) {
        if info.is_none() || !state.settings.read().auto_install_updates {
            return;
        }
        if self
            .install_running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }

        let service = self.clone();
        let app = app.clone();
        let state = state.clone();
        tauri::async_runtime::spawn(async move {
            let result = service.clone().run_auto_install(app.clone(), state).await;
            if let Err(error) = result {
                tracing::warn!(
                    code = %error.code,
                    message = %error.message,
                    "automatic application update failed"
                );
                let _ = app.emit(
                    "app://update-progress",
                    json!({
                        "phase": "error",
                        "downloaded": 0,
                        "total": null,
                        "error": error.message
                    }),
                );
            }
            service.install_running.store(false, Ordering::SeqCst);
        });
    }

    async fn run_auto_install(
        self: Arc<Self>,
        app: AppHandle,
        state: Arc<AppState>,
    ) -> AppResult<()> {
        let Some(update) = self.fetch_update(&app).await? else {
            return Ok(());
        };

        let bytes = download_update(&app, &update).await?;
        let ready = self.wait_until_idle(&app, &state).await?;
        if !ready {
            let _ = app.emit(
                "app://update-progress",
                json!({ "phase": "cancelled", "downloaded": 0, "total": null }),
            );
            return Ok(());
        }

        install_update(&app, &update, &bytes)?;
        Ok(())
    }

    async fn wait_until_idle(&self, app: &AppHandle, state: &Arc<AppState>) -> AppResult<bool> {
        let mut last_snapshot: Option<(usize, usize)> = None;
        loop {
            if state.quitting.load(Ordering::SeqCst) || !state.settings.read().auto_install_updates
            {
                return Ok(false);
            }

            let recordings = state.recorder.active_count();
            let editor_jobs = state
                .editor
                .list_jobs()
                .iter()
                .filter(|job| !job.status.is_terminal())
                .count();
            if recordings == 0 && editor_jobs == 0 {
                return Ok(true);
            }
            if last_snapshot != Some((recordings, editor_jobs)) {
                last_snapshot = Some((recordings, editor_jobs));
                let _ = app.emit(
                    "app://update-progress",
                    json!({
                        "phase": "waiting",
                        "downloaded": 0,
                        "total": null,
                        "recordings": recordings,
                        "editorJobs": editor_jobs
                    }),
                );
            }
            tokio::time::sleep(AUTO_INSTALL_POLL).await;
        }
    }

    /// Manual install path: never interrupt a recording or an export job.
    pub async fn install_now(&self, app: &AppHandle, state: &Arc<AppState>) -> AppResult<()> {
        if state.recorder.active_count() > 0 {
            return Err(AppError::new(
                "UPDATE_BLOCKED",
                t!("app_update.recording_active").to_string(),
            ));
        }
        if state
            .editor
            .list_jobs()
            .iter()
            .any(|job| !job.status.is_terminal())
        {
            return Err(AppError::new(
                "UPDATE_BLOCKED",
                t!("app_update.editor_active").to_string(),
            ));
        }
        if self
            .install_running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(AppError::new(
                "UPDATE_BUSY",
                t!("app_update.busy").to_string(),
            ));
        }

        let result = async {
            let Some(update) = self.fetch_update(app).await? else {
                return Err(AppError::new(
                    "UPDATE_NOT_FOUND",
                    t!("app_update.not_found").to_string(),
                ));
            };

            let bytes = download_update(app, &update).await?;
            install_update(app, &update, &bytes)?;
            Ok(())
        }
        .await;
        self.install_running.store(false, Ordering::SeqCst);
        result
    }
}

async fn download_update(app: &AppHandle, update: &Update) -> AppResult<Vec<u8>> {
    let downloaded = Arc::new(AtomicU64::new(0));
    let last_emit = Arc::new(std::sync::Mutex::new(Instant::now()));
    let version = update.version.clone();
    let app_progress = app.clone();
    let downloaded_for_callback = downloaded.clone();

    let bytes = update
        .download(
            move |chunk_length, total| {
                let current = downloaded_for_callback
                    .fetch_add(chunk_length as u64, Ordering::Relaxed)
                    + chunk_length as u64;
                let should_emit = {
                    let Ok(mut last) = last_emit.lock() else {
                        return;
                    };
                    if last.elapsed() >= Duration::from_millis(200) {
                        *last = Instant::now();
                        true
                    } else {
                        false
                    }
                };
                if should_emit {
                    let _ = app_progress.emit(
                        "app://update-progress",
                        json!({
                            "phase": "downloading",
                            "downloaded": current,
                            "total": total,
                            "version": version
                        }),
                    );
                }
            },
            || {},
        )
        .await
        .map_err(install_error)?;

    let total = bytes.len() as u64;
    let _ = app.emit(
        "app://update-progress",
        json!({
            "phase": "ready",
            "downloaded": total,
            "total": total,
            "version": update.version
        }),
    );
    Ok(bytes)
}

fn install_update(app: &AppHandle, update: &Update, bytes: &[u8]) -> AppResult<()> {
    let _ = app.emit(
        "app://update-progress",
        json!({
            "phase": "installing",
            "downloaded": bytes.len() as u64,
            "total": bytes.len() as u64,
            "version": update.version
        }),
    );
    // On Windows the updater spawns the installer and exits with `std::process::exit(0)`, which
    // skips `RunEvent::Exit` where the window-state plugin normally persists the geometry.
    #[cfg(windows)]
    {
        use tauri_plugin_window_state::AppHandleExt;
        let _ = app.save_window_state(crate::WINDOW_STATE_FLAGS);
    }
    update.install(bytes).map_err(install_error)?;

    #[cfg(not(windows))]
    {
        let _ = app.emit(
            "app://update-progress",
            json!({
                "phase": "done",
                "downloaded": bytes.len() as u64,
                "total": bytes.len() as u64,
                "version": update.version
            }),
        );
        app.request_restart();
    }

    Ok(())
}

fn check_error(error: impl std::fmt::Display) -> AppError {
    AppError::new(
        "UPDATE_CHECK_FAILED",
        t!("app_update.check_failed", error = error.to_string()).to_string(),
    )
}

fn install_error(error: impl std::fmt::Display) -> AppError {
    AppError::new(
        "UPDATE_INSTALL_FAILED",
        t!("app_update.install_failed", error = error.to_string()).to_string(),
    )
}

/// Check once shortly after launch and notify the UI when a newer version exists.
/// Errors are intentionally quiet: a background check must never interrupt usage.
pub fn spawn_startup_check(app: AppHandle, state: Arc<AppState>) {
    let _ = std::thread::Builder::new()
        .name("app-update-check".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_secs(10));
            if state.quitting.load(Ordering::SeqCst) {
                return;
            }
            match tauri::async_runtime::block_on(state.updates.check(&app, false)) {
                Ok(Some(info)) => {
                    let _ = app.emit("app://update-available", &info);
                    state
                        .updates
                        .maybe_schedule_auto_install(&app, &state, Some(&info));
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::debug!(
                        code = %error.code,
                        message = %error.message,
                        "startup application update check failed"
                    );
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_update_info_serializes_with_camel_case_keys() {
        let info = AppUpdateInfo {
            current_version: "0.1.0".into(),
            version: "0.2.0".into(),
            date: None,
            body: Some("notes".into()),
        };
        let value = serde_json::to_value(&info).expect("serialize update info");
        assert_eq!(value["currentVersion"], "0.1.0");
        assert_eq!(value["version"], "0.2.0");
        assert!(value.get("current_version").is_none());
    }
}
