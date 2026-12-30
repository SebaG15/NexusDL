//! Real integration tests for the HTTP engine against local `TcpListener`
//! servers (zero external dependencies).

use nexusdm_core::disk_io::hex_encode;
use nexusdm_core::events::{DownloadEvent, DownloadStatus};
use nexusdm_core::http_engine::{
    DownloadOptions, DownloadResult, EngineControl, EngineError, HttpEngine,
};
use nexusdm_core::http_transport::Source;
use nexusdm_core::storage;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

// ---------------------------------------------------------------------------
// Local HTTP/1.1 test server
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct RecordedRequest {
    method: String,
    headers: HashMap<String, String>,
}

struct ServerState {
    body: Mutex<Vec<u8>>,
    etag: Mutex<Option<String>>,
    last_modified: Mutex<Option<String>>,
    content_disposition: Mutex<Option<String>>,
    content_type: Mutex<String>,
    ranges: AtomicBool,
    chunked: AtomicBool,
    chunk_size: AtomicUsize,
    chunk_delay_ms: AtomicU64,
    /// Ranges whose request start is below this value are delayed.
    slow_start_below: AtomicU64,
    slow_delay_ms: AtomicU64,
    throttle_remaining: AtomicUsize,
    throttle_status: AtomicU64,
    retry_after: Mutex<Option<String>>,
    /// Range GETs with `start >= forbidden_from` get a 403.
    forbidden_from: AtomicU64,
    forbid_delay_ms: AtomicU64,
    redirect_to: Mutex<Option<String>>,
    html: Mutex<Option<String>>,
    requests: Mutex<Vec<RecordedRequest>>,
    bytes_sent: AtomicU64,
}

impl ServerState {
    fn new(body: Vec<u8>) -> Self {
        Self {
            body: Mutex::new(body),
            etag: Mutex::new(None),
            last_modified: Mutex::new(None),
            content_disposition: Mutex::new(None),
            content_type: Mutex::new("application/octet-stream".to_string()),
            ranges: AtomicBool::new(true),
            chunked: AtomicBool::new(false),
            chunk_size: AtomicUsize::new(16 * 1024),
            chunk_delay_ms: AtomicU64::new(0),
            slow_start_below: AtomicU64::new(u64::MAX),
            slow_delay_ms: AtomicU64::new(0),
            throttle_remaining: AtomicUsize::new(0),
            throttle_status: AtomicU64::new(429),
            retry_after: Mutex::new(None),
            forbidden_from: AtomicU64::new(u64::MAX),
            forbid_delay_ms: AtomicU64::new(0),
            redirect_to: Mutex::new(None),
            html: Mutex::new(None),
            requests: Mutex::new(Vec::new()),
            bytes_sent: AtomicU64::new(0),
        }
    }
}

struct TestServer {
    addr: std::net::SocketAddr,
    state: Arc<ServerState>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl TestServer {
    async fn start_with(body: Vec<u8>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let state = Arc::new(ServerState::new(body));
        let task_state = Arc::clone(&state);
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let state = Arc::clone(&task_state);
                tokio::spawn(async move {
                    let _ = handle_connection(stream, state).await;
                });
            }
        });
        Self { addr, state, task }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }

    fn set_body(&self, body: Vec<u8>) {
        *self.state.body.lock().unwrap() = body;
    }

    fn set_etag(&self, etag: Option<&str>) {
        *self.state.etag.lock().unwrap() = etag.map(str::to_string);
    }

    fn requests(&self) -> Vec<RecordedRequest> {
        self.state.requests.lock().unwrap().clone()
    }
}

fn parse_range_header(value: &str) -> Option<(u64, Option<u64>)> {
    let rest = value.trim().strip_prefix("bytes=")?;
    let (start, end) = rest.split_once('-')?;
    let start: u64 = start.trim().parse().ok()?;
    let end = if end.trim().is_empty() {
        None
    } else {
        Some(end.trim().parse().ok()?)
    };
    Some((start, end))
}

async fn read_request_head(stream: &mut TcpStream) -> String {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        match stream.read(&mut tmp).await {
            Ok(0) | Err(_) => break,
            Ok(read) => buf.extend_from_slice(&tmp[..read]),
        }
        if buf.windows(4).any(|window| window == b"\r\n\r\n") || buf.len() > 65536 {
            break;
        }
    }
    String::from_utf8_lossy(&buf).to_string()
}

