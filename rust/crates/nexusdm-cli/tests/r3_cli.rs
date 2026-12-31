//! End-to-end tests for the R3 daemon, JSON-RPC WebSocket server, CLI and the
//! real `nexusdm bridge` framing over stdin/stdout.

use nexusdm_core::native_messaging::{read_frame, write_frame, NATIVE_HOST_NAME};
use nexusdm_core::rpc_client::{self, RpcEndpoint};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const NEXUSDM: &str = env!("CARGO_BIN_EXE_nexusdm");

struct DaemonGuard {
    child: Child,
}

impl Drop for DaemonGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wait_for_state(data_dir: &Path, timeout: Duration) -> Value {
    let path = data_dir.join("runtime_state.json");
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(value) = serde_json::from_str::<Value>(&raw) {
                if value.get("port").and_then(Value::as_u64).is_some() {
                    return value;
                }
            }
        }
        if Instant::now() >= deadline {
            panic!("runtime_state.json no apareció en {}", path.display());
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

fn endpoint_from_state(state: &Value) -> RpcEndpoint {
    RpcEndpoint::for_test(
        state["port"].as_u64().unwrap() as u16,
        state["token"].as_str().unwrap().to_string(),
    )
}

fn call_rpc(endpoint: &RpcEndpoint, method: &str, params: Value) -> Result<Value, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime
        .block_on(rpc_client::call_async(
            endpoint,
            method,
            params,
            Duration::from_secs(30),
        ))
        .map_err(|err| err.to_string())
}

fn nexusdm_cmd(data_dir: &Path, download_dir: &Path) -> Command {
    let mut cmd = Command::new(NEXUSDM);
    cmd.env("NEXUSDM_DATA_DIR", data_dir)
        .env("NEXUSDM_DOWNLOAD_DIR", download_dir);
    cmd
}

fn spawn_daemon(data_dir: &Path, download_dir: &Path, port: Option<u16>) -> DaemonGuard {
    let mut cmd = nexusdm_cmd(data_dir, download_dir);
    cmd.arg("daemon");
    if let Some(port) = port {
        cmd.args(["--port", &port.to_string()]);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let child = cmd.spawn().expect("spawn nexusdm daemon");
    DaemonGuard { child }
}

struct TestHttpServer {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<String>>>,
}

impl TestHttpServer {
    fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }
}

fn start_http_server(body: Vec<u8>, slow: bool) -> TestHttpServer {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let req_clone = Arc::clone(&requests);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let requests = Arc::clone(&req_clone);
            let body = body.clone();
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 2048];
                loop {
                    match stream.read(&mut tmp) {
                        Ok(0) => return,
                        Ok(n) => {
                            buf.extend_from_slice(&tmp[..n]);
                            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                        Err(_) => return,
                    }
                }
                let head = String::from_utf8_lossy(&buf);
                let first = head.lines().next().unwrap_or("");
                let method = first.split_whitespace().next().unwrap_or("");
                let path = first.split_whitespace().nth(1).unwrap_or("").to_string();
                requests.lock().unwrap().push(format!("{method} {path}"));
                if method == "HEAD" {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    return;
                }
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                if slow {
                    for chunk in body.chunks(16 * 1024) {
                        if stream.write_all(chunk).is_err() {
                            return;
                        }
                        let _ = stream.flush();
                        std::thread::sleep(Duration::from_millis(30));
                    }
                } else {
                    let _ = stream.write_all(&body);
                }
            });
        }
    });
    TestHttpServer { addr, requests }
}

