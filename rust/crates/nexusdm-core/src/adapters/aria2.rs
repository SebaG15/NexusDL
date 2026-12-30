//! `aria2c` adapter: one lazy RPC daemon bound to `127.0.0.1` with the RPC
//! secret stored in a temporary `0600` config file (never in argv or logs).
//!
//! `--out` is always a basename relative to `--dir`. An absolute filename is
//! split into its parent directory and basename.

use super::{clean_command, redact_secrets, TempSecretFile};
use crate::http_transport;
use crate::sanitize::sanitize_filename;
use crate::sidecars::{clean_subprocess_env, SidecarError};
use reqwest::Client;
use serde_json::{json, Value};
use std::fmt;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

pub const RPC_READY_TIMEOUT: Duration = Duration::from_secs(10);

/// Splits a filename into `(dir, basename)` so `aria2c --out` is always a
/// relative basename. Absolute paths move their parent to `--dir`.
pub fn aria2_target(dest_dir: &Path, filename: &str) -> (PathBuf, String) {
    let trimmed = filename.trim();
    let bytes = trimmed.as_bytes();
    let is_absolute = trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':');
    if is_absolute {
        if let Some(index) = trimmed.rfind(['/', '\\']) {
            let parent = &trimmed[..index];
            let base = &trimmed[index + 1..];
            let out = sanitize_filename(base);
            let dir = if parent.is_empty() {
                dest_dir.to_path_buf()
            } else {
                PathBuf::from(parent)
            };
            return (dir, out);
        }
    }
    (dest_dir.to_path_buf(), sanitize_filename(trimmed))
}

/// RPC config file contents. The secret only lives in this `0600` file.
pub fn conf_contents(port: u16, secret: &str) -> String {
    format!(
        "enable-rpc=true\nrpc-listen-all=false\nrpc-listen-port={port}\nrpc-allow-origin-all=false\nrpc-secret={secret}\ncontinue=true\nquiet=true\n"
    )
}

/// Arguments for `aria2c`: only the config path, never the secret.
pub fn conf_args(conf_path: &Path) -> Vec<String> {
    vec![
        "--no-conf=true".to_string(),
        "--conf-path".to_string(),
        conf_path.to_string_lossy().to_string(),
    ]
}

pub fn pick_free_port() -> std::io::Result<u16> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.local_addr().map(|addr| addr.port())
}

#[derive(Clone)]
pub struct Aria2Client {
    client: Client,
    endpoint: String,
    secret: String,
}

impl fmt::Debug for Aria2Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Aria2Client")
            .field("endpoint", &self.endpoint)
            .field("secret", &"<redacted>")
            .finish()
    }
}

impl Aria2Client {
    pub fn for_port(port: u16, secret: String) -> Result<Self, SidecarError> {
        let client = http_transport::build_client("UltraDownloadManager-aria2")
            .map_err(|e| SidecarError::Spawn(e.to_string()))?;
        Ok(Self {
            client,
            endpoint: format!("http://127.0.0.1:{port}/jsonrpc"),
            secret,
        })
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    fn redact(&self, text: &str) -> String {
        redact_secrets(text, &[&self.secret, &format!("token:{}", self.secret)])
    }

    /// Calls one JSON-RPC method, prepending `token:<secret>` to params.
    pub async fn call(&self, method: &str, params: Vec<Value>) -> Result<Value, SidecarError> {
        let mut full = Vec::with_capacity(params.len() + 1);
        full.push(Value::String(format!("token:{}", self.secret)));
        full.extend(params);
        let body = json!({
            "jsonrpc": "2.0",
            "id": "nexusdm",
            "method": method,
            "params": full,
        });
        let response = self
            .client
            .post(&self.endpoint)
            .json(&body)
            .send()
            .await
            .map_err(|err| SidecarError::Spawn(self.redact(&err.without_url().to_string())))?;
        let text = response
            .text()
            .await
            .map_err(|err| SidecarError::Spawn(self.redact(&err.without_url().to_string())))?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|_| SidecarError::InvalidOutput(self.redact(&text)))?;
        if let Some(error) = value.get("error") {
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("error RPC de aria2");
            return Err(SidecarError::InvalidOutput(self.redact(message)));
        }
        Ok(value.get("result").cloned().unwrap_or(Value::Null))
    }

    pub async fn get_version(&self) -> Result<Value, SidecarError> {
        self.call("aria2.getVersion", Vec::new()).await
    }

