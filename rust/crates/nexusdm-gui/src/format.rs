//! Pure formatting helpers for the GUI (bytes, speeds, ETA, names, status and
//! engine labels). Kept free of Slint so they are easy to unit test.

use nexusdm_core::format_bytes;

/// Monospace font used for numeric columns (tabular numbers: speed, size and
/// ETA do not jump while they change).
pub fn mono_font() -> &'static str {
    if cfg!(target_os = "windows") {
        "Consolas"
    } else if cfg!(target_os = "macos") {
        "Menlo"
    } else {
        "DejaVu Sans Mono"
    }
}

/// Returns only the basename of a path or filename (never a full path).
pub fn basename(input: &str) -> String {
    let trimmed = input.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(trimmed)
        .to_string()
}

/// Shortens a name in the middle, keeping the extension when it fits.
pub fn truncate_middle(name: &str, max_chars: usize) -> String {
    let count = name.chars().count();
    if max_chars == 0 {
        return String::new();
    }
    if count <= max_chars {
        return name.to_string();
    }
    if max_chars <= 3 {
        return name.chars().take(max_chars).collect();
    }
    let chars: Vec<char> = name.chars().collect();
    // Keep the extension (last dot within the final 10 characters).
    let dot = chars
        .iter()
        .rposition(|c| *c == '.')
        .filter(|index| *index > 0 && count - *index <= 10 && *index > count / 2);
    let keep_tail = match dot {
        Some(index) => count - index,
        None => max_chars / 3,
    };
    let keep_tail = keep_tail.min(max_chars - 2).max(1);
    let head = max_chars - 1 - keep_tail;
    let mut out: String = chars.iter().take(head).collect();
    out.push('…');
    out.extend(chars.iter().skip(count - keep_tail));
    out
}

/// Byte size for the table (`--` when unknown).
pub fn format_size(total_bytes: u64) -> String {
    if total_bytes == 0 {
        "--".to_string()
    } else {
        format_bytes(total_bytes)
    }
}

/// Transfer speed (`--` when idle).
pub fn format_speed(speed_bps: u64) -> String {
    if speed_bps == 0 {
        "--".to_string()
    } else {
        format!("{}/s", format_bytes(speed_bps))
    }
}

/// Remaining time as `MM:SS` or `H:MM:SS`.
pub fn format_eta(eta_secs: Option<u64>) -> String {
    let Some(total) = eta_secs else {
        return "--".to_string();
    };
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// Integer percentage 0..=100 (0 when the size is unknown).
pub fn percent(downloaded: u64, total: u64) -> i32 {
    if total == 0 {
        return 0;
    }
    let value = (downloaded as u128 * 100) / total as u128;
    value.min(100) as i32
}

/// Progress ratio 0.0..=1.0 (1.0 when a completed task has no size).
pub fn progress_ratio(downloaded: u64, total: u64) -> f32 {
    if total == 0 {
        return 0.0;
    }
    (downloaded as f64 / total as f64).clamp(0.0, 1.0) as f32
}

/// `Descargado (X / Y · Z%)` text for the progress window.
pub fn downloaded_summary(downloaded: u64, total: u64) -> String {
    if total > 0 {
        format!(
            "{} / {} · {}%",
            format_bytes(downloaded.min(total)),
            format_bytes(total),
            percent(downloaded, total)
        )
    } else if downloaded > 0 {
        format!("{} / --", format_bytes(downloaded))
    } else {
        "--".to_string()
    }
}

/// Spanish label for a daemon status string.
pub fn status_label(status: &str) -> String {
    match status {
        "queued" => "En cola".to_string(),
        "probing" => "Analizando".to_string(),
        "downloading" => "Descargando".to_string(),
        "verifying" => "Verificando".to_string(),
        "paused" => "Pausado".to_string(),
        "completed" => "Completado".to_string(),
        "failed" => "Error".to_string(),
        "cancelled" => "Cancelado".to_string(),
        "expired_link" => "Enlace expirado".to_string(),
        "pending_confirmation" => "Por confirmar".to_string(),
        other => other.to_string(),
    }
}

/// Short engine label for the table column.
pub fn engine_short(engine: &str) -> String {
    match engine {
        "native_http" => "Nativo".to_string(),
        "aria2c" => "aria2c".to_string(),
        "yt_dlp" => "yt-dlp".to_string(),
        "n_m3u8dl_re" => "HLS".to_string(),
        "ffmpeg" => "ffmpeg".to_string(),
        "librqbit" => "Torrent".to_string(),
        "rclone" => "Cloud".to_string(),
        "gallery_dl" => "Galería".to_string(),
        other => other.to_string(),
    }
}

/// Engine descriptor key -> visible name (manual override list in confirm).
pub fn engine_override_name(key: &str) -> &'static str {
    match key {
        "native_http" => "Motor Nativo",
        "aria2c" => "aria2c",
        "yt_dlp" => "yt-dlp",
        "n_m3u8dl_re" => "HLS (N_m3u8DL-RE)",
        "ffmpeg" => "ffmpeg",
        "rclone" => "rclone",
        "gallery_dl" => "gallery-dl",
        "librqbit" => "librqbit",
        _ => "Desconocido",
    }
}

