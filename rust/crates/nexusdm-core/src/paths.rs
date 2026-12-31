//! Canonical data, configuration and download paths for NexusDM 3.0.
//!
//! - Linux:   `~/.local/share/nexusdm/`
//! - Windows: `%LOCALAPPDATA%\Nexus Download Manager\`
//! - macOS:   `~/Library/Application Support/Nexus Download Manager/`
//!
//! The download directory is always the real user folder (`dirs::download_dir()`
//! or `xdg-user-dir DOWNLOAD`), never a hard-coded `/Descargas`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::process::Command;

pub const APP_NAME: &str = "Nexus Download Manager";
pub const APP_SLUG: &str = "nexusdm";
pub const DB_FILENAME: &str = "nexusdm.db";
pub const RUNTIME_STATE_FILENAME: &str = "runtime_state.json";
pub const LOCK_FILENAME: &str = "nexusdm.lock";
pub const PORTABLE_MARKER_FILES: [&str; 2] = ["portable.txt", ".portable"];

/// Pure helper: detects whether the app should run in portable mode rooted at
/// `exe_dir`. Triggered by `--portable` flag, `portable.txt`, `.portable`, or
/// an existing `data/` folder next to the executable.
pub fn detect_portable_root(exe_dir: Option<&Path>, has_portable_flag: bool) -> Option<PathBuf> {
    let dir = exe_dir?;
    if has_portable_flag {
        return Some(dir.to_path_buf());
    }
    for marker in PORTABLE_MARKER_FILES {
        if dir.join(marker).exists() {
            return Some(dir.to_path_buf());
        }
    }
    if dir.join("data").is_dir() {
        return Some(dir.to_path_buf());
    }
    None
}

fn has_portable_arg() -> bool {
    std::env::var_os("NEXUSDM_PORTABLE")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
        || std::env::args_os().any(|arg| arg == "--portable")
}

/// Returns the executable directory when running in portable mode, or `None`
/// in standard installed mode.
pub fn portable_root() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    detect_portable_root(exe_dir.as_deref(), has_portable_arg())
}

pub fn is_portable() -> bool {
    portable_root().is_some()
}

/// Base directory for persistent app data. `NEXUSDM_DATA_DIR` overrides it
/// (used by tests and CI smoke checks). In portable mode, uses
/// `<exe_dir>/data`.
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("NEXUSDM_DATA_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    if let Some(root) = portable_root() {
        return root.join("data");
    }
    let base = dirs::data_local_dir().unwrap_or_else(|| {
        dirs::home_dir()
            .map(|home| home.join(".local").join("share"))
            .unwrap_or_else(|| PathBuf::from("."))
    });
    data_dir_under(&base)
}

/// Configuration directory. In portable mode (or when `NEXUSDM_DATA_DIR` is set),
/// shares `data_dir()` so nothing writes outside the portable folder.
pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("NEXUSDM_DATA_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    if let Some(root) = portable_root() {
        return root.join("data");
    }
    let base = dirs::config_dir().unwrap_or_else(|| {
        dirs::home_dir()
            .map(|home| home.join(".config"))
            .unwrap_or_else(|| PathBuf::from("."))
    });
    data_dir_under(&base)
}

/// Directory for updatable external helper binaries.
/// In portable mode uses `<exe_dir>/bin`; otherwise `<data_dir>/bin`.
pub fn bin_dir() -> PathBuf {
    if let Some(root) = portable_root() {
        return root.join("bin");
    }
    data_dir().join("bin")
}

/// Directory for temporary caches.
pub fn cache_dir() -> PathBuf {
    data_dir().join("cache")
}

/// Applies the per-OS directory name to a base data/config directory.
pub fn data_dir_under(base: &Path) -> PathBuf {
    if cfg!(any(target_os = "linux", target_os = "freebsd")) {
        base.join(APP_SLUG)
    } else {
        // Windows: %LOCALAPPDATA%\Nexus Download Manager
        // macOS: ~/Library/Application Support/Nexus Download Manager
        base.join(APP_NAME)
    }
}

pub fn db_path() -> PathBuf {
    data_dir().join(DB_FILENAME)
}

pub fn runtime_state_path() -> PathBuf {
    data_dir().join(RUNTIME_STATE_FILENAME)
}

pub fn lock_path() -> PathBuf {
    data_dir().join(LOCK_FILENAME)
}

pub fn state_path_in(data_dir: &Path) -> PathBuf {
    data_dir.join(RUNTIME_STATE_FILENAME)
}

