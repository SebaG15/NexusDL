//! Native Messaging request handling shared by `ndm bridge` and tests.
//!
//! The bridge validates the canonical host name, sanitizes filenames to a
//! basename and handles `url` + `finalUrl` from the extension (signed
//! redirects such as GitHub `release-assets.githubusercontent.com`). When a
//! daemon is running it queues the task through JSON-RPC (`task.add`);
//! otherwise it falls back to the local SQLite queue.

use crate::models::Task;
use crate::native_messaging::NATIVE_HOST_NAME;
use crate::paths;
use crate::rpc_client::{self, RpcEndpoint};
use crate::sanitize::sanitize_filename;
use crate::storage;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

fn new_task_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{:x}-{:x}-{:x}", nanos, std::process::id(), counter)
}

fn error_response(code: &str, message: &str) -> Value {
    json!({
        "ok": false,
        "code": code,
        "error": message,
        "host_name": NATIVE_HOST_NAME,
    })
}

fn filename_from_url(url: &str) -> Option<String> {
    let without_scheme = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let without_fragment = without_scheme.split('#').next().unwrap_or(without_scheme);
    let without_query = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    let path = without_query
        .split_once('/')
        .map(|(_, rest)| rest)
        .unwrap_or("");
    let last = path.rsplit('/').find(|part| !part.is_empty())?;
    Some(last.to_string())
}

fn is_http_url(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://")) && value.len() > 8
}

/// Handles one decoded Native Messaging request (local queue only).
pub fn handle_message(
    message: &Value,
    data_dir: &Path,
    download_dir: &Path,
    version: &str,
) -> Value {
    handle_message_with_endpoint(message, data_dir, download_dir, version, None)
}

