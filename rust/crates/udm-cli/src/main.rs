//! Single `udm` binary: CLI, hardware auto-tune report, sidecar base list and
//! the Native Messaging host (`udm bridge`).

use clap::{CommandFactory, Parser, Subcommand};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use udm_core::events::{DownloadEvent, DownloadStatus};
use udm_core::http_engine::{DownloadOptions, HttpEngine};
use udm_core::http_transport::Source;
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
    /// Descarga un archivo por HTTP/HTTPS con el motor dinamico
    Fetch {
        /// URL del archivo
        url: String,
        /// Carpeta de destino (por defecto, la carpeta de descargas del usuario)
        #[arg(long)]
        dest: Option<PathBuf>,
        /// Espejo adicional (se puede repetir)
        #[arg(long = "mirror")]
        mirrors: Vec<String>,
        /// Limite de velocidad en KiB/s (0 = ilimitado)
        #[arg(long, default_value_t = 0)]
        limit_kib: u64,
        /// Maximo de conexiones (por defecto, auto)
        #[arg(long)]
        connections: Option<usize>,
        /// SHA-256 esperado (hex) para verificar antes de renombrar
        #[arg(long)]
        sha256: Option<String>,
        /// Nombre de archivo explicito
        #[arg(long)]
        filename: Option<String>,
    },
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
        Some(Commands::Fetch {
            url,
            dest,
            mirrors,
            limit_kib,
            connections,
            sha256,
            filename,
        }) => run_fetch(FetchRequest {
            url,
            dest,
            mirrors,
            limit_kib,
            connections,
            sha256,
            filename,
            as_json: cli.json,
        }),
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

struct FetchRequest {
    url: String,
    dest: Option<PathBuf>,
    mirrors: Vec<String>,
    limit_kib: u64,
    connections: Option<usize>,
    sha256: Option<String>,
    filename: Option<String>,
    as_json: bool,
}

/// Minimum exposure of the engine: `udm fetch <url> --dest <dir>`.
fn run_fetch(request: FetchRequest) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("udm fetch: no se pudo iniciar tokio: {err}");
            return ExitCode::FAILURE;
        }
    };

    runtime.block_on(async move {
        let dest_dir = request.dest.unwrap_or_else(paths::download_dir);
        let task_id = format!(
            "fetch-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0)
        );
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DownloadEvent>();
        let mut options = DownloadOptions::new(task_id, dest_dir);
        options.filename = request.filename;
        options.mirrors = request.mirrors.into_iter().map(Source::new).collect();
        options.speed_limit_bps = request.limit_kib.saturating_mul(1024);
        options.connections = request.connections;
        options.expected_sha256 = request.sha256;
        options.events = Some(tx);
        options.db_path = None;

        let mut engine = match HttpEngine::new(Source::new(request.url), options) {
            Ok(engine) => engine,
            Err(err) => {
                eprintln!("udm fetch: {err}");
                return ExitCode::FAILURE;
            }
        };

        let progress = tokio::spawn(async move {
            let mut last_print = Instant::now();
            while let Some(event) = rx.recv().await {
                match event.status {
                    DownloadStatus::Downloading => {
                        if last_print.elapsed() >= Duration::from_millis(500) {
                            last_print = Instant::now();
                            let percent = if event.total_bytes > 0 {
                                format!(
                                    "{:.1}%",
                                    event.downloaded_bytes as f64 * 100.0
                                        / event.total_bytes as f64
                                )
                            } else {
                                "--".to_string()
                            };
                            eprintln!(
                                "descargando {} {}/{} ({} B/s, {} conexiones)",
                                percent,
                                format_bytes(event.downloaded_bytes),
                                format_bytes(event.total_bytes),
                                event.speed_bps,
                                event.active_connections
                            );
                        }
                    }
                    status => {
                        eprintln!("[{}] {}", status.as_str(), event.filename);
                    }
                }
            }
        });

        let result = engine.run().await;
        drop(engine);
        let _ = progress.await;

        match result {
            Ok(result) => {
                if request.as_json {
                    let value = json!({
                        "task_id": result.task_id,
                        "path": result.path,
                        "filename": result.filename,
                        "total_bytes": result.total_bytes,
                        "bytes_fetched": result.bytes_fetched,
                        "resumed_from_bytes": result.resumed_from_bytes,
                        "blake3": result.blake3,
                        "sha256": result.sha256,
                        "single_stream": result.single_stream,
                        "connections_peak": result.connections_peak,
                        "splits": result.splits,
                        "retries": result.retries,
                        "aimd_reductions": result.aimd_reductions,
                        "bytes_by_mirror": result.bytes_by_mirror,
                        "rejected_mirrors": result.rejected_mirrors,
                        "elapsed_ms": result.elapsed_ms,
                    });
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
                    );
                } else {
                    println!("Archivo: {}", result.path.display());
                    println!(
                        "Tamano: {} ({} bytes)",
                        format_bytes(result.total_bytes),
                        result.total_bytes
                    );
                    println!("BLAKE3: {}", result.blake3);
                    if let Some(sha) = &result.sha256 {
                        println!("SHA-256: {sha}");
                    }
                    println!("Tiempo: {} ms", result.elapsed_ms);
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("udm fetch: {err}");
                ExitCode::FAILURE
            }
        }
    })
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
