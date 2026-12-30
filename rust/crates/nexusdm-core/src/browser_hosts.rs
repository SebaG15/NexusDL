//! Native Messaging host registration for every supported browser.
//!
//! Registers the absolute path of the running `nexusdm` binary for Chrome,
//! Chromium, Brave, Edge, Vivaldi, Opera, Firefox, LibreWolf, Waterfox, Floorp
//! and Zen on Linux, macOS and Windows. `--dry-run` reports what would be
//! written without touching the system.
//!
//! The Chromium extension ID is derived from the public key bundled in
//! `extension/manifest.chromium.json` and the Firefox `gecko.id` comes from
//! `extension/manifest.firefox.json`, so both IDs always match the shipped
//! extension exactly.

use crate::native_messaging::NATIVE_HOST_NAME;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(target_os = "windows")]
use std::process::Command;

const CHROMIUM_MANIFEST_JSON: &str = include_str!("../../../extension/manifest.chromium.json");
const FIREFOX_MANIFEST_JSON: &str = include_str!("../../../extension/manifest.firefox.json");

#[derive(Debug)]
pub enum BrowserHostError {
    Io(String),
    InvalidManifest(String),
    Registry(String),
}

impl fmt::Display for BrowserHostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BrowserHostError::Io(msg) => write!(f, "error de archivo: {msg}"),
            BrowserHostError::InvalidManifest(msg) => {
                write!(f, "manifiesto de extensión inválido: {msg}")
            }
            BrowserHostError::Registry(msg) => write!(f, "error de registro: {msg}"),
        }
    }
}

impl std::error::Error for BrowserHostError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostFamily {
    Chromium,
    Firefox,
}