/// Keys accepted by the "Motor" combo box, in display order.
pub const ENGINE_OVERRIDES: [&str; 8] = [
    "native_http",
    "aria2c",
    "yt_dlp",
    "n_m3u8dl_re",
    "ffmpeg",
    "rclone",
    "gallery_dl",
    "librqbit",
];

/// Category key derived from a filename extension.
pub fn category_from_filename(name: &str) -> &'static str {
    let lower = basename(name).to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    match ext {
        "mp4" | "mkv" | "avi" | "mov" | "webm" | "m4v" | "flv" | "ts" | "wmv" | "mpg" | "mpeg"
        | "3gp" => "video",
        "mp3" | "flac" | "wav" | "m4a" | "aac" | "ogg" | "opus" | "wma" => "audio",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "rtf" | "odt"
        | "epub" | "csv" => "documento",
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "zst" | "iso" | "cab" => "comprimido",
        "exe" | "msi" | "dmg" | "pkg" | "deb" | "rpm" | "apk" | "appimage" | "bat" | "sh" => {
            "programa"
        }
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "svg" | "tiff" | "heic" => "imagen",
        "torrent" => "torrent",
        _ => "otros",
    }
}

/// Spanish label for a category key.
pub fn category_label(category: &str) -> &'static str {
    match category {
        "video" => "Video",
        "audio" => "Música",
        "documento" => "Documentos",
        "comprimido" => "Comprimidos",
        "programa" => "Programas",
        "imagen" => "Imágenes",
        "torrent" => "Torrents",
        "otros" => "Otros",
        other => {
            let _ = other;
            "Otros"
        }
    }
}

/// Icon code used by the `TaskIcon` component in Slint.
pub fn icon_kind(category: &str) -> i32 {
    match category {
        "comprimido" => 1,
        "documento" => 2,
        "audio" => 3,
        "video" => 4,
        "programa" => 5,
        "torrent" => 6,
        "imagen" => 7,
        _ => 0,
    }
}

