//! Tauri commands. Network/RPC work runs async on Tauri's runtime; small
//! blocking disk work uses synchronous helpers. Long blocking work (folder
//! picker, browser host registration) runs on `spawn_blocking`.

use crate::poller;
use crate::{effects, theme, AppState};
use ndm_core::settings::{AppSettings, ProxyMode};
use ndm_core::{browser_hosts, paths, process, proxy, settings as core_settings};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};

#[derive(Debug, Clone, Serialize)]
pub struct Bootstrap {
    pub name: String,
    pub version: String,
    pub settings: AppSettings,
    pub data_dir: String,
    pub download_dir: String,
    pub portable: bool,
    pub disk_free_bytes: u64,
    pub chromium_extension_id: String,
    pub firefox_gecko_id: String,
    pub host_name: String,
    pub extension_registered: bool,
    pub dark: bool,
    pub effects_active: bool,
    pub low_memory: bool,
    pub platform: String,
    pub version_label: String,
}

#[tauri::command]
pub fn get_bootstrap(state: State<'_, AppState>) -> Bootstrap {
    let prefs = state
        .settings
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default();
    let download_dir = prefs
        .default_dir
        .clone()
        .filter(|dir| !dir.trim().is_empty())
        .unwrap_or_else(|| paths::download_dir().to_string_lossy().to_string());
    let disk_free_bytes = paths::available_space(Path::new(&download_dir))
        .or_else(|| paths::available_space(&paths::download_dir()))
        .unwrap_or(0);
    let home = dirs::home_dir().unwrap_or_default();
    let extension_registered = browser_hosts::targets(&home, &state.data_dir)
        .iter()
        .any(|target| target.manifest_path.exists());
    Bootstrap {
        name: paths::APP_NAME.to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        settings: prefs,
        data_dir: state.data_dir.to_string_lossy().to_string(),
        download_dir,
        portable: paths::is_portable(),
        disk_free_bytes,
        chromium_extension_id: browser_hosts::chromium_extension_id(),
        firefox_gecko_id: browser_hosts::firefox_gecko_id(),
        host_name: ndm_core::native_messaging::NATIVE_HOST_NAME.to_string(),
        extension_registered,
        dark: theme::detect_dark(),
        effects_active: state
            .effects_active
            .load(std::sync::atomic::Ordering::Relaxed),
        low_memory: effects::low_memory(),
        platform: std::env::consts::OS.to_string(),
        version_label: format!("v{}", env!("CARGO_PKG_VERSION")),
    }
}

#[tauri::command]
pub async fn save_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: Value,
) -> Result<AppSettings, String> {
    let mut prefs: AppSettings =
        serde_json::from_value(settings).map_err(|err| format!("Ajustes inválidos: {err}"))?;
    if let Err(message) = proxy::normalize_url(prefs.proxy_mode, &prefs.proxy_url) {
        return Err(message);
    }
    prefs.proxy_url = prefs.proxy_url.trim().to_string();
    if prefs.max_concurrent_downloads == 0 {
        prefs.max_concurrent_downloads = 1;
    }
    if prefs.max_concurrent_downloads > 16 {
        prefs.max_concurrent_downloads = 16;
    }
    if prefs.accent.trim().is_empty() {
        prefs.accent = core_settings::DEFAULT_ACCENT.to_string();
    }
    let previous = state
        .settings
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default();
    core_settings::save(&state.data_dir, &prefs).map_err(|err| err.to_string())?;
    proxy::set_config(proxy::from_settings(&prefs));
    if previous.start_with_system != prefs.start_with_system {
        process::set_autostart(prefs.start_with_system);
    }
    if let Ok(mut guard) = state.settings.lock() {
        *guard = prefs.clone();
    }
    let dark = theme::detect_dark();
    if let Some(window) = app.get_webview_window("main") {
        let active = effects::apply(&window, prefs.visual_effects, dark);
        state
            .effects_active
            .store(active, std::sync::atomic::Ordering::Relaxed);
    }
    // Best-effort live updates to a running daemon; saving never fails if the
    // daemon is not up yet (it will read the same settings at startup).
    if let Ok(Some(endpoint)) =
        Ok::<_, ()>(ndm_core::rpc_client::RpcEndpoint::discover(&state.data_dir))
    {
        let _ = ndm_core::rpc_client::call_async(
            &endpoint,
            "queue.configure",
            json!({
                "max_concurrent": prefs.max_concurrent_downloads,
                "done_action": prefs.queue_done_action.as_str(),
            }),
            std::time::Duration::from_secs(3),
        )
        .await;
        let _ = ndm_core::rpc_client::call_async(
            &endpoint,
            "speed_limit.set",
            json!({ "bytes_per_sec": prefs.global_speed_limit_bps }),
            std::time::Duration::from_secs(3),
        )
        .await;
    }
    let _ = app.emit("ndm://settings", &prefs);
    Ok(prefs)
}

