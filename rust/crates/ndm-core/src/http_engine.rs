//! Dynamic HTTP/HTTPS download engine (100% Rust).
//!
//! - Half-open ranges `[start, end)` everywhere; `bytes=start-(end-1)` is only
//!   built when sending the `Range` header.
//! - Work-stealing: an idle/finished worker splits the largest owned segment
//!   with `remaining >= 2 * min_split_size` and takes the upper half. Zero
//!   overlap and zero gaps.
//! - AIMD concurrency: dynamic goal that grows while throughput improves and
//!   halves on `429`/`503`, honoring `Retry-After` plus jittered backoff.
//! - Strict resume with `If-Range` (strong ETag or Last-Modified only) and
//!   exact `206` + `Content-Range` validation.
//! - `401`/`403`/`410` mid-download becomes `ExpiredLink`, keeps `.udmpart`
//!   and the bitmap in SQLite WAL, and `refresh_source()` revalidates and
//!   resumes only the missing ranges.
//! - Mirror Racing: probes mirrors, rejects incompatible ones (size or strong
//!   ETag mismatch) and prefers the fastest by EMA throughput.
//! - Fallback to a single stream when ranges or length are not available.

use crate::auto_tune::{self, TuningConfig};
use crate::disk_io::{self, DiskWriter};
use crate::events::{
    DownloadEvent, DownloadStatus, EventEmitter, ProgressSnapshot, SegmentProgress,
};
use crate::http_transport::{self, HttpOutcome, ProbeInfo, Source, TransportError};
use crate::models::Task;
use crate::sanitize::sanitize_filename;
use crate::scheduler::{RateLimiter, TokenBucket};
use crate::storage::{self, Checkpoint, StoredSegment};
use bytes::Bytes;
use futures_util::StreamExt;
use reqwest::header::{HeaderMap, CONTENT_RANGE};
use reqwest::{Client, Method, StatusCode};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc, watch, Mutex, Notify};

pub const DEFAULT_MIN_SPLIT_SIZE: u64 = 256 * 1024;
pub const DEFAULT_MAX_CONNECTIONS: usize = 16;
const MAX_SEGMENT_ATTEMPTS: u32 = 16;
const AIMD_TICK: Duration = Duration::from_millis(300);
const RETRY_AFTER_CAP: Duration = Duration::from_secs(30);

type StdLock<T> = StdMutex<T>;

fn std_lock<T>(lock: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    Paused,
    HtmlPageNotDirectFile {
        final_url: String,
    },
    ExpiredLink {
        url: String,
    },
    SourceChanged {
        url: String,
    },
    ChecksumMismatch {
        expected_sha256: String,
        actual_sha256: String,
    },
    InsufficientSpace {
        needed: u64,
        available: u64,
    },
    NoCheckpoint,
    Http {
        status: u16,
        url: String,
    },
    Transport(String),
    Io(String),
    Storage(String),
    Internal(String),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EngineError::Paused => write!(f, "descarga pausada"),
            EngineError::HtmlPageNotDirectFile { final_url } => write!(
                f,
                "la URL devuelve una página HTML, no un archivo directo: {final_url}"
            ),
            EngineError::ExpiredLink { url } => {
                write!(f, "el enlace expiró o fue rechazado: {url}")
            }
            EngineError::SourceChanged { url } => write!(
                f,
                "el archivo remoto cambió (tamaño o validador distinto): {url}"
            ),
            EngineError::ChecksumMismatch {
                expected_sha256,
                actual_sha256,
            } => write!(
                f,
                "SHA-256 no coincide: esperado {expected_sha256}, obtenido {actual_sha256}"
            ),
            EngineError::InsufficientSpace { needed, available } => write!(
                f,
                "espacio insuficiente: se necesitan {needed} bytes y hay {available} disponibles"
            ),
            EngineError::NoCheckpoint => {
                write!(f, "no hay un punto de control guardado para reanudar")
            }
            EngineError::Http { status, url } => write!(f, "HTTP {status} en {url}"),
            EngineError::Transport(message) => write!(f, "{message}"),
            EngineError::Io(message) => write!(f, "error de disco: {message}"),
            EngineError::Storage(message) => write!(f, "error de SQLite: {message}"),
            EngineError::Internal(message) => write!(f, "error interno: {message}"),
        }
    }
}

impl std::error::Error for EngineError {}

impl EngineError {
    pub fn status(&self) -> &'static str {
        status_for_error(self).as_str()
    }

    pub fn is_expired_link(&self) -> bool {
        matches!(self, EngineError::ExpiredLink { .. })
    }
}

fn status_for_error(error: &EngineError) -> DownloadStatus {
    match error {
        EngineError::Paused => DownloadStatus::Paused,
        EngineError::ExpiredLink { .. } => DownloadStatus::ExpiredLink,
        _ => DownloadStatus::Failed,
    }
}

fn map_disk_error(err: disk_io::DiskIoError) -> EngineError {
    match err {
        disk_io::DiskIoError::Io(io) => EngineError::Io(io.to_string()),
        disk_io::DiskIoError::NotEnoughSpace { needed, available } => {
            EngineError::InsufficientSpace { needed, available }
        }
    }
}

fn map_transport_error(err: TransportError) -> EngineError {
    match &err {
        TransportError::HtmlPageNotDirectFile { final_url } => EngineError::HtmlPageNotDirectFile {
            final_url: final_url.clone(),
        },
        TransportError::Http { url, .. } if err.is_expired_link() => {
            EngineError::ExpiredLink { url: url.clone() }
        }
        _ => EngineError::Transport(err.to_string()),
    }
}

/// Options for one download run.
#[derive(Clone)]
pub struct DownloadOptions {
    pub task_id: String,
    pub dest_dir: PathBuf,
    /// Explicit filename override (sanitized). Otherwise Content-Disposition or
    /// the URL path is used.
    pub filename: Option<String>,
    /// Optional override of the maximum number of connections.
    pub connections: Option<usize>,
    pub max_connections: usize,
    /// Manual speed limit for this task. `0` = unlimited.
    pub speed_limit_bps: u64,
    /// Optional expected SHA-256 (hex) to verify before the final rename.
    pub expected_sha256: Option<String>,
    /// Additional mirror URLs to race against the primary source.
    pub mirrors: Vec<Source>,
    pub min_split_size: u64,
    pub tuning: Option<TuningConfig>,
    pub stall_timeout: Duration,
    pub checkpoint_interval: Duration,
    pub events: Option<mpsc::UnboundedSender<DownloadEvent>>,
    pub global_limiter: Option<Arc<TokenBucket>>,
    pub db_path: Option<PathBuf>,
    pub resume: bool,
    /// Extra request headers (cookies, referer, authorization, ...), applied
    /// to the probe and to every data request.
    pub request_headers: Vec<(String, String)>,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            task_id: "download".to_string(),
            dest_dir: crate::paths::download_dir(),
            filename: None,
            connections: None,
            max_connections: DEFAULT_MAX_CONNECTIONS,
            speed_limit_bps: 0,
            expected_sha256: None,
            mirrors: Vec::new(),
            min_split_size: DEFAULT_MIN_SPLIT_SIZE,
            tuning: None,
            stall_timeout: Duration::from_secs(30),
            checkpoint_interval: Duration::from_millis(1000),
            events: None,
            global_limiter: None,
            db_path: None,
            resume: true,
            request_headers: Vec::new(),
        }
    }
}

impl DownloadOptions {
    pub fn new(task_id: impl Into<String>, dest_dir: impl Into<PathBuf>) -> Self {
        Self {
            task_id: task_id.into(),
            dest_dir: dest_dir.into(),
            ..Self::default()
        }
    }

    fn effective_max_connections(&self) -> usize {
        self.connections
            .unwrap_or(self.max_connections)
            .clamp(1, 64)
    }
}

/// Removes a reserved empty destination file on drop unless disarmed.
struct ReservedPathGuard {
    path: Option<PathBuf>,
}

impl ReservedPathGuard {
    fn new(path: Option<PathBuf>) -> Self {
        Self { path }
    }

    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for ReservedPathGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Handle to pause a running engine from outside.
#[derive(Clone)]
pub struct EngineControl {
    tx: watch::Sender<bool>,
}

impl EngineControl {
    pub fn pause(&self) {
        let _ = self.tx.send(true);
    }

    pub fn resume(&self) {
        let _ = self.tx.send(false);
    }

    pub fn is_paused(&self) -> bool {
        *self.tx.borrow()
    }
}

/// Summary of a completed download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadResult {
    pub task_id: String,
    pub path: PathBuf,
    pub filename: String,
    pub total_bytes: u64,
    /// Bytes downloaded from the network in this run.
    pub bytes_fetched: u64,
    /// Bytes already present from a previous run.
    pub resumed_from_bytes: u64,
    pub blake3: String,
    pub sha256: Option<String>,
    pub single_stream: bool,
    pub connections_peak: usize,
    pub splits: u64,
    pub retries: u64,
    pub aimd_reductions: u64,
    pub bytes_by_mirror: Vec<(String, u64)>,
    pub rejected_mirrors: Vec<String>,
    pub elapsed_ms: u64,
    pub segments: Vec<SegmentProgress>,
}

