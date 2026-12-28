//! `gallery-dl` adapter for supported galleries.

use super::{clean_command, run_command, ProcessOutput};
use crate::sidecars::SidecarError;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const GALLERY_TIMEOUT: Duration = Duration::from_secs(4 * 3600);

#[derive(Debug, Clone)]
pub struct GalleryDl {
    binary: PathBuf,
}

impl GalleryDl {
    pub fn new(binary: PathBuf) -> Self {
        Self { binary }
    }

    pub fn binary(&self) -> &Path {
        &self.binary
    }

    pub fn download_command(&self, url: &str, dest_dir: &Path, cookies: Option<&Path>) -> Command {
        let mut cmd = clean_command(&self.binary);
        cmd.arg("--dest").arg(dest_dir);
        if let Some(cookies) = cookies {
            cmd.arg("--cookies").arg(cookies);
        }
        cmd.arg("--").arg(url);
        cmd
    }

    pub fn run(
        &self,
        url: &str,
        dest_dir: &Path,
        cookies: Option<&Path>,
    ) -> Result<ProcessOutput, SidecarError> {
        let mut cmd = self.download_command(url, dest_dir, cookies);
        run_command(&mut cmd, GALLERY_TIMEOUT)
            .map_err(|e| SidecarError::Spawn(format!("gallery-dl: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_argument_list_with_cookies_and_dest() {
        let adapter = GalleryDl::new(PathBuf::from("/opt/bin/gallery-dl"));
        let cmd = adapter.download_command(
            "https://www.pinterest.com/user/board/",
            Path::new("/downloads/gallery"),
            Some(Path::new("/tmp/cookies.txt")),
        );
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert_eq!(args[0], "--dest");
        assert_eq!(args[1], "/downloads/gallery");
        assert!(args
            .windows(2)
            .any(|w| w == ["--cookies", "/tmp/cookies.txt"]));
        assert_eq!(
            args[args.len() - 1],
            "https://www.pinterest.com/user/board/"
        );
    }
}
