//! Native BitTorrent engine built on `librqbit`.
//!
//! - Lazy lifecycle: no session, sockets or DHT are opened until the first
//!   torrent is added. After inactivity with no live torrents the session is
//!   stopped and released.
//! - Supports `magnet:?`, `.torrent` bytes/URLs and bare infohashes.
//! - Pause/resume, optional sequential download, speed limits and progress
//!   snapshots for `events.rs`.
//! - Any initialization failure is reported as an error so the router can
//!   fall back to `aria2c` automatically.

use bytes::Bytes;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, DhtSessionConfig, ManagedTorrent, Session,
    SessionOptions, TorrentStatsState,
};
use reqwest::Method;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const IDLE_SHUTDOWN: Duration = Duration::from_secs(30);

type TorrentHandle = Arc<ManagedTorrent>;
type TorrentId = usize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorrentAddResult {
    /// Internal key (the librqbit torrent id as text).
    pub key: String,
    pub info_hash: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TorrentSnapshot {
    pub key: String,
    pub info_hash: String,
    pub name: String,
    pub status: String,
    pub total_bytes: u64,
    pub downloaded_bytes: u64,
    pub speed_bps: u64,
    pub finished: bool,
    pub error: Option<String>,
}

struct TorrentSession {
    session: Arc<Session>,
    handles: HashMap<TorrentId, TorrentHandle>,
    speeds: HashMap<TorrentId, (Instant, u64, f64)>,
}

/// Lazy BitTorrent engine.
pub struct TorrentEngine {
    output_dir: PathBuf,
    sequential: bool,
    state: Option<TorrentSession>,
    last_activity: Instant,
}

impl TorrentEngine {
    pub fn new(output_dir: PathBuf) -> Self {
        Self {
            output_dir,
            sequential: false,
            state: None,
            last_activity: Instant::now(),
        }
    }

    /// Optional sequential download (files are fetched in index order).
    pub fn set_sequential(&mut self, sequential: bool) {
        self.sequential = sequential;
    }

    pub fn output_dir(&self) -> &Path {
        &self.output_dir
    }

    /// True once a session was created. No session exists while idle.
    pub fn is_active(&self) -> bool {
        self.state.is_some()
    }

    pub fn tracked_torrents(&self) -> usize {
        self.state.as_ref().map(|s| s.handles.len()).unwrap_or(0)
    }

    fn session_options() -> SessionOptions {
        SessionOptions {
            dht: Some(DhtSessionConfig {
                bootstrap_addrs: None,
                port: None,
                persistence: None,
            }),
            listen: None,
            disable_trackers: false,
            fastresume: false,
            persistence: None,
            disable_local_service_discovery: true,
            ..Default::default()
        }
    }

    async fn ensure_session(&mut self) -> Result<Arc<Session>, String> {
        if let Some(state) = &self.state {
            return Ok(Arc::clone(&state.session));
        }
        std::fs::create_dir_all(&self.output_dir)
            .map_err(|err| format!("no se pudo crear la carpeta de torrents: {err}"))?;
        let session = Session::new_with_opts(self.output_dir.clone(), Self::session_options())
            .await
            .map_err(|err| format!("librqbit no pudo iniciar la sesión: {err}"))?;
        self.state = Some(TorrentSession {
            session: Arc::clone(&session),
            handles: HashMap::new(),
            speeds: HashMap::new(),
        });
        self.last_activity = Instant::now();
        Ok(session)
    }

    /// Adds a magnet link, bare infohash, `.torrent` path or `.torrent` URL.
    pub async fn add(&mut self, source: &str) -> Result<TorrentAddResult, String> {
        let source = source.trim();
        if source.is_empty() {
            return Err("fuente de torrent vacía".to_string());
        }
        let session = self.ensure_session().await?;
        let add = if source.starts_with("magnet:") || is_bare_info_hash(source) {
            AddTorrent::Url(Cow::Owned(source.to_string()))
        } else {
            let bytes = load_torrent_bytes(source).await?;
            AddTorrent::TorrentFileBytes(Bytes::from(bytes))
        };
        let opts = AddTorrentOptions {
            overwrite: true,
            output_folder: Some(self.output_dir.to_string_lossy().to_string()),
            ..Default::default()
        };
        let response = session
            .add_torrent(add, Some(opts))
            .await
            .map_err(|err| format!("librqbit rechazó el torrent: {err}"))?;
        let (key, handle) = match response {
            AddTorrentResponse::Added(id, handle)
            | AddTorrentResponse::AlreadyManaged(id, handle) => (id, handle),
            AddTorrentResponse::ListOnly(_) => {
                return Err("librqbit no devolvió un torrent manejable".to_string());
            }
        };
        let info_hash = handle.info_hash().as_string();
        let name = handle
            .name()
            .unwrap_or_else(|| format!("torrent-{}", &info_hash[..8.min(info_hash.len())]));
        if let Some(state) = self.state.as_mut() {
            state.handles.insert(key, Arc::clone(&handle));
            state.speeds.insert(key, (Instant::now(), 0, 0.0));
        }
        self.last_activity = Instant::now();
        if self.sequential {
            let session = Arc::clone(&session);
            let handle = Arc::clone(&handle);
            tokio::spawn(async move {
                run_sequential(session, handle).await;
            });
        }
        Ok(TorrentAddResult {
            key: key.to_string(),
            info_hash,
            name,
        })
    }

    fn handle_for(&self, key: &str) -> Option<(&TorrentSession, TorrentId, TorrentHandle)> {
        let session = self.state.as_ref()?;
        let id: TorrentId = key.parse().ok()?;
        let handle = session.handles.get(&id)?;
        Some((session, id, Arc::clone(handle)))
    }

    pub fn snapshot(&mut self, key: &str) -> Option<TorrentSnapshot> {
        let (_state, id, handle) = self.handle_for(key)?;
        let stats = handle.stats();
        let status = match stats.state {
            TorrentStatsState::Initializing { .. } => {
                if stats.finished {
                    "completed"
                } else {
                    "probing"
                }
            }
            TorrentStatsState::Live => {
                if stats.finished {
                    "completed"
                } else {
                    "downloading"
                }
            }
            TorrentStatsState::Paused => {
                if stats.finished {
                    "completed"
                } else {
                    "paused"
                }
            }
            TorrentStatsState::Error => "failed",
        }
        .to_string();
        let speed_bps = if let Some(session) = self.state.as_mut() {
            let now = Instant::now();
            let entry = session
                .speeds
                .entry(id)
                .or_insert((now, stats.progress_bytes, 0.0));
            let dt = now.duration_since(entry.0).as_secs_f64();
            if dt >= 0.1 {
                let delta = stats.progress_bytes.saturating_sub(entry.1) as f64 / dt;
                entry.2 = if entry.2 <= 0.0 {
                    delta
                } else {
                    entry.2 * 0.6 + delta * 0.4
                };
                entry.0 = now;
                entry.1 = stats.progress_bytes;
            }
            let _ = session;
            if status == "downloading" {
                entry.2.max(0.0).round() as u64
            } else {
                0
            }
        } else {
            0
        };
        let name = handle.name().unwrap_or_else(|| format!("torrent-{}", key));
        Some(TorrentSnapshot {
            key: key.to_string(),
            info_hash: handle.info_hash().as_string(),
            name,
            status,
            total_bytes: stats.total_bytes,
            downloaded_bytes: stats.progress_bytes,
            speed_bps,
            finished: stats.finished,
            error: stats.error,
        })
    }

    pub async fn pause(&mut self, key: &str) -> Result<(), String> {
        let (session, _, handle) = self.handle_for(key).ok_or("torrent no encontrado")?;
        session
            .session
            .pause(&handle)
            .await
            .map_err(|err| format!("no se pudo pausar el torrent: {err}"))?;
        self.last_activity = Instant::now();
        Ok(())
    }

    pub async fn resume(&mut self, key: &str) -> Result<(), String> {
        let (session, _, handle) = self.handle_for(key).ok_or("torrent no encontrado")?;
        session
            .session
            .unpause(&handle)
            .await
            .map_err(|err| format!("no se pudo reanudar el torrent: {err}"))?;
        self.last_activity = Instant::now();
        Ok(())
    }

    pub async fn remove(&mut self, key: &str, delete_files: bool) -> Result<(), String> {
        let Some(session) = self.state.as_mut() else {
            return Ok(());
        };
        let id: TorrentId = key.parse().map_err(|_| "torrent inválido")?;
        session.handles.remove(&id);
        session.speeds.remove(&id);
        session
            .session
            .delete(librqbit::api::TorrentIdOrHash::Id(id), delete_files)
            .await
            .map_err(|err| format!("no se pudo eliminar el torrent: {err}"))?;
        self.last_activity = Instant::now();
        Ok(())
    }

    /// Number of torrents that are still initializing or downloading.
    pub fn active_count(&mut self) -> usize {
        let Some(session) = self.state.as_ref() else {
            return 0;
        };
        session
            .handles
            .values()
            .filter(|handle| {
                let stats = handle.stats();
                !stats.finished
                    && matches!(
                        stats.state,
                        TorrentStatsState::Initializing { .. } | TorrentStatsState::Live
                    )
            })
            .count()
    }

    /// Stops the session when no torrent is active and the idle window passed.
    pub async fn shutdown_if_idle(&mut self, idle: Duration) -> bool {
        if self.state.is_none() {
            return false;
        }
        if self.last_activity.elapsed() < idle || self.active_count() > 0 {
            return false;
        }
        self.shutdown().await;
        true
    }

    /// Stops the librqbit session and releases sockets and DHT.
    pub async fn shutdown(&mut self) {
        if let Some(state) = self.state.take() {
            state.session.stop().await;
        }
    }
}

fn is_bare_info_hash(input: &str) -> bool {
    let trimmed = input.trim();
    (trimmed.len() == 40 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()))
        || (trimmed.len() == 32
            && trimmed
                .bytes()
                .all(|b| b.is_ascii_uppercase() || (b'2'..=b'7').contains(&b)))
}