async fn handle_connection(mut stream: TcpStream, state: Arc<ServerState>) {
    let head = read_request_head(&mut stream).await;
    if head.is_empty() {
        return;
    }
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_ascii_uppercase();
    let _path = parts.next().unwrap_or("/");
    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((key, value)) = line.split_once(':') {
            headers.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    state.requests.lock().unwrap().push(RecordedRequest {
        method: method.clone(),
        headers: headers.clone(),
    });

    let redirect_to = { state.redirect_to.lock().unwrap().clone() };
    if let Some(location) = redirect_to {
        let response =
            format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let _ = stream.write_all(response.as_bytes()).await;
        let _ = stream.shutdown().await;
        return;
    }

    let html_page = { state.html.lock().unwrap().clone() };
    if let Some(page) = html_page {
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            page.len()
        );
        let _ = stream.write_all(response.as_bytes()).await;
        let _ = stream.write_all(page.as_bytes()).await;
        let _ = stream.shutdown().await;
        return;
    }

    if method == "GET" {
        let remaining = state.throttle_remaining.load(Ordering::SeqCst);
        if remaining > 0 {
            state.throttle_remaining.fetch_sub(1, Ordering::SeqCst);
            let status = state.throttle_status.load(Ordering::SeqCst) as u16;
            let reason = if status == 429 {
                "Too Many Requests"
            } else {
                "Service Unavailable"
            };
            let mut response =
                format!("HTTP/1.1 {status} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n");
            if let Some(retry_after) = state.retry_after.lock().unwrap().clone() {
                response.push_str(&format!("Retry-After: {retry_after}\r\n"));
            }
            response.push_str("\r\n");
            let _ = stream.write_all(response.as_bytes()).await;
            let _ = stream.shutdown().await;
            return;
        }
    }

    let body = state.body.lock().unwrap().clone();
    let total = body.len() as u64;
    let etag = state.etag.lock().unwrap().clone();
    let last_modified = state.last_modified.lock().unwrap().clone();
    let content_disposition = state.content_disposition.lock().unwrap().clone();
    let content_type = state.content_type.lock().unwrap().clone();
    let ranges = state.ranges.load(Ordering::SeqCst);
    let chunked = state.chunked.load(Ordering::SeqCst);

    let range = headers
        .get("range")
        .and_then(|value| parse_range_header(value));
    let range_start = range.map(|(start, _)| start).unwrap_or(0);

    let forbidden_from = state.forbidden_from.load(Ordering::SeqCst);
    if method == "GET" && range.is_some() && range_start >= forbidden_from {
        let delay = state.forbid_delay_ms.load(Ordering::SeqCst);
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
        let response = "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(response.as_bytes()).await;
        let _ = stream.shutdown().await;
        return;
    }

    let mut status_line = "HTTP/1.1 200 OK".to_string();
    let mut extra_headers = String::new();
    let (slice_start, slice_end) = match (ranges, range) {
        (true, Some((start, requested_end))) => {
            if start >= total {
                let response = format!(
                    "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.shutdown().await;
                return;
            }
            let end = requested_end.unwrap_or(total - 1).min(total - 1);
            status_line = "HTTP/1.1 206 Partial Content".to_string();
            extra_headers.push_str(&format!("Content-Range: bytes {start}-{end}/{total}\r\n"));
            (start, end + 1)
        }
        _ => (0, total),
    };

    let send_len = slice_end - slice_start;
    let mut response = format!("{status_line}\r\n");
    response.push_str(&format!("Content-Type: {content_type}\r\n"));
    if ranges {
        response.push_str("Accept-Ranges: bytes\r\n");
    }
    if let Some(etag) = etag {
        response.push_str(&format!("ETag: {etag}\r\n"));
    }
    if let Some(last_modified) = last_modified {
        response.push_str(&format!("Last-Modified: {last_modified}\r\n"));
    }
    if let Some(disposition) = content_disposition {
        response.push_str(&format!("Content-Disposition: {disposition}\r\n"));
    }
    response.push_str(&extra_headers);
    let will_chunk = method == "GET" && !ranges && chunked;
    if will_chunk {
        response.push_str("Transfer-Encoding: chunked\r\n");
    } else {
        response.push_str(&format!("Content-Length: {send_len}\r\n"));
    }
    response.push_str("Connection: close\r\n\r\n");
    if stream.write_all(response.as_bytes()).await.is_err() {
        return;
    }
    if method == "HEAD" {
        let _ = stream.shutdown().await;
        return;
    }

    let slow_below = state.slow_start_below.load(Ordering::SeqCst);
    let slow = range.is_some() && range_start < slow_below;
    let chunk_size = state.chunk_size.load(Ordering::SeqCst).max(1);
    let delay_ms = state.chunk_delay_ms.load(Ordering::SeqCst)
        + if slow {
            state.slow_delay_ms.load(Ordering::SeqCst)
        } else {
            0
        };
    let data = &body[slice_start as usize..slice_end as usize];
    let mut offset = 0usize;
    while offset < data.len() {
        let end = (offset + chunk_size).min(data.len());
        let piece = &data[offset..end];
        let write_result = if will_chunk {
            let mut framed = Vec::with_capacity(piece.len() + 16);
            framed.extend_from_slice(format!("{:x}\r\n", piece.len()).as_bytes());
            framed.extend_from_slice(piece);
            framed.extend_from_slice(b"\r\n");
            stream.write_all(&framed).await
        } else {
            stream.write_all(piece).await
        };
        if write_result.is_err() {
            return;
        }
        state
            .bytes_sent
            .fetch_add(piece.len() as u64, Ordering::Relaxed);
        offset = end;
        if delay_ms > 0 && offset < data.len() {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        }
    }
    if will_chunk {
        let _ = stream.write_all(b"0\r\n\r\n").await;
    }
    let _ = stream.shutdown().await;
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn make_body(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    (0..len)
        .map(|_| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as u8
        })
        .collect()
}

fn blake3_hex(data: &[u8]) -> String {
    blake3::hash(data).to_hex().to_string()
}

fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex_encode(&hasher.finalize())
}

