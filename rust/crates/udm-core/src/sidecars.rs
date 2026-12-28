//! Base list and discovery of optional sidecar executables.
//!
//! Sidecars are invoked later with a clean environment and without a shell.

use crate::paths;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const SIDECARS: [&str; 6] = [
    "yt-dlp",
    "N_m3u8DL-RE",
    "ffmpeg",
    "rclone",
    "gallery-dl",
    "aria2c",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarInfo {
    pub name: String,
    pub found: bool,
    pub path: Option<PathBuf>,
}

/// Detects which sidecars are available in `PATH` right now.
pub fn detect_all() -> Vec<SidecarInfo> {
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    let path_ext = std::env::var_os("PATHEXT");
    SIDECARS
        .iter()
        .map(|name| {
            let found = paths::find_on_path(name, &path_var, path_ext.as_ref());
            SidecarInfo {
                name: (*name).to_string(),
                found: found.is_some(),
                path: found,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_the_six_base_sidecars() {
        assert_eq!(
            SIDECARS,
            [
                "yt-dlp",
                "N_m3u8DL-RE",
                "ffmpeg",
                "rclone",
                "gallery-dl",
                "aria2c"
            ]
        );
        let all = detect_all();
        assert_eq!(all.len(), SIDECARS.len());
        for info in all {
            assert_eq!(info.found, info.path.is_some());
        }
    }
}