/// Real user download folder. Never returns the hard-coded `/Descargas`.
pub fn download_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("NEXUSDM_DOWNLOAD_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    if let Some(dir) = dirs::download_dir() {
        return dir;
    }
    #[cfg(target_os = "linux")]
    if let Some(dir) = xdg_user_download_dir() {
        return dir;
    }
    dirs::home_dir()
        .map(|home| home.join("Downloads"))
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(target_os = "linux")]
fn xdg_user_download_dir() -> Option<PathBuf> {
    let output = Command::new("xdg-user-dir").arg("DOWNLOAD").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if raw.is_empty() || raw == "/" || raw == "/Descargas" {
        return None;
    }
    Some(PathBuf::from(raw))
}

/// Free space available on the filesystem that holds `path` (or its parent).
pub fn available_space(path: &Path) -> Option<u64> {
    fs2::available_space(path)
        .ok()
        .or_else(|| path.parent().and_then(|p| fs2::available_space(p).ok()))
}

/// Free and total bytes of the filesystem that holds `path` (or its parent).
pub fn disk_usage(path: &Path) -> Option<(u64, u64)> {
    let read = |p: &Path| fs2::available_space(p).ok().zip(fs2::total_space(p).ok());
    read(path).or_else(|| path.parent().and_then(read))
}

/// Returns the first executable named `name` found in `path_var`.
pub(crate) fn find_on_path(
    name: &str,
    path_var: &OsString,
    path_ext: Option<&OsString>,
) -> Option<PathBuf> {
    let exts = candidate_names(name, path_ext);
    for dir in std::env::split_paths(path_var) {
        for candidate in &exts {
            let full = dir.join(candidate);
            if is_executable_file(&full) {
                return Some(full);
            }
        }
    }
    None
}

fn candidate_names(name: &str, path_ext: Option<&OsString>) -> Vec<String> {
    #[cfg(windows)]
    {
        let raw = path_ext
            .map(|v| v.to_string_lossy().to_string())
            .unwrap_or_else(|| ".EXE;.CMD;.BAT;.COM".to_string());
        let mut names: Vec<String> = raw
            .split(';')
            .filter(|ext| !ext.trim().is_empty())
            .map(|ext| format!("{name}{}", ext.trim().to_ascii_lowercase()))
            .collect();
        names.push(name.to_string());
        names
    }
    #[cfg(not(windows))]
    {
        let _ = path_ext;
        vec![name.to_string()]
    }
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(windows)]
fn is_executable_file(path: &Path) -> bool {
    let lower = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    path.is_file() && matches!(lower.as_str(), "exe" | "cmd" | "bat" | "com")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_and_macos_data_dirs_follow_documented_layout() {
        let base = Path::new("/base");
        if cfg!(target_os = "linux") {
            assert_eq!(data_dir_under(base), Path::new("/base/nexusdm"));
        } else if cfg!(target_os = "macos") {
            assert_eq!(
                data_dir_under(base),
                Path::new("/base/Nexus Download Manager")
            );
        }
    }

    #[test]
    fn download_dir_is_never_hardcoded_root_descargas() {
        let dir = download_dir();
        assert_ne!(dir, PathBuf::from("/Descargas"));
    }

    #[test]
    fn database_file_is_nexusdm_db() {
        assert!(db_path().ends_with("nexusdm.db"));
        assert!(runtime_state_path().ends_with("runtime_state.json"));
    }

    #[cfg(unix)]
    #[test]
    fn find_on_path_requires_executable_bit() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("yt-dlp");
        std::fs::write(&exe, b"#!/bin/sh\nexit 0\n").unwrap();
        let path_var: OsString = tmp.path().as_os_str().to_os_string();
        assert!(find_on_path("yt-dlp", &path_var, None).is_none());
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(find_on_path("yt-dlp", &path_var, None), Some(exe));
    }

    #[test]
    fn portable_mode_detects_flag_markers_and_data_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        assert_eq!(detect_portable_root(Some(dir), false), None);
        assert_eq!(
            detect_portable_root(Some(dir), true),
            Some(dir.to_path_buf())
        );

        std::fs::write(dir.join("portable.txt"), b"").unwrap();
        assert_eq!(
            detect_portable_root(Some(dir), false),
            Some(dir.to_path_buf())
        );
        std::fs::remove_file(dir.join("portable.txt")).unwrap();

        std::fs::write(dir.join(".portable"), b"").unwrap();
        assert_eq!(
            detect_portable_root(Some(dir), false),
            Some(dir.to_path_buf())
        );
        std::fs::remove_file(dir.join(".portable")).unwrap();

        std::fs::create_dir_all(dir.join("data")).unwrap();
        assert_eq!(
            detect_portable_root(Some(dir), false),
            Some(dir.to_path_buf())
        );
    }
}
