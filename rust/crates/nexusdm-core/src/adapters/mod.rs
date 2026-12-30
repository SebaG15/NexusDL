//! Safe adapters for optional external download engines.
//!
//! Rules shared by every adapter:
//! - Only `Command::new` with an explicit argument list. Never a shell.
//! - [`clean_subprocess_env`] is applied to every spawned process.
//! - Secrets (cookies, tokens) live in temporary `0600` files removed on drop
//!   and are redacted from logs and error messages.
//! - Progress/timeouts are bounded; a hanging sidecar can never block forever.

pub mod aria2;
pub mod gallery_dl;
pub mod n_m3u8dl;
pub mod rclone;
pub mod yt_dlp;

use crate::sidecars::clean_subprocess_env;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Creates a command for `program` with a clean environment.
pub fn clean_command(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    clean_subprocess_env(&mut cmd);
    cmd
}

/// Temporary file with `0600` permissions on POSIX, removed on drop.
#[derive(Debug)]
pub struct TempSecretFile {
    path: PathBuf,
}

impl TempSecretFile {
    pub fn create(contents: &[u8]) -> io::Result<Self> {
        let dir = std::env::temp_dir();
        let path = unique_temp_path(&dir, "nexusdm-secret");
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path)?;
        file.write_all(contents)?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        }
        Ok(Self { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempSecretFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn unique_temp_path(dir: &Path, prefix: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for _ in 0..64 {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = dir.join(format!(
            "{prefix}-{}-{nanos:x}-{seq:x}.tmp",
            std::process::id()
        ));
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{prefix}-{}-{nanos:x}.tmp", std::process::id()))
}

/// Replaces every occurrence of any secret with `<redacted>`.
pub fn redact_secrets(text: &str, secrets: &[&str]) -> String {
    let mut out = text.to_string();
    for secret in secrets {
        if !secret.is_empty() {
            out = out.replace(secret, "<redacted>");
        }
    }
    out
}

/// Redacts an argument list for logs.
pub fn redacted_args(args: &[String], secrets: &[&str]) -> Vec<String> {
    args.iter()
        .map(|arg| redact_secrets(arg, secrets))
        .collect()
}

/// Output of a bounded external process run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessOutput {
    pub status_code: Option<i32>,
    pub success: bool,
    pub timed_out: bool,
    pub stdout: String,
    pub stderr: String,
}

impl ProcessOutput {
    /// Last non-empty line of stderr (or stdout), redacted and truncated.
    pub fn short_error(&self, secrets: &[&str]) -> String {
        let source = if !self.stderr.trim().is_empty() {
            &self.stderr
        } else {
            &self.stdout
        };
        let line = source
            .lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("sin salida del proceso");
        let clean = redact_secrets(line, secrets);
        clean.chars().take(240).collect()
    }
}

/// Runs a command with a clean environment, piped output and a hard timeout.
/// The child is killed if the timeout expires.
pub fn run_command(cmd: &mut Command, timeout: Duration) -> io::Result<ProcessOutput> {
    clean_subprocess_env(cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn()?;
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let out_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = stdout.as_mut() {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let err_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = stderr.as_mut() {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait()? {
            Some(status) => break Some(status),
            None => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    kill_process_tree(&mut child);
                    break None;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
        }
    };
    let out = out_thread.join().unwrap_or_default();
    let err = err_thread.join().unwrap_or_default();
    Ok(ProcessOutput {
        status_code: status.and_then(|s| s.code()),
        success: status.is_some_and(|s| s.success()),
        timed_out,
        stdout: String::from_utf8_lossy(&out).to_string(),
        stderr: String::from_utf8_lossy(&err).to_string(),
    })
}

/// Kills the child and, on Unix, its whole process group so grandchildren
/// that inherited the output pipes cannot keep the readers blocked.
fn kill_process_tree(child: &mut Child) {
    #[cfg(unix)]
    {
        let pid = child.id() as i32;
        if pid > 0 {
            // SAFETY: plain kill(2) on the process group created with
            // process_group(0); the pid belongs to our own child.
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Arguments as printable strings for assertions and logs.
pub fn args_to_strings(args: &[OsString]) -> Vec<String> {
    args.iter()
        .map(|a| a.to_string_lossy().to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_secret_file_is_0600_and_removed_on_drop() {
        let file = TempSecretFile::create(b"secret-token").unwrap();
        let path = file.path().to_path_buf();
        assert_eq!(fs::read(&path).unwrap(), b"secret-token");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        drop(file);
        assert!(!path.exists());
    }

    #[test]
    fn redacts_every_occurrence_of_every_secret() {
        let text = "error token=abc123 and token=abc123 plus xyz";
        let out = redact_secrets(text, &["abc123", "xyz"]);
        assert!(!out.contains("abc123"));
        assert!(!out.contains("xyz"));
        assert_eq!(out.matches("<redacted>").count(), 3);
    }

    #[cfg(unix)]
    #[test]
    fn run_command_enforces_timeout_and_kills_child() {
        let tmp = tempfile::tempdir().unwrap();
        let script = tmp.path().join("slow.sh");
        fs::write(&script, "#!/bin/sh\nsleep 5\necho done\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut cmd = Command::new(&script);
        let start = Instant::now();
        let out = run_command(&mut cmd, Duration::from_millis(150)).unwrap();
        assert!(out.timed_out);
        assert!(!out.success);
        assert!(start.elapsed() < Duration::from_secs(3));
    }
}
