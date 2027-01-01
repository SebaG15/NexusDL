//! Sidecar discovery, environment cleanup and safe version checks.
//!
//! Resolution priority is strict: the updatable user folder
//! (`<data_dir>/bin`), then the bundled folder (`<exe_dir>/bin`), then the
//! system `PATH`. Every result reports its origin.
//!
//! Every external subprocess (sidecars and adapters) must use
//! [`clean_subprocess_env`]: it removes library/Python injection variables and
//! restores the original values from the matching `*_ORIG` variables when a
//! launcher stored them.

use crate::paths;
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const SIDECARS: [&str; 6] = [
    "yt-dlp",
    "N_m3u8DL-RE",
    "ffmpeg",
    "rclone",
    "gallery-dl",
    "aria2c",
];

/// Variables that break a bundled/standalone binary when inherited from a
/// launcher (AppImage, Flatpak, Snap, pyenv, conda, ...).
const SANITIZED_VARS: [&str; 8] = [
    "LD_LIBRARY_PATH",
    "DYLD_LIBRARY_PATH",
    "DYLD_FALLBACK_LIBRARY_PATH",
    "DYLD_INSERT_LIBRARIES",
    "PYTHONHOME",
    "PYTHONPATH",
    "PYTHONSTARTUP",
    "VIRTUAL_ENV",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SidecarOrigin {
    User,
    Bundled,
    System,
}

impl SidecarOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            SidecarOrigin::User => "user",
            SidecarOrigin::Bundled => "bundled",
            SidecarOrigin::System => "system",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarInfo {
    pub name: String,
    pub available: bool,
    pub found: bool,
    pub path: Option<PathBuf>,
    pub origin: Option<SidecarOrigin>,
    /// First line of a successful `--version` (return code 0). Never holds an
    /// error message.
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSidecar {
    pub name: String,
    pub path: PathBuf,
    pub origin: SidecarOrigin,
}

#[derive(Debug)]
pub enum SidecarError {
    NotFound(String),
    Spawn(String),
    Io(String),
    InvalidOutput(String),
}

impl std::fmt::Display for SidecarError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SidecarError::NotFound(name) => write!(f, "sidecar no encontrado: {name}"),
            SidecarError::Spawn(msg) => write!(f, "no se pudo iniciar el sidecar: {msg}"),
            SidecarError::Io(msg) => write!(f, "error de E/S del sidecar: {msg}"),
            SidecarError::InvalidOutput(msg) => write!(f, "salida inválida del sidecar: {msg}"),
        }
    }
}

impl std::error::Error for SidecarError {}

/// Removes injection-prone variables and restores their `*_ORIG` values.
pub fn clean_subprocess_env(cmd: &mut Command) -> &mut Command {
    for name in SANITIZED_VARS {
        let orig_key = format!("{name}_ORIG");
        match std::env::var_os(&orig_key) {
            Some(orig) if !orig.is_empty() => {
                cmd.env(name, orig);
            }
            _ => {
                cmd.env_remove(name);
            }
        }
        cmd.env_remove(&orig_key);
    }
    crate::proxy::apply_to_env(cmd);
    cmd
}

/// Sidecar locator: user folder, bundled folder and system `PATH`.
#[derive(Debug, Clone)]
pub struct SidecarManager {
    user_dir: PathBuf,
    bundled_dir: PathBuf,
    path_var: OsString,
    path_ext: Option<OsString>,
}

impl SidecarManager {
    pub fn new(data_dir: &Path, exe_dir: Option<&Path>) -> Self {
        let bundled_dir = exe_dir
            .map(|dir| dir.join("bin"))
            .unwrap_or_else(|| PathBuf::from("bin"));
        Self {
            user_dir: data_dir.join("bin"),
            bundled_dir,
            path_var: std::env::var_os("PATH").unwrap_or_default(),
            path_ext: std::env::var_os("PATHEXT"),
        }
    }

