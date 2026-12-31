//! Nexus Download Manager GUI (Slint 1.19, native fluent/cupertino style).
//! - Engines are 100% invisible in the main window, confirm dialog and progress dialog.
//! - Uses `rfd` for native folder picking, `arboard` for clipboard copy & optional
//!   URL/magnet monitoring, and `tray-icon` for optional system tray integration.
//! - Adapts UI refresh cadence to hardware (`auto_tune`) without ever limiting network speed.
#![allow(dead_code, clippy::cmp_owned, clippy::needless_borrow)]

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use model::TaskView;
use nexusdm_core::paths;
use nexusdm_core::runtime_state::{acquire_single_instance_in, LockError};
use nexusdm_core::{auto_tune, format_bytes, settings, sidecars};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use worker::UiEvent;

slint::include_modules!();

mod format;
mod model;
mod theme_detect;
mod worker;

const MAX_SPARKLINE_SAMPLES: usize = 40;
/// Minimum gap between task progress/speed/ETA/sparkline redraws.
const PROGRESS_REFRESH_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Clone)]
struct AppState {
    ui: Rc<MainWindow>,
    worker: worker::WorkerHandle,
    data_dir: PathBuf,
    settings: settings::AppSettings,
    tasks: Vec<TaskView>,
    speed_history: HashMap<String, VecDeque<u64>>,
    selected_id: String,
    selected_category: String,
    search_query: String,
    sort_column: String,
    sort_desc: bool,
    theme_index: i32,
    system_scheme: i32,
    speed_limit_index: i32,
    connected: bool,
    inline_error: String,
    toast_text: String,
    toast_kind: i32,
    last_clipboard: String,
    confirm_window: Option<Rc<ConfirmDownloadWindow>>,
    confirm_request: Option<worker::ConfirmRequest>,
    progress_window: Option<Rc<ProgressDialogWindow>>,
    progress_task_id: Option<String>,
    settings_window: Option<Rc<SettingsDialogWindow>>,
    refresh_window: Option<Rc<RefreshLinkDialogWindow>>,
    refresh_task_id: Option<String>,
    shutdown_window: Option<Rc<ShutdownDialogWindow>>,
}

type SharedState = Rc<RefCell<AppState>>;

fn pick_folder(initial: &str) -> Option<String> {
    let mut dialog = rfd::FileDialog::new();
    let path = Path::new(initial);
    if !initial.trim().is_empty() && path.is_dir() {
        dialog = dialog.set_directory(path);
    }
    dialog
        .pick_folder()
        .map(|p| p.to_string_lossy().to_string())
}

fn open_in_os(path: &Path) {
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("explorer").arg(path).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(path).spawn();
}

fn copy_to_clipboard(text: &str) -> bool {
    if let Ok(mut cb) = arboard::Clipboard::new() {
        return cb.set_text(text.to_string()).is_ok();
    }
    false
}

fn looks_like_downloadable_url(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 || trimmed.contains('\n') {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("magnet:?") {
        return true;
    }
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return false;
    }
    let path_part = lower.split(['?', '#']).next().unwrap_or(&lower);
    const EXTS: [&str; 18] = [
        ".zip",
        ".rar",
        ".7z",
        ".tar",
        ".gz",
        ".xz",
        ".iso",
        ".exe",
        ".msi",
        ".dmg",
        ".deb",
        ".rpm",
        ".appimage",
        ".mp4",
        ".mkv",
        ".webm",
        ".mp3",
        ".torrent",
    ];
    EXTS.iter().any(|ext| path_part.ends_with(ext))
}

fn maybe_init_tray() -> Option<tray_icon::TrayIcon> {
    // Degrade gracefully when no DBus / system tray is present (e.g. headless CI).
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return None;
    }
    let menu = tray_icon::menu::Menu::new();
    let _ = menu.append(&tray_icon::menu::MenuItem::new(
        "Mostrar Nexus Download Manager",
        true,
        None,
    ));
    let _ = menu.append(&tray_icon::menu::MenuItem::new("Añadir URL", true, None));
    let _ = menu.append(&tray_icon::menu::MenuItem::new("Pausar todo", true, None));
    let _ = menu.append(&tray_icon::menu::MenuItem::new("Reanudar todo", true, None));
    let _ = menu.append(&tray_icon::menu::PredefinedMenuItem::separator());
    let _ = menu.append(&tray_icon::menu::MenuItem::new("Salir", true, None));
    let rgba = vec![0x0b, 0x63, 0xce, 0xff]
        .into_iter()
        .cycle()
        .take(16 * 16 * 4)
        .collect::<Vec<u8>>();
    let icon = tray_icon::Icon::from_rgba(rgba, 16, 16).ok()?;
    tray_icon::TrayIconBuilder::new()
        .with_tooltip("Nexus Download Manager")
        .with_menu(Box::new(menu))
        .with_icon(icon)
        .build()
        .ok()
}

fn effective_scheme(theme_index: i32, system_scheme: i32) -> i32 {
    if theme_index == 0 {
        system_scheme
    } else {
        theme_index
    }
}

