//! Ultra Download Manager GUI (Slint, native OS style, light/dark via Palette).

use std::time::{Duration, Instant};
use udm_core::runtime_state::{acquire_single_instance_in, LockError};
use udm_core::{format_bytes, paths};

slint::include_modules!();

fn main() {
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

    let ui = match MainWindow::new() {
        Ok(ui) => ui,
        Err(err) => {
            eprintln!("udm-gui: no se pudo crear la ventana: {err}");
            std::process::exit(1);
        }
    };

    let download_dir = paths::download_dir();
    let free = paths::available_space(&download_dir)
        .map(format_bytes)
        .unwrap_or_else(|| "--".to_string());
    ui.set_status_free(format!("Espacio libre: {free}").into());
    ui.set_download_dir(download_dir.to_string_lossy().to_string().into());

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
