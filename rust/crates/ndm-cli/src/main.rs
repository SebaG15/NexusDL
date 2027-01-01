//! Single `ndm` binary: daemon, full RPC CLI, direct fetch, hardware and
//! sidecar reports, browser host registration and the Native Messaging host
//! (`ndm bridge`).

use clap::{CommandFactory, Parser, Subcommand};
use ndm_core::daemon::{self, DaemonConfig};
use ndm_core::events::{DownloadEvent, DownloadStatus};
use ndm_core::http_engine::{DownloadOptions, HttpEngine};
use ndm_core::http_transport::Source;
use ndm_core::native_messaging::{read_frame, write_frame};
use ndm_core::router::SmartRouter;
use ndm_core::rpc_client::{self, RpcEndpoint};
use ndm_core::sidecars::SidecarManager;
use ndm_core::{auto_tune, bridge, browser_hosts, format_bytes, paths};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Parser, Debug)]
#[command(
    name = "ndm",
    version,
    about = "Nexus Download Manager (nucleo Rust, CLI, daemon RPC y puente de navegador)"
)]
struct Cli {
    /// Emit machine-readable JSON
    #[arg(long, global = true)]
    json: bool,

    /// Modo portable: guarda datos y binarios junto al ejecutable
    #[arg(long, global = true)]
    portable: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Inicia el daemon JSON-RPC 2.0 sobre WebSocket local
    Daemon {
        /// Puerto deseado (por defecto 6810; si está ocupado se usa uno libre)
        #[arg(long)]
        port: Option<u16>,
    },
    /// Descarga un archivo por HTTP/HTTPS con el motor dinamico nativo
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
        /// Hash esperado (SHA-256, BLAKE3 o MD5 legado auto-detectado)
        #[arg(long, alias = "hash")]
        sha256: Option<String>,
        /// Nombre de archivo explicito
        #[arg(long)]
        filename: Option<String>,
    },
    /// Encola una descarga en el daemon (rutado automatico)
    Add {
        /// URL, magnet, infohash, remote de rclone o ruta
        url: String,
        /// URL final tras redirecciones firmadas
        #[arg(long)]
        final_url: Option<String>,
        /// Nombre de archivo explicito (se sanitiza a basename)
        #[arg(long)]
        filename: Option<String>,
        /// Carpeta de destino
        #[arg(long)]
        dest: Option<PathBuf>,
    },
    /// Lista las tareas del daemon
    List,
    /// Muestra el estado de una tarea
    Status { task_id: String },
    /// Pausa una tarea
    Pause { task_id: String },
    /// Reanuda una tarea pausada
    Resume { task_id: String },
    /// Cancela una tarea activa
    Cancel { task_id: String },
    /// Elimina una tarea de la lista
    Remove {
        task_id: String,
        /// Borra tambien el archivo descargado
        #[arg(long)]
        delete_file: bool,
    },
    /// Elimina las tareas completadas
    ClearCompleted,
    /// Reintenta una tarea fallida o cancelada
    Retry { task_id: String },
    /// Renueva la URL de una tarea con enlace expirado
    Refresh { task_id: String, url: String },
    /// Explica que motor usara SmartRouter para una URL
    Explain {
        url: String,
        /// Tipo MIME conocido (opcional)
        #[arg(long)]
        content_type: Option<String>,
    },
    /// Detecta sidecars y muestra su origen y version
    Sidecars,
    /// Detecta hardware y calcula el auto-tuning dinamico
    Hardware,
    /// Registra el host nativo en los navegadores compatibles
    InstallBrowserHosts {
        /// Muestra lo que haria sin escribir nada
        #[arg(long)]
        dry_run: bool,
    },
    /// Desregistra el host nativo de los navegadores compatibles
    UninstallBrowserHosts {
        /// Muestra lo que haria sin borrar nada
        #[arg(long)]
        dry_run: bool,
    },
    /// Host Native Messaging por stdin/stdout (uso interno del navegador)
    Bridge,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if cli.portable {
        std::env::set_var("NDM_PORTABLE", "1");
    }
    let as_json = cli.json;
    match cli.command {
        Some(Commands::Daemon { port }) => run_daemon(port, as_json),
        Some(Commands::Hardware) => {
            print_hardware(as_json);
            ExitCode::SUCCESS
        }
        Some(Commands::Sidecars) => {
            print_sidecars(as_json);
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
            as_json,
        }),
        Some(Commands::Add {
            url,
            final_url,
            filename,
            dest,
        }) => {
            let mut params = json!({"url": url});
            if let Some(final_url) = final_url {
                params["finalUrl"] = Value::String(final_url);
            }
            if let Some(filename) = filename {
                params["filename"] = Value::String(filename);
            }
            if let Some(dest) = dest {
                params["destDir"] = Value::String(dest.to_string_lossy().to_string());
            }
            run_rpc_command("task.add", params, as_json)
        }
        Some(Commands::List) => run_rpc_command("task.list", json!({}), as_json),
        Some(Commands::Status { task_id }) => {
            run_rpc_command("task.status", json!({"task_id": task_id}), as_json)
        }
        Some(Commands::Pause { task_id }) => {
            run_rpc_command("task.pause", json!({"task_id": task_id}), as_json)
        }
        Some(Commands::Resume { task_id }) => {
            run_rpc_command("task.resume", json!({"task_id": task_id}), as_json)
        }
        Some(Commands::Cancel { task_id }) => {
            run_rpc_command("task.cancel", json!({"task_id": task_id}), as_json)
        }
        Some(Commands::Remove {
            task_id,
            delete_file,
        }) => run_rpc_command(
            "task.remove",
            json!({"task_id": task_id, "delete_file": delete_file}),
            as_json,
        ),
        Some(Commands::ClearCompleted) => {
            run_rpc_command("task.clear_completed", json!({}), as_json)
        }
        Some(Commands::Retry { task_id }) => {
            run_rpc_command("task.retry", json!({"task_id": task_id}), as_json)
        }
        Some(Commands::Refresh { task_id, url }) => run_rpc_command(
            "task.refresh_source",
            json!({"task_id": task_id, "url": url}),
            as_json,
        ),
        Some(Commands::Explain { url, content_type }) => {
            let value = SmartRouter::auto().explain(&url, content_type.as_deref());
            if as_json {
                print_json(&value);
            } else {
                println!("Motor: {}", value["engine_label"].as_str().unwrap_or("?"));
                println!("Cadena: {}", value["chain_label"].as_str().unwrap_or("?"));
                println!("Tipo: {}", value["kind"].as_str().unwrap_or("?"));
                println!("Motivo: {}", value["reason"].as_str().unwrap_or("?"));
                let fallbacks = value["fallback_labels"]
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                println!(
                    "Fallbacks: {}",
                    if fallbacks.is_empty() {
                        "ninguno".to_string()
                    } else {
                        fallbacks
                    }
                );
            }
            ExitCode::SUCCESS
        }
        Some(Commands::InstallBrowserHosts { dry_run }) => {
            run_browser_hosts(true, dry_run, as_json)
        }
        Some(Commands::UninstallBrowserHosts { dry_run }) => {
            run_browser_hosts(false, dry_run, as_json)
        }
        None => {
            let _ = Cli::command().print_help();
            println!();
            ExitCode::SUCCESS
        }
    }
}

