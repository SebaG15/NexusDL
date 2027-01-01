//! Secure and portable HTTP transport: tokio + reqwest with rustls (no OpenSSL).
//!
//! - TLS uses rustls with the `ring` provider installed by this module.
//! - HTTP/2 is supported. Range requests always send
//!   `Accept-Encoding: identity` so servers never compress a byte range and
//!   break offsets.
//! - Redirects (`301/302/303/307/308`) are followed manually with a hop limit.
//!   `Authorization` and `Cookie` are never forwarded to a different origin
//!   (e.g. GitHub Releases redirecting to `release-assets.githubusercontent.com`).
//! - `probe()` uses `HEAD` with a `GET Range: bytes=0-0` fallback, rejects
//!   weak ETags and detects HTML landing pages (`HtmlPageNotDirectFile`).
//! - URLs, credentials and tokens are redacted in `Debug` and error messages.

use crate::sanitize::{self, FALLBACK_FILENAME};
use reqwest::header::{
    HeaderMap, HeaderName, HeaderValue, ACCEPT_ENCODING, ACCEPT_RANGES, AUTHORIZATION,
    CONTENT_DISPOSITION, CONTENT_RANGE, CONTENT_TYPE, COOKIE, ETAG, IF_RANGE, LAST_MODIFIED,
    LOCATION, RANGE, RETRY_AFTER,
};
use reqwest::{Client, Method, Response, StatusCode, Url};
use std::fmt;
use std::sync::OnceLock;
use std::time::Duration;

pub const MAX_REDIRECTS: usize = 10;
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// One HTTP(S) source. Credentials live outside the URL and are redacted in
/// `Debug` output.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Source {
    pub url: String,
    pub authorization: Option<String>,
    pub cookie: Option<String>,
}

impl Source {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            authorization: None,
            cookie: None,
        }
    }

    pub fn with_authorization(mut self, value: impl Into<String>) -> Self {
        self.authorization = Some(value.into());
        self
    }

    pub fn with_cookie(mut self, value: impl Into<String>) -> Self {
        self.cookie = Some(value.into());
        self
    }

    /// URL with userinfo, query values and fragment masked.
    pub fn redacted_url(&self) -> String {
        redact_url(&self.url)
    }
}

impl fmt::Debug for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Source")
            .field("url", &redact_url(&self.url))
            .field(
                "authorization",
                &self.authorization.as_ref().map(|_| "<redacted>"),
            )
            .field("cookie", &self.cookie.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// Redacts credentials, query values and fragments from a URL so it can be
/// printed in logs or errors safely.
pub fn redact_url(input: &str) -> String {
    match Url::parse(input) {
        Ok(mut url) => {
            if !url.username().is_empty() {
                let _ = url.set_username("***");
            }
            if url.password().is_some() {
                let _ = url.set_password(Some("***"));
            }
            if url.query().is_some() {
                let masked: Vec<String> = url
                    .query_pairs()
                    .map(|(key, _)| format!("{key}=***"))
                    .collect();
                url.set_query(Some(&masked.join("&")));
            }
            if url.fragment().is_some() {
                url.set_fragment(Some("***"));
            }
            url.to_string()
        }
        Err(_) => input.split(['?', '#']).next().unwrap_or("").to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    InvalidUrl {
        url: String,
    },
    RedirectLimit {
        url: String,
    },
    InsecureRedirect {
        url: String,
    },
    HtmlPageNotDirectFile {
        final_url: String,
    },
    Http {
        status: u16,
        url: String,
        retry_after_ms: Option<u64>,
    },
    Request {
        url: String,
        message: String,
    },
}

impl TransportError {
    pub fn status(&self) -> Option<u16> {
        match self {
            TransportError::Http { status, .. } => Some(*status),
            _ => None,
        }
    }

    /// `401`, `403` or `410`: the link expired or needs a fresh source.
    pub fn is_expired_link(&self) -> bool {
        matches!(self.status(), Some(401 | 403 | 410))
    }

    /// `429` or `503`: throttled or temporarily unavailable.
    pub fn is_throttled(&self) -> bool {
        matches!(self.status(), Some(429 | 503))
    }

    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            TransportError::Http {
                retry_after_ms: Some(ms),
                ..
            } => Some(Duration::from_millis(*ms)),
            _ => None,
        }
    }

    pub fn html_final_url(&self) -> Option<&str> {
        match self {
            TransportError::HtmlPageNotDirectFile { final_url } => Some(final_url),
            _ => None,
        }
    }
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TransportError::InvalidUrl { url } => write!(f, "URL inválida: {url}"),
            TransportError::RedirectLimit { url } => {
                write!(f, "demasiadas redirecciones para {url}")
            }
            TransportError::InsecureRedirect { url } => {
                write!(f, "redirección a un esquema no permitido: {url}")
            }
            TransportError::HtmlPageNotDirectFile { final_url } => write!(
                f,
                "la URL devuelve una página HTML, no un archivo directo: {final_url}"
            ),
            TransportError::Http {
                status,
                url,
                retry_after_ms,
            } => {
                write!(f, "HTTP {status} al solicitar {url}")?;
                if let Some(ms) = retry_after_ms {
                    write!(f, " (reintentar en {ms} ms)")?;
                }
                Ok(())
            }
            TransportError::Request { url, message } => {
                write!(f, "error de red al solicitar {url}: {message}")
            }
        }
    }
}