/// Default sub-folder for a category (used when the user did not override it).
pub fn default_category_folder(category: &str) -> &'static str {
    match category {
        "video" => "Videos",
        "audio" => "Musica",
        "documento" => "Documentos",
        "comprimido" => "Comprimidos",
        "programa" => "Programas",
        "imagen" => "Imagenes",
        "torrent" => "Torrents",
        _ => "Otros",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basename_strips_paths_and_hashes_never_leak() {
        assert_eq!(basename("/home/user/Descargas/ubuntu.iso"), "ubuntu.iso");
        assert_eq!(basename("C:\\Users\\Ana\\file.zip"), "file.zip");
        assert_eq!(basename("plain.bin"), "plain.bin");
        assert_eq!(basename("https://example.com/a/b/c.mp4"), "c.mp4");
    }

    #[test]
    fn truncate_middle_keeps_extension_and_length() {
        let long = "una_descarga_con_un_nombre_extremadamente_largo_para_la_tabla.mp4";
        let cut = truncate_middle(long, 32);
        assert_eq!(cut.chars().count(), 32);
        assert!(cut.ends_with(".mp4"), "{cut}");
        assert!(cut.contains('…'));
        assert_eq!(truncate_middle("short.txt", 32), "short.txt");
        assert_eq!(truncate_middle("abcdef", 4).chars().count(), 4);
        assert_eq!(truncate_middle("abcdef", 0), "");
    }

    #[test]
    fn formats_sizes_and_speeds() {
        assert_eq!(format_size(0), "--");
        assert_eq!(format_size(1024), "1.0 KiB");
        assert_eq!(format_speed(0), "--");
        assert_eq!(format_speed(5 * 1024 * 1024), "5.0 MiB/s");
    }

    #[test]
    fn formats_eta_as_clock() {
        assert_eq!(format_eta(None), "--");
        assert_eq!(format_eta(Some(0)), "00:00");
        assert_eq!(format_eta(Some(65)), "01:05");
        assert_eq!(format_eta(Some(3661)), "1:01:01");
    }

    #[test]
    fn computes_percent_and_progress_without_overflow() {
        assert_eq!(percent(0, 0), 0);
        assert_eq!(percent(1, 2), 50);
        assert_eq!(percent(5, 2), 100);
        assert_eq!(percent(u64::MAX, u64::MAX), 100);
        assert!((progress_ratio(1, 4) - 0.25).abs() < 0.001);
        assert_eq!(progress_ratio(4, 4), 1.0);
        assert_eq!(progress_ratio(0, 0), 0.0);
    }

    #[test]
    fn builds_downloaded_summary() {
        assert_eq!(downloaded_summary(0, 0), "--");
        assert_eq!(
            downloaded_summary(512 * 1024, 2 * 1024 * 1024),
            "512 KiB / 2.0 MiB · 25%"
        );
    }

    #[test]
    fn maps_status_and_engine_labels() {
        assert_eq!(status_label("downloading"), "Descargando");
        assert_eq!(status_label("expired_link"), "Enlace expirado");
        assert_eq!(status_label("raro"), "raro");
        assert_eq!(engine_short("native_http"), "Nativo");
        assert_eq!(engine_short("librqbit"), "Torrent");
        assert_eq!(engine_short("rclone"), "Cloud");
        assert_eq!(engine_short("gallery_dl"), "Galería");
        assert_eq!(engine_short("n_m3u8dl_re"), "HLS");
        for key in ENGINE_OVERRIDES {
            assert_ne!(engine_override_name(key), "Desconocido");
        }
    }

    #[test]
    fn maps_categories_and_icons() {
        assert_eq!(category_from_filename("video.tar.gz"), "comprimido");
        assert_eq!(category_from_filename("pelicula.MKV"), "video");
        assert_eq!(category_from_filename("tema.flac"), "audio");
        assert_eq!(category_from_filename("manual.pdf"), "documento");
        assert_eq!(category_from_filename("setup.exe"), "programa");
        assert_eq!(category_from_filename("foto.jpg"), "imagen");
        assert_eq!(category_from_filename("ubuntu.torrent"), "torrent");
        assert_eq!(category_from_filename("raro.xyz"), "otros");
        assert_eq!(icon_kind("comprimido"), 1);
        assert_eq!(icon_kind("torrent"), 6);
        assert_eq!(icon_kind("otros"), 0);
        assert_eq!(category_label("audio"), "Música");
        assert_eq!(default_category_folder("video"), "Videos");
    }

    #[test]
    fn mono_font_is_never_empty() {
        assert!(!mono_font().is_empty());
    }
}