fn print_json(value: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_string())
    );
}

fn discover_endpoint() -> Result<RpcEndpoint, String> {
    RpcEndpoint::discover(&paths::data_dir()).ok_or_else(|| {
        "no hay daemon de Nexus Download Manager en ejecución (inicia 'ndm daemon')".to_string()
    })
}

fn run_rpc_command(method: &str, params: Value, as_json: bool) -> ExitCode {
    let endpoint = match discover_endpoint() {
        Ok(endpoint) => endpoint,
        Err(message) => {
            eprintln!("ndm: {message}");
            return ExitCode::FAILURE;
        }
    };
    match rpc_client::call_blocking(&endpoint, method, params) {
        Ok(value) => {
            if as_json {
                print_json(&value);
            } else {
                print_human_rpc(method, &value);
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("ndm: {err}");
            ExitCode::FAILURE
        }
    }
}

fn print_human_rpc(method: &str, value: &Value) {
    match method {
        "task.list" => {
            let tasks = value["tasks"].as_array().cloned().unwrap_or_default();
            if tasks.is_empty() {
                println!("No hay tareas.");
            }
            for task in &tasks {
                println!(
                    "{}  {:<11} {:<10} {}  {}/{}  {}",
                    task["task_id"].as_str().unwrap_or("?"),
                    task["status"].as_str().unwrap_or("?"),
                    task["engine_label"].as_str().unwrap_or("?"),
                    task["filename"].as_str().unwrap_or("?"),
                    format_bytes(task["downloaded_bytes"].as_u64().unwrap_or(0)),
                    format_bytes(task["total_bytes"].as_u64().unwrap_or(0)),
                    task["chain_label"].as_str().unwrap_or(""),
                );
            }
        }
        "task.status"
        | "task.pause"
        | "task.resume"
        | "task.cancel"
        | "task.retry"
        | "task.refresh_source" => {
            println!(
                "{}  {:<11} {:<10} {}  {}/{}  {}",
                value["task_id"].as_str().unwrap_or("?"),
                value["status"].as_str().unwrap_or("?"),
                value["engine_label"].as_str().unwrap_or("?"),
                value["filename"].as_str().unwrap_or("?"),
                format_bytes(value["downloaded_bytes"].as_u64().unwrap_or(0)),
                format_bytes(value["total_bytes"].as_u64().unwrap_or(0)),
                value["chain_label"].as_str().unwrap_or(""),
            );
            if let Some(error) = value["error"].as_str() {
                println!("Error: {error}");
            }
        }
        "task.add" => {
            println!("Tarea creada: {}", value["task_id"].as_str().unwrap_or("?"));
            println!("Archivo: {}", value["filename"].as_str().unwrap_or("?"));
            println!("Carpeta: {}", value["dest_dir"].as_str().unwrap_or("?"));
            println!("Cadena: {}", value["chain_label"].as_str().unwrap_or("?"));
        }
        "task.remove" | "task.clear_completed" => {
            println!("Hecho: {}", value["removed"]);
        }
        _ => print_json(value),
    }
}

fn run_daemon(port: Option<u16>, as_json: bool) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("ndm daemon: no se pudo iniciar tokio: {err}");
            return ExitCode::FAILURE;
        }
    };
    runtime.block_on(async move {
        let mut config = DaemonConfig::new(paths::data_dir(), paths::download_dir());
        if let Some(port) = port {
            config.port = port;
        }
        match daemon::Daemon::start(config).await {
            Ok(running) => {
                let info = json!({
                    "host": running.host,
                    "port": running.port,
                    "version": VERSION,
                    "state_path": running.state_path,
                });
                if as_json {
                    print_json(&info);
                } else {
                    eprintln!(
                        "ndm daemon escuchando en ws://{}:{} (estado: {})",
                        running.host,
                        running.port,
                        running.state_path.display()
                    );
                }
                let _ = tokio::signal::ctrl_c().await;
                running.shutdown().await;
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("ndm daemon: {err}");
                ExitCode::FAILURE
            }
        }
    })
}

