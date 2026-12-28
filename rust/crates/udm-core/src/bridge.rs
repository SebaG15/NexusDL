//! Native Messaging request handling shared by `udm bridge` and tests.

use crate::models::Task;
use crate::native_messaging::NATIVE_HOST_NAME;
use crate::paths;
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

/// Handles one decoded Native Messaging request and returns the response object.
pub fn handle_message(
    message: &Value,
    data_dir: &Path,
    download_dir: &Path,
    version: &str,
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

    if message_type == "ping" || (url.is_none() && message_type.is_empty()) {
        return json!({
            "ok": true,
            "host_name": NATIVE_HOST_NAME,
            "name": paths::APP_NAME,
            "version": version,
        });
    }

    let Some(url) = url else {
        return error_response("invalid_request", "falta el campo url");
    };
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) || trimmed.len() <= 8 {
        return error_response("invalid_url", "solo se admiten URLs http/https");
    }

    let suggested = message
        .get("suggested_filename")
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
        .map(|name| name.to_string())
        .or_else(|| filename_from_url(trimmed));
    let filename = sanitize_filename(suggested.as_deref().unwrap_or(""));
    if filename.is_empty() || filename.contains(['/', '\\']) {
        return error_response("invalid_filename", "no se pudo obtener un nombre válido");
    }

    let task = Task {
        id: new_task_id(),
        url: trimmed.to_string(),
        filename: filename.clone(),
        dest_dir: download_dir.to_string_lossy().to_string(),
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
        "task_id": task.id,
        "status": task.status,
        "filename": task.filename,
        "dest_dir": task.dest_dir,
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
        assert_eq!(response["dest_dir"], dirs.1.to_string_lossy().to_string());
        let task_id = response["task_id"].as_str().unwrap().to_string();

        let conn = storage::open_db(&dirs.0.join(paths::DB_FILENAME)).unwrap();
        let task = storage::get_task(&conn, &task_id).unwrap().unwrap();
        assert_eq!(task.filename, "_CON.zip");
        assert_eq!(task.dest_dir, dirs.1.to_string_lossy().to_string());
        assert!(!task.filename.contains('/'));
        assert_eq!(task.status, "queued");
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
            &json!({"url": "https://example.com/a.zip", "host": "com.aria2dm.bridge"}),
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
