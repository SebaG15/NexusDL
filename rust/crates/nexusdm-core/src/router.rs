//! Automatic engine router (`auto` mode) with visible fallback chains.
//!
//! Routing rules (no artificial ceiling):
//! - `magnet:?`, `*.torrent`, bare infohash → `librqbit` → `aria2c`.
//! - `rclone://` / cloud remotes (`gdrive:`, `s3:`, `mega:`, `webdav:`, ...)
//!   → `rclone`.
//! - `ftp://`, `sftp://`, `ftps://`, `*.metalink`, `*.meta4` → `aria2c` →
//!   `rclone`.
//! - `.m3u8`, `.mpd`, HLS/DASH MIME → `N_m3u8DL-RE` → `ffmpeg` → `yt-dlp`.
//! - Video/audio web pages supported by `yt-dlp` → `yt-dlp`.
//! - Galleries supported by `gallery-dl` → `gallery-dl`.
//! - Direct HTTP/HTTPS → native `HttpEngine`; on `HtmlPageNotDirectFile` it
//!   tries the extractors (`yt-dlp` / `gallery-dl`) before failing.
//!
//! Runtime fallback is limited to 2 hops (no loops). `401/403/410` (expired
//! link) and DRM errors never trigger a fallback.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fmt;
use std::future::Future;

pub const MAX_FALLBACK_HOPS: usize = 2;
pub const AUTO_MODE: &str = "auto";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineKind {
    NativeHttp,
    Librqbit,
    Aria2c,
    Rclone,
    Nm3u8dlRe,
    Ffmpeg,
    YtDlp,
    GalleryDl,
}

