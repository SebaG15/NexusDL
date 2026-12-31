//! Client-side task model: parsing of daemon JSON, filters, sorting and
//! conversion to Slint rows. All logic here is pure and unit tested.

#![allow(clippy::ptr_arg)]

use crate::format::{
    basename, category_from_filename, downloaded_summary, engine_short, format_eta, format_size,
    format_speed, icon_kind, percent, progress_ratio, status_label, truncate_middle,
};
use crate::{CategoryItem, TaskRow};
use serde_json::Value;
use std::cmp::Ordering;
use std::path::Path;

pub const CATEGORY_FILTERS: [&str; 6] = [
    "comprimido",
    "documento",
    "audio",
    "programa",
    "video",
    "torrent",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SegmentView {
    pub start: u64,
    pub end: u64,
    pub downloaded: u64,
}

impl SegmentView {
    pub fn from_json(value: &Value) -> Option<Self> {
        Some(Self {
            start: value.get("start")?.as_u64()?,
            end: value.get("end")?.as_u64()?,
            downloaded: value.get("downloaded").and_then(Value::as_u64).unwrap_or(0),
        })
    }

    pub fn total(&self) -> u64 {
        self.end.saturating_sub(self.start)
    }

    pub fn ratio(&self) -> f32 {
        let total = self.total();
        if total == 0 {
            return 1.0;
        }
        (self.downloaded.min(total) as f64 / total as f64) as f32
    }

    pub fn done(&self) -> bool {
        self.total() > 0 && self.downloaded >= self.total()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskView {
    pub id: String,
    pub url: String,
    pub final_url: Option<String>,
    pub filename: String,
    pub dest_dir: String,
    pub category: String,
    pub status: String,
    pub kind_label: String,
    pub engine: String,
    pub engine_label: String,
    pub chain_label: String,
    pub total_bytes: u64,
    pub downloaded_bytes: u64,
    pub speed_bps: u64,
    pub eta_secs: Option<u64>,
    pub active_connections: usize,
    pub segments: Vec<SegmentView>,
    pub error: Option<String>,
}

fn str_field(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

impl TaskView {
    pub fn from_json(value: &Value) -> Option<Self> {
        let id = str_field(value, "task_id")
            .or_else(|| str_field(value, "id"))
            .filter(|id| !id.is_empty())?;
        let filename = str_field(value, "filename").unwrap_or_default();
        let category = str_field(value, "category")
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| category_from_filename(&filename).to_string());
        let segments = value
            .get("segments")
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(SegmentView::from_json).collect())
            .unwrap_or_default();
        Some(Self {
            id,
            url: str_field(value, "url").unwrap_or_default(),
            final_url: str_field(value, "final_url"),
            filename,
            dest_dir: str_field(value, "dest_dir").unwrap_or_default(),
            category,
            status: str_field(value, "status").unwrap_or_else(|| "queued".to_string()),
            kind_label: str_field(value, "kind_label").unwrap_or_default(),
            engine: str_field(value, "engine").unwrap_or_default(),
            engine_label: str_field(value, "engine_label").unwrap_or_default(),
            chain_label: str_field(value, "chain_label").unwrap_or_default(),
            total_bytes: value
                .get("total_bytes")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            downloaded_bytes: value
                .get("downloaded_bytes")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            speed_bps: value.get("speed_bps").and_then(Value::as_u64).unwrap_or(0),
            eta_secs: value.get("eta_secs").and_then(Value::as_u64),
            active_connections: value
                .get("active_connections")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize,
            segments,
            error: str_field(value, "error"),
        })
    }

    pub fn from_list(values: &[Value]) -> Vec<Self> {
        values.iter().filter_map(Self::from_json).collect()
    }

    /// Applies a `task.event` notification (partial task JSON).
    pub fn apply_event(&mut self, p: &Value) {
        if let Some(status) = str_field(p, "status") {
            self.status = status;
        }
        if let Some(kind_label) = str_field(p, "kind_label").filter(|v| !v.is_empty()) {
            self.kind_label = kind_label;
        }
        if let Some(filename) = str_field(p, "filename").filter(|value| !value.is_empty()) {
            self.filename = filename;
            if self.category.is_empty() || self.category == "otros" {
                self.category = category_from_filename(&self.filename).to_string();
            }
        }
        if let Some(value) = p.get("downloaded_bytes").and_then(Value::as_u64) {
            self.downloaded_bytes = value;
        }
        if let Some(value) = p.get("total_bytes").and_then(Value::as_u64) {
            self.total_bytes = value;
        }
        if let Some(value) = p.get("speed_bps").and_then(Value::as_u64) {
            self.speed_bps = value;
        }
        if p.get("eta_secs").is_some() {
            self.eta_secs = p.get("eta_secs").and_then(Value::as_u64);
        }
        if let Some(value) = p.get("active_connections").and_then(Value::as_u64) {
            self.active_connections = value as usize;
        }
        if let Some(segments) = p.get("segments").and_then(Value::as_array) {
            self.segments = segments.iter().filter_map(SegmentView::from_json).collect();
        }
        if let Some(engine) = str_field(p, "engine") {
            self.engine = engine;
        }
        if let Some(label) = str_field(p, "engine_label") {
            self.engine_label = label;
        }
        if let Some(chain) = str_field(p, "chain_label") {
            self.chain_label = chain;
        }
        if p.get("error").is_some() {
            self.error = str_field(p, "error");
        }
    }

    /// Merges an event into `tasks`; returns `true` when the task is unknown
    /// and the full list should be requested again.
    pub fn merge_event(tasks: &mut [TaskView], p: &Value) -> bool {
        let Some(id) = str_field(p, "task_id").or_else(|| str_field(p, "id")) else {
            return false;
        };
        if let Some(task) = tasks.iter_mut().find(|task| task.id == id) {
            task.apply_event(p);
            false
        } else {
            true
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(
            self.status.as_str(),
            "downloading" | "probing" | "verifying"
        )
    }

    pub fn is_expired(&self) -> bool {
        if self.status == "expired_link" {
            return true;
        }
        if self.status != "failed" {
            return false;
        }
        let error = self.error.as_deref().unwrap_or("").to_ascii_lowercase();
        error.contains("401")
            || error.contains("403")
            || error.contains("410")
            || error.contains("expirado")
            || error.contains("expired")
    }

    /// Resumable hint for the progress window. The confirmation dialog shows
    /// the exact probe result; here we use the engine and segmentation data.
    pub fn resumable(&self) -> bool {
        match self.engine.as_str() {
            "native_http" => {
                self.segments.len() > 1
                    || self.status == "paused"
                    || (self.downloaded_bytes > 0
                        && self.status != "completed"
                        && self.total_bytes > 0
                        && self.error.is_none())
            }
            "librqbit" | "aria2c" | "rclone" | "n_m3u8dl_re" | "yt_dlp" | "gallery_dl" => true,
            _ => false,
        }
    }

    pub fn file_exists(&self) -> bool {
        if self.dest_dir.is_empty() || self.filename.is_empty() {
            return false;
        }
        Path::new(&self.dest_dir).join(&self.filename).is_file()
    }
}

pub fn filter_matches(task: &TaskView, filter: &str) -> bool {
    match filter {
        "all" => true,
        "downloading" => task.is_active(),
        "completed" => task.status == "completed",
        "incomplete" => !matches!(task.status.as_str(), "completed" | "cancelled"),
        "queued" => task.status == "queued",
        other => task.category == other,
    }
}

fn compare_tasks(a: &TaskView, b: &TaskView, column: &str) -> Ordering {
    match column {
        "name" => a
            .filename
            .to_ascii_lowercase()
            .cmp(&b.filename.to_ascii_lowercase()),
        "size" => a.total_bytes.cmp(&b.total_bytes),
        "progress" => progress_ratio(a.downloaded_bytes, a.total_bytes)
            .partial_cmp(&progress_ratio(b.downloaded_bytes, b.total_bytes))
            .unwrap_or(Ordering::Equal),
        "status" => status_label(&a.status).cmp(&status_label(&b.status)),
        "eta" => a
            .eta_secs
            .unwrap_or(u64::MAX)
            .cmp(&b.eta_secs.unwrap_or(u64::MAX)),
        "speed" => a.speed_bps.cmp(&b.speed_bps),
        "engine" => engine_short(&a.engine).cmp(&engine_short(&b.engine)),
        _ => Ordering::Equal,
    }
}

pub fn domain_from_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.to_ascii_lowercase().starts_with("magnet:") {
        return "Enlace magnet".to_string();
    }
    let after_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let host = after_scheme.split('/').next().unwrap_or(after_scheme);
    host.strip_prefix("www.").unwrap_or(host).to_string()
}

pub fn human_kind_label(task: &TaskView) -> &'static str {
    if !task.kind_label.is_empty() {
        return match task.kind_label.as_str() {
            "Video" => "Video",
            "Audio" => "Audio",
            "Stream" => "Stream",
            "Torrent" => "Torrent",
            "Nube" => "Nube",
            "Galería" => "Galería",
            _ => "Archivo",
        };
    }
    match task.category.as_str() {
        "video" => "Video",
        "audio" => "Audio",
        "torrent" => "Torrent",
        "imagen" => "Galería",
        _ => "Archivo",
    }
}

pub fn sparkline_svg_path(samples: &[u64]) -> String {
    if samples.is_empty() {
        return "M 0 38 L 520 38".to_string();
    }
    if samples.len() == 1 {
        let y = if samples[0] > 0 { 18.0 } else { 38.0 };
        return format!("M 0 {y:.1} L 520 {y:.1}");
    }
    let max_val = samples.iter().copied().max().unwrap_or(1).max(1) as f64;
    let step = 520.0 / (samples.len() - 1) as f64;
    let mut path = String::with_capacity(samples.len() * 14);
    for (idx, val) in samples.iter().enumerate() {
        let x = idx as f64 * step;
        let ratio = (*val as f64 / max_val).clamp(0.0, 1.0);
        let y = 38.0 - ratio * 28.0;
        if idx == 0 {
            path.push_str(&format!("M {x:.1} {y:.1}"));
        } else {
            path.push_str(&format!(" L {x:.1} {y:.1}"));
        }
    }
    path
}

pub fn speed_limit_bps_from_index(index: i32) -> u64 {
    match index {
        1 => 256 * 1024,
        2 => 512 * 1024,
        3 => 1024 * 1024,
        4 => 2 * 1024 * 1024,
        5 => 5 * 1024 * 1024,
        _ => 0,
    }
}

pub fn speed_limit_index_from_bps(bps: u64) -> i32 {
    match bps {
        0 => 0,
        v if v == 256 * 1024 => 1,
        v if v == 512 * 1024 => 2,
        v if v == 1024 * 1024 => 3,
        v if v == 2 * 1024 * 1024 => 4,
        v if v == 5 * 1024 * 1024 => 5,
        _ => 0,
    }
}

/// Filters, sorts and converts tasks to view rows.
pub fn visible_rows(
    tasks: &[TaskView],
    filter: &str,
    sort_column: &str,
    sort_descending: bool,
) -> Vec<TaskRow> {
    visible_rows_filtered(tasks, filter, "", sort_column, sort_descending)
}

/// Filters by category/status and optional search query, then sorts.
pub fn visible_rows_filtered(
    tasks: &[TaskView],
    filter: &str,
    query: &str,
    sort_column: &str,
    sort_descending: bool,
) -> Vec<TaskRow> {
    let q = query.trim().to_ascii_lowercase();
    let mut selected: Vec<&TaskView> = tasks
        .iter()
        .filter(|task| filter_matches(task, filter))
        .filter(|task| {
            q.is_empty()
                || task.filename.to_ascii_lowercase().contains(&q)
                || task.url.to_ascii_lowercase().contains(&q)
        })
        .collect();
    if sort_column != "seq" {
        selected.sort_by(|a, b| {
            let ordering = compare_tasks(a, b, sort_column);
            if sort_descending {
                ordering.reverse()
            } else {
                ordering
            }
        });
    }
    selected.into_iter().map(task_to_row).collect()
}

/// Converts one task to a Slint table row. `name` is always a basename.
pub fn task_to_row(task: &TaskView) -> TaskRow {
    let name = truncate_middle(&basename(&task.filename), 64);
    let kind_label = human_kind_label(task);
    let subtitle = if let Some(err) = task.error.as_deref().filter(|e| !e.trim().is_empty()) {
        err.to_string()
    } else if task.is_expired() {
        "Enlace expirado — usa Refrescar enlace".to_string()
    } else {
        let host = domain_from_url(&task.url);
        if host.is_empty() {
            kind_label.to_string()
        } else {
            format!("{kind_label}  ·  {host}")
        }
    };
    let size = format_size(task.total_bytes);
    let pct = percent(task.downloaded_bytes, task.total_bytes);
    let progress = progress_ratio(task.downloaded_bytes, task.total_bytes);
    let active = task.is_active();
    let speed = if task.status == "downloading" {
        format_speed(task.speed_bps)
    } else {
        "--".to_string()
    };
    let eta = if active {
        format_eta(task.eta_secs)
    } else {
        "--".to_string()
    };
    TaskRow {
        id: task.id.clone().into(),
        name: name.into(),
        subtitle: subtitle.into(),
        kind_label: kind_label.into(),
        icon_kind: icon_kind(&task.category),
        size: size.into(),
        percent: pct,
        progress,
        status: status_label(&task.status).into(),
        status_key: task.status.clone().into(),
        eta: eta.into(),
        speed: speed.into(),
        engine: engine_short(&task.engine).into(),
        category: task.category.clone().into(),
        url: task.url.clone().into(),
        dest_dir: task.dest_dir.clone().into(),
        error: task.error.clone().unwrap_or_default().into(),
        chain: task.chain_label.clone().into(),
        downloaded_text: downloaded_summary(task.downloaded_bytes, task.total_bytes).into(),
        total_text: format_size(task.total_bytes).into(),
        resumable: task.resumable(),
        expired: task.is_expired(),
        file_exists: task.file_exists(),
        is_active: active,
        is_paused: task.status == "paused",
    }
}

/// Sidebar status filter items with live counters and monochrome icons.
pub fn status_filter_items(tasks: &[TaskView]) -> Vec<CategoryItem> {
    let entries = [
        ("all", "Todas", 10),
        ("downloading", "Descargando", 11),
        ("queued", "En cola", 12),
        ("completed", "Completadas", 13),
        ("incomplete", "Sin terminar", 14),
    ];
    entries
        .iter()
        .map(|(key, label, icon)| CategoryItem {
            key: (*key).into(),
            label: (*label).into(),
            count: tasks.iter().filter(|t| filter_matches(t, key)).count() as i32,
            icon_kind: *icon,
        })
        .collect()
}

/// Category items with tinted SVG icons and live counters for the left panel.
pub fn category_items(tasks: &[TaskView]) -> Vec<CategoryItem> {
    let entries = [
        ("video", "Video", 4),
        ("audio", "Música", 3),
        ("documento", "Documentos", 2),
        ("comprimido", "Comprimidos", 1),
        ("programa", "Programas", 5),
        ("torrent", "Torrents", 6),
    ];
    entries
        .iter()
        .map(|(key, label, icon)| CategoryItem {
            key: (*key).into(),
            label: (*label).into(),
            count: tasks.iter().filter(|t| filter_matches(t, key)).count() as i32,
            icon_kind: *icon,
        })
        .collect()
}

pub fn active_count(tasks: &[TaskView]) -> usize {
    tasks.iter().filter(|task| task.is_active()).count()
}

pub fn queued_count(tasks: &[TaskView]) -> usize {
    tasks
        .iter()
        .filter(|task| matches!(task.status.as_str(), "queued" | "paused"))
        .count()
}

pub fn total_speed(tasks: &[TaskView]) -> u64 {
    tasks
        .iter()
        .filter(|task| task.status == "downloading")
        .map(|task| task.speed_bps)
        .sum()
}

/// Heading shown above the queue table for the active filter.
pub fn filter_title(key: &str) -> &'static str {
    match key {
        "all" => "Todas las descargas",
        "downloading" => "Descargando",
        "queued" => "En cola",
        "completed" => "Completadas",
        "incomplete" => "Sin terminar",
        "video" => "Video",
        "audio" => "Música",
        "documento" => "Documentos",
        "comprimido" => "Comprimidos",
        "programa" => "Programas",
        "torrent" => "Torrents",
        _ => "Descargas",
    }
}

