//! `N_m3u8DL-RE` (HLS/DASH) and `ffmpeg` fallback adapters.

use super::{clean_command, run_command, ProcessOutput};
use crate::sanitize::sanitize_filename;
use crate::sidecars::SidecarError;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const MANIFEST_TIMEOUT: Duration = Duration::from_secs(6 * 3600);

#[derive(Debug, Clone)]
pub struct Nm3u8dl {
    binary: PathBuf,
    ffmpeg: Option<PathBuf>,
}

impl Nm3u8dl {
    pub fn new(binary: PathBuf, ffmpeg: Option<PathBuf>) -> Self {
        Self { binary, ffmpeg }
    }

    pub fn binary(&self) -> &Path {
        &self.binary
    }

    /// `--save-name` receives a sanitized basename without directory parts.
    pub fn download_command(&self, url: &str, dest_dir: &Path, save_name: &str) -> Command {
        let mut cmd = clean_command(&self.binary);
        let name = save_stem(save_name);
        cmd.arg(url)
            .arg("--save-dir")
            .arg(dest_dir)
            .arg("--save-name")
            .arg(&name);
        if let Some(ffmpeg) = &self.ffmpeg {
            cmd.arg("--ffmpeg-binary-path").arg(ffmpeg);
        }
        cmd
    }

    pub fn run(
        &self,
        url: &str,
        dest_dir: &Path,
        save_name: &str,
    ) -> Result<ProcessOutput, SidecarError> {
        let mut cmd = self.download_command(url, dest_dir, save_name);
        run_command(&mut cmd, MANIFEST_TIMEOUT)
            .map_err(|e| SidecarError::Spawn(format!("N_m3u8DL-RE: {e}")))
    }
}

/// `ffmpeg` fallback for HLS/DASH: copies streams into a single MP4 file.
pub fn ffmpeg_fallback_command(
    ffmpeg: &Path,
    url: &str,
    dest_dir: &Path,
    filename: &str,
) -> Command {
    let name = sanitize_filename(filename);
    let output = dest_dir.join(name);
    let mut cmd = clean_command(ffmpeg);
    cmd.arg("-y")
        .arg("-hide_banner")
        .arg("-loglevel")
        .arg("warning")
        .arg("-i")
        .arg(url)
        .arg("-c")
        .arg("copy")
        .arg(output);
    cmd
}

pub fn run_ffmpeg_fallback(
    ffmpeg: &Path,
    url: &str,
    dest_dir: &Path,
    filename: &str,
) -> Result<ProcessOutput, SidecarError> {
    let mut cmd = ffmpeg_fallback_command(ffmpeg, url, dest_dir, filename);
    run_command(&mut cmd, MANIFEST_TIMEOUT).map_err(|e| SidecarError::Spawn(format!("ffmpeg: {e}")))
}

fn save_stem(name: &str) -> String {
    let safe = sanitize_filename(name);
    match safe.rfind('.') {
        Some(idx) if idx > 0 => safe[..idx].to_string(),
        _ => safe,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_manifest_and_ffmpeg_commands_with_clean_args() {
        let adapter = Nm3u8dl::new(
            PathBuf::from("/opt/bin/N_m3u8DL-RE"),
            Some(PathBuf::from("/opt/bin/ffmpeg")),
        );
        let cmd = adapter.download_command(
            "https://cdn.example.com/master.m3u8",
            Path::new("/downloads"),
            "../evil/video.mp4",
        );
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert_eq!(args[0], "https://cdn.example.com/master.m3u8");
        assert!(args.windows(2).any(|w| w == ["--save-dir", "/downloads"]));
        assert!(args.windows(2).any(|w| w == ["--save-name", "video"]));
        assert!(args
            .windows(2)
            .any(|w| w == ["--ffmpeg-binary-path", "/opt/bin/ffmpeg"]));

        let ff = ffmpeg_fallback_command(
            Path::new("/opt/bin/ffmpeg"),
            "https://cdn.example.com/master.m3u8",
            Path::new("/downloads"),
            "output.mp4",
        );
        let args: Vec<String> = ff
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert!(args.contains(&"-i".to_string()));
        assert!(args.contains(&"https://cdn.example.com/master.m3u8".to_string()));
        let expected_output = Path::new("/downloads")
            .join("output.mp4")
            .to_string_lossy()
            .to_string();
        assert_eq!(args.last().unwrap(), &expected_output);
    }
}