fn refresh_main(state: &mut AppState) {
    let rows = model::visible_rows_filtered(
        &state.tasks,
        &state.selected_category,
        &state.search_query,
        &state.sort_column,
        state.sort_desc,
    );
    let statuses = model::status_filter_items(&state.tasks);
    let cats = model::category_items(&state.tasks);
    state.ui.set_tasks(ModelRc::new(VecModel::from(rows)));
    state
        .ui
        .set_status_filters(ModelRc::new(VecModel::from(statuses)));
    state.ui.set_categories(ModelRc::new(VecModel::from(cats)));
    state
        .ui
        .set_selected_category(state.selected_category.clone().into());
    state.ui.set_selected_id(state.selected_id.clone().into());
    state.ui.set_sort_column(state.sort_column.clone().into());
    state.ui.set_sort_descending(state.sort_desc);
    state.ui.set_has_selection(!state.selected_id.is_empty());
    state.ui.set_connected(state.connected);
    state.ui.set_is_portable(paths::is_portable());
    state
        .ui
        .set_status_left(model::status_left(&state.tasks).into());
    let download_dir = paths::download_dir();
    let free = paths::available_space(&download_dir)
        .map(format_bytes)
        .unwrap_or_else(|| "--".to_string());
    state.ui.set_disk_free_label(free.into());
    state
        .ui
        .set_disk_dir(download_dir.display().to_string().into());
    state.ui.set_disk_free_ratio(
        paths::disk_usage(&download_dir)
            .filter(|(_, total)| *total > 0)
            .map(|(free, total)| (free as f64 / total as f64) as f32)
            .unwrap_or(0.0),
    );
    state
        .ui
        .set_list_title(model::filter_title(&state.selected_category).into());
    let ext_connected = nexusdm_core::browser_hosts::targets(
        &dirs::home_dir().unwrap_or_default(),
        &paths::data_dir(),
    )
    .iter()
    .any(|t| t.manifest_path.exists());
    state.ui.set_extension_status(
        if ext_connected {
            "Extensión: Conectada"
        } else {
            "Extensión: No registrada"
        }
        .into(),
    );
    state.ui.set_speed_limit_index(state.speed_limit_index);
    state.ui.set_inline_error(state.inline_error.clone().into());
    state.ui.set_toast_text(state.toast_text.clone().into());
    state.ui.set_toast_kind(state.toast_kind);
    state.ui.set_theme_index(state.theme_index);
    state.ui.set_system_scheme(state.system_scheme);
    state.ui.invoke_sync_theme();
    state.ui.set_mono_font(format::mono_font().into());
}

fn show_toast(state: &mut AppState, text: impl Into<String>, kind: i32) {
    state.toast_text = text.into();
    state.toast_kind = kind;
}

fn category_combo_items() -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(vec![
        SharedString::from("Comprimidos"),
        SharedString::from("Documentos"),
        SharedString::from("Música"),
        SharedString::from("Programas"),
        SharedString::from("Video"),
        SharedString::from("Torrents"),
        SharedString::from("Otros"),
    ]))
}

fn open_confirm_window(state: &SharedState, prefill_url: &str, filename: &str, dest_dir: &str) {
    let mut st = state.borrow_mut();
    if st.confirm_window.is_none() {
        let window = Rc::new(ConfirmDownloadWindow::new().unwrap());
        window.set_theme_index(effective_scheme(st.theme_index, st.system_scheme));
        window.invoke_sync_theme();
        window.set_mono_font(format::mono_font().into());
        window.set_categories(category_combo_items());

        let state_browse = state.clone();
        window.on_browse_requested(move || {
            let current = state_browse
                .borrow()
                .confirm_window
                .as_ref()
                .map(|w| w.get_folder().to_string())
                .unwrap_or_default();
            if let Some(picked) = pick_folder(&current) {
                if let Some(w) = state_browse.borrow().confirm_window.as_ref() {
                    w.set_folder(picked.into());
                }
            }
        });

        let state_start = state.clone();
        window.on_start_requested(move || {
            let mut st = state_start.borrow_mut();
            let Some(w) = st.confirm_window.take() else {
                return;
            };
            let url = w.get_url().to_string();
            let filename = w.get_filename().to_string();
            let folder = w.get_folder().to_string();
            let _ = w.hide();
            if !url.trim().is_empty() {
                st.worker.send(worker::Command::AddTask {
                    url,
                    final_url: None,
                    filename: if filename.trim().is_empty() {
                        None
                    } else {
                        Some(filename)
                    },
                    dest_dir: if folder.trim().is_empty() {
                        None
                    } else {
                        Some(folder)
                    },
                    engine: None,
                    paused: false,
                });
                show_toast(&mut st, "Descarga añadida", 3);
            }
            st.confirm_request = None;
            refresh_main(&mut st);
        });

        let state_later = state.clone();
        window.on_later_requested(move || {
            let mut st = state_later.borrow_mut();
            let Some(w) = st.confirm_window.take() else {
                return;
            };
            let url = w.get_url().to_string();
            let filename = w.get_filename().to_string();
            let folder = w.get_folder().to_string();
            let _ = w.hide();
            if !url.trim().is_empty() {
                st.worker.send(worker::Command::AddTask {
                    url,
                    final_url: None,
                    filename: if filename.trim().is_empty() {
                        None
                    } else {
                        Some(filename)
                    },
                    dest_dir: if folder.trim().is_empty() {
                        None
                    } else {
                        Some(folder)
                    },
                    engine: None,
                    paused: true,
                });
                show_toast(&mut st, "Añadida en cola (pausada)", 3);
            }
            st.confirm_request = None;
            refresh_main(&mut st);
        });

        let state_cancel = state.clone();
        window.on_cancel_requested(move || {
            let mut st = state_cancel.borrow_mut();
            if let Some(w) = st.confirm_window.take() {
                let _ = w.hide();
            }
            st.confirm_request = None;
        });

        let state_edit = state.clone();
        window.on_url_edited(move |text| {
            let can = !text.trim().is_empty();
            if let Some(w) = state_edit.borrow().confirm_window.as_ref() {
                w.set_can_accept(can);
            }
        });

        st.confirm_window = Some(window);
    }
    if let Some(w) = st.confirm_window.as_ref() {
        let folder = if dest_dir.trim().is_empty() {
            st.settings
                .default_dir
                .clone()
                .unwrap_or_else(|| paths::download_dir().to_string_lossy().to_string())
        } else {
            dest_dir.to_string()
        };
        w.set_url(prefill_url.into());
        w.set_filename(filename.into());
        w.set_folder(folder.into());
        w.set_size_label("--".into());
        w.set_resumable_label("--".into());
        w.set_type_label("Archivo".into());
        w.set_icon_kind(format::icon_kind(format::category_from_filename(filename)));
        w.set_notice(String::new().into());
        w.set_can_accept(!prefill_url.trim().is_empty());
        let _ = w.show();
    }
}