fn run_browser_hosts(install: bool, dry_run: bool, as_json: bool) -> ExitCode {
    let result = if install {
        browser_hosts::install(dry_run)
    } else {
        browser_hosts::uninstall(dry_run)
    };
    match result {
        Ok(report) => {
            if as_json {
                print_json(&serde_json::to_value(&report).unwrap_or(Value::Null));
            } else {
                let verb = if report.dry_run {
                    "Simulacion"
                } else if install {
                    "Instalado"
                } else {
                    "Eliminado"
                };
                println!(
                    "{verb}: host {} -> {}",
                    report.host_name,
                    report.host_path.display()
                );
                println!("ID Chromium: {}", report.chromium_extension_id);
                println!("ID Firefox: {}", report.firefox_gecko_id);
                for entry in &report.entries {
                    println!("  {}: {}", entry.browser, entry.manifest_path.display());
                }
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("ndm: {err}");
            ExitCode::FAILURE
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
        print_json(&hardware_json());
        return;
    }
    let profile = auto_tune::detect();
    let tuning = auto_tune::tune(&profile);
    println!("Nexus Download Manager {VERSION}");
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
    let items = SidecarManager::from_env().detect_all();
    json!({ "version": VERSION, "sidecars": items })
}

fn print_sidecars(as_json: bool) {
    if as_json {
        print_json(&sidecars_json());
        return;
    }
    println!("Sidecars base de Nexus Download Manager {VERSION}:");
    for info in SidecarManager::from_env().detect_all() {
        match (&info.path, info.origin) {
            (Some(path), Some(origin)) => {
                let version = info.version.as_deref().unwrap_or("sin version");
                let state = if info.available {
                    "ok"
                } else {
                    "version fallida"
                };
                println!(
                    "  {}: {} en {} ({}) [{}]",
                    info.name,
                    state,
                    path.display(),
                    origin.as_str(),
                    version
                );
            }
            _ => println!("  {}: no encontrado", info.name),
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

/// Direct exposure of the native engine: `ndm fetch <url> --dest <dir>`.
fn run_fetch(request: FetchRequest) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("ndm fetch: no se pudo iniciar tokio: {err}");
            return ExitCode::FAILURE;
        }
    };

    let prefs = ndm_core::settings::load(&paths::data_dir());
    ndm_core::proxy::set_config(ndm_core::proxy::from_settings(&prefs));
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
                eprintln!("ndm fetch: {err}");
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
                    print_json(&value);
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
                eprintln!("ndm fetch: {err}");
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
                let endpoint = RpcEndpoint::discover(&data_dir);
                let response = bridge::handle_message_with_endpoint(
                    &message,
                    &data_dir,
                    &download_dir,
                    VERSION,
                    endpoint.as_ref(),
                );
                if let Err(err) = write_frame(&mut writer, &response) {
                    eprintln!("ndm bridge: no se pudo escribir la respuesta: {err}");
                    return ExitCode::FAILURE;
                }
            }
            Ok(None) => return ExitCode::SUCCESS,
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
                return ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("ndm bridge: mensaje invalido: {err}");
                return ExitCode::FAILURE;
            }
        }
    }
}
