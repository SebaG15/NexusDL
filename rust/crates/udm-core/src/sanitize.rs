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
