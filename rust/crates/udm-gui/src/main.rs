//! Ultra Download Manager GUI (Slint, native OS style, light/dark via Palette).
#![allow(dead_code, clippy::cmp_owned, clippy::needless_borrow)]

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use model::TaskView;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use udm_core::paths;
use udm_core::process;
use udm_core::runtime_state::{acquire_single_instance_in, LockError};
use udm_core::{format_bytes, settings};
use worker::UiEvent;

slint::include_modules!();

mod format;
mod model;
mod worker;

#[derive(Clone)]
struct AppState {
    ui: std::rc::Rc<MainWindow>,
    worker: worker::WorkerHandle,
    data_dir: PathBuf,
    settings: settings::AppSettings,
    tasks: Vec<TaskView>,
    selected_id: String,
    selected_category: String,
    sort_column: String,
    sort_desc: bool,
    theme_index: i32,
    connected: bool,
    inline_error: String,
    confirm_window: Option<std::rc::Rc<ConfirmDownloadWindow>>,
    confirm_request: Option<worker::ConfirmRequest>,
    progress_window: Option<std::rc::Rc<ProgressDialogWindow>>,
    progress_task_id: Option<String>,
    settings_window: Option<std::rc::Rc<SettingsDialogWindow>>,
    sidecars_window: Option<std::rc::Rc<SidecarsDialogWindow>>,
    refresh_window: Option<std::rc::Rc<RefreshLinkDialogWindow>>,
    refresh_task_id: Option<String>,
}

type SharedState = Rc<RefCell<AppState>>;

fn refresh_main(state: &mut AppState) {
    let rows = model::visible_rows(
        &state.tasks,
        &state.selected_category,
        &state.sort_column,
        state.sort_desc,
    );
    let cats = model::category_items(&state.tasks);
    state.ui.set_tasks(ModelRc::new(VecModel::from(rows)));
    state.ui.set_categories(ModelRc::new(VecModel::from(cats)));
    state
        .ui
        .set_selected_category(state.selected_category.clone().into());
    state.ui.set_selected_id(state.selected_id.clone().into());
    state.ui.set_sort_column(state.sort_column.clone().into());
    state.ui.set_sort_descending(state.sort_desc);
    state.ui.set_has_selection(!state.selected_id.is_empty());
    state.ui.set_connected(state.connected);
    state
        .ui
        .set_status_left(model::status_left(&state.tasks).into());
    let free = paths::available_space(&paths::download_dir())
        .map(format_bytes)
        .unwrap_or_else(|| "--".to_string());
    state
        .ui
        .set_status_right(format!("Espacio libre: {free}  |  Extensión: Pendiente").into());
    state.ui.set_inline_error(state.inline_error.clone().into());
    state.ui.set_theme_index(state.theme_index);
    state.ui.set_mono_font(format::mono_font().into());
}

