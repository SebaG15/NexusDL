pub mod adapters;
pub mod auto_tune;
pub mod bridge;
pub mod browser_hosts;
pub mod daemon;
pub mod disk_io;
pub mod events;
pub mod http_engine;
pub mod http_transport;
pub mod models;
pub mod native_messaging;
pub mod paths;
pub mod process;
pub mod proxy;
pub mod router;
pub mod rpc_client;
pub mod rpc_server;
pub mod runtime_state;
pub mod sanitize;
pub mod scheduler;
pub mod settings;
pub mod sidecars;
pub mod storage;
pub mod torrent_engine;

/// Formats a byte count for compact UI/CLI output (binary units).
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::format_bytes;

    #[test]
    fn formats_bytes_with_binary_units() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.0 KiB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MiB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024), "3.0 GiB");
    }
}