/// The HTTP/HTTPS download engine.
pub struct HttpEngine {
    client: Client,
    source: Source,
    options: DownloadOptions,
    control: EngineControl,
    stop_rx: watch::Receiver<bool>,
    refreshing: bool,
}

impl HttpEngine {
    pub fn new(source: Source, options: DownloadOptions) -> Result<Self, EngineError> {
        let user_agent = format!("NexusDownloadManager/{}", env!("CARGO_PKG_VERSION"));
        let client = http_transport::build_client(&user_agent).map_err(map_transport_error)?;
        let (stop_tx, stop_rx) = watch::channel(false);
        Ok(Self {
            client,
            source,
            options,
            control: EngineControl { tx: stop_tx },
            stop_rx,
            refreshing: false,
        })
    }

    pub fn control(&self) -> EngineControl {
        self.control.clone()
    }

    pub fn is_paused(&self) -> bool {
        self.control.is_paused()
    }

    /// Runs the download. Returns `Err(EngineError::Paused)`,
    /// `Err(EngineError::ExpiredLink { .. })` or another typed error on failure.
    pub async fn run(&mut self) -> Result<DownloadResult, EngineError> {
        self.download(false).await
    }

    /// Replaces the source after an expired link and resumes only the missing
    /// ranges. It revalidates size and validator first; a different file is
    /// rejected without touching `.udmpart`.
    pub async fn refresh_source(&mut self, source: Source) -> Result<DownloadResult, EngineError> {
        self.source = source;
        self.refreshing = true;
        let result = self.download(true).await;
        self.refreshing = false;
        result
    }

    async fn download(&mut self, refresh: bool) -> Result<DownloadResult, EngineError> {
        let started = Instant::now();
        let opts = self.options.clone();
        if opts.dest_dir.as_os_str().is_empty() {
            return Err(EngineError::Io("carpeta de destino vacía".to_string()));
        }
        std::fs::create_dir_all(&opts.dest_dir).map_err(|err| EngineError::Io(err.to_string()))?;

        let mut emitter = EventEmitter::new(&opts.task_id, "", opts.events.clone());
        emitter.force_emit(ProgressSnapshot {
            status: DownloadStatus::Probing,
            downloaded_bytes: 0,
            total_bytes: 0,
            active_connections: 0,
            segments: Vec::new(),
            error: None,
        });

        let extra_headers = http_transport::headers_from_pairs(&opts.request_headers);
        let probe =
            match http_transport::probe_with_headers(&self.client, &self.source, &extra_headers)
                .await
            {
                Ok(info) => info,
                Err(err) => {
                    let mapped = map_transport_error(err);
                    emitter.force_emit(ProgressSnapshot {
                        status: status_for_error(&mapped),
                        downloaded_bytes: 0,
                        total_bytes: 0,
                        active_connections: 0,
                        segments: Vec::new(),
                        error: Some(mapped.to_string()),
                    });
                    return Err(mapped);
                }
            };
        emitter.set_filename(&probe.filename);

        let max_connections = opts.effective_max_connections();
        let tuning = opts
            .tuning
            .clone()
            .unwrap_or_else(|| auto_tune::tune(&auto_tune::detect_for_path(&opts.dest_dir)));
        let min_split = opts.min_split_size.max(1);
        let segmented = probe.accept_ranges && probe.total_size.is_some_and(|total| total > 0);
        let total = probe.total_size.unwrap_or(0);

        let existing_cp = if opts.resume {
            self.load_checkpoint().await?
        } else {
            None
        };

        let filename = opts
            .filename
            .as_deref()
            .map(sanitize_filename)
            .unwrap_or_else(|| probe.filename.clone());
        emitter.set_filename(&filename);

        let final_path: PathBuf;
        let part_path: PathBuf;
        let mut fresh = true;
        let mut loaded_segments: Vec<StoredSegment> = Vec::new();
        let mut resumed_from = 0u64;
        let mut validator = probe.if_range_validator();

        if let Some(cp) = &existing_cp {
            let usable = !cp.single_stream
                && Path::new(&cp.part_path).exists()
                && !cp.segments.is_empty()
                && cp
                    .segments
                    .iter()
                    .map(|seg| seg.end.saturating_sub(seg.start))
                    .sum::<u64>()
                    == total
                && segmented;
            if usable {
                match validate_checkpoint(cp, &probe) {
                    Ok(()) => {
                        fresh = false;
                        loaded_segments = cp.segments.clone();
                        resumed_from = loaded_segments
                            .iter()
                            .map(|seg| {
                                seg.cursor
                                    .saturating_sub(seg.start)
                                    .min(seg.end - seg.start)
                            })
                            .sum();
                        emitter.set_filename(&cp.filename);
                        final_path = Path::new(&cp.dest_dir).join(&cp.filename);
                        part_path = PathBuf::from(&cp.part_path);
                        validator = cp
                            .etag
                            .clone()
                            .or_else(|| cp.last_modified.clone())
                            .or_else(|| probe.if_range_validator());
                    }
                    Err(err) => {
                        if refresh {
                            emitter.force_emit(ProgressSnapshot {
                                status: status_for_error(&err),
                                downloaded_bytes: 0,
                                total_bytes: total,
                                active_connections: 0,
                                segments: Vec::new(),
                                error: Some(err.to_string()),
                            });
                            return Err(err);
                        }
                        // Resource changed at start: clean restart on the same part.
                        fresh = true;
                        final_path = Path::new(&cp.dest_dir).join(&cp.filename);
                        part_path = PathBuf::from(&cp.part_path);
                    }
                }
            } else if refresh {
                return Err(EngineError::NoCheckpoint);
            } else {
                final_path = Path::new(&cp.dest_dir).join(&cp.filename);
                part_path = PathBuf::from(&cp.part_path);
            }
        } else {
            if refresh {
                return Err(EngineError::NoCheckpoint);
            }
            final_path = disk_io::unique_dest_path(&opts.dest_dir, &filename);
            part_path = disk_io::part_path_for(&final_path);
        }

        // Remove the empty placeholder made by `unique_dest_path` if the
        // download does not finish, so failures never leave a 0-byte file.
        let mut reserved =
            ReservedPathGuard::new(existing_cp.is_none().then(|| final_path.clone()));

        let result = if segmented {
            let segments: Vec<Segment> = if fresh {
                build_segments(total, max_connections, min_split)
                    .into_iter()
                    .map(Segment::new)
                    .collect()
            } else {
                loaded_segments
                    .iter()
                    .map(|seg| Segment {
                        start: seg.start,
                        end: seg.end,
                        cursor: seg.cursor,
                        owner: None,
                        failed_attempts: 0,
                    })
                    .collect()
            };

            let (mirrors, rejected) = self.probe_mirrors(&probe).await;

            self.run_segmented(SegmentedRun {
                emitter,
                final_path,
                part_path,
                filename,
                probe,
                total,
                tuning,
                segments,
                fresh,
                resumed_from,
                validator,
                mirrors,
                rejected_mirrors: rejected,
                max_connections,
                min_split,
                started,
            })
            .await
        } else {
            // Single-stream fallback: reuse the destination and part path that
            // were already resolved (and reserved) above.
            self.run_single_stream(
                emitter, probe, filename, final_path, part_path, tuning, started,
            )
            .await
        };
        if result.is_ok() {
            reserved.disarm();
        }
        result
    }

    async fn probe_mirrors(&self, primary: &ProbeInfo) -> (Vec<MirrorRuntime>, Vec<String>) {
        let mut mirrors = vec![MirrorRuntime::new(
            self.source.clone(),
            primary.clone(),
            true,
        )];
        let mut rejected = Vec::new();
        if self.options.mirrors.is_empty() {
            return (mirrors, rejected);
        }

        let futures: Vec<_> = self
            .options
            .mirrors
            .iter()
            .cloned()
            .map(|source| {
                let client = self.client.clone();
                let label = source.redacted_url();
                async move {
                    let result = http_transport::probe(&client, &source).await;
                    (source, label, result)
                }
            })
            .collect();
        for (source, label, result) in futures_util::future::join_all(futures).await {
            match result {
                Ok(info) => match mirrors_compatible(primary, &info) {
                    Ok(()) => mirrors.push(MirrorRuntime::new(source, info, true)),
                    Err(reason) => rejected.push(format!("{label}: {reason}")),
                },
                Err(err) => rejected.push(format!("{label}: {err}")),
            }
        }
        (mirrors, rejected)
    }

