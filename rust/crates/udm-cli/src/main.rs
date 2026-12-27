use clap::Parser;
use udm_core::auto_tune;

#[derive(Parser, Debug)]
#[command(name = "udm", version, about = "Ultra Download Manager")]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(clap::Subcommand, Debug)]
enum Commands {
    Hardware,
    Sidecars,
}

fn main() {
    let cli = Cli::parse();
    match cli.command {
        Some(Commands::Hardware) => {
            let p = auto_tune::detect();
            println!(
                "RAM total: {} MB, available: {} MB, rotational: {}",
                p.total_ram_mb, p.available_ram_mb, p.rotational
            );
        }
        Some(Commands::Sidecars) => {
            println!("sidecars: yt-dlp, N_m3u8DL-RE, ffmpeg, rclone, gallery-dl, aria2c")
        }
        None => println!("udm: use --help"),
    }
}