fn apply_event(state: &SharedState, event: UiEvent) {
    match event {
        UiEvent::Connection { connected, error } => {
            let mut st = state.borrow_mut();
            st.connected = connected;
            if let Some(error) = error {
                st.inline_error = error;
            } else if connected {
                st.inline_error.clear();
            }
        }
        UiEvent::Tasks {
            tasks,
            speed_limit_bps,
        } => {
            let mut st = state.borrow_mut();
            for task in &tasks {
                if task.status == "downloading" {
                    let entry = st
                        .speed_history
                        .entry(task.id.clone())
                        .or_insert_with(|| VecDeque::with_capacity(MAX_SPARKLINE_SAMPLES));
                    if entry.len() >= MAX_SPARKLINE_SAMPLES {
                        entry.pop_front();
                    }
                    entry.push_back(task.speed_bps);
                }
            }
            st.tasks = tasks;
            if let Some(bps) = speed_limit_bps {
                st.speed_limit_index = model::speed_limit_index_from_bps(bps);
            }
        }
        UiEvent::ConfirmRequired(request) => {
            let url = request.url.clone();
            let filename = request.filename.clone();
            let dest_dir = request.dest_dir.clone();
            state.borrow_mut().confirm_request = Some(request);
            open_confirm_window(state, &url, &filename, &dest_dir);
        }
        UiEvent::ConfirmPending(list) => {
            let mut st = state.borrow_mut();
            if st.confirm_window.is_none() && !list.is_empty() {
                if let Some(request) = list.into_iter().next() {
                    st.confirm_request = Some(request);
                }
            }
        }
        UiEvent::ConfirmResolved(_) => {
            let mut st = state.borrow_mut();
            if let Some(window) = st.confirm_window.take() {
                let _ = window.hide();
            }
            st.confirm_request = None;
        }
        UiEvent::Probe(result) => {
            let st = state.borrow();
            if let Some(window) = st.confirm_window.as_ref() {
                if result.ok {
                    window.set_filename(result.filename.clone().into());
                    window.set_icon_kind(format::icon_kind(format::category_from_filename(
                        &result.filename,
                    )));
                    window.set_folder(result.suggested_dir.into());
                    window.set_size_label(
                        if result.total_bytes > 0 {
                            format_bytes(result.total_bytes)
                        } else {
                            "--".to_string()
                        }
                        .into(),
                    );
                    window.set_resumable_label((if result.resumable { "Sí" } else { "No" }).into());
                    if let Some(content_type) = result.content_type {
                        if content_type.contains("text/html") {
                            window.set_notice(
                                "El enlace devuelve una página HTML (posible página intermedia)."
                                    .into(),
                            );
                            window.set_notice_kind(1);
                        } else {
                            window.set_notice(String::new().into());
                        }
                    } else {
                        window.set_notice(String::new().into());
                    }
                    window.set_can_accept(true);
                } else {
                    window.set_notice(result.error.unwrap_or_default().into());
                    window.set_notice_kind(2);
                    window.set_can_accept(false);
                }
            }
        }
        UiEvent::TaskAdded(added) => {
            let mut st = state.borrow_mut();
            if st.settings.open_progress_automatically {
                open_progress_window(&mut st, &added.task_id);
            }
        }
        UiEvent::Sidecars {
            items,
            user_dir: _,
            bundled_dir: _,
            error,
        } => {
            let st = state.borrow();
            if let Some(window) = st.settings_window.as_ref() {
                let rows: Vec<SidecarRow> = items
                    .into_iter()
                    .map(|item| {
                        let label = sidecars::component_label(&item.name);
                        let can_install =
                            !item.ok && sidecars::official_binary_url(&item.name).is_some();
                        SidecarRow {
                            name: item.name.into(),
                            label: label.into(),
                            version: item.version.into(),
                            origin: item.origin.into(),
                            state: if item.ok {
                                "Instalado".into()
                            } else {
                                "Opcional".into()
                            },
                            ok: item.ok,
                            can_install,
                        }
                    })
                    .collect();
                window.set_components(ModelRc::new(VecModel::from(rows)));
                window.set_scanning_components(false);
                if let Some(error) = error {
                    window.set_error_text(error.into());
                } else {
                    window.set_error_text(String::new().into());
                }
            }
        }
        UiEvent::Error(message) => {
            let mut st = state.borrow_mut();
            st.inline_error = message;
        }
        UiEvent::QueueCompleted { action } => {
            let mut st = state.borrow_mut();
            match action.as_str() {
                "quit" | "close" | "cerrar" => {
                    let _ = st.ui.hide();
                    std::process::exit(0);
                }
                "suspend" | "suspender" | "sleep" => {
                    #[cfg(target_os = "linux")]
                    {
                        let _ = std::process::Command::new("systemctl")
                            .arg("suspend")
                            .spawn();
                    }
                    #[cfg(target_os = "macos")]
                    {
                        let _ = std::process::Command::new("pmset")
                            .args(["sleepnow"])
                            .spawn();
                    }
                    #[cfg(target_os = "windows")]
                    {
                        let _ = std::process::Command::new("rundll32.exe")
                            .args(["powrprof.dll,SetSuspendState", "0,1,0"])
                            .spawn();
                    }
                    show_toast(&mut st, "Equipo suspendido", 3);
                }
                "shutdown" | "poweroff" | "apagar" => {
                    #[cfg(target_os = "linux")]
                    {
                        let _ = std::process::Command::new("systemctl")
                            .arg("poweroff")
                            .spawn();
                    }
                    #[cfg(target_os = "macos")]
                    {
                        let _ = std::process::Command::new("shutdown")
                            .args(["-h", "now"])
                            .spawn();
                    }
                    #[cfg(target_os = "windows")]
                    {
                        let _ = std::process::Command::new("shutdown")
                            .args(["/s", "/t", "0"])
                            .spawn();
                    }
                    show_toast(&mut st, "Apagando equipo", 3);
                }
                _ => {
                    show_toast(&mut st, "Cola de descargas completada", 3);
                }
            }
            refresh_main(&mut st);
        }
    }
}

fn open_progress_window(state: &mut AppState, task_id: &str) {
    let Some(task) = state.tasks.iter().find(|task| task.id == task_id).cloned() else {
        return;
    };
    if state.progress_window.is_none() {
        let window = Rc::new(ProgressDialogWindow::new().unwrap());
        window.set_theme_index(state.theme_index);
        window.set_mono_font(format::mono_font().into());
        let w_hide = Rc::downgrade(&window);
        window.on_hide_requested(move || {
            if let Some(w) = w_hide.upgrade() {
                let _ = w.hide();
            }
        });
        state.progress_window = Some(window);
    }
    state.progress_task_id = Some(task_id.to_string());
    let samples: Vec<u64> = state
        .speed_history
        .get(task_id)
        .map(|d| d.iter().copied().collect())
        .unwrap_or_default();
    if let Some(window) = state.progress_window.as_ref() {
        update_progress_window(window, &task, &samples);
        let _ = window.show();
    }
}