fn run_nexusdm_json(data_dir: &Path, download_dir: &Path, args: &[&str]) -> Value {
    let output = nexusdm_cmd(data_dir, download_dir)
        .arg("--json")
        .args(args)
        .output()
        .expect("run nexusdm");
    assert!(
        output.status.success(),
        "nexusdm {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("json stdout")
}

fn wait_task_status(
    endpoint: &RpcEndpoint,
    task_id: &str,
    wanted: &[&str],
    timeout: Duration,
) -> Value {
    let deadline = Instant::now() + timeout;
    loop {
        let task =
            call_rpc(endpoint, "task.status", json!({"task_id": task_id})).expect("task.status");
        let status = task["status"].as_str().unwrap_or("");
        if wanted.contains(&status) {
            return task;
        }
        if Instant::now() >= deadline {
            panic!("task {task_id} stayed in {status}: {task}");
        }
        std::thread::sleep(Duration::from_millis(60));
    }
}

#[test]
fn daemon_rpc_cli_and_bridge_work_end_to_end() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let download_dir = tmp.path().join("Downloads");
    std::fs::create_dir_all(&download_dir).unwrap();

    let payload: Vec<u8> = (0..(200 * 1024)).map(|i| (i % 251) as u8).collect();
    let server = start_http_server(payload.clone(), false);

    let _daemon = spawn_daemon(&data_dir, &download_dir, Some(0));
    let state = wait_for_state(&data_dir, Duration::from_secs(15));
    assert!(state["port"].as_u64().unwrap() > 0);
    let endpoint = endpoint_from_state(&state);

    // ping + router.explain + sidecars + hardware + speed limit.
    let pong = call_rpc(&endpoint, "ping", json!({})).unwrap();
    assert_eq!(pong["pong"], true);
    assert_eq!(pong["version"], "3.0.0");

    let explain = call_rpc(
        &endpoint,
        "router.explain",
        json!({"url": "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567"}),
    )
    .unwrap();
    assert_eq!(explain["engine"], "librqbit");
    assert_eq!(explain["chain_label"], "Auto: librqbit");

    let sidecars = call_rpc(&endpoint, "sidecars.status", json!({})).unwrap();
    assert_eq!(sidecars["sidecars"].as_array().unwrap().len(), 6);
    let hardware = call_rpc(&endpoint, "hardware.status", json!({})).unwrap();
    assert_eq!(
        hardware["download_dir"].as_str().unwrap(),
        download_dir.to_string_lossy()
    );
    let limit = call_rpc(&endpoint, "speed_limit.set", json!({"limit_kib": 0})).unwrap();
    assert_eq!(limit["bytes_per_sec"], 0);
    assert_eq!(limit["unlimited"], true);

    // task.probe_confirm returns real metadata and suggested category folder.
    let url = server.url("/files/sample.bin?token=abc");
    let probe = call_rpc(&endpoint, "task.probe_confirm", json!({"url": url})).unwrap();
    assert_eq!(probe["filename"], "sample.bin");
    assert_eq!(probe["total_bytes"], payload.len() as u64);
    // The test server does not honour Range, so the probe must report no resume.
    assert_eq!(probe["resumable"], false);
    assert_eq!(probe["engine"], "native_http");
    assert_eq!(probe["category"], "otros");
    assert!(probe["suggested_dir"].as_str().unwrap().ends_with("Otros"));

    // CLI task.add -> completed download with real file.
    let added = run_nexusdm_json(
        &data_dir,
        &download_dir,
        &["add", &url, "--filename", "sample.bin"],
    );
    let task_id = added["task_id"].as_str().unwrap().to_string();
    assert_eq!(added["status"], "queued");
    let done = wait_task_status(&endpoint, &task_id, &["completed"], Duration::from_secs(20));
    assert_eq!(done["downloaded_bytes"], payload.len() as u64);
    assert_eq!(done["chain_label"], "Auto: Motor Nativo");
    assert_eq!(
        added["dest_dir"],
        download_dir.join("Otros").to_string_lossy().as_ref()
    );
    let downloaded = std::fs::read(download_dir.join("Otros").join("sample.bin")).unwrap();
    assert_eq!(downloaded, payload);

    // CLI list/status see the task.
    let list = run_nexusdm_json(&data_dir, &download_dir, &["list"]);
    assert!(list["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|task| task["task_id"] == task_id));
    let status = run_nexusdm_json(&data_dir, &download_dir, &["status", &task_id]);
    assert_eq!(status["status"], "completed");

    // clear-completed removes it.
    let cleared = run_nexusdm_json(&data_dir, &download_dir, &["clear-completed"]);
    assert!(cleared["removed"].as_u64().unwrap() >= 1);

    // nexusdm bridge (real <I framing) talks to the live daemon and prefers finalUrl.
    // This test covers the direct queue path, so browser confirmation is off.
    std::fs::write(
        data_dir.join("gui_settings.json"),
        br#"{"confirm_browser_downloads": false}"#,
    )
    .unwrap();
    let mut bridge = nexusdm_cmd(&data_dir, &download_dir)
        .arg("bridge")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let final_url = server.url("/final/setup.exe?sp=r&sig=abc");
    {
        let stdin = bridge.stdin.as_mut().unwrap();
        write_frame(stdin, &json!({"type": "ping"})).unwrap();
        write_frame(
            stdin,
            &json!({
                "url": "https://github.com/SebaG15/Ultra-Download-Manager/releases/download/v3/setup.exe",
                "finalUrl": final_url,
                "suggested_filename": "setup.exe",
                "host": NATIVE_HOST_NAME
            }),
        )
        .unwrap();
        stdin.flush().unwrap();
    }
    let output = bridge.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut cursor = std::io::Cursor::new(output.stdout.clone());
    let ping = read_frame(&mut cursor).unwrap().unwrap();
    assert_eq!(ping["ok"], true);
    assert_eq!(ping["daemon"], true);
    let queued = read_frame(&mut cursor).unwrap().unwrap();
    assert_eq!(queued["ok"], true, "{queued}");
    assert_eq!(queued["queued"], true);
    assert_eq!(queued["daemon"], true);
    assert_eq!(queued["filename"], "setup.exe");
    assert_eq!(
        queued["dest_dir"],
        download_dir.join("Programas").to_string_lossy().as_ref()
    );
    assert!(read_frame(&mut cursor).unwrap().is_none());
    let bridge_task = queued["task_id"].as_str().unwrap().to_string();
    let bridge_done = wait_task_status(
        &endpoint,
        &bridge_task,
        &["completed"],
        Duration::from_secs(20),
    );
    assert_eq!(bridge_done["downloaded_bytes"], payload.len() as u64);
    assert!(
        server
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|request| request.contains("/final/setup.exe")),
        "the engine must use finalUrl for signed redirects: {:?}",
        server.requests.lock().unwrap()
    );

    // remove deletes the task from the daemon.
    let removed = call_rpc(
        &endpoint,
        "task.remove",
        json!({"task_id": bridge_task, "delete_file": true}),
    )
    .unwrap();
    assert_eq!(removed["ok"], true);
    assert!(!download_dir.join("Programas").join("setup.exe").exists());
    assert!(call_rpc(&endpoint, "task.status", json!({"task_id": bridge_task})).is_err());
}

#[test]
fn pause_resume_and_cancel_real_http_task() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let download_dir = tmp.path().join("Downloads");
    std::fs::create_dir_all(&download_dir).unwrap();
    let payload: Vec<u8> = (0..(512 * 1024)).map(|i| (i % 239) as u8).collect();
    let server = start_http_server(payload.clone(), true);

    let _daemon = spawn_daemon(&data_dir, &download_dir, Some(0));
    let state = wait_for_state(&data_dir, Duration::from_secs(15));
    let endpoint = endpoint_from_state(&state);

    let added = call_rpc(
        &endpoint,
        "task.add",
        json!({"url": server.url("/slow/one.bin"), "filename": "one.bin"}),
    )
    .unwrap();
    let task_id = added["task_id"].as_str().unwrap().to_string();
    wait_task_status(
        &endpoint,
        &task_id,
        &["downloading"],
        Duration::from_secs(10),
    );
    std::thread::sleep(Duration::from_millis(120));
    let paused = call_rpc(&endpoint, "task.pause", json!({"task_id": task_id})).unwrap();
    assert_eq!(paused["task_id"], task_id.as_str());
    let paused = wait_task_status(&endpoint, &task_id, &["paused"], Duration::from_secs(10));
    assert_eq!(paused["status"], "paused");
    let _part_exists = download_dir.join("Otros").join("one.bin.udmpart").exists();

    let resumed = call_rpc(&endpoint, "task.resume", json!({"task_id": task_id})).unwrap();
    assert_eq!(resumed["task_id"], task_id.as_str());
    let done = wait_task_status(&endpoint, &task_id, &["completed"], Duration::from_secs(25));
    assert_eq!(done["downloaded_bytes"], payload.len() as u64);
    assert_eq!(
        std::fs::read(download_dir.join("Otros").join("one.bin")).unwrap(),
        payload
    );

    // Cancel a slow task mid-flight.
    let added = call_rpc(
        &endpoint,
        "task.add",
        json!({"url": server.url("/slow/two.bin"), "filename": "two.bin"}),
    )
    .unwrap();
    let second = added["task_id"].as_str().unwrap().to_string();
    wait_task_status(
        &endpoint,
        &second,
        &["downloading"],
        Duration::from_secs(10),
    );
    call_rpc(&endpoint, "task.cancel", json!({"task_id": second})).unwrap();
    let cancelled = wait_task_status(&endpoint, &second, &["cancelled"], Duration::from_secs(10));
    assert_eq!(cancelled["status"], "cancelled");
}

