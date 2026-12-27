use crate::config::{ensure_output_dir, save_settings as persist_settings, Settings};
use crate::editor::models::{EditJobView, ExportRequest, MediaInfo, TrimRequest};
use crate::error::{AppError, AppResult};
use crate::ffmpeg::download::{fetch_latest_release, install_release};
use crate::ffmpeg::manager::FfmpegStatus;
use crate::ffmpeg::probe::probe_media;
use crate::follows::FollowMutationResult;
use crate::library::{Follow, Recording};
use crate::mouflon::{MouflonKeyView, MouflonStatus};
use crate::plugins::models::{LoadedPluginView, PluginReloadResult, StagedPluginInfo};
use crate::recorder::models::{RecoveryAction, RecoveryItem, SessionView};
use crate::state::{request_quit, AppState};
use crate::store::github::{StoreSearchResult, StoreUpdate};
use serde::Serialize;
use serde_json::json;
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
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| AppError::internal(format!("后台任务执行失败: {e}")))?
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
    pub media_base: String,
    pub github_token_set: bool,
    pub app_version: String,
    pub data_dir: String,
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
        Ok(Bootstrap {
            settings: state.settings.read().clone(),
            plugins: state.plugins.list_views(),
            sessions: state.recorder.sessions_snapshot(),
            recoveries: state.recorder.list_recoveries(),
            ffmpeg,
            library,
            follows,
            media_base: state.media.base_url(),
            github_token_set: state.store.has_token(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            data_dir: state.paths.data_dir.to_string_lossy().to_string(),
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
            .ok_or_else(|| AppError::not_found("录制文件"))?;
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
            .ok_or_else(|| AppError::not_found("录制文件"))?;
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
        let rec = state
            .library
            .get(&id)?
            .ok_or_else(|| AppError::new("SOURCE_MISSING", "素材不存在或已从资料库删除"))?;
        let path = Path::new(&rec.output_path);
        if !path.is_file() {
            return Err(AppError::new(
                "SOURCE_MISSING",
                format!("素材文件不存在或所在磁盘未连接：{}", rec.title),
            ));
        }
        let tools = state.ffmpeg.tools()?;
        let probe = probe_media(&tools.ffprobe, path).map_err(|e| {
            AppError::new(
                "SOURCE_UNREADABLE",
                format!("无法读取素材「{}」：{e}", rec.title),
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
    let mut result = run_blocking(move || task_state.follows.add(&url)).await?;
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
    let mut result = run_blocking(move || task_state.follows.refresh(&id)).await?;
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
    run_blocking(move || task_state.follows.remove(&id)).await?;
    let _ = app.emit("follows://changed", ());
    Ok(())
}

#[tauri::command]
pub async fn follow_set_interval(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    id: String,
    interval_seconds: i64,
) -> AppResult<Follow> {
    let app_state = state.inner().clone();
    let task_state = app_state.clone();
    let follow =
        run_blocking(move || task_state.follows.set_interval(&id, interval_seconds)).await?;
    let follow = decorate_follow(&app_state, follow);
    let _ = app.emit("follows://changed", ());
    Ok(follow)
}

fn open_with_system(path: &Path) -> AppResult<()> {
    if !path.exists() {
        return Err(AppError::new("FILE_MISSING", "文件不存在或所在磁盘未连接"));
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let operation: Vec<u16> = "open\0".encode_utf16().collect();
        let file: Vec<u16> = path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                operation.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if (result as isize) <= 32 {
            return Err(AppError::internal(
                "无法用系统播放器打开（ShellExecute 失败）",
            ));
        }
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map_err(|e| AppError::internal(format!("无法用系统播放器打开: {e}")))?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map_err(|e| AppError::internal(format!("无法用系统播放器打开: {e}")))?;
    }
    Ok(())
}

fn reveal_in_file_manager(path: &Path) -> AppResult<()> {
    if !path.exists() {
        return Err(AppError::new("FILE_MISSING", "文件不存在或所在磁盘未连接"));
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
                format!("无法更新开机自启设置: {e}"),
            ));
        }
    }
    persist_settings(&state.paths, &settings)?;
    state
        .ffmpeg
        .set_custom_path(settings.ffmpeg_custom_path.clone());
    // Only override the active managed version when one is specified; detection still falls back
    // to the newest installed managed version.
    state
        .ffmpeg
        .set_active_managed(settings.active_managed_ffmpeg.clone());
    *state.settings.write() = settings.clone();
    crate::net::set_proxy(Some(settings.proxy.clone()));
    crate::state::sync_keep_awake(&app);
    Ok(settings)
}

#[tauri::command]
pub async fn pick_output_dir(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> AppResult<Option<String>> {
    let current = state.settings.read().output_dir.clone();
    run_blocking(move || {
        let mut builder = app.dialog().file().set_title("选择录制输出目录");
        if !current.is_empty() && Path::new(&current).is_dir() {
            builder = builder.set_directory(&current);
        }
        match builder.blocking_pick_folder() {
            Some(folder) => {
                let path = folder
                    .into_path()
                    .map_err(|e| AppError::invalid_input(format!("无法读取所选目录: {e}")))?;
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
    run_blocking(move || {
        let Some(picked) = app
            .dialog()
            .file()
            .set_title("选择插件压缩包")
            .add_filter("Live Recorder 插件", &["zip"])
            .blocking_pick_file()
        else {
            return Ok(None);
        };
        let path = picked
            .into_path()
            .map_err(|e| AppError::invalid_input(format!("无法读取所选文件: {e}")))?;
        state.plugins.inspect_local_zip(&path).map(Some)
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
    run_blocking(move || {
        let Some(picked) = app
            .dialog()
            .file()
            .set_title(if link {
                "选择要监听热重载的开发插件目录"
            } else {
                "选择插件目录（需包含 live-recorder-plugin.json）"
            })
            .blocking_pick_folder()
        else {
            return Ok(None);
        };
        let path = picked
            .into_path()
            .map_err(|e| AppError::invalid_input(format!("无法读取所选目录: {e}")))?;
        if link {
            state.plugins.inspect_linked_folder(&path).map(Some)
        } else {
            state.plugins.inspect_local_folder(&path).map(Some)
        }
    })
    .await
}

#[tauri::command]
pub async fn activate_staged(
    state: State<'_, Arc<AppState>>,
    staging_id: String,
    approved_network: Vec<String>,
) -> AppResult<PluginReloadResult> {
    let state = state.inner().clone();
    run_blocking(move || state.plugins.activate_staged(&staging_id, approved_network)).await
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

#[tauri::command]
pub async fn store_search(
    state: State<'_, Arc<AppState>>,
    query: String,
    page: Option<u32>,
) -> AppResult<StoreSearchResult> {
    let state = state.inner().clone();
    run_blocking(move || {
        let mut result = state.store.search(&query, page.unwrap_or(1))?;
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
            }
        }
        Ok(result)
    })
    .await
}

#[tauri::command]
pub async fn store_inspect(
    state: State<'_, Arc<AppState>>,
    repo: String,
) -> AppResult<StagedPluginInfo> {
    let state = state.inner().clone();
    run_blocking(move || state.store.inspect_repo(&state.plugins, &repo)).await
}

#[tauri::command]
pub async fn store_check_updates(state: State<'_, Arc<AppState>>) -> AppResult<Vec<StoreUpdate>> {
    let state = state.inner().clone();
    run_blocking(move || {
        let views = state.plugins.list_views();
        let installed: Vec<(String, String, Option<String>, Option<String>)> = views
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
            .collect();
        Ok(state.store.check_updates(&state.plugins, &installed))
    })
    .await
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
// Mouflon HLS segment-url decryption keys
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn mouflon_get_status(state: State<'_, Arc<AppState>>) -> MouflonStatus {
    state.mouflon.status()
}

#[tauri::command]
pub fn mouflon_list_keys(state: State<'_, Arc<AppState>>) -> Vec<MouflonKeyView> {
    state.mouflon.list_keys()
}

#[tauri::command]
pub async fn mouflon_save_sync(
    state: State<'_, Arc<AppState>>,
    sync_url: String,
    token: Option<String>,
    clear_token: bool,
) -> AppResult<MouflonStatus> {
    let state = state.inner().clone();
    run_blocking(move || {
        state
            .mouflon
            .set_sync_config(&sync_url, token.as_deref(), clear_token)?;
        Ok(state.mouflon.status())
    })
    .await
}

#[tauri::command]
pub async fn mouflon_sync_now(state: State<'_, Arc<AppState>>) -> AppResult<MouflonStatus> {
    let state = state.inner().clone();
    run_blocking(move || {
        state.mouflon.sync_now()?;
        Ok(state.mouflon.status())
    })
    .await
}

#[tauri::command]
pub async fn mouflon_add_key(
    state: State<'_, Arc<AppState>>,
    pkey: String,
    pdkey: Option<String>,
    keystream: Option<String>,
) -> AppResult<Vec<MouflonKeyView>> {
    let state = state.inner().clone();
    run_blocking(move || {
        state
            .mouflon
            .add_key(&pkey, pdkey.as_deref(), keystream.as_deref())?;
        Ok(state.mouflon.list_keys())
    })
    .await
}

#[tauri::command]
pub async fn mouflon_remove_key(
    state: State<'_, Arc<AppState>>,
    pkey: String,
) -> AppResult<Vec<MouflonKeyView>> {
    let state = state.inner().clone();
    run_blocking(move || {
        state.mouflon.remove_key(&pkey)?;
        Ok(state.mouflon.list_keys())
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
        let release = fetch_latest_release()?;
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
        let release = fetch_latest_release()?;
        let tag = release.tag.clone();
        let total = release.size;
        let _ = app.emit(
            "ffmpeg://download",
            json!({ "phase": "starting", "downloaded": 0, "total": total, "tag": tag }),
        );
        let app_for_progress = app.clone();
        let tag_for_progress = tag.clone();
        let result = install_release(&state.paths, &state.ffmpeg, release, move |downloaded, total| {
            let _ = app_for_progress.emit(
                "ffmpeg://download",
                json!({
                    "phase": "downloading",
                    "downloaded": downloaded,
                    "total": total,
                    "tag": tag_for_progress
                }),
            );
        });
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
pub async fn ffmpeg_set_custom_path(
    state: State<'_, Arc<AppState>>,
    path: Option<String>,
) -> AppResult<FfmpegStatus> {
    let state = state.inner().clone();
    run_blocking(move || {
        let cleaned = path.map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
        state.ffmpeg.set_custom_path(cleaned.clone());
        {
            let mut settings = state.settings.write();
            settings.ffmpeg_custom_path = cleaned;
            persist_settings(&state.paths, &settings)?;
        }
        Ok(state.ffmpeg.status())
    })
    .await
}

#[tauri::command]
pub async fn ffmpeg_use_version(
    state: State<'_, Arc<AppState>>,
    version: String,
) -> AppResult<FfmpegStatus> {
    let state = state.inner().clone();
    run_blocking(move || {
        let managed = state.ffmpeg.list_managed();
        if !managed.iter().any(|m| m.version == version) {
            return Err(AppError::invalid_input("该 ffmpeg 版本尚未安装"));
        }
        state.ffmpeg.set_active_managed(Some(version.clone()));
        {
            let mut settings = state.settings.write();
            settings.active_managed_ffmpeg = Some(version);
            persist_settings(&state.paths, &settings)?;
        }
        Ok(state.ffmpeg.status())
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
        let mut builder = app.dialog().file().set_title("选择 ffmpeg 可执行文件");
        if !filters.is_empty() {
            builder = builder.add_filter("ffmpeg", filters);
        }
        match builder.blocking_pick_file() {
            Some(file) => {
                let path = file
                    .into_path()
                    .map_err(|e| AppError::invalid_input(format!("无法读取所选文件: {e}")))?;
                Ok(Some(path.to_string_lossy().to_string()))
            }
            None => Ok(None),
        }
    })
    .await
}