    pub async fn add_uri(
        &self,
        url: &str,
        dest_dir: &Path,
        filename: &str,
    ) -> Result<String, SidecarError> {
        let (dir, out) = aria2_target(dest_dir, filename);
        let options = json!({
            "dir": dir.to_string_lossy(),
            "out": out,
            "continue": "true",
            "auto-file-renaming": "false",
        });
        let result = self
            .call("aria2.addUri", vec![json!([url]), options])
            .await?;
        result
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| SidecarError::InvalidOutput("aria2 no devolvió un GID".to_string()))
    }

    pub async fn tell_status(&self, gid: &str) -> Result<Value, SidecarError> {
        self.call("aria2.tellStatus", vec![json!(gid)]).await
    }

    pub async fn pause(&self, gid: &str) -> Result<Value, SidecarError> {
        self.call("aria2.pause", vec![json!(gid)]).await
    }

    pub async fn unpause(&self, gid: &str) -> Result<Value, SidecarError> {
        self.call("aria2.unpause", vec![json!(gid)]).await
    }

    pub async fn remove(&self, gid: &str) -> Result<Value, SidecarError> {
        self.call("aria2.forceRemove", vec![json!(gid)]).await
    }

    pub async fn shutdown(&self) -> Result<Value, SidecarError> {
        self.call("aria2.forceShutdown", Vec::new()).await
    }
}

struct Aria2Running {
    child: Child,
    port: u16,
    secret: String,
    _conf: TempSecretFile,
}

impl Drop for Aria2Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // `conf` is dropped after this and removes the 0600 file.
    }
}

/// Lazy single aria2 RPC daemon. No process starts until the first request.
pub struct Aria2Daemon {
    binary: PathBuf,
    state: Option<Aria2Running>,
}

impl Aria2Daemon {
    pub fn new(binary: PathBuf) -> Self {
        Self {
            binary,
            state: None,
        }
    }

    pub fn is_running(&mut self) -> bool {
        if let Some(running) = &mut self.state {
            match running.child.try_wait() {
                Ok(Some(_)) => {
                    self.state = None;
                    false
                }
                Ok(None) => true,
                Err(_) => {
                    self.state = None;
                    false
                }
            }
        } else {
            false
        }
    }

    pub fn pid(&self) -> Option<u32> {
        self.state.as_ref().map(|r| r.child.id())
    }