#[test]
fn daemon_falls_back_to_ephemeral_port_when_6810_is_busy() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let download_dir = tmp.path().join("Downloads");
    std::fs::create_dir_all(&download_dir).unwrap();

    // Occupy 6810 if it is free; if the CI machine already uses it the daemon
    // must fall back all the same.
    let occupied = TcpListener::bind(("127.0.0.1", 6810)).ok();
    let _daemon = spawn_daemon(&data_dir, &download_dir, None);
    let state = wait_for_state(&data_dir, Duration::from_secs(15));
    let port = state["port"].as_u64().unwrap() as u16;
    assert!(port > 0);
    if occupied.is_some() {
        assert_ne!(port, 6810, "must fall back to a free ephemeral port");
    }
    let endpoint = endpoint_from_state(&state);
    let pong = call_rpc(&endpoint, "ping", json!({})).unwrap();
    assert_eq!(pong["pong"], true);

    let list = run_nexusdm_json(&data_dir, &download_dir, &["list"]);
    assert_eq!(list["count"], 0);

    let mut bridge = nexusdm_cmd(&data_dir, &download_dir)
        .arg("bridge")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = bridge.stdin.as_mut().unwrap();
        write_frame(stdin, &json!({"type": "ping"})).unwrap();
        stdin.flush().unwrap();
    }
    let output = bridge.wait_with_output().unwrap();
    assert!(output.status.success());
    let mut cursor = std::io::Cursor::new(output.stdout);
    let ping = read_frame(&mut cursor).unwrap().unwrap();
    assert_eq!(ping["ok"], true);
    assert_eq!(ping["daemon"], true);
}