impl std::error::Error for TransportError {}

/// Installs the rustls `ring` crypto provider exactly once per process.
pub fn ensure_crypto_provider() {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        // Ignore the error: another component may have installed a provider.
        // `ring` is deprecated upstream only for lacking post-quantum support;
        // it is portable (no cmake/NASM) and deterministic on every OS.
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let _ = provider.install_default();
    });
}

/// Builds the shared HTTP client: rustls TLS, HTTP/2, manual redirects and a
/// connection pool big enough for segmented downloads.
pub fn build_client(user_agent: &str) -> Result<Client, TransportError> {
    ensure_crypto_provider();
    let builder = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(DEFAULT_CONNECT_TIMEOUT)
        .pool_max_idle_per_host(32)
        .http2_adaptive_window(true)
        .user_agent(user_agent.to_string());
    crate::proxy::apply_to_builder(builder)
        .build()
        .map_err(|err| TransportError::Request {
            url: "<client>".to_string(),
            message: err.without_url().to_string(),
        })
}

/// Response together with the URL that produced it after redirects.
#[derive(Debug)]
pub struct HttpOutcome {
    pub response: Response,
    pub final_url: Url,
}

fn is_redirect_status(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::MOVED_PERMANENTLY
            | StatusCode::FOUND
            | StatusCode::SEE_OTHER
            | StatusCode::TEMPORARY_REDIRECT
            | StatusCode::PERMANENT_REDIRECT
    )
}

fn map_request_error(err: reqwest::Error, url: &Url) -> TransportError {
    let clean = err.without_url().to_string();
    TransportError::Request {
        url: redact_url(url.as_str()),
        message: redact_free_text(&clean),
    }
}

/// Redacts anything that looks like a query token from free-form error text.
fn redact_free_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (idx, token) in text.split(' ').enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        if token.contains("://") {
            out.push_str(&redact_url(token));
        } else if token.contains('?') {
            out.push_str(token.split('?').next().unwrap_or(""));
        } else if ["token=", "sig=", "key=", "auth=", "password="]
            .iter()
            .any(|needle| token.to_ascii_lowercase().contains(needle))
        {
            out.push_str("<redacted>");
        } else {
            out.push_str(token);
        }
    }
    out
}

fn parse_url(raw: &str) -> Result<Url, TransportError> {
    let url = Url::parse(raw).map_err(|_| TransportError::InvalidUrl {
        url: redact_url(raw),
    })?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(TransportError::InvalidUrl {
            url: redact_url(url.as_str()),
        });
    }
    Ok(url)
}

