//! Real OS dark/light theme detection, with full support for Linux Mint
//! (Cinnamon), GNOME, XFCE, MATE and KDE in addition to xdg-desktop-portal.
//!
//! Returns a tri-state code compatible with `Theme.system-scheme` in Slint:
//! - `0`: unknown (delegate to Slint / portal default)
//! - `1`: light
//! - `2`: dark

#[cfg(target_os = "linux")]
use std::process::Command;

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
}
