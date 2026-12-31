//! Background tokio thread that talks JSON-RPC 2.0 over WebSocket to the
//! `nexusdm` daemon. It owns the persistent connection, applies `task.event`
//! notifications at ~12 Hz, receives `confirm_required` requests and
//! auto-starts the sibling `nexusdm daemon` when none is running.

#![allow(clippy::ptr_arg)]

use crate::model::TaskView;
use futures_util::{SinkExt, StreamExt};
use nexusdm_core::process;
use nexusdm_core::rpc_client::{self, RpcEndpoint, WsStream};
use nexusdm_core::settings;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio_tungstenite::tungstenite::Message;

const EVENT_THROTTLE: Duration = Duration::from_millis(80);
const LIST_POLL: Duration = Duration::from_millis(1000);
const LAUNCH_RETRY: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmRequest {
    pub confirm_id: String,
    pub url: String,
    pub final_url: Option<String>,
    pub filename: String,
    pub dest_dir: String,
    pub category: String,
}

impl ConfirmRequest {
    fn from_json(value: &Value) -> Option<Self> {
        let confirm_id = value
            .get("confirm_id")
            .or_else(|| value.get("id"))
            .and_then(Value::as_str)?
            .to_string();
        let url = value.get("url").and_then(Value::as_str)?.to_string();
        Some(Self {
            confirm_id,
            url,
            final_url: value
                .get("final_url")
                .and_then(Value::as_str)
                .map(str::to_string),
            filename: value
                .get("filename")
                .and_then(Value::as_str)
                .unwrap_or("download")
                .to_string(),
            dest_dir: value
                .get("dest_dir")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            category: value
                .get("category")
                .and_then(Value::as_str)
                .unwrap_or("otros")
                .to_string(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct TaskAdded {
    pub task_id: String,
    pub filename: String,
    pub dest_dir: String,
}

#[derive(Debug, Clone)]
pub struct ProbeResult {
    pub confirm_id: String,
    pub url: String,
    pub ok: bool,
    pub filename: String,
    pub final_url: Option<String>,
    pub total_bytes: u64,
    pub resumable: bool,
    pub engine: String,
    pub engine_label: String,
    pub chain_label: String,
    pub category: String,
    pub suggested_dir: String,
    pub content_type: Option<String>,
    pub needs_extractor: bool,
    pub error: Option<String>,
    pub expired: bool,
}

#[derive(Debug, Clone)]
pub struct SidecarItem {
    pub name: String,
    pub version: String,
    pub origin: String,
    pub state: String,
    pub ok: bool,
}

#[derive(Debug, Clone)]
pub enum UiEvent {
    Connection {
        connected: bool,
        error: Option<String>,
    },
    Tasks {
        tasks: Vec<TaskView>,
        speed_limit_bps: Option<u64>,
    },
    ConfirmRequired(ConfirmRequest),
    ConfirmPending(Vec<ConfirmRequest>),
    ConfirmResolved(String),
    Probe(ProbeResult),
    TaskAdded(TaskAdded),
    Sidecars {
        items: Vec<SidecarItem>,
        user_dir: String,
        bundled_dir: String,
        error: Option<String>,
    },
    Error(String),
    QueueCompleted {
        action: String,
    },
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum Command {
    Reconnect,
    AddTask {
        url: String,
        final_url: Option<String>,
        filename: Option<String>,
        dest_dir: Option<String>,
        engine: Option<String>,
        paused: bool,
    },
    Pause(String),
    Resume(String),
    Cancel(String),
    Retry(String),
    Remove {
        id: String,
        delete_file: bool,
    },
    ClearCompleted,
    RefreshSource {
        id: String,
        url: String,
        cookies: Option<String>,
        headers: Option<String>,
    },
    SetSpeedLimit(u64),
    ProbeConfirm {
        confirm_id: String,
        url: String,
        filename: Option<String>,
        final_url: Option<String>,
    },
    ResolveConfirm {
        confirm_id: String,
        action: String,
        filename: Option<String>,
        dest_dir: Option<String>,
    },
    ListConfirms,
    Sidecars,
    QueueConfigure {
        max_concurrent: usize,
        done_action: String,
    },
}

#[derive(Clone)]
pub struct WorkerHandle {
    tx: UnboundedSender<Command>,
}

impl WorkerHandle {
    pub fn send(&self, command: Command) {
        let _ = self.tx.send(command);
    }
}

#[derive(Clone)]
enum Pending {
    Ignore,
    Tasks,
    ConfirmList,
    Sidecars,
    Probe { confirm_id: String, url: String },
    AddTask,
    SpeedLimit,
}

/// Starts the background RPC thread.
pub fn spawn(data_dir: PathBuf, emit: Arc<dyn Fn(UiEvent) + Send + Sync>) -> WorkerHandle {
    let (tx, rx) = unbounded_channel();
    let _ = std::thread::Builder::new()
        .name("nexusdm-rpc".to_string())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build();
            if let Ok(runtime) = runtime {
                runtime.block_on(worker_loop(data_dir, rx, emit));
            }
        });
    WorkerHandle { tx }
}

fn local_endpoint(data_dir: &std::path::Path) -> Option<RpcEndpoint> {
    let mut endpoint = RpcEndpoint::discover(data_dir)?;
    let prefs = settings::load(data_dir);
    let host = prefs.daemon_host.trim();
    if !host.is_empty() && host != endpoint.host {
        endpoint.host = host.to_string();
    }
    Some(endpoint)
}

fn maybe_launch_daemon(data_dir: &std::path::Path, last_launch: &mut Instant) -> bool {
    if last_launch.elapsed() < LAUNCH_RETRY {
        return false;
    }
    *last_launch = Instant::now();
    let prefs = settings::load(data_dir);
    let port = if prefs.daemon_port == 0 {
        None
    } else {
        Some(prefs.daemon_port)
    };
    process::launch_daemon(port)
}

fn disconnected_error(command: &Command) -> Option<String> {
    match command {
        Command::Reconnect
        | Command::Pause(_)
        | Command::Resume(_)
        | Command::Cancel(_)
        | Command::Retry(_)
        | Command::Remove { .. }
        | Command::ClearCompleted
        | Command::RefreshSource { .. }
        | Command::SetSpeedLimit(_)
        | Command::ListConfirms
        | Command::Sidecars
        | Command::QueueConfigure { .. } => None,
        Command::AddTask { .. } | Command::ResolveConfirm { .. } | Command::ProbeConfirm { .. } => {
            Some("Sin conexión con el daemon; reintentando…".to_string())
        }
    }
}

async fn send_request(
    ws: &mut WsStream,
    next_id: &mut u64,
    pending: &mut HashMap<u64, Pending>,
    method: &str,
    params: Value,
    kind: Pending,
) -> bool {
    let id = *next_id;
    *next_id += 1;
    pending.insert(id, kind);
    let payload = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    });
    ws.send(Message::Text(payload.to_string().into()))
        .await
        .is_ok()
}

async fn worker_loop(
    data_dir: PathBuf,
    mut rx: UnboundedReceiver<Command>,
    emit: Arc<dyn Fn(UiEvent) + Send + Sync>,
) {
    let mut last_launch = Instant::now() - LAUNCH_RETRY;
    let mut was_connected = false;

    loop {
        let endpoint = match local_endpoint(&data_dir) {
            Some(endpoint) => endpoint,
            None => {
                maybe_launch_daemon(&data_dir, &mut last_launch);
                if was_connected {
                    was_connected = false;
                }
                emit(UiEvent::Connection {
                    connected: false,
                    error: None,
                });
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(250)) => {}
                    command = rx.recv() => {
                        if let Some(command) = command {
                            if let Some(message) = disconnected_error(&command) {
                                emit(UiEvent::Error(message));
                            }
                        } else {
                            return;
                        }
                    }
                }
                continue;
            }
        };

        match rpc_client::connect(&endpoint).await {
            Ok(mut ws) => {
                emit(UiEvent::Connection {
                    connected: true,
                    error: None,
                });
                if let Err(reason) =
                    connection_loop(&mut ws, &data_dir, &emit, &mut rx, &mut last_launch).await
                {
                    if reason {
                        // Connection lost: report it and retry immediately.
                    }
                }
                was_connected = false;
                emit(UiEvent::Connection {
                    connected: false,
                    error: None,
                });
            }
            Err(err) => {
                if was_connected {
                    was_connected = false;
                }
                emit(UiEvent::Connection {
                    connected: false,
                    error: Some(err.to_string()),
                });
                maybe_launch_daemon(&data_dir, &mut last_launch);
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(400)) => {}
                    command = rx.recv() => {
                        if let Some(command) = command {
                            if let Some(message) = disconnected_error(&command) {
                                emit(UiEvent::Error(message));
                            }
                        } else {
                            return;
                        }
                    }
                }
            }
        }
    }
}