impl HostFamily {
    pub fn as_str(self) -> &'static str {
        match self {
            HostFamily::Chromium => "chromium",
            HostFamily::Firefox => "firefox",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostTarget {
    pub browser: String,
    pub family: HostFamily,
    /// Manifest path on every OS (Windows also registers this path).
    pub manifest_path: PathBuf,
    /// Registry key on Windows (empty on other OS).
    pub registry_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostEntry {
    pub browser: String,
    pub family: String,
    pub manifest_path: PathBuf,
    pub registry_key: Option<String>,
    pub manifest: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostsReport {
    pub host_name: String,
    pub host_path: PathBuf,
    pub chromium_extension_id: String,
    pub firefox_gecko_id: String,
    pub dry_run: bool,
    pub entries: Vec<HostEntry>,
}

/// Chromium extension ID: first 128 bits of SHA-256 over the DER public key,
/// with each nibble mapped `0..f` to `a..p`.
pub fn chromium_extension_id_from_key(public_key_base64: &str) -> Option<String> {
    let der = base64_decode(public_key_base64)?;
    let digest = Sha256::digest(&der);
    let mut id = String::with_capacity(32);
    for byte in &digest[..16] {
        id.push((b'a' + (byte >> 4)) as char);
        id.push((b'a' + (byte & 0x0f)) as char);
    }
    Some(id)
}

pub fn chromium_extension_id() -> String {
    chromium_manifest_key()
        .and_then(|key| chromium_extension_id_from_key(&key))
        .unwrap_or_default()
}

pub fn firefox_gecko_id() -> String {
    serde_json::from_str::<Value>(FIREFOX_MANIFEST_JSON)
        .ok()
        .and_then(|v| {
            v.pointer("/browser_specific_settings/gecko/id")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default()
}

pub fn chromium_manifest_key() -> Option<String> {
    serde_json::from_str::<Value>(CHROMIUM_MANIFEST_JSON)
        .ok()
        .and_then(|v| v.get("key").and_then(Value::as_str).map(str::to_string))
}

pub fn chromium_host_manifest(host_path: &Path) -> Value {
    let id = chromium_extension_id();
    json!({
        "name": NATIVE_HOST_NAME,
        "description": "Nexus Download Manager native messaging host",
        "path": host_path.to_string_lossy(),
        "type": "stdio",
        "allowed_origins": [format!("chrome-extension://{id}/")],
    })
}

pub fn firefox_host_manifest(host_path: &Path) -> Value {
    let gecko_id = firefox_gecko_id();
    json!({
        "name": NATIVE_HOST_NAME,
        "description": "Nexus Download Manager native messaging host",
        "path": host_path.to_string_lossy(),
        "type": "stdio",
        "allowed_extensions": [gecko_id],
    })
}

fn chromium_config_dirs(home: &Path) -> Vec<(&'static str, PathBuf, &'static str)> {
    #[cfg(target_os = "macos")]
    {
        let base = home.join("Library/Application Support");
        vec![
            (
                "Chrome",
                base.join("Google/Chrome"),
                "Software\\Google\\Chrome\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Chromium",
                base.join("Chromium"),
                "Software\\Chromium\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Brave",
                base.join("BraveSoftware/Brave-Browser"),
                "Software\\BraveSoftware\\Brave-Browser\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Edge",
                base.join("Microsoft Edge"),
                "Software\\Microsoft\\Edge\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Vivaldi",
                base.join("Vivaldi"),
                "Software\\Vivaldi\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Opera",
                base.join("Opera Software/Opera"),
                "Software\\Opera Software\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
        ]
    }
    #[cfg(target_os = "windows")]
    {
        let base = home.join("AppData/Local");
        vec![
            (
                "Chrome",
                base.join("Google/Chrome/User Data"),
                "Software\\Google\\Chrome\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Chromium",
                base.join("Chromium/User Data"),
                "Software\\Chromium\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Brave",
                base.join("BraveSoftware/Brave-Browser/User Data"),
                "Software\\BraveSoftware\\Brave-Browser\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Edge",
                base.join("Microsoft/Edge/User Data"),
                "Software\\Microsoft\\Edge\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Vivaldi",
                base.join("Vivaldi/User Data"),
                "Software\\Vivaldi\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Opera",
                base.join("Opera Software/Opera Stable"),
                "Software\\Opera Software\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
        ]
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let base = home.join(".config");
        vec![
            (
                "Chrome",
                base.join("google-chrome/NativeMessagingHosts"),
                "Software\\Google\\Chrome\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Chromium",
                base.join("chromium/NativeMessagingHosts"),
                "Software\\Chromium\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Brave",
                base.join("BraveSoftware/Brave-Browser/NativeMessagingHosts"),
                "Software\\BraveSoftware\\Brave-Browser\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Edge",
                base.join("microsoft-edge/NativeMessagingHosts"),
                "Software\\Microsoft\\Edge\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Vivaldi",
                base.join("vivaldi/NativeMessagingHosts"),
                "Software\\Vivaldi\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Opera",
                base.join("opera/NativeMessagingHosts"),
                "Software\\Opera Software\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
        ]
    }
}

fn firefox_config_dirs(home: &Path) -> Vec<(&'static str, PathBuf, &'static str)> {
    #[cfg(target_os = "macos")]
    {
        let base = home.join("Library/Application Support");
        vec![
            (
                "Firefox",
                base.join("Mozilla/NativeMessagingHosts"),
                "Software\\Mozilla\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "LibreWolf",
                base.join("LibreWolf/NativeMessagingHosts"),
                "Software\\LibreWolf\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Waterfox",
                base.join("Waterfox/NativeMessagingHosts"),
                "Software\\Waterfox\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Floorp",
                base.join("Floorp/NativeMessagingHosts"),
                "Software\\Floorp\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Zen",
                base.join("Zen/NativeMessagingHosts"),
                "Software\\Zen\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
        ]
    }
    #[cfg(target_os = "windows")]
    {
        let base = home.join("AppData/Roaming");
        vec![
            (
                "Firefox",
                base.join("Mozilla/NativeMessagingHosts"),
                "Software\\Mozilla\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "LibreWolf",
                base.join("LibreWolf/NativeMessagingHosts"),
                "Software\\LibreWolf\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Waterfox",
                base.join("Waterfox/NativeMessagingHosts"),
                "Software\\Waterfox\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Floorp",
                base.join("Floorp/NativeMessagingHosts"),
                "Software\\Floorp\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Zen",
                base.join("Zen/NativeMessagingHosts"),
                "Software\\Zen\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
        ]
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        vec![
            (
                "Firefox",
                home.join(".mozilla/native-messaging-hosts"),
                "Software\\Mozilla\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "LibreWolf",
                home.join(".librewolf/native-messaging-hosts"),
                "Software\\LibreWolf\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Waterfox",
                home.join(".waterfox/native-messaging-hosts"),
                "Software\\Waterfox\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Floorp",
                home.join(".floorp/native-messaging-hosts"),
                "Software\\Floorp\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
            (
                "Zen",
                home.join(".zen/native-messaging-hosts"),
                "Software\\Zen\\NativeMessagingHosts\\com.nexusdm.bridge",
            ),
        ]
    }
}

/// Lists every browser target with its manifest path (and Windows registry
/// key where applicable).
pub fn targets(home: &Path, data_dir: &Path) -> Vec<HostTarget> {
    let mut out = Vec::new();
    for (browser, dir, key) in chromium_config_dirs(home) {
        let manifest_path = if cfg!(target_os = "windows") {
            data_dir
                .join("browser_hosts")
                .join(format!("chromium-{}.json", browser.to_ascii_lowercase()))
        } else {
            dir.join(format!("{NATIVE_HOST_NAME}.json"))
        };
        out.push(HostTarget {
            browser: browser.to_string(),
            family: HostFamily::Chromium,
            manifest_path,
            registry_key: if cfg!(target_os = "windows") {
                Some(key.to_string())
            } else {
                None
            },
        });
    }
    for (browser, dir, key) in firefox_config_dirs(home) {
        let manifest_path = if cfg!(target_os = "windows") {
            data_dir
                .join("browser_hosts")
                .join(format!("firefox-{}.json", browser.to_ascii_lowercase()))
        } else {
            dir.join(format!("{NATIVE_HOST_NAME}.json"))
        };
        out.push(HostTarget {
            browser: browser.to_string(),
            family: HostFamily::Firefox,
            manifest_path,
            registry_key: if cfg!(target_os = "windows") {
                Some(key.to_string())
            } else {
                None
            },
        });
    }
    out
}

/// When invoked from `nexusdm-gui`, resolves the sibling `nexusdm` bridge
/// binary in the same directory so browsers always launch the CLI bridge.
pub fn resolve_bridge_binary(current_exe: &Path) -> PathBuf {
    let file_name = current_exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let sibling_name = if file_name == "nexusdm-gui.exe" {
        Some("nexusdm.exe")
    } else if file_name == "nexusdm-gui" {
        Some("nexusdm")
    } else {
        None
    };
    if let (Some(parent), Some(name)) = (current_exe.parent(), sibling_name) {
        let candidate = parent.join(name);
        if candidate.is_file() {
            return candidate;
        }
    }
    current_exe.to_path_buf()
}

pub fn install(dry_run: bool) -> Result<HostsReport, BrowserHostError> {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let data_dir = crate::paths::data_dir();
    let exe = std::env::current_exe()
        .map_err(|e| BrowserHostError::Io(e.to_string()))?
        .canonicalize()
        .unwrap_or_else(|_| std::env::current_exe().unwrap_or_default());
    let host_exe = resolve_bridge_binary(&exe);
    install_with_home(dry_run, &home, &data_dir, &host_exe)
}

pub fn uninstall(dry_run: bool) -> Result<HostsReport, BrowserHostError> {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let data_dir = crate::paths::data_dir();
    let exe = std::env::current_exe()
        .map_err(|e| BrowserHostError::Io(e.to_string()))?
        .canonicalize()
        .unwrap_or_else(|_| std::env::current_exe().unwrap_or_default());
    let host_exe = resolve_bridge_binary(&exe);
    uninstall_with_home(dry_run, &home, &data_dir, &host_exe)
}

pub fn install_with_home(
    dry_run: bool,
    home: &Path,
    data_dir: &Path,
    host_path: &Path,
) -> Result<HostsReport, BrowserHostError> {
    let entries = build_entries(home, data_dir, host_path)?;
    if !dry_run {
        for entry in &entries {
            if let Some(parent) = entry.manifest_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| BrowserHostError::Io(format!("{}: {e}", parent.display())))?;
            }
            let json = serde_json::to_string_pretty(&entry.manifest)
                .map_err(|e| BrowserHostError::InvalidManifest(e.to_string()))?;
            fs::write(&entry.manifest_path, json).map_err(|e| {
                BrowserHostError::Io(format!("{}: {e}", entry.manifest_path.display()))
            })?;
            if let Some(key) = &entry.registry_key {
                registry_add(key, &entry.manifest_path)?;
            }
        }
    }
    Ok(HostsReport {
        host_name: NATIVE_HOST_NAME.to_string(),
        host_path: host_path.to_path_buf(),
        chromium_extension_id: chromium_extension_id(),
        firefox_gecko_id: firefox_gecko_id(),
        dry_run,
        entries,
    })
}

pub fn uninstall_with_home(
    dry_run: bool,
    home: &Path,
    data_dir: &Path,
    host_path: &Path,
) -> Result<HostsReport, BrowserHostError> {
    let entries = build_entries(home, data_dir, host_path)?;
    if !dry_run {
        for entry in &entries {
            if entry.manifest_path.exists() {
                fs::remove_file(&entry.manifest_path).map_err(|e| {
                    BrowserHostError::Io(format!("{}: {e}", entry.manifest_path.display()))
                })?;
            }
            if let Some(key) = &entry.registry_key {
                registry_delete(key)?;
            }
        }
    }
    Ok(HostsReport {
        host_name: NATIVE_HOST_NAME.to_string(),
        host_path: host_path.to_path_buf(),
        chromium_extension_id: chromium_extension_id(),
        firefox_gecko_id: firefox_gecko_id(),
        dry_run,
        entries,
    })
}

fn build_entries(
    home: &Path,
    data_dir: &Path,
    host_path: &Path,
) -> Result<Vec<HostEntry>, BrowserHostError> {
    let chromium = chromium_host_manifest(host_path);
    let firefox = firefox_host_manifest(host_path);
    Ok(targets(home, data_dir)
        .into_iter()
        .map(|target| HostEntry {
            browser: target.browser,
            family: target.family.as_str().to_string(),
            manifest_path: target.manifest_path,
            registry_key: target.registry_key,
            manifest: match target.family {
                HostFamily::Chromium => chromium.clone(),
                HostFamily::Firefox => firefox.clone(),
            },
        })
        .collect())
}

#[cfg(target_os = "windows")]
fn registry_add(key: &str, manifest_path: &Path) -> Result<(), BrowserHostError> {
    let status = registry_command()
        .args([
            "add",
            key,
            "/ve",
            "/t",
            "REG_SZ",
            "/d",
            &manifest_path.to_string_lossy(),
            "/f",
        ])
        .status()
        .map_err(|e| BrowserHostError::Registry(e.to_string()))?;
    if status.success() {
        Ok(())
    } else {
        Err(BrowserHostError::Registry(format!(
            "reg add falló para {key}"
        )))
    }
}

#[cfg(target_os = "windows")]
fn registry_delete(key: &str) -> Result<(), BrowserHostError> {
    let _ = registry_command().args(["delete", key, "/f"]).status();
    Ok(())
}

#[cfg(target_os = "windows")]
fn registry_command() -> Command {
    let mut cmd = Command::new("reg");
    crate::sidecars::clean_subprocess_env(&mut cmd);
    cmd
}

#[cfg(not(target_os = "windows"))]
fn registry_add(_key: &str, _manifest_path: &Path) -> Result<(), BrowserHostError> {
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn registry_delete(_key: &str) -> Result<(), BrowserHostError> {
    Ok(())
}

fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let cleaned: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(cleaned.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in cleaned {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => continue,
            _ => return None,
        };
        buffer = (buffer << 6) | value as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_match_the_shipped_extension_manifests() {
        let key = chromium_manifest_key().expect("chromium manifest key");
        let id = chromium_extension_id_from_key(&key).unwrap();
        assert_eq!(id.len(), 32);
        assert!(id.chars().all(|c| ('a'..='p').contains(&c)));

        let firefox: Value = serde_json::from_str(FIREFOX_MANIFEST_JSON).unwrap();
        assert_eq!(
            firefox["browser_specific_settings"]["gecko"]["id"],
            "nexusdm@nexusdm.local"
        );
        assert_eq!(firefox_gecko_id(), "nexusdm@nexusdm.local");

        let manifest = chromium_host_manifest(Path::new("/usr/bin/nexusdm"));
        assert_eq!(
            manifest["allowed_origins"][0],
            format!("chrome-extension://{id}/")
        );
        assert_eq!(manifest["name"], NATIVE_HOST_NAME);
        let firefox_manifest = firefox_host_manifest(Path::new("/usr/bin/nexusdm"));
        assert_eq!(
            firefox_manifest["allowed_extensions"][0],
            "nexusdm@nexusdm.local"
        );
    }

    #[test]
    fn targets_include_all_eleven_browsers() {
        let home = Path::new("/home/tester");
        let data = Path::new("/data/nexusdm");
        let targets = targets(home, data);
        let names: Vec<&str> = targets.iter().map(|t| t.browser.as_str()).collect();
        for expected in [
            "Chrome",
            "Chromium",
            "Brave",
            "Edge",
            "Vivaldi",
            "Opera",
            "Firefox",
            "LibreWolf",
            "Waterfox",
            "Floorp",
            "Zen",
        ] {
            assert!(names.contains(&expected), "missing {expected}: {names:?}");
        }
        assert_eq!(targets.len(), 11);
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            let chrome = targets.iter().find(|t| t.browser == "Chrome").unwrap();
            assert_eq!(
                chrome.manifest_path,
                Path::new("/home/tester/.config/google-chrome/NativeMessagingHosts/com.nexusdm.bridge.json")
            );
        }
        for target in &targets {
            assert_eq!(
                target.manifest_path.extension().and_then(|e| e.to_str()),
                Some("json"),
                "{}",
                target.manifest_path.display()
            );
            if !cfg!(target_os = "windows") {
                assert!(target
                    .manifest_path
                    .ends_with(format!("{NATIVE_HOST_NAME}.json")));
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn install_and_uninstall_write_and_remove_manifests() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let data = tmp.path().join("data");
        let exe = tmp.path().join("nexusdm");
        std::fs::write(&exe, b"fake").unwrap();

        let dry = install_with_home(true, &home, &data, &exe).unwrap();
        assert!(dry.dry_run);
        assert_eq!(dry.entries.len(), 11);
        assert!(!home.exists(), "dry-run must not create files");

        let report = install_with_home(false, &home, &data, &exe).unwrap();
        assert!(!report.dry_run);
        for entry in &report.entries {
            let on_disk: Value =
                serde_json::from_str(&std::fs::read_to_string(&entry.manifest_path).unwrap())
                    .unwrap();
            assert_eq!(on_disk, entry.manifest.clone());
            assert_eq!(on_disk["path"], exe.to_string_lossy().as_ref());
        }
        let chrome_manifest_path = report
            .entries
            .iter()
            .find(|e| e.browser == "Chrome")
            .unwrap()
            .manifest_path
            .clone();
        let chromium_manifest: Value =
            serde_json::from_str(&std::fs::read_to_string(&chrome_manifest_path).unwrap()).unwrap();
        assert_eq!(
            chromium_manifest["allowed_origins"][0],
            format!("chrome-extension://{}/", chromium_extension_id())
        );

        uninstall_with_home(false, &home, &data, &exe).unwrap();
        for entry in &report.entries {
            assert!(
                !entry.manifest_path.exists(),
                "{} must be removed",
                entry.manifest_path.display()
            );
        }
    }
}
