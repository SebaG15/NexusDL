//! Nexus Download Manager - desktop GUI.
//!
//! Tauri v2 + a 100 % Rust backend that reuses `ndm-core` (HTTP engine, AIMD,
//! Mirror Racing, `If-Range`, `refresh_source`, librqbit, SmartRouter,
//! sidecars, auto_tune, SQLite WAL, hashes, proxy, runtime state and
//! `ndm bridge`). The webview only renders the Obsidian Blue interface.
//!
//! - Native transparency through `window-vibrancy` 0.9 with solid fallback.
//! - Single-instance lock, tray icon, native folder picker, optional clipboard
//!   monitor and silent browser host registration on first run.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(clippy::needless_return)]

mod commands;
mod effects;
mod poller;
mod theme;

use ndm_core::paths;
use ndm_core::runtime_state::{self, SingleInstanceLock};
use ndm_core::settings::{self, AppSettings};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};

pub struct AppState {
    pub data_dir: PathBuf,
    pub settings: Mutex<AppSettings>,
    pub effects_active: AtomicBool,
    pub _lock: Mutex<Option<SingleInstanceLock>>,
}

fn looks_like_download_url(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 || trimmed.contains('\n') {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("magnet:?") {
        return true;
    }
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return false;
    }
    let path_part = lower.split(['?', '#']).next().unwrap_or(&lower);
    const EXTS: [&str; 16] = [
        ".zip",
        ".rar",
        ".7z",
        ".tar",
        ".gz",
        ".xz",
        ".iso",
        ".exe",
        ".msi",
        ".dmg",
        ".deb",
        ".rpm",
        ".appimage",
        ".mp4",
        ".mkv",
        ".webm",
    ];
    EXTS.iter().any(|ext| path_part.ends_with(ext))
}

/// Optional clipboard monitor: watches for URL/magnet copies and notifies the
/// UI so the user can add the download with one click.
fn spawn_clipboard_monitor(app: AppHandle, data_dir: PathBuf) {
    std::thread::Builder::new()
        .name("ndm-clipboard".to_string())
        .spawn(move || {
            let mut last: Option<String> = None;
            loop {
                std::thread::sleep(Duration::from_millis(1400));
                let enabled = settings::load(&data_dir).monitor_clipboard;
                if !enabled {
                    last = None;
                    continue;
                }
                let text = arboard::Clipboard::new()
                    .ok()
                    .and_then(|mut clipboard| clipboard.get_text().ok());
                if let Some(text) = text {
                    if looks_like_download_url(&text) && last.as_deref() != Some(text.as_str()) {
                        last = Some(text.clone());
                        let _ = app.emit("ndm://clipboard", serde_json::json!({ "url": text }));
                    }
                }
            }
        })
        .ok();
    let _ = app;
}

/// First launch: registers the `com.ndm.bridge` host for all supported
/// browsers silently. Never overwrites the user's explicit remove action
/// because it runs only once per data directory.
fn register_bridge_once(data_dir: PathBuf) {
    std::thread::Builder::new()
        .name("ndm-bridge-register".to_string())
        .spawn(move || {
            let marker = data_dir.join(".browser_hosts_registered");
            if marker.exists() {
                return;
            }
            let home = dirs::home_dir().unwrap_or_default();
            let exe = std::env::current_exe().unwrap_or_default();
            let host = ndm_core::browser_hosts::resolve_bridge_binary(&exe);
            if ndm_core::browser_hosts::install_with_home(false, &home, &data_dir, &host).is_ok() {
                let _ = std::fs::write(&marker, "1");
            }
        })
        .ok();
}

fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    let show = MenuItem::with_id(
        app,
        "show",
        "Mostrar Nexus Download Manager",
        true,
        None::<&str>,
    )?;
    let add = MenuItem::with_id(app, "add", "Añadir URL…", true, None::<&str>)?;
    let pause_all = MenuItem::with_id(app, "pause_all", "Pausar todo", true, None::<&str>)?;
    let resume_all = MenuItem::with_id(app, "resume_all", "Reanudar todo", true, None::<&str>)?;
    let settings_item = MenuItem::with_id(app, "settings", "Ajustes…", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "Salir", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &show,
            &add,
            &pause_all,
            &resume_all,
            &settings_item,
            &separator,
            &quit,
        ],
    )?;
    let mut builder = TrayIconBuilder::with_id("ndm-tray")
        .tooltip(paths::APP_NAME)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "quit" => app.exit(0),
            "show" => {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.unminimize();
                    let _ = window.set_focus();
                }
            }
            other => {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.unminimize();
                    let _ = window.set_focus();
                }
                let _ = app.emit("ndm://tray", serde_json::json!({ "action": other }));
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.unminimize();
                    let _ = window.set_focus();
                }
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app).map(|_| ())
}

fn main() {
    // Must run before GTK / WebKitGTK initialise on Linux.
    effects::linux_dmabuf_quirk();

    let data_dir = paths::data_dir();
    let _ = std::fs::create_dir_all(&data_dir);
    let lock = match runtime_state::acquire_single_instance_in(&data_dir) {
        Ok(lock) => Some(lock),
        Err(runtime_state::LockError::AlreadyRunning(_)) => {
            // Another window already owns the tray/service.
            return;
        }
        Err(_) => None,
    };
    let prefs = settings::load(&data_dir);
    ndm_core::proxy::set_config(ndm_core::proxy::from_settings(&prefs));

    let state_dir = data_dir.clone();
    let result = tauri::Builder::default()
        .manage(AppState {
            data_dir: data_dir.clone(),
            settings: Mutex::new(prefs.clone()),
            effects_active: AtomicBool::new(false),
            _lock: Mutex::new(lock),
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            if let Some(window) = app.get_webview_window("main") {
                let dark = theme::detect_dark();
                let active = effects::apply(&window, prefs.visual_effects, dark);
                let state = app.state::<AppState>();
                state.effects_active.store(active, Ordering::Relaxed);
                let _ = window.show();
            }
            build_tray(app)?;
            poller::spawn(handle.clone(), state_dir.clone());
            spawn_clipboard_monitor(handle.clone(), state_dir.clone());
            register_bridge_once(state_dir.clone());

            // Keep the native theme in sync with the OS (light effect toggle
            // happens in the frontend using this event).
            std::thread::Builder::new()
                .name("ndm-theme".to_string())
                .spawn(move || {
                    let mut last = theme::detect_dark();
                    loop {
                        std::thread::sleep(Duration::from_secs(3));
                        let now = theme::detect_dark();
                        if now != last {
                            last = now;
                            let _ = handle.emit("ndm://theme", serde_json::json!({ "dark": now }));
                        }
                    }
                })
                .ok();
            let _ = Instant::now();
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_bootstrap,
            commands::save_settings,
            commands::task_add,
            commands::task_pause,
            commands::task_resume,
            commands::task_cancel,
            commands::task_retry,
            commands::task_remove,
            commands::task_clear_completed,
            commands::task_refresh_source,
            commands::probe_url,
            commands::confirm_resolve,
            commands::confirm_cancel,
            commands::speed_limit_set,
            commands::sidecars_status,
            commands::pick_folder,
            commands::open_path,
            commands::open_url,
            commands::copy_text,
            commands::read_clipboard,
            commands::window_minimize,
            commands::window_toggle_maximize,
            commands::window_close,
            commands::quit_app,
            commands::install_browser_hosts,
            commands::remove_browser_hosts,
            commands::system_power,
            commands::validate_proxy,
        ])
        .build(tauri::generate_context!());

    match result {
        Ok(app) => {
            app.run(|handle, event| {
                if let tauri::RunEvent::WindowEvent {
                    label,
                    event: tauri::WindowEvent::CloseRequested { api, .. },
                    ..
                } = event
                {
                    if label == "main" {
                        api.prevent_close();
                        if let Some(window) = handle.get_webview_window("main") {
                            let _ = window.hide();
                        }
                    }
                }
            });
        }
        Err(err) => {
            eprintln!("ndm-gui: {err}");
            std::process::exit(1);
        }
    }
}
