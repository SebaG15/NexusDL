//! Real outbound proxy configuration shared by the native HTTP engine and the
//! external multimedia components.
//!
//! Modes: `none` (no proxy), `system` (environment/system proxy), `http`
//! (HTTP/HTTPS proxy URL) and `socks5` (SOCKS5 proxy URL, with `reqwest`'s
//! `socks` feature). The GUI and the daemon load the preference from
//! `gui_settings.json` and push it here once at startup and on every save.

use crate::settings::{AppSettings, ProxyMode};
use reqwest::ClientBuilder;
use std::process::Command;
use std::sync::{OnceLock, RwLock};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProxyConfig {
    pub mode: ProxyMode,
    pub url: String,
}

static CONFIG: OnceLock<RwLock<ProxyConfig>> = OnceLock::new();

fn cell() -> &'static RwLock<ProxyConfig> {
    CONFIG.get_or_init(|| RwLock::new(ProxyConfig::default()))
}

pub fn set_config(config: ProxyConfig) {
    if let Ok(mut guard) = cell().write() {
        *guard = config;
    }
}

pub fn current() -> ProxyConfig {
    cell().read().map(|guard| guard.clone()).unwrap_or_default()
}

pub fn from_settings(settings: &AppSettings) -> ProxyConfig {
    ProxyConfig {
        mode: settings.proxy_mode,
        url: settings.proxy_url.trim().to_string(),
    }
}

/// Validates a proxy URL for the given mode and returns the normalized URL
/// (always with an explicit scheme). Empty `url` for `http`/`socks5` is an
/// error; `none` and `system` ignore the URL.
pub fn normalize_url(mode: ProxyMode, url: &str) -> Result<Option<String>, String> {
    let trimmed = url.trim();
    match mode {
        ProxyMode::None | ProxyMode::System => Ok(None),
        ProxyMode::Http => {
            if trimmed.is_empty() {
                return Err(
                    "indica la URL del proxy HTTP/HTTPS (ej. http://127.0.0.1:8080)".to_string(),
                );
            }
            let full = if trimmed.contains("://") {
                trimmed.to_string()
            } else {
                format!("http://{trimmed}")
            };
            let parsed =
                reqwest::Url::parse(&full).map_err(|_| "URL de proxy inválida".to_string())?;
            if !matches!(parsed.scheme(), "http" | "https") {
                return Err("el proxy HTTP debe empezar por http:// o https://".to_string());
            }
            if parsed.host_str().is_none() {
                return Err("la URL del proxy no tiene servidor".to_string());
            }
            Ok(Some(full))
        }
        ProxyMode::Socks5 => {
            if trimmed.is_empty() {
                return Err(
                    "indica la URL del proxy SOCKS5 (ej. socks5://127.0.0.1:1080)".to_string(),
                );
            }
            let full = if trimmed.contains("://") {
                trimmed.to_string()
            } else {
                format!("socks5://{trimmed}")
            };
            let parsed =
                reqwest::Url::parse(&full).map_err(|_| "URL de proxy inválida".to_string())?;
            if !matches!(parsed.scheme(), "socks5" | "socks5h") {
                return Err("el proxy SOCKS5 debe empezar por socks5://".to_string());
            }
            if parsed.host_str().is_none() {
                return Err("la URL del proxy no tiene servidor".to_string());
            }
            Ok(Some(full))
        }
    }
}

/// Applies the active proxy to a `reqwest` client builder.
pub fn apply_to_builder(builder: ClientBuilder) -> ClientBuilder {
    let config = current();
    match config.mode {
        ProxyMode::None => builder.no_proxy(),
        // `reqwest` already reads HTTP_PROXY/HTTPS_PROXY/ALL_PROXY/NO_PROXY.
        ProxyMode::System => builder,
        ProxyMode::Http | ProxyMode::Socks5 => match normalize_url(config.mode, &config.url) {
            Ok(Some(url)) => match reqwest::Proxy::all(&url) {
                Ok(proxy) => builder.proxy(proxy),
                Err(_) => builder,
            },
            _ => builder,
        },
    }
}

/// Applies the proxy (or removes inherited proxy variables when the user chose
/// "Sin proxy") to external components launched by the daemon.
pub fn apply_to_env(cmd: &mut Command) {
    let config = current();
    match config.mode {
        ProxyMode::None => {
            for name in [
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "ALL_PROXY",
                "http_proxy",
                "https_proxy",
                "all_proxy",
            ] {
                cmd.env_remove(name);
            }
        }
        ProxyMode::System => {}
        ProxyMode::Http | ProxyMode::Socks5 => {
            if let Ok(Some(url)) = normalize_url(config.mode, &config.url) {
                for name in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
                    cmd.env(name, &url);
                }
                for name in ["http_proxy", "https_proxy", "all_proxy"] {
                    cmd.env(name, &url);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_http_and_socks5_urls() {
        assert_eq!(normalize_url(ProxyMode::None, "x"), Ok(None));
        assert_eq!(normalize_url(ProxyMode::System, "x"), Ok(None));
        assert_eq!(
            normalize_url(ProxyMode::Http, "127.0.0.1:8080"),
            Ok(Some("http://127.0.0.1:8080".to_string()))
        );
        assert_eq!(
            normalize_url(ProxyMode::Socks5, "socks5://127.0.0.1:1080"),
            Ok(Some("socks5://127.0.0.1:1080".to_string()))
        );
        assert!(normalize_url(ProxyMode::Http, "socks5://127.0.0.1:1080").is_err());
        assert!(normalize_url(ProxyMode::Socks5, "").is_err());
    }

    #[test]
    fn applying_http_proxy_builds_a_client() {
        set_config(ProxyConfig {
            mode: ProxyMode::Http,
            url: "http://127.0.0.1:8080".to_string(),
        });
        let builder = crate::http_transport::build_client("Nexus Download Manager test");
        assert!(builder.is_ok());
        set_config(ProxyConfig::default());
    }
}