async fn call(state: &State<'_, AppState>, method: &str, params: Value) -> Result<Value, String> {
    poller::rpc_call(&state.data_dir, method, params).await
}

#[tauri::command]
pub async fn task_add(
    state: State<'_, AppState>,
    url: String,
    final_url: Option<String>,
    filename: Option<String>,
    dest_dir: Option<String>,
    paused: Option<bool>,
    expected_hash: Option<String>,
) -> Result<Value, String> {
    let mut params = json!({ "url": url });
    if let Some(value) = final_url.filter(|value| !value.trim().is_empty()) {
        params["finalUrl"] = Value::String(value);
    }
    if let Some(value) = filename.filter(|value| !value.trim().is_empty()) {
        params["filename"] = Value::String(value);
    }
    if let Some(value) = dest_dir.filter(|value| !value.trim().is_empty()) {
        params["destDir"] = Value::String(value);
    }
    if let Some(value) = expected_hash.filter(|value| !value.trim().is_empty()) {
        params["expected_hash"] = Value::String(value);
    }
    if paused.unwrap_or(false) {
        params["paused"] = Value::Bool(true);
    }
    call(&state, "task.add", params).await
}

#[tauri::command]
pub async fn task_pause(state: State<'_, AppState>, task_id: String) -> Result<Value, String> {
    call(&state, "task.pause", json!({ "task_id": task_id })).await
}

#[tauri::command]
pub async fn task_resume(state: State<'_, AppState>, task_id: String) -> Result<Value, String> {
    call(&state, "task.resume", json!({ "task_id": task_id })).await
}

#[tauri::command]
pub async fn task_cancel(state: State<'_, AppState>, task_id: String) -> Result<Value, String> {
    call(&state, "task.cancel", json!({ "task_id": task_id })).await
}

#[tauri::command]
pub async fn task_retry(state: State<'_, AppState>, task_id: String) -> Result<Value, String> {
    call(&state, "task.retry", json!({ "task_id": task_id })).await
}

#[tauri::command]
pub async fn task_remove(
    state: State<'_, AppState>,
    task_id: String,
    delete_file: Option<bool>,
) -> Result<Value, String> {
    call(
        &state,
        "task.remove",
        json!({ "task_id": task_id, "delete_file": delete_file.unwrap_or(false) }),
    )
    .await
}

#[tauri::command]
pub async fn task_clear_completed(state: State<'_, AppState>) -> Result<Value, String> {
    call(&state, "task.clear_completed", json!({})).await
}

#[tauri::command]
pub async fn task_refresh_source(
    state: State<'_, AppState>,
    task_id: String,
    url: String,
    cookies: Option<String>,
    headers: Option<String>,
) -> Result<Value, String> {
    let mut params = json!({ "task_id": task_id, "url": url });
    if let Some(value) = cookies.filter(|value| !value.trim().is_empty()) {
        params["cookies"] = Value::String(value);
    }
    if let Some(value) = headers.filter(|value| !value.trim().is_empty()) {
        params["headers"] = Value::String(value);
    }
    call(&state, "task.refresh_source", params).await
}

#[tauri::command]
pub async fn probe_url(
    state: State<'_, AppState>,
    url: String,
    filename: Option<String>,
    final_url: Option<String>,
) -> Result<Value, String> {
    let mut params = json!({ "url": url });
    if let Some(value) = filename.filter(|value| !value.trim().is_empty()) {
        params["filename"] = Value::String(value);
    }
    if let Some(value) = final_url.filter(|value| !value.trim().is_empty()) {
        params["finalUrl"] = Value::String(value);
    }
    call(&state, "task.probe_confirm", params).await
}