/// Sends a request and follows redirects with a hop limit. `Authorization` and
/// `Cookie` from `source` are sent only to the original origin and are dropped
/// on any cross-origin redirect.
pub async fn send(
    client: &Client,
    mut method: Method,
    source: &Source,
    headers: &HeaderMap,
) -> Result<HttpOutcome, TransportError> {
    let initial = parse_url(&source.url)?;
    let mut current = initial.clone();
    let mut credentials_allowed = true;

    for hop in 0..=MAX_REDIRECTS {
        let mut request = client.request(method.clone(), current.clone());
        if !headers.is_empty() {
            let mut hop_headers = headers.clone();
            if !credentials_allowed {
                // Never forward credentials on cross-origin redirects.
                hop_headers.remove(AUTHORIZATION);
                hop_headers.remove(COOKIE);
            }
            if !hop_headers.is_empty() {
                request = request.headers(hop_headers);
            }
        }
        if credentials_allowed {
            if let Some(auth) = &source.authorization {
                request = request.header(AUTHORIZATION, auth.as_str());
            }
            if let Some(cookie) = &source.cookie {
                request = request.header(COOKIE, cookie.as_str());
            }
        }
        let response = request
            .send()
            .await
            .map_err(|err| map_request_error(err, &current))?;
        let status = response.status();

        if is_redirect_status(status) {
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .map(|value| value.trim().to_string());
            let Some(location) = location else {
                return Ok(HttpOutcome {
                    response,
                    final_url: current,
                });
            };
            if hop == MAX_REDIRECTS {
                return Err(TransportError::RedirectLimit {
                    url: redact_url(current.as_str()),
                });
            }
            let next = current
                .join(&location)
                .map_err(|_| TransportError::InsecureRedirect {
                    url: redact_url(&location),
                })?;
            if !matches!(next.scheme(), "http" | "https") {
                return Err(TransportError::InsecureRedirect {
                    url: redact_url(next.as_str()),
                });
            }
            if next.origin() != initial.origin() {
                credentials_allowed = false;
            }
            if status == StatusCode::SEE_OTHER && method != Method::HEAD {
                method = Method::GET;
            }
            current = next;
            // `response` is dropped here; its body is discarded.
            continue;
        }

        return Ok(HttpOutcome {
            response,
            final_url: current,
        });
    }

    Err(TransportError::RedirectLimit {
        url: redact_url(current.as_str()),
    })
}

fn header_str(response: &Response, name: HeaderName) -> Option<&str> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
}

fn status_error(response: &Response, final_url: &Url) -> TransportError {
    let retry_after_ms = header_str(response, RETRY_AFTER)
        .and_then(parse_retry_after)
        .map(|d| d.as_millis().min(u64::MAX as u128) as u64);
    TransportError::Http {
        status: response.status().as_u16(),
        url: redact_url(final_url.as_str()),
        retry_after_ms,
    }
}

/// Returns true for HTML documents (`text/html`, `application/xhtml+xml`).
pub fn is_html_content_type(content_type: &str) -> bool {
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    mime == "text/html" || mime == "application/xhtml+xml"
}

fn is_html_response(response: &Response) -> bool {
    header_str(response, CONTENT_TYPE).is_some_and(is_html_content_type)
}

/// Parses an ETag header according to RFC 9110. Weak validators (`W/"..."`)
/// are rejected because they cannot be used in `If-Range`.
pub fn strong_etag(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() < 2 {
        return None;
    }
    if trimmed.starts_with("W/") || trimmed.starts_with("w/") {
        return None;
    }
    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        Some(trimmed.to_string())
    } else {
        None
    }
}

/// A parsed `Content-Range` header (`bytes start-end/total`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentRange {
    pub start: u64,
    /// Inclusive end, as sent by the server (`end` in half-open form is +1).
    pub end_inclusive: u64,
    pub total: Option<u64>,
}

