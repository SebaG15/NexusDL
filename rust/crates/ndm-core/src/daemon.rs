//! Nexus Download Manager daemon: JSON-RPC 2.0 task manager, engine dispatcher with runtime
//! fallback and native messaging backend.
//!
//! - Listens on `127.0.0.1:6810`; if that port is taken by an old or external
//!   process (`AddrInUse`) it falls back to a free ephemeral port instead of
//!   staying disconnected.
//! - Writes `runtime_state.json` atomically (`0600` on POSIX) and removes it
//!   on shutdown only when it still belongs to this process.
//! - Emits `task.event` notifications at ~12 Hz.

use crate::adapters::aria2::Aria2Daemon;
use crate::adapters::gallery_dl::GalleryDl;
use crate::adapters::n_m3u8dl::Nm3u8dl;
use crate::adapters::rclone::RcloneDaemon;
use crate::adapters::yt_dlp::YtDlp;
use crate::auto_tune;
use crate::events::{DownloadEvent, DownloadStatus, SegmentProgress};
use crate::http_engine::{DownloadOptions, EngineControl, EngineError, HttpEngine};
use crate::http_transport::{self, ProbeInfo, Source, TransportError};
use crate::models::{RuntimeState, Task};
use crate::router::{
    self, DispatchError, DispatchErrorKind, EngineKind, RouteDecision, RouteKind, SmartRouter,
};
use crate::rpc_server::RpcError;
use crate::runtime_state;
use crate::sanitize::{filename_from_url, sanitize_filename};
use crate::scheduler::TokenBucket;
use crate::sidecars::SidecarManager;
use crate::storage;
use crate::torrent_engine::{TorrentEngine, IDLE_SHUTDOWN};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch, Mutex};

pub const DEFAULT_RPC_PORT: u16 = 6810;
pub const BROADCAST_INTERVAL: Duration = Duration::from_millis(80);
const SPEED_LIMIT_KEY: &str = "speed_limit_bps";
const MAX_CONCURRENT_KEY: &str = "max_concurrent_downloads";
const QUEUE_DONE_ACTION_KEY: &str = "queue_done_action";

/// Human-friendly Spanish type label (keeps internal engine names invisible).
pub fn kind_label(kind: RouteKind) -> &'static str {
    match kind {
        RouteKind::DirectHttp => "Archivo",
        RouteKind::WebVideo => "Video",
        RouteKind::StreamManifest => "Stream",
        RouteKind::Torrent => "Torrent",
        RouteKind::CloudRemote => "Nube",
        RouteKind::Gallery => "Galería",
        RouteKind::FtpMetalink => "Archivo",
    }
}

#[derive(Debug)]
pub enum DaemonError {
    Io(String),
    Storage(String),
    Bind(String),
    State(String),
}

impl std::fmt::Display for DaemonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DaemonError::Io(msg) => write!(f, "error de archivo del daemon: {msg}"),
            DaemonError::Storage(msg) => write!(f, "error de SQLite del daemon: {msg}"),
            DaemonError::Bind(msg) => write!(f, "no se pudo abrir el puerto del daemon: {msg}"),
            DaemonError::State(msg) => write!(f, "no se pudo escribir runtime_state: {msg}"),
        }
    }
}

impl std::error::Error for DaemonError {}

#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub data_dir: PathBuf,
    pub download_dir: PathBuf,
    pub port: u16,
    pub version: String,
}

impl DaemonConfig {
    pub fn new(data_dir: impl Into<PathBuf>, download_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            download_dir: download_dir.into(),
            port: DEFAULT_RPC_PORT,
            version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }

    pub fn with_port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskCommand {
    Run,
    Pause,
    Cancel,
}

struct TaskRuntime {
    cmd_tx: watch::Sender<TaskCommand>,
    http_control: Option<EngineControl>,
    torrent_key: Option<String>,
    aria2_gid: Option<String>,
}

struct TaskState {
    id: String,
    url: String,
    final_url: Option<String>,
    filename: String,
    explicit_filename: bool,
    dest_dir: String,
    category: String,
    status: String,
    kind: RouteKind,
    primary_engine: EngineKind,
    fallbacks: Vec<EngineKind>,
    extractors: Vec<EngineKind>,
    reason: String,
    engine: EngineKind,
    chain_label: String,
    total_bytes: u64,
    downloaded_bytes: u64,
    speed_bps: u64,
    eta_secs: Option<u64>,
    active_connections: usize,
    segments: Vec<SegmentProgress>,
    error: Option<String>,
    request_headers: Vec<(String, String)>,
    expected_hash: Option<String>,
    limit_bps: u64,
    mirrors: Vec<String>,
    seq: u64,
    runtime: Option<TaskRuntime>,
}

impl TaskState {
    fn decision(&self) -> RouteDecision {
        RouteDecision {
            kind: self.kind,
            engine: self.primary_engine,
            fallbacks: self.fallbacks.clone(),
            extractors: self.extractors.clone(),
            reason: self.reason.clone(),
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "task_id": self.id,
            "url": http_transport::redact_url(&self.url),
            "final_url": self.final_url.as_deref().map(http_transport::redact_url),
            "filename": self.filename,
            "dest_dir": self.dest_dir,
            "category": self.category,
            "kind_label": kind_label(self.kind),
            "status": self.status,
            "engine": self.engine.as_str(),
            "engine_label": self.engine.label(),
            "primary_engine": self.primary_engine.as_str(),
            "chain_label": self.chain_label,
            "total_bytes": self.total_bytes,
            "downloaded_bytes": self.downloaded_bytes,
            "speed_bps": self.speed_bps,
            "eta_secs": self.eta_secs,
            "active_connections": self.active_connections,
            "segments": self.segments,
            "error": self.error,
            "router": self.decision().to_json(),
        })
    }

    fn event_json(&self) -> Value {
        json!({
            "task_id": self.id,
            "id": self.id,
            "status": self.status,
            "filename": self.filename,
            "kind_label": kind_label(self.kind),
            "downloaded_bytes": self.downloaded_bytes,
            "total_bytes": self.total_bytes,
            "speed_bps": self.speed_bps,
            "eta_secs": self.eta_secs,
            "active_connections": self.active_connections,
            "segments": self.segments,
            "error": self.error,
            "engine": self.engine.as_str(),
            "engine_label": self.engine.label(),
            "chain_label": self.chain_label,
        })
    }
}

struct TaskContext {
    url: String,
    final_url: Option<String>,
    filename: String,
    explicit_filename: bool,
    dest_dir: PathBuf,
}

impl TaskContext {
    fn source_url(&self) -> String {
        self.final_url.clone().unwrap_or_else(|| self.url.clone())
    }
}

/// Browser download waiting for the user to confirm it in the GUI.
#[derive(Debug, Clone)]
struct PendingConfirm {
    id: String,
    url: String,
    final_url: Option<String>,
    filename: String,
    dest_dir: String,
    created_ms: u64,
}

impl PendingConfirm {
    fn to_json(&self) -> Value {
        let kind = SmartRouter::auto().classify(&self.url, None).kind;
        let (category, _) = category_for(&self.filename, kind);
        json!({
            "confirm_id": self.id,
            "id": self.id,
            "url": http_transport::redact_url(&self.url),
            "final_url": self.final_url.as_deref().map(http_transport::redact_url),
            "filename": self.filename,
            "dest_dir": self.dest_dir,
            "category": category,
            "created_ms": self.created_ms,
        })
    }
}

pub struct Daemon {
    config: DaemonConfig,
    db_path: PathBuf,
    tasks: Mutex<HashMap<String, TaskState>>,
    pending_confirms: Mutex<Vec<PendingConfirm>>,
    seq: AtomicU64,
    events_tx: broadcast::Sender<Value>,
    global_limiter: Arc<TokenBucket>,
    max_concurrent: std::sync::atomic::AtomicUsize,
    queue_done_action: Mutex<String>,
    sidecars: SidecarManager,
    aria2: Mutex<Option<Aria2Daemon>>,
    rclone: Mutex<Option<RcloneDaemon>>,
    torrent: Mutex<TorrentEngine>,
    started: Instant,
}

/// Running daemon: bound port, token and shutdown handle.
pub struct RunningDaemon {
    pub host: String,
    pub port: u16,
    pub token: String,
    pub state_path: PathBuf,
    daemon: Arc<Daemon>,
    shutdown_tx: watch::Sender<bool>,
    joins: Vec<tokio::task::JoinHandle<()>>,
    state_pid: u32,
}

impl RunningDaemon {
    pub fn endpoint(&self) -> crate::rpc_client::RpcEndpoint {
        crate::rpc_client::RpcEndpoint {
            host: self.host.clone(),
            port: self.port,
            token: self.token.clone(),
        }
    }

    pub fn daemon(&self) -> &Arc<Daemon> {
        &self.daemon
    }

    /// Stops the RPC server, cancels active tasks, closes sidecar sessions and
    /// removes `runtime_state.json` only if it belongs to this process.
    pub async fn shutdown(mut self) {
        let _ = self.shutdown_tx.send(true);
        for join in self.joins.drain(..) {
            let _ = join.await;
        }
        self.daemon.cancel_all().await;
        self.daemon.shutdown_children().await;
        let _ = runtime_state::remove_if_owned(&self.state_path, self.state_pid);
    }
}