async fn connection_loop(
    ws: &mut WsStream,
    data_dir: &PathBuf,
    emit: &Arc<dyn Fn(UiEvent) + Send + Sync>,
    rx: &mut UnboundedReceiver<Command>,
    last_launch: &mut Instant,
) -> Result<(), bool> {
    let mut next_id = 1u64;
    let mut pending: HashMap<u64, Pending> = HashMap::new();
    let mut tasks: Vec<TaskView> = Vec::new();
    let mut speed_limit: Option<u64> = None;
    let mut dirty = false;
    let mut last_emit = Instant::now() - EVENT_THROTTLE;
    let mut last_list = Instant::now() - LIST_POLL;

    send_request(
        ws,
        &mut next_id,
        &mut pending,
        "task.list",
        json!({}),
        Pending::Tasks,
    )
    .await;
    send_request(
        ws,
        &mut next_id,
        &mut pending,
        "confirm.list",
        json!({}),
        Pending::ConfirmList,
    )
    .await;
    send_request(
        ws,
        &mut next_id,
        &mut pending,
        "sidecars.status",
        json!({}),
        Pending::Sidecars,
    )
    .await;
    let prefs = settings::load(data_dir);
    send_request(
        ws,
        &mut next_id,
        &mut pending,
        "queue.configure",
        json!({
            "max_concurrent": prefs.max_concurrent_downloads,
            "done_action": prefs.queue_done_action.as_str(),
        }),
        Pending::Ignore,
    )
    .await;

    let mut ticker = tokio::time::interval(Duration::from_millis(40));
    loop {
        tokio::select! {
            incoming = ws.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        let Ok(value) = serde_json::from_str::<Value>(text.as_str()) else { continue };
                        if let Some(method) = value.get("method").and_then(Value::as_str) {
                            let params = value.get("params").cloned().unwrap_or(Value::Null);
                            match method {
                                "task.event" => {
                                    if TaskView::merge_event(&mut tasks, &params) {
                                        send_request(ws, &mut next_id, &mut pending, "task.list", json!({}), Pending::Tasks).await;
                                    }
                                    dirty = true;
                                }
                                "queue.completed" => {
                                    let action = params
                                        .get("action")
                                        .and_then(Value::as_str)
                                        .unwrap_or("none")
                                        .to_string();
                                    emit(UiEvent::QueueCompleted { action });
                                }
                                "confirm_required" => {
                                    if let Some(confirm) = ConfirmRequest::from_json(&params) {
                                        emit(UiEvent::ConfirmRequired(confirm));
                                    }
                                }
                                "confirm.resolved" => {
                                    if let Some(id) = params.get("confirm_id").and_then(Value::as_str) {
                                        emit(UiEvent::ConfirmResolved(id.to_string()));
                                    }
                                }
                                _ => {}
                            }
                            continue;
                        }
                        let Some(id) = value.get("id").and_then(Value::as_u64) else { continue };
                        let Some(kind) = pending.remove(&id) else { continue };
                        if let Some(error) = value.get("error") {
                            let message = error.get("message").and_then(Value::as_str).unwrap_or("error RPC").to_string();
                            match kind {
                                Pending::Probe { confirm_id, url } => {
                                    let expired = error.get("code").and_then(Value::as_i64) == Some(-32010)
                                        || error.get("data").and_then(|d| d.get("expired_link")).and_then(Value::as_bool) == Some(true);
                                    emit(UiEvent::Probe(ProbeResult {
                                        confirm_id,
                                        url,
                                        ok: false,
                                        filename: String::new(),
                                        final_url: None,
                                        total_bytes: 0,
                                        resumable: false,
                                        engine: String::new(),
                                        engine_label: String::new(),
                                        chain_label: String::new(),
                                        category: String::new(),
                                        suggested_dir: String::new(),
                                        content_type: None,
                                        needs_extractor: false,
                                        error: Some(message),
                                        expired,
                                    }));
                                }
                                Pending::Sidecars => {
                                    emit(UiEvent::Sidecars {
                                        items: Vec::new(),
                                        user_dir: String::new(),
                                        bundled_dir: String::new(),
                                        error: Some(message),
                                    });
                                }
                                _ => emit(UiEvent::Error(message)),
                            }
                            continue;
                        }
                        let result = value.get("result").cloned().unwrap_or(Value::Null);
                        match kind {
                            Pending::Tasks => {
                                let items = result.get("tasks").and_then(Value::as_array).cloned().unwrap_or_default();
                                tasks = TaskView::from_list(&items);
                                if let Some(limit) = result.get("speed_limit_bps").and_then(Value::as_u64) {
                                    speed_limit = Some(limit);
                                }
                                dirty = true;
                                last_list = Instant::now();
                            }
                            Pending::ConfirmList => {
                                let items = result.get("confirms").and_then(Value::as_array).cloned().unwrap_or_default();
                                let list: Vec<ConfirmRequest> = items.iter().filter_map(ConfirmRequest::from_json).collect();
                                if !list.is_empty() {
                                    emit(UiEvent::ConfirmPending(list));
                                }
                            }
                            Pending::Sidecars => {
                                emit(sidecars_event(&result, None));
                            }
                            Pending::Probe { confirm_id, url } => {
                                emit(UiEvent::Probe(probe_result(&result, &confirm_id, &url)));
                            }
                            Pending::AddTask => {
                                if let Some(task) = TaskView::from_json(&result) {
                                    emit(UiEvent::TaskAdded(TaskAdded {
                                        task_id: task.id.clone(),
                                        filename: task.filename.clone(),
                                        dest_dir: task.dest_dir.clone(),
                                    }));
                                    if !tasks.iter().any(|item| item.id == task.id) {
                                        tasks.push(task);
                                    }
                                    dirty = true;
                                }
                            }
                            Pending::SpeedLimit => {
                                if let Some(limit) = result.get("bytes_per_sec").and_then(Value::as_u64) {
                                    speed_limit = Some(limit);
                                }
                                emit(UiEvent::Tasks { tasks: tasks.clone(), speed_limit_bps: speed_limit });
                                last_emit = Instant::now();
                            }
                            Pending::Ignore => {
                                // Give the daemon a tick to emit the new state.
                                dirty = true;
                            }
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        let _ = ws.send(Message::Pong(payload)).await;
                    }
                    Some(Ok(Message::Close(_))) | None => return Err(true),
                    Some(Ok(_)) => {}
                    Some(Err(_)) => return Err(true),
                }
            }
            command = rx.recv() => {
                let Some(command) = command else { return Ok(()) };
                match command {
                    Command::Reconnect => return Ok(()),
                    Command::AddTask { url, final_url, filename, dest_dir, engine, paused } => {
                        let mut params = json!({ "url": url });
                        if let Some(final_url) = final_url.filter(|v| !v.trim().is_empty()) {
                            params["finalUrl"] = Value::String(final_url);
                        }
                        if let Some(filename) = filename.filter(|v| !v.trim().is_empty()) {
                            params["filename"] = Value::String(filename);
                        }
                        if let Some(dest_dir) = dest_dir.filter(|v| !v.trim().is_empty()) {
                            params["destDir"] = Value::String(dest_dir);
                        }
                        if let Some(engine) = engine.filter(|v| !v.trim().is_empty()) {
                            params["engine"] = Value::String(engine);
                        }
                        if paused {
                            params["paused"] = Value::Bool(true);
                        }
                        send_request(ws, &mut next_id, &mut pending, "task.add", params, Pending::AddTask).await;
                    }
                    Command::Pause(id) => {
                        send_request(ws, &mut next_id, &mut pending, "task.pause", json!({"task_id": id}), Pending::Ignore).await;
                    }
                    Command::Resume(id) => {
                        send_request(ws, &mut next_id, &mut pending, "task.resume", json!({"task_id": id}), Pending::Ignore).await;
                    }
                    Command::Cancel(id) => {
                        send_request(ws, &mut next_id, &mut pending, "task.cancel", json!({"task_id": id}), Pending::Ignore).await;
                    }
                    Command::Retry(id) => {
                        send_request(ws, &mut next_id, &mut pending, "task.retry", json!({"task_id": id}), Pending::Ignore).await;
                    }
                    Command::Remove { id, delete_file } => {
                        send_request(ws, &mut next_id, &mut pending, "task.remove", json!({"task_id": id, "delete_file": delete_file}), Pending::Ignore).await;
                    }
                    Command::ClearCompleted => {
                        send_request(ws, &mut next_id, &mut pending, "task.clear_completed", json!({}), Pending::Ignore).await;
                    }
                    Command::RefreshSource { id, url, cookies, headers } => {
                        let mut params = json!({"task_id": id, "url": url});
                        if let Some(cookies) = cookies.filter(|v| !v.trim().is_empty()) {
                            params["cookies"] = Value::String(cookies);
                        }
                        if let Some(headers) = headers.filter(|v| !v.trim().is_empty()) {
                            params["headers"] = Value::String(headers);
                        }
                        send_request(ws, &mut next_id, &mut pending, "task.refresh_source", params, Pending::Ignore).await;
                    }
                    Command::SetSpeedLimit(bytes_per_sec) => {
                        send_request(ws, &mut next_id, &mut pending, "speed_limit.set", json!({"bytes_per_sec": bytes_per_sec}), Pending::SpeedLimit).await;
                    }
                    Command::ProbeConfirm { confirm_id, url, filename, final_url } => {
                        let mut params = json!({"url": url});
                        if let Some(filename) = filename.filter(|v| !v.trim().is_empty()) {
                            params["filename"] = Value::String(filename);
                        }
                        if let Some(final_url) = final_url.filter(|v| !v.trim().is_empty()) {
                            params["finalUrl"] = Value::String(final_url);
                        }
                        send_request(ws, &mut next_id, &mut pending, "task.probe_confirm", params, Pending::Probe { confirm_id, url }).await;
                    }
                    Command::ResolveConfirm { confirm_id, action, filename, dest_dir } => {
                        let mut params = json!({"confirm_id": confirm_id, "action": action});
                        if let Some(filename) = filename.filter(|v| !v.trim().is_empty()) {
                            params["filename"] = Value::String(filename);
                        }
                        if let Some(dest_dir) = dest_dir.filter(|v| !v.trim().is_empty()) {
                            params["destDir"] = Value::String(dest_dir);
                        }
                        send_request(ws, &mut next_id, &mut pending, "confirm.resolve", params, Pending::Ignore).await;
                    }
                    Command::ListConfirms => {
                        send_request(ws, &mut next_id, &mut pending, "confirm.list", json!({}), Pending::ConfirmList).await;
                    }
                    Command::QueueConfigure { max_concurrent, done_action } => {
                        send_request(
                            ws,
                            &mut next_id,
                            &mut pending,
                            "queue.configure",
                            json!({ "max_concurrent": max_concurrent, "done_action": done_action }),
                            Pending::Ignore,
                        )
                        .await;
                    }
                    Command::Sidecars => {
                        let manager = nexusdm_core::sidecars::SidecarManager::from_env();
                        let user_dir = manager.user_dir().to_string_lossy().to_string();
                        let bundled_dir = manager.bundled_dir().to_string_lossy().to_string();
                        emit(UiEvent::Sidecars {
                            items: Vec::new(),
                            user_dir: user_dir.clone(),
                            bundled_dir: bundled_dir.clone(),
                            error: None,
                        });
                        let _ = last_launch;
                        let _ = data_dir;
                        send_request(ws, &mut next_id, &mut pending, "sidecars.status", json!({}), Pending::Sidecars).await;
                    }
                }
            }
            _ = ticker.tick() => {
                if last_list.elapsed() >= LIST_POLL {
                    last_list = Instant::now();
                    send_request(ws, &mut next_id, &mut pending, "task.list", json!({}), Pending::Tasks).await;
                }
                if dirty && last_emit.elapsed() >= EVENT_THROTTLE {
                    dirty = false;
                    last_emit = Instant::now();
                    emit(UiEvent::Tasks { tasks: tasks.clone(), speed_limit_bps: speed_limit });
                }
            }
        }
    }
}