fn update_progress_window(window: &ProgressDialogWindow, task: &TaskView, speed_samples: &[u64]) {
    window.set_task_name(format::truncate_middle(&format::basename(&task.filename), 52).into());
    window.set_url(task.url.clone().into());
    window.set_type_text(model::human_kind_label(task).into());
    window.set_status_text(format::status_label(&task.status).into());
    window.set_status_key(task.status.clone().into());
    window.set_size_text(format::format_size(task.total_bytes).into());
    window.set_downloaded_text(
        format::downloaded_summary(task.downloaded_bytes, task.total_bytes).into(),
    );
    window.set_speed_text(format::format_speed(task.speed_bps).into());
    window.set_eta_text(format::format_eta(task.eta_secs).into());
    window.set_resumable_text((if task.resumable() { "Sí" } else { "No" }).into());
    window.set_sparkline_path(model::sparkline_svg_path(speed_samples).into());
    window.set_progress(format::progress_ratio(
        task.downloaded_bytes,
        task.total_bytes,
    ));
    window.set_expired(task.is_expired());
    window.set_active(task.is_active());
    window.set_paused(task.status == "paused");
    let segments: Vec<SegmentRow> = task
        .segments
        .iter()
        .enumerate()
        .map(|(index, segment)| SegmentRow {
            number: (index + 1) as i32,
            downloaded: format_bytes(segment.downloaded).into(),
            state: if segment.done() {
                "Completo".into()
            } else {
                "Activo".into()
            },
            speed: if !segment.done() && task.speed_bps > 0 && !task.segments.is_empty() {
                format::format_speed(task.speed_bps / task.segments.len() as u64).into()
            } else {
                "--".into()
            },
            progress: segment.ratio(),
            done: segment.done(),
        })
        .collect();
    window.set_segments(ModelRc::new(VecModel::from(segments)));
}

fn sample_tasks() -> Vec<TaskView> {
    let mk = |id: &str,
              name: &str,
              url: &str,
              status: &str,
              downloaded: u64,
              total: u64,
              speed: u64,
              kind: &str| {
        let value = serde_json::json!({
            "task_id": id,
            "url": url,
            "filename": name,
            "dest_dir": "/home/user/Descargas",
            "category": format::category_from_filename(name),
            "kind_label": kind,
            "status": status,
            "engine": "native_http",
            "engine_label": "Auto",
            "chain_label": "Auto",
            "total_bytes": total,
            "downloaded_bytes": downloaded,
            "speed_bps": speed,
            "eta_secs": total.saturating_sub(downloaded).checked_div(speed).unwrap_or(0),
            "active_connections": 4,
            "segments": [
                {"start": 0, "end": total / 4, "downloaded": total / 4},
                {"start": total / 4, "end": total / 2, "downloaded": downloaded.saturating_sub(total / 4).min(total / 4)},
                {"start": total / 2, "end": 3 * total / 4, "downloaded": total / 8},
                {"start": 3 * total / 4, "end": total, "downloaded": total / 10}
            ],
        });
        TaskView::from_json(&value).unwrap()
    };
    vec![
        mk(
            "t-1",
            "ubuntu-24.04.1-desktop-amd64.iso",
            "https://releases.ubuntu.com/24.04/ubuntu-24.04.1-desktop-amd64.iso",
            "downloading",
            2_400_000_000,
            4_800_000_000,
            14_200_000,
            "Archivo",
        ),
        mk(
            "t-2",
            "backup-proyecto-2026.zip",
            "https://cdn.example.org/backup-proyecto-2026.zip",
            "completed",
            524_288_000,
            524_288_000,
            0,
            "Archivo",
        ),
        mk(
            "t-3",
            "documental-espacio-4k.mp4",
            "https://media.example.net/documental-espacio-4k.mp4",
            "paused",
            314_572_800,
            1_073_741_824,
            0,
            "Video",
        ),
        mk(
            "t-4",
            "debian-12.7.0-amd64-netinst.iso.torrent",
            "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567",
            "queued",
            0,
            660_000_000,
            0,
            "Torrent",
        ),
        mk(
            "t-5",
            "manual-tecnico-v3.pdf",
            "https://docs.example.com/manual-tecnico-v3.pdf",
            "downloading",
            18_400_000,
            24_000_000,
            2_100_000,
            "Archivo",
        ),
    ]
}

