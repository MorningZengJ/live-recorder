use crate::config::{ensure_output_dir, save_settings as persist_settings, Settings};
use crate::editor::models::{EditJobView, ExportRequest, MediaInfo, TrimRequest};
use crate::error::{AppError, AppResult};
use crate::ffmpeg::download::{fetch_latest_release, install_release};
use crate::ffmpeg::manager::FfmpegStatus;
use crate::ffmpeg::probe::probe_media;
use crate::follows::{FollowMutationResult, FollowRefreshSummary};
use crate::library::{Follow, FollowGroupSetting, Recording};
use crate::plugins::models::{LoadedPluginView, PluginReloadResult, StagedPluginInfo};
use crate::recorder::models::{RecoveryAction, RecoveryItem, SessionView};
use crate::state::{request_quit, AppState};
use crate::store::github::{StoreSearchResult, StoreUpdate};
use serde::Serialize;
use serde_json::json;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_dialog::DialogExt;

async fn run_blocking<T, F>(f: F) -> AppResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> AppResult<T> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| {
        AppError::internal(t!("app.backend_task_failed", error = e.to_string()).to_string())
    })?
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bootstrap {
    pub settings: Settings,
    pub plugins: Vec<LoadedPluginView>,
    pub sessions: Vec<SessionView>,
    pub recoveries: Vec<RecoveryItem>,
    pub ffmpeg: FfmpegStatus,
    pub library: Vec<Recording>,
    pub follows: Vec<Follow>,
    pub follow_group_settings: Vec<FollowGroupSetting>,
    pub media_base: String,
    pub github_token_set: bool,
    pub app_version: String,
    pub data_dir: String,
    pub resolved_language: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanguageView {
    pub preference: String,
    pub resolved: String,
}

fn library_with_urls(state: &AppState, query: Option<String>) -> AppResult<Vec<Recording>> {
    let mut items = state.library.list(query.as_deref())?;
    for rec in &mut items {
        if rec.thumbnail_path.is_some() {
            rec.thumbnail_url = Some(state.media.thumbnail_url(&rec.id));
        }
    }
    Ok(items)
}

fn decorate_follow(state: &AppState, mut follow: Follow) -> Follow {
    if let Some(cover) = &follow.cover_path {
        if Path::new(cover).is_file() {
            follow.cover_url = Some(format!(
                "{}?v={}",
                state.media.follow_cover_url(&follow.id),
                follow.cover_updated_ms
            ));
        }
    }
    follow
}

fn follows_with_urls(state: &AppState) -> AppResult<Vec<Follow>> {
    let items = state.library.follow_list()?;
    Ok(items
        .into_iter()
        .map(|follow| decorate_follow(state, follow))
        .collect())
}

#[tauri::command]
pub async fn get_bootstrap(state: State<'_, Arc<AppState>>) -> AppResult<Bootstrap> {
    let state = state.inner().clone();
    run_blocking(move || {
        let ffmpeg = state.ffmpeg.status();
        let library = library_with_urls(&state, None)?;
        let follows = follows_with_urls(&state)?;
        let follow_group_settings = state.library.follow_group_settings()?;
        Ok(Bootstrap {
            settings: state.settings.read().clone(),
            plugins: state.plugins.list_views(),
            sessions: state.recorder.sessions_snapshot(),
            recoveries: state.recorder.list_recoveries(),
            ffmpeg,
            library,
            follows,
            follow_group_settings,
            media_base: state.media.base_url(),
            github_token_set: state.store.has_token(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            data_dir: state.paths.data_dir.to_string_lossy().to_string(),
            resolved_language: crate::i18n::current_locale(),
        })
    })
    .await
}

#[tauri::command]
pub async fn resolve_url(
    state: State<'_, Arc<AppState>>,
    url: String,
) -> AppResult<crate::plugins::models::ResolvedStream> {
    let state = state.inner().clone();
    run_blocking(move || state.plugins.resolve(&url).map(|o| o.stream)).await
}

#[tauri::command]
pub async fn start_recording(
    state: State<'_, Arc<AppState>>,
    url: String,
    plugin_id: String,
    quality_id: Option<String>,
) -> AppResult<SessionView> {
    let state = state.inner().clone();
    run_blocking(move || {
        state
            .recorder
            .start_recording(&url, &plugin_id, quality_id.as_deref())
    })
    .await
}

#[tauri::command]
pub async fn follow_start_recording(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> AppResult<SessionView> {
    let state = state.inner().clone();
    run_blocking(move || {
        let follow = state
            .library
            .follow_get(&id)?
            .ok_or_else(|| AppError::not_found(t!("nouns.follow_item")))?;
        state.recorder.start_follow_recording(
            &follow.id,
            &follow.url,
            follow.plugin_id.as_deref(),
            false,
        )
    })
    .await
}

#[tauri::command]
pub fn stop_recording(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    state.recorder.stop_recording(&id)
}

#[tauri::command]
pub fn stop_all_recordings(state: State<'_, Arc<AppState>>) {
    state.recorder.request_stop_all();
}

#[tauri::command]
pub fn dismiss_session(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    state.recorder.dismiss_session(&id)
}

#[tauri::command]
pub async fn recovery_action(
    state: State<'_, Arc<AppState>>,
    id: String,
    action: RecoveryAction,
) -> AppResult<()> {
    let state = state.inner().clone();
    run_blocking(move || state.recorder.recover(&id, action)).await
}

#[tauri::command]
pub async fn library_list(
    state: State<'_, Arc<AppState>>,
    query: Option<String>,
) -> AppResult<Vec<Recording>> {
    let state = state.inner().clone();
    run_blocking(move || library_with_urls(&state, query)).await
}

#[tauri::command]
pub async fn library_delete(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    id: String,
) -> AppResult<()> {
    let state = state.inner().clone();
    run_blocking(move || {
        state.library.delete(&id)?;
        Ok(())
    })
    .await?;
    let _ = app.emit("library://changed", ());
    Ok(())
}

#[tauri::command]
pub async fn library_open_file(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    let state = state.inner().clone();
    run_blocking(move || {
        let rec = state
            .library
            .get(&id)?
            .ok_or_else(|| AppError::not_found(t!("nouns.recording_file")))?;
        open_with_system(Path::new(&rec.output_path))
    })
    .await
}

#[tauri::command]
pub async fn library_reveal_file(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    let state = state.inner().clone();
    run_blocking(move || {
        let rec = state
            .library
            .get(&id)?
            .ok_or_else(|| AppError::not_found(t!("nouns.recording_file")))?;
        reveal_in_file_manager(Path::new(&rec.output_path))
    })
    .await
}

// ---------------------------------------------------------------------------
// Library editor (trim / concat / multi-track timeline)
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn editor_probe_source(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> AppResult<MediaInfo> {
    let state = state.inner().clone();
    run_blocking(move || {
        let rec = state.library.get(&id)?.ok_or_else(|| {
            AppError::new("SOURCE_MISSING", t!("commands.source_missing").to_string())
        })?;
        let path = Path::new(&rec.output_path);
        if !path.is_file() {
            return Err(AppError::new(
                "SOURCE_MISSING",
                t!("commands.source_file_missing", title = rec.title.clone()).to_string(),
            ));
        }
        let tools = state.ffmpeg.tools()?;
        let probe = probe_media(&tools.ffprobe, path).map_err(|e| {
            AppError::new(
                "SOURCE_UNREADABLE",
                t!(
                    "commands.source_unreadable",
                    title = rec.title.clone(),
                    error = e.to_string()
                )
                .to_string(),
            )
        })?;
        Ok(MediaInfo::from_probe(&id, &probe))
    })
    .await
}

#[tauri::command]
pub fn editor_start_export(
    state: State<'_, Arc<AppState>>,
    request: ExportRequest,
) -> AppResult<EditJobView> {
    state.editor.start_export(request)
}

#[tauri::command]
pub fn editor_start_trim(
    state: State<'_, Arc<AppState>>,
    request: TrimRequest,
) -> AppResult<EditJobView> {
    state.editor.start_trim(request)
}

#[tauri::command]
pub fn editor_cancel_job(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    state.editor.cancel_job(&id)
}

#[tauri::command]
pub fn editor_list_jobs(state: State<'_, Arc<AppState>>) -> Vec<EditJobView> {
    state.editor.list_jobs()
}

// ---------------------------------------------------------------------------
// Follows (local watchlist)
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn follow_add(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    url: String,
) -> AppResult<FollowMutationResult> {
    let app_state = state.inner().clone();
    let task_state = app_state.clone();
    let mut result = run_blocking(move || {
        let result = task_state.follows.add(&url)?;
        task_state.auto_record.on_follow_refreshed(&result.follow);
        Ok(result)
    })
    .await?;
    result.follow = decorate_follow(&app_state, result.follow);
    let _ = app.emit("follows://changed", ());
    Ok(result)
}

#[tauri::command]
pub async fn follow_refresh(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    id: String,
) -> AppResult<FollowMutationResult> {
    let app_state = state.inner().clone();
    let task_state = app_state.clone();
    let mut result = run_blocking(move || {
        let result = task_state.follows.refresh(&id)?;
        task_state.auto_record.on_follow_refreshed(&result.follow);
        Ok(result)
    })
    .await?;
    result.follow = decorate_follow(&app_state, result.follow);
    let _ = app.emit("follows://changed", ());
    Ok(result)
}

#[tauri::command]
pub async fn follow_remove(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    id: String,
) -> AppResult<()> {
    let task_state = state.inner().clone();
    run_blocking(move || {
        task_state.follows.remove(&id)?;
        task_state.auto_record.on_follow_removed(&id);
        Ok(())
    })
    .await?;
    let _ = app.emit("follows://changed", ());
    Ok(())
}

#[tauri::command]
pub async fn follow_refresh_group(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    plugin_id: Option<String>,
) -> AppResult<FollowRefreshSummary> {
    let task_state = state.inner().clone();
    let outcome = run_blocking(move || {
        let outcome = task_state.follows.refresh_group(plugin_id.as_deref())?;
        for follow in &outcome.refreshed {
            task_state.auto_record.on_follow_refreshed(follow);
        }
        Ok(outcome)
    })
    .await?;
    let _ = app.emit("follows://changed", ());
    Ok(outcome.summary)
}

#[tauri::command]
pub async fn follow_refresh_all(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> AppResult<FollowRefreshSummary> {
    let task_state = state.inner().clone();
    let outcome = run_blocking(move || {
        let outcome = task_state.follows.refresh_all()?;
        for follow in &outcome.refreshed {
            task_state.auto_record.on_follow_refreshed(follow);
        }
        Ok(outcome)
    })
    .await?;
    let _ = app.emit("follows://changed", ());
    Ok(outcome.summary)
}

#[tauri::command]
pub async fn follow_set_group_interval(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    plugin_id: Option<String>,
    interval_seconds: i64,
) -> AppResult<FollowGroupSetting> {
    let task_state = state.inner().clone();
    let setting = run_blocking(move || {
        let setting = task_state
            .follows
            .set_group_interval(plugin_id.as_deref(), interval_seconds)?;
        // Turning the interval off disarms auto-record for the group; turning it on should
        // let the scheduler evaluate the group's follows again.
        if let Ok(follows) = task_state.library.follow_list() {
            for follow in follows
                .into_iter()
                .filter(|f| f.plugin_id == setting.plugin_id)
            {
                task_state.auto_record.on_follow_refreshed(&follow);
            }
        }
        Ok(setting)
    })
    .await?;
    let _ = app.emit("follows://changed", ());
    Ok(setting)
}

#[tauri::command]
pub async fn follow_set_auto_record(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    id: String,
    enabled: bool,
) -> AppResult<Follow> {
    let app_state = state.inner().clone();
    let task_state = app_state.clone();
    let follow = run_blocking(move || {
        let follow = task_state.follows.set_auto_record(&id, enabled)?;
        if enabled {
            // Catch a stream that is already live immediately instead of waiting a full interval.
            let refreshed = task_state.follows.refresh_status(&id)?;
            task_state
                .auto_record
                .on_follow_refreshed(&refreshed.follow);
            Ok(refreshed.follow)
        } else {
            task_state.auto_record.on_follow_disabled(&id);
            Ok(follow)
        }
    })
    .await?;
    let follow = decorate_follow(&app_state, follow);
    let _ = app.emit("follows://changed", ());
    Ok(follow)
}

fn open_target_with_system(target: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let operation: Vec<u16> = "open\0".encode_utf16().collect();
        let target_wide: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                operation.as_ptr(),
                target_wide.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if (result as isize) <= 32 {
            return Err("ShellExecute failed".to_string());
        }
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(target)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(target)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn open_with_system(path: &Path) -> AppResult<()> {
    if !path.exists() {
        return Err(AppError::new(
            "FILE_MISSING",
            t!("commands.file_missing").to_string(),
        ));
    }
    open_target_with_system(&path.to_string_lossy()).map_err(|e| {
        AppError::internal(
            t!(
                "commands.open_with_system_failed_error",
                error = e.to_string()
            )
            .to_string(),
        )
    })
}

/// Only http(s) URLs are allowed to be handed to the system browser.
fn validate_external_url(input: &str) -> AppResult<String> {
    let parsed = url::Url::parse(input.trim())
        .map_err(|_| AppError::invalid_input(t!("commands.invalid_external_url").to_string()))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(AppError::invalid_input(
            t!("commands.invalid_external_url").to_string(),
        ));
    }
    Ok(parsed.to_string())
}

#[tauri::command]
pub fn open_external_url(url: String) -> AppResult<()> {
    let target = validate_external_url(&url)?;
    open_target_with_system(&target)
        .map_err(|_| AppError::internal(t!("commands.open_external_failed").to_string()))
}

fn reveal_in_file_manager(path: &Path) -> AppResult<()> {
    if !path.exists() {
        return Err(AppError::new(
            "FILE_MISSING",
            t!("commands.file_missing").to_string(),
        ));
    }
    #[cfg(windows)]
    {
        let arg = format!("/select,{}", path.display());
        let res = std::process::Command::new("explorer.exe").arg(&arg).spawn();
        if res.is_err() {
            let parent = path.parent().unwrap_or(path);
            std::process::Command::new("explorer.exe")
                .arg(parent)
                .spawn()
                .ok();
        }
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn()
            .ok();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let parent = path.parent().unwrap_or(path);
        std::process::Command::new("xdg-open")
            .arg(parent)
            .spawn()
            .ok();
    }
    Ok(())
}

#[tauri::command]
pub async fn quit_app(app: AppHandle, state: State<'_, Arc<AppState>>) -> AppResult<()> {
    request_quit(&app, state.inner());
    Ok(())
}

/// Starts moving the window from the custom title bar.
///
/// On Windows this posts `WM_NCLBUTTONDOWN`/`HTCAPTION` directly instead of calling
/// `WebviewWindow::start_dragging()`: tao's implementation latches an internal `dragging` guard
/// when the posted message is handled after the mouse button was already released (common for the
/// first click of a double-click, which travels through the webview and IPC), and silently
/// ignores every later drag until a resize loop clears it. Posting the message directly has no
/// such latch; a stale call is simply a no-op for Windows.
#[tauri::command]
pub fn start_window_drag(window: tauri::WebviewWindow) -> AppResult<()> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, ReleaseCapture, VK_LBUTTON,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetCursorPos, PostMessageW, HTCAPTION, WM_NCLBUTTONDOWN,
        };

        let hwnd = window.hwnd().map_err(|e| AppError::internal(e.to_string()))?;
        let hwnd = hwnd.0 as isize;

        window
            .run_on_main_thread(move || {
                // A late call after the button was released must not start a move loop on the
                // next click; Windows would treat that as a fresh caption drag.
                if (unsafe { GetAsyncKeyState(VK_LBUTTON as i32) } as u16 & 0x8000) == 0 {
                    return;
                }
                let mut point = POINT { x: 0, y: 0 };
                if unsafe { GetCursorPos(&mut point) } == 0 {
                    return;
                }
                let lparam = (((point.y as u32 & 0xFFFF) << 16) | (point.x as u32 & 0xFFFF)) as isize;
                unsafe {
                    let _ = ReleaseCapture();
                    let _ = PostMessageW(
                        hwnd as *mut core::ffi::c_void,
                        WM_NCLBUTTONDOWN,
                        HTCAPTION as usize,
                        lparam,
                    );
                }
            })
            .map_err(|e| AppError::internal(e.to_string()))?;
        Ok(())
    }

    #[cfg(not(windows))]
    {
        window
            .start_dragging()
            .map_err(|e| AppError::internal(e.to_string()))
    }
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn save_settings(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    mut settings: Settings,
) -> AppResult<Settings> {
    let state = state.inner().clone();
    settings.validate_and_normalize()?;
    ensure_output_dir(&settings.output_dir)?;
    let previous_autostart = state.settings.read().autostart;
    if settings.autostart != previous_autostart {
        let result = if settings.autostart {
            app.autolaunch().enable()
        } else {
            app.autolaunch().disable()
        };
        if let Err(e) = result {
            return Err(AppError::new(
                "AUTOSTART",
                t!("app.autostart_failed", error = e.to_string()).to_string(),
            ));
        }
    }
    // Apply credential changes first so the resolved proxy set sees the new passwords.
    let secrets = crate::net::KeyringStore;
    settings.proxy.apply_password_updates(&secrets)?;
    let resolved_proxy = crate::net::ResolvedProxySet::from_settings(&settings.proxy, &secrets)?;
    persist_settings(&state.paths, &settings)?;
    state
        .ffmpeg
        .set_custom_path(settings.ffmpeg_custom_path.clone());
    // Only override the active managed version when one is specified; detection still falls back
    // to the newest installed managed version.
    state
        .ffmpeg
        .set_active_managed(settings.active_managed_ffmpeg.clone());
    state.network.set(resolved_proxy);
    *state.settings.write() = settings.clone();
    crate::i18n::apply(&settings.language);
    crate::state::sync_keep_awake(&app);
    let _ = crate::state::rebuild_tray_menu(&app);
    if settings.auto_install_updates {
        let cached = state.updates.cached_info();
        state
            .updates
            .maybe_schedule_auto_install(&app, &state, cached.as_ref());
    }
    Ok(settings)
}

#[tauri::command]
pub async fn test_proxy(
    state: State<'_, Arc<AppState>>,
    scope: crate::net::ProxyScope,
    profile: crate::net::ProxyProfile,
    target: Option<String>,
) -> AppResult<crate::net::ProxyTestResult> {
    let state = state.inner().clone();
    run_blocking(move || {
        let secrets = crate::net::KeyringStore;
        let (effective_scope, effective_profile) =
            if profile.mode == crate::net::ProxyMode::Inherit {
                (
                    crate::net::ProxyScope::Default,
                    state.settings.read().proxy.default.clone(),
                )
            } else {
                (scope, profile)
            };
        let config = effective_profile.resolve(effective_scope, &secrets)?;
        let target = crate::net::probe::resolve_target(target.as_deref())?;
        crate::net::probe::run(&config, &target, std::time::Duration::from_secs(8))
    })
    .await
}

#[tauri::command]
pub async fn set_language(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    language: String,
) -> AppResult<LanguageView> {
    let state = state.inner().clone();
    run_blocking(move || {
        let preference = crate::i18n::normalize_preference(&language).to_string();
        {
            let mut settings = state.settings.write();
            let mut next = settings.clone();
            next.language = preference.clone();
            persist_settings(&state.paths, &next)?;
            *settings = next;
        }
        let resolved = crate::i18n::apply(&preference).to_string();
        Ok(LanguageView {
            preference,
            resolved,
        })
    })
    .await
    .inspect(|_| {
        let _ = crate::state::rebuild_tray_menu(&app);
    })
}

#[tauri::command]
pub async fn pick_output_dir(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> AppResult<Option<String>> {
    let current = state.settings.read().output_dir.clone();
    run_blocking(move || {
        let mut builder = app
            .dialog()
            .file()
            .set_title(t!("dialog.choose_output_dir").to_string());
        if !current.is_empty() && Path::new(&current).is_dir() {
            builder = builder.set_directory(&current);
        }
        match builder.blocking_pick_folder() {
            Some(folder) => {
                let path = folder.into_path().map_err(|e| {
                    AppError::invalid_input(
                        t!(
                            "settings_validation.read_selected_dir_failed",
                            error = e.to_string()
                        )
                        .to_string(),
                    )
                })?;
                Ok(Some(path.to_string_lossy().to_string()))
            }
            None => Ok(None),
        }
    })
    .await
}

// ---------------------------------------------------------------------------
// Plugins
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn pick_plugin_zip(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> AppResult<Option<StagedPluginInfo>> {
    let state = state.inner().clone();
    let app_for_blocking = app.clone();
    run_blocking(move || {
        let zip_filter = t!("dialog.plugin_zip_filter").to_string();
        let Some(picked) = app
            .dialog()
            .file()
            .set_title(t!("dialog.choose_plugin_zip").to_string())
            .add_filter(&zip_filter, &["zip"])
            .blocking_pick_file()
        else {
            return Ok(None);
        };
        let path = picked.into_path().map_err(|e| {
            AppError::invalid_input(
                t!(
                    "settings_validation.read_selected_file_failed",
                    error = e.to_string()
                )
                .to_string(),
            )
        })?;
        let _ = app_for_blocking.emit(
            "plugins://install-progress",
            json!({ "kind": "zip", "phase": "starting", "current": 0, "total": null }),
        );
        let mut on_progress = |stage: crate::plugins::installer::StageProgress| {
            let payload = match stage {
                crate::plugins::installer::StageProgress::Extracting { done, total } => json!({
                    "kind": "zip",
                    "phase": "extracting",
                    "current": done,
                    "total": total
                }),
                crate::plugins::installer::StageProgress::Validating => json!({
                    "kind": "zip",
                    "phase": "validating",
                    "current": 0,
                    "total": null
                }),
                crate::plugins::installer::StageProgress::Copying { .. } => return,
            };
            let _ = app_for_blocking.emit("plugins://install-progress", payload);
        };
        match state
            .plugins
            .inspect_local_zip_with_progress(&path, &mut on_progress)
        {
            Ok(info) => {
                let _ = app_for_blocking.emit(
                    "plugins://install-progress",
                    json!({ "kind": "zip", "phase": "done", "current": 0, "total": null }),
                );
                Ok(Some(info))
            }
            Err(e) => {
                let _ = app_for_blocking.emit(
                    "plugins://install-progress",
                    json!({
                        "kind": "zip",
                        "phase": "error",
                        "current": 0,
                        "total": null,
                        "error": e.message
                    }),
                );
                Err(e)
            }
        }
    })
    .await
}

#[tauri::command]
pub async fn pick_plugin_folder(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    link: bool,
) -> AppResult<Option<StagedPluginInfo>> {
    let state = state.inner().clone();
    let app_for_blocking = app.clone();
    run_blocking(move || {
        let title = if link {
            t!("dialog.choose_linked_plugin_dir").to_string()
        } else {
            t!("dialog.choose_plugin_dir").to_string()
        };
        let Some(picked) = app.dialog().file().set_title(title).blocking_pick_folder() else {
            return Ok(None);
        };
        let path = picked.into_path().map_err(|e| {
            AppError::invalid_input(
                t!(
                    "settings_validation.read_selected_dir_failed",
                    error = e.to_string()
                )
                .to_string(),
            )
        })?;
        let kind = if link { "linked" } else { "folder" };
        let _ = app_for_blocking.emit(
            "plugins://install-progress",
            json!({ "kind": kind, "phase": "starting", "current": 0, "total": null }),
        );
        let result = if link {
            state.plugins.inspect_linked_folder(&path).map(Some)
        } else {
            let mut on_progress = |stage: crate::plugins::installer::StageProgress| {
                let payload = match stage {
                    crate::plugins::installer::StageProgress::Copying {
                        bytes_done,
                        bytes_total,
                        ..
                    } => json!({
                        "kind": "folder",
                        "phase": "copying",
                        "current": bytes_done,
                        "total": bytes_total
                    }),
                    crate::plugins::installer::StageProgress::Validating => json!({
                        "kind": "folder",
                        "phase": "validating",
                        "current": 0,
                        "total": null
                    }),
                    crate::plugins::installer::StageProgress::Extracting { .. } => return,
                };
                let _ = app_for_blocking.emit("plugins://install-progress", payload);
            };
            state
                .plugins
                .inspect_local_folder_with_progress(&path, &mut on_progress)
                .map(Some)
        };
        match result {
            Ok(info) => {
                let _ = app_for_blocking.emit(
                    "plugins://install-progress",
                    json!({ "kind": kind, "phase": "done", "current": 0, "total": null }),
                );
                Ok(info)
            }
            Err(e) => {
                let _ = app_for_blocking.emit(
                    "plugins://install-progress",
                    json!({
                        "kind": kind,
                        "phase": "error",
                        "current": 0,
                        "total": null,
                        "error": e.message
                    }),
                );
                Err(e)
            }
        }
    })
    .await
}

#[tauri::command]
pub async fn activate_staged(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    staging_id: String,
    approved_network: Vec<String>,
) -> AppResult<PluginReloadResult> {
    let state = state.inner().clone();
    let app_for_blocking = app.clone();
    run_blocking(move || {
        let _ = app_for_blocking.emit(
            "plugins://install-progress",
            json!({
                "kind": "activate",
                "stagingId": staging_id.as_str(),
                "phase": "activating",
                "current": 0,
                "total": null
            }),
        );
        match state.plugins.activate_staged(&staging_id, approved_network) {
            Ok(result) => {
                let _ = app_for_blocking.emit(
                    "plugins://install-progress",
                    json!({
                        "kind": "activate",
                        "stagingId": staging_id.as_str(),
                        "phase": "done",
                        "current": 0,
                        "total": null
                    }),
                );
                Ok(result)
            }
            Err(e) => {
                let _ = app_for_blocking.emit(
                    "plugins://install-progress",
                    json!({
                        "kind": "activate",
                        "stagingId": staging_id.as_str(),
                        "phase": "error",
                        "current": 0,
                        "total": null,
                        "error": e.message
                    }),
                );
                Err(e)
            }
        }
    })
    .await
}

#[tauri::command]
pub fn discard_staged(state: State<'_, Arc<AppState>>, staging_id: String) {
    state.plugins.discard_staged(&staging_id);
}

#[tauri::command]
pub fn set_plugin_enabled(
    state: State<'_, Arc<AppState>>,
    id: String,
    enabled: bool,
) -> AppResult<()> {
    state.plugins.set_enabled(&id, enabled)
}

#[tauri::command]
pub fn remove_plugin(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    state.plugins.remove_plugin(&id)?;
    state.plugins.restart_watcher();
    Ok(())
}

#[tauri::command]
pub fn reorder_plugins(state: State<'_, Arc<AppState>>, ids: Vec<String>) -> AppResult<()> {
    state.plugins.reorder_plugins(&ids)
}

#[tauri::command]
pub async fn reload_plugin(
    state: State<'_, Arc<AppState>>,
    id: String,
    approved_network: Option<Vec<String>>,
) -> AppResult<PluginReloadResult> {
    let state = state.inner().clone();
    run_blocking(move || state.plugins.reload_plugin(&id, approved_network)).await
}

// ---------------------------------------------------------------------------
// GitHub store
// ---------------------------------------------------------------------------

fn apply_installed_flags(state: &AppState, result: &mut StoreSearchResult) {
    let views = state.plugins.list_views();
    for item in result
        .items
        .iter_mut()
        .chain(result.private_items.iter_mut())
    {
        if let Some(v) = views.iter().find(|v| {
            v.source.kind == "store" && v.source.repo.as_deref() == Some(item.repo.as_str())
        }) {
            item.installed = true;
            item.installed_version = Some(v.version.clone());
            item.latest_tag = v.source.release_tag.clone();
        } else {
            item.installed = false;
            item.installed_version = None;
            item.latest_tag = None;
            item.update_available = false;
        }
    }
}

#[tauri::command]
pub fn store_cached_search(
    state: State<'_, Arc<AppState>>,
    query: String,
    page: Option<u32>,
) -> Option<StoreSearchResult> {
    let mut result = state.store.cached_search(&query, page.unwrap_or(1))?;
    apply_installed_flags(state.inner(), &mut result);
    Some(result)
}

#[tauri::command]
pub async fn store_search(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    query: String,
    page: Option<u32>,
    force: Option<bool>,
) -> AppResult<StoreSearchResult> {
    let state = state.inner().clone();
    let app_for_blocking = app.clone();
    run_blocking(move || {
        let mut on_step = |step: crate::store::github::StoreSearchStep| {
            let payload = match step {
                crate::store::github::StoreSearchStep::Public => {
                    json!({ "phase": "public", "done": 0, "total": 0 })
                }
                crate::store::github::StoreSearchStep::Private => {
                    json!({ "phase": "private", "done": 0, "total": 0 })
                }
                crate::store::github::StoreSearchStep::Downloads { done, total } => {
                    json!({ "phase": "downloads", "done": done, "total": total })
                }
                crate::store::github::StoreSearchStep::Done => {
                    json!({ "phase": "done", "done": 0, "total": 0 })
                }
            };
            let _ = app_for_blocking.emit("store://search-progress", payload);
        };
        let mut result = state.store.search_with_cache_with_progress(
            &query,
            page.unwrap_or(1),
            force.unwrap_or(false),
            &mut on_step,
        )?;
        apply_installed_flags(&state, &mut result);
        Ok(result)
    })
    .await
}

#[tauri::command]
pub async fn store_inspect(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    repo: String,
) -> AppResult<StagedPluginInfo> {
    let state = state.inner().clone();
    let app_for_blocking = app.clone();
    run_blocking(move || {
        let repo_for_event = repo.clone();
        let mut on_progress = |progress: crate::store::github::PluginInstallProgress| {
            let payload = match progress {
                crate::store::github::PluginInstallProgress::Resolving => json!({
                    "kind": "store",
                    "repo": repo_for_event.as_str(),
                    "phase": "resolving",
                    "current": 0,
                    "total": null
                }),
                crate::store::github::PluginInstallProgress::Downloading { downloaded, total } => {
                    json!({
                        "kind": "store",
                        "repo": repo_for_event.as_str(),
                        "phase": "downloading",
                        "current": downloaded,
                        "total": total
                    })
                }
                crate::store::github::PluginInstallProgress::Extracting { done, total } => json!({
                    "kind": "store",
                    "repo": repo_for_event.as_str(),
                    "phase": "extracting",
                    "current": done,
                    "total": total
                }),
                crate::store::github::PluginInstallProgress::Validating => json!({
                    "kind": "store",
                    "repo": repo_for_event.as_str(),
                    "phase": "validating",
                    "current": 0,
                    "total": null
                }),
            };
            let _ = app_for_blocking.emit("plugins://install-progress", payload);
        };
        match state
            .store
            .inspect_repo_with_progress(&state.plugins, &repo, &mut on_progress)
        {
            Ok(info) => {
                let _ = app_for_blocking.emit(
                    "plugins://install-progress",
                    json!({
                        "kind": "store",
                        "repo": repo.as_str(),
                        "phase": "done",
                        "current": 0,
                        "total": null
                    }),
                );
                Ok(info)
            }
            Err(e) => {
                let _ = app_for_blocking.emit(
                    "plugins://install-progress",
                    json!({
                        "kind": "store",
                        "repo": repo.as_str(),
                        "phase": "error",
                        "current": 0,
                        "total": null,
                        "error": e.message
                    }),
                );
                Err(e)
            }
        }
    })
    .await
}

pub(crate) type InstalledStorePlugin = (String, String, Option<String>, Option<String>);

/// Installed store plugins as (plugin_id, repo, current release tag, installed version).
pub(crate) fn installed_store_plugins(state: &AppState) -> Vec<InstalledStorePlugin> {
    let views = state.plugins.list_views();
    views
        .iter()
        .filter(|v| v.loaded && v.source.kind == "store")
        .filter_map(|v| {
            let repo = v.source.repo.clone()?;
            Some((
                v.id.clone(),
                repo,
                v.source.release_tag.clone(),
                Some(v.version.clone()),
            ))
        })
        .collect()
}

#[tauri::command]
pub async fn store_check_updates(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    force: Option<bool>,
) -> AppResult<Vec<StoreUpdate>> {
    let state = state.inner().clone();
    let app_for_blocking = app.clone();
    run_blocking(move || {
        let installed = installed_store_plugins(&state);
        let mut on_progress = |done: usize, total: usize, repo: &str| {
            let _ = app_for_blocking.emit(
                "store://updates-progress",
                json!({ "done": done, "total": total, "repo": repo }),
            );
        };
        Ok(state.store.check_updates_cached_with_progress(
            &installed,
            force.unwrap_or(true),
            &mut on_progress,
        ))
    })
    .await
}

#[tauri::command]
pub async fn store_icons(
    state: State<'_, Arc<AppState>>,
    repos: Vec<String>,
    force: Option<bool>,
) -> AppResult<HashMap<String, String>> {
    let state = state.inner().clone();
    run_blocking(move || Ok(state.store.icons_for(&repos, force.unwrap_or(false)))).await
}

#[tauri::command]
pub async fn set_github_token(
    state: State<'_, Arc<AppState>>,
    token: Option<String>,
) -> AppResult<bool> {
    let state = state.inner().clone();
    run_blocking(move || {
        state.store.set_token(token.as_deref())?;
        Ok(state.store.has_token())
    })
    .await
}

// ---------------------------------------------------------------------------
// ffmpeg management
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FfmpegUpdateInfo {
    pub current_version: Option<String>,
    pub latest_tag: String,
    pub asset_name: String,
    pub asset_size: u64,
    pub html_url: Option<String>,
    pub update_available: bool,
    pub installed_versions: Vec<String>,
    pub using_managed: bool,
}

#[tauri::command]
pub async fn ffmpeg_check_update(state: State<'_, Arc<AppState>>) -> AppResult<FfmpegUpdateInfo> {
    let state = state.inner().clone();
    run_blocking(move || {
        let proxy = state.network.for_scope(crate::net::ProxyScope::Store);
        let release = fetch_latest_release(&proxy)?;
        let status = state.ffmpeg.status();
        let installed: Vec<String> = status
            .managed_versions
            .iter()
            .map(|m| m.version.clone())
            .collect();
        let update_available = !installed.iter().any(|v| v == &release.tag);
        Ok(FfmpegUpdateInfo {
            current_version: status.version.clone(),
            latest_tag: release.tag.clone(),
            asset_name: release.asset_name.clone(),
            asset_size: release.size,
            html_url: release.html_url.clone(),
            update_available,
            installed_versions: installed,
            using_managed: status.source == "managed",
        })
    })
    .await
}

#[tauri::command]
pub async fn ffmpeg_download_update(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> AppResult<FfmpegStatus> {
    let state = state.inner().clone();
    run_blocking(move || {
        let proxy = state.network.for_scope(crate::net::ProxyScope::Store);
        let release = fetch_latest_release(&proxy)?;
        let tag = release.tag.clone();
        let total = release.size;
        let _ = app.emit(
            "ffmpeg://download",
            json!({ "phase": "starting", "downloaded": 0, "total": total, "tag": tag }),
        );
        let app_for_progress = app.clone();
        let tag_for_progress = tag.clone();
        let result = install_release(
            &state.paths,
            &state.ffmpeg,
            release,
            move |event| {
                let payload = match event {
                    crate::ffmpeg::download::InstallProgress::Downloading { downloaded, total } => {
                        json!({
                            "phase": "downloading",
                            "downloaded": downloaded,
                            "total": total,
                            "tag": tag_for_progress
                        })
                    }
                    crate::ffmpeg::download::InstallProgress::Extracting { done, total } => {
                        json!({
                            "phase": "extracting",
                            "downloaded": done,
                            "total": total,
                            "tag": tag_for_progress
                        })
                    }
                    crate::ffmpeg::download::InstallProgress::Verifying => json!({
                        "phase": "verifying",
                        "downloaded": 0,
                        "total": 0,
                        "tag": tag_for_progress
                    }),
                };
                let _ = app_for_progress.emit("ffmpeg://download", payload);
            },
            &proxy,
        );
        match result {
            Ok(version) => {
                {
                    let mut settings = state.settings.write();
                    settings.active_managed_ffmpeg = Some(version.clone());
                    let _ = persist_settings(&state.paths, &settings);
                }
                state.ffmpeg.invalidate();
                let _ = app.emit(
                    "ffmpeg://download",
                    json!({ "phase": "done", "downloaded": total, "total": total, "tag": version }),
                );
                Ok(state.ffmpeg.status())
            }
            Err(e) => {
                let _ = app.emit(
                    "ffmpeg://download",
                    json!({ "phase": "error", "error": e.message, "downloaded": 0, "total": total }),
                );
                Err(e)
            }
        }
    })
    .await
}

#[tauri::command]
pub async fn ffmpeg_redetect(state: State<'_, Arc<AppState>>) -> AppResult<FfmpegStatus> {
    let state = state.inner().clone();
    run_blocking(move || {
        state.ffmpeg.invalidate();
        Ok(state.ffmpeg.status())
    })
    .await
}

#[tauri::command]
pub async fn pick_ffmpeg_file(app: AppHandle) -> AppResult<Option<String>> {
    run_blocking(move || {
        let filters: &[&str] = if cfg!(windows) { &["exe"] } else { &[] };
        let mut builder = app
            .dialog()
            .file()
            .set_title(t!("dialog.choose_ffmpeg_file").to_string());
        if !filters.is_empty() {
            let filter = t!("dialog.ffmpeg_filter").to_string();
            builder = builder.add_filter(&filter, filters);
        }
        match builder.blocking_pick_file() {
            Some(file) => {
                let path = file.into_path().map_err(|e| {
                    AppError::invalid_input(
                        t!(
                            "settings_validation.read_selected_file_failed",
                            error = e.to_string()
                        )
                        .to_string(),
                    )
                })?;
                Ok(Some(path.to_string_lossy().to_string()))
            }
            None => Ok(None),
        }
    })
    .await
}

#[tauri::command]
pub async fn app_update_check(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    force: Option<bool>,
) -> AppResult<Option<crate::update::AppUpdateInfo>> {
    let state = state.inner().clone();
    let info = state.updates.check(&app, force.unwrap_or(false)).await?;
    if state.settings.read().auto_install_updates {
        state
            .updates
            .maybe_schedule_auto_install(&app, &state, info.as_ref());
    }
    Ok(info)
}

#[tauri::command]
pub async fn app_update_install(app: AppHandle, state: State<'_, Arc<AppState>>) -> AppResult<()> {
    let state = state.inner().clone();
    state.updates.install_now(&app, &state).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_urls_only_allow_http_and_https() {
        assert_eq!(
            validate_external_url(" https://github.com/acme/demo/releases/tag/v1.0.0 ").unwrap(),
            "https://github.com/acme/demo/releases/tag/v1.0.0"
        );
        assert!(validate_external_url("http://example.com/path").is_ok());
        assert!(validate_external_url("javascript:alert(1)").is_err());
        assert!(validate_external_url("file:///C:/Windows/System32/calc.exe").is_err());
        assert!(validate_external_url("mailto:user@example.com").is_err());
        assert!(validate_external_url("not a url").is_err());
        assert!(validate_external_url("").is_err());
    }
}