/// Parses `Content-Range: bytes <start>-<end>/<total|*>`.
pub fn parse_content_range(raw: &str) -> Option<ContentRange> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("bytes ")
        .or_else(|| trimmed.strip_prefix("BYTES "))
        .or_else(|| trimmed.strip_prefix("Bytes "))?
        .trim();
    let (range_part, total_part) = rest.split_once('/')?;
    if range_part.trim() == "*" {
        return None;
    }
    let (start_part, end_part) = range_part.trim().split_once('-')?;
    let start: u64 = start_part.trim().parse().ok()?;
    let end_inclusive: u64 = end_part.trim().parse().ok()?;
    if end_inclusive < start {
        return None;
    }
    let total = match total_part.trim() {
        "*" => None,
        value => Some(value.parse().ok()?),
    };
    Some(ContentRange {
        start,
        end_inclusive,
        total,
    })
}

/// Parses `Content-Range: bytes */<total>` (used by `416` responses).
pub fn parse_unsatisfied_total(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("bytes ")
        .or_else(|| trimmed.strip_prefix("BYTES "))
        .or_else(|| trimmed.strip_prefix("Bytes "))?
        .trim();
    let (range_part, total_part) = rest.split_once('/')?;
    if range_part.trim() != "*" {
        return None;
    }
    total_part.trim().parse().ok()
}

/// Parses `Retry-After` as delay-seconds. HTTP-dates are ignored (the caller
/// falls back to exponential backoff).
pub fn parse_retry_after(raw: &str) -> Option<Duration> {
    raw.trim().parse::<u64>().ok().map(Duration::from_secs)
}

/// Result of probing a source: capability and metadata discovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeInfo {
    pub final_url: String,
    /// Sanitized real filename (Content-Disposition, then URL path).
    pub filename: String,
    pub total_size: Option<u64>,
    pub accept_ranges: bool,
    /// Strong ETag only; weak ETags are discarded.
    pub strong_etag: Option<String>,
    pub last_modified: Option<String>,
    pub content_type: Option<String>,
    pub content_disposition: Option<String>,
}

impl ProbeInfo {
    /// Validator usable for `If-Range`: strong ETag first, then Last-Modified.
    pub fn if_range_validator(&self) -> Option<String> {
        self.strong_etag
            .clone()
            .or_else(|| self.last_modified.clone())
    }
}

fn extract_probe(response: &Response, final_url: &Url, source: &Source) -> ProbeInfo {
    let content_type = header_str(response, CONTENT_TYPE).map(|v| v.to_string());
    let content_disposition = header_str(response, CONTENT_DISPOSITION).map(|v| v.to_string());
    let strong_etag = header_str(response, ETAG).and_then(strong_etag);
    let last_modified = header_str(response, LAST_MODIFIED).map(|v| v.to_string());
    let accept_ranges = header_str(response, ACCEPT_RANGES)
        .map(|value| value.to_ascii_lowercase().contains("bytes"))
        .unwrap_or(false);
    // Read Content-Length from the header: reqwest reports 0 for HEAD bodies.
    let total_size = header_str(response, reqwest::header::CONTENT_LENGTH)
        .and_then(|value| value.trim().parse::<u64>().ok())
        .or_else(|| response.content_length());

    let filename = content_disposition
        .as_deref()
        .and_then(sanitize::filename_from_content_disposition)
        .or_else(|| sanitize::filename_from_url(final_url.as_str()))
        .or_else(|| sanitize::filename_from_url(&source.url))
        .unwrap_or_else(|| FALLBACK_FILENAME.to_string());

    ProbeInfo {
        final_url: final_url.to_string(),
        filename,
        total_size,
        accept_ranges,
        strong_etag,
        last_modified,
        content_type,
        content_disposition,
    }
}

fn identity_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    headers
}

fn range_headers(range: &str) -> HeaderMap {
    let mut headers = identity_headers();
    if let Ok(value) = HeaderValue::from_str(range) {
        headers.insert(RANGE, value);
    }
    headers
}

/// Builds range headers with `Accept-Encoding: identity` and an optional
/// `If-Range` validator.
pub fn range_request_headers(range: &str, if_range: Option<&str>) -> HeaderMap {
    let mut headers = range_headers(range);
    if let Some(validator) = if_range {
        if let Ok(value) = HeaderValue::from_str(validator) {
            headers.insert(IF_RANGE, value);
        }
    }
    headers
}