fn save_png(window: &slint::Window, path: &Path) {
    let snapshot = window.take_snapshot().unwrap();
    let file = std::fs::File::create(path).unwrap();
    let mut encoder = png::Encoder::new(file, snapshot.width(), snapshot.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(snapshot.as_bytes()).unwrap();
}

fn smoke_screenshots(dir: PathBuf) {
    use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};
    let options = TestingBackendOptions {
        mock_time: false,
        threading: false,
        renderer_name: Some("software".into()),
    };
    slint::platform::set_platform(Box::new(TestingBackend::new(options))).unwrap();
    std::fs::create_dir_all(&dir).unwrap();

    let render_main =
        |filename: &str, width: f32, height: f32, sys_scheme: i32, tasks: &[TaskView]| {
            let ui = MainWindow::new().unwrap();
            ui.window().set_size(slint::LogicalSize::new(width, height));
            ui.set_theme_index(0);
            ui.set_system_scheme(sys_scheme);
            ui.invoke_sync_theme();
            ui.set_mono_font(format::mono_font().into());
            ui.set_status_filters(ModelRc::new(VecModel::from(model::status_filter_items(
                tasks,
            ))));
            ui.set_categories(ModelRc::new(VecModel::from(model::category_items(tasks))));
            ui.set_tasks(ModelRc::new(VecModel::from(model::visible_rows(
                tasks, "all", "seq", false,
            ))));
            if let Some(first) = tasks.first() {
                ui.set_selected_id(first.id.clone().into());
                ui.set_has_selection(true);
            }
            ui.set_status_left(model::status_left(tasks).into());
            ui.set_disk_free_label("128 GiB".into());
            ui.set_disk_dir("/home/user/Descargas".into());
            ui.set_disk_free_ratio(0.75);
            ui.set_list_title("Todas las descargas".into());
            ui.set_extension_status("Extensión: Conectada".into());
            ui.set_connected(true);
            ui.show().unwrap();
            save_png(ui.window(), &dir.join(filename));
            let _ = ui.hide();
        };

    let tasks = sample_tasks();
    // 1. Main empty (light + dark)
    render_main("main_empty.png", 900.0, 540.0, 1, &[]);
    render_main("main_empty_dark.png", 900.0, 540.0, 2, &[]);

    // 2. Main with tasks (standard light + 1024x560 dark Classmate PC + 1280x720 dark)
    render_main("main_tasks.png", 900.0, 540.0, 1, &tasks);
    render_main("main_tasks_800x480.png", 800.0, 480.0, 1, &tasks);
    render_main("main_tasks_1024x560.png", 1024.0, 560.0, 2, &tasks);
    render_main("main_tasks_1280x720.png", 1280.0, 720.0, 2, &tasks);
    render_main("main_tasks_640x420.png", 640.0, 420.0, 1, &tasks);

    // 3. Confirm download
    {
        let window = ConfirmDownloadWindow::new().unwrap();
        window.set_theme_index(0);
        window.set_mono_font(format::mono_font().into());
        window.set_categories(category_combo_items());
        window.set_icon_kind(1);
        window.set_type_label("Archivo".into());
        window.set_url("https://releases.ubuntu.com/24.04/ubuntu-24.04.1-desktop-amd64.iso".into());
        window.set_filename("ubuntu-24.04.1-desktop-amd64.iso".into());
        window.set_folder("/home/user/Descargas".into());
        window.set_size_label("4.5 GiB".into());
        window.set_resumable_label("Sí".into());
        window.set_can_accept(true);
        window.show().unwrap();
        save_png(window.window(), &dir.join("confirm_download.png"));
        let _ = window.hide();
    }

    // 4. Progress dialog (with sparkline + 4 connections)
    {
        let task = sample_tasks()[0].clone();
        let samples = vec![
            1_200_000, 3_400_000, 6_800_000, 8_200_000, 9_900_000, 12_100_000, 11_400_000,
            13_600_000, 14_800_000, 14_200_000, 15_100_000, 14_200_000,
        ];
        let window = ProgressDialogWindow::new().unwrap();
        window.set_theme_index(0);
        window.set_mono_font(format::mono_font().into());
        update_progress_window(&window, &task, &samples);
        window.show().unwrap();
        save_png(window.window(), &dir.join("progress_dialog.png"));
        let _ = window.hide();
    }

    // 5. Settings dialog (General tab)
    {
        let window = SettingsDialogWindow::new().unwrap();
        window.set_theme_index(0);
        window.set_mono_font(format::mono_font().into());
        window.set_active_tab(0);
        window.set_mode_label("Estándar".into());
        window.show().unwrap();
        save_png(window.window(), &dir.join("settings_general.png"));
        let _ = window.hide();
    }

    // 6. Settings dialog (Browser tab)
    {
        let window = SettingsDialogWindow::new().unwrap();
        window.set_theme_index(0);
        window.set_mono_font(format::mono_font().into());
        window.set_active_tab(3);
        window
            .set_browser_status("Host nativo com.nexusdm.bridge registrado correctamente.".into());
        window.show().unwrap();
        save_png(window.window(), &dir.join("settings_browser.png"));
        let _ = window.hide();
    }

    // 7. Refresh link dialog
    {
        let window = RefreshLinkDialogWindow::new().unwrap();
        window.set_theme_index(0);
        window.set_mono_font(format::mono_font().into());
        window.set_task_name("archivo-expirado.zip".into());
        window.set_url("https://cdn.example.org/archivo-expirado.zip?token=nuevo".into());
        window.set_keeping_text("Se conservan 1.2 GiB ya descargados.".into());
        window.show().unwrap();
        save_png(window.window(), &dir.join("refresh_link.png"));
        let _ = window.hide();
    }

    // 8. Shutdown countdown dialog (30 s)
    {
        let window = ShutdownDialogWindow::new().unwrap();
        window.set_theme_index(0);
        window.set_action_label("Apagar equipo".into());
        window.set_seconds_left(28);
        window.set_progress(28.0 / 30.0);
        window.show().unwrap();
        save_png(window.window(), &dir.join("shutdown_dialog.png"));
        let _ = window.hide();
    }
}

