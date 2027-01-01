//! `rclone` adapter: lazy `rclone rcd` on `127.0.0.1` and a small RC client
//! for cloud remotes (`gdrive:`, `s3:`, `mega:`, `webdav:`, `onedrive:`, ...).

use super::{clean_command, TempSecretFile};
use crate::http_transport;
use crate::sidecars::{clean_subprocess_env, SidecarError};
use reqwest::Client;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub const RC_READY_TIMEOUT: Duration = Duration::from_secs(15);

/// Normalizes `rclone://remote/path` into rclone's `remote:path` syntax.
pub fn normalize_rclone_spec(input: &str) -> String {
    if let Some(rest) = input.strip_prefix("rclone://") {
        if rest.contains(':') {
            return rest.to_string();
        }
        if let Some((remote, path)) = rest.split_once('/') {
            return format!("{remote}:{path}");
        }
        return format!("{rest}:");
    }
    input.to_string()
}

/// Splits a remote spec into `(srcFs, srcRemote)` for the RC API.
pub fn remote_target(spec: &str) -> Result<(String, String, bool), SidecarError> {
    let normalized = normalize_rclone_spec(spec);
    let Some((remote, path)) = normalized.split_once(':') else {
        return Err(SidecarError::InvalidOutput(
            "ruta remota sin nombre de remote (ej. gdrive:carpeta/archivo)".to_string(),
        ));
    };
    if remote.trim().is_empty() {
        return Err(SidecarError::InvalidOutput(
            "ruta remota sin nombre de remote".to_string(),
        ));
    }
    let path = path.trim_start_matches('/');
    if path.is_empty() || path.ends_with('/') {
        let fs = format!("{remote}:{path}");
        return Ok((fs, String::new(), true));
    }
    match path.rsplit_once('/') {
        Some((dir, file)) if !file.is_empty() => {
            let fs = if dir.is_empty() {
                format!("{remote}:")
            } else {
                format!("{remote}:{dir}")
            };
            Ok((fs, file.to_string(), false))
        }
        _ => Ok((format!("{remote}:"), path.to_string(), false)),
    }
}

pub fn pick_free_port() -> std::io::Result<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    listener.local_addr().map(|addr| addr.port())
}

#[derive(Clone)]
pub struct RcloneClient {
    client: Client,
    endpoint: String,
}

impl RcloneClient {
    pub fn for_port(port: u16) -> Result<Self, SidecarError> {
        let client = http_transport::build_client("NexusDownloadManager-rclone")
            .map_err(|e| SidecarError::Spawn(e.to_string()))?;
        Ok(Self {
            client,
            endpoint: format!("http://127.0.0.1:{port}"),
        })
    }

    pub async fn call(&self, method: &str, body: Value) -> Result<Value, SidecarError> {
        let url = format!("{}/{method}", self.endpoint);
        let response = self
            .client
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|err| SidecarError::Spawn(err.without_url().to_string()))?;
        let text = response
            .text()
            .await
            .map_err(|err| SidecarError::Spawn(err.without_url().to_string()))?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|_| SidecarError::InvalidOutput(text.chars().take(240).collect()))?;
        if response_status_is_error(&value) {
            return Err(SidecarError::InvalidOutput(
                value
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("error RC de rclone")
                    .to_string(),
            ));
        }
        Ok(value)
    }

    /// Builds the RC request for copying a remote file or folder into
    /// `dest_dir`. Returns `(method, body)`.
    pub fn copy_request(spec: &str, dest_dir: &Path) -> Result<(String, Value), SidecarError> {
        let (src_fs, src_remote, is_dir) = remote_target(spec)?;
        let dst_fs = dest_dir.to_string_lossy().to_string();
        if is_dir {
            Ok((
                "sync/copy".to_string(),
                json!({"srcFs": src_fs, "dstFs": dst_fs}),
            ))
        } else {
            Ok((
                "operations/copyfile".to_string(),
                json!({
                    "srcFs": src_fs,
                    "srcRemote": src_remote,
                    "dstFs": dst_fs,
                    "dstRemote": src_remote,
                }),
            ))
        }
    }

    pub async fn copy_path(&self, spec: &str, dest_dir: &Path) -> Result<Value, SidecarError> {
        let (method, body) = Self::copy_request(spec, dest_dir)?;
        self.call(&method, body).await
    }
}

fn response_status_is_error(value: &Value) -> bool {
    value.get("error").is_some_and(|e| !e.is_null())
}