fn probe_result(result: &Value, confirm_id: &str, url: &str) -> ProbeResult {
    ProbeResult {
        confirm_id: confirm_id.to_string(),
        url: url.to_string(),
        ok: true,
        filename: result
            .get("filename")
            .and_then(Value::as_str)
            .unwrap_or("download")
            .to_string(),
        final_url: result
            .get("final_url")
            .and_then(Value::as_str)
            .map(str::to_string),
        total_bytes: result
            .get("total_bytes")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        resumable: result
            .get("resumable")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        engine: result
            .get("engine")
            .and_then(Value::as_str)
            .unwrap_or("native_http")
            .to_string(),
        engine_label: result
            .get("engine_label")
            .and_then(Value::as_str)
            .unwrap_or("Motor Nativo")
            .to_string(),
        chain_label: result
            .get("chain_label")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        category: result
            .get("category")
            .and_then(Value::as_str)
            .unwrap_or("otros")
            .to_string(),
        suggested_dir: result
            .get("suggested_dir")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        content_type: result
            .get("content_type")
            .and_then(Value::as_str)
            .map(str::to_string),
        needs_extractor: result
            .get("needs_extractor")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        error: None,
        expired: false,
    }
}

fn sidecars_event(result: &Value, error: Option<String>) -> UiEvent {
    let mut items = vec![SidecarItem {
        name: "librqbit (nativo)".to_string(),
        version: "9.1.0".to_string(),
        origin: "Incluido".to_string(),
        state: "Integrado".to_string(),
        ok: true,
    }];
    if let Some(list) = result.get("sidecars").and_then(Value::as_array) {
        for item in list {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("?")
                .to_string();
            let available = item
                .get("available")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let found = item
                .get("found")
                .and_then(Value::as_bool)
                .unwrap_or(available);
            let version = item
                .get("version")
                .and_then(Value::as_str)
                .map(str::to_string);
            let origin = match item.get("origin").and_then(Value::as_str) {
                Some("user") => "Usuario",
                Some("bundled") => "Incluido",
                Some("system") => "Sistema",
                _ => "-",
            };
            let (state, ok) = match (&version, available, found) {
                (Some(_), true, _) => ("Disponible", true),
                (None, _, true) => ("Error de versión", false),
                _ => ("No encontrado", false),
            };
            items.push(SidecarItem {
                name,
                version: version.unwrap_or_else(|| "-".to_string()),
                origin: origin.to_string(),
                state: state.to_string(),
                ok,
            });
        }
    }
    UiEvent::Sidecars {
        items,
        user_dir: result
            .get("user_dir")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        bundled_dir: result
            .get("bundled_dir")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        error,
    }
}