impl EngineKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EngineKind::NativeHttp => "native_http",
            EngineKind::Librqbit => "librqbit",
            EngineKind::Aria2c => "aria2c",
            EngineKind::Rclone => "rclone",
            EngineKind::Nm3u8dlRe => "n_m3u8dl_re",
            EngineKind::Ffmpeg => "ffmpeg",
            EngineKind::YtDlp => "yt_dlp",
            EngineKind::GalleryDl => "gallery_dl",
        }
    }

    /// Parses an engine key used by the GUI manual override (`native_http`,
    /// `aria2c`, `yt_dlp`, `n_m3u8dl_re`, `ffmpeg`, `rclone`, `gallery_dl`,
    /// `librqbit`).
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "native_http" | "native" | "nativo" => Some(EngineKind::NativeHttp),
            "librqbit" | "torrent" => Some(EngineKind::Librqbit),
            "aria2c" => Some(EngineKind::Aria2c),
            "rclone" | "cloud" => Some(EngineKind::Rclone),
            "n_m3u8dl_re" | "nm3u8dl" | "hls" => Some(EngineKind::Nm3u8dlRe),
            "ffmpeg" => Some(EngineKind::Ffmpeg),
            "yt_dlp" | "yt-dlp" => Some(EngineKind::YtDlp),
            "gallery_dl" | "gallery-dl" => Some(EngineKind::GalleryDl),
            _ => None,
        }
    }

    /// Human label shown in the visible chain (example: `Motor Nativo`).
    pub fn label(self) -> &'static str {
        match self {
            EngineKind::NativeHttp => "Motor Nativo",
            EngineKind::Librqbit => "librqbit",
            EngineKind::Aria2c => "aria2c",
            EngineKind::Rclone => "rclone",
            EngineKind::Nm3u8dlRe => "N_m3u8DL-RE",
            EngineKind::Ffmpeg => "ffmpeg",
            EngineKind::YtDlp => "yt-dlp",
            EngineKind::GalleryDl => "gallery-dl",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteKind {
    Torrent,
    CloudRemote,
    FtpMetalink,
    StreamManifest,
    WebVideo,
    Gallery,
    DirectHttp,
}

impl RouteKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RouteKind::Torrent => "torrent",
            RouteKind::CloudRemote => "cloud_remote",
            RouteKind::FtpMetalink => "ftp_metalink",
            RouteKind::StreamManifest => "stream_manifest",
            RouteKind::WebVideo => "web_video",
            RouteKind::Gallery => "gallery",
            RouteKind::DirectHttp => "direct_http",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteDecision {
    pub kind: RouteKind,
    pub engine: EngineKind,
    /// Generic runtime fallbacks in order.
    pub fallbacks: Vec<EngineKind>,
    /// Extractors tried only when a page returns HTML instead of a file.
    pub extractors: Vec<EngineKind>,
    pub reason: String,
}

impl RouteDecision {
    pub fn chain_label(&self) -> String {
        format!("Auto: {}", self.engine.label())
    }

    pub fn to_json(&self) -> Value {
        json!({
            "mode": AUTO_MODE,
            "kind": self.kind.as_str(),
            "engine": self.engine.as_str(),
            "engine_label": self.engine.label(),
            "fallbacks": self.fallbacks.iter().map(|e| e.as_str()).collect::<Vec<_>>(),
            "fallback_labels": self.fallbacks.iter().map(|e| e.label()).collect::<Vec<_>>(),
            "extractors": self.extractors.iter().map(|e| e.as_str()).collect::<Vec<_>>(),
            "reason": self.reason,
            "chain_label": self.chain_label(),
            "max_fallback_hops": MAX_FALLBACK_HOPS,
        })
    }
}

const CLOUD_REMOTES: [&str; 16] = [
    "gdrive",
    "s3",
    "mega",
    "webdav",
    "onedrive",
    "dropbox",
    "box",
    "pcloud",
    "sharepoint",
    "b2",
    "swift",
    "azureblob",
    "gcs",
    "sftp-remote",
    "smb",
    "yandex",
];

const MEDIA_HOSTS: [&str; 22] = [
    "youtube.com",
    "youtu.be",
    "vimeo.com",
    "dailymotion.com",
    "twitch.tv",
    "soundcloud.com",
    "bandcamp.com",
    "tiktok.com",
    "twitter.com",
    "x.com",
    "facebook.com",
    "fb.watch",
    "vk.com",
    "bilibili.com",
    "rumble.com",
    "odysee.com",
    "bitchute.com",
    "streamable.com",
    "mixcloud.com",
    "deezer.com",
    "spotify.com",
    "archive.org",
];

const GALLERY_HOSTS: [&str; 13] = [
    "pinterest.",
    "flickr.com",
    "deviantart.com",
    "pixiv.net",
    "artstation.com",
    "danbooru.donmai.us",
    "gelbooru.com",
    "sankakucomplex.com",
    "kemono.su",
    "kemono.party",
    "patreon.com",
    "tumblr.com",
    "imgur.com",
];

const DIRECT_MEDIA_EXTS: [&str; 17] = [
    "mp4", "mkv", "webm", "avi", "mov", "m4v", "flv", "ts", "mp3", "flac", "wav", "m4a", "ogg",
    "opus", "aac", "wma", "3gp",
];

const MANIFEST_EXTS: [&str; 2] = ["m3u8", "mpd"];
const METALINK_EXTS: [&str; 2] = ["metalink", "meta4"];

#[derive(Debug, Clone)]
pub struct SmartRouter {
    mode: String,
}

impl Default for SmartRouter {
    fn default() -> Self {
        Self::auto()
    }
}

impl SmartRouter {
    pub fn auto() -> Self {
        Self {
            mode: AUTO_MODE.to_string(),
        }
    }

    pub fn mode(&self) -> &str {
        &self.mode
    }

    /// Classifies a URL (plus optional MIME type) into an engine plan.
    pub fn classify(&self, url: &str, content_type: Option<&str>) -> RouteDecision {
        let trimmed = url.trim();
        let lower = trimmed.to_ascii_lowercase();

        // Torrents.
        if lower.starts_with("magnet:") || is_bare_info_hash(trimmed) {
            return decision(
                RouteKind::Torrent,
                EngineKind::Librqbit,
                vec![EngineKind::Aria2c],
                vec![],
                "magnet o infohash detectado",
            );
        }
        let path_lower = url_path_lower(trimmed);
        if path_lower.ends_with(".torrent") {
            return decision(
                RouteKind::Torrent,
                EngineKind::Librqbit,
                vec![EngineKind::Aria2c],
                vec![],
                "archivo .torrent detectado",
            );
        }

        // rclone:// and cloud remotes.
        if lower.starts_with("rclone://") {
            return decision(
                RouteKind::CloudRemote,
                EngineKind::Rclone,
                vec![],
                vec![],
                "esquema rclone:// detectado",
            );
        }
        if !trimmed.contains("://") {
            if let Some((prefix, _)) = trimmed.split_once(':') {
                let prefix_lower = prefix.to_ascii_lowercase();
                if !prefix_lower.is_empty()
                    && CLOUD_REMOTES.contains(&prefix_lower.as_str())
                    && !prefix_lower.contains(['/', '\\'])
                {
                    return decision(
                        RouteKind::CloudRemote,
                        EngineKind::Rclone,
                        vec![],
                        vec![],
                        "remote cloud de rclone detectado",
                    );
                }
            }
        }

        // FTP and metalink.
        if lower.starts_with("ftp://")
            || lower.starts_with("ftps://")
            || lower.starts_with("sftp://")
        {
            return decision(
                RouteKind::FtpMetalink,
                EngineKind::Aria2c,
                vec![EngineKind::Rclone],
                vec![],
                "protocolo FTP/SFTP detectado",
            );
        }
        if METALINK_EXTS
            .iter()
            .any(|ext| path_lower.ends_with(&format!(".{ext}")))
        {
            return decision(
                RouteKind::FtpMetalink,
                EngineKind::Aria2c,
                vec![EngineKind::Rclone],
                vec![],
                "archivo metalink detectado",
            );
        }

        // HLS / DASH manifests.
        let mime = content_type
            .map(|ct| {
                ct.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase()
            })
            .unwrap_or_default();
        let is_manifest_mime = matches!(
            mime.as_str(),
            "application/vnd.apple.mpegurl"
                | "application/x-mpegurl"
                | "audio/mpegurl"
                | "application/dash+xml"
        );
        if is_manifest_mime
            || MANIFEST_EXTS
                .iter()
                .any(|ext| path_lower.ends_with(&format!(".{ext}")))
        {
            return decision(
                RouteKind::StreamManifest,
                EngineKind::Nm3u8dlRe,
                vec![EngineKind::Ffmpeg, EngineKind::YtDlp],
                vec![],
                "manifiesto HLS/DASH detectado",
            );
        }

        let host = host_of(&lower);
        if let Some(host) = &host {
            if is_gallery_host(host, &path_lower) {
                return decision(
                    RouteKind::Gallery,
                    EngineKind::GalleryDl,
                    vec![EngineKind::YtDlp],
                    vec![],
                    "galería soportada por gallery-dl",
                );
            }
            if is_media_host(host) {
                return decision(
                    RouteKind::WebVideo,
                    EngineKind::YtDlp,
                    vec![EngineKind::Nm3u8dlRe, EngineKind::NativeHttp],
                    vec![],
                    "sitio de video/audio soportado por yt-dlp",
                );
            }
        }
        if matches!(mime.as_str(), "text/html" | "application/xhtml+xml") {
            return decision(
                RouteKind::DirectHttp,
                EngineKind::NativeHttp,
                vec![EngineKind::Aria2c, EngineKind::YtDlp],
                vec![EngineKind::YtDlp, EngineKind::GalleryDl],
                "página HTML: se intentará extractor si no es archivo directo",
            );
        }

        // Direct HTTP/HTTPS (including direct media files).
        let ext = extension_of(&path_lower);
        let reason = if ext
            .as_deref()
            .is_some_and(|e| DIRECT_MEDIA_EXTS.contains(&e))
        {
            "archivo multimedia directo por HTTP"
        } else {
            "HTTP/HTTPS directo"
        };
        decision(
            RouteKind::DirectHttp,
            EngineKind::NativeHttp,
            vec![EngineKind::Aria2c, EngineKind::YtDlp],
            vec![EngineKind::YtDlp, EngineKind::GalleryDl],
            reason,
        )
    }

    /// Explanation for `router.explain` and `nexusdm explain`.
    pub fn explain(&self, url: &str, content_type: Option<&str>) -> Value {
        let decision = self.classify(url, content_type);
        let mut value = decision.to_json();
        value["url"] = Value::String(crate::http_transport::redact_url(url.trim()));
        value
    }
}

fn decision(
    kind: RouteKind,
    engine: EngineKind,
    fallbacks: Vec<EngineKind>,
    extractors: Vec<EngineKind>,
    reason: &str,
) -> RouteDecision {
    RouteDecision {
        kind,
        engine,
        fallbacks,
        extractors,
        reason: reason.to_string(),
    }
}

fn is_bare_info_hash(input: &str) -> bool {
    let trimmed = input.trim();
    if trimmed.len() == 40 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return true;
    }
    if trimmed.len() == 32 {
        return trimmed
            .bytes()
            .all(|b| b.is_ascii_uppercase() || (b'2'..=b'7').contains(&b));
    }
    false
}