#[tauri::command]
pub async fn confirm_resolve(
    state: State<'_, AppState>,
    confirm_id: String,
    action: String,
    filename: Option<String>,
    dest_dir: Option<String>,
    expected_hash: Option<String>,
) -> Result<Value, String> {
    // "start" and "later" create the task; resolve those directly so optional
    // metadata (hash, filename, folder) is always applied.
    if action == "cancel" {
        return call(
            &state,
            "confirm.resolve",
            json!({ "confirm_id": confirm_id, "action": "cancel" }),
        )
        .await;
    }
    let list = call(&state, "confirm.list", json!({})).await?;
    let confirms = list
        .get("confirms")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let entry = confirms
        .iter()
        .find(|item| {
            item.get("confirm_id")
                .or_else(|| item.get("id"))
                .and_then(Value::as_str)
                == Some(confirm_id.as_str())
        })
        .cloned();
    let Some(entry) = entry else {
        return Err("La descarga pendiente ya no existe.".to_string());
    };
    let confirm_url = entry.get("url").and_then(Value::as_str).unwrap_or("");
    let final_url = entry
        .get("final_url")
        .or_else(|| entry.get("finalUrl"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let file = filename
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            entry
                .get("filename")
                .and_then(Value::as_str)
                .map(str::to_string)
        });
    let dir = dest_dir
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            entry
                .get("dest_dir")
                .and_then(Value::as_str)
                .map(str::to_string)
        });
    let mut params = json!({
        "url": confirm_url,
        "filename": file,
        "destDir": dir,
    });
    if let Some(value) = final_url {
        params["finalUrl"] = Value::String(value);
    }
    if let Some(value) = expected_hash.filter(|value| !value.trim().is_empty()) {
        params["expected_hash"] = Value::String(value);
    }
    if action == "later" {
        params["paused"] = Value::Bool(true);
    }
    let task = call(&state, "task.add", params).await?;
    let _ = call(
        &state,
        "confirm.resolve",
        json!({ "confirm_id": confirm_id, "action": "cancel" }),
    )
    .await;
    Ok(json!({ "ok": true, "confirm_id": confirm_id, "action": action, "task": task }))
}

#[tauri::command]
pub async fn confirm_cancel(
    state: State<'_, AppState>,
    confirm_id: String,
) -> Result<Value, String> {
    call(
        &state,
        "confirm.resolve",
        json!({ "confirm_id": confirm_id, "action": "cancel" }),
    )
    .await
}

#[tauri::command]
pub async fn speed_limit_set(
    state: State<'_, AppState>,
    bytes_per_sec: u64,
) -> Result<Value, String> {
    call(
        &state,
        "speed_limit.set",
        json!({ "bytes_per_sec": bytes_per_sec }),
    )
    .await
}

#[tauri::command]
pub async fn sidecars_status(state: State<'_, AppState>) -> Result<Value, String> {
    call(&state, "sidecars.status", json!({})).await
}

#[tauri::command]
pub async fn pick_folder(initial: Option<String>, title: Option<String>) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut dialog = rfd::FileDialog::new();
        if let Some(title) = title {
            dialog = dialog.set_title(&title);
        }
        if let Some(initial) = initial {
            let path = Path::new(&initial);
            if path.is_dir() {
                dialog = dialog.set_directory(path);
            }
        }
        dialog
            .pick_folder()
            .map(|folder| folder.to_string_lossy().to_string())
    })
    .await
    .ok()
    .flatten()
}

fn spawn_os_open(program: &str, args: &[String]) -> bool {
    std::process::Command::new(program)
        .args(args)
        .spawn()
        .is_ok()
}

#[tauri::command]
pub fn open_path(path: String, reveal: Option<bool>) -> Result<(), String> {
    let target = PathBuf::from(&path);
    if !target.exists() {
        return Err("La carpeta o el archivo ya no existe.".to_string());
    }
    let open_target = if reveal.unwrap_or(false) {
        target
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| target.clone())
    } else {
        target.clone()
    };
    #[cfg(target_os = "windows")]
    {
        let ok = if reveal.unwrap_or(false) {
            let arg = format!("/select,{}", target.display());
            spawn_os_open("explorer", &[arg])
        } else {
            spawn_os_open("explorer", &[open_target.to_string_lossy().to_string()])
        };
        if ok {
            return Ok(());
        }
    }
    #[cfg(target_os = "macos")]
    {
        let ok = if reveal.unwrap_or(false) {
            spawn_os_open(
                "open",
                &["-R".to_string(), target.to_string_lossy().to_string()],
            )
        } else {
            spawn_os_open("open", &[open_target.to_string_lossy().to_string()])
        };
        if ok {
            return Ok(());
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if spawn_os_open("xdg-open", &[open_target.to_string_lossy().to_string()]) {
            return Ok(());
        }
    }
    Err("No se pudo abrir la carpeta en el sistema.".to_string())
}

#[tauri::command]
pub fn open_url(url: String) -> Result<(), String> {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("magnet:"))
    {
        return Err("Solo se pueden abrir enlaces http, https o magnet.".to_string());
    }
    #[cfg(target_os = "windows")]
    let result = spawn_os_open(
        "cmd",
        &[
            "/C".to_string(),
            "start".to_string(),
            String::new(),
            trimmed.to_string(),
        ],
    );
    #[cfg(target_os = "macos")]
    let result = spawn_os_open("open", &[trimmed.to_string()]);
    #[cfg(all(unix, not(target_os = "macos")))]
    let result = spawn_os_open("xdg-open", &[trimmed.to_string()]);
    if result {
        Ok(())
    } else {
        Err("No se pudo abrir el enlace en el navegador.".to_string())
    }
}