/// Status bar text: `Activas: N · En cola: M · X/s`.
pub fn status_left(tasks: &[TaskView]) -> String {
    let speed = total_speed(tasks);
    format!(
        "Activas: {}  ·  En cola: {}  ·  {}",
        active_count(tasks),
        queued_count(tasks),
        if speed == 0 {
            "0 B/s".to_string()
        } else {
            format!("{}/s", nexusdm_core::format_bytes(speed))
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn task(
        id: &str,
        name: &str,
        status: &str,
        downloaded: u64,
        total: u64,
        speed: u64,
    ) -> TaskView {
        let value = json!({
            "task_id": id,
            "url": "https://example.com/file",
            "filename": name,
            "dest_dir": "/home/user/Descargas",
            "category": category_from_filename(name),
            "status": status,
            "engine": "native_http",
            "engine_label": "Motor Nativo",
            "chain_label": "Auto: Motor Nativo",
            "total_bytes": total,
            "downloaded_bytes": downloaded,
            "speed_bps": speed,
            "eta_secs": 90,
            "active_connections": 4,
            "segments": [{"start": 0, "end": 100, "downloaded": 50}],
        });
        TaskView::from_json(&value).unwrap()
    }

    #[test]
    fn parses_daemon_json_and_ignores_entries_without_id() {
        let parsed = TaskView::from_list(&[
            json!({"task_id": "t-1", "filename": "a.zip", "status": "downloading"}),
            json!({"filename": "sin_id.zip"}),
        ]);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].category, "comprimido");
        assert_eq!(parsed[0].id, "t-1");
    }

    #[test]
    fn row_shows_only_basename_and_never_the_full_path() {
        let mut item = task("t-1", "archivo.zip", "downloading", 50, 100, 2048);
        item.filename = "C:\\Users\\Ana\\Descargas\\archivo.zip".to_string();
        let row = task_to_row(&item);
        assert_eq!(row.name, "archivo.zip");
        assert!(!row.name.contains('\\'));
        assert_eq!(row.dest_dir, "/home/user/Descargas");
    }

    #[test]
    fn row_formats_progress_speed_eta_and_engine() {
        let rows = visible_rows(
            &[task(
                "t-1",
                "a.mp4",
                "downloading",
                50 * 1024,
                100 * 1024,
                2048,
            )],
            "all",
            "seq",
            false,
        );
        let row = &rows[0];
        assert_eq!(row.percent, 50);
        assert!((row.progress - 0.5).abs() < 0.001);
        assert_eq!(row.status, "Descargando");
        assert_eq!(row.engine, "Nativo");
        assert_eq!(row.eta, "01:30");
        assert_eq!(row.speed, "2.0 KiB/s");
        assert_eq!(row.size, "100 KiB");
        assert_eq!(row.icon_kind, 4);
    }

    #[test]
    fn filters_by_state_and_category() {
        let tasks = vec![
            task("a", "one.zip", "downloading", 1, 10, 1),
            task("b", "two.zip", "completed", 10, 10, 0),
            task("c", "three.mp4", "paused", 5, 10, 0),
            task("d", "four.pdf", "queued", 0, 10, 0),
            task("e", "five.mp4", "cancelled", 0, 10, 0),
        ];
        let ids = |filter: &str| -> Vec<String> {
            visible_rows(&tasks, filter, "seq", false)
                .into_iter()
                .map(|row| row.id.to_string())
                .collect()
        };
        assert_eq!(ids("all"), ["a", "b", "c", "d", "e"]);
        assert_eq!(ids("downloading"), ["a"]);
        assert_eq!(ids("completed"), ["b"]);
        assert_eq!(ids("incomplete"), ["a", "c", "d"]);
        assert_eq!(ids("queued"), ["d"]);
        assert_eq!(ids("comprimido"), ["a", "b"]);
        assert_eq!(ids("video"), ["c", "e"]);
        assert_eq!(ids("torrent"), Vec::<String>::new());
    }

    #[test]
    fn sorts_by_column_ascending_and_descending_keeping_ties_stable() {
        let tasks = vec![
            task("a", "charlie.zip", "downloading", 1, 30, 10),
            task("b", "alpha.zip", "paused", 1, 10, 30),
            task("c", "bravo.zip", "downloading", 1, 20, 20),
        ];
        let names = |column: &str, desc: bool| -> Vec<String> {
            visible_rows(&tasks, "all", column, desc)
                .into_iter()
                .map(|row| row.name.to_string())
                .collect()
        };
        assert_eq!(
            names("seq", false),
            ["charlie.zip", "alpha.zip", "bravo.zip"]
        );
        assert_eq!(
            names("seq", true),
            ["charlie.zip", "alpha.zip", "bravo.zip"]
        );
        assert_eq!(
            names("name", false),
            ["alpha.zip", "bravo.zip", "charlie.zip"]
        );
        assert_eq!(
            names("name", true),
            ["charlie.zip", "bravo.zip", "alpha.zip"]
        );
        assert_eq!(
            names("size", false),
            ["alpha.zip", "bravo.zip", "charlie.zip"]
        );
        assert_eq!(
            names("size", true),
            ["charlie.zip", "bravo.zip", "alpha.zip"]
        );
        assert_eq!(
            names("speed", false),
            ["charlie.zip", "bravo.zip", "alpha.zip"]
        );
        assert_eq!(
            names("speed", true),
            ["alpha.zip", "bravo.zip", "charlie.zip"]
        );
        // Equal keys keep the original order (stable sort).
        let ties = vec![
            task("x", "x.zip", "paused", 0, 0, 0),
            task("y", "y.zip", "paused", 0, 0, 0),
        ];
        let order: Vec<String> = visible_rows(&ties, "all", "speed", false)
            .into_iter()
            .map(|row| row.name.to_string())
            .collect();
        assert_eq!(order, ["x.zip", "y.zip"]);
    }

    #[test]
    fn category_counters_match_filters() {
        let tasks = vec![
            task("a", "one.zip", "downloading", 1, 10, 1),
            task("b", "two.zip", "completed", 10, 10, 0),
            task("c", "three.mp4", "paused", 5, 10, 0),
            task("d", "four.pdf", "queued", 0, 10, 0),
        ];
        let statuses = status_filter_items(&tasks);
        let cats = category_items(&tasks);
        let count_in = |slice: &[CategoryItem], key: &str| -> i32 {
            slice
                .iter()
                .find(|item| item.key.as_str() == key)
                .map(|item| item.count)
                .unwrap()
        };
        assert_eq!(statuses.len(), 5);
        assert_eq!(cats.len(), 6);
        assert_eq!(count_in(&statuses, "all"), 4);
        assert_eq!(count_in(&statuses, "downloading"), 1);
        assert_eq!(count_in(&statuses, "completed"), 1);
        assert_eq!(count_in(&statuses, "incomplete"), 3);
        assert_eq!(count_in(&statuses, "queued"), 1);
        assert_eq!(count_in(&cats, "comprimido"), 2);
        assert_eq!(count_in(&cats, "video"), 1);
        assert_eq!(count_in(&cats, "documento"), 1);
        assert_eq!(count_in(&cats, "audio"), 0);
        assert_eq!(count_in(&cats, "torrent"), 0);

        let search = visible_rows_filtered(&tasks, "all", "three", "seq", false);
        assert_eq!(search.len(), 1);
        assert_eq!(search[0].name, "three.mp4");

        let path = sparkline_svg_path(&[0, 100, 50, 200]);
        assert!(path.starts_with("M 0.0 "));
        assert!(path.contains(" L "));
        assert_eq!(speed_limit_bps_from_index(0), 0);
        assert_eq!(speed_limit_bps_from_index(3), 1024 * 1024);
    }

    #[test]
    fn status_bar_counts_active_queued_and_speed() {
        let tasks = vec![
            task("a", "one.zip", "downloading", 1, 10, 1024),
            task("b", "two.zip", "downloading", 1, 10, 1024),
            task("c", "three.mp4", "paused", 5, 10, 0),
            task("d", "four.pdf", "queued", 0, 10, 0),
            task("e", "five.pdf", "completed", 10, 10, 0),
        ];
        assert_eq!(active_count(&tasks), 2);
        assert_eq!(queued_count(&tasks), 2);
        assert_eq!(total_speed(&tasks), 2048);
        let text = status_left(&tasks);
        assert!(text.contains("Activas: 2"));
        assert!(text.contains("En cola: 2"));
        assert!(text.contains("2.0 KiB/s"), "{text}");
    }

    #[test]
    fn merges_task_events_and_reports_unknown_tasks() {
        let mut tasks = vec![task("t-1", "a.zip", "queued", 0, 100, 0)];
        let known = TaskView::merge_event(
            &mut tasks,
            &json!({
                "task_id": "t-1",
                "status": "downloading",
                "downloaded_bytes": 40,
                "total_bytes": 100,
                "speed_bps": 500,
                "eta_secs": null,
                "active_connections": 3,
                "segments": [
                    {"start": 0, "end": 50, "downloaded": 40},
                    {"start": 50, "end": 100, "downloaded": 0}
                ],
                "engine": "native_http",
            }),
        );
        assert!(!known);
        let updated = &tasks[0];
        assert_eq!(updated.status, "downloading");
        assert_eq!(updated.downloaded_bytes, 40);
        assert_eq!(updated.eta_secs, None);
        assert_eq!(updated.segments.len(), 2);
        assert_eq!(updated.active_connections, 3);

        let unknown =
            TaskView::merge_event(&mut tasks, &json!({"task_id": "t-2", "status": "queued"}));
        assert!(unknown);
    }

    #[test]
    fn detects_expired_links_and_resumability() {
        let mut item = task("t-1", "a.zip", "expired_link", 30, 100, 0);
        assert!(item.is_expired());
        assert!(item.resumable());
        item.status = "failed".to_string();
        item.error = Some("HTTP 403 rechazado".to_string());
        assert!(item.is_expired());
        item.status = "completed".to_string();
        item.error = None;
        assert!(!item.is_expired());
        let torrent = TaskView {
            engine: "librqbit".to_string(),
            ..task("t-2", "a.torrent", "paused", 0, 0, 0)
        };
        assert!(torrent.resumable());
    }

    #[test]
    fn segment_helpers_are_consistent() {
        let seg =
            SegmentView::from_json(&json!({"start": 100, "end": 200, "downloaded": 50})).unwrap();
        assert_eq!(seg.total(), 100);
        assert!((seg.ratio() - 0.5).abs() < 0.001);
        assert!(!seg.done());
        let done = SegmentView {
            start: 0,
            end: 10,
            downloaded: 10,
        };
        assert!(done.done());
    }
}
