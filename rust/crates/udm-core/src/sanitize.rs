//! Filename sanitization.
//!
//! Every filename coming from the browser extension, HTTP headers or URLs is
//! reduced to a safe basename. Directories are always handled separately
//! (`dest_dir`), so a filename can never escape the destination folder.

use std::path::PathBuf;

pub const FALLBACK_FILENAME: &str = "download";
const MAX_FILENAME_BYTES: usize = 200;
const MAX_EXTENSION_BYTES: usize = 24;

/// Windows reserved device names (case-insensitive, also with an extension).
const RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Returns a safe basename (never a path) derived from `input`.
pub fn sanitize_filename(input: &str) -> String {
    // Treat both separators as path separators on every OS.
    let base = input.rsplit(['/', '\\']).next().unwrap_or("");
    let mut cleaned: String = base
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '/' | '\\') {
                '_'
            } else {
                c
            }
        })
        .collect();

    cleaned = cleaned
        .trim()
        .trim_end_matches(['.', ' '])
        .trim()
        .to_string();
    if cleaned.is_empty() || cleaned.chars().all(|c| c == '.') {
        return FALLBACK_FILENAME.to_string();
    }

    let stem_upper = cleaned
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    if RESERVED_NAMES.contains(&stem_upper.as_str()) {
        cleaned = format!("_{cleaned}");
    }

    truncate_preserving_extension(&cleaned, MAX_FILENAME_BYTES)
}

fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(idx) if idx > 0 && idx + 1 < name.len() => (&name[..idx], &name[idx..]),
        _ => (name, ""),
    }
}

fn truncate_preserving_extension(name: &str, max_bytes: usize) -> String {
    if name.len() <= max_bytes {
        return name.to_string();
    }
    let (stem, ext) = split_extension(name);
    let ext = if ext.len() <= MAX_EXTENSION_BYTES {
        ext
    } else {
        ""
    };
    let budget = max_bytes.saturating_sub(ext.len());
    let mut kept = String::new();
    for ch in stem.chars() {
        if kept.len() + ch.len_utf8() > budget {
            break;
        }
        kept.push(ch);
    }
    let kept = kept.trim_end_matches(['.', ' ']).trim();
    if kept.is_empty() {
        if ext.is_empty() {
            FALLBACK_FILENAME.to_string()
        } else {
            format!("{FALLBACK_FILENAME}{ext}")
        }
    } else {
        format!("{kept}{ext}")
    }
}

/// Real user download folder (delegates to `paths::download_dir`).
pub fn download_dir() -> PathBuf {
    crate::paths::download_dir()
}

/// Decodes RFC 3986 percent-escapes into raw bytes. Invalid escapes are kept
/// literally.
pub(crate) fn percent_decode(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn semicolon_parts(value: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    for ch in value.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_quotes => escaped = true,
            '"' => {
                in_quotes = !in_quotes;
                current.push(ch);
            }
            ';' if !in_quotes => parts.push(std::mem::take(&mut current)),
            _ => current.push(ch),
        }
    }
    parts.push(current);
    parts
}

fn unquote(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        trimmed.to_string()
    }
}

fn decode_ext_value(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"');
    let mut pieces = trimmed.splitn(3, '\'');
    let charset = pieces.next()?.trim().to_ascii_lowercase();
    let _language = pieces.next()?;
    let encoded = pieces.next()?;
    let bytes = percent_decode(encoded);
    let decoded = match charset.as_str() {
        "" | "utf-8" | "utf8" => String::from_utf8(bytes).ok()?,
        "iso-8859-1" | "latin1" => bytes.iter().map(|b| *b as char).collect(),
        _ => String::from_utf8(bytes).ok()?,
    };
    Some(decoded)
}

/// Extracts and sanitizes a filename from a `Content-Disposition` header
/// (RFC 6266 `filename`/`filename*` and RFC 5987 extended values).
pub fn filename_from_content_disposition(value: &str) -> Option<String> {
    let mut plain: Option<String> = None;
    let mut extended: Option<String> = None;

    for part in semicolon_parts(value).into_iter().skip(1) {
        let Some((key, raw)) = part.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        match key.as_str() {
            "filename*" => {
                if let Some(decoded) = decode_ext_value(raw) {
                    extended = Some(decoded);
                }
            }
            "filename" => {
                plain = Some(unquote(raw));
            }
            _ => {}
        }
    }

    let candidate = extended.or(plain)?;
    if candidate.trim().is_empty() {
        return None;
    }
    Some(sanitize_filename(&candidate))
}