struct RcloneRunning {
    child: Child,
    port: u16,
    _log: TempSecretFile,
}

impl Drop for RcloneRunning {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Lazy `rclone rcd` daemon. No process starts until the first cloud task.
pub struct RcloneDaemon {
    binary: PathBuf,
    state: Option<RcloneRunning>,
}

impl RcloneDaemon {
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

    pub async fn client(&mut self) -> Result<RcloneClient, SidecarError> {
        if let Some(running) = &self.state {
            return RcloneClient::for_port(running.port);
        }
        let port = pick_free_port().map_err(|e| SidecarError::Io(e.to_string()))?;
        let log = TempSecretFile::create(b"").map_err(|e| SidecarError::Io(e.to_string()))?;
        let mut cmd = clean_command(&self.binary);
        cmd.arg("rcd")
            .arg(format!("--rc-addr=127.0.0.1:{port}"))
            .arg("--rc-no-auth")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        clean_subprocess_env(&mut cmd);
        let mut child = cmd
            .spawn()
            .map_err(|e| SidecarError::Spawn(format!("rclone: {e}")))?;
        let client = RcloneClient::for_port(port)?;
        let deadline = Instant::now() + RC_READY_TIMEOUT;
        loop {
            if let Ok(Some(_)) = child.try_wait() {
                return Err(SidecarError::Spawn(
                    "rclone rcd terminó antes de iniciar".to_string(),
                ));
            }
            if client.call("core/version", json!({})).await.is_ok() {
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err(SidecarError::Spawn(
                    "rclone rcd no respondió a tiempo".to_string(),
                ));
            }
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
        self.state = Some(RcloneRunning {
            child,
            port,
            _log: log,
        });
        Ok(client)
    }

    pub fn shutdown(&mut self) {
        self.state.take();
    }
}

/// Builds the `rclone rcd` command (for tests and logging, never secrets).
pub fn rcd_command(binary: &Path, port: u16) -> Command {
    let mut cmd = Command::new(binary);
    cmd.arg("rcd")
        .arg(format!("--rc-addr=127.0.0.1:{port}"))
        .arg("--rc-no-auth");
    clean_subprocess_env(&mut cmd);
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_rclone_scheme_and_parses_remotes() {
        assert_eq!(
            normalize_rclone_spec("rclone://gdrive/folder/file.mkv"),
            "gdrive:folder/file.mkv"
        );
        assert_eq!(normalize_rclone_spec("rclone://s3"), "s3:");
        assert_eq!(
            normalize_rclone_spec("gdrive:folder/file.mkv"),
            "gdrive:folder/file.mkv"
        );

        let (fs, remote, is_dir) = remote_target("gdrive:folder/file.mkv").unwrap();
        assert_eq!(fs, "gdrive:folder");
        assert_eq!(remote, "file.mkv");
        assert!(!is_dir);

        let (fs, remote, is_dir) = remote_target("s3:bucket/prefix/").unwrap();
        assert_eq!(fs, "s3:bucket/prefix/");
        assert_eq!(remote, "");
        assert!(is_dir);

        assert!(remote_target("no-remote-here").is_err());
    }

    #[test]
    fn builds_copy_requests_for_files_and_folders() {
        let (method, body) =
            RcloneClient::copy_request("onedrive:docs/report.pdf", Path::new("/downloads"))
                .unwrap();
        assert_eq!(method, "operations/copyfile");
        assert_eq!(body["srcFs"], "onedrive:docs");
        assert_eq!(body["srcRemote"], "report.pdf");
        assert_eq!(body["dstFs"], "/downloads");
        assert_eq!(body["dstRemote"], "report.pdf");

        let (method, body) =
            RcloneClient::copy_request("mega:backup/photos/", Path::new("/downloads")).unwrap();
        assert_eq!(method, "sync/copy");
        assert_eq!(body["srcFs"], "mega:backup/photos/");
    }

    #[test]
    fn daemon_is_lazy_and_rcd_args_contain_no_secret() {
        let mut daemon = RcloneDaemon::new(PathBuf::from("/opt/bin/rclone"));
        assert!(!daemon.is_running());
        let cmd = rcd_command(Path::new("/opt/bin/rclone"), 6832);
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert_eq!(args[0], "rcd");
        assert!(args.iter().any(|a| a == "--rc-no-auth"));
        assert!(args.iter().any(|a| a == "--rc-addr=127.0.0.1:6832"));
    }
}
