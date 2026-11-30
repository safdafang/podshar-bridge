#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod discord;
mod model;
mod server;
mod state;
mod tray;

use tauri::{AppHandle, Manager, RunEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_log::{RotationStrategy, Target, TargetKind};

use crate::state::{AppState, Snapshot};

const AUTOSTART_FLAG: &str = "--autostart";

#[tauri::command]
fn get_state(state: tauri::State<'_, AppState>) -> Snapshot {
    state.snapshot()
}

#[tauri::command]
async fn hide_window(app: AppHandle) {
    tray::close_main(&app);
}

fn main() {
    let mut log = tauri_plugin_log::Builder::new()
        .clear_targets()
        .target(Target::new(TargetKind::LogDir {
            file_name: Some("podshar".into()),
        }))
        .level(log::LevelFilter::Info)
        .level_for("tao", log::LevelFilter::Warn)
        .max_file_size(512 * 1024)
        .rotation_strategy(RotationStrategy::KeepOne);
    if cfg!(debug_assertions) {
        log = log
            .target(Target::new(TargetKind::Stdout))
            .level(log::LevelFilter::Debug);
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show_main(app)
        }))
        .plugin(log.build())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec![AUTOSTART_FLAG]),
        ))
        .invoke_handler(tauri::generate_handler![get_state, hide_window])
        .setup(|app| {
            let (state, desired_rx) = AppState::new();
            app.manage(state);

            enable_autostart_once(app);
            tray::create(app)?;
            tray::set_status(app.handle(), false, false);

            tauri::async_runtime::spawn(discord::run(app.handle().clone(), desired_rx));
            tauri::async_runtime::spawn(server::run(app.handle().clone()));

            if !std::env::args().any(|a| a == AUTOSTART_FLAG) {
                tray::show_main(app.handle());
            }
            log::info!("Podshar {} started", env!("CARGO_PKG_VERSION"));
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to start Podshar")
        .run(|_app, event| {
            if let RunEvent::ExitRequested {
                code: None, api, ..
            } = event
            {
                api.prevent_exit();
            }
        });
}

fn enable_autostart_once(app: &tauri::App) {
    if cfg!(debug_assertions) {
        return;
    }
    let Ok(dir) = app.path().app_config_dir() else {
        return;
    };
    let marker = dir.join("autostart-initialized");
    if marker.exists() {
        return;
    }
    if let Err(e) = app.autolaunch().enable() {
        log::warn!("failed to enable autostart: {e}");
        return;
    }
    let _ = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&marker, b""));
}