    async fn run_segmented(&self, run: SegmentedRun) -> Result<DownloadResult, EngineError> {
        let SegmentedRun {
            emitter,
            final_path,
            part_path,
            filename,
            probe,
            total,
            tuning,
            segments,
            fresh,
            resumed_from,
            validator,
            mirrors,
            rejected_mirrors,
            max_connections,
            min_split,
            started,
        } = run;

        disk_io::ensure_free_space(&self.options.dest_dir, total.saturating_sub(resumed_from))
            .map_err(map_disk_error)?;

        let writer = Arc::new(
            DiskWriter::open(
                &part_path,
                &tuning,
                fresh,
                if fresh { Some(total) } else { None },
            )
            .map_err(|err| EngineError::Io(err.to_string()))?,
        );
        let limiter = RateLimiter::new(
            self.options.global_limiter.clone(),
            self.options.speed_limit_bps,
        );

        let initial_goal = max_connections.clamp(1, 2);
        let shared = Arc::new(RunShared {
            segments: Mutex::new(segments),
            stop_rx: self.stop_rx.clone(),
            fatal: StdLock::new(None),
            aimd: Arc::new(Aimd::new(initial_goal, max_connections)),
            mirrors,
            bytes_fetched: AtomicU64::new(0),
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            splits: AtomicU64::new(0),
            retries: AtomicU64::new(0),
            limiter,
            total,
            min_split,
            validator,
            events: StdLock::new(emitter),
            work_notify: Notify::new(),
            stall_timeout: self.options.stall_timeout,
            extra_headers: http_transport::headers_from_pairs(&self.options.request_headers),
        });

        let meta = CkptMeta {
            db_path: self.options.db_path.clone(),
            task_id: self.options.task_id.clone(),
            url: self.source.url.clone(),
            final_url: probe.final_url.clone(),
            filename: filename.clone(),
            dest_dir: self.options.dest_dir.to_string_lossy().to_string(),
            part_path: part_path.to_string_lossy().to_string(),
            total_bytes: total,
            etag: probe.strong_etag.clone(),
            last_modified: probe.last_modified.clone(),
            content_type: probe.content_type.clone(),
        };

        shared.maybe_emit_progress(true).await;

        let ckpt_stop_tx = watch::channel(false).0;
        let mut ckpt_stop_rx = ckpt_stop_tx.subscribe();
        let ckpt_handle = {
            let shared = Arc::clone(&shared);
            let writer = Arc::clone(&writer);
            let meta = meta.clone();
            let interval = self
                .options
                .checkpoint_interval
                .max(Duration::from_millis(50));
            tokio::spawn(async move {
                let mut ticker = tokio::time::interval(interval);
                ticker.tick().await;
                loop {
                    tokio::select! {
                        _ = ticker.tick() => {
                            let _ = write_checkpoint(&meta, &shared, &writer, "downloading").await;
                        }
                        _ = ckpt_stop_rx.changed() => break,
                    }
                }
            })
        };

        let aimd_stop_tx = watch::channel(false).0;
        let mut aimd_stop_rx = aimd_stop_tx.subscribe();
        let aimd_handle = {
            let shared = Arc::clone(&shared);
            tokio::spawn(async move {
                let mut ticker = tokio::time::interval(AIMD_TICK);
                ticker.tick().await;
                let mut prev_rate = 0.0f64;
                let mut prev_bytes = 0u64;
                loop {
                    tokio::select! {
                        _ = ticker.tick() => {
                            let now_bytes = shared.bytes_fetched.load(Ordering::Relaxed);
                            let delta =
                                now_bytes.saturating_sub(prev_bytes) as f64 / AIMD_TICK.as_secs_f64();
                            prev_bytes = now_bytes;
                            if prev_rate > 0.0 && delta > prev_rate * 1.02 {
                                shared.aimd.increase();
                            }
                            prev_rate = if prev_rate <= 0.0 {
                                delta
                            } else {
                                prev_rate * 0.5 + delta * 0.5
                            };
                        }
                        _ = aimd_stop_rx.changed() => break,
                    }
                }
            })
        };

        let mut handles = Vec::with_capacity(max_connections);
        for worker_id in 0..max_connections {
            let shared = Arc::clone(&shared);
            let client = self.client.clone();
            let writer = Arc::clone(&writer);
            handles.push(tokio::spawn(async move {
                worker_loop(worker_id, shared, client, writer).await;
            }));
        }
        for handle in handles {
            let _ = handle.await;
        }

        let _ = ckpt_stop_tx.send(true);
        let _ = aimd_stop_tx.send(true);
        let _ = ckpt_handle.await;
        let _ = aimd_handle.await;

        let fatal = shared.fatal_error();
        let paused = *shared.stop_rx.borrow();
        let (downloaded, segment_progress) = shared.progress_snapshot().await;

        if let Some(err) = fatal {
            let status = status_for_error(&err);
            if matches!(err, EngineError::ExpiredLink { .. }) {
                let _ = write_checkpoint(&meta, &shared, &writer, "expired_link").await;
            } else {
                let _ = writer.barrier().await;
            }
            let _ = shared
                .emit_state(status, downloaded, segment_progress, Some(err.to_string()))
                .await;
            shutdown_writer(writer).await;
            return Err(err);
        }
        if paused {
            write_checkpoint(&meta, &shared, &writer, "paused").await?;
            let _ = shared
                .emit_state(DownloadStatus::Paused, downloaded, segment_progress, None)
                .await;
            shutdown_writer(writer).await;
            return Err(EngineError::Paused);
        }

        writer
            .sync()
            .await
            .map_err(|e| EngineError::Io(e.to_string()))?;
        shutdown_writer(writer).await;

        if downloaded != total {
            return Err(EngineError::Internal(format!(
                "descarga incompleta: {downloaded} de {total} bytes"
            )));
        }

        self.finalize_hash(
            &shared,
            &part_path,
            &final_path,
            &filename,
            total,
            started,
            false,
            resumed_from,
            &rejected_mirrors,
            self.options.expected_sha256.clone(),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn finalize_hash(
        &self,
        shared: &Arc<RunShared>,
        part_path: &Path,
        final_path: &Path,
        filename: &str,
        total: u64,
        started: Instant,
        single_stream: bool,
        resumed_from: u64,
        rejected_mirrors: &[String],
        expected_sha256: Option<String>,
    ) -> Result<DownloadResult, EngineError> {
        shared
            .emit_state(DownloadStatus::Verifying, total, Vec::new(), None)
            .await;
        let parsed_expected = expected_sha256
            .as_deref()
            .and_then(disk_io::parse_expected_checksum);
        let need_md5 = parsed_expected
            .as_ref()
            .map(|e| e.kind == disk_io::ChecksumKind::Md5)
            .unwrap_or(false);
        let hash_path = part_path.to_path_buf();
        let hashes =
            tokio::task::spawn_blocking(move || disk_io::hash_file_all(&hash_path, true, need_md5))
                .await
                .map_err(|err| EngineError::Io(err.to_string()))?
                .map_err(|err| EngineError::Io(err.to_string()))?;

        if let Some(expected) = expected_sha256 {
            let trimmed = expected.trim();
            if !trimmed.is_empty() {
                if let Some(spec) = parsed_expected {
                    if let Err((_algo, actual)) = hashes.verify(&spec) {
                        let err = EngineError::ChecksumMismatch {
                            expected_sha256: spec.hex,
                            actual_sha256: actual,
                        };
                        let _ = shared
                            .emit_state(
                                DownloadStatus::Failed,
                                total,
                                Vec::new(),
                                Some(err.to_string()),
                            )
                            .await;
                        return Err(err);
                    }
                } else {
                    let actual = hashes.sha256.clone().unwrap_or_default();
                    let err = EngineError::ChecksumMismatch {
                        expected_sha256: trimmed.to_ascii_lowercase(),
                        actual_sha256: actual,
                    };
                    let _ = shared
                        .emit_state(
                            DownloadStatus::Failed,
                            total,
                            Vec::new(),
                            Some(err.to_string()),
                        )
                        .await;
                    return Err(err);
                }
            }
        }

        disk_io::finalize_part(part_path, final_path)
            .map_err(|err| EngineError::Io(err.to_string()))?;

        // Mark the task completed in SQLite (best effort if no DB is set).
        if let Some(db) = self.options.db_path.clone() {
            let task = Task {
                id: self.options.task_id.clone(),
                url: self.source.url.clone(),
                filename: filename.to_string(),
                dest_dir: self.options.dest_dir.to_string_lossy().to_string(),
                status: "completed".to_string(),
                total_bytes: total,
                downloaded_bytes: hashes.bytes,
            };
            let task_id = self.options.task_id.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let conn = storage::open_db(&db).ok()?;
                storage::upsert_task(&conn, &task).ok()?;
                storage::delete_checkpoint(&conn, &task_id).ok()
            })
            .await;
        }

        let bytes_by_mirror: Vec<(String, u64)> = shared
            .mirrors
            .iter()
            .filter(|mirror| mirror.allowed)
            .map(|mirror| {
                (
                    mirror.source.redacted_url(),
                    mirror.bytes.load(Ordering::Relaxed),
                )
            })
            .collect();
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let connections_peak = shared.peak.load(Ordering::Relaxed);
        let splits = shared.splits.load(Ordering::Relaxed);
        let retries = shared.retries.load(Ordering::Relaxed);
        let aimd_reductions = shared.aimd.reductions.load(Ordering::Relaxed);
        let bytes_fetched = shared.bytes_fetched.load(Ordering::Relaxed);
        let segments = shared.progress_snapshot().await.1;

        let _ = shared
            .emit_state(DownloadStatus::Completed, total, segments.clone(), None)
            .await;

        Ok(DownloadResult {
            task_id: self.options.task_id.clone(),
            path: final_path.to_path_buf(),
            filename: filename.to_string(),
            total_bytes: total,
            bytes_fetched,
            resumed_from_bytes: resumed_from,
            blake3: hashes.blake3,
            sha256: hashes.sha256,
            single_stream,
            connections_peak,
            splits,
            retries,
            aimd_reductions,
            bytes_by_mirror,
            rejected_mirrors: rejected_mirrors.to_vec(),
            elapsed_ms,
            segments,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_single_stream(
        &self,
        mut emitter: EventEmitter,
        probe: ProbeInfo,
        filename: String,
        final_path: PathBuf,
        part_path: PathBuf,
        tuning: TuningConfig,
        started: Instant,
    ) -> Result<DownloadResult, EngineError> {
        let total = probe.total_size;
        if let Some(size) = total {
            disk_io::ensure_free_space(&self.options.dest_dir, size).map_err(map_disk_error)?;
        }
        let limiter = RateLimiter::new(
            self.options.global_limiter.clone(),
            self.options.speed_limit_bps,
        );
        let mut stop = self.stop_rx.clone();
        let mut bytes_fetched = 0u64;
        let mut retries = 0u64;
        let mut attempts = 0u32;

        let cursor;
        loop {
            if *stop.borrow() {
                self.save_single_checkpoint(
                    &probe,
                    &filename,
                    &part_path,
                    &final_path,
                    0,
                    "paused",
                )
                .await?;
                emitter.force_emit(ProgressSnapshot {
                    status: DownloadStatus::Paused,
                    downloaded_bytes: 0,
                    total_bytes: total.unwrap_or(0),
                    active_connections: 0,
                    segments: Vec::new(),
                    error: None,
                });
                return Err(EngineError::Paused);
            }

            // Single-stream downloads always restart from byte 0 on retry/pause:
            // their checkpoints are not reused (single_stream=true is ignored by
            // the resume path), so truncating here keeps disk and cursor in sync.
            let writer = DiskWriter::open(&part_path, &tuning, true, total)
                .map_err(|err| EngineError::Io(err.to_string()))?;
            let outcome = self
                .single_attempt(&writer, &limiter, total, &mut stop, &mut emitter, &filename)
                .await;

            match outcome {
                SingleAttempt::Done(downloaded) => {
                    bytes_fetched += downloaded;
                    writer
                        .sync()
                        .await
                        .map_err(|e| EngineError::Io(e.to_string()))?;
                    writer
                        .shutdown()
                        .await
                        .map_err(|e| EngineError::Io(e.to_string()))?;
                    cursor = downloaded;
                    break;
                }
                SingleAttempt::Paused(downloaded) => {
                    writer
                        .barrier()
                        .await
                        .map_err(|e| EngineError::Io(e.to_string()))?;
                    let _ = writer.shutdown().await;
                    self.save_single_checkpoint(
                        &probe,
                        &filename,
                        &part_path,
                        &final_path,
                        downloaded,
                        "paused",
                    )
                    .await?;
                    emitter.force_emit(ProgressSnapshot {
                        status: DownloadStatus::Paused,
                        downloaded_bytes: downloaded,
                        total_bytes: total.unwrap_or(downloaded),
                        active_connections: 0,
                        segments: vec![SegmentProgress {
                            start: 0,
                            end: total.unwrap_or(downloaded),
                            downloaded,
                        }],
                        error: None,
                    });
                    return Err(EngineError::Paused);
                }
                SingleAttempt::Fatal(err, downloaded) => {
                    let _ = writer.shutdown().await;
                    emitter.force_emit(ProgressSnapshot {
                        status: status_for_error(&err),
                        downloaded_bytes: downloaded,
                        total_bytes: total.unwrap_or(downloaded),
                        active_connections: 0,
                        segments: Vec::new(),
                        error: Some(err.to_string()),
                    });
                    return Err(err);
                }
                SingleAttempt::Retry(delay, err, downloaded) => {
                    bytes_fetched += downloaded;
                    let _ = writer.shutdown().await;
                    retries += 1;
                    attempts += 1;
                    if attempts > 6 {
                        emitter.force_emit(ProgressSnapshot {
                            status: DownloadStatus::Failed,
                            downloaded_bytes: 0,
                            total_bytes: total.unwrap_or(0),
                            active_connections: 0,
                            segments: Vec::new(),
                            error: Some(err.to_string()),
                        });
                        return Err(err);
                    }
                    tokio::select! {
                        _ = tokio::time::sleep(delay) => {}
                        changed = stop.changed() => {
                            if changed.is_err() || *stop.borrow() {
                                self.save_single_checkpoint(
                                    &probe,
                                    &filename,
                                    &part_path,
                                    &final_path,
                                    0,
                                    "paused",
                                )
                                .await?;
                                return Err(EngineError::Paused);
                            }
                        }
                    }
                }
            }
        }

        let total_bytes = total.unwrap_or(cursor);
        let shared = Arc::new(RunShared {
            segments: Mutex::new(Vec::new()),
            stop_rx: self.stop_rx.clone(),
            fatal: StdLock::new(None),
            aimd: Arc::new(Aimd::new(1, 1)),
            mirrors: Vec::new(),
            bytes_fetched: AtomicU64::new(bytes_fetched),
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(1),
            splits: AtomicU64::new(0),
            retries: AtomicU64::new(retries),
            limiter: RateLimiter::new(None, 0),
            total: total_bytes,
            min_split: 0,
            validator: None,
            events: StdLock::new(emitter),
            work_notify: Notify::new(),
            stall_timeout: self.options.stall_timeout,
            extra_headers: http_transport::headers_from_pairs(&self.options.request_headers),
        });

        let mut result = self
            .finalize_hash(
                &shared,
                &part_path,
                &final_path,
                &filename,
                total_bytes,
                started,
                true,
                0,
                &[],
                self.options.expected_sha256.clone(),
            )
            .await?;
        result.total_bytes = total_bytes;
        result.bytes_fetched = bytes_fetched;
        result.retries = retries;
        Ok(result)
    }

    async fn single_attempt(
        &self,
        writer: &DiskWriter,
        limiter: &RateLimiter,
        total: Option<u64>,
        stop: &mut watch::Receiver<bool>,
        emitter: &mut EventEmitter,
        _filename: &str,
    ) -> SingleAttempt {
        enum Next {
            Item(Option<Result<Bytes, reqwest::Error>>),
            Stalled,
            Stopped,
        }

        let mut headers = http_transport::plain_request_headers();
        for (name, value) in
            http_transport::headers_from_pairs(&self.options.request_headers).iter()
        {
            headers.insert(name.clone(), value.clone());
        }
        let send = http_transport::send(&self.client, Method::GET, &self.source, &headers);
        tokio::pin!(send);
        let outcome: Result<HttpOutcome, TransportError> = loop {
            tokio::select! {
                biased;
                res = &mut send => break res,
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        return SingleAttempt::Paused(0);
                    }
                }
            }
        };

        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(err) => {
                let mapped = map_transport_error(err);
                return match &mapped {
                    EngineError::ExpiredLink { .. } | EngineError::HtmlPageNotDirectFile { .. } => {
                        SingleAttempt::Fatal(mapped, 0)
                    }
                    _ => SingleAttempt::Retry(backoff_delay(1), mapped, 0),
                };
            }
        };

        let response = &outcome.response;
        let status = response.status();
        if let Some(content_type) = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
        {
            if http_transport::is_html_content_type(content_type) {
                return SingleAttempt::Fatal(
                    EngineError::HtmlPageNotDirectFile {
                        final_url: outcome.final_url.to_string(),
                    },
                    0,
                );
            }
        }
        if status == StatusCode::UNAUTHORIZED
            || status == StatusCode::FORBIDDEN
            || status == StatusCode::GONE
        {
            return SingleAttempt::Fatal(
                EngineError::ExpiredLink {
                    url: self.source.redacted_url(),
                },
                0,
            );
        }
        if status == StatusCode::TOO_MANY_REQUESTS || status == StatusCode::SERVICE_UNAVAILABLE {
            let delay = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(http_transport::parse_retry_after)
                .map(|d| d.min(RETRY_AFTER_CAP))
                .unwrap_or_else(|| backoff_delay(1));
            return SingleAttempt::Retry(
                delay,
                EngineError::Http {
                    status: status.as_u16(),
                    url: self.source.redacted_url(),
                },
                0,
            );
        }
        if !status.is_success() {
            return SingleAttempt::Retry(
                backoff_delay(1),
                EngineError::Http {
                    status: status.as_u16(),
                    url: self.source.redacted_url(),
                },
                0,
            );
        }

        let _ = response;
        let mut stream = outcome.response.bytes_stream();
        let mut cursor = 0u64;
        let stall_timeout = self.options.stall_timeout;
        loop {
            let next = tokio::select! {
                biased;
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        Next::Stopped
                    } else {
                        continue;
                    }
                }
                _ = tokio::time::sleep(stall_timeout) => Next::Stalled,
                item = stream.next() => Next::Item(item),
            };
            match next {
                Next::Stopped => return SingleAttempt::Paused(cursor),
                Next::Stalled => {
                    drop(stream);
                    return SingleAttempt::Retry(
                        backoff_delay(1),
                        EngineError::Transport(format!(
                            "sin datos durante {} ms",
                            stall_timeout.as_millis()
                        )),
                        cursor,
                    );
                }
                Next::Item(None) => {
                    if let Some(total) = total {
                        if cursor != total {
                            return SingleAttempt::Retry(
                                backoff_delay(1),
                                EngineError::Transport(
                                    "descarga incompleta (EOF prematuro)".to_string(),
                                ),
                                cursor,
                            );
                        }
                    }
                    return SingleAttempt::Done(cursor);
                }
                Next::Item(Some(Err(err))) => {
                    drop(stream);
                    return SingleAttempt::Retry(
                        backoff_delay(1),
                        EngineError::Transport(err.without_url().to_string()),
                        cursor,
                    );
                }
                Next::Item(Some(Ok(chunk))) => {
                    if chunk.is_empty() {
                        continue;
                    }
                    let len = chunk.len() as u64;
                    limiter.acquire(len).await;
                    if let Err(err) = writer.write(cursor, chunk).await {
                        return SingleAttempt::Fatal(EngineError::Io(err.to_string()), cursor);
                    }
                    cursor += len;
                    emitter.try_emit(ProgressSnapshot {
                        status: DownloadStatus::Downloading,
                        downloaded_bytes: cursor,
                        total_bytes: total.unwrap_or(0),
                        active_connections: 1,
                        segments: vec![SegmentProgress {
                            start: 0,
                            end: total.unwrap_or(0),
                            downloaded: cursor,
                        }],
                        error: None,
                    });
                }
            }
        }
    }

    async fn save_single_checkpoint(
        &self,
        probe: &ProbeInfo,
        filename: &str,
        part_path: &Path,
        _final_path: &Path,
        cursor: u64,
        status: &str,
    ) -> Result<(), EngineError> {
        let Some(db) = self.options.db_path.clone() else {
            return Ok(());
        };
        let cp = Checkpoint {
            task_id: self.options.task_id.clone(),
            url: self.source.url.clone(),
            final_url: probe.final_url.clone(),
            filename: filename.to_string(),
            dest_dir: self.options.dest_dir.to_string_lossy().to_string(),
            part_path: part_path.to_string_lossy().to_string(),
            total_bytes: probe.total_size.unwrap_or(cursor),
            downloaded_bytes: cursor,
            etag: probe.strong_etag.clone(),
            last_modified: probe.last_modified.clone(),
            content_type: probe.content_type.clone(),
            status: status.to_string(),
            single_stream: true,
            segments: vec![StoredSegment {
                start: 0,
                end: cursor,
                cursor,
            }],
        };
        tokio::task::spawn_blocking(move || {
            let conn = storage::open_db(&db).map_err(|e| EngineError::Storage(e.to_string()))?;
            storage::save_checkpoint(&conn, &cp).map_err(|e| EngineError::Storage(e.to_string()))
        })
        .await
        .map_err(|err| EngineError::Storage(err.to_string()))?
    }

    async fn load_checkpoint(&self) -> Result<Option<Checkpoint>, EngineError> {
        let Some(db) = self.options.db_path.clone() else {
            return Ok(None);
        };
        let task_id = self.options.task_id.clone();
        tokio::task::spawn_blocking(move || {
            let conn = storage::open_db(&db).map_err(|e| EngineError::Storage(e.to_string()))?;
            storage::load_checkpoint(&conn, &task_id)
                .map_err(|e| EngineError::Storage(e.to_string()))
        })
        .await
        .map_err(|err| EngineError::Storage(err.to_string()))?
    }
}