async fn load_torrent_bytes(source: &str) -> Result<Vec<u8>, String> {
    if source.starts_with("http://") || source.starts_with("https://") {
        let client = crate::http_transport::build_client("UltraDownloadManager")
            .map_err(|err| format!("cliente HTTP para .torrent: {err}"))?;
        let outcome = crate::http_transport::send(
            &client,
            Method::GET,
            &crate::http_transport::Source::new(source),
            &crate::http_transport::plain_request_headers(),
        )
        .await
        .map_err(|err| format!("no se pudo descargar el .torrent: {err}"))?;
        if !outcome.response.status().is_success() {
            return Err(format!(
                "el servidor respondió HTTP {} al pedir el .torrent",
                outcome.response.status().as_u16()
            ));
        }
        let bytes = outcome
            .response
            .bytes()
            .await
            .map_err(|err| format!("error leyendo el .torrent: {err}"))?;
        if bytes.len() > 32 * 1024 * 1024 {
            return Err("el archivo .torrent es demasiado grande".to_string());
        }
        return Ok(bytes.to_vec());
    }
    let path = source.strip_prefix("file://").unwrap_or(source);
    let path = unescape_file_url(path);
    let meta = std::fs::metadata(&path)
        .map_err(|err| format!("no se encontró el archivo .torrent: {err}"))?;
    if meta.len() > 32 * 1024 * 1024 {
        return Err("el archivo .torrent es demasiado grande".to_string());
    }
    std::fs::read(&path).map_err(|err| format!("no se pudo leer el .torrent: {err}"))
}

