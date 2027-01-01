//! Background live-state poller. Keeps one persistent WebSocket to the local
//! `ndm` daemon and forwards task/confirmation state to the webview through
//! Tauri events. The daemon is auto-started when it is not running.

use futures_util::{SinkExt, StreamExt};
use ndm_core::rpc_client::{self, RpcEndpoint};
use ndm_core::{process, settings};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tokio::time::interval;
use tokio_tungstenite::tungstenite::Message;

const TASK_POLL: Duration = Duration::from_millis(200);
const CONFIRM_EVERY_TICKS: u64 = 4;

pub fn spawn(app: AppHandle, data_dir: PathBuf) {
    tauri::async_runtime::spawn(async move {
        let mut last_launch = Instant::now() - Duration::from_secs(30);
        loop {
            let Some(endpoint) = discover_or_launch(&data_dir, &mut last_launch).await else {
                let _ = app.emit("ndm://connection", json!({"connected": false}));
                tokio::time::sleep(Duration::from_millis(600)).await;
                continue;
            };
            match rpc_client::connect(&endpoint).await {
                Ok(mut ws) => {
                    let _ = app.emit("ndm://connection", json!({"connected": true}));
                    let mut next_id = 1u64;
                    let mut pending: HashMap<u64, &'static str> = HashMap::new();
                    let mut ticker = interval(TASK_POLL);
                    let mut ticks = 0u64;
                    #[allow(unused_assignments)]
                    let mut lost = false;
                    loop {
                        tokio::select! {
                            _ = ticker.tick() => {
                                let request = json!({"jsonrpc":"2.0","id":next_id,"method":"task.list","params":{}});
                                pending.insert(next_id, "tasks");
                                next_id += 1;
                                if ws.send(Message::Text(request.to_string().into())).await.is_err() {
                                    lost = true;
                                    break;
                                }
                                if ticks % CONFIRM_EVERY_TICKS == 0 {
                                    let request = json!({"jsonrpc":"2.0","id":next_id,"method":"confirm.list","params":{}});
                                    pending.insert(next_id, "confirms");
                                    next_id += 1;
                                    if ws.send(Message::Text(request.to_string().into())).await.is_err() {
                                        lost = true;
                                        break;
                                    }
                                }
                                ticks = ticks.wrapping_add(1);
                            }
                            incoming = ws.next() => {
                                match incoming {
                                    Some(Ok(Message::Text(text))) => {
                                        let Ok(value) = serde_json::from_str::<Value>(text.as_str()) else { continue };
                                        if let Some(method) = value.get("method").and_then(Value::as_str) {
                                            let params = value.get("params").cloned().unwrap_or(Value::Null);
                                            match method {
                                                "confirm_required" => {
                                                    let _ = app.emit("ndm://confirm", params);
                                                }
                                                "queue.completed" => {
                                                    let _ = app.emit("ndm://queue-completed", params);
                                                }
                                                _ => {}
                                            }
                                            continue;
                                        }
                                        let Some(id) = value.get("id").and_then(Value::as_u64) else { continue };
                                        let Some(kind) = pending.remove(&id) else { continue };
                                        if let Some(error) = value.get("error") {
                                            let message = error.get("message").and_then(Value::as_str).unwrap_or("error RPC");
                                            let _ = app.emit("ndm://error", json!({"message": message}));
                                            continue;
                                        }
                                        let result = value.get("result").cloned().unwrap_or(Value::Null);
                                        match kind {
                                            "tasks" => {
                                                let payload = json!({
                                                    "tasks": result.get("tasks").cloned().unwrap_or_else(|| json!([])),
                                                    "speed_limit_bps": result.get("speed_limit_bps").and_then(Value::as_u64).unwrap_or(0),
                                                });
                                                let _ = app.emit("ndm://tasks", payload);
                                            }
                                            "confirms" => {
                                                let payload = json!({
                                                    "confirms": result.get("confirms").cloned().unwrap_or_else(|| json!([])),
                                                });
                                                let _ = app.emit("ndm://confirms", payload);
                                            }
                                            _ => {}
                                        }
                                    }
                                    Some(Ok(Message::Ping(payload))) => {
                                        let _ = ws.send(Message::Pong(payload)).await;
                                    }
                                    Some(Ok(Message::Close(_))) | None => {
                                        lost = true;
                                        break;
                                    }
                                    Some(Ok(_)) => {}
                                    Some(Err(_)) => {
                                        lost = true;
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    let _ = lost;
                    let _ = app.emit("ndm://connection", json!({"connected": false}));
                    tokio::time::sleep(Duration::from_millis(350)).await;
                }
                Err(_) => {
                    let _ = app.emit("ndm://connection", json!({"connected": false}));
                    tokio::time::sleep(Duration::from_millis(600)).await;
                }
            }
        }
    });
}

/// Discovers the daemon endpoint or starts `ndm daemon` (throttled retries).
pub async fn discover_or_launch(data_dir: &Path, last_launch: &mut Instant) -> Option<RpcEndpoint> {
    if let Some(endpoint) = RpcEndpoint::discover(data_dir) {
        return Some(endpoint);
    }
    if last_launch.elapsed() >= Duration::from_secs(2) {
        *last_launch = Instant::now();
        let prefs = settings::load(data_dir);
        let port = if prefs.daemon_port == 0 {
            None
        } else {
            Some(prefs.daemon_port)
        };
        let _ = process::launch_daemon(port);
    }
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_millis(120)).await;
        if let Some(endpoint) = RpcEndpoint::discover(data_dir) {
            return Some(endpoint);
        }
    }
    None
}

/// One-shot RPC call with auto-start and a timeout. Used by Tauri commands.
pub async fn rpc_call(data_dir: &Path, method: &str, params: Value) -> Result<Value, String> {
    let mut last_launch = Instant::now() - Duration::from_secs(30);
    let endpoint = discover_or_launch(data_dir, &mut last_launch)
        .await
        .ok_or_else(|| "Sin conexión con el servicio de descargas. Reintentando…".to_string())?;
    rpc_client::call_async(&endpoint, method, params, Duration::from_secs(45))
        .await
        .map_err(|err| err.to_string())
}