enum SingleAttempt {
    Done(u64),
    Paused(u64),
    Retry(Duration, EngineError, u64),
    Fatal(EngineError, u64),
}

/// Validates that a stored checkpoint still describes the probed resource.
fn validate_checkpoint(cp: &Checkpoint, probe: &ProbeInfo) -> Result<(), EngineError> {
    let url = crate::http_transport::redact_url(&cp.url);
    if cp.total_bytes == 0 || probe.total_size != Some(cp.total_bytes) {
        return Err(EngineError::SourceChanged { url });
    }
    if let Some(stored_etag) = &cp.etag {
        if probe.strong_etag.as_deref() != Some(stored_etag.as_str()) {
            return Err(EngineError::SourceChanged { url });
        }
    } else if let Some(stored_lm) = &cp.last_modified {
        if probe.last_modified.as_deref() != Some(stored_lm.as_str()) {
            return Err(EngineError::SourceChanged { url });
        }
    }
    for seg in &cp.segments {
        if seg.start > seg.cursor || seg.cursor > seg.end || seg.end > cp.total_bytes {
            return Err(EngineError::SourceChanged { url });
        }
    }
    Ok(())
}

/// Mirrors must have the same size and no contradicting strong ETag, and must
/// support byte ranges.
fn mirrors_compatible(primary: &ProbeInfo, mirror: &ProbeInfo) -> Result<(), String> {
    if !mirror.accept_ranges {
        return Err("sin soporte de rangos".to_string());
    }
    match (primary.total_size, mirror.total_size) {
        (Some(a), Some(b)) if a == b => {}
        (Some(_), _) => return Err("tamaño distinto o desconocido".to_string()),
        (None, _) => return Err("tamaño desconocido en la fuente principal".to_string()),
    }
    if let (Some(a), Some(b)) = (&primary.strong_etag, &mirror.strong_etag) {
        if a != b {
            return Err("ETag fuerte distinto".to_string());
        }
    }
    Ok(())
}