    /// Starts the daemon if needed and returns a client for it.
    pub async fn client(&mut self) -> Result<Aria2Client, SidecarError> {
        if let Some(running) = &self.state {
            return Aria2Client::for_port(running.port, running.secret.clone());
        }
        let port = pick_free_port().map_err(|e| SidecarError::Io(e.to_string()))?;
        let secret = random_hex(24);
        let conf = TempSecretFile::create(conf_contents(port, &secret).as_bytes())
            .map_err(|e| SidecarError::Io(e.to_string()))?;
        let mut cmd = clean_command(&self.binary);
        cmd.args(conf_args(conf.path()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        clean_subprocess_env(&mut cmd);
        let mut child = cmd
            .spawn()
            .map_err(|e| SidecarError::Spawn(format!("aria2c: {e}")))?;

        let client = Aria2Client::for_port(port, secret.clone())?;
        let deadline = Instant::now() + RPC_READY_TIMEOUT;
        loop {
            if let Ok(Some(status)) = child.try_wait() {
                let _ = status;
                return Err(SidecarError::Spawn(
                    "aria2c terminó antes de iniciar el RPC".to_string(),
                ));
            }
            if client.get_version().await.is_ok() {
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err(SidecarError::Spawn(
                    "aria2c no respondió al RPC a tiempo".to_string(),
                ));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        self.state = Some(Aria2Running {
            child,
            port,
            secret,
            _conf: conf,
        });
        Ok(client)
    }

    /// Stops the daemon and removes its temporary 0600 config file.
    pub async fn shutdown(&mut self) {
        if let Some(running) = self.state.take() {
            if let Ok(client) = Aria2Client::for_port(running.port, running.secret.clone()) {
                let _ = client.shutdown().await;
            }
            drop(running);
        }
    }
}

impl Drop for Aria2Daemon {
    fn drop(&mut self) {
        if let Some(mut running) = self.state.take() {
            let _ = running.child.kill();
            let _ = running.child.wait();
        }
    }
}

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    if getrandom::fill(&mut buf).is_err() {
        let seed = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let hash = blake3::hash(seed.as_bytes());
        return hash.to_hex().chars().take(bytes * 2).collect();
    }
    let mut out = String::with_capacity(bytes * 2);
    for byte in buf {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener as StdListener;
    use std::sync::{Arc, Mutex};

    #[test]
    fn normalizes_absolute_filename_to_dir_and_basename() {
        // Build a real absolute path for the host OS (Windows needs a drive).
        let out_dir = std::env::temp_dir().join("nexusdm-aria2-out");
        let archive = out_dir.join("file.zip");
        let (dir, out) = aria2_target(
            Path::new("/home/user/Downloads"),
            &archive.to_string_lossy(),
        );
        assert_eq!(dir, out_dir);
        assert_eq!(out, "file.zip");

        let (dir, out) = aria2_target(Path::new("/home/user/Downloads"), "report.pdf");
        assert_eq!(dir, Path::new("/home/user/Downloads"));
        assert_eq!(out, "report.pdf");

        let (dir, out) = aria2_target(Path::new("/downloads"), "..\\..\\evil/CON.zip");
        assert_eq!(dir, PathBuf::from("/downloads"));
        assert_eq!(out, "_CON.zip");
        assert!(!out.contains('/') && !out.contains('\\'));

        let (dir, out) = aria2_target(Path::new("/downloads"), "C:\\Users\\Seba\\setup.exe");
        assert_eq!(out, "setup.exe");
        assert!(!out.contains(':') && !out.contains('\\'));
        let _ = dir;
    }

    #[test]
    fn conf_holds_secret_and_never_appears_in_argv() {
        let conf = conf_contents(6831, "super-secret-token");
        assert!(conf.contains("rpc-listen-port=6831"));
        assert!(conf.contains("rpc-secret=super-secret-token"));
        assert!(conf.contains("rpc-listen-all=false"));
        let args = conf_args(Path::new("/tmp/aria.conf"));
        assert!(!args.iter().any(|a| a.contains("super-secret-token")));
        assert!(args.contains(&"/tmp/aria.conf".to_string()));
    }

    #[test]
    fn daemon_is_lazy_until_first_request() {
        let mut daemon = Aria2Daemon::new(PathBuf::from("/nonexistent/aria2c"));
        assert!(!daemon.is_running());
        assert_eq!(daemon.pid(), None);
    }

    #[tokio::test]
    async fn client_sends_token_and_uses_dir_and_basename_against_mock_rpc() {
        let listener = StdListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let seen: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_clone = Arc::clone(&seen);
        let server = std::thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                // Read headers + body.
                let header_end;
                loop {
                    let n = stream.read(&mut chunk).unwrap();
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = pos + 4;
                        break;
                    }
                }
                let headers = String::from_utf8_lossy(&buf[..header_end]).to_string();
                let content_len = headers
                    .lines()
                    .find_map(|line| {
                        let lower = line.to_ascii_lowercase();
                        lower
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                while buf.len() < header_end + content_len {
                    let n = stream.read(&mut chunk).unwrap();
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let body: Value =
                    serde_json::from_slice(&buf[header_end..header_end + content_len])
                        .unwrap_or(Value::Null);
                seen_clone.lock().unwrap().push(body.clone());
                let result = if body["method"] == "aria2.addUri" {
                    json!("gid-123")
                } else {
                    json!({"version": "1.37.0"})
                };
                let reply = json!({"jsonrpc":"2.0","id": body["id"], "result": result});
                let payload = serde_json::to_vec(&reply).unwrap();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                stream.write_all(response.as_bytes()).unwrap();
                stream.write_all(&payload).unwrap();
                stream.flush().unwrap();
            }
        });

        let client = Aria2Client::for_port(addr.port(), "tok-abc".to_string()).unwrap();
        let version = client.get_version().await.unwrap();
        assert_eq!(version["version"], "1.37.0");
        let abs_dir = std::env::temp_dir().join("nexusdm-aria2-abs");
        let abs_file = abs_dir.join("file.zip");
        let gid = client
            .add_uri(
                "https://example.com/file.zip",
                Path::new("/downloads"),
                &abs_file.to_string_lossy(),
            )
            .await
            .unwrap();
        assert_eq!(gid, "gid-123");
        let _ = client.pause("gid-123").await.unwrap();
        server.join().unwrap();

        let calls = seen.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0]["params"][0], "token:tok-abc");
        assert_eq!(calls[1]["method"], "aria2.addUri");
        assert_eq!(calls[1]["params"][0], "token:tok-abc");
        assert_eq!(calls[1]["params"][1][0], "https://example.com/file.zip");
        assert_eq!(
            calls[1]["params"][2]["dir"],
            abs_dir.to_string_lossy().as_ref()
        );
        assert_eq!(calls[1]["params"][2]["out"], "file.zip");
        assert!(!calls[1]["params"][2]["out"].as_str().unwrap().contains('/'));
    }

    #[tokio::test]
    async fn missing_binary_fails_without_hanging() {
        let mut daemon = Aria2Daemon::new(PathBuf::from("/nonexistent/nexusdm-aria2c"));
        let err = daemon.client().await.unwrap_err();
        assert!(matches!(err, SidecarError::Spawn(_)));
        assert!(!daemon.is_running());
    }
}