#[test]
fn explain_and_sidecars_work_without_daemon() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let download_dir = tmp.path().join("Downloads");
    std::fs::create_dir_all(&download_dir).unwrap();

    let html = run_nexusdm_json(
        &data_dir,
        &download_dir,
        &["explain", "https://www.youtube.com/watch?v=abc"],
    );
    assert_eq!(html["engine"], "yt_dlp");

    let sidecars = run_nexusdm_json(&data_dir, &download_dir, &["sidecars"]);
    assert_eq!(sidecars["version"], "3.0.0");
    let items = sidecars["sidecars"].as_array().unwrap();
    assert_eq!(items.len(), 6);
    for item in items {
        assert!(item.get("origin").is_some());
        assert!(item.get("available").is_some());
        assert!(!(item["available"] == true && item["version"].is_null()));
    }
}

fn base64_decode(input: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in input.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => panic!("invalid base64"),
        };
        buffer = (buffer << 6) | value as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xff) as u8);
        }
    }
    out
}

#[test]
fn install_browser_hosts_dry_run_matches_extension_manifests() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let download_dir = tmp.path().join("Downloads");
    std::fs::create_dir_all(&download_dir).unwrap();

    let report = run_nexusdm_json(
        &data_dir,
        &download_dir,
        &["install-browser-hosts", "--dry-run"],
    );
    assert_eq!(report["dry_run"], true);
    assert_eq!(report["host_name"], NATIVE_HOST_NAME);
    assert!(report["host_path"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .ends_with(if cfg!(windows) {
            "nexusdm.exe"
        } else {
            "nexusdm"
        }));

    // Expected Chromium ID derived independently from manifest.chromium.json.
    let extension_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../extension");
    let chromium_manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(extension_dir.join("manifest.chromium.json")).unwrap(),
    )
    .unwrap();
    let key = chromium_manifest["key"].as_str().unwrap();
    let digest = Sha256::digest(base64_decode(key));
    let mut expected_id = String::new();
    for byte in &digest[..16] {
        expected_id.push((b'a' + (byte >> 4)) as char);
        expected_id.push((b'a' + (byte & 0x0f)) as char);
    }
    let firefox_manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(extension_dir.join("manifest.firefox.json")).unwrap(),
    )
    .unwrap();
    let expected_gecko = firefox_manifest["browser_specific_settings"]["gecko"]["id"]
        .as_str()
        .unwrap();

    assert_eq!(report["chromium_extension_id"], expected_id.as_str());
    assert_eq!(report["firefox_gecko_id"], expected_gecko);

    let entries = report["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 11);
    let mut seen = Vec::new();
    for entry in entries {
        seen.push(entry["browser"].as_str().unwrap().to_string());
        if entry["family"] == "chromium" {
            assert_eq!(
                entry["manifest"]["allowed_origins"][0],
                format!("chrome-extension://{expected_id}/")
            );
        } else {
            assert_eq!(entry["manifest"]["allowed_extensions"][0], expected_gecko);
        }
        assert_eq!(entry["manifest"]["name"], NATIVE_HOST_NAME);
        assert_eq!(entry["manifest"]["type"], "stdio");
    }
    for browser in [
        "Chrome",
        "Chromium",
        "Brave",
        "Edge",
        "Vivaldi",
        "Opera",
        "Firefox",
        "LibreWolf",
        "Waterfox",
        "Floorp",
        "Zen",
    ] {
        assert!(seen.iter().any(|b| b == browser), "missing {browser}");
    }

    let uninstall = run_nexusdm_json(
        &data_dir,
        &download_dir,
        &["uninstall-browser-hosts", "--dry-run"],
    );
    assert_eq!(uninstall["entries"].as_array().unwrap().len(), 11);
}
