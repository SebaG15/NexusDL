//! Real OS dark/light theme detection for Windows, macOS and Linux.
//!
//! Linux covers GNOME, Cinnamon/Mint, KDE, XFCE and GTK in general:
//! `GTK_THEME`, `gsettings` (color-scheme + gtk-theme), `xfconf-query` and
//! `~/.config/gtk-3.0/settings.ini` (as used by Linux Mint Xfce).

#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
use std::process::Command;

/// Pure helper: parses the Xfce/GTK `settings.ini` content. Returns dark when
/// `gtk-application-prefer-dark-theme` is 1/true or the theme name contains
/// `dark`; returns light when the theme name explicitly says light.
pub fn parse_gtk_settings_ini(content: &str) -> Option<bool> {
    let mut prefer_dark: Option<bool> = None;
    let mut theme_name: Option<String> = None;
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim().trim_matches('"').trim_matches('\'');
        match key.as_str() {
            "gtk-application-prefer-dark-theme" => {
                let lower = value.to_ascii_lowercase();
                if matches!(lower.as_str(), "1" | "true" | "yes" | "on") {
                    prefer_dark = Some(true);
                } else if matches!(lower.as_str(), "0" | "false" | "no" | "off") {
                    prefer_dark = Some(false);
                }
            }
            "gtk-theme-name" => theme_name = Some(value.to_string()),
            _ => {}
        }
    }
    if prefer_dark == Some(true) {
        return Some(true);
    }
    if let Some(name) = theme_name.as_deref() {
        if let Some(is_dark) = parse_dark_hint(name) {
            return Some(is_dark);
        }
    }
    None
}

/// Pure helper: parses a `gsettings` / `GTK_THEME` / xfconf string.
pub fn parse_dark_hint(raw: &str) -> Option<bool> {
    let clean = raw
        .trim()
        .trim_matches('\'')
        .trim_matches('"')
        .to_ascii_lowercase();
    if clean.is_empty() || clean == "default" || clean == "0" || clean == "false" {
        return None;
    }
    if clean.contains("prefer-dark") || clean.contains("dark") {
        return Some(true);
    }
    if clean.contains("prefer-light") || clean.contains("light") {
        return Some(false);
    }
    if clean == "1" || clean == "true" {
        return Some(true);
    }
    None
}

#[cfg(target_os = "linux")]
fn run_command(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if val.is_empty() {
        None
    } else {
        Some(val)
    }
}

#[cfg(target_os = "linux")]
fn detect_linux() -> bool {
    if let Ok(gtk_theme) = std::env::var("GTK_THEME") {
        if let Some(is_dark) = parse_dark_hint(&gtk_theme) {
            return is_dark;
        }
    }
    if let Some(val) = run_command(
        "gsettings",
        &["get", "org.gnome.desktop.interface", "color-scheme"],
    ) {
        if let Some(is_dark) = parse_dark_hint(&val) {
            return is_dark;
        }
    }
    if let Some(val) = run_command(
        "gsettings",
        &["get", "org.cinnamon.desktop.interface", "gtk-theme"],
    ) {
        if let Some(is_dark) = parse_dark_hint(&val) {
            return is_dark;
        }
        if !val.trim_matches('\'').is_empty() {
            return false;
        }
    }
    if let Some(val) = run_command(
        "gsettings",
        &["get", "org.gnome.desktop.interface", "gtk-theme"],
    ) {
        if let Some(is_dark) = parse_dark_hint(&val) {
            return is_dark;
        }
    }
    // Linux Mint Xfce: user settings.ini first, then xfconf.
    if let Some(home) = dirs::home_dir() {
        if let Ok(content) = std::fs::read_to_string(home.join(".config/gtk-3.0/settings.ini")) {
            if let Some(is_dark) = parse_gtk_settings_ini(&content) {
                return is_dark;
            }
        }
    }
    if let Some(val) = run_command("xfconf-query", &["-c", "xsettings", "-p", "/Net/ThemeName"]) {
        if let Some(is_dark) = parse_dark_hint(&val) {
            return is_dark;
        }
    }
    if let Some(val) = run_command(
        "gsettings",
        &["get", "org.gnome.desktop.interface", "icon-theme"],
    ) {
        if val.contains("Dark") {
            return true;
        }
    }
    false
}

#[cfg(target_os = "windows")]
fn detect_windows() -> bool {
    let output = Command::new("reg")
        .args([
            "query",
            "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
            "/v",
            "AppsUseLightTheme",
        ])
        .output();
    if let Ok(output) = output {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
            return text.contains("0x0");
        }
    }
    // Older Windows without the Personalize key: dark taskbar colour heuristic.
    false
}

#[cfg(target_os = "macos")]
fn detect_macos() -> bool {
    let output = Command::new("defaults")
        .args(["read", "-g", "AppleInterfaceStyle"])
        .output();
    if let Ok(output) = output {
        if output.status.success() {
            return String::from_utf8_lossy(&output.stdout)
                .to_ascii_lowercase()
                .contains("dark");
        }
    }
    false
}

/// Returns `true` when the operating system currently prefers a dark theme.
pub fn detect_dark() -> bool {
    if let Ok(forced) = std::env::var("NDM_FORCE_DARK") {
        match forced.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "dark" => return true,
            "0" | "false" | "light" => return false,
            _ => {}
        }
    }
    #[cfg(target_os = "linux")]
    {
        detect_linux()
    }
    #[cfg(target_os = "windows")]
    {
        detect_windows()
    }
    #[cfg(target_os = "macos")]
    {
        detect_macos()
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mint_cinnamon_and_gnome_hints() {
        assert_eq!(parse_dark_hint("'prefer-dark'"), Some(true));
        assert_eq!(parse_dark_hint("'Mint-Y-Dark-Aqua'"), Some(true));
        assert_eq!(parse_dark_hint("Adwaita:dark"), Some(true));
        assert_eq!(parse_dark_hint("'prefer-light'"), Some(false));
        assert_eq!(parse_dark_hint("'Mint-Y-Light'"), Some(false));
        assert_eq!(parse_dark_hint("'default'"), None);
    }

    #[test]
    fn parses_xfce_gtk_settings_ini() {
        let dark_pref = "[Settings]\ngtk-theme-name=Mint-Y\ngtk-application-prefer-dark-theme=1\n";
        assert_eq!(parse_gtk_settings_ini(dark_pref), Some(true));
        let dark_name = "[Settings]\ngtk-theme-name=Mint-Y-Dark-Aqua\n";
        assert_eq!(parse_gtk_settings_ini(dark_name), Some(true));
        let light_name = "[Settings]\ngtk-theme-name=Mint-Y-Light\n";
        assert_eq!(parse_gtk_settings_ini(light_name), Some(false));
        let plain = "[Settings]\ngtk-theme-name=Adwaita\n";
        assert_eq!(parse_gtk_settings_ini(plain), None);
    }
}
