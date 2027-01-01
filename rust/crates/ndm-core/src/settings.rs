//! Persistent GUI preferences (`gui_settings.json` in the data directory).
//!
//! - Atomic writes (temp file + sync + rename) with mode `0600` on POSIX.
//! - Missing or invalid files fall back to safe defaults.
//! - Shared by `ndm-gui` and `ndm bridge` (the bridge reads
//!   `confirm_browser_downloads` and `launch_gui_on_confirm`).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub const SETTINGS_FILENAME: &str = "gui_settings.json";
pub const DEFAULT_DAEMON_HOST: &str = "127.0.0.1";
pub const DEFAULT_DAEMON_PORT: u16 = 6810;

pub const CHROMIUM_EXTENSION_ID: &str = "mfkkeoegfmljkgjdmcfgalogffadmheo";
pub const FIREFOX_GECKO_ID: &str = "ndm@ndm.local";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemePreference {
    pub fn as_str(self) -> &'static str {
        match self {
            ThemePreference::System => "system",
            ThemePreference::Light => "light",
            ThemePreference::Dark => "dark",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "system" | "sistema" => Some(ThemePreference::System),
            "light" | "claro" => Some(ThemePreference::Light),
            "dark" | "oscuro" => Some(ThemePreference::Dark),
            _ => None,
        }
    }

    /// Index used by the Slint combo box: 0 = Sistema, 1 = Claro, 2 = Oscuro.
    pub fn index(self) -> i32 {
        match self {
            ThemePreference::System => 0,
            ThemePreference::Light => 1,
            ThemePreference::Dark => 2,
        }
    }

    pub fn from_index(index: i32) -> Self {
        match index {
            1 => ThemePreference::Light,
            2 => ThemePreference::Dark,
            _ => ThemePreference::System,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum QueueDoneAction {
    #[default]
    None,
    Quit,
    Suspend,
    Shutdown,
}

impl QueueDoneAction {
    pub fn as_str(self) -> &'static str {
        match self {
            QueueDoneAction::None => "none",
            QueueDoneAction::Quit => "quit",
            QueueDoneAction::Suspend => "suspend",
            QueueDoneAction::Shutdown => "shutdown",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "none" | "nada" | "no hacer nada" => Some(QueueDoneAction::None),
            "quit" | "close" | "cerrar" => Some(QueueDoneAction::Quit),
            "suspend" | "sleep" | "suspender" => Some(QueueDoneAction::Suspend),
            "shutdown" | "poweroff" | "apagar" => Some(QueueDoneAction::Shutdown),
            _ => None,
        }
    }

    pub fn index(self) -> i32 {
        match self {
            QueueDoneAction::None => 0,
            QueueDoneAction::Quit => 1,
            QueueDoneAction::Suspend => 2,
            QueueDoneAction::Shutdown => 3,
        }
    }

    pub fn from_index(index: i32) -> Self {
        match index {
            1 => QueueDoneAction::Quit,
            2 => QueueDoneAction::Suspend,
            3 => QueueDoneAction::Shutdown,
            _ => QueueDoneAction::None,
        }
    }
}

/// Proxy mode shared by the native transport and the external components.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProxyMode {
    #[default]
    None,
    System,
    Http,
    Socks5,
}

impl ProxyMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ProxyMode::None => "none",
            ProxyMode::System => "system",
            ProxyMode::Http => "http",
            ProxyMode::Socks5 => "socks5",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "none" | "sin proxy" | "directo" => Some(ProxyMode::None),
            "system" | "sistema" => Some(ProxyMode::System),
            "http" | "https" => Some(ProxyMode::Http),
            "socks5" | "socks" => Some(ProxyMode::Socks5),
            _ => None,
        }
    }
}

/// Visual effects preference (Obsidian Blue transparency and motion).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum VisualEffects {
    #[default]
    Auto,
    Full,
    Light,
}

impl VisualEffects {
    pub fn as_str(self) -> &'static str {
        match self {
            VisualEffects::Auto => "auto",
            VisualEffects::Full => "full",
            VisualEffects::Light => "light",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" | "automatico" | "automático" => Some(VisualEffects::Auto),
            "full" | "completo" => Some(VisualEffects::Full),
            "light" | "ligero" => Some(VisualEffects::Light),
            _ => None,
        }
    }
}

pub const DEFAULT_MAX_CONCURRENT: usize = 4;
pub const DEFAULT_ACCENT: &str = "electric";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub theme: ThemePreference,
    pub default_dir: Option<String>,
    pub temp_dir: Option<String>,
    pub category_dirs: BTreeMap<String, String>,
    pub duplicate_policy: String,
    pub confirm_browser_downloads: bool,
    pub open_progress_automatically: bool,
    pub launch_gui_on_confirm: bool,
    pub remember_category_folder: bool,
    pub start_with_system: bool,
    pub monitor_clipboard: bool,
    pub global_speed_limit_bps: u64,
    pub max_concurrent_downloads: usize,
    pub queue_done_action: QueueDoneAction,
    pub daemon_host: String,
    pub daemon_port: u16,
    pub proxy_mode: ProxyMode,
    pub proxy_url: String,
    pub visual_effects: VisualEffects,
    pub accent: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemePreference::System,
            default_dir: None,
            temp_dir: None,
            category_dirs: BTreeMap::new(),
            duplicate_policy: "ask".to_string(),
            confirm_browser_downloads: true,
            open_progress_automatically: true,
            launch_gui_on_confirm: true,
            remember_category_folder: true,
            start_with_system: false,
            monitor_clipboard: false,
            global_speed_limit_bps: 0,
            max_concurrent_downloads: DEFAULT_MAX_CONCURRENT,
            queue_done_action: QueueDoneAction::None,
            daemon_host: DEFAULT_DAEMON_HOST.to_string(),
            daemon_port: DEFAULT_DAEMON_PORT,
            proxy_mode: ProxyMode::None,
            proxy_url: String::new(),
            visual_effects: VisualEffects::Auto,
            accent: DEFAULT_ACCENT.to_string(),
        }
    }
}

