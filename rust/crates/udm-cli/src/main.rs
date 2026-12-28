//! Single `udm` binary: CLI, hardware auto-tune report, sidecar base list and
//! the Native Messaging host (`udm bridge`).

use clap::{CommandFactory, Parser, Subcommand};
use serde_json::{json, Value};
use std::process::ExitCode;
use udm_core::native_messaging::{read_frame, write_frame};
use udm_core::{auto_tune, bridge, format_bytes, paths, sidecars};

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Parser, Debug)]
#[command(
    name = "udm",
    version,
    about = "Ultra Download Manager (nucleo Rust, CLI y puente de navegador)"
)]
struct Cli {
    /// Emit machine-readable JSON
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Detecta hardware y calcula el auto-tuning dinamico
    Hardware,
    /// Lista los sidecars base y su disponibilidad en PATH
    Sidecars,
    /// Host Native Messaging por stdin/stdout (uso interno del navegador)
    Bridge,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Some(Commands::Hardware) => {
            print_hardware(cli.json);
            ExitCode::SUCCESS
        }
        Some(Commands::Sidecars) => {
            print_sidecars(cli.json);
            ExitCode::SUCCESS
        }
        Some(Commands::Bridge) => run_bridge(),
        None => {
            let _ = Cli::command().print_help();
            println!();
            ExitCode::SUCCESS
        }
    }
}

fn hardware_json() -> Value {
    let profile = auto_tune::detect();
    let tuning = auto_tune::tune(&profile);
    json!({
        "version": VERSION,
        "download_dir": paths::download_dir(),
        "profile": profile,
        "tuning": tuning,
    })
}

fn print_hardware(as_json: bool) {
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&hardware_json()).unwrap_or_else(|_| "{}".to_string())
        );
        return;
    }
    let profile = auto_tune::detect();
    let tuning = auto_tune::tune(&profile);
    println!("Ultra Download Manager {VERSION}");
    println!("Carpeta de descargas: {}", paths::download_dir().display());
    println!("RAM total: {} MB", profile.total_ram_mb);
    println!("RAM disponible: {} MB", profile.available_ram_mb);
    println!(
        "Disco: {} (rotacional: {})",
        profile.disk_kind.as_str(),
        if profile.rotational { "si" } else { "no" }
    );
    println!("Hilos de CPU: {}", profile.cpu_threads);
    println!(
        "Buffer: {} ({} bytes)",
        format_bytes(tuning.buffer_bytes),
        tuning.buffer_bytes
    );
    println!("Escritores paralelos: {}", tuning.writer_threads);
    println!(
        "Flush secuencial agrupado: {} (lote {})",
        if tuning.sequential_flush { "si" } else { "no" },
        format_bytes(tuning.flush_batch_bytes)
    );
    println!(
        "Preasignacion: {}",
        if tuning.preallocate { "si" } else { "no" }
    );
    let limit = if tuning.speed_limit_bytes_per_sec == 0 {
        "ilimitado".to_string()
    } else {
        format!("{} B/s", tuning.speed_limit_bytes_per_sec)
    };
    println!("Limite de velocidad: {limit} (0 = sin limite)");
}

fn sidecars_json() -> Value {
    let items = sidecars::detect_all();
    json!({ "version": VERSION, "sidecars": items })
}

fn print_sidecars(as_json: bool) {
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&sidecars_json()).unwrap_or_else(|_| "{}".to_string())
        );
        return;
    }
    println!("Sidecars base de Ultra Download Manager {VERSION}:");
    for info in sidecars::detect_all() {
        match info.path {
            Some(path) => println!("  {}: encontrado en {}", info.name, path.display()),
            None => println!("  {}: no encontrado en PATH", info.name),
        }
    }
}

/// Native Messaging host loop. Only framed JSON goes to stdout; diagnostics
/// go to stderr.
fn run_bridge() -> ExitCode {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();
    let data_dir = paths::data_dir();
    let download_dir = paths::download_dir();

    loop {
        match read_frame(&mut reader) {
            Ok(Some(message)) => {
                let response = bridge::handle_message(&message, &data_dir, &download_dir, VERSION);
                if let Err(err) = write_frame(&mut writer, &response) {
                    eprintln!("udm bridge: no se pudo escribir la respuesta: {err}");
                    return ExitCode::FAILURE;
                }
            }
            Ok(None) => return ExitCode::SUCCESS,
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
                return ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("udm bridge: mensaje invalido: {err}");
                return ExitCode::FAILURE;
            }
        }
    }
}