fn random_token() -> String {
    let mut buf = [0u8; 32];
    if getrandom::fill(&mut buf).is_err() {
        let seed = format!(
            "{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
            std::ptr::addr_of!(buf) as usize
        );
        let hash = blake3::hash(seed.as_bytes());
        return hash.to_hex().to_string();
    }
    let mut out = String::with_capacity(64);
    for byte in buf {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn clean_tokio_env(cmd: &mut tokio::process::Command) -> &mut tokio::process::Command {
    const VARS: [&str; 8] = [
        "LD_LIBRARY_PATH",
        "DYLD_LIBRARY_PATH",
        "DYLD_FALLBACK_LIBRARY_PATH",
        "DYLD_INSERT_LIBRARIES",
        "PYTHONHOME",
        "PYTHONPATH",
        "PYTHONSTARTUP",
        "VIRTUAL_ENV",
    ];
    for name in VARS {
        let orig_key = format!("{name}_ORIG");
        match std::env::var_os(&orig_key) {
            Some(orig) if !orig.is_empty() => {
                cmd.env(name, orig);
            }
            _ => {
                cmd.env_remove(name);
            }
        }
        cmd.env_remove(&orig_key);
    }
    cmd
}

pub fn category_for(filename: &str, kind: RouteKind) -> (&'static str, &'static str) {
    if kind == RouteKind::Torrent {
        return ("torrent", "Torrents");
    }
    let lower = filename.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    let (category, folder) = match ext {
        "mp4" | "mkv" | "avi" | "mov" | "webm" | "m4v" | "flv" | "ts" | "wmv" | "mpg" | "mpeg"
        | "3gp" => ("video", "Videos"),
        "mp3" | "flac" | "wav" | "m4a" | "aac" | "ogg" | "opus" | "wma" => ("audio", "Musica"),
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "rtf" | "odt"
        | "epub" | "csv" => ("documento", "Documentos"),
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "zst" | "iso" | "cab" => {
            ("comprimido", "Comprimidos")
        }
        "exe" | "msi" | "dmg" | "pkg" | "deb" | "rpm" | "apk" | "appimage" | "bat" | "sh" => {
            ("programa", "Programas")
        }
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "svg" | "tiff" | "heic" => {
            ("imagen", "Imagenes")
        }
        _ => match kind {
            RouteKind::StreamManifest | RouteKind::WebVideo => ("video", "Videos"),
            RouteKind::Gallery => ("imagen", "Imagenes"),
            _ => ("otros", "Otros"),
        },
    };
    (category, folder)
}

fn magnet_name(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url).ok()?;
    parsed
        .query_pairs()
        .find(|(key, _)| key == "dn")
        .map(|(_, value)| sanitize_filename(&value))
        .filter(|name| !name.is_empty())
}

fn guess_filename(url: &str, final_url: Option<&str>, kind: RouteKind) -> String {
    if kind == RouteKind::Torrent {
        if url.trim().to_ascii_lowercase().starts_with("magnet:") {
            return magnet_name(url).unwrap_or_else(|| "torrent".to_string());
        }
        return filename_from_url(final_url.unwrap_or(url))
            .map(|name| {
                if name.to_ascii_lowercase().ends_with(".torrent") {
                    name.trim_end_matches(".torrent").to_string() + ".torrent"
                } else {
                    format!("{name}.torrent")
                }
            })
            .unwrap_or_else(|| "torrent.torrent".to_string());
    }
    if kind == RouteKind::CloudRemote && !url.contains("://") {
        let path = url.split_once(':').map(|(_, p)| p).unwrap_or(url);
        if let Some(last) = path.rsplit('/').find(|part| !part.is_empty()) {
            return sanitize_filename(last);
        }
        return "download".to_string();
    }
    filename_from_url(final_url.unwrap_or(url)).unwrap_or_else(|| "download".to_string())
}

impl Daemon {
    pub fn new(config: DaemonConfig) -> Result<Arc<Self>, DaemonError> {
        std::fs::create_dir_all(&config.data_dir)
            .map_err(|e| DaemonError::Io(format!("{}: {e}", config.data_dir.display())))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ =
                std::fs::set_permissions(&config.data_dir, std::fs::Permissions::from_mode(0o700));
        }
        // Apply the persisted proxy preference to the native transport and the
        // external multimedia components launched by this daemon.
        let app_settings = crate::settings::load(&config.data_dir);
        crate::proxy::set_config(crate::proxy::from_settings(&app_settings));
        let db_path = config.data_dir.join(crate::paths::DB_FILENAME);
        let conn = storage::open_db(&db_path).map_err(|e| DaemonError::Storage(e.to_string()))?;
        let limit = storage::get_setting(&conn, SPEED_LIMIT_KEY)
            .ok()
            .flatten()
            .and_then(|raw| raw.parse::<u64>().ok())
            .unwrap_or(0);
        let max_concurrent = storage::get_setting(&conn, MAX_CONCURRENT_KEY)
            .ok()
            .flatten()
            .and_then(|raw| raw.parse::<usize>().ok())
            .map(|n| n.clamp(1, 16))
            .unwrap_or(crate::settings::DEFAULT_MAX_CONCURRENT);
        let queue_done_action = storage::get_setting(&conn, QUEUE_DONE_ACTION_KEY)
            .ok()
            .flatten()
            .unwrap_or_else(|| "none".to_string());
        drop(conn);
        let sidecars = SidecarManager::new(
            &config.data_dir,
            std::env::current_exe()
                .ok()
                .as_deref()
                .and_then(|p| p.parent()),
        );
        let torrent = TorrentEngine::new(config.download_dir.clone());
        let (events_tx, _) = broadcast::channel(256);
        let daemon = Arc::new(Self {
            config,
            db_path,
            tasks: Mutex::new(HashMap::new()),
            pending_confirms: Mutex::new(Vec::new()),
            seq: AtomicU64::new(1),
            events_tx,
            global_limiter: Arc::new(TokenBucket::new(limit)),
            max_concurrent: std::sync::atomic::AtomicUsize::new(max_concurrent),
            queue_done_action: Mutex::new(queue_done_action),
            sidecars,
            aria2: Mutex::new(None),
            rclone: Mutex::new(None),
            torrent: Mutex::new(torrent),
            started: Instant::now(),
        });
        daemon.load_tasks_from_db();
        Ok(daemon)
    }

    /// Starts the RPC server: `127.0.0.1:6810` with automatic fallback to a
    /// free ephemeral port when the port is already in use.
    pub async fn start(config: DaemonConfig) -> Result<RunningDaemon, DaemonError> {
        let daemon = Self::new(config.clone())?;
        let listener = match TcpListener::bind(("127.0.0.1", config.port)).await {
            Ok(listener) => listener,
            Err(err) if config.port != 0 && err.kind() == std::io::ErrorKind::AddrInUse => {
                TcpListener::bind(("127.0.0.1", 0))
                    .await
                    .map_err(|e| DaemonError::Bind(e.to_string()))?
            }
            Err(err) => return Err(DaemonError::Bind(err.to_string())),
        };
        let port = listener
            .local_addr()
            .map_err(|e| DaemonError::Bind(e.to_string()))?
            .port();
        let token = random_token();
        let pid = std::process::id();
        let state_path = runtime_state::state_path_in(&config.data_dir);
        let state = RuntimeState {
            host: "127.0.0.1".to_string(),
            port,
            token: token.clone(),
            pid,
            version: config.version.clone(),
        };
        runtime_state::write_atomic_in(&state_path, &state, pid)
            .map_err(|e| DaemonError::State(e.to_string()))?;

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let server = tokio::spawn(crate::rpc_server::serve(
            listener,
            Arc::new(token.clone()),
            Arc::clone(&daemon),
            shutdown_rx.clone(),
        ));
        let events = tokio::spawn(Arc::clone(&daemon).events_loop(shutdown_rx.clone()));
        let idle = tokio::spawn(Arc::clone(&daemon).idle_loop(shutdown_rx));
        Arc::clone(&daemon).start_queued_tasks().await;
        Ok(RunningDaemon {
            host: "127.0.0.1".to_string(),
            port,
            token,
            state_path,
            daemon,
            shutdown_tx,
            joins: vec![server, events, idle],
            state_pid: pid,
        })
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<Value> {
        self.events_tx.subscribe()
    }
    /// Resume tasks that were queued (including those enqueued by the bridge
    /// while the daemon was down) so they actually start running.
    pub async fn start_queued_tasks(self: Arc<Self>) {
        let ids: Vec<String> = {
            let tasks = self.tasks.lock().await;
            tasks
                .values()
                .filter(|t| t.status == "queued" && t.runtime.is_none())
                .map(|t| t.id.clone())
                .collect()
        };
        for id in ids {
            let runtime = self.create_runtime();
            {
                let mut tasks = self.tasks.lock().await;
                if let Some(t) = tasks.get_mut(&id) {
                    if t.runtime.is_none() {
                        t.runtime = Some(runtime);
                    }
                }
            }
            self.persist_task(&id).await;
            self.spawn_task(id, None);
        }
    }

    pub fn port_config(&self) -> u16 {
        self.config.port
    }

    pub fn data_dir(&self) -> &Path {
        &self.config.data_dir
    }

    fn load_tasks_from_db(&self) {
        let Ok(conn) = storage::open_db(&self.db_path) else {
            return;
        };
        let Ok(tasks) = storage::list_tasks(&conn) else {
            return;
        };
        let mut map = self
            .tasks
            .try_lock()
            .expect("tasks lock free during construction");
        let mut seq = 1u64;
        for task in tasks {
            let kind = SmartRouter::auto().classify(&task.url, None).kind;
            let (category, _) = category_for(&task.filename, kind);
            let decision = SmartRouter::auto().classify(&task.url, None);
            // Tasks that were running when the daemon died have no live
            // runtime: leave them paused so the UI stays coherent and the
            // user can resume them explicitly.
            let status = match task.status.as_str() {
                "downloading" | "verifying" | "probing" => "paused".to_string(),
                other => other.to_string(),
            };
            map.insert(
                task.id.clone(),
                TaskState {
                    id: task.id,
                    url: task.url,
                    final_url: None,
                    filename: task.filename,
                    explicit_filename: false,
                    dest_dir: task.dest_dir,
                    category: category.to_string(),
                    status,
                    kind,
                    primary_engine: decision.engine,
                    fallbacks: decision.fallbacks.clone(),
                    extractors: decision.extractors.clone(),
                    reason: decision.reason.clone(),
                    engine: decision.engine,
                    chain_label: decision.chain_label(),
                    total_bytes: task.total_bytes,
                    downloaded_bytes: task.downloaded_bytes,
                    speed_bps: 0,
                    eta_secs: None,
                    active_connections: 0,
                    segments: Vec::new(),
                    error: None,
                    request_headers: Vec::new(),
                    expected_hash: None,
                    limit_bps: 0,
                    mirrors: Vec::new(),
                    seq,
                    runtime: None,
                },
            );
            seq += 1;
        }
        self.seq.store(seq, Ordering::Relaxed);
    }

    async fn events_loop(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) {
        let mut ticker = tokio::time::interval(BROADCAST_INTERVAL);
        let mut last: HashMap<String, (String, Instant)> = HashMap::new();
        let mut saw_active_work = false;
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    let now = Instant::now();
                    let (notifications, queue_just_drained, done_action) = {
                        let tasks = self.tasks.lock().await;
                        let mut out = Vec::new();
                        let mut active_or_queued = 0usize;
                        for task in tasks.values() {
                            let is_active = matches!(
                                task.status.as_str(),
                                "downloading" | "probing" | "verifying"
                            );
                            if is_active || task.status == "queued" {
                                active_or_queued += 1;
                            }
                            if task.status == "queued" {
                                continue;
                            }
                            let changed = last
                                .get(&task.id)
                                .map(|(status, _)| status != &task.status)
                                .unwrap_or(true);
                            if changed || is_active {
                                out.push(json!({
                                    "jsonrpc": "2.0",
                                    "method": "task.event",
                                    "params": task.event_json(),
                                }));
                            }
                            last.insert(task.id.clone(), (task.status.clone(), now));
                        }
                        last.retain(|id, _| tasks.contains_key(id));
                        let drained = if active_or_queued > 0 {
                            saw_active_work = true;
                            false
                        } else {
                            std::mem::take(&mut saw_active_work)
                        };
                        let action = if drained {
                            self.queue_done_action.lock().await.clone()
                        } else {
                            String::new()
                        };
                        (out, drained, action)
                    };
                    for notification in notifications {
                        let _ = self.events_tx.send(notification);
                    }
                    if queue_just_drained {
                        let _ = self.events_tx.send(json!({
                            "jsonrpc": "2.0",
                            "method": "queue.completed",
                            "params": {
                                "action": done_action,
                            },
                        }));
                    }
                }
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
            }
        }
    }

    async fn idle_loop(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) {
        let mut ticker = tokio::time::interval(Duration::from_secs(5));
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    let mut torrent = self.torrent.lock().await;
                    torrent.shutdown_if_idle(IDLE_SHUTDOWN).await;
                }
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
            }
        }
    }

    async fn cancel_all(&self) {
        let tasks = self.tasks.lock().await;
        for task in tasks.values() {
            if let Some(runtime) = &task.runtime {
                let _ = runtime.cmd_tx.send(TaskCommand::Cancel);
                if let Some(control) = &runtime.http_control {
                    control.pause();
                }
            }
        }
    }

    async fn shutdown_children(&self) {
        self.torrent.lock().await.shutdown().await;
        if let Some(mut aria2) = self.aria2.lock().await.take() {
            aria2.shutdown().await;
        }
        if let Some(rclone) = self.rclone.lock().await.as_mut() {
            rclone.shutdown();
        }
    }

    async fn update_task<F: FnOnce(&mut TaskState)>(&self, id: &str, f: F) -> bool {
        let mut tasks = self.tasks.lock().await;
        match tasks.get_mut(id) {
            Some(task) => {
                f(task);
                true
            }
            None => false,
        }
    }

    async fn command_receiver(&self, id: &str) -> Option<watch::Receiver<TaskCommand>> {
        let tasks = self.tasks.lock().await;
        tasks
            .get(id)
            .and_then(|task| task.runtime.as_ref())
            .map(|runtime| runtime.cmd_tx.subscribe())
    }

    async fn task_context(&self, id: &str) -> Option<TaskContext> {
        let tasks = self.tasks.lock().await;
        tasks.get(id).map(|task| TaskContext {
            url: task.url.clone(),
            final_url: task.final_url.clone(),
            filename: task.filename.clone(),
            explicit_filename: task.explicit_filename,
            dest_dir: PathBuf::from(&task.dest_dir),
        })
    }

    async fn set_http_control(&self, id: &str, control: EngineControl) {
        let mut tasks = self.tasks.lock().await;
        if let Some(task) = tasks.get_mut(id) {
            if let Some(runtime) = task.runtime.as_mut() {
                runtime.http_control = Some(control);
            }
        }
    }

    async fn set_torrent_key(&self, id: &str, key: &str) {
        let mut tasks = self.tasks.lock().await;
        if let Some(task) = tasks.get_mut(id) {
            if let Some(runtime) = task.runtime.as_mut() {
                runtime.torrent_key = Some(key.to_string());
            }
        }
    }

    async fn runtime_torrent_key(&self, id: &str) -> Option<String> {
        let tasks = self.tasks.lock().await;
        tasks
            .get(id)
            .and_then(|task| task.runtime.as_ref())
            .and_then(|runtime| runtime.torrent_key.clone())
    }

    async fn set_aria2_gid(&self, id: &str, gid: &str) {
        let mut tasks = self.tasks.lock().await;
        if let Some(task) = tasks.get_mut(id) {
            if let Some(runtime) = task.runtime.as_mut() {
                runtime.aria2_gid = Some(gid.to_string());
            }
        }
    }

    async fn runtime_aria2_gid(&self, id: &str) -> Option<String> {
        let tasks = self.tasks.lock().await;
        tasks
            .get(id)
            .and_then(|task| task.runtime.as_ref())
            .and_then(|runtime| runtime.aria2_gid.clone())
    }

    async fn persist_task(&self, id: &str) {
        let task = {
            let tasks = self.tasks.lock().await;
            tasks.get(id).map(|task| Task {
                id: task.id.clone(),
                url: task.url.clone(),
                filename: task.filename.clone(),
                dest_dir: task.dest_dir.clone(),
                status: task.status.clone(),
                total_bytes: task.total_bytes,
                downloaded_bytes: task.downloaded_bytes,
            })
        };
        let Some(task) = task else {
            return;
        };
        let db = self.db_path.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(conn) = storage::open_db(&db) {
                let _ = storage::upsert_task(&conn, &task);
            }
        })
        .await;
    }

    async fn apply_download_event(&self, task_id: &str, event: DownloadEvent) {
        let status = match event.status {
            DownloadStatus::Queued => "queued",
            DownloadStatus::Probing => "probing",
            DownloadStatus::Downloading => "downloading",
            DownloadStatus::Paused => "paused",
            DownloadStatus::ExpiredLink => "expired_link",
            DownloadStatus::Verifying => "verifying",
            DownloadStatus::Completed => "completed",
            DownloadStatus::Failed => "failed",
        };
        self.update_task(task_id, |task| {
            task.status = status.to_string();
            if !event.filename.is_empty() {
                task.filename = event.filename.clone();
            }
            task.downloaded_bytes = event.downloaded_bytes;
            task.total_bytes = event.total_bytes;
            task.speed_bps = event.speed_bps;
            task.eta_secs = event.eta_secs;
            task.active_connections = event.active_connections;
            task.segments = event.segments;
            if event.error.is_some() {
                task.error = event.error.clone();
            }
        })
        .await;
    }

    async fn run_task(self: Arc<Self>, task_id: String, refresh_url: Option<String>) {
        let mut cmd_rx = match self.command_receiver(&task_id).await {
            Some(rx) => rx,
            None => return,
        };

        // Concurrency gate: respect max_concurrent. Tasks in excess stay
        // queued until a slot frees. Pause/Cancel while queued are honored.
        if refresh_url.is_none() {
            loop {
                let current_command = *cmd_rx.borrow();
                match current_command {
                    TaskCommand::Cancel => {
                        self.update_task(&task_id, |t| t.status = "cancelled".to_string())
                            .await;
                        self.persist_task(&task_id).await;
                        self.update_task(&task_id, |t| t.runtime = None).await;
                        return;
                    }
                    TaskCommand::Pause => {
                        self.update_task(&task_id, |t| t.status = "paused".to_string())
                            .await;
                        self.persist_task(&task_id).await;
                        self.update_task(&task_id, |t| t.runtime = None).await;
                        return;
                    }
                    TaskCommand::Run => {}
                }
                let max = self.max_concurrent.load(Ordering::Relaxed).max(1);
                let active = {
                    let tasks = self.tasks.lock().await;
                    tasks
                        .values()
                        .filter(|t| {
                            t.id != task_id
                                && matches!(
                                    t.status.as_str(),
                                    "downloading" | "probing" | "verifying"
                                )
                        })
                        .count()
                };
                if active < max {
                    break;
                }
                self.update_task(&task_id, |t| {
                    if t.status != "paused" && t.status != "cancelled" {
                        t.status = "queued".to_string();
                    }
                })
                .await;
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(300)) => {}
                    changed = cmd_rx.changed() => {
                        if changed.is_err() {
                            return;
                        }
                    }
                }
            }
        }

        let decision = {
            let tasks = self.tasks.lock().await;
            let Some(task) = tasks.get(&task_id) else {
                return;
            };
            task.decision()
        };

        if let Some(new_url) = refresh_url {
            let result = self.run_http(&task_id, Some(new_url)).await;
            self.finish_task(&task_id, vec![EngineKind::NativeHttp], result)
                .await;
            return;
        }

        let me = Arc::clone(&self);
        let id = task_id.clone();
        let outcome = router::execute_with_fallback(&decision, move |engine| {
            let me = Arc::clone(&me);
            let id = id.clone();
            async move { me.run_engine(engine, &id).await }
        })
        .await;
        let _ = &mut cmd_rx;
        self.finish_task(&task_id, outcome.chain, outcome.result)
            .await;
    }

    async fn finish_task(
        &self,
        task_id: &str,
        chain: Vec<EngineKind>,
        result: Result<(), DispatchError>,
    ) {
        let label = router::chain_label(&chain);
        let last_engine = chain.last().copied();
        let (status, error) = match &result {
            Ok(()) => ("completed", None),
            Err(err) => match err.kind {
                DispatchErrorKind::Paused => ("paused", None),
                DispatchErrorKind::Cancelled => ("cancelled", None),
                DispatchErrorKind::ExpiredLink => ("expired_link", Some(err.message.clone())),
                DispatchErrorKind::Drm | DispatchErrorKind::HtmlPage | DispatchErrorKind::Other => {
                    ("failed", Some(err.message.clone()))
                }
            },
        };
        let completed = status == "completed";
        let cancelled = status == "cancelled";
        {
            let mut tasks = self.tasks.lock().await;
            if let Some(task) = tasks.get_mut(task_id) {
                task.chain_label = label;
                if let Some(engine) = last_engine {
                    task.engine = engine;
                }
                task.status = status.to_string();
                task.error = error;
                task.speed_bps = 0;
                task.active_connections = 0;
                if completed {
                    task.downloaded_bytes = task.total_bytes.max(task.downloaded_bytes);
                    task.segments = Vec::new();
                }
                task.runtime = None;
            }
        }
        let db = self.db_path.clone();
        let id = task_id.to_string();
        if completed {
            let _ = tokio::task::spawn_blocking(move || {
                if let Ok(conn) = storage::open_db(&db) {
                    let _ = storage::delete_checkpoint(&conn, &id);
                }
            })
            .await;
        } else if cancelled {
            let _ = tokio::task::spawn_blocking(move || {
                if let Ok(conn) = storage::open_db(&db) {
                    if let Ok(Some(cp)) = storage::load_checkpoint(&conn, &id) {
                        let _ = std::fs::remove_file(&cp.part_path);
                    }
                    let _ = storage::delete_checkpoint(&conn, &id);
                }
            })
            .await;
        }
        self.persist_task(task_id).await;
    }

    async fn run_engine(
        self: &Arc<Self>,
        engine: EngineKind,
        task_id: &str,
    ) -> Result<(), DispatchError> {
        let Some(cmd_rx) = self.command_receiver(task_id).await else {
            return Err(DispatchError::cancelled());
        };
        let command = *cmd_rx.borrow();
        match command {
            TaskCommand::Cancel => return Err(DispatchError::cancelled()),
            TaskCommand::Pause => return Err(DispatchError::paused()),
            TaskCommand::Run => {}
        }
        let Some(ctx) = self.task_context(task_id).await else {
            return Err(DispatchError::cancelled());
        };
        self.update_task(task_id, |task| {
            task.status = "probing".to_string();
            task.error = None;
            task.active_connections = 0;
        })
        .await;
        match engine {
            EngineKind::NativeHttp => self.run_http(task_id, None).await,
            EngineKind::Librqbit => self.run_torrent(task_id).await,
            EngineKind::Aria2c => self.run_aria2(task_id, &ctx).await,
            EngineKind::Rclone => self.run_rclone(task_id, &ctx).await,
            EngineKind::Nm3u8dlRe => {
                let source = ctx.source_url();
                let override_name = if ctx.explicit_filename {
                    Some(ctx.filename.clone())
                } else {
                    None
                };
                self.run_nm3u8dl(task_id, &ctx, &source, override_name.as_deref())
                    .await
            }
            EngineKind::Ffmpeg => {
                let ffmpeg = self
                    .sidecars
                    .resolve("ffmpeg")
                    .ok_or_else(|| DispatchError::other("ffmpeg no está disponible"))?;
                let source = ctx.source_url();
                let dest = ctx.dest_dir.clone();
                let name = if ctx.explicit_filename {
                    let safe = sanitize_filename(&ctx.filename);
                    if safe.contains('.') {
                        safe
                    } else {
                        format!("{safe}.mp4")
                    }
                } else {
                    format!("{}.mp4", sanitize_filename(&ctx.filename))
                };
                let cmd = crate::adapters::n_m3u8dl::ffmpeg_fallback_command(
                    &ffmpeg.path,
                    &source,
                    &dest,
                    &name,
                );
                self.run_external(task_id, tokio::process::Command::from(cmd), "ffmpeg", &[])
                    .await
            }
            EngineKind::YtDlp => self.run_ytdlp(task_id, &ctx).await,
            EngineKind::GalleryDl => {
                let gallery = self
                    .sidecars
                    .resolve("gallery-dl")
                    .ok_or_else(|| DispatchError::other("gallery-dl no está disponible"))?;
                let adapter = GalleryDl::new(gallery.path);
                let source = ctx.source_url();
                let cmd = adapter.download_command(&source, &ctx.dest_dir, None);
                self.run_external(
                    task_id,
                    tokio::process::Command::from(cmd),
                    "gallery-dl",
                    &[],
                )
                .await
            }
        }
    }

    async fn run_http(
        self: &Arc<Self>,
        task_id: &str,
        refresh_url: Option<String>,
    ) -> Result<(), DispatchError> {
        let Some(ctx) = self.task_context(task_id).await else {
            return Err(DispatchError::cancelled());
        };
        let source_url = refresh_url.clone().unwrap_or_else(|| ctx.source_url());
        let mut options = DownloadOptions::new(task_id, &ctx.dest_dir);
        options.filename = if ctx.explicit_filename {
            Some(ctx.filename.clone())
        } else {
            None
        };
        let (request_headers, expected_hash, limit_bps, mirrors) = self
            .tasks
            .lock()
            .await
            .get(task_id)
            .map(|task| {
                (
                    task.request_headers.clone(),
                    task.expected_hash.clone(),
                    task.limit_bps,
                    task.mirrors.clone(),
                )
            })
            .unwrap_or_default();
        options.request_headers = request_headers;
        options.expected_sha256 = expected_hash;
        options.speed_limit_bps = limit_bps;
        options.mirrors = mirrors.into_iter().map(Source::new).collect();
        options.global_limiter = Some(Arc::clone(&self.global_limiter));
        options.db_path = Some(self.db_path.clone());
        options.resume = true;
        options.checkpoint_interval = Duration::from_millis(500);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DownloadEvent>();
        options.events = Some(tx);
        let mut engine = HttpEngine::new(Source::new(&source_url), options)
            .map_err(|err| DispatchError::other(err.to_string()))?;
        let control = engine.control();
        self.set_http_control(task_id, control).await;
        let forward = {
            let daemon = Arc::clone(self);
            let id = task_id.to_string();
            tokio::spawn(async move {
                while let Some(event) = rx.recv().await {
                    daemon.apply_download_event(&id, event).await;
                }
            })
        };
        let result = if refresh_url.is_some() {
            engine.refresh_source(Source::new(&source_url)).await
        } else {
            engine.run().await
        };
        drop(engine);
        let _ = forward.await;
        self.map_http_result(task_id, result).await
    }

    async fn run_http_delegated(
        self: &Arc<Self>,
        task_id: &str,
        source_url: &str,
        filename: Option<String>,
    ) -> Result<(), DispatchError> {
        let Some(ctx) = self.task_context(task_id).await else {
            return Err(DispatchError::cancelled());
        };
        let mut options = DownloadOptions::new(task_id, &ctx.dest_dir);
        options.filename = filename.or_else(|| {
            if ctx.explicit_filename {
                Some(ctx.filename.clone())
            } else {
                None
            }
        });
        options.global_limiter = Some(Arc::clone(&self.global_limiter));
        options.db_path = Some(self.db_path.clone());
        options.resume = true;
        options.checkpoint_interval = Duration::from_millis(500);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DownloadEvent>();
        options.events = Some(tx);
        let mut engine = HttpEngine::new(Source::new(source_url), options)
            .map_err(|err| DispatchError::other(err.to_string()))?;
        let control = engine.control();
        self.set_http_control(task_id, control).await;
        let forward = {
            let daemon = Arc::clone(self);
            let id = task_id.to_string();
            tokio::spawn(async move {
                while let Some(event) = rx.recv().await {
                    daemon.apply_download_event(&id, event).await;
                }
            })
        };
        let result = engine.run().await;
        drop(engine);
        let _ = forward.await;
        self.map_http_result(task_id, result).await
    }

    async fn map_http_result(
        &self,
        task_id: &str,
        result: Result<crate::http_engine::DownloadResult, EngineError>,
    ) -> Result<(), DispatchError> {
        match result {
            Ok(_) => Ok(()),
            Err(EngineError::Paused) => {
                let cancel = self
                    .command_receiver(task_id)
                    .await
                    .map(|rx| *rx.borrow() == TaskCommand::Cancel)
                    .unwrap_or(false);
                if cancel {
                    Err(DispatchError::cancelled())
                } else {
                    Err(DispatchError::paused())
                }
            }
            Err(EngineError::ExpiredLink { url }) => Err(DispatchError::expired(format!(
                "el enlace expiró o fue rechazado: {}",
                http_transport::redact_url(&url)
            ))),
            Err(EngineError::HtmlPageNotDirectFile { final_url }) => Err(DispatchError::html(
                format!("la URL devuelve una página HTML, no un archivo directo: {final_url}"),
            )),
            Err(err) => {
                let message = err.to_string();
                Err(DispatchError::classify(&message, None))
            }
        }
    }

    async fn run_torrent(&self, task_id: &str) -> Result<(), DispatchError> {
        let Some(ctx) = self.task_context(task_id).await else {
            return Err(DispatchError::cancelled());
        };
        let mut cmd_rx = self
            .command_receiver(task_id)
            .await
            .ok_or_else(DispatchError::cancelled)?;
        let source = ctx.source_url();
        let key = {
            let mut engine = self.torrent.lock().await;
            let existing = self.runtime_torrent_key(task_id).await;
            match existing {
                Some(key) if engine.snapshot(&key).is_some() => {
                    let _ = engine.resume(&key).await;
                    key
                }
                _ => {
                    let added = engine.add(&source).await.map_err(DispatchError::other)?;
                    added.key
                }
            }
        };
        self.set_torrent_key(task_id, &key).await;
        loop {
            let snapshot = {
                let mut engine = self.torrent.lock().await;
                engine.snapshot(&key)
            };
            let Some(snapshot) = snapshot else {
                return Err(DispatchError::other("el torrent ya no está en la sesión"));
            };
            let name = sanitize_filename(&snapshot.name);
            self.update_task(task_id, |task| {
                if !name.is_empty() && name != "download" {
                    task.filename = name;
                }
                task.status = snapshot.status.clone();
                task.total_bytes = snapshot.total_bytes;
                task.downloaded_bytes = snapshot.downloaded_bytes;
                task.speed_bps = snapshot.speed_bps;
                task.active_connections = if snapshot.status == "downloading" {
                    1
                } else {
                    0
                };
                if let Some(err) = &snapshot.error {
                    task.error = Some(err.clone());
                }
            })
            .await;
            if snapshot.finished || snapshot.status == "completed" {
                return Ok(());
            }
            if snapshot.status == "failed" {
                return Err(DispatchError::other(
                    snapshot
                        .error
                        .unwrap_or_else(|| "el torrent falló".to_string()),
                ));
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(200)) => {}
                changed = cmd_rx.changed() => {
                    if changed.is_err() {
                        return Err(DispatchError::cancelled());
                    }
                    let command = *cmd_rx.borrow();
                        match command {
                        TaskCommand::Run => {}
                        TaskCommand::Pause => {
                            {
                                let mut engine = self.torrent.lock().await;
                                let _ = engine.pause(&key).await;
                            }
                            self.update_task(task_id, |task| task.status = "paused".to_string()).await;
                            loop {
                                if cmd_rx.changed().await.is_err() {
                                    return Err(DispatchError::cancelled());
                                }
                                let command = *cmd_rx.borrow();
                        match command {
                                    TaskCommand::Pause => continue,
                                    TaskCommand::Cancel => {
                                        let mut engine = self.torrent.lock().await;
                                        let _ = engine.remove(&key, false).await;
                                        return Err(DispatchError::cancelled());
                                    }
                                    TaskCommand::Run => {
                                        let mut engine = self.torrent.lock().await;
                                        let _ = engine.resume(&key).await;
                                        break;
                                    }
                                }
                            }
                        }
                        TaskCommand::Cancel => {
                            let mut engine = self.torrent.lock().await;
                            let _ = engine.remove(&key, false).await;
                            return Err(DispatchError::cancelled());
                        }
                    }
                }
            }
        }
    }

    async fn aria2_client(
        &self,
        binary: PathBuf,
    ) -> Result<crate::adapters::aria2::Aria2Client, DispatchError> {
        let mut guard = self.aria2.lock().await;
        let needs_new = match guard.as_mut() {
            Some(daemon) => !daemon.is_running(),
            None => true,
        };
        if needs_new {
            if let Some(old) = guard.as_mut() {
                old.shutdown().await;
            }
            *guard = Some(Aria2Daemon::new(binary));
        }
        guard
            .as_mut()
            .expect("aria2 daemon initialized")
            .client()
            .await
            .map_err(|err| DispatchError::other(err.to_string()))
    }

    async fn run_aria2(&self, task_id: &str, ctx: &TaskContext) -> Result<(), DispatchError> {
        let binary = self
            .sidecars
            .resolve("aria2c")
            .map(|r| r.path)
            .ok_or_else(|| DispatchError::other("aria2c no está disponible"))?;
        let client = self.aria2_client(binary).await?;
        let mut cmd_rx = self
            .command_receiver(task_id)
            .await
            .ok_or_else(DispatchError::cancelled)?;
        let source = ctx.source_url();
        let gid = match self.runtime_aria2_gid(task_id).await {
            Some(gid) if client.unpause(&gid).await.is_ok() => gid,
            _ => {
                let gid = client
                    .add_uri(&source, &ctx.dest_dir, &ctx.filename)
                    .await
                    .map_err(|err| DispatchError::other(err.to_string()))?;
                self.set_aria2_gid(task_id, &gid).await;
                gid
            }
        };
        loop {
            let status = client
                .tell_status(&gid)
                .await
                .map_err(|err| DispatchError::other(err.to_string()))?;
            let state = status.get("status").and_then(Value::as_str).unwrap_or("");
            let total = status
                .get("totalLength")
                .and_then(Value::as_str)
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            let completed = status
                .get("completedLength")
                .and_then(Value::as_str)
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            let speed = status
                .get("downloadSpeed")
                .and_then(Value::as_str)
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            let error_message = status
                .get("errorMessage")
                .and_then(Value::as_str)
                .map(str::to_string);
            let mapped = match state {
                "complete" => "completed",
                "paused" => "paused",
                "error" | "removed" => "failed",
                _ => "downloading",
            };
            self.update_task(task_id, |task| {
                task.status = mapped.to_string();
                task.total_bytes = total;
                task.downloaded_bytes = completed;
                task.speed_bps = speed;
                task.active_connections = if mapped == "downloading" { 1 } else { 0 };
                if let Some(meta) = status.get("bittorrent") {
                    if let Some(name) = meta
                        .get("info")
                        .and_then(|i| i.get("name"))
                        .and_then(Value::as_str)
                    {
                        let safe = sanitize_filename(name);
                        if !safe.is_empty() {
                            task.filename = safe;
                        }
                    }
                }
                if let Some(err) = &error_message {
                    task.error = Some(err.clone());
                }
            })
            .await;
            if state == "complete" {
                return Ok(());
            }
            if state == "error" || state == "removed" {
                return Err(DispatchError::other(
                    error_message.unwrap_or_else(|| "aria2c reportó un error".to_string()),
                ));
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(250)) => {}
                changed = cmd_rx.changed() => {
                    if changed.is_err() {
                        return Err(DispatchError::cancelled());
                    }
                    let command = *cmd_rx.borrow();
                        match command {
                        TaskCommand::Run => {}
                        TaskCommand::Pause => {
                            let _ = client.pause(&gid).await;
                            self.update_task(task_id, |task| task.status = "paused".to_string()).await;
                            loop {
                                if cmd_rx.changed().await.is_err() {
                                    return Err(DispatchError::cancelled());
                                }
                                let command = *cmd_rx.borrow();
                        match command {
                                    TaskCommand::Pause => continue,
                                    TaskCommand::Cancel => {
                                        let _ = client.remove(&gid).await;
                                        return Err(DispatchError::cancelled());
                                    }
                                    TaskCommand::Run => {
                                        let _ = client.unpause(&gid).await;
                                        break;
                                    }
                                }
                            }
                        }
                        TaskCommand::Cancel => {
                            let _ = client.remove(&gid).await;
                            return Err(DispatchError::cancelled());
                        }
                    }
                }
            }
        }
    }

    async fn rclone_client(
        &self,
        binary: PathBuf,
    ) -> Result<crate::adapters::rclone::RcloneClient, DispatchError> {
        let mut guard = self.rclone.lock().await;
        let needs_new = match guard.as_mut() {
            Some(daemon) => !daemon.is_running(),
            None => true,
        };
        if needs_new {
            *guard = Some(RcloneDaemon::new(binary));
        }
        guard
            .as_mut()
            .expect("rclone daemon initialized")
            .client()
            .await
            .map_err(|err| DispatchError::other(err.to_string()))
    }

    async fn run_rclone(&self, task_id: &str, ctx: &TaskContext) -> Result<(), DispatchError> {
        let binary = self
            .sidecars
            .resolve("rclone")
            .map(|r| r.path)
            .ok_or_else(|| DispatchError::other("rclone no está disponible"))?;
        let client = self.rclone_client(binary).await?;
        let mut cmd_rx = self
            .command_receiver(task_id)
            .await
            .ok_or_else(DispatchError::cancelled)?;
        let spec = ctx.source_url();
        let dest = ctx.dest_dir.clone();
        let mut fut = Box::pin(async move { client.copy_path(&spec, &dest).await });
        loop {
            tokio::select! {
                res = &mut fut => {
                    return match res {
                        Ok(_) => Ok(()),
                        Err(err) => Err(DispatchError::other(err.to_string())),
                    };
                }
                changed = cmd_rx.changed() => {
                    if changed.is_err() {
                        return Err(DispatchError::cancelled());
                    }
                    let command = *cmd_rx.borrow();
                        match command {
                        TaskCommand::Run => continue,
                        TaskCommand::Pause => return Err(DispatchError::paused()),
                        TaskCommand::Cancel => return Err(DispatchError::cancelled()),
                    }
                }
            }
        }
    }

    async fn run_nm3u8dl(
        &self,
        task_id: &str,
        ctx: &TaskContext,
        source_url: &str,
        filename_override: Option<&str>,
    ) -> Result<(), DispatchError> {
        let binary = self
            .sidecars
            .resolve("N_m3u8DL-RE")
            .map(|r| r.path)
            .ok_or_else(|| DispatchError::other("N_m3u8DL-RE no está disponible"))?;
        let ffmpeg = self.sidecars.resolve("ffmpeg").map(|r| r.path);
        let adapter = Nm3u8dl::new(binary, ffmpeg);
        let save_name = filename_override.unwrap_or(&ctx.filename);
        let cmd = adapter.download_command(source_url, &ctx.dest_dir, save_name);
        self.run_external(
            task_id,
            tokio::process::Command::from(cmd),
            "N_m3u8DL-RE",
            &[],
        )
        .await
    }

    async fn run_ytdlp(
        self: &Arc<Self>,
        task_id: &str,
        ctx: &TaskContext,
    ) -> Result<(), DispatchError> {
        let binary = self
            .sidecars
            .resolve("yt-dlp")
            .map(|r| r.path)
            .ok_or_else(|| DispatchError::other("yt-dlp no está disponible"))?;
        let source = ctx.source_url();
        let adapter = YtDlp::new(binary.clone());
        let adapter_clone = adapter.clone();
        let source_clone = source.clone();
        let extracted =
            tokio::task::spawn_blocking(move || adapter_clone.extract_direct(&source_clone, None))
                .await
                .map_err(|err| DispatchError::other(err.to_string()))?;
        match extracted {
            Ok(Some(direct)) if direct.is_manifest => {
                self.run_nm3u8dl(
                    task_id,
                    ctx,
                    &direct.url,
                    direct.filename.as_deref().or(Some(&ctx.filename)),
                )
                .await
            }
            Ok(Some(direct)) => {
                self.run_http_delegated(
                    task_id,
                    &direct.url,
                    direct.filename.or_else(|| {
                        if ctx.explicit_filename {
                            Some(ctx.filename.clone())
                        } else {
                            None
                        }
                    }),
                )
                .await
            }
            _ => {
                let cmd = adapter.download_command(
                    &source,
                    &ctx.dest_dir,
                    None,
                    if ctx.explicit_filename {
                        Some(&ctx.filename)
                    } else {
                        None
                    },
                );
                self.run_external(task_id, tokio::process::Command::from(cmd), "yt-dlp", &[])
                    .await
            }
        }
    }

    async fn run_external(
        &self,
        task_id: &str,
        mut cmd: tokio::process::Command,
        label: &str,
        secrets: &[&str],
    ) -> Result<(), DispatchError> {
        clean_tokio_env(&mut cmd);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd
            .spawn()
            .map_err(|err| DispatchError::other(format!("no se pudo iniciar {label}: {err}")))?;
        let mut stderr_pipe = child.stderr.take();
        let reader = tokio::spawn(async move {
            let mut bytes = Vec::new();
            if let Some(pipe) = stderr_pipe.as_mut() {
                let _ = pipe.read_to_end(&mut bytes).await;
            }
            String::from_utf8_lossy(&bytes).to_string()
        });
        self.update_task(task_id, |task| {
            task.status = "downloading".to_string();
            task.active_connections = 1;
            task.speed_bps = 0;
        })
        .await;
        let mut cmd_rx = self
            .command_receiver(task_id)
            .await
            .ok_or_else(DispatchError::cancelled)?;
        let status = loop {
            tokio::select! {
                res = child.wait() => {
                    break res.map_err(|err| DispatchError::other(format!("{label}: {err}")))?;
                }
                changed = cmd_rx.changed() => {
                    if changed.is_err() {
                        continue;
                    }
                    let command = *cmd_rx.borrow();
                        match command {
                        TaskCommand::Run => {}
                        TaskCommand::Pause => {
                            let _ = child.kill().await;
                            let _ = child.wait().await;
                            let _ = reader.await;
                            return Err(DispatchError::paused());
                        }
                        TaskCommand::Cancel => {
                            let _ = child.kill().await;
                            let _ = child.wait().await;
                            let _ = reader.await;
                            return Err(DispatchError::cancelled());
                        }
                    }
                }
            }
        };
        let stderr = reader.await.unwrap_or_default();
        if status.success() {
            Ok(())
        } else {
            let last_line = stderr
                .lines()
                .rev()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or("sin salida del proceso");
            let clean = crate::adapters::redact_secrets(last_line, secrets);
            Err(DispatchError::classify(
                &format!("{label} falló: {clean}"),
                None,
            ))
        }
    }

    fn spawn_task(self: &Arc<Self>, task_id: String, refresh_url: Option<String>) {
        let me = Arc::clone(self);
        tokio::spawn(async move {
            me.run_task(task_id, refresh_url).await;
        });
    }

    fn create_runtime(&self) -> TaskRuntime {
        let (cmd_tx, _cmd_rx) = watch::channel(TaskCommand::Run);
        TaskRuntime {
            cmd_tx,
            http_control: None,
            torrent_key: None,
            aria2_gid: None,
        }
    }

    // ---------------------------------------------------------------------
    // RPC dispatch
    // ---------------------------------------------------------------------

    pub async fn handle_rpc(
        self: &Arc<Self>,
        method: &str,
        params: Value,
    ) -> Result<Value, RpcError> {
        match method {
            "ping" => Ok(json!({
                "pong": true,
                "name": crate::paths::APP_NAME,
                "version": self.config.version,
                "pid": std::process::id(),
                "uptime_ms": self.started.elapsed().as_millis() as u64,
            })),
            "task.add" => self.rpc_task_add(&params).await,
            "task.probe_confirm" => self.rpc_probe_confirm(&params).await,
            "confirm.request" => self.rpc_confirm_request(&params).await,
            "confirm.list" => self.rpc_confirm_list().await,
            "confirm.resolve" => self.rpc_confirm_resolve(&params).await,
            "task.list" => self.rpc_task_list().await,
            "task.status" => {
                let id = require_str(&params, &["task_id", "id"])?;
                self.rpc_task_status(&id).await
            }
            "task.pause" => self.rpc_task_command(&params, TaskCommand::Pause).await,
            "task.resume" => self.rpc_task_resume(&params).await,
            "task.cancel" => self.rpc_task_command(&params, TaskCommand::Cancel).await,
            "task.remove" => self.rpc_task_remove(&params).await,
            "task.clear_completed" => self.rpc_clear_completed().await,
            "task.retry" => self.rpc_task_retry(&params).await,
            "task.refresh_source" => self.rpc_task_refresh_source(&params).await,
            "router.explain" => {
                let url = require_str(&params, &["url"])?;
                let content_type = params.get("contentType").and_then(Value::as_str);
                Ok(SmartRouter::auto().explain(&url, content_type))
            }
            "sidecars.status" => {
                let manager = self.sidecars.clone();
                let items = tokio::task::spawn_blocking(move || manager.detect_all())
                    .await
                    .map_err(|err| RpcError::internal(err.to_string()))?;
                Ok(json!({
                    "version": self.config.version,
                    "user_dir": self.sidecars.user_dir().to_string_lossy(),
                    "bundled_dir": self.sidecars.bundled_dir().to_string_lossy(),
                    "sidecars": items,
                }))
            }
            "hardware.status" => {
                let download_dir = self.config.download_dir.clone();
                let version = self.config.version.clone();
                tokio::task::spawn_blocking(move || {
                    let profile = auto_tune::detect_for_path(&download_dir);
                    let tuning = auto_tune::tune(&profile);
                    json!({
                        "version": version,
                        "download_dir": download_dir.to_string_lossy(),
                        "profile": profile,
                        "tuning": tuning,
                    })
                })
                .await
                .map_err(|err| RpcError::internal(err.to_string()))
            }
            "speed_limit.set" => self.rpc_speed_limit_set(&params).await,
            "speed_limit.get" => {
                let bps = self.global_limiter.rate();
                Ok(json!({
                    "bytes_per_sec": bps,
                    "unlimited": bps == 0,
                }))
            }
            "queue.status" => {
                let max_concurrent = self.max_concurrent.load(Ordering::Relaxed);
                let action = self.queue_done_action.lock().await.clone();
                Ok(json!({
                    "max_concurrent": max_concurrent,
                    "done_action": action,
                    "speed_limit_bps": self.global_limiter.rate(),
                }))
            }
            "queue.configure" => self.rpc_queue_configure(&params).await,
            "sidecars.install" => self.rpc_sidecars_install(&params).await,
            other => Err(RpcError::method_not_found(other)),
        }
    }

    async fn rpc_queue_configure(&self, params: &Value) -> Result<Value, RpcError> {
        if let Some(n) = params
            .get("max_concurrent")
            .or_else(|| params.get("maxConcurrent"))
            .and_then(Value::as_u64)
        {
            let clamped = (n as usize).clamp(1, 16);
            self.max_concurrent.store(clamped, Ordering::Relaxed);
            let db = self.db_path.clone();
            let val = clamped.to_string();
            let _ = tokio::task::spawn_blocking(move || {
                if let Ok(conn) = storage::open_db(&db) {
                    let _ = storage::set_setting(&conn, MAX_CONCURRENT_KEY, &val);
                }
            })
            .await;
        }
        if let Some(raw_action) = optional_str(params, &["done_action", "doneAction"]) {
            let parsed = crate::settings::QueueDoneAction::parse(&raw_action)
                .ok_or_else(|| RpcError::invalid_params("acción de cola inválida"))?;
            let action_str = parsed.as_str().to_string();
            *self.queue_done_action.lock().await = action_str.clone();
            let db = self.db_path.clone();
            let _ = tokio::task::spawn_blocking(move || {
                if let Ok(conn) = storage::open_db(&db) {
                    let _ = storage::set_setting(&conn, QUEUE_DONE_ACTION_KEY, &action_str);
                }
            })
            .await;
        }
        let max_concurrent = self.max_concurrent.load(Ordering::Relaxed);
        let action = self.queue_done_action.lock().await.clone();
        Ok(json!({
            "ok": true,
            "max_concurrent": max_concurrent,
            "done_action": action,
        }))
    }

    async fn rpc_sidecars_install(&self, params: &Value) -> Result<Value, RpcError> {
        let name = require_str(params, &["name"])?;
        let url = optional_str(params, &["url"])
            .or_else(|| crate::sidecars::official_binary_url(&name).map(str::to_string))
            .ok_or_else(|| {
                RpcError::invalid_params(format!(
                    "no hay URL de descarga directa disponible para {name}"
                ))
            })?;
        let expected_sha256 = optional_str(params, &["sha256", "expected_sha256"]);
        let target_dir = self.sidecars.user_dir().to_path_buf();
        let installed = crate::sidecars::install_binary_atomic(
            &name,
            &target_dir,
            &url,
            expected_sha256.as_deref(),
        )
        .await
        .map_err(|err| RpcError::internal(err.to_string()))?;
        Ok(json!({
            "ok": true,
            "name": name,
            "path": installed.to_string_lossy(),
        }))
    }

    async fn rpc_task_add(self: &Arc<Self>, params: &Value) -> Result<Value, RpcError> {
        let url = require_str(params, &["url"])?;
        let url = url.trim().to_string();
        if url.is_empty() {
            return Err(RpcError::invalid_params("falta la URL"));
        }
        let final_url = optional_str(params, &["finalUrl", "final_url"]);
        let content_type = optional_str(params, &["contentType", "content_type"]);
        let decision = SmartRouter::auto().classify(&url, content_type.as_deref());
        let engine_override =
            optional_str(params, &["engine"]).and_then(|name| EngineKind::parse(&name));
        let explicit = optional_str(params, &["filename"])
            .filter(|name| !name.trim().is_empty())
            .map(|name| sanitize_filename(&name));
        let explicit_filename = explicit.is_some();
        let filename =
            explicit.unwrap_or_else(|| guess_filename(&url, final_url.as_deref(), decision.kind));
        let (category, folder) = category_for(&filename, decision.kind);
        // Respect persisted default/category folders when the caller does not
        // pass an explicit dest_dir.
        let settings = crate::settings::load(&self.config.data_dir);
        let base_dir = settings
            .default_dir
            .clone()
            .filter(|d| !d.trim().is_empty())
            .unwrap_or_else(|| self.config.download_dir.to_string_lossy().to_string());
        let base_path = PathBuf::from(&base_dir);
        let resolved_default = if settings.remember_category_folder {
            match settings.category_dir(category) {
                Some(dir) => PathBuf::from(dir),
                None => base_path.join(folder),
            }
        } else {
            base_path
        };
        let dest_dir = optional_str(params, &["destDir", "dest_dir"])
            .filter(|dir| !dir.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or(resolved_default);
        let id = new_task_id();
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let expected_hash =
            optional_str(params, &["expected_hash", "expectedHash", "sha256", "hash"]);
        let limit_bps = params
            .get("limit_bps")
            .or_else(|| params.get("limitBps"))
            .and_then(Value::as_u64)
            .or_else(|| {
                params
                    .get("limit_kib")
                    .or_else(|| params.get("limitKib"))
                    .and_then(Value::as_u64)
                    .map(|k| k.saturating_mul(1024))
            })
            .unwrap_or(0);
        let mirrors: Vec<String> = params
            .get("mirrors")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        // `paused: true` queues the task without starting it (used by
        // "Descargar después" from the browser confirmation dialog).
        let start_paused = params
            .get("paused")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let runtime = if start_paused {
            None
        } else {
            Some(self.create_runtime())
        };
        let state = TaskState {
            id: id.clone(),
            url,
            final_url,
            filename,
            explicit_filename,
            dest_dir: dest_dir.to_string_lossy().to_string(),
            category: category.to_string(),
            status: if start_paused { "paused" } else { "queued" }.to_string(),
            kind: decision.kind,
            primary_engine: engine_override.unwrap_or(decision.engine),
            fallbacks: decision.fallbacks.clone(),
            extractors: decision.extractors.clone(),
            reason: decision.reason.clone(),
            engine: engine_override.unwrap_or(decision.engine),
            chain_label: decision.chain_label(),
            total_bytes: 0,
            downloaded_bytes: 0,
            speed_bps: 0,
            eta_secs: None,
            active_connections: 0,
            segments: Vec::new(),
            error: None,
            request_headers: http_transport::extra_header_pairs(
                optional_str(params, &["cookies"]).as_deref(),
                optional_str(params, &["headers"]).as_deref(),
            ),
            expected_hash,
            limit_bps,
            mirrors,
            seq,
            runtime,
        };
        let response = state.to_json();
        self.tasks.lock().await.insert(id.clone(), state);
        self.persist_task(&id).await;
        if !start_paused {
            self.spawn_task(id, None);
        }
        Ok(response)
    }

    async fn rpc_confirm_request(&self, params: &Value) -> Result<Value, RpcError> {
        let url = require_str(params, &["url"])?.to_string();
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(RpcError::invalid_params(
                "confirm.request solo admite URLs http/https",
            ));
        }
        let final_url = optional_str(params, &["finalUrl", "final_url"]);
        if let Some(final_value) = &final_url {
            if !(final_value.starts_with("http://") || final_value.starts_with("https://")) {
                return Err(RpcError::invalid_params("finalUrl debe ser http/https"));
            }
        }
        let filename = optional_str(params, &["filename"])
            .map(|name| sanitize_filename(&name))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| guess_filename(&url, final_url.as_deref(), RouteKind::DirectHttp));
        let dest_dir = optional_str(params, &["destDir", "dest_dir"])
            .map(PathBuf::from)
            .unwrap_or_else(|| self.config.download_dir.clone());
        let dest_dir = dest_dir.to_string_lossy().to_string();
        let source = final_url.as_deref().unwrap_or(&url).to_string();

        let view = {
            let mut pending = self.pending_confirms.lock().await;
            if let Some(existing) = pending
                .iter()
                .find(|item| item.url == url && item.final_url == final_url)
            {
                existing.to_json()
            } else {
                // Keep the waiting list bounded: drop the oldest entries.
                while pending.len() >= 32 {
                    pending.remove(0);
                }
                let entry = PendingConfirm {
                    id: format!("c-{}", &blake3::hash(source.as_bytes()).to_hex()[..16]),
                    url,
                    final_url,
                    filename,
                    dest_dir,
                    created_ms: now_ms(),
                };
                let view = entry.to_json();
                pending.push(entry);
                view
            }
        };
        let notification = json!({
            "jsonrpc": "2.0",
            "method": "confirm_required",
            "params": view,
        });
        let _ = self.events_tx.send(notification);
        Ok(json!({
            "ok": true,
            "pending": true,
            "event": "confirm_required",
            "confirm_id": view["confirm_id"],
            "url": view["url"],
            "final_url": view["final_url"],
            "filename": view["filename"],
            "dest_dir": view["dest_dir"],
            "category": view["category"],
        }))
    }

    async fn rpc_confirm_list(&self) -> Result<Value, RpcError> {
        let pending = self.pending_confirms.lock().await;
        let items: Vec<Value> = pending.iter().map(PendingConfirm::to_json).collect();
        Ok(json!({"confirms": items, "count": items.len()}))
    }

    async fn rpc_confirm_resolve(self: &Arc<Self>, params: &Value) -> Result<Value, RpcError> {
        let id = require_str(params, &["confirm_id", "id"])?;
        let action = optional_str(params, &["action"])
            .unwrap_or_else(|| "start".to_string())
            .to_ascii_lowercase();
        if !matches!(action.as_str(), "start" | "later" | "cancel") {
            return Err(RpcError::invalid_params(
                "action debe ser start, later o cancel",
            ));
        }
        let removed = {
            let mut pending = self.pending_confirms.lock().await;
            pending
                .iter()
                .position(|item| item.id == id)
                .map(|index| pending.remove(index))
        };
        let Some(entry) = removed else {
            return Err(RpcError::new(
                -32005,
                format!("confirmación no encontrada: {id}"),
            ));
        };
        if action == "cancel" {
            self.notify_confirm_resolved(&id, "cancel", None);
            return Ok(json!({
                "ok": true,
                "confirm_id": id,
                "action": "cancel",
                "cancelled": true,
            }));
        }
        let mut add = json!({
            "url": entry.url,
            "filename": optional_str(params, &["filename"]).unwrap_or(entry.filename),
            "destDir": optional_str(params, &["destDir", "dest_dir"]).unwrap_or(entry.dest_dir),
        });
        if let Some(final_url) = &entry.final_url {
            add["finalUrl"] = Value::String(final_url.clone());
        }
        if action == "later" {
            add["paused"] = Value::Bool(true);
        }
        let task = self.rpc_task_add(&add).await?;
        self.notify_confirm_resolved(&id, &action, task.get("task_id"));
        Ok(json!({
            "ok": true,
            "confirm_id": id,
            "action": action,
            "cancelled": false,
            "task_id": task.get("task_id"),
            "status": task.get("status"),
            "task": task,
        }))
    }

    fn notify_confirm_resolved(&self, id: &str, action: &str, task_id: Option<&Value>) {
        let notification = json!({
            "jsonrpc": "2.0",
            "method": "confirm.resolved",
            "params": {
                "confirm_id": id,
                "action": action,
                "task_id": task_id,
            },
        });
        let _ = self.events_tx.send(notification);
    }

    async fn rpc_probe_confirm(&self, params: &Value) -> Result<Value, RpcError> {
        let url = require_str(params, &["url"])?;
        let url = url.trim().to_string();
        if url.is_empty() {
            return Err(RpcError::invalid_params("falta la URL"));
        }
        let explicit = optional_str(params, &["filename"])
            .map(|name| sanitize_filename(&name))
            .filter(|name| !name.is_empty());
        let final_url = optional_str(params, &["finalUrl", "final_url"]);
        let content_type = optional_str(params, &["contentType", "content_type"]);
        let decision = SmartRouter::auto().classify(&url, content_type.as_deref());
        let first_url = final_url.clone().unwrap_or_else(|| url.clone());
        let is_http = first_url.starts_with("http://") || first_url.starts_with("https://");

        if is_http && decision.kind == RouteKind::DirectHttp {
            let client = http_transport::build_client("NexusDownloadManager")
                .map_err(|err| RpcError::internal(err.to_string()))?;
            let source = Source::new(&first_url);
            match http_transport::probe(&client, &source).await {
                Ok(info) => return Ok(self.probe_result(&url, &info, explicit, &decision)),
                Err(TransportError::HtmlPageNotDirectFile {
                    final_url: page_url,
                }) => {
                    let html_decision = SmartRouter::auto().classify(&url, Some("text/html"));
                    let filename = explicit
                        .or_else(|| filename_from_url(&page_url))
                        .unwrap_or_else(|| guess_filename(&url, Some(&page_url), decision.kind));
                    let (category, folder) = category_for(&filename, html_decision.kind);
                    return Ok(json!({
                        "ok": true,
                        "url": http_transport::redact_url(&url),
                        "final_url": http_transport::redact_url(&page_url),
                        "filename": filename,
                        "total_bytes": 0,
                        "content_type": "text/html",
                        "resumable": false,
                        "needs_extractor": true,
                        "engine": html_decision.engine.as_str(),
                        "engine_label": html_decision.engine.label(),
                        "chain_label": html_decision.chain_label(),
                        "extractors": html_decision.extractors.iter().map(|e| e.as_str()).collect::<Vec<_>>(),
                        "router": html_decision.to_json(),
                        "category": category,
                        "suggested_dir": self.config.download_dir.join(folder).to_string_lossy(),
                    }));
                }
                Err(err) if err.is_expired_link() => {
                    return Err(RpcError::new(-32010, "el enlace expiró o fue rechazado")
                        .with_data(json!({
                            "expired_link": true,
                            "status": err.status(),
                            "url": http_transport::redact_url(&first_url),
                        })));
                }
                Err(err) => return Err(RpcError::internal(err.to_string())),
            }
        }

        let filename =
            explicit.unwrap_or_else(|| guess_filename(&url, final_url.as_deref(), decision.kind));
        let (category, folder) = category_for(&filename, decision.kind);
        let resumable = !matches!(decision.kind, RouteKind::DirectHttp);
        let mime = match decision.kind {
            RouteKind::StreamManifest => Some("application/vnd.apple.mpegurl"),
            RouteKind::Torrent => Some("application/x-bittorrent"),
            _ => content_type.as_deref(),
        };
        Ok(json!({
            "ok": true,
            "url": http_transport::redact_url(&url),
            "final_url": final_url.as_deref().map(http_transport::redact_url),
            "filename": filename,
            "total_bytes": 0,
            "content_type": mime,
            "resumable": resumable,
            "needs_extractor": false,
            "engine": decision.engine.as_str(),
            "engine_label": decision.engine.label(),
            "chain_label": decision.chain_label(),
            "router": decision.to_json(),
            "category": category,
            "suggested_dir": self.config.download_dir.join(folder).to_string_lossy(),
        }))
    }

    fn probe_result(
        &self,
        original_url: &str,
        info: &ProbeInfo,
        explicit: Option<String>,
        decision: &RouteDecision,
    ) -> Value {
        let filename = explicit.unwrap_or_else(|| info.filename.clone());
        let (category, folder) = category_for(&filename, decision.kind);
        json!({
            "ok": true,
            "url": http_transport::redact_url(original_url),
            "final_url": http_transport::redact_url(&info.final_url),
            "filename": filename,
            "total_bytes": info.total_size,
            "content_type": info.content_type,
            "resumable": info.accept_ranges && info.total_size.is_some_and(|n| n > 0),
            "accept_ranges": info.accept_ranges,
            "strong_etag": info.strong_etag.is_some(),
            "needs_extractor": false,
            "engine": decision.engine.as_str(),
            "engine_label": decision.engine.label(),
            "chain_label": decision.chain_label(),
            "router": decision.to_json(),
            "category": category,
            "suggested_dir": self.config.download_dir.join(folder).to_string_lossy(),
        })
    }

    async fn rpc_task_list(&self) -> Result<Value, RpcError> {
        let tasks = self.tasks.lock().await;
        let mut list: Vec<&TaskState> = tasks.values().collect();
        list.sort_by_key(|task| task.seq);
        let items: Vec<Value> = list.iter().map(|task| task.to_json()).collect();
        Ok(json!({
            "tasks": items,
            "count": items.len(),
            "speed_limit_bps": self.global_limiter.rate(),
        }))
    }

    async fn rpc_task_status(&self, id: &str) -> Result<Value, RpcError> {
        let tasks = self.tasks.lock().await;
        tasks
            .get(id)
            .map(TaskState::to_json)
            .ok_or_else(|| RpcError::task_not_found(id))
    }

    async fn rpc_task_command(
        self: &Arc<Self>,
        params: &Value,
        command: TaskCommand,
    ) -> Result<Value, RpcError> {
        let id = require_str(params, &["task_id", "id"])?;
        {
            let tasks = self.tasks.lock().await;
            tasks
                .get(&id)
                .ok_or_else(|| RpcError::task_not_found(&id))?;
        }
        // Apply status changes first so the returned JSON reflects them.
        if command == TaskCommand::Pause {
            let tasks = self.tasks.lock().await;
            let was_queued = tasks
                .get(&id)
                .map(|t| t.status == "queued")
                .unwrap_or(false);
            drop(tasks);
            if was_queued {
                self.update_task(&id, |task| task.status = "paused".to_string())
                    .await;
            }
        }
        if command == TaskCommand::Cancel {
            let tasks = self.tasks.lock().await;
            let was_queued = tasks
                .get(&id)
                .map(|t| t.status == "queued")
                .unwrap_or(false);
            drop(tasks);
            if was_queued {
                self.update_task(&id, |task| task.status = "cancelled".to_string())
                    .await;
                self.update_task(&id, |task| task.runtime = None).await;
            }
        }
        let tasks = self.tasks.lock().await;
        let task = tasks
            .get(&id)
            .ok_or_else(|| RpcError::task_not_found(&id))?;
        if let Some(runtime) = &task.runtime {
            let _ = runtime.cmd_tx.send(command);
            if matches!(command, TaskCommand::Pause | TaskCommand::Cancel) {
                if let Some(control) = &runtime.http_control {
                    control.pause();
                }
            }
        }
        let result = task.to_json();
        drop(tasks);
        Ok(result)
    }

    async fn rpc_task_resume(self: &Arc<Self>, params: &Value) -> Result<Value, RpcError> {
        let id = require_str(params, &["task_id", "id"])?;
        // If the task still has a live runtime (paused torrent/aria2 waiting
        // for Run), just send Run instead of creating a new one.
        {
            let tasks = self.tasks.lock().await;
            if let Some(task) = tasks.get(&id) {
                if task.runtime.is_some() {
                    if task.status == "completed" {
                        return Err(RpcError::invalid_params(
                            "la tarea ya está completada; usa task.retry para repetirla",
                        ));
                    }
                    if let Some(runtime) = &task.runtime {
                        let _ = runtime.cmd_tx.send(TaskCommand::Run);
                        if let Some(control) = &runtime.http_control {
                            control.resume();
                        }
                    }
                    let _ = task;
                    drop(tasks);
                    self.update_task(&id, |t| {
                        if t.status == "paused" {
                            t.status = "queued".to_string();
                        }
                        t.error = None;
                    })
                    .await;
                    self.persist_task(&id).await;
                    return self.rpc_task_status(&id).await;
                }
            }
        }
        let runtime = self.create_runtime();
        {
            let mut tasks = self.tasks.lock().await;
            let task = tasks
                .get_mut(&id)
                .ok_or_else(|| RpcError::task_not_found(&id))?;
            if task.status == "completed" {
                return Err(RpcError::invalid_params(
                    "la tarea ya está completada; usa task.retry para repetirla",
                ));
            }
            task.runtime = Some(runtime);
            task.status = "queued".to_string();
            task.error = None;
        }
        self.persist_task(&id).await;
        self.spawn_task(id.clone(), None);
        self.rpc_task_status(&id).await
    }

    async fn rpc_task_retry(self: &Arc<Self>, params: &Value) -> Result<Value, RpcError> {
        let id = require_str(params, &["task_id", "id"])?;
        let runtime = self.create_runtime();
        {
            let mut tasks = self.tasks.lock().await;
            let task = tasks
                .get_mut(&id)
                .ok_or_else(|| RpcError::task_not_found(&id))?;
            if task.runtime.is_some() {
                return Err(RpcError::invalid_params("la tarea sigue activa"));
            }
            task.runtime = Some(runtime);
            task.status = "queued".to_string();
            task.error = None;
            task.engine = task.primary_engine;
            task.chain_label = task.decision().chain_label();
            task.speed_bps = 0;
            task.active_connections = 0;
        }
        self.persist_task(&id).await;
        self.spawn_task(id.clone(), None);
        self.rpc_task_status(&id).await
    }

    async fn rpc_task_refresh_source(self: &Arc<Self>, params: &Value) -> Result<Value, RpcError> {
        let id = require_str(params, &["task_id", "id"])?;
        let new_url = require_str(params, &["url"])?;
        let new_url = new_url.trim().to_string();
        if !(new_url.starts_with("http://") || new_url.starts_with("https://")) {
            return Err(RpcError::invalid_params(
                "task.refresh_source necesita una URL http/https nueva",
            ));
        }
        let runtime = self.create_runtime();
        {
            let mut tasks = self.tasks.lock().await;
            let task = tasks
                .get_mut(&id)
                .ok_or_else(|| RpcError::task_not_found(&id))?;
            if task.primary_engine != EngineKind::NativeHttp {
                return Err(RpcError::invalid_params(
                    "refresh_source solo aplica al motor HTTP nativo",
                ));
            }
            if task.runtime.is_some() {
                return Err(RpcError::invalid_params("la tarea sigue activa"));
            }
            if params.get("cookies").is_some() || params.get("headers").is_some() {
                task.request_headers = http_transport::extra_header_pairs(
                    optional_str(params, &["cookies"]).as_deref(),
                    optional_str(params, &["headers"]).as_deref(),
                );
            }
            task.final_url = Some(new_url.clone());
            task.runtime = Some(runtime);
            task.status = "probing".to_string();
            task.error = None;
            task.engine = EngineKind::NativeHttp;
            task.chain_label = "Auto: Motor Nativo".to_string();
        }
        self.persist_task(&id).await;
        self.spawn_task(id.clone(), Some(new_url));
        self.rpc_task_status(&id).await
    }

    async fn rpc_task_remove(self: &Arc<Self>, params: &Value) -> Result<Value, RpcError> {
        let id = require_str(params, &["task_id", "id"])?;
        let delete_file = params
            .get("delete_file")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let removed = {
            let mut tasks = self.tasks.lock().await;
            tasks.remove(&id)
        };
        let Some(task) = removed else {
            return Err(RpcError::task_not_found(&id));
        };
        if let Some(runtime) = &task.runtime {
            let _ = runtime.cmd_tx.send(TaskCommand::Cancel);
            if let Some(control) = &runtime.http_control {
                control.pause();
            }
        }
        let db = self.db_path.clone();
        let file_path = Path::new(&task.dest_dir).join(&task.filename);
        let id_clone = id.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(conn) = storage::open_db(&db) {
                if let Ok(Some(cp)) = storage::load_checkpoint(&conn, &id_clone) {
                    let _ = std::fs::remove_file(&cp.part_path);
                }
                let _ = storage::delete_task(&conn, &id_clone);
            }
        })
        .await;
        if delete_file {
            let _ = std::fs::remove_file(file_path);
        }
        Ok(json!({"ok": true, "removed": id}))
    }

    async fn rpc_clear_completed(&self) -> Result<Value, RpcError> {
        let ids: Vec<String> = {
            let mut tasks = self.tasks.lock().await;
            let ids: Vec<String> = tasks
                .values()
                .filter(|task| task.status == "completed")
                .map(|task| task.id.clone())
                .collect();
            for id in &ids {
                tasks.remove(id);
            }
            ids
        };
        let db = self.db_path.clone();
        let count = tokio::task::spawn_blocking(move || {
            storage::open_db(&db)
                .ok()
                .and_then(|conn| storage::clear_completed_tasks(&conn).ok())
                .unwrap_or(0)
        })
        .await
        .map_err(|err| RpcError::internal(err.to_string()))?;
        Ok(json!({"ok": true, "removed": count.max(ids.len())}))
    }

    async fn rpc_speed_limit_set(&self, params: &Value) -> Result<Value, RpcError> {
        let bytes_per_sec = if let Some(value) = params
            .get("bytes_per_sec")
            .or_else(|| params.get("bytesPerSec"))
            .and_then(Value::as_u64)
        {
            value
        } else if let Some(kib) = params
            .get("limit_kib")
            .or_else(|| params.get("limitKib"))
            .and_then(Value::as_u64)
        {
            kib.saturating_mul(1024)
        } else if let Some(mbps) = params.get("limit_mb").and_then(Value::as_f64) {
            (mbps.max(0.0) * 1024.0 * 1024.0) as u64
        } else {
            return Err(RpcError::invalid_params(
                "speed_limit.set necesita bytes_per_sec o limit_kib",
            ));
        };
        self.global_limiter.set_rate(bytes_per_sec);
        let db = self.db_path.clone();
        let value = bytes_per_sec.to_string();
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(conn) = storage::open_db(&db) {
                let _ = storage::set_setting(&conn, SPEED_LIMIT_KEY, &value);
            }
        })
        .await;
        Ok(json!({
            "ok": true,
            "bytes_per_sec": bytes_per_sec,
            "unlimited": bytes_per_sec == 0,
        }))
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn new_task_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let seed = format!("{nanos:x}-{}-{seq:x}", std::process::id());
    let hash = blake3::hash(seed.as_bytes());
    format!("t-{}", &hash.to_hex()[..16])
}

fn optional_str(params: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|key| params.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .find(|value| !value.is_empty())
        .map(str::to_string)
}

fn require_str(params: &Value, keys: &[&str]) -> Result<String, RpcError> {
    optional_str(params, keys)
        .ok_or_else(|| RpcError::invalid_params(format!("falta el parámetro {}", keys[0])))
}