/// Splits `total` bytes into contiguous half-open segments `[start, end)`.
fn build_segments(total: u64, max_connections: usize, min_split: u64) -> Vec<(u64, u64)> {
    if total == 0 {
        return Vec::new();
    }
    let by_size = (total / min_split.max(1)).max(1) as usize;
    let count = by_size.min(max_connections.max(1)).clamp(1, 64);
    let chunk = total / count as u64;
    if chunk == 0 {
        return vec![(0, total)];
    }
    let mut segments = Vec::with_capacity(count);
    for index in 0..count {
        let start = index as u64 * chunk;
        let end = if index + 1 == count {
            total
        } else {
            (index as u64 + 1) * chunk
        };
        if end > start {
            segments.push((start, end));
        }
    }
    segments
}

#[derive(Debug, Clone)]
struct MirrorStats {
    ema_bps: f64,
    last: Instant,
}

struct MirrorRuntime {
    source: Source,
    stats: StdLock<MirrorStats>,
    errors: AtomicU64,
    bytes: AtomicU64,
    picks: AtomicU64,
    allowed: bool,
}

impl MirrorRuntime {
    fn new(source: Source, _probe: ProbeInfo, allowed: bool) -> Self {
        Self {
            source,
            stats: StdLock::new(MirrorStats {
                ema_bps: 0.0,
                last: Instant::now(),
            }),
            errors: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            picks: AtomicU64::new(0),
            allowed,
        }
    }

    fn note_bytes(&self, bytes: u64) {
        if bytes == 0 {
            return;
        }
        self.bytes.fetch_add(bytes, Ordering::Relaxed);
        let mut stats = std_lock(&self.stats);
        let now = Instant::now();
        let dt = now.duration_since(stats.last).as_secs_f64().max(0.0005);
        stats.last = now;
        let rate = bytes as f64 / dt;
        stats.ema_bps = if stats.ema_bps <= 0.0 {
            rate
        } else {
            stats.ema_bps * 0.7 + rate * 0.3
        };
    }

    fn note_error(&self) {
        self.errors.fetch_add(1, Ordering::Relaxed);
    }
}