    /// Default manager: local bin folder (`<exe_dir>/bin` in portable mode,
    /// `<data_dir>/bin` in standard mode), bundled folder next to the
    /// executable, and finally system `PATH`.
    pub fn from_env() -> Self {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf));
        let bundled_dir = exe_dir
            .as_deref()
            .map(|dir| dir.join("bin"))
            .unwrap_or_else(|| PathBuf::from("bin"));
        Self {
            user_dir: paths::bin_dir(),
            bundled_dir,
            path_var: std::env::var_os("PATH").unwrap_or_default(),
            path_ext: std::env::var_os("PATHEXT"),
        }
    }

    /// Test-friendly constructor with explicit folders and `PATH`.
    pub fn with_paths(
        user_dir: PathBuf,
        bundled_dir: PathBuf,
        path_var: OsString,
        path_ext: Option<OsString>,
    ) -> Self {
        Self {
            user_dir,
            bundled_dir,
            path_var,
            path_ext,
        }
    }

    pub fn user_dir(&self) -> &Path {
        &self.user_dir
    }

    pub fn bundled_dir(&self) -> &Path {
        &self.bundled_dir
    }

    /// Finds `name` in the strict priority order: user, bundled, system.
    pub fn resolve(&self, name: &str) -> Option<ResolvedSidecar> {
        let candidates = [
            (SidecarOrigin::User, &self.user_dir),
            (SidecarOrigin::Bundled, &self.bundled_dir),
        ];
        for (origin, dir) in candidates {
            let dir_os: OsString = dir.as_os_str().to_os_string();
            if let Some(path) = paths::find_on_path(name, &dir_os, self.path_ext.as_ref()) {
                return Some(ResolvedSidecar {
                    name: name.to_string(),
                    path,
                    origin,
                });
            }
        }
        paths::find_on_path(name, &self.path_var, self.path_ext.as_ref()).map(|path| {
            ResolvedSidecar {
                name: name.to_string(),
                path,
                origin: SidecarOrigin::System,
            }
        })
    }

    /// Resolves `name` and performs a real `--version` check.
    pub fn status(&self, name: &str) -> SidecarInfo {
        let Some(resolved) = self.resolve(name) else {
            return SidecarInfo {
                name: name.to_string(),
                available: false,
                found: false,
                path: None,
                origin: None,
                version: None,
            };
        };
        let timeout = version_timeout(name);
        let version = probe_version(&resolved.path, timeout);
        SidecarInfo {
            name: name.to_string(),
            available: version.is_some(),
            found: true,
            path: Some(resolved.path),
            origin: Some(resolved.origin),
            version,
        }
    }

    pub fn detect_all(&self) -> Vec<SidecarInfo> {
        SIDECARS.iter().map(|name| self.status(name)).collect()
    }
}

pub fn version_timeout(name: &str) -> Duration {
    if name.eq_ignore_ascii_case("yt-dlp") {
        Duration::from_secs(15)
    } else {
        Duration::from_secs(10)
    }
}

/// Runs `<path> --version` with a clean environment and a generous timeout.
/// Only a real exit code `0` with non-empty output yields a version string.
pub fn probe_version(path: &Path, timeout: Duration) -> Option<String> {
    let mut cmd = Command::new(path);
    cmd.arg("--version");
    let out = crate::adapters::run_command(&mut cmd, timeout).ok()?;
    if !out.success {
        return None;
    }
    let stdout = out.stdout.as_bytes();
    let text = if stdout.iter().any(|b| !b.is_ascii_whitespace()) {
        out.stdout
    } else {
        out.stderr
    };
    first_version_line(&text)
}

fn first_version_line(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let cleaned: String = line.chars().filter(|c| !c.is_control()).take(160).collect();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Detects which sidecars are available right now (priority order).
pub fn detect_all() -> Vec<SidecarInfo> {
    let manager = SidecarManager::from_env();
    manager.detect_all()
}

/// Plain-language Spanish label for a component (hides raw binary jargon from main UI).
pub fn component_label(name: &str) -> &'static str {
    match name {
        "yt-dlp" => "Video y audio web",
        "N_m3u8DL-RE" => "Streams HLS / DASH",
        "ffmpeg" => "Procesamiento multimedia",
        "rclone" => "Almacenamiento en la nube",
        "gallery-dl" => "Galerías de imágenes",
        "aria2c" => "Soporte de red adicional",
        _ => "Componente adicional",
    }
}

/// Plain-language Spanish description of what the component enables.
pub fn component_description(name: &str) -> &'static str {
    match name {
        "yt-dlp" => "Permite descargar videos y audio desde sitios web compatibles.",
        "N_m3u8DL-RE" => "Permite guardar transmisiones y listas adaptativas (m3u8/mpd).",
        "ffmpeg" => "Combina pistas de video y audio y convierte contenedores.",
        "rclone" => "Conecta con servicios de almacenamiento en la nube.",
        "gallery-dl" => "Descarga álbumes y galerías completas de imágenes.",
        "aria2c" => "Respaldo opcional para enlaces especiales y torrents.",
        _ => "Componente multimedia opcional.",
    }
}

/// Maximum time a binary download may go without receiving any bytes.
const IDLE_READ_TIMEOUT: Duration = Duration::from_secs(60);

