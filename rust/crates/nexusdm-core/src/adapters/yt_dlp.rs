//! `yt-dlp` adapter: argument lists only (no shell), clean environment,
//! temporary `0600` cookies file, and extraction of direct streams/manifests
//! so they can be delegated to the native HTTP or HLS engine.

use super::{clean_command, run_command, ProcessOutput};
use crate::sanitize::{filename_from_url, sanitize_filename};
use crate::sidecars::SidecarError;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const EXTRACT_TIMEOUT: Duration = Duration::from_secs(90);
pub const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(6 * 3600);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectStream {
    /// Direct media or manifest URL extracted from the page.
    pub url: String,
    pub filename: Option<String>,
    /// True for HLS/DASH manifests that belong to the manifest engine.
    pub is_manifest: bool,
}

#[derive(Debug, Clone)]
pub struct YtDlp {
    binary: PathBuf,
}

impl YtDlp {
    pub fn new(binary: PathBuf) -> Self {
        Self { binary }
    }

    pub fn binary(&self) -> &Path {
        &self.binary
    }

    pub fn download_command(
        &self,
        url: &str,
        dest_dir: &Path,
        cookies: Option<&Path>,
        filename: Option<&str>,
    ) -> Command {
        let mut cmd = clean_command(&self.binary);
        cmd.arg("--no-playlist")
            .arg("--newline")
            .arg("--progress")
            .arg("-P")
            .arg(dest_dir);
        match filename.map(sanitize_filename) {
            Some(name) if !name.is_empty() => {
                cmd.arg("-o").arg(name);
            }
            _ => {
                cmd.arg("-o").arg("%(title)s.%(ext)s");
            }
        }
        if let Some(cookies) = cookies {
            cmd.arg("--cookies").arg(cookies);
        }
        cmd.arg("--").arg(url);
        cmd
    }

    pub fn extract_command(&self, url: &str, cookies: Option<&Path>) -> Command {
        let mut cmd = clean_command(&self.binary);
        cmd.arg("--no-playlist")
            .arg("--skip-download")
            .arg("--dump-single-json")
            .arg("--no-warnings");
        if let Some(cookies) = cookies {
            cmd.arg("--cookies").arg(cookies);
        }
        cmd.arg("--").arg(url);
        cmd
    }

    /// Runs extraction and returns `Ok(None)` when the page has no direct
    /// stream or manifest. A failed process is an error (never a silent
    /// success).
    pub fn extract_direct(
        &self,
        url: &str,
        cookies: Option<&Path>,
    ) -> Result<Option<DirectStream>, SidecarError> {
        let mut cmd = self.extract_command(url, cookies);
        let out = run_command(&mut cmd, EXTRACT_TIMEOUT)
            .map_err(|e| SidecarError::Spawn(format!("yt-dlp: {e}")))?;
        if !out.success {
            return Err(SidecarError::InvalidOutput(out.short_error(&[])));
        }
        parse_extract_output(&out, url)
    }

    pub fn run_download(
        &self,
        url: &str,
        dest_dir: &Path,
        cookies: Option<&Path>,
        filename: Option<&str>,
    ) -> Result<ProcessOutput, SidecarError> {
        let mut cmd = self.download_command(url, dest_dir, cookies, filename);
        run_command(&mut cmd, DOWNLOAD_TIMEOUT)
            .map_err(|e| SidecarError::Spawn(format!("yt-dlp: {e}")))
    }
}

fn parse_extract_output(
    out: &ProcessOutput,
    page_url: &str,
) -> Result<Option<DirectStream>, SidecarError> {
    let text = out.stdout.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let value: Value = serde_json::from_str(text)
        .map_err(|_| SidecarError::InvalidOutput("yt-dlp no devolvió JSON válido".to_string()))?;
    Ok(parse_direct_json(&value, page_url))
}