fn unescape_file_url(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(value) = u8::from_str_radix(&path[i + 1..i + 3], 16) {
                out.push(value);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Optional sequential download: enables files in index order and waits for
/// each file to complete before enabling the next one.
async fn run_sequential(session: Arc<Session>, handle: TorrentHandle) {
    let lengths: Vec<u64> = loop {
        if let Ok(lengths) = handle.with_metadata(|meta| {
            meta.file_infos
                .iter()
                .map(|file| file.len)
                .collect::<Vec<u64>>()
        }) {
            break lengths;
        }
        let stats = handle.stats();
        if stats.finished || matches!(stats.state, TorrentStatsState::Error) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    if lengths.len() <= 1 {
        return;
    }
    for (index, &length) in lengths.iter().enumerate() {
        let enabled: HashSet<usize> = (0..=index).collect();
        if session.update_only_files(&handle, &enabled).await.is_err() {
            return;
        }
        loop {
            let stats = handle.stats();
            if stats.finished || matches!(stats.state, TorrentStatsState::Error) {
                return;
            }
            let have = stats.file_progress.get(index).copied().unwrap_or(0);
            if have >= length {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn engine_is_lazy_until_first_torrent() {
        let tmp = tempfile::tempdir().unwrap();
        let mut engine = TorrentEngine::new(tmp.path().join("torrents"));
        assert!(!engine.is_active());
        assert_eq!(engine.tracked_torrents(), 0);
        assert!(!engine.shutdown_if_idle(Duration::ZERO).await);
        engine.shutdown().await;
        assert!(!engine.is_active());
        assert!(!tmp.path().join("torrents").exists());
    }

    #[tokio::test]
    async fn librqbit_session_initializes_and_stops_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        let opts = SessionOptions {
            dht: None,
            listen: None,
            persistence: None,
            disable_local_service_discovery: true,
            ..Default::default()
        };
        let session = Session::new_with_opts(tmp.path().to_path_buf(), opts)
            .await
            .expect("librqbit debe iniciar sin sockets externos");
        session.stop().await;
    }

    #[tokio::test]
    async fn invalid_magnet_fails_and_session_can_be_released() {
        let tmp = tempfile::tempdir().unwrap();
        let mut engine = TorrentEngine::new(tmp.path().join("out"));
        let err = engine.add("magnet:?xt=urn:btih:xyz").await.unwrap_err();
        assert!(!err.is_empty());
        engine.shutdown().await;
        assert!(!engine.is_active());
    }

    #[tokio::test]
    async fn rejects_missing_torrent_file_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        let mut engine = TorrentEngine::new(tmp.path().join("out"));
        let err = engine
            .add(&format!("{}/missing.torrent", tmp.path().display()))
            .await
            .unwrap_err();
        assert!(err.contains(".torrent"));
        engine.shutdown().await;
    }
}
