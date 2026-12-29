use crate::config::{load_settings, AppPaths, Settings};
use crate::editor::manager::EditorManager;
use crate::error::{AppError, AppResult};
use crate::ffmpeg::manager::FfmpegManager;
use crate::follows::FollowService;
use crate::library::Library;
use crate::media::MediaServer;
use crate::net::{KeyringStore, NetworkConfig, ProxyConfig, ResolvedProxySet};
use crate::plugins::manager::PluginManager;
use crate::recorder::auto_record::AutoRecordService;
use crate::recorder::manager::RecorderManager;
use crate::store::github::StoreService;
use crate::update::UpdateService;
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
    pub auto_record: Arc<AutoRecordService>,
    pub editor: Arc<EditorManager>,
    pub updates: Arc<UpdateService>,
    pub network: NetworkConfig,
    pub quitting: AtomicBool,
}

impl AppState {
    pub fn new(app: &AppHandle) -> AppResult<Arc<Self>> {
        let data_dir = app.path().app_data_dir().map_err(|e| {
            AppError::internal(t!("app.data_dir_failed", error = e.to_string()).to_string())
        })?;
        let default_output = app
            .path()
            .video_dir()
            .unwrap_or_else(|_| data_dir.clone())
            .join("LiveRecorder");
        let paths = AppPaths::new(data_dir, default_output);
        paths.ensure_dirs()?;
        let settings = load_settings(&paths);
        crate::i18n::apply(&settings.language);
        let resolved_proxy = match ResolvedProxySet::from_settings(&settings.proxy, &KeyringStore)
        {
            Ok(set) => set,
            Err(error) => {
                tracing::warn!(
                    message = %error.message,
                    "proxy settings could not be resolved; falling back to direct connections"
                );
                ResolvedProxySet::all(ProxyConfig::Direct)
            }
        };
        let network = NetworkConfig::new(resolved_proxy);
        let ffmpeg = Arc::new(FfmpegManager::new(
            paths.clone(),
            settings.ffmpeg_custom_path.clone(),
            settings.active_managed_ffmpeg.clone(),
        ));
        let plugins = PluginManager::new(paths.clone(), true, network.clone())?;
        let library = Arc::new(Library::new(&paths.db_path, paths.thumbnails_dir.clone())?);
        let media = MediaServer::start(library.clone())?;
        let follows = Arc::new(FollowService::new(
            plugins.clone(),
            library.clone(),
            paths.covers_dir.clone(),
            network.clone(),
        ));
        let store = Arc::new(StoreService::new(
            paths.store_cache_path.clone(),
            network.clone(),
        )?);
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
            network.clone(),
        );
        let auto_record =
            AutoRecordService::new(follows.clone(), library.clone(), recorder.clone());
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
            auto_record,
            editor,
            updates: Arc::new(UpdateService::new(network.clone())),
            network,
            quitting: AtomicBool::new(false),
        }))
    }
}

/// Background scheduler: checks installed store plugins for updates at startup and then every
/// `UPDATE_CHECK_INTERVAL_MS`. Emits `store://updates` only when a fresh network check ran.
pub fn spawn_store_update_scheduler(app: AppHandle, state: Arc<AppState>) {
    let _ = std::thread::Builder::new()
        .name("store-update-scheduler".into())
        .spawn(move || loop {
            if state.quitting.load(Ordering::SeqCst) {
                break;
            }
            let installed = crate::commands::installed_store_plugins(&state);
            if let Some(updates) = state.store.check_updates_due(&installed) {
                let _ = app.emit("store://updates", updates);
            }
            std::thread::sleep(Duration::from_secs(60));
        });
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
                if state.auto_record.on_session_finished(&view) {
                    let _ = handle.emit("follows://changed", ());
                }
                if state.settings.read().notifications {
                    use tauri_plugin_notification::NotificationExt;
                    let (title, body) = match view.status {
                        crate::recorder::models::SessionStatus::Completed => (
                            t!("notify.completed_title").to_string(),
                            t!("notify.completed_body", title = view.title.clone()).to_string(),
                        ),
                        crate::recorder::models::SessionStatus::Interrupted => (
                            t!("notify.interrupted_title").to_string(),
                            t!(
                                "notify.interrupted_body",
                                title = view.title.clone(),
                                error = view
                                    .error
                                    .clone()
                                    .unwrap_or_else(
                                        || t!("notify.unfinalized_segments").to_string()
                                    )
                            )
                            .to_string(),
                        ),
                        _ => (
                            t!("notify.failed_title").to_string(),
                            t!(
                                "notify.failed_body",
                                title = view.title.clone(),
                                error = view
                                    .error
                                    .clone()
                                    .unwrap_or_else(|| t!("notify.failed_fallback").to_string())
                            )
                            .to_string(),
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

pub(crate) fn rebuild_tray_menu<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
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
                    | crate::recorder::models::SessionStatus::Waiting
            )
        })
        .count();
    let status_text = if recording > 0 {
        t!("tray.status_recording", count = recording).to_string()
    } else {
        t!("tray.status_idle").to_string()
    };
    let show_item = MenuItem::with_id(app, "show", &t!("tray.show"), true, None::<&str>)?;
    let status_item = MenuItem::with_id(app, "status", &status_text, false, None::<&str>)?;
    let stop_item = MenuItem::with_id(
        app,
        "stop_all",
        &t!("tray.stop_all"),
        recording > 0,
        None::<&str>,
    )?;
    let quit_item = MenuItem::with_id(app, "quit", &t!("tray.quit"), true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_item, &status_item, &stop_item, &quit_item])?;
    if let Some(tray) = app.tray_by_id("main") {
        let _ = tray.set_menu(Some(menu));
        let tooltip = if recording > 0 {
            t!("tray.tooltip_recording", count = recording).to_string()
        } else {
            "Live Recorder".to_string()
        };
        let _ = tray.set_tooltip(Some(tooltip));
    }
    Ok(())
}

pub fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let show_item = MenuItem::with_id(app, "show", &t!("tray.show"), true, None::<&str>)?;
    let status_item =
        MenuItem::with_id(app, "status", &t!("tray.status_idle"), false, None::<&str>)?;
    let stop_item = MenuItem::with_id(app, "stop_all", &t!("tray.stop_all"), false, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", &t!("tray.quit"), true, None::<&str>)?;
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
    state.recorder.stop_all_for_shutdown();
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