fn base_options(task_id: &str, dir: &std::path::Path) -> DownloadOptions {
    let mut options = DownloadOptions::new(task_id, dir);
    options.connections = Some(4);
    options.min_split_size = 16 * 1024;
    options.stall_timeout = Duration::from_secs(5);
    options.checkpoint_interval = Duration::from_millis(80);
    options.speed_limit_bps = 0;
    options
}

async fn drive_until_pause(
    engine: &mut HttpEngine,
    control: &EngineControl,
    rx: &mut mpsc::UnboundedReceiver<DownloadEvent>,
    pause_at_bytes: u64,
) -> Result<DownloadResult, EngineError> {
    let run = engine.run();
    tokio::pin!(run);
    loop {
        tokio::select! {
            result = &mut run => return result,
            event = rx.recv() => {
                if let Some(event) = event {
                    if event.status == DownloadStatus::Downloading
                        && event.downloaded_bytes >= pause_at_bytes
                        && !control.is_paused()
                    {
                        control.pause();
                    }
                }
            }
        }
    }
}

async fn run_with_timeout<F: std::future::Future>(future: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(60), future)
        .await
        .expect("test timed out")
}

// ---------------------------------------------------------------------------
// 1. Segmented download + BLAKE3/SHA-256 + RFC 5987 filename + events
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn segmented_download_hashes_filename_and_events() {
    run_with_timeout(async {
        let body = make_body(300 * 1024, 1);
        let server = TestServer::start_with(body.clone()).await;
        server.set_etag(Some("\"seg-1\""));
        *server.state.content_disposition.lock().unwrap() = Some(
            "attachment; filename=\"fallback.bin\"; filename*=UTF-8''informe%20final%20a%C3%B1o.pdf"
                .to_string(),
        );
        let tmp = tempfile::tempdir().unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut options = base_options("seg-1", tmp.path());
        options.events = Some(tx);

        let mut engine =
            HttpEngine::new(Source::new(server.url("/download?id=abc123")), options).unwrap();
        let result = engine.run().await.expect("download completes");

        assert_eq!(result.filename, "informe final año.pdf");
        assert_eq!(result.total_bytes, body.len() as u64);
        assert_eq!(result.bytes_fetched, body.len() as u64);
        assert_eq!(result.resumed_from_bytes, 0);
        assert!(!result.single_stream);
        assert_eq!(result.blake3, blake3_hex(&body));
        assert_eq!(result.sha256.as_deref(), Some(sha256_hex(&body).as_str()));
        assert_eq!(result.path, tmp.path().join("informe final año.pdf"));
        assert_eq!(std::fs::read(&result.path).unwrap(), body);
        assert!(result.connections_peak >= 1);

        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        assert!(!events.is_empty());
        assert!(
            events
                .iter()
                .any(|event| event.status == DownloadStatus::Downloading
                    && !event.segments.is_empty())
        );
        let last = events.last().unwrap();
        assert_eq!(last.status, DownloadStatus::Completed);
        assert_eq!(last.filename, "informe final año.pdf");
        assert_eq!(last.total_bytes, body.len() as u64);

        // Every range GET used identity encoding and never leaked credentials.
        let range_requests: Vec<_> = server
            .requests()
            .into_iter()
            .filter(|request| request.method == "GET" && request.headers.contains_key("range"))
            .collect();
        assert!(!range_requests.is_empty());
        for request in &range_requests {
            assert_eq!(
                request.headers.get("accept-encoding").map(String::as_str),
                Some("identity")
            );
            assert!(!request.headers.contains_key("authorization"));
            assert!(!request.headers.contains_key("cookie"));
            assert_eq!(
                request.headers.get("if-range").map(String::as_str),
                Some("\"seg-1\"")
            );
        }
    })
    .await;
}