fn pick_mirror(mirrors: &[MirrorRuntime]) -> usize {
    // Claim one never-tried mirror per worker with an atomic CAS, so two
    // concurrent workers never explore the same mirror twice while another
    // compatible mirror is still untried.
    for (index, mirror) in mirrors.iter().enumerate() {
        if !mirror.allowed || mirror.picks.load(Ordering::Relaxed) != 0 {
            continue;
        }
        if std_lock(&mirror.stats).ema_bps > 0.0 {
            continue;
        }
        if mirror
            .picks
            .compare_exchange(0, 1, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
        {
            return index;
        }
    }
    let healthy_exists = mirrors
        .iter()
        .any(|mirror| mirror.allowed && mirror.errors.load(Ordering::Relaxed) < 5);
    let mut best: Option<(usize, f64, u64, u64)> = None;
    for (index, mirror) in mirrors.iter().enumerate() {
        if !mirror.allowed {
            continue;
        }
        let errors = mirror.errors.load(Ordering::Relaxed);
        if healthy_exists && errors >= 5 {
            continue;
        }
        let stats = std_lock(&mirror.stats);
        let bytes = mirror.bytes.load(Ordering::Relaxed);
        let picks = mirror.picks.load(Ordering::Relaxed);
        // Explore a never-tried mirror once; tried-but-unmeasured mirrors get a
        // low score so a proven faster mirror is preferred.
        let score = if stats.ema_bps > 0.0 {
            stats.ema_bps / (1.0 + errors as f64)
        } else if picks == 0 {
            f64::MAX
        } else {
            1.0
        };
        drop(stats);
        let better = match best {
            None => true,
            Some((_, best_score, best_bytes, best_picks)) => {
                score > best_score
                    || (score == best_score && (picks, bytes) < (best_picks, best_bytes))
            }
        };
        if better {
            best = Some((index, score, bytes, picks));
        }
    }
    match best {
        Some((index, _, _, _)) => {
            mirrors[index].picks.fetch_add(1, Ordering::Relaxed);
            index
        }
        None => 0,
    }
}

/// Download segment in half-open form `[start, end)`.
#[derive(Debug, Clone)]
struct Segment {
    start: u64,
    end: u64,
    cursor: u64,
    owner: Option<usize>,
    failed_attempts: u32,
}

impl Segment {
    fn new((start, end): (u64, u64)) -> Self {
        Self {
            start,
            end,
            cursor: start,
            owner: None,
            failed_attempts: 0,
        }
    }

    fn remaining(&self) -> u64 {
        self.end.saturating_sub(self.cursor)
    }
}

struct CkptMeta {
    db_path: Option<PathBuf>,
    task_id: String,
    url: String,
    final_url: String,
    filename: String,
    dest_dir: String,
    part_path: String,
    total_bytes: u64,
    etag: Option<String>,
    last_modified: Option<String>,
    content_type: Option<String>,
}

impl Clone for CkptMeta {
    fn clone(&self) -> Self {
        Self {
            db_path: self.db_path.clone(),
            task_id: self.task_id.clone(),
            url: self.url.clone(),
            final_url: self.final_url.clone(),
            filename: self.filename.clone(),
            dest_dir: self.dest_dir.clone(),
            part_path: self.part_path.clone(),
            total_bytes: self.total_bytes,
            etag: self.etag.clone(),
            last_modified: self.last_modified.clone(),
            content_type: self.content_type.clone(),
        }
    }
}

struct SegmentedRun {
    emitter: EventEmitter,
    final_path: PathBuf,
    part_path: PathBuf,
    filename: String,
    probe: ProbeInfo,
    total: u64,
    tuning: TuningConfig,
    segments: Vec<Segment>,
    fresh: bool,
    resumed_from: u64,
    validator: Option<String>,
    mirrors: Vec<MirrorRuntime>,
    rejected_mirrors: Vec<String>,
    max_connections: usize,
    min_split: u64,
    started: Instant,
}

struct AimdInner {
    goal: usize,
    active: usize,
    max: usize,
}

struct Aimd {
    inner: StdLock<AimdInner>,
    notify: Notify,
    reductions: AtomicU64,
}

struct AimdPermit {
    aimd: Arc<Aimd>,
}

impl Drop for AimdPermit {
    fn drop(&mut self) {
        self.aimd.release();
    }
}

impl Aimd {
    fn new(goal: usize, max: usize) -> Self {
        let max = max.max(1);
        Self {
            inner: StdLock::new(AimdInner {
                goal: goal.clamp(1, max),
                active: 0,
                max,
            }),
            notify: Notify::new(),
            reductions: AtomicU64::new(0),
        }
    }

    async fn acquire(self: &Arc<Self>, stop: &mut watch::Receiver<bool>) -> Option<AimdPermit> {
        loop {
            if *stop.borrow() {
                return None;
            }
            {
                let mut inner = std_lock(&self.inner);
                if inner.active < inner.goal {
                    inner.active += 1;
                    return Some(AimdPermit {
                        aimd: Arc::clone(self),
                    });
                }
            }
            tokio::select! {
                _ = self.notify.notified() => {}
                _ = tokio::time::sleep(Duration::from_millis(25)) => {}
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        return None;
                    }
                }
            }
        }
    }

    fn release(&self) {
        let mut inner = std_lock(&self.inner);
        inner.active = inner.active.saturating_sub(1);
        drop(inner);
        self.notify.notify_waiters();
    }

    /// Halves the concurrency goal on `429`/`503`.
    fn on_throttle(&self) {
        let mut inner = std_lock(&self.inner);
        inner.goal = (inner.goal / 2).max(1);
        drop(inner);
        self.reductions.fetch_add(1, Ordering::Relaxed);
        self.notify.notify_waiters();
    }

    /// Grows the concurrency goal when real throughput improves.
    fn increase(&self) {
        let mut inner = std_lock(&self.inner);
        if inner.goal < inner.max {
            inner.goal += 1;
            drop(inner);
            self.notify.notify_waiters();
        }
    }
}

struct RunShared {
    segments: Mutex<Vec<Segment>>,
    stop_rx: watch::Receiver<bool>,
    fatal: StdLock<Option<EngineError>>,
    aimd: Arc<Aimd>,
    mirrors: Vec<MirrorRuntime>,
    bytes_fetched: AtomicU64,
    active: AtomicUsize,
    peak: AtomicUsize,
    splits: AtomicU64,
    retries: AtomicU64,
    limiter: RateLimiter,
    total: u64,
    min_split: u64,
    validator: Option<String>,
    events: StdLock<EventEmitter>,
    work_notify: Notify,
    stall_timeout: Duration,
    extra_headers: HeaderMap,
}

impl RunShared {
    fn fatal_error(&self) -> Option<EngineError> {
        std_lock(&self.fatal).clone()
    }

    fn set_fatal(&self, error: EngineError) {
        let mut fatal = std_lock(&self.fatal);
        if fatal.is_none() {
            *fatal = Some(error);
        }
        drop(fatal);
        self.work_notify.notify_waiters();
    }

    async fn progress_snapshot(&self) -> (u64, Vec<SegmentProgress>) {
        let segments = self.segments.lock().await;
        let mut downloaded = 0u64;
        let mut progress = Vec::with_capacity(segments.len());
        for seg in segments.iter() {
            let done = seg.cursor.saturating_sub(seg.start);
            downloaded += done;
            progress.push(SegmentProgress {
                start: seg.start,
                end: seg.end,
                downloaded: done,
            });
        }
        (downloaded, progress)
    }

    async fn maybe_emit_progress(&self, force: bool) {
        let should = {
            let emitter = std_lock(&self.events);
            emitter.has_sink() && (force || emitter.should_emit())
        };
        if !should {
            return;
        }
        let (downloaded, segments) = self.progress_snapshot().await;
        let mut emitter = std_lock(&self.events);
        if !force && !emitter.should_emit() {
            return;
        }
        let snapshot = ProgressSnapshot {
            status: DownloadStatus::Downloading,
            downloaded_bytes: downloaded,
            total_bytes: self.total,
            active_connections: self.active.load(Ordering::Relaxed),
            segments,
            error: None,
        };
        if force {
            emitter.force_emit(snapshot);
        } else {
            emitter.try_emit(snapshot);
        }
    }

    async fn emit_state(
        &self,
        status: DownloadStatus,
        downloaded: u64,
        segments: Vec<SegmentProgress>,
        error: Option<String>,
    ) {
        let mut emitter = std_lock(&self.events);
        emitter.force_emit(ProgressSnapshot {
            status,
            downloaded_bytes: downloaded,
            total_bytes: self.total,
            active_connections: 0,
            segments,
            error,
        });
    }
}

fn backoff_delay(attempt: u32) -> Duration {
    let base_ms = 25u64.saturating_mul(1u64 << attempt.min(5)).min(1000);
    let jitter = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64 % (base_ms / 2 + 1))
        .unwrap_or(0);
    Duration::from_millis(base_ms + jitter)
}

async fn release_owned(shared: &RunShared, worker_id: usize) {
    let mut segments = shared.segments.lock().await;
    for seg in segments.iter_mut() {
        if seg.owner == Some(worker_id) && seg.cursor < seg.end {
            seg.owner = None;
        }
    }
    drop(segments);
    shared.work_notify.notify_waiters();
}

async fn all_done(shared: &RunShared) -> bool {
    let segments = shared.segments.lock().await;
    segments.iter().all(|seg| seg.cursor >= seg.end)
}

/// Claims a segment for `worker_id`:
/// 1. the largest unowned pending segment, or
/// 2. the upper half of the largest owned segment with
///    `remaining >= 2 * min_split_size` (work-stealing, exact split).
async fn claim_segment(shared: &RunShared, worker_id: usize) -> Option<usize> {
    let mut segments = shared.segments.lock().await;

    let mut best_pending: Option<(usize, u64)> = None;
    for (index, seg) in segments.iter().enumerate() {
        if seg.owner.is_none() {
            let remaining = seg.remaining();
            if remaining > 0 && best_pending.is_none_or(|(_, best)| remaining > best) {
                best_pending = Some((index, remaining));
            }
        }
    }
    if let Some((index, _)) = best_pending {
        segments[index].owner = Some(worker_id);
        return Some(index);
    }

    let mut victim: Option<(usize, u64, u64)> = None;
    for (index, seg) in segments.iter().enumerate() {
        if seg.owner.is_some() {
            let remaining = seg.remaining();
            let min_steal = shared.min_split.saturating_mul(2);
            if remaining >= min_steal && victim.is_none_or(|(_, best, _)| remaining > best) {
                victim = Some((index, remaining, seg.cursor));
            }
        }
    }
    if let Some((index, remaining, cursor)) = victim {
        let mid = cursor + remaining / 2;
        let old_end = segments[index].end;
        segments[index].end = mid;
        segments.push(Segment {
            start: mid,
            end: old_end,
            cursor: mid,
            owner: Some(worker_id),
            failed_attempts: 0,
        });
        shared.splits.fetch_add(1, Ordering::Relaxed);
        return Some(segments.len() - 1);
    }
    None
}

async fn complete_segment(shared: &RunShared, index: usize) {
    let mut segments = shared.segments.lock().await;
    if let Some(seg) = segments.get_mut(index) {
        if seg.cursor >= seg.end {
            seg.owner = None;
        }
    }
    drop(segments);
    shared.work_notify.notify_waiters();
}