/// Handles one request. With `endpoint` the task is queued through the live
/// daemon; if the daemon call fails, the local SQLite queue is used instead.
pub fn handle_message_with_endpoint(
    message: &Value,
    data_dir: &Path,
    download_dir: &Path,
    version: &str,
    endpoint: Option<&RpcEndpoint>,
) -> Value {
    if let Some(host) = message.get("host").and_then(Value::as_str) {
        if !host.is_empty() && host != NATIVE_HOST_NAME {
            return error_response(
                "invalid_host",
                &format!("host nativo inválido: {host} (esperado {NATIVE_HOST_NAME})"),
            );
        }
    }

    let message_type = message.get("type").and_then(Value::as_str).unwrap_or("");
    let url = message.get("url").and_then(Value::as_str);

    if message_type == "queue" {
        let mut tasks: Vec<Value> = Vec::new();
        let rpc = endpoint.and_then(|ep| rpc_client::call_blocking(ep, "task.list", json!({})).ok());
        if let Some(value) = rpc {
            if let Some(list) = value.get("tasks").and_then(Value::as_array) {
                let mut items: Vec<&Value> = list.iter().collect();
                items.sort_by_key(|task| {
                    let status = task.get("status").and_then(Value::as_str).unwrap_or("");
                    match status {
                        "downloading" | "queued" | "paused" => 0,
                        "failed" | "expired_link" => 1,
                        _ => 2,
                    }
                });
                for task in items.into_iter().take(12) {
                    tasks.push(json!({
                        "id": task.get("task_id").or_else(|| task.get("id")).cloned().unwrap_or(Value::Null),
                        "filename": task.get("filename").cloned().unwrap_or(Value::Null),
                        "status": task.get("status").cloned().unwrap_or(Value::Null),
                        "downloaded_bytes": task.get("downloaded_bytes").and_then(Value::as_u64).unwrap_or(0),
                        "total_bytes": task.get("total_bytes").and_then(Value::as_u64).unwrap_or(0),
                        "speed_bps": task.get("speed_bps").and_then(Value::as_u64).unwrap_or(0),
                    }));
                }
            }
        } else {
            let db_path = data_dir.join(paths::DB_FILENAME);
            if let Ok(conn) = storage::open_db(&db_path) {
                if let Ok(list) = storage::list_tasks(&conn) {
                    for task in list.into_iter().take(12) {
                        tasks.push(json!({
                            "id": task.id,
                            "filename": task.filename,
                            "status": task.status,
                            "downloaded_bytes": task.downloaded_bytes,
                            "total_bytes": task.total_bytes,
                            "speed_bps": 0,
                        }));
                    }
                }
            }
        }
        return json!({
            "ok": true,
            "tasks": tasks,
            "host_name": NATIVE_HOST_NAME,
            "version": version,
        });
    }

    if message_type == "ping" || (url.is_none() && message_type.is_empty()) {
        return json!({
            "ok": true,
            "host_name": NATIVE_HOST_NAME,
            "name": paths::APP_NAME,
            "version": version,
            "daemon": endpoint.is_some(),
        });
    }

    let Some(url) = url else {
        return error_response("invalid_request", "falta el campo url");
    };
    let trimmed = url.trim();
    if !is_http_url(trimmed) {
        return error_response("invalid_url", "solo se admiten URLs http/https");
    }
    let final_url = message
        .get("finalUrl")
        .or_else(|| message.get("final_url"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let Some(final_url) = final_url {
        if !is_http_url(final_url) {
            return error_response("invalid_url", "finalUrl debe ser http/https");
        }
    }
    // Signed redirects (GitHub release assets, S3, ...) only work with the
    // final URL; prefer it as the download source while keeping the original.
    let source_url = final_url.unwrap_or(trimmed);

    let suggested = message
        .get("suggested_filename")
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
        .map(|name| name.to_string())
        .or_else(|| filename_from_url(trimmed))
        .or_else(|| filename_from_url(source_url));
    let filename = sanitize_filename(suggested.as_deref().unwrap_or(""));
    if filename.is_empty() || filename.contains(['/', '\\']) {
        return error_response("invalid_filename", "no se pudo obtener un nombre válido");
    }

    let settings = crate::settings::load(data_dir);
    let base_dir = settings
        .default_dir
        .clone()
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(|| download_dir.to_string_lossy().to_string());
    let kind = crate::router::SmartRouter::auto()
        .classify(trimmed, None)
        .kind;
    let (category, folder) = crate::daemon::category_for(&filename, kind);
    let dest_dir = if settings.remember_category_folder {
        settings
            .category_dir(category)
            .map(str::to_string)
            .unwrap_or_else(|| {
                std::path::PathBuf::from(&base_dir)
                    .join(folder)
                    .to_string_lossy()
                    .to_string()
            })
    } else {
        base_dir
    };

    if let Some(endpoint) = endpoint {
        let mut params = json!({
            "url": trimmed,
            "filename": filename,
            "destDir": dest_dir,
        });
        if let Some(final_url) = final_url {
            params["finalUrl"] = Value::String(final_url.to_string());
        }
        // Classic IDM flow: the task waits for the user when the option is on.
        let settings = crate::settings::load(data_dir);
        if settings.confirm_browser_downloads {
            if let Ok(result) =
                rpc_client::call_blocking(endpoint, "confirm.request", params.clone())
            {
                let confirm_id = result.get("confirm_id").cloned().unwrap_or(Value::Null);
                if settings.launch_gui_on_confirm && !crate::process::gui_running(data_dir) {
                    if let Some(id) = confirm_id.as_str() {
                        let _ = crate::process::launch_gui_confirm(id);
                    }
                }
                return json!({
                    "ok": true,
                    "queued": false,
                    "pending_confirmation": true,
                    "confirm_id": confirm_id,
                    "event": "confirm_required",
                    "daemon": true,
                    "task_id": Value::Null,
                    "status": "pending_confirmation",
                    "filename": filename,
                    "dest_dir": result
                        .get("dest_dir")
                        .cloned()
                        .unwrap_or(Value::String(download_dir.to_string_lossy().to_string())),
                    "final_url": final_url,
                    "host_name": NATIVE_HOST_NAME,
                    "version": version,
                });
            }
            // If the confirmation request fails, queue the download directly so
            // the browser never loses it.
        }
        if let Ok(result) = rpc_client::call_blocking(endpoint, "task.add", params) {
            return json!({
                "ok": true,
                "queued": true,
                "daemon": true,
                "task_id": result.get("task_id").cloned().unwrap_or(Value::Null),
                "status": result.get("status").cloned().unwrap_or(Value::String("queued".to_string())),
                "filename": result.get("filename").cloned().unwrap_or(Value::String(filename.clone())),
                "dest_dir": result.get("dest_dir").cloned().unwrap_or(Value::String(download_dir.to_string_lossy().to_string())),
                "engine": result.get("engine").cloned().unwrap_or(Value::Null),
                "chain_label": result.get("chain_label").cloned().unwrap_or(Value::Null),
                "host_name": NATIVE_HOST_NAME,
                "version": version,
            });
        }
        // Daemon unreachable or rejected the call: keep the download queued
        // locally so the browser never loses the request.
    }

    let task = Task {
        id: new_task_id(),
        url: source_url.to_string(),
        filename: filename.clone(),
        dest_dir: dest_dir.clone(),
        status: "queued".to_string(),
        total_bytes: 0,
        downloaded_bytes: 0,
    };

    let db_path = data_dir.join(paths::DB_FILENAME);
    let saved = storage::open_db(&db_path).and_then(|conn| storage::upsert_task(&conn, &task));
    if let Err(err) = saved {
        return error_response("storage_error", &err.to_string());
    }

    json!({
        "ok": true,
        "queued": true,
        "daemon": false,
        "task_id": task.id,
        "status": task.status,
        "filename": task.filename,
        "dest_dir": task.dest_dir,
        "final_url": final_url,
        "host_name": NATIVE_HOST_NAME,
        "version": version,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_messaging::NATIVE_HOST_NAME;
    use serde_json::json;

    fn temp_dirs() -> (std::path::PathBuf, std::path::PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let downloads = tmp.path().join("Downloads");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&downloads).unwrap();
        let (data, downloads) = (data.clone(), downloads.clone());
        std::mem::forget(tmp);
        (data, downloads)
    }

    #[test]
    fn ping_reports_host_name_and_version() {
        let dirs = temp_dirs();
        let response = handle_message(&json!({"type": "ping"}), &dirs.0, &dirs.1, "3.0.0");
        assert_eq!(response["ok"], true);
        assert_eq!(response["host_name"], NATIVE_HOST_NAME);
        assert_eq!(response["version"], "3.0.0");
    }

    #[test]
    fn queues_download_with_sanitized_basename_and_separate_dest_dir() {
        let dirs = temp_dirs();
        let response = handle_message(
            &json!({
                "url": "https://example.com/files/archive.zip?token=abc",
                "suggested_filename": "..\\..\\evil/CON.zip",
                "host": NATIVE_HOST_NAME
            }),
            &dirs.0,
            &dirs.1,
            "3.0.0",
        );
        assert_eq!(response["ok"], true);
        assert_eq!(response["queued"], true);
        assert_eq!(response["filename"], "_CON.zip");
        let expected_dir = dirs.1.join("Comprimidos");
        assert_eq!(
            response["dest_dir"],
            expected_dir.to_string_lossy().to_string()
        );
        let task_id = response["task_id"].as_str().unwrap().to_string();

        let conn = storage::open_db(&dirs.0.join(paths::DB_FILENAME)).unwrap();
        let task = storage::get_task(&conn, &task_id).unwrap().unwrap();
        assert_eq!(task.filename, "_CON.zip");
        assert_eq!(task.dest_dir, expected_dir.to_string_lossy().to_string());
        assert!(!task.filename.contains('/'));
        assert_eq!(task.status, "queued");
    }

    #[test]
    fn prefers_final_url_for_signed_redirects() {
        let dirs = temp_dirs();
        let response = handle_message(
            &json!({
                "url": "https://github.com/SebaG15/Ultra-Download-Manager/releases/download/v3/ndm_setup.exe",
                "finalUrl": "https://release-assets.githubusercontent.com/github-production-release-asset/123?sp=r&sig=abc",
                "suggested_filename": "ndm_setup.exe"
            }),
            &dirs.0,
            &dirs.1,
            "3.0.0",
        );
        assert_eq!(response["ok"], true);
        assert_eq!(response["final_url"], "https://release-assets.githubusercontent.com/github-production-release-asset/123?sp=r&sig=abc");
        let task_id = response["task_id"].as_str().unwrap();
        let conn = storage::open_db(&dirs.0.join(paths::DB_FILENAME)).unwrap();
        let task = storage::get_task(&conn, task_id).unwrap().unwrap();
        assert!(task
            .url
            .starts_with("https://release-assets.githubusercontent.com/"));

        let invalid = handle_message(
            &json!({"url": "https://example.com/a.zip", "finalUrl": "file:///etc/passwd"}),
            &dirs.0,
            &dirs.1,
            "3.0.0",
        );
        assert_eq!(invalid["ok"], false);
        assert_eq!(invalid["code"], "invalid_url");
    }

    #[test]
    fn rejects_non_http_url_and_wrong_host() {
        let dirs = temp_dirs();
        let bad_url = handle_message(
            &json!({"url": "file:///etc/passwd"}),
            &dirs.0,
            &dirs.1,
            "3.0.0",
        );
        assert_eq!(bad_url["ok"], false);
        assert_eq!(bad_url["code"], "invalid_url");

        let bad_host = handle_message(
            &json!({"url": "https://example.com/a.zip", "host": "com.legacy.bridge"}),
            &dirs.0,
            &dirs.1,
            "3.0.0",
        );
        assert_eq!(bad_host["ok"], false);
        assert_eq!(bad_host["code"], "invalid_host");
    }

    #[test]
    fn derives_safe_filename_from_url_when_not_suggested() {
        let dirs = temp_dirs();
        let response = handle_message(
            &json!({"url": "https://example.com/dl/my%20file.zip?x=1"}),
            &dirs.0,
            &dirs.1,
            "3.0.0",
        );
        assert_eq!(response["ok"], true);
        assert_eq!(response["filename"], "my%20file.zip");
    }
}