fn main() {
    let started = Instant::now();
    let args: Vec<String> = std::env::args().collect();

    if args.iter().any(|a| a == "--portable") {
        std::env::set_var("NEXUSDM_PORTABLE", "1");
    }

    if let Some(pos) = args.iter().position(|a| a == "--smoke-test-screenshots") {
        let dir = args
            .get(pos + 1)
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("screenshots"));
        smoke_screenshots(dir);
        return;
    }

    let data_dir = paths::data_dir();
    let _instance = match acquire_single_instance_in(&data_dir) {
        Ok(guard) => guard,
        Err(LockError::AlreadyRunning { .. }) => {
            eprintln!("Nexus Download Manager ya está en ejecución.");
            return;
        }
        Err(err) => {
            eprintln!("Aviso de instancia única: {err}");
            return;
        }
    };

    let hw = auto_tune::detect();
    let is_low_end = hw.total_ram_mb <= 4096 || hw.cpu_threads <= 2;
    let poll_interval = if is_low_end {
        Duration::from_millis(250)
    } else {
        Duration::from_millis(16)
    };

    let app_settings = settings::load(&data_dir);
    if app_settings.start_with_system {
        let _ = nexusdm_core::process::set_autostart(true);
    }
    let theme_index = app_settings.theme.index();
    let system_scheme = theme_detect::detect_system_scheme();
    let speed_limit_index = model::speed_limit_index_from_bps(app_settings.global_speed_limit_bps);

    // Auto-register native messaging host (com.nexusdm.bridge) in background
    // so the browser extension reports "Conectado" out of the box.
    std::thread::spawn(|| {
        let _ = nexusdm_core::browser_hosts::install(false);
    });

    let events: Arc<Mutex<Vec<UiEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let worker_events = events.clone();
    let worker = worker::spawn(
        data_dir.clone(),
        Arc::new(move |event| {
            if let Ok(mut guard) = worker_events.lock() {
                guard.push(event);
            }
        }),
    );

    let _tray = maybe_init_tray();

    let ui = Rc::new(MainWindow::new().unwrap());
    ui.window().set_size(slint::LogicalSize::new(800.0, 480.0));
    let state: SharedState = Rc::new(RefCell::new(AppState {
        ui: ui.clone(),
        worker,
        data_dir,
        settings: app_settings,
        tasks: Vec::new(),
        speed_history: HashMap::new(),
        selected_id: String::new(),
        selected_category: "all".to_string(),
        search_query: String::new(),
        sort_column: "seq".to_string(),
        sort_desc: false,
        theme_index,
        system_scheme,
        speed_limit_index,
        connected: false,
        inline_error: String::new(),
        toast_text: String::new(),
        toast_kind: 3,
        last_clipboard: String::new(),
        confirm_window: None,
        confirm_request: None,
        progress_window: None,
        progress_task_id: None,
        settings_window: None,
        refresh_window: None,
        refresh_task_id: None,
        shutdown_window: None,
    }));

    refresh_main(&mut state.borrow_mut());

    // Toolbar callbacks
    {
        let state = state.clone();
        ui.on_add_url_requested(move || {
            open_confirm_window(&state, "", "", "");
        });
    }
    {
        let state = state.clone();
        ui.on_pause_selected(move || {
            let st = state.borrow();
            if !st.selected_id.is_empty() {
                st.worker
                    .send(worker::Command::Pause(st.selected_id.clone()));
            }
        });
    }
    {
        let state = state.clone();
        ui.on_resume_selected(move || {
            let st = state.borrow();
            if !st.selected_id.is_empty() {
                st.worker
                    .send(worker::Command::Resume(st.selected_id.clone()));
            }
        });
    }
    {
        let state = state.clone();
        ui.on_remove_selected(move || {
            let mut st = state.borrow_mut();
            if !st.selected_id.is_empty() {
                let id = st.selected_id.clone();
                st.worker.send(worker::Command::Remove {
                    id,
                    delete_file: false,
                });
                st.selected_id.clear();
                refresh_main(&mut st);
            }
        });
    }
    {
        let state = state.clone();
        ui.on_clear_completed(move || {
            state.borrow().worker.send(worker::Command::ClearCompleted);
        });
    }
    {
        let state = state.clone();
        ui.on_search_changed(move |text| {
            let mut st = state.borrow_mut();
            st.search_query = text.to_string();
            refresh_main(&mut st);
        });
    }
    {
        let state = state.clone();
        ui.on_speed_limit_changed(move |idx| {
            let mut st = state.borrow_mut();
            st.speed_limit_index = idx;
            let bps = model::speed_limit_bps_from_index(idx);
            st.settings.global_speed_limit_bps = bps;
            let _ = settings::save(&st.data_dir, &st.settings);
            st.worker.send(worker::Command::SetSpeedLimit(bps));
            show_toast(
                &mut st,
                if bps == 0 {
                    "Límite desactivado (Ilimitado)"
                } else {
                    "Límite de velocidad actualizado"
                },
                3,
            );
            refresh_main(&mut st);
        });
    }
    {
        let state = state.clone();
        ui.on_reconnect_requested(move || {
            state.borrow().worker.send(worker::Command::Reconnect);
        });
    }
    {
        let state = state.clone();
        ui.on_category_selected(move |key| {
            let mut st = state.borrow_mut();
            st.selected_category = key.to_string();
            refresh_main(&mut st);
        });
    }
    {
        let state = state.clone();
        ui.on_task_selected(move |id| {
            let mut st = state.borrow_mut();
            st.selected_id = id.to_string();
            refresh_main(&mut st);
        });
    }
    {
        let state = state.clone();
        ui.on_task_activated(move |id| {
            let mut st = state.borrow_mut();
            open_progress_window(&mut st, &id);
        });
    }
    {
        let state = state.clone();
        ui.on_sort_requested(move |column| {
            let mut st = state.borrow_mut();
            if column == st.sort_column {
                st.sort_desc = !st.sort_desc;
            } else {
                st.sort_column = column.to_string();
                st.sort_desc = false;
            }
            refresh_main(&mut st);
        });
    }
    {
        let state = state.clone();
        ui.on_row_action(move |action, id| {
            let mut st = state.borrow_mut();
            match action.as_str() {
                "pause" => st.worker.send(worker::Command::Pause(id.to_string())),
                "resume" => st.worker.send(worker::Command::Resume(id.to_string())),
                "retry" => st.worker.send(worker::Command::Retry(id.to_string())),
                "remove" => st.worker.send(worker::Command::Remove {
                    id: id.to_string(),
                    delete_file: false,
                }),
                "remove-file" => st.worker.send(worker::Command::Remove {
                    id: id.to_string(),
                    delete_file: true,
                }),
                "open-folder" => {
                    if let Some(task) = st.tasks.iter().find(|t| t.id == *id) {
                        open_in_os(Path::new(&task.dest_dir));
                    }
                }
                "open-file" => {
                    if let Some(task) = st.tasks.iter().find(|t| t.id == *id) {
                        open_in_os(&Path::new(&task.dest_dir).join(&task.filename));
                    }
                }
                "copy-url" => {
                    if let Some(task) = st.tasks.iter().find(|t| t.id == *id) {
                        let url = task.url.clone();
                        if copy_to_clipboard(&url) {
                            show_toast(&mut st, "Enlace copiado al portapapeles", 3);
                        } else {
                            show_toast(&mut st, "No se pudo acceder al portapapeles", 2);
                        }
                    }
                }
                "show-progress" => open_progress_window(&mut st, id.as_str()),
                "refresh-link" => {
                    if st.refresh_window.is_none() {
                        let window = Rc::new(RefreshLinkDialogWindow::new().unwrap());
                        window.set_theme_index(st.theme_index);
                        window.set_mono_font(format::mono_font().into());
                        let state_r = state.clone();
                        window.on_refresh_requested(move || {
                            let st = state_r.borrow();
                            if let (Some(w), Some(task_id)) =
                                (st.refresh_window.as_ref(), st.refresh_task_id.clone())
                            {
                                st.worker.send(worker::Command::RefreshSource {
                                    id: task_id,
                                    url: w.get_url().to_string(),
                                    cookies: Some(w.get_cookies().to_string())
                                        .filter(|v| !v.trim().is_empty()),
                                    headers: Some(w.get_headers().to_string())
                                        .filter(|v| !v.trim().is_empty()),
                                });
                                let _ = w.hide();
                            }
                        });
                        let state_c = state.clone();
                        window.on_cancel_requested(move || {
                            if let Some(w) = state_c.borrow_mut().refresh_window.take() {
                                let _ = w.hide();
                            }
                        });
                        st.refresh_window = Some(window);
                    }
                    st.refresh_task_id = Some(id.to_string());
                    if let Some(w) = st.refresh_window.as_ref() {
                        if let Some(task) = st.tasks.iter().find(|t| t.id == *id) {
                            w.set_task_name(
                                format::truncate_middle(&format::basename(&task.filename), 48)
                                    .into(),
                            );
                            w.set_url(task.url.clone().into());
                            w.set_keeping_text(
                                format!(
                                    "Se conservan {} descargados.",
                                    format_bytes(task.downloaded_bytes)
                                )
                                .into(),
                            );
                        }
                        let _ = w.show();
                    }
                }
                _ => {}
            }
            refresh_main(&mut st);
        });
    }

    // Settings dialog
    {
        let state = state.clone();
        ui.on_open_settings(move || {
            let mut st = state.borrow_mut();
            if st.settings_window.is_none() {
                let window = Rc::new(SettingsDialogWindow::new().unwrap());
                window.set_theme_index(st.theme_index);
                window.set_mono_font(format::mono_font().into());
                window.set_mode_label(if paths::is_portable() {
                    "Portátil".into()
                } else {
                    "Estándar".into()
                });
                window.set_default_dir(
                    st.settings
                        .default_dir
                        .clone()
                        .unwrap_or_else(|| paths::download_dir().to_string_lossy().to_string())
                        .into(),
                );
                window.set_confirm_browser(st.settings.confirm_browser_downloads);
                window.set_open_progress(st.settings.open_progress_automatically);
                window.set_launch_gui(st.settings.launch_gui_on_confirm);
                window.set_start_with_system(st.settings.start_with_system);
                window.set_monitor_clipboard(st.settings.monitor_clipboard);
                window.set_speed_limit_kib(
                    (st.settings.global_speed_limit_bps / 1024)
                        .to_string()
                        .into(),
                );
                window.set_max_concurrent(st.settings.max_concurrent_downloads.to_string().into());
                window.set_queue_done_index(st.settings.queue_done_action.index());
                window.set_daemon_host(st.settings.daemon_host.clone().into());
                window.set_daemon_port(st.settings.daemon_port.to_string().into());
                window.set_cat_video(st.settings.category_dir("video").unwrap_or("").into());
                window.set_cat_audio(st.settings.category_dir("audio").unwrap_or("").into());
                window
                    .set_cat_documento(st.settings.category_dir("documento").unwrap_or("").into());
                window.set_cat_comprimido(
                    st.settings.category_dir("comprimido").unwrap_or("").into(),
                );
                window.set_cat_programa(st.settings.category_dir("programa").unwrap_or("").into());
                window.set_cat_imagen(st.settings.category_dir("imagen").unwrap_or("").into());
                window.set_cat_torrent(st.settings.category_dir("torrent").unwrap_or("").into());
                window.set_cat_otros(st.settings.category_dir("otros").unwrap_or("").into());

                let state_bd = state.clone();
                window.on_browse_default(move || {
                    let cur = state_bd
                        .borrow()
                        .settings_window
                        .as_ref()
                        .map(|w| w.get_default_dir().to_string())
                        .unwrap_or_default();
                    if let Some(picked) = pick_folder(&cur) {
                        if let Some(w) = state_bd.borrow().settings_window.as_ref() {
                            w.set_default_dir(picked.into());
                        }
                    }
                });

                let state_bc = state.clone();
                window.on_browse_category(move |cat| {
                    if let Some(picked) = pick_folder("") {
                        if let Some(w) = state_bc.borrow().settings_window.as_ref() {
                            match cat.as_str() {
                                "video" => w.set_cat_video(picked.into()),
                                "audio" => w.set_cat_audio(picked.into()),
                                "documento" => w.set_cat_documento(picked.into()),
                                "comprimido" => w.set_cat_comprimido(picked.into()),
                                "programa" => w.set_cat_programa(picked.into()),
                                "imagen" => w.set_cat_imagen(picked.into()),
                                "torrent" => w.set_cat_torrent(picked.into()),
                                _ => w.set_cat_otros(picked.into()),
                            }
                        }
                    }
                });

                let state_reg = state.clone();
                window.on_register_browsers(move || {
                    let st = state_reg.borrow();
                    if let Some(w) = st.settings_window.as_ref() {
                        match nexusdm_core::browser_hosts::install(false) {
                            Ok(report) => w.set_browser_status(
                                format!(
                                    "Navegadores actualizados ({} manifiestos).",
                                    report.entries.len()
                                )
                                .into(),
                            ),
                            Err(err) => w.set_browser_status(err.to_string().into()),
                        }
                    }
                });

                let state_cid = state.clone();
                window.on_copy_chromium_id(move || {
                    let _ = copy_to_clipboard(settings::CHROMIUM_EXTENSION_ID);
                    show_toast(&mut state_cid.borrow_mut(), "ID Chromium copiado", 3);
                    refresh_main(&mut state_cid.borrow_mut());
                });

                let state_fid = state.clone();
                window.on_copy_firefox_id(move || {
                    let _ = copy_to_clipboard(settings::FIREFOX_GECKO_ID);
                    show_toast(&mut state_fid.borrow_mut(), "ID Firefox copiado", 3);
                    refresh_main(&mut state_fid.borrow_mut());
                });

                let state_comp = state.clone();
                window.on_check_components(move || {
                    let st = state_comp.borrow();
                    if let Some(w) = st.settings_window.as_ref() {
                        w.set_scanning_components(true);
                    }
                    st.worker.send(worker::Command::Sidecars);
                });

                let state_save = state.clone();
                window.on_save_requested(move || {
                    let mut st = state_save.borrow_mut();
                    let Some(w) = st.settings_window.take() else {
                        return;
                    };
                    st.settings.theme = settings::ThemePreference::from_index(w.get_theme_index());
                    st.settings.default_dir =
                        Some(w.get_default_dir().to_string()).filter(|s| !s.trim().is_empty());
                    st.settings.confirm_browser_downloads = w.get_confirm_browser();
                    st.settings.open_progress_automatically = w.get_open_progress();
                    st.settings.launch_gui_on_confirm = w.get_launch_gui();
                    st.settings.start_with_system = w.get_start_with_system();
                    for (cat, val) in [
                        ("video", w.get_cat_video().to_string()),
                        ("audio", w.get_cat_audio().to_string()),
                        ("documento", w.get_cat_documento().to_string()),
                        ("comprimido", w.get_cat_comprimido().to_string()),
                        ("programa", w.get_cat_programa().to_string()),
                        ("imagen", w.get_cat_imagen().to_string()),
                        ("torrent", w.get_cat_torrent().to_string()),
                        ("otros", w.get_cat_otros().to_string()),
                    ] {
                        st.settings.set_category_dir(cat, Some(val.as_str()));
                    }
                    st.settings.monitor_clipboard = w.get_monitor_clipboard();
                    if let Ok(kib) = w.get_speed_limit_kib().trim().parse::<u64>() {
                        let bps = kib.saturating_mul(1024);
                        st.settings.global_speed_limit_bps = bps;
                        st.speed_limit_index = model::speed_limit_index_from_bps(bps);
                        st.worker.send(worker::Command::SetSpeedLimit(bps));
                    }
                    if let Ok(max_c) = w.get_max_concurrent().trim().parse::<usize>() {
                        st.settings.max_concurrent_downloads = max_c.clamp(1, 16);
                    }
                    st.settings.queue_done_action =
                        settings::QueueDoneAction::from_index(w.get_queue_done_index());
                    st.settings.daemon_host = w.get_daemon_host().to_string();
                    if let Ok(port) = w.get_daemon_port().trim().parse::<u16>() {
                        st.settings.daemon_port = port;
                    }
                    st.theme_index = st.settings.theme.index();
                    let _ = settings::save(&st.data_dir, &st.settings);
                    let _ = nexusdm_core::process::set_autostart(st.settings.start_with_system);
                    st.worker.send(worker::Command::QueueConfigure {
                        max_concurrent: st.settings.max_concurrent_downloads,
                        done_action: st.settings.queue_done_action.as_str().to_string(),
                    });
                    let _ = w.hide();
                    show_toast(&mut st, "Opciones guardadas", 3);
                    refresh_main(&mut st);
                });

                let state_cancel = state.clone();
                window.on_cancel_requested(move || {
                    if let Some(w) = state_cancel.borrow_mut().settings_window.take() {
                        let _ = w.hide();
                    }
                });

                st.settings_window = Some(window);
            }
            if let Some(window) = st.settings_window.as_ref() {
                let _ = window.show();
            }
        });
    }

    // Event polling timer. Progress snapshots are applied at most every 250 ms
    // so software rendering stays light; other events (confirmations, errors,
    // task added) are handled right away.
    let timer_state = state.clone();
    let timer_events = events.clone();
    let poll_timer = slint::Timer::default();
    let mut pending_progress: Option<UiEvent> = None;
    let mut last_progress_apply = Instant::now() - PROGRESS_REFRESH_INTERVAL;
    poll_timer.start(slint::TimerMode::Repeated, poll_interval, move || {
        let drained: Vec<UiEvent> = {
            let Ok(mut guard) = timer_events.lock() else {
                return;
            };
            std::mem::take(&mut *guard)
        };
        let mut to_apply: Vec<UiEvent> = Vec::with_capacity(drained.len());
        for event in drained {
            match event {
                UiEvent::Tasks { .. } => pending_progress = Some(event),
                other => to_apply.push(other),
            }
        }
        if pending_progress.is_some() && last_progress_apply.elapsed() >= PROGRESS_REFRESH_INTERVAL
        {
            if let Some(event) = pending_progress.take() {
                to_apply.push(event);
            }
            last_progress_apply = Instant::now();
        }
        if !to_apply.is_empty() {
            for event in to_apply {
                apply_event(&timer_state, event);
            }
            let mut st = timer_state.borrow_mut();
            refresh_main(&mut st);
            if let (Some(task_id), Some(window)) =
                (st.progress_task_id.clone(), st.progress_window.as_ref())
            {
                if let Some(task) = st.tasks.iter().find(|t| t.id == task_id).cloned() {
                    let samples: Vec<u64> = st
                        .speed_history
                        .get(&task_id)
                        .map(|d| d.iter().copied().collect())
                        .unwrap_or_default();
                    update_progress_window(window, &task, &samples);
                }
            }
        }
    });

    // Optional discreet clipboard monitor (only reacts when toggled on in Settings)
    let clip_state = state.clone();
    let clip_timer = slint::Timer::default();
    clip_timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(1200),
        move || {
            let enabled = clip_state.borrow().settings.monitor_clipboard;
            if !enabled {
                return;
            }
            let Ok(mut cb) = arboard::Clipboard::new() else {
                return;
            };
            let Ok(text) = cb.get_text() else {
                return;
            };
            let changed = {
                let mut st = clip_state.borrow_mut();
                if text == st.last_clipboard {
                    false
                } else {
                    st.last_clipboard = text.clone();
                    looks_like_downloadable_url(&text)
                }
            };
            if changed {
                open_confirm_window(&clip_state, text.trim(), "", "");
            }
        },
    );

    if std::env::var_os("NEXUSDM_STARTUP_TRACE").is_some() {
        slint::Timer::single_shot(Duration::from_millis(40), move || {
            eprintln!("nexusdm-gui startup_ms={}", started.elapsed().as_millis());
        });
    }

    if let Err(err) = ui.run() {
        eprintln!("nexusdm-gui: error de interfaz: {err}");
        std::process::exit(1);
    }
}