async fn register_retry(
    shared: &RunShared,
    index: usize,
    delay: Option<Duration>,
    fatal_on_limit: EngineError,
) -> JobOutcome {
    let attempts = {
        let mut segments = shared.segments.lock().await;
        let seg = &mut segments[index];
        seg.owner = None;
        seg.failed_attempts = seg.failed_attempts.saturating_add(1);
        seg.failed_attempts
    };
    if attempts > MAX_SEGMENT_ATTEMPTS {
        return JobOutcome::Fatal(fatal_on_limit);
    }
    shared.retries.fetch_add(1, Ordering::Relaxed);
    shared.work_notify.notify_waiters();
    JobOutcome::Retry(
        delay
            .unwrap_or_else(|| backoff_delay(attempts))
            .min(RETRY_AFTER_CAP),
    )
}

enum JobOutcome {
    Done,
    Retry(Duration),
    Paused,
    Fatal(EngineError),
}

enum NextChunk {
    Item(Option<Result<Bytes, reqwest::Error>>),
    Stalled,
    Stopped,
}

async fn worker_loop(
    worker_id: usize,
    shared: Arc<RunShared>,
    client: Client,
    writer: Arc<DiskWriter>,
) {
    let mut stop = shared.stop_rx.clone();
    loop {
        if shared.fatal_error().is_some() || *stop.borrow() {
            break;
        }
        let Some(job) = claim_segment(&shared, worker_id).await else {
            if all_done(&shared).await {
                break;
            }
            tokio::select! {
                _ = shared.work_notify.notified() => {}
                _ = tokio::time::sleep(Duration::from_millis(15)) => {}
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        break;
                    }
                }
            }
            continue;
        };

        let Some(permit) = shared.aimd.acquire(&mut stop).await else {
            release_owned(&shared, worker_id).await;
            break;
        };
        let active_now = shared.active.fetch_add(1, Ordering::Relaxed) + 1;
        let mut peak = shared.peak.load(Ordering::Relaxed);
        while active_now > peak {
            match shared.peak.compare_exchange_weak(
                peak,
                active_now,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(current) => peak = current,
            }
        }
        shared.maybe_emit_progress(false).await;

        let mut stop_changed = false;
        let outcome = fetch_job(job, worker_id, &shared, &client, &writer, &mut stop).await;

        shared.active.fetch_sub(1, Ordering::Relaxed);
        drop(permit);
        shared.work_notify.notify_waiters();
        shared.maybe_emit_progress(false).await;

        let sleep_for = match outcome {
            JobOutcome::Done => None,
            JobOutcome::Retry(delay) => Some(delay),
            JobOutcome::Paused => {
                release_owned(&shared, worker_id).await;
                break;
            }
            JobOutcome::Fatal(err) => {
                release_owned(&shared, worker_id).await;
                shared.set_fatal(err);
                break;
            }
        };

        if let Some(delay) = sleep_for {
            tokio::select! {
                _ = tokio::time::sleep(delay) => {}
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        stop_changed = true;
                    }
                }
            }
            if stop_changed {
                release_owned(&shared, worker_id).await;
                break;
            }
        }
    }
    release_owned(&shared, worker_id).await;
}

fn origin_of(url: &str) -> String {
    let after = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let host = after.split('/').next().unwrap_or(after);
    host.to_ascii_lowercase()
}

async fn fetch_job(
    job_index: usize,
    _worker_id: usize,
    shared: &Arc<RunShared>,
    client: &Client,
    writer: &DiskWriter,
    stop: &mut watch::Receiver<bool>,
) -> JobOutcome {
    loop {
        if shared.fatal_error().is_some() {
            return JobOutcome::Paused;
        }
        if *stop.borrow() {
            return JobOutcome::Paused;
        }

        let (cursor, end) = {
            let segments = shared.segments.lock().await;
            let Some(seg) = segments.get(job_index) else {
                return JobOutcome::Done;
            };
            (seg.cursor, seg.end)
        };
        if cursor >= end {
            complete_segment(shared, job_index).await;
            return JobOutcome::Done;
        }

        let mirror_index = pick_mirror(&shared.mirrors);
        let mirror = &shared.mirrors[mirror_index];
        let range = format!("bytes={}-{}", cursor, end - 1);
        let mut headers =
            http_transport::range_request_headers(&range, shared.validator.as_deref());
        let primary_origin = origin_of(&shared.mirrors[0].source.url);
        let mirror_origin = origin_of(&mirror.source.url);
        if mirror_origin == primary_origin {
            for (name, value) in shared.extra_headers.iter() {
                headers.insert(name.clone(), value.clone());
            }
        }

        let send = http_transport::send(client, Method::GET, &mirror.source, &headers);
        tokio::pin!(send);
        let outcome: Result<HttpOutcome, TransportError> = tokio::select! {
            biased;
            res = &mut send => res,
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    return JobOutcome::Paused;
                }
                continue;
            }
        };

        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(err) => {
                if err.is_expired_link() {
                    mirror.note_error();
                    if mirror_index != 0 {
                        shared.mirrors[mirror_index]
                            .errors
                            .store(5, Ordering::Relaxed);
                        return register_retry(
                            shared,
                            job_index,
                            None,
                            EngineError::Http {
                                status: 0,
                                url: mirror.source.redacted_url(),
                            },
                        )
                        .await;
                    }
                    return JobOutcome::Fatal(EngineError::ExpiredLink {
                        url: mirror.source.redacted_url(),
                    });
                }
                mirror.note_error();
                if err.is_throttled() {
                    shared.aimd.on_throttle();
                }
                let delay = err.retry_after().map(|d| d.min(RETRY_AFTER_CAP));
                let fatal = map_transport_error(err);
                return register_retry(shared, job_index, delay, fatal).await;
            }
        };

        let response = &outcome.response;
        let status = response.status();

        if status == StatusCode::PARTIAL_CONTENT {
            let content_range = response
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|value| value.to_str().ok())
                .and_then(http_transport::parse_content_range);
            let exact = match content_range {
                Some(range) => {
                    range.start == cursor
                        && range.end_inclusive + 1 == end
                        && range.total.is_none_or(|total| total == shared.total)
                }
                None => false,
            };
            if !exact {
                return register_retry(
                    shared,
                    job_index,
                    None,
                    EngineError::Internal("Content-Range 206 inválido".to_string()),
                )
                .await;
            }
        } else if status == StatusCode::UNAUTHORIZED
            || status == StatusCode::FORBIDDEN
            || status == StatusCode::GONE
        {
            mirror.note_error();
            if mirror_index != 0 {
                shared.mirrors[mirror_index]
                    .errors
                    .store(5, Ordering::Relaxed);
                return register_retry(
                    shared,
                    job_index,
                    None,
                    EngineError::Http {
                        status: status.as_u16(),
                        url: mirror.source.redacted_url(),
                    },
                )
                .await;
            }
            return JobOutcome::Fatal(EngineError::ExpiredLink {
                url: mirror.source.redacted_url(),
            });
        } else if status == StatusCode::TOO_MANY_REQUESTS
            || status == StatusCode::SERVICE_UNAVAILABLE
        {
            mirror.note_error();
            shared.aimd.on_throttle();
            let delay = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(http_transport::parse_retry_after);
            return register_retry(
                shared,
                job_index,
                delay,
                EngineError::Http {
                    status: status.as_u16(),
                    url: mirror.source.redacted_url(),
                },
            )
            .await;
        } else if status == StatusCode::OK {
            // A range request answered with 200 OK means the resource changed
            // (or If-Range did not match). Abort before writing any byte.
            return JobOutcome::Fatal(EngineError::SourceChanged {
                url: mirror.source.redacted_url(),
            });
        } else {
            mirror.note_error();
            return register_retry(
                shared,
                job_index,
                None,
                EngineError::Http {
                    status: status.as_u16(),
                    url: mirror.source.redacted_url(),
                },
            )
            .await;
        }

        let mut stream = outcome.response.bytes_stream();
        let stall_timeout = shared.stall_timeout;
        loop {
            let next = tokio::select! {
                biased;
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        NextChunk::Stopped
                    } else {
                        continue;
                    }
                }
                _ = tokio::time::sleep(stall_timeout) => NextChunk::Stalled,
                item = stream.next() => NextChunk::Item(item),
            };
            match next {
                NextChunk::Stopped => return JobOutcome::Paused,
                NextChunk::Stalled => {
                    drop(stream);
                    if shared.fatal_error().is_some() {
                        return JobOutcome::Paused;
                    }
                    mirror.note_error();
                    return register_retry(
                        shared,
                        job_index,
                        None,
                        EngineError::Transport(
                            "el worker quedó colgado (stall timeout)".to_string(),
                        ),
                    )
                    .await;
                }
                NextChunk::Item(None) => {
                    drop(stream);
                    // EOF: check whether the segment was fully covered.
                    let (cur, seg_end) = {
                        let segments = shared.segments.lock().await;
                        let seg = &segments[job_index];
                        (seg.cursor, seg.end)
                    };
                    if cur >= seg_end {
                        complete_segment(shared, job_index).await;
                        return JobOutcome::Done;
                    }
                    mirror.note_error();
                    return register_retry(
                        shared,
                        job_index,
                        None,
                        EngineError::Transport("fin de flujo anticipado".to_string()),
                    )
                    .await;
                }
                NextChunk::Item(Some(Err(err))) => {
                    drop(stream);
                    mirror.note_error();
                    return register_retry(
                        shared,
                        job_index,
                        None,
                        EngineError::Transport(err.without_url().to_string()),
                    )
                    .await;
                }
                NextChunk::Item(Some(Ok(chunk))) => {
                    if chunk.is_empty() {
                        continue;
                    }
                    if shared.fatal_error().is_some() {
                        return JobOutcome::Paused;
                    }
                    let len = chunk.len();
                    shared.limiter.acquire(len as u64).await;
                    if *stop.borrow() {
                        return JobOutcome::Paused;
                    }

                    // Reserve the exact slice of the segment under a short lock.
                    let reservation = {
                        let mut segments = shared.segments.lock().await;
                        let seg = &mut segments[job_index];
                        let remaining = seg.end.saturating_sub(seg.cursor);
                        if remaining == 0 {
                            None
                        } else {
                            let take = (len as u64).min(remaining);
                            let offset = seg.cursor;
                            seg.cursor += take;
                            seg.failed_attempts = 0;
                            Some((offset, take, seg.cursor >= seg.end))
                        }
                    };
                    let Some((offset, take, hit_end)) = reservation else {
                        // Another worker cut our range: close the HTTP stream now.
                        drop(stream);
                        complete_segment(shared, job_index).await;
                        return JobOutcome::Done;
                    };
                    let data = if take == len as u64 {
                        chunk
                    } else {
                        chunk.slice(0..take as usize)
                    };
                    if let Err(err) = writer.write(offset, data).await {
                        return JobOutcome::Fatal(EngineError::Io(err.to_string()));
                    }
                    shared.bytes_fetched.fetch_add(take, Ordering::Relaxed);
                    mirror.note_bytes(take);
                    shared.maybe_emit_progress(false).await;

                    if hit_end || take < len as u64 {
                        // Segment finished or truncated at the boundary:
                        // close the stream immediately to stop wasting bandwidth.
                        drop(stream);
                        complete_segment(shared, job_index).await;
                        return JobOutcome::Done;
                    }
                }
            }
        }
    }
}