/// Standard request headers for a non-range request (single-stream fallback).
pub fn plain_request_headers() -> HeaderMap {
    identity_headers()
}

/// Parses optional `cookies` and `headers` (one or more `Nombre: Valor`
/// entries separated by `;` or newlines) into validated header pairs.
/// Invalid names or values are ignored instead of failing the download.
pub fn extra_header_pairs(cookies: Option<&str>, headers: Option<&str>) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    if let Some(cookie) = cookies.map(str::trim).filter(|value| !value.is_empty()) {
        if HeaderValue::from_str(cookie).is_ok() {
            pairs.push(("cookie".to_string(), cookie.to_string()));
        }
    }
    if let Some(raw) = headers {
        for part in raw.split(['\n', ';']) {
            let Some((name, value)) = part.split_once(':') else {
                continue;
            };
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim();
            if name.is_empty() || value.is_empty() {
                continue;
            }
            if HeaderName::from_bytes(name.as_bytes()).is_ok()
                && HeaderValue::from_str(value).is_ok()
            {
                pairs.push((name, value.to_string()));
            }
        }
    }
    pairs
}

/// Converts validated header pairs to a `HeaderMap`, skipping invalid entries.
pub fn headers_from_pairs(pairs: &[(String, String)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in pairs {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            map.insert(name, value);
        }
    }
    map
}

fn merge_headers(base: &mut HeaderMap, extra: &HeaderMap) {
    for (name, value) in extra.iter() {
        base.insert(name.clone(), value.clone());
    }
}

/// Probes a source: `HEAD` first, then `GET Range: bytes=0-0` when HEAD does
/// not confirm byte-range support. Returns `HtmlPageNotDirectFile` when the
/// server answers with an HTML page instead of a file.
pub async fn probe(client: &Client, source: &Source) -> Result<ProbeInfo, TransportError> {
    probe_with_headers(client, source, &HeaderMap::new()).await
}