/// Pure parser for `yt-dlp --dump-single-json` output.
pub fn parse_direct_json(value: &Value, page_url: &str) -> Option<DirectStream> {
    if value.get("_type").and_then(Value::as_str) == Some("playlist") {
        return None;
    }
    let url = value.get("url").and_then(Value::as_str)?.trim();
    if url.is_empty() || !(url.starts_with("http://") || url.starts_with("https://")) {
        return None;
    }
    let protocol = value
        .get("protocol")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let lower_url = url.to_ascii_lowercase();
    let is_manifest = protocol.contains("m3u8")
        || protocol.contains("mpegurl")
        || protocol.contains("dash")
        || lower_url.split('?').next().unwrap_or("").ends_with(".m3u8")
        || lower_url.split('?').next().unwrap_or("").ends_with(".mpd");

    let title = value
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let ext = value
        .get("ext")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|e| !e.is_empty());
    let filename = match (title, ext) {
        (Some(title), Some(ext)) => {
            let base = sanitize_filename(title);
            if base
                .to_ascii_lowercase()
                .ends_with(&format!(".{}", ext.to_ascii_lowercase()))
            {
                Some(base)
            } else {
                Some(sanitize_filename(&format!("{base}.{ext}")))
            }
        }
        (Some(title), None) => Some(sanitize_filename(title)),
        (None, _) => filename_from_url(url).or_else(|| filename_from_url(page_url)),
    };

    Some(DirectStream {
        url: url.to_string(),
        filename,
        is_manifest,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn strings(cmd: &Command) -> Vec<String> {
        cmd.get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect()
    }

    #[test]
    fn download_and_extract_use_argument_lists() {
        let yt = YtDlp::new(PathBuf::from("/opt/nexusdm/bin/yt-dlp"));
        let cmd = yt.download_command(
            "https://www.youtube.com/watch?v=abc",
            Path::new("/downloads"),
            Some(Path::new("/tmp/cookies.txt")),
            Some("video.mp4"),
        );
        let args = strings(&cmd);
        assert_eq!(yt.binary(), Path::new("/opt/nexusdm/bin/yt-dlp"));
        assert!(args.contains(&"--no-playlist".to_string()));
        assert!(args.contains(&"-P".to_string()));
        assert!(args.contains(&"/downloads".to_string()));
        assert_eq!(args[args.len() - 1], "https://www.youtube.com/watch?v=abc");
        assert!(args
            .windows(2)
            .any(|w| w == ["--cookies", "/tmp/cookies.txt"]));
        assert!(args.windows(2).any(|w| w == ["-o", "video.mp4"]));

        let extract = strings(&yt.extract_command("https://vimeo.com/1", None));
        assert!(extract.iter().any(|a| a == "--dump-single-json"));
        assert!(!extract.iter().any(|a| a == "--cookies"));
    }

    #[test]
    fn parses_direct_stream_and_manifest_and_rejects_playlists() {
        let direct = parse_direct_json(
            &json!({"url":"https://cdn.example.com/video.mp4","title":"My clip","ext":"mp4"}),
            "https://youtube.com/watch?v=x",
        )
        .unwrap();
        assert!(!direct.is_manifest);
        assert_eq!(direct.filename.as_deref(), Some("My clip.mp4"));

        let manifest = parse_direct_json(
            &json!({"url":"https://cdn.example.com/master.m3u8?x=1","protocol":"m3u8_native"}),
            "https://site.example/watch/1",
        )
        .unwrap();
        assert!(manifest.is_manifest);
        assert_eq!(manifest.filename.as_deref(), Some("master.m3u8"));

        assert!(
            parse_direct_json(&json!({"_type":"playlist","entries":[]}), "https://x").is_none()
        );
        assert!(parse_direct_json(&json!({"title":"no url"}), "https://x").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn extraction_runs_real_process_and_reports_failures() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let ok = tmp.path().join("yt-dlp");
        std::fs::write(
            &ok,
            "#!/bin/sh\necho '{\"url\":\"https://cdn.example.com/a.mp4\",\"title\":\"Clip\",\"ext\":\"mp4\"}'\n",
        )
        .unwrap();
        std::fs::set_permissions(&ok, std::fs::Permissions::from_mode(0o755)).unwrap();
        let stream = YtDlp::new(ok)
            .extract_direct("https://site/watch", None)
            .unwrap()
            .unwrap();
        assert_eq!(stream.url, "https://cdn.example.com/a.mp4");
        assert!(!stream.is_manifest);

        let bad = tmp.path().join("yt-dlp-bad");
        std::fs::write(
            &bad,
            "#!/bin/sh\necho 'ERROR: unsupported url' >&2\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&bad, std::fs::Permissions::from_mode(0o755)).unwrap();
        let err = YtDlp::new(bad)
            .extract_direct("https://site/watch", None)
            .unwrap_err();
        assert!(matches!(err, SidecarError::InvalidOutput(_)));
    }
}
