#[macro_use]
extern crate rust_i18n;

i18n!("locales", fallback = "en");

pub mod commands;
pub mod config;
pub mod covers;
pub mod editor;
pub mod error;
pub mod ffmpeg;
pub mod follows;
pub mod i18n;
pub mod library;
pub mod media;
pub mod mouflon;
pub mod net;
pub mod plugins;
pub mod recorder;
pub mod state;
pub mod store;
pub mod update;
pub mod util;

use state::{request_quit, setup_tray, show_main_window, wire_callbacks, AppState};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tauri::{Emitter, Manager, WindowEvent};
use tauri_plugin_window_state::StateFlags;

/// Window geometry persisted across launches. `VISIBLE` is deliberately left out: the main
/// window is hidden to the tray (or on `--minimized` autostart) when the app exits, so restoring
/// that flag would make the next launch start with no visible window. `DECORATIONS` is left out
/// too: the window is always created undecorated (see `tauri.conf.json`) and the app draws its own
/// title bar, so a stale saved flag must never restore the native title bar. `FULLSCREEN` is never
/// changed by the app.
pub(crate) const WINDOW_STATE_FLAGS: StateFlags = StateFlags::SIZE
    .union(StateFlags::POSITION)
    .union(StateFlags::MAXIMIZED);

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    i18n::init_system_locale();
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "live_recorder_lib=info".into()),
        )
        .try_init();

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app);
        }))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(WINDOW_STATE_FLAGS)
                .build(),
        )
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .setup(|app| {
            let handle = app.handle().clone();
            let state = AppState::new(&handle)?;
            app.manage(state.clone());
            wire_callbacks(&handle, &state);
            setup_tray(&handle)?;
            state.recorder.start_orphan_recovery();
            crate::follows::spawn_scheduler(handle.clone(), state.clone());
            state::spawn_store_update_scheduler(handle.clone(), state.clone());
            crate::update::spawn_startup_check(handle.clone(), state.clone());
            let warm_state = state.clone();
            let _ = std::thread::Builder::new()
                .name("store-cache-warmup".into())
                .spawn(move || {
                    if let Err(err) = warm_state.store.search_with_cache("", 1, true) {
                        tracing::debug!(
                            code = %err.code,
                            message = %err.message,
                            "failed to refresh the plugin store cache at startup"
                        );
                    }
                });
            // The main window is created hidden (`visible: false`) so it never flashes at the
            // default centered geometry; the window-state plugin has already restored the saved
            // geometry synchronously during window creation, so show it now unless autostarting
            // minimized.
            let start_minimized = std::env::args().any(|a| a == "--minimized");
            if !start_minimized {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                let app = window.app_handle();
                let Some(state) = app.try_state::<Arc<AppState>>() else {
                    return;
                };
                if state.quitting.load(Ordering::SeqCst) {
                    return;
                }
                api.prevent_close();
                if state.settings.read().close_to_tray {
                    let _ = window.hide();
                    return;
                }
                if state.recorder.active_count() > 0 {
                    show_main_window(app);
                    let _ = app.emit("app://confirm-quit", ());
                } else {
                    request_quit(app, &state);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_bootstrap,
            commands::resolve_url,
            commands::start_recording,
            commands::follow_start_recording,
            commands::stop_recording,
            commands::stop_all_recordings,
            commands::dismiss_session,
            commands::recovery_action,
            commands::library_list,
            commands::library_delete,
            commands::library_open_file,
            commands::library_reveal_file,
            commands::editor_probe_source,
            commands::editor_start_export,
            commands::editor_start_trim,
            commands::editor_cancel_job,
            commands::editor_list_jobs,
            commands::follow_add,
            commands::follow_refresh,
            commands::follow_refresh_group,
            commands::follow_refresh_all,
            commands::follow_remove,
            commands::follow_set_group_interval,
            commands::follow_set_auto_record,
            commands::quit_app,
            commands::start_window_drag,
            commands::save_settings,
            commands::test_proxy,
            commands::set_language,
            commands::pick_output_dir,
            commands::pick_plugin_zip,
            commands::pick_plugin_folder,
            commands::activate_staged,
            commands::discard_staged,
            commands::set_plugin_enabled,
            commands::remove_plugin,
            commands::reorder_plugins,
            commands::reload_plugin,
            commands::store_cached_search,
            commands::store_search,
            commands::store_inspect,
            commands::store_check_updates,
            commands::store_icons,
            commands::set_github_token,
            commands::open_external_url,
            commands::ffmpeg_check_update,
            commands::ffmpeg_download_update,
            commands::ffmpeg_redetect,
            commands::pick_ffmpeg_file,
            commands::app_update_check,
            commands::app_update_install,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Live Recorder");
}