/// Same as [`probe`], sending extra request headers (cookies, referer, ...).
pub async fn probe_with_headers(
    client: &Client,
    source: &Source,
    extra: &HeaderMap,
) -> Result<ProbeInfo, TransportError> {
    let mut head_headers = identity_headers();
    merge_headers(&mut head_headers, extra);
    let mut head_info: Option<ProbeInfo> = None;
    let mut head_error: Option<TransportError> = None;

    match send(client, Method::HEAD, source, &head_headers).await {
        Ok(outcome) => {
            let final_url = redact_url(outcome.final_url.as_str());
            if outcome.response.status().is_success() && is_html_response(&outcome.response) {
                return Err(TransportError::HtmlPageNotDirectFile { final_url });
            }
            if outcome.response.status().is_success() {
                let info = extract_probe(&outcome.response, &outcome.final_url, source);
                if info.accept_ranges && info.total_size.is_some_and(|total| total > 0) {
                    return Ok(info);
                }
                head_info = Some(info);
            } else {
                head_error = Some(status_error(&outcome.response, &outcome.final_url));
            }
        }
        Err(err) => head_error = Some(err),
    }

    let mut probe_range = range_headers("bytes=0-0");
    merge_headers(&mut probe_range, extra);
    match send(client, Method::GET, source, &probe_range).await {
        Ok(outcome) => {
            let response = &outcome.response;
            let status = response.status();
            let final_url = redact_url(outcome.final_url.as_str());
            if status.is_success() && is_html_response(response) {
                return Err(TransportError::HtmlPageNotDirectFile { final_url });
            }
            if status == StatusCode::PARTIAL_CONTENT {
                let mut info = extract_probe(response, &outcome.final_url, source);
                info.accept_ranges = true;
                if let Some(range) =
                    header_str(response, CONTENT_RANGE).and_then(parse_content_range)
                {
                    // For 206 the Content-Length is just the 1-byte range.
                    info.total_size = range.total;
                } else if info.total_size == Some(1) {
                    // No Content-Range means we cannot know the real total.
                    info.total_size = None;
                }
                if info.total_size.is_none() {
                    if let Some(head) = head_info.as_ref() {
                        info.total_size = head.total_size;
                    }
                }
                return Ok(info);
            }
            if status == StatusCode::RANGE_NOT_SATISFIABLE {
                if let Some(total) =
                    header_str(response, CONTENT_RANGE).and_then(parse_unsatisfied_total)
                {
                    let mut info = extract_probe(response, &outcome.final_url, source);
                    info.total_size = Some(total);
                    info.accept_ranges = true;
                    return Ok(info);
                }
            }
            if status.is_success() {
                // Server ignored the Range header: no byte-range support.
                let mut info = extract_probe(response, &outcome.final_url, source);
                info.accept_ranges = false;
                return Ok(info);
            }
            Err(status_error(response, &outcome.final_url))
        }
        Err(range_error) => {
            if let Some(info) = head_info {
                return Ok(info);
            }
            Err(head_error.unwrap_or(range_error))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_credentials_and_query_tokens() {
        let url = redact_url("https://user:secret@example.com/file.zip?token=abc&sig=xyz#frag");
        assert!(!url.contains("secret"));
        assert!(!url.contains("abc"));
        assert!(!url.contains("xyz"));
        assert!(url.contains("token=***"));
        assert!(url.contains("example.com/file.zip"));

        let source = Source::new("https://example.com/a?token=abc")
            .with_authorization("Bearer supersecret")
            .with_cookie("sid=secretcookie");
        let debug = format!("{source:?}");
        assert!(!debug.contains("supersecret"));
        assert!(!debug.contains("secretcookie"));
        assert!(!debug.contains("abc"));
        assert!(debug.contains("<redacted>"));
    }

    #[test]
    fn strong_etag_rejects_weak_and_unquoted_values() {
        assert_eq!(strong_etag("\"abc123\""), Some("\"abc123\"".to_string()));
        assert_eq!(strong_etag("W/\"abc123\""), None);
        assert_eq!(strong_etag("w/\"abc\""), None);
        assert_eq!(strong_etag("abc123"), None);
        assert_eq!(strong_etag(""), None);
    }

    #[test]
    fn parses_content_range_and_retry_after() {
        let range = parse_content_range("bytes 0-0/12345").unwrap();
        assert_eq!(
            range,
            ContentRange {
                start: 0,
                end_inclusive: 0,
                total: Some(12345)
            }
        );
        let open = parse_content_range("bytes 100-199/*").unwrap();
        assert_eq!(open.total, None);
        assert!(parse_content_range("bytes */100").is_none());
        assert_eq!(parse_unsatisfied_total("bytes */0"), Some(0));
        assert_eq!(parse_retry_after("2"), Some(Duration::from_secs(2)));
        assert_eq!(parse_retry_after("Wed, 21 Oct 2015 07:28:00 GMT"), None);
    }

    #[test]
    fn detects_html_content_types() {
        assert!(is_html_content_type("text/html; charset=utf-8"));
        assert!(is_html_content_type("TEXT/HTML"));
        assert!(is_html_content_type("application/xhtml+xml"));
        assert!(!is_html_content_type("application/octet-stream"));
        assert!(!is_html_content_type("text/plain"));
    }

    #[test]
    fn transport_error_helpers_classify_statuses() {
        let expired = TransportError::Http {
            status: 403,
            url: "https://example.com/file".to_string(),
            retry_after_ms: None,
        };
        assert!(expired.is_expired_link());
        assert!(!expired.is_throttled());
        let throttled = TransportError::Http {
            status: 429,
            url: "https://example.com/file".to_string(),
            retry_after_ms: Some(500),
        };
        assert!(throttled.is_throttled());
        assert_eq!(throttled.retry_after(), Some(Duration::from_millis(500)));
        assert!(TransportError::HtmlPageNotDirectFile {
            final_url: "https://example.com/page".to_string()
        }
        .html_final_url()
        .is_some());
    }
}