fn url_path_lower(url: &str) -> String {
    let without_scheme = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let without_fragment = without_scheme.split('#').next().unwrap_or(without_scheme);
    let after_host = without_fragment
        .split_once('/')
        .map(|(_, rest)| rest)
        .unwrap_or("");
    after_host
        .split('?')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn extension_of(path_lower: &str) -> Option<String> {
    let last = path_lower.rsplit('/').next().unwrap_or(path_lower);
    let (_, ext) = last.rsplit_once('.')?;
    if ext.is_empty() {
        None
    } else {
        Some(ext.to_string())
    }
}

fn host_of(lower: &str) -> Option<String> {
    let rest = lower.split_once("://").map(|(_, r)| r)?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(authority);
    let host = host.split_once(':').map(|(h, _)| h).unwrap_or(host);
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

fn is_media_host(host: &str) -> bool {
    MEDIA_HOSTS
        .iter()
        .any(|candidate| host == *candidate || host.ends_with(&format!(".{candidate}")))
}

fn is_gallery_host(host: &str, path_lower: &str) -> bool {
    GALLERY_HOSTS.iter().any(|candidate| {
        if candidate.ends_with('.') {
            host.starts_with(*candidate) || host.contains(&format!(".{candidate}"))
        } else if host == *candidate || host.ends_with(&format!(".{candidate}")) {
            if candidate.contains("imgur.com") {
                path_lower.contains("/a/") || path_lower.contains("/gallery/")
            } else {
                true
            }
        } else {
            false
        }
    })
}

/// Error categories for runtime fallback decisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchErrorKind {
    ExpiredLink,
    Drm,
    HtmlPage,
    Paused,
    Cancelled,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchError {
    pub kind: DispatchErrorKind,
    pub message: String,
}

impl DispatchError {
    pub fn new(kind: DispatchErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn expired(message: impl Into<String>) -> Self {
        Self::new(DispatchErrorKind::ExpiredLink, message)
    }

    pub fn drm(message: impl Into<String>) -> Self {
        Self::new(DispatchErrorKind::Drm, message)
    }

    pub fn html(message: impl Into<String>) -> Self {
        Self::new(DispatchErrorKind::HtmlPage, message)
    }

    pub fn other(message: impl Into<String>) -> Self {
        Self::new(DispatchErrorKind::Other, message)
    }

    /// Classifies an arbitrary error message/status into a dispatch category.
    pub fn classify(message: &str, http_status: Option<u16>) -> Self {
        if matches!(http_status, Some(401 | 403 | 410)) {
            return Self::expired(message);
        }
        let lower = message.to_ascii_lowercase();
        if [
            "drm",
            "widevine",
            "playready",
            "fairplay",
            "protected content",
        ]
        .iter()
        .any(|needle| lower.contains(needle))
        {
            return Self::drm(message);
        }
        if lower.contains("401")
            || lower.contains("403")
            || lower.contains("410")
            || lower.contains("expiró")
            || lower.contains("expired")
        {
            return Self::expired(message);
        }
        if lower.contains("página html") || lower.contains("html, no un archivo") {
            return Self::html(message);
        }
        Self::other(message)
    }

    /// True when no fallback is allowed for this error.
    pub fn paused() -> Self {
        Self::new(DispatchErrorKind::Paused, "descarga pausada")
    }

    pub fn cancelled() -> Self {
        Self::new(DispatchErrorKind::Cancelled, "descarga cancelada")
    }

    pub fn blocks_fallback(&self) -> bool {
        matches!(
            self.kind,
            DispatchErrorKind::ExpiredLink
                | DispatchErrorKind::Drm
                | DispatchErrorKind::Paused
                | DispatchErrorKind::Cancelled
        )
    }
}

impl fmt::Display for DispatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DispatchError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptLog {
    pub engine: EngineKind,
    pub ok: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FallbackOutcome {
    /// Engines actually attempted, in order.
    pub chain: Vec<EngineKind>,
    pub attempts: Vec<AttemptLog>,
    pub result: Result<(), DispatchError>,
}

impl FallbackOutcome {
    pub fn chain_label(&self) -> String {
        chain_label(&self.chain)
    }
}

pub fn chain_label(chain: &[EngineKind]) -> String {
    let labels: Vec<&str> = chain.iter().map(|engine| engine.label()).collect();
    format!("Auto: {}", labels.join(" → "))
}

/// Executes `run` for the planned engine and applies automatic runtime
/// fallback (max 2 hops). Expired links and DRM errors never fall back.
pub async fn execute_with_fallback<F, Fut>(decision: &RouteDecision, mut run: F) -> FallbackOutcome
where
    F: FnMut(EngineKind) -> Fut,
    Fut: Future<Output = Result<(), DispatchError>>,
{
    let mut chain = Vec::new();
    let mut attempts = Vec::new();
    let mut current = decision.engine;
    let mut in_extractor_phase = false;

    for hop in 0..=MAX_FALLBACK_HOPS {
        chain.push(current);
        match run(current).await {
            Ok(()) => {
                attempts.push(AttemptLog {
                    engine: current,
                    ok: true,
                    error: None,
                });
                return FallbackOutcome {
                    chain,
                    attempts,
                    result: Ok(()),
                };
            }
            Err(err) => {
                attempts.push(AttemptLog {
                    engine: current,
                    ok: false,
                    error: Some(err.message.clone()),
                });
                if err.blocks_fallback() || hop == MAX_FALLBACK_HOPS {
                    return FallbackOutcome {
                        chain,
                        attempts,
                        result: Err(err),
                    };
                }
                if err.kind == DispatchErrorKind::HtmlPage {
                    in_extractor_phase = true;
                }
                // After an HTML page error, try every applicable extractor
                // before switching to the regular fallback chain.
                let next = if in_extractor_phase {
                    decision
                        .extractors
                        .iter()
                        .copied()
                        .find(|engine| !chain.contains(engine))
                        .or_else(|| {
                            decision
                                .fallbacks
                                .iter()
                                .copied()
                                .find(|engine| !chain.contains(engine))
                        })
                } else {
                    decision
                        .fallbacks
                        .iter()
                        .copied()
                        .find(|engine| !chain.contains(engine))
                };
                match next {
                    Some(engine) => current = engine,
                    None => {
                        return FallbackOutcome {
                            chain,
                            attempts,
                            result: Err(err),
                        }
                    }
                }
            }
        }
    }
    unreachable!("loop always returns within MAX_FALLBACK_HOPS + 1 iterations")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_route(url: &str, mime: Option<&str>, kind: RouteKind, engine: EngineKind) {
        let decision = SmartRouter::auto().classify(url, mime);
        assert_eq!(
            decision.kind, kind,
            "url {url} routed to {:?}: {}",
            decision.kind, decision.reason
        );
        assert_eq!(decision.engine, engine, "url {url}");
        assert_eq!(decision.chain_label(), format!("Auto: {}", engine.label()));
    }

    #[test]
    fn routes_every_source_kind_in_auto_mode() {
        let router = SmartRouter::auto();
        assert_eq!(router.mode(), "auto");

        assert_route(
            "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567",
            None,
            RouteKind::Torrent,
            EngineKind::Librqbit,
        );
        assert_route(
            "https://example.com/file.torrent?x=1",
            None,
            RouteKind::Torrent,
            EngineKind::Librqbit,
        );
        assert_route(
            "0123456789abcdef0123456789abcdef01234567",
            None,
            RouteKind::Torrent,
            EngineKind::Librqbit,
        );
        let torrent = router.classify("magnet:?xt=urn:btih:abc", None);
        assert_eq!(torrent.fallbacks, vec![EngineKind::Aria2c]);

        assert_route(
            "rclone://gdrive/backup/file.zip",
            None,
            RouteKind::CloudRemote,
            EngineKind::Rclone,
        );
        for spec in [
            "gdrive:folder/file.zip",
            "s3:bucket/key.bin",
            "mega:file.iso",
            "webdav:dir/a.zip",
            "onedrive:doc.pdf",
        ] {
            assert_route(spec, None, RouteKind::CloudRemote, EngineKind::Rclone);
        }

        for url in [
            "ftp://example.com/file.zip",
            "sftp://example.com/file.zip",
            "ftps://example.com/file.zip",
            "https://example.com/mirror.metalink",
            "https://example.com/mirror.meta4",
        ] {
            assert_route(url, None, RouteKind::FtpMetalink, EngineKind::Aria2c);
            assert_eq!(
                router.classify(url, None).fallbacks,
                vec![EngineKind::Rclone]
            );
        }

        for (url, mime) in [
            ("https://cdn.example.com/master.m3u8?token=1", None),
            ("https://cdn.example.com/manifest.mpd", None),
            (
                "https://cdn.example.com/stream",
                Some("application/vnd.apple.mpegurl"),
            ),
            (
                "https://cdn.example.com/stream",
                Some("application/dash+xml"),
            ),
        ] {
            assert_route(url, mime, RouteKind::StreamManifest, EngineKind::Nm3u8dlRe);
            assert_eq!(
                router.classify(url, mime).fallbacks,
                vec![EngineKind::Ffmpeg, EngineKind::YtDlp]
            );
        }

        assert_route(
            "https://www.youtube.com/watch?v=abc",
            None,
            RouteKind::WebVideo,
            EngineKind::YtDlp,
        );
        assert_route(
            "https://vimeo.com/123456",
            None,
            RouteKind::WebVideo,
            EngineKind::YtDlp,
        );
        assert_route(
            "https://www.pinterest.com/user/board/",
            None,
            RouteKind::Gallery,
            EngineKind::GalleryDl,
        );
        assert_route(
            "https://www.deviantart.com/user/art",
            None,
            RouteKind::Gallery,
            EngineKind::GalleryDl,
        );

        assert_route(
            "https://example.com/files/archive.zip?token=abc",
            None,
            RouteKind::DirectHttp,
            EngineKind::NativeHttp,
        );
        assert_route(
            "https://example.com/video.mp4",
            Some("video/mp4"),
            RouteKind::DirectHttp,
            EngineKind::NativeHttp,
        );
        let html = router.classify("https://example.com/page", Some("text/html; charset=utf-8"));
        assert_eq!(html.engine, EngineKind::NativeHttp);
        assert_eq!(
            html.extractors,
            vec![EngineKind::YtDlp, EngineKind::GalleryDl]
        );
        assert_eq!(html.fallbacks, vec![EngineKind::Aria2c, EngineKind::YtDlp]);
    }

    #[tokio::test]
    async fn html_page_falls_back_to_extractors_with_visible_chain() {
        let decision = SmartRouter::auto().classify("https://example.com/page", Some("text/html"));
        let outcome = execute_with_fallback(&decision, |engine| async move {
            match engine {
                EngineKind::NativeHttp => {
                    Err(DispatchError::html("la URL devuelve una página HTML"))
                }
                EngineKind::YtDlp => Err(DispatchError::other("yt-dlp: unsupported url")),
                EngineKind::GalleryDl => Ok(()),
                other => panic!("unexpected engine {other:?}"),
            }
        })
        .await;
        assert!(outcome.result.is_ok());
        assert_eq!(
            outcome.chain,
            vec![
                EngineKind::NativeHttp,
                EngineKind::YtDlp,
                EngineKind::GalleryDl
            ]
        );
        assert_eq!(
            outcome.chain_label(),
            "Auto: Motor Nativo → yt-dlp → gallery-dl"
        );
        assert_eq!(outcome.attempts.len(), 3);
        assert!(!outcome.attempts[0].ok);
        assert!(outcome.attempts[2].ok);
    }

    #[tokio::test]
    async fn generic_http_failure_falls_back_to_aria2c() {
        let decision = SmartRouter::auto().classify("https://example.com/file.zip", None);
        let outcome = execute_with_fallback(&decision, |engine| async move {
            match engine {
                EngineKind::NativeHttp => Err(DispatchError::other("connection reset")),
                EngineKind::Aria2c => Ok(()),
                other => panic!("unexpected engine {other:?}"),
            }
        })
        .await;
        assert!(outcome.result.is_ok());
        assert_eq!(outcome.chain_label(), "Auto: Motor Nativo → aria2c");
    }

    #[tokio::test]
    async fn expired_link_and_drm_never_fall_back() {
        let decision = SmartRouter::auto().classify("https://example.com/file.zip", None);
        let expired = execute_with_fallback(&decision, |engine| async move {
            assert_eq!(engine, EngineKind::NativeHttp);
            Err(DispatchError::classify("HTTP 403 Forbidden", Some(403)))
        })
        .await;
        assert_eq!(expired.chain, vec![EngineKind::NativeHttp]);
        assert_eq!(
            expired.result.unwrap_err().kind,
            DispatchErrorKind::ExpiredLink
        );

        let video = SmartRouter::auto().classify("https://youtube.com/watch?v=1", None);
        let drm = execute_with_fallback(&video, |engine| async move {
            assert_eq!(engine, EngineKind::YtDlp);
            Err(DispatchError::classify(
                "ERROR: DRM protected content (Widevine)",
                None,
            ))
        })
        .await;
        assert_eq!(drm.chain, vec![EngineKind::YtDlp]);
        assert_eq!(drm.result.unwrap_err().kind, DispatchErrorKind::Drm);
    }

    #[tokio::test]
    async fn fallback_is_capped_at_two_hops_and_never_loops() {
        let decision = SmartRouter::auto().classify("https://example.com/file.zip", None);
        let outcome = execute_with_fallback(&decision, |_engine| async {
            Err::<(), _>(DispatchError::other("always fails"))
        })
        .await;
        // primary + 2 hops = 3 engines, even though 3 fallbacks are listed.
        assert_eq!(outcome.chain.len(), MAX_FALLBACK_HOPS + 1);
        assert_eq!(
            outcome.chain_label(),
            "Auto: Motor Nativo → aria2c → yt-dlp"
        );
        assert!(outcome.result.is_err());
    }

    #[test]
    fn explain_exposes_chain_and_redacts_tokens() {
        let router = SmartRouter::auto();
        let value = router.explain("https://example.com/a.zip?token=secret123", None);
        assert_eq!(value["mode"], "auto");
        assert_eq!(value["engine"], "native_http");
        assert_eq!(value["engine_label"], "Motor Nativo");
        assert_eq!(value["chain_label"], "Auto: Motor Nativo");
        let url = value["url"].as_str().unwrap();
        assert!(!url.contains("secret123"));
        assert!(url.contains("token=***"));
    }
}