#[tauri::command]
pub fn copy_text(text: String) -> Result<(), String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|err| err.to_string())?;
    clipboard.set_text(text).map_err(|err| err.to_string())
}

#[tauri::command]
pub fn read_clipboard() -> Option<String> {
    arboard::Clipboard::new()
        .ok()
        .and_then(|mut clipboard| clipboard.get_text().ok())
}

#[tauri::command]
pub fn window_minimize(window: WebviewWindow) {
    let _ = window.minimize();
}

#[tauri::command]
pub fn window_toggle_maximize(window: WebviewWindow) {
    if window.is_maximized().unwrap_or(false) {
        let _ = window.unmaximize();
    } else {
        let _ = window.maximize();
    }
}

#[tauri::command]
pub fn window_close(window: WebviewWindow) {
    // Closing the main window keeps the tray service alive.
    let _ = window.hide();
}

#[tauri::command]
pub fn quit_app(app: AppHandle) {
    app.exit(0);
}

#[tauri::command]
pub async fn install_browser_hosts(state: State<'_, AppState>) -> Result<Value, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<Value, String> {
        let home = dirs::home_dir().unwrap_or_default();
        let exe = std::env::current_exe().map_err(|err| err.to_string())?;
        let host = browser_hosts::resolve_bridge_binary(&exe);
        let report = browser_hosts::install_with_home(false, &home, &data_dir, &host)
            .map_err(|err| err.to_string())?;
        Ok(json!({
            "ok": true,
            "installed": report.entries.len(),
            "host_path": report.host_path.to_string_lossy(),
            "chromium_extension_id": report.chromium_extension_id,
            "firefox_gecko_id": report.firefox_gecko_id,
        }))
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
pub async fn remove_browser_hosts(state: State<'_, AppState>) -> Result<Value, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<Value, String> {
        let home = dirs::home_dir().unwrap_or_default();
        let exe = std::env::current_exe().map_err(|err| err.to_string())?;
        let host = browser_hosts::resolve_bridge_binary(&exe);
        let report = browser_hosts::uninstall_with_home(false, &home, &data_dir, &host)
            .map_err(|err| err.to_string())?;
        Ok(json!({ "ok": true, "removed": report.entries.len() }))
    })
    .await
    .map_err(|err| err.to_string())?
}

/// Executes the shutdown / suspend action once the 30 s countdown finishes.
#[tauri::command]
pub async fn system_power(app: AppHandle, action: String) -> Result<Value, String> {
    match action.as_str() {
        "quit" => {
            app.exit(0);
            Ok(json!({ "ok": true, "action": "quit" }))
        }
        "shutdown" | "suspend" => {
            tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
                #[cfg(target_os = "windows")]
                {
                    let args: Vec<&str> = if action == "shutdown" {
                        vec!["/s", "/t", "0"]
                    } else {
                        vec!["/h"]
                    };
                    let status = std::process::Command::new("shutdown").args(&args).status();
                    if status.map(|s| s.success()).unwrap_or(false) {
                        return Ok(());
                    }
                }
                #[cfg(target_os = "macos")]
                {
                    let script = if action == "shutdown" {
                        "tell application \"System Events\" to shut down"
                    } else {
                        "tell application \"System Events\" to sleep"
                    };
                    let status = std::process::Command::new("osascript")
                        .args(["-e", script])
                        .status();
                    if status.map(|s| s.success()).unwrap_or(false) {
                        return Ok(());
                    }
                    if action == "suspend" {
                        let status = std::process::Command::new("pmset")
                            .args(["sleepnow"])
                            .status();
                        if status.map(|s| s.success()).unwrap_or(false) {
                            return Ok(());
                        }
                    }
                }
                #[cfg(all(unix, not(target_os = "macos")))]
                {
                    let attempts: [(&str, &[&str]); 2] = if action == "shutdown" {
                        [("systemctl", &["poweroff"]), ("shutdown", &["-h", "now"])]
                    } else {
                        [("systemctl", &["suspend"]), ("loginctl", &["suspend"])]
                    };
                    for (program, args) in attempts {
                        if let Ok(status) = std::process::Command::new(program).args(args).status()
                        {
                            if status.success() {
                                return Ok(());
                            }
                        }
                    }
                }
                Err("No se pudo ejecutar la acción de energía.".to_string())
            })
            .await
            .map_err(|err| err.to_string())?
            .map(|_| json!({ "ok": true }))
        }
        other => Err(format!("Acción desconocida: {other}")),
    }
}

/// Proxy validation for the settings dialog (network tab).
#[tauri::command]
pub fn validate_proxy(mode: String, url: String) -> Result<Option<String>, String> {
    let mode = ProxyMode::parse(&mode).ok_or_else(|| "Modo de proxy desconocido".to_string())?;
    proxy::normalize_url(mode, &url)
}