impl AppSettings {
    /// Folder override for a category, if the user remembered one.
    pub fn category_dir(&self, category: &str) -> Option<&str> {
        self.category_dirs
            .get(category)
            .map(|dir| dir.trim())
            .filter(|dir| !dir.is_empty())
    }

    pub fn set_category_dir(&mut self, category: &str, dir: Option<&str>) {
        match dir.map(str::trim).filter(|dir| !dir.is_empty()) {
            Some(dir) => {
                self.category_dirs
                    .insert(category.to_string(), dir.to_string());
            }
            None => {
                self.category_dirs.remove(category);
            }
        }
    }
}

#[derive(Debug)]
pub enum SettingsError {
    Io(io::Error),
    Json(serde_json::Error),
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SettingsError::Io(err) => write!(f, "no se pudieron guardar las opciones: {err}"),
            SettingsError::Json(err) => write!(f, "opciones inválidas: {err}"),
        }
    }
}

impl std::error::Error for SettingsError {}

impl From<io::Error> for SettingsError {
    fn from(value: io::Error) -> Self {
        SettingsError::Io(value)
    }
}

impl From<serde_json::Error> for SettingsError {
    fn from(value: serde_json::Error) -> Self {
        SettingsError::Json(value)
    }
}

pub fn path_in(data_dir: &Path) -> PathBuf {
    data_dir.join(SETTINGS_FILENAME)
}

/// Loads the settings; a missing or unreadable file yields defaults.
pub fn load(data_dir: &Path) -> AppSettings {
    let path = path_in(data_dir);
    let Ok(raw) = fs::read_to_string(path) else {
        return AppSettings::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

/// Saves the settings atomically with mode `0600` on POSIX.
pub fn save(data_dir: &Path, settings: &AppSettings) -> Result<(), SettingsError> {
    fs::create_dir_all(data_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(data_dir, fs::Permissions::from_mode(0o700));
    }
    let json = serde_json::to_string_pretty(settings)?;
    let path = path_in(data_dir);
    let tmp = data_dir.join(format!("{SETTINGS_FILENAME}.tmp-{}", std::process::id()));
    let _ = fs::remove_file(&tmp);
    let result = (|| -> io::Result<()> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(json.as_bytes())?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
        }
        drop(file);
        #[cfg(windows)]
        {
            if path.exists() {
                let _ = fs::remove_file(&path);
            }
        }
        fs::rename(&tmp, &path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(SettingsError::Io)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_safe_and_classic() {
        let settings = AppSettings::default();
        assert_eq!(settings.theme, ThemePreference::System);
        assert!(settings.confirm_browser_downloads);
        assert!(settings.open_progress_automatically);
        assert_eq!(settings.daemon_host, "127.0.0.1");
        assert_eq!(settings.daemon_port, 6810);
        assert_eq!(settings.default_dir, None);
    }

    #[test]
    fn missing_file_yields_defaults_and_roundtrip_persists() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(load(tmp.path()), AppSettings::default());

        let mut settings = AppSettings {
            theme: ThemePreference::Dark,
            default_dir: Some("/home/user/Descargas".to_string()),
            confirm_browser_downloads: false,
            daemon_port: 7000,
            ..AppSettings::default()
        };
        settings.set_category_dir("video", Some("/home/user/Videos"));
        settings.set_category_dir("audio", Some("   "));
        save(tmp.path(), &settings).unwrap();
        assert!(settings.category_dir("audio").is_none());
        assert_eq!(settings.category_dir("video"), Some("/home/user/Videos"));
        assert_eq!(load(tmp.path()), settings);
    }

    #[test]
    fn invalid_file_falls_back_to_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(path_in(tmp.path()), b"not json").unwrap();
        assert_eq!(load(tmp.path()), AppSettings::default());
    }

    #[test]
    fn partial_file_uses_defaults_for_missing_fields() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(
            path_in(tmp.path()),
            br#"{"confirm_browser_downloads": false}"#,
        )
        .unwrap();
        let settings = load(tmp.path());
        assert!(!settings.confirm_browser_downloads);
        assert_eq!(settings.theme, ThemePreference::System);
        assert!(settings.open_progress_automatically);
    }

    #[cfg(unix)]
    #[test]
    fn settings_file_permissions_are_0600() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        save(tmp.path(), &AppSettings::default()).unwrap();
        let mode = fs::metadata(path_in(tmp.path()))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn theme_preference_parses_spanish_and_english_names() {
        assert_eq!(
            ThemePreference::parse("Sistema"),
            Some(ThemePreference::System)
        );
        assert_eq!(
            ThemePreference::parse("claro"),
            Some(ThemePreference::Light)
        );
        assert_eq!(ThemePreference::parse("DARK"), Some(ThemePreference::Dark));
        assert_eq!(ThemePreference::parse("otro"), None);
        for value in [
            ThemePreference::System,
            ThemePreference::Light,
            ThemePreference::Dark,
        ] {
            assert_eq!(ThemePreference::from_index(value.index()), value);
            assert_eq!(ThemePreference::parse(value.as_str()), Some(value));
        }
    }
}