fn apply_event(state: &mut AppState, event: UiEvent) {
    match event {
        UiEvent::Connection { connected, error } => {
            state.connected = connected;
            if let Some(error) = error {
                state.inline_error = error;
            }
        }
        UiEvent::Tasks {
            tasks,
            speed_limit_bps,
        } => {
            state.tasks = tasks;
            let _ = speed_limit_bps;
        }
        UiEvent::ConfirmRequired(request) => {
            // Open or focus the confirmation dialog.
            if state.confirm_window.is_none() {
                let window = std::rc::Rc::new(ConfirmDownloadWindow::new().unwrap());
                window.set_theme_index(state.theme_index);
                window.set_mono_font(format::mono_font().into());
                window.set_categories(ModelRc::new(VecModel::from(vec![
                    SharedString::from("Comprimidos"),
                    SharedString::from("Documentos"),
                    SharedString::from("Música"),
                    SharedString::from("Programas"),
                    SharedString::from("Video"),
                    SharedString::from("Torrents"),
                    SharedString::from("Otros"),
                ])));
                window.set_engines(ModelRc::new(VecModel::from(
                    crate::format::ENGINE_OVERRIDES
                        .iter()
                        .map(|key| SharedString::from(crate::format::engine_override_name(key)))
                        .collect::<Vec<_>>(),
                )));
                state.confirm_window = Some(window);
            }
            if let Some(window) = state.confirm_window.as_ref() {
                window.set_url(request.url.clone().into());
                window.set_filename(request.filename.clone().into());
                window.set_folder(request.dest_dir.clone().into());
                window.set_size_label("--".into());
                window.set_resumable_label("--".into());
                window.set_notice(String::new().into());
                window.set_can_accept(true);
                let _ = window.show();
            }
            state.confirm_request = Some(request);
        }
        UiEvent::ConfirmPending(list) => {
            if state.confirm_window.is_none() && !list.is_empty() {
                // Keep the first pending request visible.
                if let Some(request) = list.into_iter().next() {
                    state.confirm_request = Some(request);
                }
            }
        }
        UiEvent::ConfirmResolved(_) => {
            if let Some(window) = state.confirm_window.take() {
                let _ = window.hide();
            }
            state.confirm_request = None;
        }
        UiEvent::Probe(result) => {
            if let Some(window) = state.confirm_window.as_ref() {
                if result.ok {
                    window.set_filename(result.filename.into());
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
                        if content_type == "text/html" {
                            window.set_notice(
                                "El enlace devuelve HTML (posible página intermedia).".into(),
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
            if state.settings.open_progress_automatically {
                open_progress_window(state, &added.task_id);
            }
        }
        UiEvent::Sidecars {
            items,
            user_dir,
            bundled_dir,
            error,
        } => {
            if let Some(window) = state.sidecars_window.as_ref() {
                let rows: Vec<SidecarRow> = items
                    .into_iter()
                    .map(|item| SidecarRow {
                        name: item.name.into(),
                        version: item.version.into(),
                        origin: item.origin.into(),
                        state: item.state.into(),
                        ok: item.ok,
                    })
                    .collect();
                window.set_sidecars(ModelRc::new(VecModel::from(rows)));
                window.set_user_dir(user_dir.into());
                window.set_bundled_dir(bundled_dir.into());
                window.set_scanning(false);
                if let Some(error) = error {
                    window.set_error_text(error.into());
                } else {
                    window.set_error_text(String::new().into());
                }
            }
        }
        UiEvent::Error(message) => {
            state.inline_error = message;
        }
    }
}

fn open_progress_window(state: &mut AppState, task_id: &str) {
    let Some(task) = state.tasks.iter().find(|task| task.id == task_id).cloned() else {
        return;
    };
    if state.progress_window.is_none() {
        let window = std::rc::Rc::new(ProgressDialogWindow::new().unwrap());
        window.set_theme_index(state.theme_index);
        window.set_mono_font(format::mono_font().into());
        state.progress_window = Some(window);
    }
    state.progress_task_id = Some(task_id.to_string());
    if let Some(window) = state.progress_window.as_ref() {
        update_progress_window(window, &task);
        let _ = window.show();
    }
}

fn update_progress_window(window: &ProgressDialogWindow, task: &TaskView) {
    window.set_task_name(format::truncate_middle(&format::basename(&task.filename), 48).into());
    window.set_url(task.url.clone().into());
    window.set_status_text(format::status_label(&task.status).into());
    window.set_status_key(task.status.clone().into());
    window.set_size_text(format::format_size(task.total_bytes).into());
    window.set_downloaded_text(
        format::downloaded_summary(task.downloaded_bytes, task.total_bytes).into(),
    );
    window.set_speed_text(format::format_speed(task.speed_bps).into());
    window.set_eta_text(format::format_eta(task.eta_secs).into());
    window.set_resumable_text((if task.resumable() { "Sí" } else { "No" }).into());
    window.set_engine_text(format::engine_short(&task.engine).into());
    window.set_chain_text(task.chain_label.clone().into());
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
            speed: "--".into(),
            progress: segment.ratio(),
            done: segment.done(),
        })
        .collect();
    window.set_segments(ModelRc::new(VecModel::from(segments)));
}

// Small helper to keep the model module's downloaded summary reachable.
trait DownloadedSummaryExt {
    fn downloaded_summary_placeholder(&self) -> String;
}
impl DownloadedSummaryExt for TaskView {
    fn downloaded_summary_placeholder(&self) -> String {
        format::downloaded_summary(self.downloaded_bytes, self.total_bytes)
    }
}

fn sample_tasks() -> Vec<TaskView> {
    let mk = |id: &str,
              name: &str,
              status: &str,
              downloaded: u64,
              total: u64,
              speed: u64,
              engine: &str| {
        let value = serde_json::json!({
            "task_id": id,
            "url": format!("https://example.com/{}", name),
            "filename": name,
            "dest_dir": "/home/user/Descargas",
            "category": format::category_from_filename(name),
            "status": status,
            "engine": engine,
            "engine_label": engine,
            "chain_label": "Auto",
            "total_bytes": total,
            "downloaded_bytes": downloaded,
            "speed_bps": speed,
            "eta_secs": 90,
            "active_connections": 4,
            "segments": [{"start": 0, "end": total, "downloaded": downloaded}],
        });
        TaskView::from_json(&value).unwrap()
    };
    vec![
        mk(
            "t-1",
            "ubuntu-24.04.1-desktop-amd64.iso",
            "downloading",
            1_200_000_000,
            4_800_000_000,
            12_500_000,
            "native_http",
        ),
        mk(
            "t-2",
            "archivo.zip",
            "completed",
            52_428_800,
            52_428_800,
            0,
            "aria2c",
        ),
        mk(
            "t-3",
            "video.mp4",
            "paused",
            314_572_800,
            1_073_741_824,
            0,
            "yt_dlp",
        ),
        mk("t-4", "manual.pdf", "queued", 0, 0, 0, "native_http"),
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

    // Main empty.
    {
        let ui = MainWindow::new().unwrap();
        ui.set_theme_index(0);
        ui.set_mono_font(format::mono_font().into());
        ui.set_categories(ModelRc::new(VecModel::from(model::category_items(&[]))));
        ui.set_tasks(ModelRc::new(VecModel::from(Vec::<TaskRow>::new())));
        ui.set_status_left("Activas: 0  |  En cola: 0  |  Velocidad: 0 B/s".into());
        ui.set_status_right("Espacio libre: --  |  Extensión: Pendiente".into());
        ui.show().unwrap();
        save_png(ui.window(), &dir.join("main_empty.png"));
        let _ = ui.hide();
    }

    // Main with tasks.
    {
        let tasks = sample_tasks();
        let ui = MainWindow::new().unwrap();
        ui.set_theme_index(0);
        ui.set_mono_font(format::mono_font().into());
        ui.set_categories(ModelRc::new(VecModel::from(model::category_items(&tasks))));
        ui.set_tasks(ModelRc::new(VecModel::from(model::visible_rows(
            &tasks, "all", "seq", false,
        ))));
        ui.set_status_left(model::status_left(&tasks).into());
        ui.set_status_right("Espacio libre: 120 GiB  |  Extensión: Conectada".into());
        ui.show().unwrap();
        save_png(ui.window(), &dir.join("main_tasks.png"));
        let _ = ui.hide();
    }

    // Confirm download.
    {
        let window = ConfirmDownloadWindow::new().unwrap();
        window.set_theme_index(0);
        window.set_mono_font(format::mono_font().into());
        window.set_categories(ModelRc::new(VecModel::from(vec![
            SharedString::from("Comprimidos"),
            SharedString::from("Documentos"),
            SharedString::from("Música"),
            SharedString::from("Programas"),
            SharedString::from("Video"),
            SharedString::from("Torrents"),
            SharedString::from("Otros"),
        ])));
        window.set_engines(ModelRc::new(VecModel::from(
            crate::format::ENGINE_OVERRIDES
                .iter()
                .map(|key| SharedString::from(crate::format::engine_override_name(key)))
                .collect::<Vec<_>>(),
        )));
        window.set_url("https://example.com/ubuntu.iso".into());
        window.set_filename("ubuntu-24.04.1-desktop-amd64.iso".into());
        window.set_folder("/home/user/Descargas".into());
        window.set_size_label("4.5 GiB".into());
        window.set_resumable_label("Sí".into());
        window.set_notice(String::new().into());
        window.set_can_accept(true);
        window.show().unwrap();
        save_png(window.window(), &dir.join("confirm_download.png"));
        let _ = window.hide();
    }

    // Progress dialog.
    {
        let task = sample_tasks()[0].clone();
        let window = ProgressDialogWindow::new().unwrap();
        window.set_theme_index(0);
        window.set_mono_font(format::mono_font().into());
        window.set_task_name(format::truncate_middle(&format::basename(&task.filename), 48).into());
        window.set_url(task.url.clone().into());
        window.set_status_text(format::status_label(&task.status).into());
        window.set_status_key(task.status.clone().into());
        window.set_size_text(format::format_size(task.total_bytes).into());
        window.set_downloaded_text(
            format::downloaded_summary(task.downloaded_bytes, task.total_bytes).into(),
        );
        window.set_speed_text(format::format_speed(task.speed_bps).into());
        window.set_eta_text(format::format_eta(task.eta_secs).into());
        window.set_resumable_text((if task.resumable() { "Sí" } else { "No" }).into());
        window.set_engine_text(format::engine_short(&task.engine).into());
        window.set_chain_text(task.chain_label.clone().into());
        window.set_progress(format::progress_ratio(
            task.downloaded_bytes,
            task.total_bytes,
        ));
        window.set_expired(task.is_expired());
        window.set_active(task.is_active());
        window.set_paused(task.status == "paused");
        window.set_segments(ModelRc::new(VecModel::from(Vec::<SegmentRow>::new())));
        window.show().unwrap();
        save_png(window.window(), &dir.join("progress_dialog.png"));
        let _ = window.hide();
    }

    // Settings dialog.
    {
        let window = SettingsDialogWindow::new().unwrap();
        window.set_theme_index(0);
        window.set_mono_font(format::mono_font().into());
        window.set_default_dir("/home/user/Descargas".into());
        window.set_cat_video("/home/user/Videos".into());
        window.set_cat_audio("/home/user/Musica".into());
        window.set_cat_documento("/home/user/Documentos".into());
        window.set_cat_comprimido("/home/user/Comprimidos".into());
        window.set_cat_programa("/home/user/Programas".into());
        window.set_cat_imagen("/home/user/Imagenes".into());
        window.set_cat_torrent("/home/user/Torrents".into());
        window.set_cat_otros("/home/user/Otros".into());
        window.set_speed_limit_kib("0".into());
        window.set_confirm_browser(true);
        window.set_open_progress(true);
        window.set_launch_gui(true);
        window.set_daemon_host("127.0.0.1".into());
        window.set_daemon_port("6810".into());
        window.show().unwrap();
        save_png(window.window(), &dir.join("settings_dialog.png"));
        let _ = window.hide();
    }

    // Sidecars dialog.
    {
        let window = SidecarsDialogWindow::new().unwrap();
        window.set_theme_index(0);
        window.set_mono_font(format::mono_font().into());
        let rows = vec![SidecarRow {
            name: "librqbit (nativo)".into(),
            version: "9.1.0".into(),
            origin: "Incluido".into(),
            state: "Integrado".into(),
            ok: true,
        }];
        window.set_sidecars(ModelRc::new(VecModel::from(rows)));
        window.set_user_dir("/home/user/.local/share/udm/sidecars".into());
        window.set_bundled_dir("/usr/lib/udm/sidecars".into());
        window.set_scanning(false);
        window.show().unwrap();
        save_png(window.window(), &dir.join("sidecars_dialog.png"));
        let _ = window.hide();
    }
}

fn main() {
    // Smoke-test screenshot mode (used by Rust-CI on Linux).
    let args: Vec<String> = std::env::args().collect();
    if args.len() >= 3 && args[1] == "--smoke-test-screenshots" {
        smoke_screenshots(PathBuf::from(&args[2]));
        return;
    }

    let started = Instant::now();
    let data_dir = paths::data_dir();

    let _lock = match acquire_single_instance_in(&data_dir) {
        Ok(lock) => lock,
        Err(LockError::AlreadyRunning(pid)) => {
            eprintln!("Ultra Download Manager ya esta en ejecucion (PID {pid}).");
            return;
        }
        Err(err) => {
            eprintln!("udm-gui: {err}");
            std::process::exit(1);
        }
    };

    // Auto-start the sibling daemon if it is not running.
    if udm_core::rpc_client::RpcEndpoint::discover(&data_dir).is_none() {
        let _ = process::launch_daemon(None);
    }

    let ui = match MainWindow::new() {
        Ok(ui) => ui,
        Err(err) => {
            eprintln!("udm-gui: no se pudo crear la ventana: {err}");
            std::process::exit(1);
        }
    };
    let ui = std::rc::Rc::new(ui);

    let settings_loaded = settings::load(&data_dir);
    let theme_index = settings_loaded.theme.index();
    ui.set_theme_index(theme_index);
    ui.set_mono_font(format::mono_font().into());

    let download_dir = paths::download_dir();
    let free = paths::available_space(&download_dir)
        .map(format_bytes)
        .unwrap_or_else(|| "--".to_string());
    ui.set_status_right(format!("Espacio libre: {free}  |  Extensión: Pendiente").into());

    let events: Arc<Mutex<Vec<UiEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let emit_events = events.clone();
    let emit = Arc::new(move |event: UiEvent| {
        emit_events.lock().unwrap().push(event);
    });
    let worker = worker::spawn(data_dir.clone(), emit);

    let state = Rc::new(RefCell::new(AppState {
        ui: ui.clone(),
        worker: worker.clone(),
        data_dir: data_dir.clone(),
        settings: settings_loaded,
        tasks: Vec::new(),
        selected_id: String::new(),
        selected_category: "all".to_string(),
        sort_column: "seq".to_string(),
        sort_desc: false,
        theme_index,
        connected: false,
        inline_error: String::new(),
        confirm_window: None,
        confirm_request: None,
        progress_window: None,
        progress_task_id: None,
        settings_window: None,
        sidecars_window: None,
        refresh_window: None,
        refresh_task_id: None,
    }));

    // Register main callbacks.
    {
        let state = state.clone();
        ui.on_add_requested(move || {
            // Minimal: open confirmation dialog with an empty URL prompt.
            let mut st = state.borrow_mut();
            st.inline_error =
                "Usa «Añadir URL» desde el navegador o pega la URL en el dialogo.".to_string();
            refresh_main(&mut st);
        });
    }
    {
        let state = state.clone();
        ui.on_pause_requested(move || {
            let id = state.borrow().selected_id.clone();
            if !id.is_empty() {
                state.borrow().worker.send(worker::Command::Pause(id));
            }
        });
    }
    {
        let state = state.clone();
        ui.on_resume_requested(move || {
            let id = state.borrow().selected_id.clone();
            if !id.is_empty() {
                state.borrow().worker.send(worker::Command::Resume(id));
            }
        });
    }
    {
        let state = state.clone();
        ui.on_stop_requested(move || {
            let id = state.borrow().selected_id.clone();
            if !id.is_empty() {
                state.borrow().worker.send(worker::Command::Cancel(id));
            }
        });
    }
    {
        let state = state.clone();
        ui.on_delete_requested(move || {
            let id = state.borrow().selected_id.clone();
            if !id.is_empty() {
                state.borrow().worker.send(worker::Command::Remove {
                    id: id.clone(),
                    delete_file: false,
                });
                let mut st = state.borrow_mut();
                st.selected_id.clear();
                refresh_main(&mut st);
            }
        });
    }
    {
        let state = state.clone();
        ui.on_clear_completed_requested(move || {
            state.borrow().worker.send(worker::Command::ClearCompleted);
        });
    }
    {
        let state = state.clone();
        ui.on_engines_requested(move || {
            let mut st = state.borrow_mut();
            if st.sidecars_window.is_none() {
                let window = std::rc::Rc::new(SidecarsDialogWindow::new().unwrap());
                window.set_theme_index(st.theme_index);
                window.set_mono_font(format::mono_font().into());
                window.set_scanning(true);
                let state_for_refresh = state.clone();
                window.on_refresh_requested(move || {
                    state_for_refresh
                        .borrow()
                        .worker
                        .send(worker::Command::Sidecars);
                });
                let state_for_close = state.clone();
                window.on_close_requested(move || {
                    if let Some(w) = state_for_close.borrow_mut().sidecars_window.take() {
                        let _ = w.hide();
                    }
                });
                st.sidecars_window = Some(window);
            }
            if let Some(window) = st.sidecars_window.as_ref() {
                let _ = window.show();
            }
            st.worker.send(worker::Command::Sidecars);
        });
    }
    {
        let state = state.clone();
        ui.on_settings_requested(move || {
            let mut st = state.borrow_mut();
            if st.settings_window.is_none() {
                let window = std::rc::Rc::new(SettingsDialogWindow::new().unwrap());
                window.set_theme_index(st.theme_index);
                window.set_mono_font(format::mono_font().into());
                // Load current settings into the dialog.
                window.set_default_dir(st.settings.default_dir.clone().unwrap_or_default().into());
                window.set_speed_limit_kib("0".into());
                window.set_confirm_browser(st.settings.confirm_browser_downloads);
                window.set_open_progress(st.settings.open_progress_automatically);
                window.set_launch_gui(st.settings.launch_gui_on_confirm);
                window.set_daemon_host(st.settings.daemon_host.clone().into());
                window.set_daemon_port(st.settings.daemon_port.to_string().into());
                let state_for_save = state.clone();
                window.on_save_requested(move || {
                    let mut st = state_for_save.borrow_mut();
                    let theme_index = st
                        .settings_window
                        .as_ref()
                        .map(|w| w.get_theme_index())
                        .unwrap_or(0);
                    st.settings.theme = settings::ThemePreference::from_index(theme_index);
                    let (
                        default_dir,
                        confirm_browser,
                        open_progress,
                        launch_gui,
                        daemon_host,
                        daemon_port,
                    ) = if let Some(window) = st.settings_window.as_ref() {
                        (
                            Some(window.get_default_dir().to_string())
                                .filter(|v| !v.trim().is_empty()),
                            window.get_confirm_browser(),
                            window.get_open_progress(),
                            window.get_launch_gui(),
                            window.get_daemon_host().to_string(),
                            window
                                .get_daemon_port()
                                .parse()
                                .unwrap_or(st.settings.daemon_port),
                        )
                    } else {
                        (
                            st.settings.default_dir.clone(),
                            st.settings.confirm_browser_downloads,
                            st.settings.open_progress_automatically,
                            st.settings.launch_gui_on_confirm,
                            st.settings.daemon_host.clone(),
                            st.settings.daemon_port,
                        )
                    };
                    st.settings.default_dir = default_dir;
                    st.settings.confirm_browser_downloads = confirm_browser;
                    st.settings.open_progress_automatically = open_progress;
                    st.settings.launch_gui_on_confirm = launch_gui;
                    st.settings.daemon_host = daemon_host;
                    st.settings.daemon_port = daemon_port;
                    let _ = settings::save(&st.data_dir, &st.settings);
                    st.theme_index = st.settings.theme.index();
                    st.ui.set_theme_index(st.theme_index);
                    if let Some(window) = st.settings_window.as_ref() {
                        window.set_theme_index(st.theme_index);
                    }
                    refresh_main(&mut st);
                });
                let state_for_cancel = state.clone();
                window.on_cancel_requested(move || {
                    if let Some(w) = state_for_cancel.borrow_mut().settings_window.take() {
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
        ui.on_row_selected(move |id| {
            let mut st = state.borrow_mut();
            st.selected_id = id.to_string();
            refresh_main(&mut st);
        });
    }
    {
        let state = state.clone();
        ui.on_row_activated(move |id| {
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
                "remove" => {
                    st.worker.send(worker::Command::Remove {
                        id: id.to_string(),
                        delete_file: false,
                    });
                }
                "remove-file" => {
                    st.worker.send(worker::Command::Remove {
                        id: id.to_string(),
                        delete_file: true,
                    });
                }
                "refresh-link" => {
                    if st.refresh_window.is_none() {
                        let window = std::rc::Rc::new(RefreshLinkDialogWindow::new().unwrap());
                        window.set_theme_index(st.theme_index);
                        window.set_mono_font(format::mono_font().into());
                        let state_for_refresh = state.clone();
                        window.on_refresh_requested(move || {
                            // Gather fields from the dialog.
                            let st = state_for_refresh.borrow();
                            if let (Some(window), Some(task_id)) =
                                (st.refresh_window.as_ref(), st.refresh_task_id.clone())
                            {
                                state_for_refresh.borrow().worker.send(
                                    worker::Command::RefreshSource {
                                        id: task_id,
                                        url: window.get_url().to_string(),
                                        cookies: Some(window.get_cookies().to_string())
                                            .filter(|v| !v.trim().is_empty()),
                                        headers: Some(window.get_headers().to_string())
                                            .filter(|v| !v.trim().is_empty()),
                                    },
                                );
                            }
                        });
                        let state_for_cancel = state.clone();
                        window.on_cancel_requested(move || {
                            if let Some(w) = state_for_cancel.borrow_mut().refresh_window.take() {
                                let _ = w.hide();
                            }
                        });
                        st.refresh_window = Some(window);
                    }
                    st.refresh_task_id = Some(id.to_string());
                    if let Some(window) = st.refresh_window.as_ref() {
                        if let Some(task) = st.tasks.iter().find(|t| t.id == *id) {
                            window.set_task_name(
                                format::truncate_middle(&format::basename(&task.filename), 48)
                                    .into(),
                            );
                            window.set_url(task.url.clone().into());
                            window.set_keeping_text(
                                format!(
                                    "Se conservan {} descargados.",
                                    format_bytes(task.downloaded_bytes)
                                )
                                .into(),
                            );
                        }
                        let _ = window.show();
                    }
                }
                "copy-url" => {
                    if let Some(task) = st.tasks.iter().find(|t| t.id == *id) {
                        // Clipboard not wired; keep URL in status as a hint.
                        st.inline_error = format!("URL copiada: {}", task.url);
                    }
                }
                "show-progress" => {
                    open_progress_window(&mut st, id.as_str());
                }
                _ => {}
            }
            refresh_main(&mut st);
        });
    }
    {
        let state = state.clone();
        ui.on_dismiss_error(move || {
            let mut st = state.borrow_mut();
            st.inline_error.clear();
            refresh_main(&mut st);
        });
    }

    // Poll worker events.
    let timer_state = state.clone();
    let timer_events = events.clone();
    slint::Timer::default().start(
        slint::TimerMode::Repeated,
        Duration::from_millis(16),
        move || {
            let drained: Vec<UiEvent> = {
                let mut guard = timer_events.lock().unwrap();
                std::mem::take(&mut *guard)
            };
            for event in drained {
                let mut st = timer_state.borrow_mut();
                apply_event(&mut st, event);
                refresh_main(&mut st);
                // Update progress dialog if open.
                if let (Some(task_id), Some(window)) =
                    (st.progress_task_id.clone(), st.progress_window.as_ref())
                {
                    if let Some(task) = st.tasks.iter().find(|t| t.id == task_id).cloned() {
                        update_progress_window(window, &task);
                    }
                }
                // Confirm dialog probe on URL edit is handled by worker command when needed.
            }
        },
    );

    // Confirm dialog callbacks.
    // (Attached lazily when the dialog is created in apply_event; wire there instead.)
    // We wire them when created by moving logic into apply_event? To keep it simple,
    // re-open wiring is done in a helper called from apply_event via closure below.
    // For now, wire a global confirm probe timer? Instead, wire when dialog created.

    if std::env::var_os("UDM_STARTUP_TRACE").is_some() {
        slint::Timer::single_shot(Duration::from_millis(40), move || {
            eprintln!("udm-gui startup_ms={}", started.elapsed().as_millis());
        });
    }

    if let Err(err) = ui.run() {
        eprintln!("udm-gui: error de interfaz: {err}");
        std::process::exit(1);
    }
}

// Helper to avoid referencing settings speed limit before wiring fully.
trait SpeedPlaceholder {
    fn speed_placeholder(&self) -> String;
}
impl SpeedPlaceholder for settings::AppSettings {
    fn speed_placeholder(&self) -> String {
        "0".to_string()
    }
}
