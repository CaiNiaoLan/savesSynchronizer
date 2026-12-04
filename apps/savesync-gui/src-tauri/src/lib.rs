mod commands;
mod state;

#[cfg(desktop)]
mod auto_sync;
#[cfg(desktop)]
mod tray;

use state::AppState;
#[cfg(desktop)]
use std::sync::atomic::Ordering;
use tauri::Manager;

#[cfg(windows)]
fn enable_dpi_awareness() {
    #[link(name = "user32")]
    extern "system" {
        fn SetProcessDpiAwarenessContext(value: isize) -> i32;
    }
    // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2
    unsafe {
        SetProcessDpiAwarenessContext(-4);
    }
}

#[cfg(not(windows))]
fn enable_dpi_awareness() {}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    enable_dpi_awareness();

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            #[cfg(mobile)]
            {
                let config_dir = app.path().app_config_dir()?;
                let data_dir = app.path().app_data_dir()?;
                std::fs::create_dir_all(&config_dir)?;
                std::fs::create_dir_all(&data_dir)?;
                std::env::set_var("SAVESYNC_CONFIG_DIR", &config_dir);
                std::env::set_var("SAVESYNC_DATA_DIR", &data_dir);
            }
            savesync_core::config::ensure_dirs()?;
            let cfg_path = savesync_core::config::config_path();
            let cfg =
                savesync_core::config::AppConfig::load_or_default(&cfg_path).unwrap_or_default();
            app.manage(AppState::new(cfg_path, cfg));

            #[cfg(desktop)]
            {
                if tray::setup(app).is_ok() {
                    app.state::<AppState>()
                        .tray_available
                        .store(true, Ordering::Relaxed);
                }
                auto_sync::start(app.handle().clone());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_status,
            commands::discover_servers,
            commands::scan_lan,
            commands::test_server,
            commands::unlock,
            commands::lock,
            commands::init_account,
            commands::login,
            commands::logout,
            commands::manifest_update,
            commands::list_directories,
            commands::pick_system_path,
            commands::list_roots,
            commands::add_root,
            commands::remove_root,
            commands::scan_games,
            commands::game_details,
            commands::backup_game,
            commands::sync_all,
            commands::sync_game,
            commands::history,
            commands::preview_restore,
            commands::restore_game,
            commands::diff,
            commands::set_head,
            commands::pin_snapshot,
            commands::list_custom_games,
            commands::add_custom_game,
            commands::add_custom_path,
            commands::remove_custom_game,
            commands::save_game_policy,
            commands::set_auto_sync,
            commands::set_auto_sync_settings,
        ]);

    #[cfg(desktop)]
    let builder = builder.on_window_event(|window, event| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            let state = window.app_handle().state::<AppState>();
            if state.tray_available.load(Ordering::Relaxed) {
                api.prevent_close();
                let _ = window.hide();
            }
        }
    });

    builder
        .run(tauri::generate_context!())
        .expect("error while running SaveSync");
}
