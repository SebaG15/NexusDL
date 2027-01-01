//! Adaptive transparency / vibrancy (Obsidian Blue) via `window-vibrancy` 0.9.
//!
//! - macOS 26+: `apply_liquid_glass`; macOS < 26: `NSVisualEffectMaterial`.
//!   The window uses `macOSPrivateApi: true` (see tauri.conf.json); outside the
//!   Mac App Store this is fine, inside the App Store it is not accepted.
//! - Windows: Mica (Windows 11), then Acrylic, then Blur; solid fallback when
//!   every effect fails or the OS is old.
//! - Linux: `apply_wayland_blur` only on Wayland compositors with
//!   `ext-background-effect-v1` (for example KDE Plasma 6.8+). X11, Xfce, GPUs
//!   without support, systems with <= 4 GiB RAM or "Ligero" mode fall back to
//!   the solid obsidian surface `#111318` with no `backdrop-blur`.
//!
//! The frontend receives `effects_active` and keeps the surface opaque when the
//! native effect is not available, so text contrast is always guaranteed.

use ndm_core::settings::VisualEffects;
use tauri::WebviewWindow;

/// Lightweight hardware check used by the Linux/X11 fallback.
pub fn low_memory() -> bool {
    ndm_core::auto_tune::detect().total_ram_mb <= 4096
}

/// True when the session can carry native translucency at all.
#[allow(dead_code)]
pub fn platform_capable() -> bool {
    #[cfg(target_os = "linux")]
    {
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        wayland && !low_memory()
    }
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    {
        !low_memory()
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        false
    }
}

#[cfg(target_os = "macos")]
fn macos_major_version() -> u32 {
    let output = std::process::Command::new("sw_vers")
        .arg("-productVersion")
        .output();
    if let Ok(output) = output {
        if output.status.success() {
            let raw = String::from_utf8_lossy(&output.stdout);
            if let Some(major) = raw
                .trim()
                .split('.')
                .next()
                .and_then(|v| v.parse::<u32>().ok())
            {
                return major;
            }
        }
    }
    0
}

fn clear_all(window: &WebviewWindow) {
    #[cfg(target_os = "windows")]
    {
        let _ = window_vibrancy::clear_mica(window.clone());
        let _ = window_vibrancy::clear_acrylic(window.clone());
        let _ = window_vibrancy::clear_blur(window.clone());
    }
    #[cfg(target_os = "macos")]
    {
        let _ = window_vibrancy::clear_liquid_glass(window.clone());
        let _ = window_vibrancy::clear_vibrancy(window.clone());
    }
    #[cfg(target_os = "linux")]
    {
        let _ = window_vibrancy::clear_wayland_blur(window.clone());
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        let _ = window;
    }
}

#[cfg(target_os = "linux")]
fn rounded_rect(window: &WebviewWindow) -> Option<window_vibrancy::RoundedRect> {
    let size = window.outer_size().ok()?;
    Some(window_vibrancy::RoundedRect {
        width: size.width,
        height: size.height,
        radius: 14,
    })
}

/// Applies the effect requested by `mode`. Returns `true` only when a native
/// translucent effect is active, so the UI can choose translucent or opaque.
pub fn apply(window: &WebviewWindow, mode: VisualEffects, dark: bool) -> bool {
    #[cfg(target_os = "linux")]
    let _ = dark;
    clear_all(window);
    if mode == VisualEffects::Light {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() || low_memory() {
            return false;
        }
        // Compositors without ext-background-effect-v1 return an error here.
        let rect = rounded_rect(window);
        window_vibrancy::apply_wayland_blur(window.clone(), rect).is_ok()
    }
    #[cfg(target_os = "windows")]
    {
        if low_memory() {
            return false;
        }
        if window_vibrancy::apply_mica(window.clone(), Some(dark)).is_ok() {
            return true;
        }
        let tint = if dark {
            (18, 19, 24, 205)
        } else {
            (249, 249, 255, 215)
        };
        if window_vibrancy::apply_acrylic(window.clone(), Some(tint)).is_ok() {
            return true;
        }
        window_vibrancy::apply_blur(window.clone(), Some(tint)).is_ok()
    }
    #[cfg(target_os = "macos")]
    {
        if low_memory() {
            return false;
        }
        if macos_major_version() >= 26 {
            let options = window_vibrancy::LiquidGlassOptions::new(
                window_vibrancy::NSGlassEffectViewStyle::Regular,
            )
            .radius(14.0);
            if window_vibrancy::apply_liquid_glass(window.clone(), options).is_ok() {
                return true;
            }
        }
        window_vibrancy::apply_vibrancy(
            window.clone(),
            window_vibrancy::NSVisualEffectMaterial::UnderWindowBackground,
            Some(window_vibrancy::NSVisualEffectState::Active),
            Some(14.0),
        )
        .is_ok()
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        let _ = (window, dark);
        false
    }
}

/// Linux (Intel/Nvidia, X11) WebKitGTK DMA-BUF workaround. Must run BEFORE GTK
/// and WebKitGTK are initialised. The user's own value is always respected.
pub fn linux_dmabuf_quirk() {
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_some() {
            return;
        }
        let has_display = std::env::var_os("DISPLAY").is_some();
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        let x11_session = has_display && !wayland;
        let mut intel_or_nvidia = false;
        if let Ok(cards) = std::fs::read_dir("/sys/class/drm") {
            for card in cards.flatten() {
                let name = card.file_name().to_string_lossy().to_string();
                if !name.starts_with("card") || name.contains('-') {
                    continue;
                }
                let vendor = card.path().join("device/vendor");
                if let Ok(value) = std::fs::read_to_string(vendor) {
                    let v = value.trim().to_ascii_lowercase();
                    // 0x8086 = Intel, 0x10de = Nvidia. Old Intel Bay Trail and
                    // Nvidia X11 drivers render blank windows with DMA-BUF.
                    if v == "0x8086" || v == "0x10de" {
                        intel_or_nvidia = true;
                        break;
                    }
                }
            }
        }
        if x11_session || (intel_or_nvidia && !wayland) {
            std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        }
    }
}