/// Extracts a safe basename from the last path segment of a URL.
pub fn filename_from_url(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url).ok()?;
    let segment = parsed
        .path_segments()?
        .rev()
        .find(|part| !part.is_empty() && *part != "." && *part != "..")?;
    let decoded = String::from_utf8_lossy(&percent_decode(segment)).to_string();
    if decoded.trim().is_empty() {
        return None;
    }
    Some(sanitize_filename(&decoded))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_unix_and_windows_path_traversal() {
        assert_eq!(sanitize_filename("../../evil.txt"), "evil.txt");
        assert_eq!(sanitize_filename("..\\..\\evil.txt"), "evil.txt");
        assert_eq!(sanitize_filename("a/b/c.txt"), "c.txt");
        assert_eq!(sanitize_filename("C:\\Users\\Seba\\file.zip"), "file.zip");
        assert!(!sanitize_filename("../../etc/passwd").contains('/'));
    }

    #[test]
    fn replaces_forbidden_characters_and_control_chars() {
        assert_eq!(sanitize_filename("a:b?.txt"), "a_b_.txt");
        assert_eq!(sanitize_filename("re<port>|1.bin"), "re_port__1.bin");
        assert_eq!(sanitize_filename("bad\u{0007}name\n.txt"), "badname.txt");
    }

    #[test]
    fn never_returns_empty_or_dot_names() {
        assert_eq!(sanitize_filename(""), FALLBACK_FILENAME);
        assert_eq!(sanitize_filename("..."), FALLBACK_FILENAME);
        assert_eq!(sanitize_filename("/"), FALLBACK_FILENAME);
        assert_eq!(sanitize_filename("name...   "), "name");
    }

    #[test]
    fn prefixes_windows_reserved_device_names() {
        assert_eq!(sanitize_filename("CON"), "_CON");
        assert_eq!(sanitize_filename("nul.txt"), "_nul.txt");
        assert_eq!(sanitize_filename("COM1.log"), "_COM1.log");
        assert_eq!(sanitize_filename("LPT9"), "_LPT9");
        assert_eq!(sanitize_filename("console.txt"), "console.txt");
    }

    #[test]
    fn parses_rfc5987_and_plain_content_disposition() {
        assert_eq!(
            filename_from_content_disposition(
                "attachment; filename=\"fallback.bin\"; filename*=UTF-8''informe%20final%20a%C3%B1o.pdf"
            ),
            Some("informe final año.pdf".to_string())
        );
        assert_eq!(
            filename_from_content_disposition("attachment; filename=\"report (1).zip\""),
            Some("report (1).zip".to_string())
        );
        assert_eq!(
            filename_from_content_disposition("attachment; filename*=iso-8859-1''caf%E9.txt"),
            Some("café.txt".to_string())
        );
        assert_eq!(
            filename_from_content_disposition("inline; filename=\"../../evil.sh\""),
            Some("evil.sh".to_string())
        );
        assert_eq!(filename_from_content_disposition("attachment"), None);
    }

    #[test]
    fn extracts_filename_from_url_path_and_ignores_query() {
        assert_eq!(
            filename_from_url("https://example.com/files/My%20File%20v2.zip?token=abc"),
            Some("My File v2.zip".to_string())
        );
        assert_eq!(
            filename_from_url("https://example.com/path/with%2Fslash.bin"),
            Some("slash.bin".to_string())
        );
        assert_eq!(filename_from_url("https://example.com/"), None);
    }

    #[test]
    fn truncates_long_names_preserving_extension_and_utf8() {
        let long = format!("{}.mp4", "á".repeat(300));
        let out = sanitize_filename(&long);
        assert!(out.len() <= MAX_FILENAME_BYTES);
        assert!(out.ends_with(".mp4"));
        assert!(out
            .chars()
            .all(|c| c == 'á' || c == '.' || c.is_ascii_alphanumeric()));
    }
}
