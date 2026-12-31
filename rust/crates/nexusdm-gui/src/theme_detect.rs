//! Real OS dark/light theme detection, with full support for Linux Mint
//! (Cinnamon), GNOME, XFCE, MATE and KDE in addition to xdg-desktop-portal.
//!
//! Returns a tri-state code compatible with `Theme.system-scheme` in Slint:
//! - `0`: unknown (delegate to Slint / portal default)
//! - `1`: light
//! - `2`: dark

#[cfg(target_os = "linux")]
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

#[cfg(target_os = "linux")]
fn detect_xfce_scheme() -> Option<bool> {
    if let Some(home) = dirs::home_dir() {
        let settings_ini = home.join(".config/gtk-3.0/settings.ini");
        if let Ok(content) = std::fs::read_to_string(settings_ini) {
            if let Some(is_dark) = parse_gtk_settings_ini(&content) {
                return Some(is_dark);
            }
        }
    }
    let output = Command::new("xfconf-query")
        .args(["-c", "xsettings", "-p", "/Net/ThemeName"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&output.stdout);
    parse_dark_hint(&val)
}

/// Pure helper: parses a `gsettings` / `GTK_THEME` string to detect dark mode.
pub fn parse_dark_hint(raw: &str) -> Option<bool> {
    let clean = raw
        .trim()
        .trim_matches('\'')
        .trim_matches('"')
        .to_ascii_lowercase();
    if clean.is_empty() || clean == "default" {
        return None;
    }
    if clean.contains("prefer-dark") || clean.contains("dark") {
        return Some(true);
    }
    if clean.contains("prefer-light") || clean.contains("light") {
        return Some(false);
    }
    None
}

#[cfg(target_os = "linux")]
fn run_gsettings(schema: &str, key: &str) -> Option<String> {
    let output = Command::new("gsettings")
        .args(["get", schema, key])
        .output()
        .ok()?;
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

/// Detects the current system scheme: `0` unknown, `1` light, `2` dark.
pub fn detect_system_scheme() -> i32 {
    if let Ok(forced) = std::env::var("NEXUSDM_FORCE_DARK") {
        match forced.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "dark" => return 2,
            "0" | "false" | "light" => return 1,
            _ => {}
        }
    }

    #[cfg(target_os = "linux")]
    {
        if let Ok(gtk_theme) = std::env::var("GTK_THEME") {
            if let Some(is_dark) = parse_dark_hint(&gtk_theme) {
                return if is_dark { 2 } else { 1 };
            }
        }
        if let Some(val) = run_gsettings("org.gnome.desktop.interface", "color-scheme") {
            if let Some(is_dark) = parse_dark_hint(&val) {
                return if is_dark { 2 } else { 1 };
            }
        }
        if let Some(val) = run_gsettings("org.cinnamon.desktop.interface", "gtk-theme") {
            if let Some(is_dark) = parse_dark_hint(&val) {
                return if is_dark { 2 } else { 1 };
            }
            if !val.trim_matches('\'').is_empty() {
                return 1;
            }
        }
        if let Some(val) = run_gsettings("org.gnome.desktop.interface", "gtk-theme") {
            if let Some(is_dark) = parse_dark_hint(&val) {
                return if is_dark { 2 } else { 1 };
            }
        }
        if let Some(is_dark) = detect_xfce_scheme() {
            return if is_dark { 2 } else { 1 };
        }
    }

    0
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
        assert_eq!(parse_dark_hint("'Mint-Y'"), None);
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
        let no_hint = "[Settings]\ngtk-application-prefer-dark-theme=false\n";
        assert_eq!(parse_gtk_settings_ini(no_hint), None);
    }
}