// ---------------------------------------------------------------------------
// 2. Single-stream fallback (200 OK without ranges, with/without length)
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn single_stream_fallback_without_ranges_and_without_length() {
    run_with_timeout(async {
        // (a) 200 OK with Content-Length, no Accept-Ranges.
        let body = make_body(120 * 1024, 2);
        let server = TestServer::start_with(body.clone()).await;
        server.state.ranges.store(false, Ordering::SeqCst);
        server.state.chunk_size.store(8 * 1024, Ordering::SeqCst);
        let tmp = tempfile::tempdir().unwrap();
        let mut engine = HttpEngine::new(
            Source::new(server.url("/plain.bin")),
            base_options("s1", tmp.path()),
        )
        .unwrap();
        let result = engine.run().await.expect("single stream");
        assert!(result.single_stream);
        assert_eq!(result.total_bytes, body.len() as u64);
        assert_eq!(result.blake3, blake3_hex(&body));
        assert_eq!(std::fs::read(&result.path).unwrap(), body);
        assert_eq!(result.connections_peak, 1);

        // (b) 200 OK with chunked transfer encoding (no Content-Length).
        let chunked_body = make_body(90 * 1024, 3);
        let chunked_server = TestServer::start_with(chunked_body.clone()).await;
        chunked_server.state.ranges.store(false, Ordering::SeqCst);
        chunked_server.state.chunked.store(true, Ordering::SeqCst);
        chunked_server
            .state
            .chunk_size
            .store(7 * 1024, Ordering::SeqCst);
        let tmp2 = tempfile::tempdir().unwrap();
        let mut engine = HttpEngine::new(
            Source::new(chunked_server.url("/chunked.bin")),
            base_options("s2", tmp2.path()),
        )
        .unwrap();
        let result = engine.run().await.expect("chunked single stream");
        assert!(result.single_stream);
        assert_eq!(result.blake3, blake3_hex(&chunked_body));
        assert_eq!(result.total_bytes, chunked_body.len() as u64);
        assert_eq!(std::fs::read(&result.path).unwrap(), chunked_body);
    })
    .await;
}

// ---------------------------------------------------------------------------
// 3. Real work-stealing: range 0 throttled -> splits > 0, no gaps/overlap
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn work_stealing_splits_throttled_segment_without_overlap() {
    run_with_timeout(async {
        let body = make_body(512 * 1024, 4);
        let server = TestServer::start_with(body.clone()).await;
        server.set_etag(Some("\"steal-1\""));
        server.state.chunk_size.store(16 * 1024, Ordering::SeqCst);
        server
            .state
            .slow_start_below
            .store(8 * 1024, Ordering::SeqCst);
        server.state.slow_delay_ms.store(25, Ordering::SeqCst);

        let tmp = tempfile::tempdir().unwrap();
        let mut options = base_options("steal", tmp.path());
        options.connections = Some(4);
        options.min_split_size = 16 * 1024;
        let mut engine = HttpEngine::new(Source::new(server.url("/steal.bin")), options).unwrap();
        let result = engine.run().await.expect("download completes");

        assert!(result.splits > 0, "expected work-stealing splits");
        assert_eq!(result.blake3, blake3_hex(&body));
        assert_eq!(std::fs::read(&result.path).unwrap(), body);

        // Segments must cover [0, total) exactly, with no gaps or overlap.
        let mut segments = result.segments.clone();
        segments.sort_by_key(|segment| segment.start);
        let mut cursor = 0u64;
        let mut downloaded = 0u64;
        for segment in &segments {
            assert_eq!(segment.start, cursor, "gap or overlap at {cursor}");
            assert!(segment.end > segment.start);
            assert!(segment.downloaded <= segment.end - segment.start);
            downloaded += segment.downloaded;
            cursor = segment.end;
        }
        assert_eq!(cursor, body.len() as u64);
        assert_eq!(downloaded, body.len() as u64);
    })
    .await;
}