/// Official upstream release URL for standalone binaries that provide single-file builds.
pub fn official_binary_url(name: &str) -> Option<&'static str> {
    match (name, std::env::consts::OS, std::env::consts::ARCH) {
        ("yt-dlp", "linux", "x86_64") => {
            Some("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux")
        }
        ("yt-dlp", "linux", "aarch64") => {
            Some("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux_aarch64")
        }
        ("yt-dlp", "windows", "x86_64") => {
            Some("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe")
        }
        ("yt-dlp", "macos", _) => {
            Some("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_macos")
        }
        // aria2c y rclone se distribuyen como archivos comprimidos (tar/zip), no
        // como binario único descargable directamente; no hay URL directa válida
        // para install_binary_atomic. Se deben instalar con el gestor del sistema.
        _ => None,
    }
}

/// Downloads a component binary atomically into `target_dir`, optionally
/// verifying its SHA-256 digest before placing it in position with `chmod +x`.
/// Runs completely in user space (no sudo, no UAC, no console window).
pub async fn install_binary_atomic(
    name: &str,
    target_dir: &Path,
    url: &str,
    expected_sha256: Option<&str>,
) -> Result<PathBuf, SidecarError> {
    use futures_util::StreamExt;
    use sha2::Digest;
    use std::io::Write;

    crate::http_transport::ensure_crypto_provider();
    // No total-request timeout: large binaries (ffmpeg, rclone) can take many
    // minutes on slow links. Idle reads are bounded by `IDLE_READ_TIMEOUT`.
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(IDLE_READ_TIMEOUT)
        .user_agent(concat!("NexusDownloadManager/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|err| SidecarError::Io(err.to_string()))?;

    let response = client
        .get(url)
        .send()
        .await
        .map_err(|err| SidecarError::Io(format!("no se pudo descargar {name}: {err}")))?;
    if !response.status().is_success() {
        return Err(SidecarError::Io(format!(
            "HTTP {} al descargar {name}",
            response.status()
        )));
    }

    std::fs::create_dir_all(target_dir).map_err(|err| SidecarError::Io(err.to_string()))?;
    let bin_name = if cfg!(windows) && !name.to_ascii_lowercase().ends_with(".exe") {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    let dest = target_dir.join(&bin_name);
    let tmp = target_dir.join(format!(".{bin_name}.tmp-{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);

    let mut file = std::fs::File::create(&tmp).map_err(|err| SidecarError::Io(err.to_string()))?;
    let mut hasher = sha2::Sha256::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|err| {
            let _ = std::fs::remove_file(&tmp);
            SidecarError::Io(err.to_string())
        })?;
        hasher.update(&bytes);
        file.write_all(&bytes).map_err(|err| {
            let _ = std::fs::remove_file(&tmp);
            SidecarError::Io(err.to_string())
        })?;
    }
    file.sync_all().map_err(|err| {
        let _ = std::fs::remove_file(&tmp);
        SidecarError::Io(err.to_string())
    })?;
    drop(file);

    if let Some(expected) = expected_sha256.map(str::trim).filter(|s| !s.is_empty()) {
        let actual = crate::disk_io::hex_encode(&hasher.finalize());
        if !actual.eq_ignore_ascii_case(expected) {
            let _ = std::fs::remove_file(&tmp);
            return Err(SidecarError::InvalidOutput(format!(
                "SHA-256 inválido para {name}: esperado {expected}, obtenido {actual}"
            )));
        }
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).map_err(|err| {
            let _ = std::fs::remove_file(&tmp);
            SidecarError::Io(err.to_string())
        })?;
    }
    #[cfg(windows)]
    {
        if dest.exists() {
            let _ = std::fs::remove_file(&dest);
        }
    }
    std::fs::rename(&tmp, &dest).map_err(|err| {
        let _ = std::fs::remove_file(&tmp);
        SidecarError::Io(err.to_string())
    })?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::time::Instant;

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
            assert!(!info.available || info.version.is_some());
        }
    }

    #[cfg(unix)]
    fn fake_tool(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, body).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn resolves_user_then_bundled_then_system() {
        let tmp = tempfile::tempdir().unwrap();
        let user = tmp.path().join("user");
        let bundled = tmp.path().join("bundled");
        let system = tmp.path().join("system");
        for dir in [&user, &bundled, &system] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let path_var: OsString = system.as_os_str().to_os_string();
        let manager =
            SidecarManager::with_paths(user.clone(), bundled.clone(), path_var.clone(), None);

        // Only system present.
        fake_tool(
            &system.join("aria2c"),
            "#!/bin/sh\necho 'aria2 version 1.37'\n",
        );
        let found = manager.resolve("aria2c").unwrap();
        assert_eq!(found.origin, SidecarOrigin::System);
        let status = manager.status("aria2c");
        assert!(status.available);
        assert_eq!(status.version.as_deref(), Some("aria2 version 1.37"));

        // Bundled wins over system.
        fake_tool(
            &bundled.join("aria2c"),
            "#!/bin/sh\necho 'aria2 version 1.38'\n",
        );
        let found = manager.resolve("aria2c").unwrap();
        assert_eq!(found.origin, SidecarOrigin::Bundled);
        assert!(found.path.starts_with(&bundled));
        assert_eq!(
            manager.status("aria2c").version.as_deref(),
            Some("aria2 version 1.38")
        );

        // User folder wins over everything.
        fake_tool(
            &user.join("aria2c"),
            "#!/bin/sh\necho 'aria2 version 1.39'\n",
        );
        let found = manager.resolve("aria2c").unwrap();
        assert_eq!(found.origin, SidecarOrigin::User);
        assert!(found.path.starts_with(&user));
        assert_eq!(
            manager.status("aria2c").version.as_deref(),
            Some("aria2 version 1.39")
        );

        // Missing sidecar is reported as not found and never available.
        let missing = manager.status("rclone");
        assert!(!missing.found && !missing.available && missing.path.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn version_probe_rejects_non_zero_exit_and_never_stores_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let failing = tmp.path().join("yt-dlp");
        fake_tool(&failing, "#!/bin/sh\necho 'Traceback: boom' >&2\nexit 3\n");
        assert_eq!(probe_version(&failing, Duration::from_secs(5)), None);

        let empty = tmp.path().join("ffmpeg");
        fake_tool(&empty, "#!/bin/sh\nexit 0\n");
        assert_eq!(probe_version(&empty, Duration::from_secs(5)), None);

        let ok = tmp.path().join("rclone");
        fake_tool(&ok, "#!/bin/sh\necho 'rclone v1.68.0'\nexit 0\n");
        assert_eq!(
            probe_version(&ok, Duration::from_secs(5)).as_deref(),
            Some("rclone v1.68.0")
        );

        let hanging = tmp.path().join("gallery-dl");
        fake_tool(&hanging, "#!/bin/sh\nsleep 5\n");
        let start = Instant::now();
        assert_eq!(probe_version(&hanging, Duration::from_millis(150)), None);
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    #[cfg(unix)]
    #[test]
    fn clean_subprocess_env_removes_injection_and_restores_orig() {
        struct EnvGuard(Vec<(&'static str, Option<OsString>)>);
        impl Drop for EnvGuard {
            fn drop(&mut self) {
                for (key, value) in &self.0 {
                    match value {
                        Some(value) => std::env::set_var(key, value),
                        None => std::env::remove_var(key),
                    }
                }
            }
        }
        let keys = [
            "LD_LIBRARY_PATH",
            "LD_LIBRARY_PATH_ORIG",
            "PYTHONHOME",
            "PYTHONPATH",
            "PYTHONPATH_ORIG",
            "DYLD_LIBRARY_PATH",
        ];
        let guard = EnvGuard(
            keys.iter()
                .map(|key| (*key, std::env::var_os(key)))
                .collect(),
        );
        std::env::set_var("LD_LIBRARY_PATH", "/evil");
        std::env::set_var("LD_LIBRARY_PATH_ORIG", "/opt/orig");
        std::env::set_var("PYTHONHOME", "/evil/python");
        std::env::set_var("PYTHONPATH", "/evil/py");
        std::env::set_var("PYTHONPATH_ORIG", "/opt/python");
        std::env::set_var("DYLD_LIBRARY_PATH", "/evil/dyld");

        let tmp = tempfile::tempdir().unwrap();
        let probe = tmp.path().join("env.sh");
        std::fs::write(
            &probe,
            "#!/bin/sh\nprintf 'LD=%s|ORIG=%s|PH=%s|PP=%s|DY=%s' \"$LD_LIBRARY_PATH\" \"$LD_LIBRARY_PATH_ORIG\" \"$PYTHONHOME\" \"$PYTHONPATH\" \"$DYLD_LIBRARY_PATH\"\n",
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut cmd = Command::new(&probe);
        clean_subprocess_env(&mut cmd);
        let out = crate::adapters::run_command(&mut cmd, Duration::from_secs(5)).unwrap();
        assert!(out.success, "{}", out.stderr);
        assert_eq!(out.stdout, "LD=/opt/orig|ORIG=|PH=|PP=/opt/python|DY=");
        drop(guard);
    }
}
