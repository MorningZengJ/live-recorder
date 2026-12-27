use crate::config::{load_settings, AppPaths, Settings};
use crate::editor::manager::EditorManager;
use crate::error::{AppError, AppResult};
use crate::ffmpeg::manager::FfmpegManager;
use crate::follows::FollowService;
use crate::library::Library;
use crate::media::MediaServer;
use crate::mouflon::MouflonStore;
use crate::plugins::manager::PluginManager;
use crate::recorder::manager::RecorderManager;
use crate::store::github::StoreService;
use parking_lot::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Runtime};

pub struct AppState {
    pub paths: AppPaths,
    pub settings: Arc<RwLock<Settings>>,
    pub plugins: Arc<PluginManager>,
    pub store: Arc<StoreService>,
    pub ffmpeg: Arc<FfmpegManager>,
    pub library: Arc<Library>,
    pub media: Arc<MediaServer>,
    pub follows: Arc<FollowService>,
    pub recorder: Arc<RecorderManager>,
    pub editor: Arc<EditorManager>,
    pub mouflon: Arc<MouflonStore>,
    pub quitting: AtomicBool,
}

impl AppState {
    pub fn new(app: &AppHandle) -> AppResult<Arc<Self>> {
        let data_dir = app
            .path()
            .app_data_dir()
            .map_err(|e| AppError::internal(format!("无法确定应用数据目录: {e}")))?;
        let default_output = app
            .path()
            .video_dir()
            .unwrap_or_else(|_| data_dir.clone())
            .join("LiveRecorder");
        let paths = AppPaths::new(data_dir, default_output);
        paths.ensure_dirs()?;
        let settings = load_settings(&paths);
        crate::net::set_proxy(Some(settings.proxy.clone()));
        let ffmpeg = Arc::new(FfmpegManager::new(
            paths.clone(),
            settings.ffmpeg_custom_path.clone(),
            settings.active_managed_ffmpeg.clone(),
        ));
        let plugins = PluginManager::new(paths.clone(), true)?;
        let library = Arc::new(Library::new(&paths.db_path, paths.thumbnails_dir.clone())?);
        let media = MediaServer::start(library.clone())?;
        let mouflon = Arc::new(MouflonStore::new(paths.mouflon_keys_path.clone()));
        let follows = Arc::new(FollowService::new(
            plugins.clone(),
            library.clone(),
            paths.covers_dir.clone(),
        ));
        let store = Arc::new(StoreService::new()?);
        let settings = Arc::new(RwLock::new(settings));
        let editor = EditorManager::new(
            paths.clone(),
            ffmpeg.clone(),
            library.clone(),
            settings.clone(),
        );
        let recorder = RecorderManager::new(
            paths.clone(),
            settings.clone(),
            plugins.clone(),
            ffmpeg.clone(),
            library.clone(),
            media.clone(),
            mouflon.clone(),
        );
        Ok(Arc::new(Self {
            paths,
            settings,
            plugins,
            store,
            ffmpeg,
            library,
            media,
            follows,
            recorder,
            editor,
            mouflon,
            quitting: AtomicBool::new(false),
        }))
    }
}

pub fn wire_callbacks(app: &AppHandle, state: &Arc<AppState>) {
    let handle_plugins = app.clone();
    state.plugins.set_on_change(Arc::new(move || {
        let _ = handle_plugins.emit("plugins://changed", ());
    }));

    let handle_job = app.clone();
    let handle_editor_library = app.clone();
    state.editor.set_callbacks(
        Arc::new(move |view| {
            let _ = handle_job.emit("editor://job", view);
        }),
        Arc::new(move || {
            let _ = handle_editor_library.emit("library://changed", ());
        }),
    );

    let handle_change = app.clone();
    let handle_tick = app.clone();
    let handle = app.clone();
    state.recorder.set_callbacks(
        Arc::new(move || {
            let _ = handle_change.emit("sessions://changed", ());
            let _ = rebuild_tray_menu(&handle_change);
            sync_keep_awake(&handle_change);
        }),
        Arc::new(move |view| {
            let _ = handle_tick.emit("sessions://tick", view);
        }),
        Arc::new(move |view| {
            let _ = handle.emit("sessions://changed", ());
            let _ = handle.emit("sessions://finished", view.clone());
            let _ = handle.emit("library://changed", ());
            let _ = rebuild_tray_menu(&handle);
            sync_keep_awake(&handle);
            if let Some(state) = handle.try_state::<Arc<AppState>>() {
                if state.settings.read().notifications {
                    use tauri_plugin_notification::NotificationExt;
                    let (title, body) = match view.status {
                        crate::recorder::models::SessionStatus::Completed => {
                            ("录制完成", format!("{} 已合成完成", view.title))
                        }
                        crate::recorder::models::SessionStatus::Interrupted => (
                            "录制中断",
                            format!(
                                "{}：{}",
                                view.title,
                                view.error
                                    .clone()
                                    .unwrap_or_else(|| "已保留未合成的分片".into())
                            ),
                        ),
                        _ => (
                            "录制失败",
                            format!(
                                "{}：{}",
                                view.title,
                                view.error.clone().unwrap_or_else(|| "录制失败".into())
                            ),
                        ),
                    };
                    let _ = handle
                        .notification()
                        .builder()
                        .title(title)
                        .body(body)
                        .show();
                }
            }
        }),
    );
}

pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn rebuild_tray_menu<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let Some(state) = app.try_state::<Arc<AppState>>() else {
        return Ok(());
    };
    let sessions = state.recorder.sessions_snapshot();
    let recording = sessions
        .iter()
        .filter(|s| {
            matches!(
                s.status,
                crate::recorder::models::SessionStatus::Starting
                    | crate::recorder::models::SessionStatus::Recording
                    | crate::recorder::models::SessionStatus::Reconnecting
            )
        })
        .count();
    let status_text = if recording > 0 {
        format!("录制中：{recording} 个任务")
    } else {
        "当前没有录制任务".to_string()
    };
    let show_item = MenuItem::with_id(app, "show", "显示主窗口", true, None::<&str>)?;
    let status_item = MenuItem::with_id(app, "status", &status_text, false, None::<&str>)?;
    let stop_item =
        MenuItem::with_id(app, "stop_all", "停止全部录制", recording > 0, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "退出 Live Recorder", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_item, &status_item, &stop_item, &quit_item])?;
    if let Some(tray) = app.tray_by_id("main") {
        let _ = tray.set_menu(Some(menu));
        let tooltip = if recording > 0 {
            format!("Live Recorder — 录制中 {recording} 个任务")
        } else {
            "Live Recorder".to_string()
        };
        let _ = tray.set_tooltip(Some(tooltip));
    }
    Ok(())
}

pub fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let show_item = MenuItem::with_id(app, "show", "显示主窗口", true, None::<&str>)?;
    let status_item = MenuItem::with_id(app, "status", "当前没有录制任务", false, None::<&str>)?;
    let stop_item = MenuItem::with_id(app, "stop_all", "停止全部录制", false, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "退出 Live Recorder", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_item, &status_item, &stop_item, &quit_item])?;
    let mut builder = TrayIconBuilder::with_id("main")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .tooltip("Live Recorder")
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => show_main_window(app),
            "stop_all" => {
                if let Some(state) = app.try_state::<Arc<AppState>>() {
                    state.recorder.request_stop_all();
                }
            }
            "quit" => {
                if let Some(state) = app.try_state::<Arc<AppState>>() {
                    request_quit(app, &state);
                }
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    builder.build(app)?;
    Ok(())
}

/// Gracefully stop and finalize all active recordings, then exit the process.
pub fn request_quit(app: &AppHandle, state: &Arc<AppState>) {
    if state.quitting.swap(true, Ordering::SeqCst) {
        return;
    }
    state.recorder.request_stop_all();
    state.editor.cancel_all();
    let app = app.clone();
    let state = state.clone();
    std::thread::spawn(move || {
        // Give ffmpeg time to flush its playlist and remux the final file, and editor jobs a
        // moment to kill their child process and clean up temporary files.
        state.editor.wait_idle(Duration::from_secs(2));
        state.recorder.wait_all_idle(Duration::from_secs(45));
        std::thread::sleep(Duration::from_millis(150));
        app.exit(0);
    });
}

pub fn sync_keep_awake<R: Runtime>(app: &AppHandle<R>) {
    let Some(state) = app.try_state::<Arc<AppState>>() else {
        return;
    };
    let enabled = state.settings.read().prevent_sleep && state.recorder.active_count() > 0;
    set_keep_awake(enabled);
}

#[cfg(windows)]
fn set_keep_awake(enable: bool) {
    use std::sync::atomic::AtomicBool;
    use windows_sys::Win32::System::Power::{
        SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
    };
    static KEEPING: AtomicBool = AtomicBool::new(false);
    let previous = KEEPING.swap(enable, Ordering::SeqCst);
    if previous == enable {
        return;
    }
    unsafe {
        if enable {
            SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED);
        } else {
            SetThreadExecutionState(ES_CONTINUOUS);
        }
    }
}

#[cfg(not(windows))]
fn set_keep_awake(_enable: bool) {}