// ---------------------------------------------------------------------------
// 4. Weak ETag is never sent in If-Range; changed file restarts cleanly
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn weak_etag_is_never_used_in_if_range() {
    run_with_timeout(async {
        let body = make_body(160 * 1024, 5);
        let server = TestServer::start_with(body.clone()).await;
        server.set_etag(Some("W/\"weak-etag\""));
        let tmp = tempfile::tempdir().unwrap();
        let mut engine = HttpEngine::new(
            Source::new(server.url("/weak.bin")),
            base_options("weak", tmp.path()),
        )
        .unwrap();
        let result = engine.run().await.expect("download completes");
        assert_eq!(result.blake3, blake3_hex(&body));
        for request in server.requests() {
            assert!(
                !request.headers.contains_key("if-range"),
                "weak ETag must never be sent in If-Range"
            );
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn changed_remote_file_restarts_cleanly_on_resume() {
    run_with_timeout(async {
        let body_a = make_body(160 * 1024, 10);
        let body_b = make_body(160 * 1024, 11);
        let server = TestServer::start_with(body_a.clone()).await;
        server.set_etag(Some("\"file-v1\""));
        server.state.chunk_size.store(8 * 1024, Ordering::SeqCst);
        server.state.chunk_delay_ms.store(6, Ordering::SeqCst);

        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("nexusdm.db");
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut options = base_options("changed", tmp.path());
        options.connections = Some(1);
        options.db_path = Some(db.clone());
        options.events = Some(tx);

        let mut engine =
            HttpEngine::new(Source::new(server.url("/file.bin")), options.clone()).unwrap();
        let control = engine.control();
        let err = drive_until_pause(&mut engine, &control, &mut rx, 24 * 1024)
            .await
            .expect_err("must pause");
        assert!(matches!(err, EngineError::Paused));
        let part_path = tmp.path().join("file.bin.udmpart");
        assert!(part_path.exists());
        drop(engine);

        // The remote resource changes before the resume.
        server.set_body(body_b.clone());
        server.set_etag(Some("\"file-v2\""));
        server.state.chunk_delay_ms.store(0, Ordering::SeqCst);

        let mut options2 = options.clone();
        options2.events = None;
        let mut engine2 = HttpEngine::new(Source::new(server.url("/file.bin")), options2).unwrap();
        let result = engine2.run().await.expect("clean restart completes");
        assert_eq!(result.resumed_from_bytes, 0);
        assert_eq!(result.bytes_fetched, body_b.len() as u64);
        assert_eq!(result.blake3, blake3_hex(&body_b));
        assert_eq!(std::fs::read(&result.path).unwrap(), body_b);
        assert!(!part_path.exists());

        let conn = storage::open_db(&db).unwrap();
        let task = storage::get_task(&conn, "changed").unwrap().unwrap();
        assert_eq!(task.status, "completed");
    })
    .await;
}

// ---------------------------------------------------------------------------
// 5. 429/503 + Retry-After: AIMD halves concurrency and recovers
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn throttle_429_with_retry_after_reduces_concurrency_and_recovers() {
    run_with_timeout(async {
        let body = make_body(256 * 1024, 6);
        let server = TestServer::start_with(body.clone()).await;
        server.set_etag(Some("\"throttle-1\""));
        server.state.throttle_remaining.store(2, Ordering::SeqCst);
        server.state.throttle_status.store(429, Ordering::SeqCst);
        *server.state.retry_after.lock().unwrap() = Some("1".to_string());

        let tmp = tempfile::tempdir().unwrap();
        let mut options = base_options("throttle", tmp.path());
        options.connections = Some(2);
        options.min_split_size = 32 * 1024;
        let mut engine =
            HttpEngine::new(Source::new(server.url("/throttled.bin")), options).unwrap();
        let started = std::time::Instant::now();
        let result = engine.run().await.expect("recovers after 429");
        let elapsed = started.elapsed();

        assert!(result.aimd_reductions >= 1, "AIMD must reduce concurrency");
        assert!(result.retries >= 2);
        assert!(
            elapsed >= Duration::from_millis(900),
            "Retry-After: 1 must be honored, elapsed={elapsed:?}"
        );
        assert_eq!(result.blake3, blake3_hex(&body));
        assert_eq!(std::fs::read(&result.path).unwrap(), body);
    })
    .await;
}

// ---------------------------------------------------------------------------
// 6. 403 mid-download -> ExpiredLink -> refresh_source() resumes only missing
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn expired_link_mid_download_refreshes_only_missing_ranges() {
    run_with_timeout(async {
        let body = make_body(512 * 1024, 7);
        let server = TestServer::start_with(body.clone()).await;
        server.set_etag(Some("\"exp-1\""));
        server.state.chunk_size.store(8 * 1024, Ordering::SeqCst);
        server.state.chunk_delay_ms.store(4, Ordering::SeqCst);
        server
            .state
            .forbidden_from
            .store(256 * 1024, Ordering::SeqCst);
        server.state.forbid_delay_ms.store(120, Ordering::SeqCst);

        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("nexusdm.db");
        let mut options = base_options("expired", tmp.path());
        options.connections = Some(2);
        options.min_split_size = 32 * 1024;
        options.db_path = Some(db.clone());
        let url = server.url("/big.bin");
        let mut engine = HttpEngine::new(Source::new(url.clone()), options).unwrap();

        let err = engine.run().await.expect_err("must expire at 403");
        assert!(
            matches!(err, EngineError::ExpiredLink { .. }),
            "got {err:?}"
        );

        let part_path = tmp.path().join("big.bin.udmpart");
        assert!(part_path.exists());
        let checkpoint_segments = {
            let conn = storage::open_db(&db).unwrap();
            let cp = storage::load_checkpoint(&conn, "expired")
                .unwrap()
                .expect("checkpoint saved");
            assert_eq!(cp.status, "expired_link");
            let partial: u64 = cp
                .segments
                .iter()
                .map(|segment| segment.cursor - segment.start)
                .sum();
            assert!(partial > 0, "some bytes must be saved before expiry");
            assert!(partial < body.len() as u64);
            cp.segments.clone()
        };

        // A different remote file must be rejected without touching `.udmpart`.
        let part_before = std::fs::read(&part_path).unwrap();
        server.set_body(make_body(512 * 1024, 99));
        server.set_etag(Some("\"exp-2\""));
        let err = engine
            .refresh_source(Source::new(url.clone()))
            .await
            .expect_err("different file must be rejected");
        assert!(
            matches!(err, EngineError::SourceChanged { .. }),
            "got {err:?}"
        );
        assert_eq!(std::fs::read(&part_path).unwrap(), part_before);

        // Restore the original file and allow every range.
        server.set_body(body.clone());
        server.set_etag(Some("\"exp-1\""));
        server
            .state
            .forbidden_from
            .store(u64::MAX, Ordering::SeqCst);
        server.state.chunk_delay_ms.store(0, Ordering::SeqCst);
        server.state.bytes_sent.store(0, Ordering::SeqCst);
        server.state.requests.lock().unwrap().clear();

        let result = engine
            .refresh_source(Source::new(url))
            .await
            .expect("refresh completes");
        assert!(result.resumed_from_bytes > 0);
        assert!(result.bytes_fetched < body.len() as u64);
        assert_eq!(
            result.bytes_fetched + result.resumed_from_bytes,
            body.len() as u64
        );
        // Every range requested after refresh starts inside a missing region
        // `[cursor, end)` and never inside bytes already stored on disk.
        let refreshed_ranges: Vec<(u64, u64)> = server
            .requests()
            .into_iter()
            .filter(|request| request.method == "GET")
            .filter_map(|request| {
                let (start, end) = request
                    .headers
                    .get("range")
                    .and_then(|value| parse_range_header(value))?;
                let end = end.unwrap_or(body.len() as u64 - 1) + 1;
                Some((start, end))
            })
            .collect();
        assert!(!refreshed_ranges.is_empty());
        for (start, _) in &refreshed_ranges {
            assert!(
                checkpoint_segments
                    .iter()
                    .any(|segment| *start >= segment.cursor && *start < segment.end),
                "range start {start} is not in a missing region"
            );
            assert!(
                !checkpoint_segments
                    .iter()
                    .any(|segment| *start >= segment.start && *start < segment.cursor),
                "range start {start} re-requests already stored bytes"
            );
        }
        assert_eq!(result.blake3, blake3_hex(&body));
        assert_eq!(std::fs::read(&result.path).unwrap(), body);
        assert!(!part_path.exists());
    })
    .await;
}

// ---------------------------------------------------------------------------
// 7. Mirror racing: fastest mirror wins, incompatible mirrors are rejected
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mirror_racing_prefers_fast_mirror_and_rejects_incompatible() {
    run_with_timeout(async {
        let body = make_body(256 * 1024, 8);
        let primary = TestServer::start_with(body.clone()).await;
        primary.set_etag(Some("\"mirror-1\""));
        primary.state.chunk_size.store(8 * 1024, Ordering::SeqCst);
        primary.state.chunk_delay_ms.store(30, Ordering::SeqCst);

        let fast = TestServer::start_with(body.clone()).await;
        fast.set_etag(Some("\"mirror-1\""));
        fast.state.chunk_size.store(64 * 1024, Ordering::SeqCst);

        let bad_size = TestServer::start_with(make_body(128 * 1024, 80)).await;
        bad_size.set_etag(Some("\"mirror-1\""));

        let bad_etag = TestServer::start_with(body.clone()).await;
        bad_etag.set_etag(Some("\"other-etag\""));

        let tmp = tempfile::tempdir().unwrap();
        let mut options = base_options("mirrors", tmp.path());
        options.connections = Some(2);
        options.min_split_size = 16 * 1024;
        options.mirrors = vec![
            Source::new(fast.url("/mirror.bin")),
            Source::new(bad_size.url("/mirror.bin")),
            Source::new(bad_etag.url("/mirror.bin")),
        ];
        let mut engine = HttpEngine::new(Source::new(primary.url("/mirror.bin")), options).unwrap();
        let result = engine.run().await.expect("mirror download completes");

        assert_eq!(result.blake3, blake3_hex(&body));
        assert_eq!(std::fs::read(&result.path).unwrap(), body);
        assert_eq!(result.rejected_mirrors.len(), 2);
        assert!(result
            .rejected_mirrors
            .iter()
            .any(|entry| entry.contains(&bad_size.addr.to_string())));
        assert!(result
            .rejected_mirrors
            .iter()
            .any(|entry| entry.contains(&bad_etag.addr.to_string())));

        let fast_url = fast.url("/mirror.bin");
        let primary_url = primary.url("/mirror.bin");
        let fast_bytes = result
            .bytes_by_mirror
            .iter()
            .find(|(url, _)| url == &fast_url)
            .map(|(_, bytes)| *bytes)
            .expect("fast mirror accounted");
        let primary_bytes = result
            .bytes_by_mirror
            .iter()
            .find(|(url, _)| url == &primary_url)
            .map(|(_, bytes)| *bytes)
            .expect("primary mirror accounted");
        assert!(
            fast_bytes > primary_bytes,
            "fast mirror ({fast_bytes}) must beat slow mirror ({primary_bytes})"
        );
        assert!(fast_bytes > 0);
    })
    .await;
}

// ---------------------------------------------------------------------------
// 8. Cross-origin redirect (GitHub release-assets style) drops credentials
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cross_origin_redirect_does_not_forward_authorization_or_cookie() {
    run_with_timeout(async {
        let body = make_body(128 * 1024, 9);
        let target = TestServer::start_with(body.clone()).await;
        target.set_etag(Some("\"release-1\""));
        let origin = TestServer::start_with(Vec::new()).await;
        *origin.state.redirect_to.lock().unwrap() = Some(target.url("/release-assets/file.bin"));

        let tmp = tempfile::tempdir().unwrap();
        let source = Source::new(origin.url("/SebaG15/releases/download/v3/file.bin"))
            .with_authorization("Bearer super-secret-token")
            .with_cookie("session=secret-cookie");
        let mut engine = HttpEngine::new(source, base_options("redirect", tmp.path())).unwrap();
        let result = engine.run().await.expect("redirect download completes");

        assert_eq!(result.blake3, blake3_hex(&body));
        assert_eq!(std::fs::read(&result.path).unwrap(), body);

        // Credentials reach the original origin...
        let origin_requests = origin.requests();
        assert!(!origin_requests.is_empty());
        assert!(origin_requests.iter().any(|request| request
            .headers
            .get("authorization")
            .map(String::as_str)
            == Some("Bearer super-secret-token")));
        // ...but never the redirect target.
        let target_requests = target.requests();
        assert!(!target_requests.is_empty());
        for request in &target_requests {
            assert!(!request.headers.contains_key("authorization"));
            assert!(!request.headers.contains_key("cookie"));
        }
    })
    .await;
}

// ---------------------------------------------------------------------------
// 9. HTML landing page returns HtmlPageNotDirectFile and stores nothing
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn html_page_is_rejected_and_never_saved_as_file() {
    run_with_timeout(async {
        let server = TestServer::start_with(Vec::new()).await;
        *server.state.html.lock().unwrap() =
            Some("<html><body>MediaFire intermediate page</body></html>".to_string());
        let tmp = tempfile::tempdir().unwrap();
        let mut engine = HttpEngine::new(
            Source::new(server.url("/file/abc123/file")),
            base_options("html", tmp.path()),
        )
        .unwrap();
        let err = engine.run().await.expect_err("HTML must be rejected");
        match err {
            EngineError::HtmlPageNotDirectFile { final_url } => {
                assert!(final_url.contains("/file/abc123/file"));
            }
            other => panic!("unexpected error: {other:?}"),
        }
        let entries: Vec<_> = std::fs::read_dir(tmp.path()).unwrap().flatten().collect();
        assert!(entries.is_empty(), "no file or part file must be created");
    })
    .await;
}

// ---------------------------------------------------------------------------
// 10. Pause + engine restart from SQLite WAL resumes only the missing bytes
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pause_and_restart_from_sqlite_resumes_only_missing_bytes() {
    run_with_timeout(async {
        let body = make_body(256 * 1024, 11);
        let server = TestServer::start_with(body.clone()).await;
        server.set_etag(Some("\"resume-1\""));
        server.state.chunk_size.store(8 * 1024, Ordering::SeqCst);
        server.state.chunk_delay_ms.store(5, Ordering::SeqCst);

        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("nexusdm.db");
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut options = base_options("resume", tmp.path());
        options.connections = Some(2);
        options.min_split_size = 32 * 1024;
        options.db_path = Some(db.clone());
        options.events = Some(tx);
        let url = server.url("/resume.bin");

        let mut engine = HttpEngine::new(Source::new(url.clone()), options.clone()).unwrap();
        let control = engine.control();
        let err = drive_until_pause(&mut engine, &control, &mut rx, 64 * 1024)
            .await
            .expect_err("must pause");
        assert!(matches!(err, EngineError::Paused));
        drop(engine);

        let part_path = tmp.path().join("resume.bin.udmpart");
        assert!(part_path.exists());
        let (paused_bytes, checkpoint_segments) = {
            let conn = storage::open_db(&db).unwrap();
            let cp = storage::load_checkpoint(&conn, "resume")
                .unwrap()
                .expect("checkpoint exists");
            assert_eq!(cp.status, "paused");
            assert!(cp.downloaded_bytes > 0);
            assert!(cp.segments.len() >= 2);
            (cp.downloaded_bytes, cp.segments.clone())
        };
        let journal: String = {
            let conn = storage::open_db(&db).unwrap();
            conn.query_row("PRAGMA journal_mode;", [], |row| row.get(0))
                .unwrap()
        };
        assert_eq!(journal.to_ascii_lowercase(), "wal");

        server.state.chunk_delay_ms.store(0, Ordering::SeqCst);
        server.state.bytes_sent.store(0, Ordering::SeqCst);
        server.state.requests.lock().unwrap().clear();

        let mut options2 = options.clone();
        options2.events = None;
        let mut engine2 = HttpEngine::new(Source::new(url), options2).unwrap();
        let result = engine2.run().await.expect("resume completes");

        assert_eq!(result.resumed_from_bytes, paused_bytes);
        assert_eq!(result.bytes_fetched, body.len() as u64 - paused_bytes);
        assert!(result.bytes_fetched < body.len() as u64);
        // Every range requested after resume starts inside a missing region
        // `[cursor, end)` and never inside bytes already stored on disk.
        let resumed_ranges: Vec<(u64, u64)> = server
            .requests()
            .into_iter()
            .filter(|request| request.method == "GET")
            .filter_map(|request| {
                let (start, end) = request
                    .headers
                    .get("range")
                    .and_then(|value| parse_range_header(value))?;
                let end = end.unwrap_or(body.len() as u64 - 1) + 1;
                Some((start, end))
            })
            .collect();
        assert!(!resumed_ranges.is_empty());
        for (start, _) in &resumed_ranges {
            assert!(
                checkpoint_segments
                    .iter()
                    .any(|segment| *start >= segment.cursor && *start < segment.end),
                "range start {start} is not in a missing region"
            );
            assert!(
                !checkpoint_segments
                    .iter()
                    .any(|segment| *start >= segment.start && *start < segment.cursor),
                "range start {start} re-requests already stored bytes"
            );
        }
        // Streams cut at pause can leave extra in-flight bytes on the server
        // side, but every byte fetched came from the server.
        let sent = server.state.bytes_sent.load(Ordering::SeqCst);
        assert!(
            sent >= result.bytes_fetched,
            "server sent {sent} bytes, fetched {}",
            result.bytes_fetched
        );
        assert_eq!(result.blake3, blake3_hex(&body));
        assert_eq!(result.sha256.as_deref(), Some(sha256_hex(&body).as_str()));
        assert_eq!(std::fs::read(&result.path).unwrap(), body);
        assert!(!part_path.exists());

        let conn = storage::open_db(&db).unwrap();
        assert_eq!(
            storage::get_task(&conn, "resume").unwrap().unwrap().status,
            "completed"
        );
        assert!(storage::load_checkpoint(&conn, "resume").unwrap().is_none());
    })
    .await;
}

// ---------------------------------------------------------------------------
// 11. Token bucket limit (> 0 limits, 0 unlimited) + checksum mismatch
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn token_bucket_limits_and_unlimited_is_fast() {
    run_with_timeout(async {
        let body = make_body(128 * 1024, 12);
        let server = TestServer::start_with(body.clone()).await;
        server.state.chunk_size.store(8 * 1024, Ordering::SeqCst);
        let url = server.url("/speed.bin");

        let tmp = tempfile::tempdir().unwrap();
        let mut limited = base_options("limit", tmp.path());
        limited.connections = Some(1);
        limited.min_split_size = 1024 * 1024;
        limited.speed_limit_bps = 128 * 1024;
        let mut engine = HttpEngine::new(Source::new(url.clone()), limited).unwrap();
        let result = engine.run().await.expect("limited download completes");
        assert_eq!(result.blake3, blake3_hex(&body));
        assert!(
            result.elapsed_ms >= 500,
            "128 KiB at 128 KiB/s must take >= 500 ms, took {} ms",
            result.elapsed_ms
        );

        let tmp2 = tempfile::tempdir().unwrap();
        let mut unlimited = base_options("unlimited", tmp2.path());
        unlimited.connections = Some(1);
        unlimited.min_split_size = 1024 * 1024;
        unlimited.speed_limit_bps = 0;
        let mut engine = HttpEngine::new(Source::new(url), unlimited).unwrap();
        let result = engine.run().await.expect("unlimited download completes");
        assert_eq!(result.blake3, blake3_hex(&body));
        assert!(
            result.elapsed_ms < 500,
            "unlimited download must be fast, took {} ms",
            result.elapsed_ms
        );
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn checksum_mismatch_fails_without_renaming_part() {
    run_with_timeout(async {
        let body = make_body(96 * 1024, 13);
        let server = TestServer::start_with(body.clone()).await;
        let url = server.url("/sum.bin");

        let tmp = tempfile::tempdir().unwrap();
        let mut options = base_options("sum", tmp.path());
        options.expected_sha256 = Some("0".repeat(64));
        let mut engine = HttpEngine::new(Source::new(url.clone()), options).unwrap();
        let err = engine.run().await.expect_err("checksum must fail");
        match err {
            EngineError::ChecksumMismatch {
                expected_sha256,
                actual_sha256,
            } => {
                assert_eq!(expected_sha256, "0".repeat(64));
                assert_eq!(actual_sha256, sha256_hex(&body));
            }
            other => panic!("unexpected error: {other:?}"),
        }
        assert!(!tmp.path().join("sum.bin").exists());
        assert!(
            tmp.path().join("sum.bin.udmpart").exists(),
            ".udmpart must be kept on checksum failure"
        );

        // The correct checksum completes the download.
        let tmp2 = tempfile::tempdir().unwrap();
        let mut options = base_options("sum-ok", tmp2.path());
        options.expected_sha256 = Some(sha256_hex(&body));
        let mut engine = HttpEngine::new(Source::new(url), options).unwrap();
        let result = engine.run().await.expect("correct checksum passes");
        assert_eq!(result.sha256.as_deref(), Some(sha256_hex(&body).as_str()));
        assert_eq!(std::fs::read(&result.path).unwrap(), body);
    })
    .await;
}