async fn write_checkpoint(
    meta: &CkptMeta,
    shared: &RunShared,
    writer: &DiskWriter,
    status: &str,
) -> Result<(), EngineError> {
    writer
        .barrier()
        .await
        .map_err(|err| EngineError::Io(err.to_string()))?;
    let (segments, downloaded) = {
        let segments = shared.segments.lock().await;
        let stored: Vec<StoredSegment> = segments
            .iter()
            .map(|seg| StoredSegment {
                start: seg.start,
                end: seg.end,
                cursor: seg.cursor,
            })
            .collect();
        let downloaded: u64 = segments
            .iter()
            .map(|seg| seg.cursor.saturating_sub(seg.start))
            .sum();
        (stored, downloaded)
    };
    let Some(db) = meta.db_path.clone() else {
        return Ok(());
    };
    let cp = Checkpoint {
        task_id: meta.task_id.clone(),
        url: meta.url.clone(),
        final_url: meta.final_url.clone(),
        filename: meta.filename.clone(),
        dest_dir: meta.dest_dir.clone(),
        part_path: meta.part_path.clone(),
        total_bytes: meta.total_bytes,
        downloaded_bytes: downloaded,
        etag: meta.etag.clone(),
        last_modified: meta.last_modified.clone(),
        content_type: meta.content_type.clone(),
        status: status.to_string(),
        single_stream: false,
        segments,
    };
    tokio::task::spawn_blocking(move || {
        let conn = storage::open_db(&db).map_err(|e| EngineError::Storage(e.to_string()))?;
        storage::save_checkpoint(&conn, &cp).map_err(|e| EngineError::Storage(e.to_string()))
    })
    .await
    .map_err(|err| EngineError::Storage(err.to_string()))?
}

async fn shutdown_writer(writer: Arc<DiskWriter>) {
    match Arc::try_unwrap(writer) {
        Ok(owned) => {
            let _ = owned.shutdown().await;
        }
        Err(shared_writer) => {
            let _ = shared_writer.barrier().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(size: u64, etag: Option<&str>, ranges: bool) -> ProbeInfo {
        ProbeInfo {
            final_url: "https://example.com/file.bin".to_string(),
            filename: "file.bin".to_string(),
            total_size: Some(size),
            accept_ranges: ranges,
            strong_etag: etag.map(|value| value.to_string()),
            last_modified: None,
            content_type: Some("application/octet-stream".to_string()),
            content_disposition: None,
        }
    }

    #[test]
    fn segments_are_half_open_and_cover_total_exactly() {
        let segments = build_segments(1000, 4, 100);
        assert_eq!(
            segments,
            vec![(0, 250), (250, 500), (500, 750), (750, 1000)]
        );
        let mut cursor = 0;
        for (start, end) in &segments {
            assert_eq!(*start, cursor);
            assert!(end > start);
            cursor = *end;
        }
        assert_eq!(cursor, 1000);
    }

    #[test]
    fn segment_count_respects_min_split_and_small_files() {
        assert_eq!(build_segments(50, 16, 100), vec![(0, 50)]);
        assert_eq!(build_segments(1000, 2, 100), vec![(0, 500), (500, 1000)]);
        assert_eq!(build_segments(0, 4, 100), Vec::<(u64, u64)>::new());
        assert!(build_segments(1000, 16, 100).len() <= 10);
    }

    #[test]
    fn checkpoint_validation_rejects_size_and_etag_changes() {
        let mut cp = Checkpoint {
            task_id: "t".to_string(),
            url: "https://example.com/file.bin".to_string(),
            final_url: "https://example.com/file.bin".to_string(),
            filename: "file.bin".to_string(),
            dest_dir: "/tmp".to_string(),
            part_path: "/tmp/file.bin.udmpart".to_string(),
            total_bytes: 1000,
            downloaded_bytes: 500,
            etag: Some("\"v1\"".to_string()),
            last_modified: None,
            content_type: None,
            status: "paused".to_string(),
            single_stream: false,
            segments: vec![StoredSegment {
                start: 0,
                end: 1000,
                cursor: 500,
            }],
        };
        assert!(validate_checkpoint(&cp, &probe(1000, Some("\"v1\""), true)).is_ok());
        assert!(matches!(
            validate_checkpoint(&cp, &probe(1001, Some("\"v1\""), true)),
            Err(EngineError::SourceChanged { .. })
        ));
        assert!(matches!(
            validate_checkpoint(&cp, &probe(1000, Some("\"v2\""), true)),
            Err(EngineError::SourceChanged { .. })
        ));
        assert!(matches!(
            validate_checkpoint(&cp, &probe(1000, None, true)),
            Err(EngineError::SourceChanged { .. })
        ));
        cp.segments[0].cursor = 2000;
        assert!(matches!(
            validate_checkpoint(&cp, &probe(1000, Some("\"v1\""), true)),
            Err(EngineError::SourceChanged { .. })
        ));
    }

    #[test]
    fn mirror_compatibility_requires_same_size_and_no_conflicting_etag() {
        let primary = probe(1000, Some("\"v1\""), true);
        assert!(mirrors_compatible(&primary, &probe(1000, Some("\"v1\""), true)).is_ok());
        assert!(mirrors_compatible(&primary, &probe(1000, None, true)).is_ok());
        assert!(mirrors_compatible(&primary, &probe(999, Some("\"v1\""), true)).is_err());
        assert!(mirrors_compatible(&primary, &probe(1000, Some("\"v2\""), true)).is_err());
        assert!(mirrors_compatible(&primary, &probe(1000, Some("\"v1\""), false)).is_err());
    }

    #[test]
    fn aimd_halves_on_throttle_and_grows_without_artificial_cap() {
        let aimd = Aimd::new(4, 8);
        assert_eq!(std_lock(&aimd.inner).goal, 4);
        aimd.on_throttle();
        assert_eq!(std_lock(&aimd.inner).goal, 2);
        assert_eq!(aimd.reductions.load(Ordering::Relaxed), 1);
        aimd.on_throttle();
        aimd.on_throttle();
        aimd.on_throttle();
        assert_eq!(std_lock(&aimd.inner).goal, 1);
        for _ in 0..20 {
            aimd.increase();
        }
        assert_eq!(std_lock(&aimd.inner).goal, 8);
    }

    #[test]
    fn slow_mirror_is_penalized_and_errors_lower_priority() {
        let fast = MirrorRuntime::new(
            Source::new("https://fast.example/f"),
            probe(10, None, true),
            true,
        );
        fast.note_bytes(1024 * 1024);
        let slow = MirrorRuntime::new(
            Source::new("https://slow.example/f"),
            probe(10, None, true),
            true,
        );
        {
            let mut stats = std_lock(&slow.stats);
            stats.ema_bps = 100.0;
        }
        let mirrors = vec![slow, fast];
        assert_eq!(pick_mirror(&mirrors), 1);
        mirrors[1].note_error();
        assert_eq!(pick_mirror(&mirrors), 1);
    }
}
