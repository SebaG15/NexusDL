//! Dynamic hardware auto-tuning. No capped "eco/balanced/turbo" presets.
//!
//! Rules:
//! - RAM total/available is read per OS (`/proc/meminfo` on Linux,
//!   `GlobalMemoryStatusEx` on Windows, `sysctl hw.memsize` on macOS through
//!   `sysinfo`).
//! - HDD vs SSD/NVMe comes from `/sys/block/*/queue/rotational` on Linux and
//!   from the OS disk API on Windows/macOS.
//! - NVMe + high RAM: large buffers and parallel writers, no artificial cap.
//! - Low RAM + HDD: biggest buffer that stays in RAM (no swap), a single
//!   writer and grouped sequential flushes to avoid disk thrashing.
//! - The speed limit is always manual and optional. `0` means unlimited.

use serde::{Deserialize, Serialize};
use std::path::Path;
use sysinfo::{DiskKind as SysDiskKind, Disks, System};

pub const MIB: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiskKind {
    Hdd,
    Ssd,
    Nvme,
    Unknown,
}

impl DiskKind {
    pub fn is_rotational(self) -> bool {
        matches!(self, DiskKind::Hdd)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            DiskKind::Hdd => "HDD",
            DiskKind::Ssd => "SSD",
            DiskKind::Nvme => "NVMe",
            DiskKind::Unknown => "desconocido",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareProfile {
    pub total_ram_mb: u64,
    pub available_ram_mb: u64,
    pub disk_kind: DiskKind,
    pub rotational: bool,
    pub cpu_threads: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TuningConfig {
    /// Buffer size per network read/write chunk.
    pub buffer_bytes: u64,
    /// Parallel writers for the storage layer (1 on HDD).
    pub writer_threads: usize,
    /// Bytes accumulated before a grouped flush.
    pub flush_batch_bytes: u64,
    /// HDD: flush in ascending offset order to keep the head moving forward.
    pub sequential_flush: bool,
    /// Pre-allocate the target file when the server sends Content-Length.
    pub preallocate: bool,
    /// Manual speed limit in bytes/s. 0 = unlimited (default).
    pub speed_limit_bytes_per_sec: u64,
}

#[derive(Debug, Clone)]
struct BorrowedDisk {
    mount_len: usize,
    kind: DiskKind,
    name: String,
}

/// Detects RAM, disk kind and CPU threads for the real download folder.
pub fn detect() -> HardwareProfile {
    detect_for_path(&crate::paths::download_dir())
}

/// Detects hardware for the filesystem that holds `path`.
pub fn detect_for_path(path: &Path) -> HardwareProfile {
    let mut sys = System::new_all();
    sys.refresh_memory();
    let total_ram_mb = sys.total_memory() / MIB;
    let available_ram_mb = sys.available_memory() / MIB;
    let cpu_threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);

    let (mut disk_kind, device_name) = disk_kind_for_path(path);
    if device_name.to_ascii_lowercase().contains("nvme") && disk_kind == DiskKind::Ssd {
        disk_kind = DiskKind::Nvme;
    }

    #[cfg(target_os = "linux")]
    {
        if let Some(rotational) = linux_rotational_for_path(path) {
            disk_kind = if rotational {
                DiskKind::Hdd
            } else if disk_kind == DiskKind::Nvme || device_name.contains("nvme") {
                DiskKind::Nvme
            } else {
                DiskKind::Ssd
            };
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = &device_name;

    HardwareProfile {
        total_ram_mb,
        available_ram_mb,
        disk_kind,
        rotational: disk_kind.is_rotational(),
        cpu_threads,
    }
}

fn disk_kind_for_path(path: &Path) -> (DiskKind, String) {
    let disks = Disks::new_with_refreshed_list();
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let mut best: Option<BorrowedDisk> = None;

    for disk in disks.list() {
        let mount = disk.mount_point();
        if canonical.starts_with(mount) || path.starts_with(mount) {
            let mount_len = mount.as_os_str().len();
            let kind = match disk.kind() {
                SysDiskKind::HDD => DiskKind::Hdd,
                SysDiskKind::SSD => DiskKind::Ssd,
                _ => DiskKind::Unknown,
            };
            let name = disk.name().to_string_lossy().to_string();
            let replace = best
                .as_ref()
                .map(|current| mount_len >= current.mount_len)
                .unwrap_or(true);
            if replace {
                best = Some(BorrowedDisk {
                    mount_len,
                    kind,
                    name,
                });
            }
        }
    }

    match best {
        Some(disk) => (disk.kind, disk.name),
        None => (DiskKind::Unknown, String::new()),
    }
}

#[cfg(target_os = "linux")]
fn linux_rotational_for_path(path: &Path) -> Option<bool> {
    let mounts = std::fs::read_to_string("/proc/mounts").ok();
    let sys_block = Path::new("/sys/block");
    if let Some(mounts) = mounts.as_deref() {
        if let Some(rotational) = rotational_from_mounts(path, mounts, sys_block) {
            return Some(rotational);
        }
    }
    scan_sys_block_rotational(sys_block)
}

/// Pure helper (testable): finds the longest mount point that contains `path`
/// and reads the rotational flag of the backing block device.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn rotational_from_mounts(path: &Path, mounts: &str, sys_block: &Path) -> Option<bool> {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let mut best: Option<(usize, String)> = None;

    for line in mounts.lines() {
        let mut fields = line.split_whitespace();
        let Some(device) = fields.next() else {
            continue;
        };
        let Some(mount_raw) = fields.next() else {
            continue;
        };
        if !device.starts_with("/dev/") {
            continue;
        }
        let mount = unescape_mount(mount_raw);
        let mount_path = Path::new(&mount);
        if canonical.starts_with(mount_path) {
            let len = mount_path.as_os_str().len();
            let replace = best.as_ref().map(|(l, _)| len >= *l).unwrap_or(true);
            if replace {
                best = Some((len, device.to_string()));
            }
        }
    }

    let (_, device) = best?;
    rotational_of_device(&device, sys_block)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn unescape_mount(raw: &str) -> String {
    raw.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

/// Reads `/sys/block/<disk>/queue/rotational` for a `/dev/...` device or
/// partition (resolves the parent disk by longest name prefix).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn rotational_of_device(device: &str, sys_block: &Path) -> Option<bool> {
    let name = device.rsplit('/').next()?;
    let entries = std::fs::read_dir(sys_block).ok()?;
    let mut best: Option<(usize, String)> = None;
    for entry in entries.flatten() {
        let disk_name = entry.file_name().to_string_lossy().to_string();
        if name == disk_name || name.starts_with(&disk_name) {
            let len = disk_name.len();
            let replace = best.as_ref().map(|(l, _)| len > *l).unwrap_or(true);
            if replace {
                best = Some((len, disk_name));
            }
        }
    }
    let (_, disk_name) = best?;
    let value = std::fs::read_to_string(sys_block.join(disk_name).join("queue/rotational")).ok()?;
    match value.trim() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn scan_sys_block_rotational(sys_block: &Path) -> Option<bool> {
    let entries = std::fs::read_dir(sys_block).ok()?;
    let mut saw_real_disk = false;
    let mut all_rotational = true;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if ["loop", "ram", "zram", "dm-", "md", "sr", "fd", "nbd"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
        {
            continue;
        }
        let value = std::fs::read_to_string(entry.path().join("queue/rotational")).ok();
        if let Some(value) = value {
            saw_real_disk = true;
            if value.trim() != "1" {
                all_rotational = false;
            }
        }
    }
    if saw_real_disk {
        Some(all_rotational)
    } else {
        None
    }
}

/// Computes the storage tuning for a hardware profile. Pure function.
pub fn tune(profile: &HardwareProfile) -> TuningConfig {
    // Always leave some RAM for the OS and the rest of the app.
    let reserve_mb = 256u64.min(profile.total_ram_mb / 8);
    let usable_mb = profile.available_ram_mb.saturating_sub(reserve_mb).max(64);
    let usable_bytes = usable_mb * MIB;
    let low_ram = profile.total_ram_mb <= 3072;

    match profile.disk_kind {
        DiskKind::Hdd => {
            // HDD throughput is limited by the head: big sequential buffer,
            // one writer and grouped flushes. On 2 GB machines stay small
            // enough to never fall into swap.
            let wanted = usable_bytes / 64;
            let max_buffer = if low_ram { 16 * MIB } else { 64 * MIB };
            let buffer_bytes = wanted.clamp(8 * MIB, max_buffer);
            TuningConfig {
                buffer_bytes,
                writer_threads: 1,
                flush_batch_bytes: buffer_bytes,
                sequential_flush: true,
                preallocate: true,
                speed_limit_bytes_per_sec: 0,
            }
        }
        DiskKind::Ssd | DiskKind::Nvme | DiskKind::Unknown => {
            let buffer_bytes = if low_ram {
                (usable_bytes / 32).clamp(8 * MIB, 32 * MIB)
            } else {
                (usable_bytes / 16).clamp(32 * MIB, 1024 * MIB)
            };
            let cpu_ceiling = (profile.cpu_threads.max(1) as u64) * 2;
            let by_ram = (usable_bytes / (256 * MIB)).max(2);
            let writer_threads = if low_ram {
                by_ram.min(2) as usize
            } else {
                by_ram.min(cpu_ceiling).clamp(2, 64) as usize
            };
            TuningConfig {
                buffer_bytes,
                writer_threads,
                flush_batch_bytes: if profile.disk_kind == DiskKind::Nvme {
                    buffer_bytes / 4
                } else {
                    buffer_bytes / 2
                },
                sequential_flush: false,
                preallocate: true,
                speed_limit_bytes_per_sec: 0,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(total: u64, available: u64, disk: DiskKind, cpus: usize) -> HardwareProfile {
        HardwareProfile {
            total_ram_mb: total,
            available_ram_mb: available,
            disk_kind: disk,
            rotational: disk.is_rotational(),
            cpu_threads: cpus,
        }
    }

    #[test]
    fn two_gb_ram_hdd_uses_safe_buffer_and_sequential_flush() {
        let cfg = tune(&profile(2048, 1400, DiskKind::Hdd, 2));
        assert_eq!(cfg.writer_threads, 1);
        assert!(cfg.sequential_flush);
        assert!(cfg.preallocate);
        assert!(cfg.buffer_bytes >= 8 * MIB);
        assert!(cfg.buffer_bytes <= 16 * MIB);
        assert_eq!(cfg.flush_batch_bytes, cfg.buffer_bytes);
        assert_eq!(cfg.speed_limit_bytes_per_sec, 0);
    }

    #[test]
    fn nvme_with_high_ram_gets_large_buffer_and_parallel_writers() {
        let cfg = tune(&profile(32768, 28000, DiskKind::Nvme, 16));
        assert!(!cfg.sequential_flush);
        assert!(cfg.writer_threads > 1);
        assert!(cfg.buffer_bytes >= 256 * MIB);
        assert_eq!(cfg.speed_limit_bytes_per_sec, 0);
    }

    #[test]
    fn nvme_beats_hdd_buffer_with_same_ram() {
        let hdd = tune(&profile(8192, 6000, DiskKind::Hdd, 8));
        let nvme = tune(&profile(8192, 6000, DiskKind::Nvme, 8));
        assert!(nvme.buffer_bytes > hdd.buffer_bytes);
        assert!(nvme.writer_threads > hdd.writer_threads);
    }

    #[test]
    fn low_ram_ssd_stays_within_safe_memory() {
        let cfg = tune(&profile(2048, 1500, DiskKind::Ssd, 2));
        assert!(cfg.buffer_bytes <= 32 * MIB);
        assert!(cfg.writer_threads <= 2);
        assert_eq!(cfg.speed_limit_bytes_per_sec, 0);
    }

    #[test]
    fn detect_reports_real_hardware() {
        let detected = detect();
        assert!(detected.total_ram_mb > 0);
        assert!(detected.available_ram_mb <= detected.total_ram_mb);
        assert!(detected.cpu_threads >= 1);
        let cfg = tune(&detected);
        assert!(cfg.buffer_bytes >= 8 * MIB);
    }

    #[test]
    fn parses_proc_mounts_and_rotational_sysfs() {
        let tmp = tempfile::tempdir().unwrap();
        let sys_block = tmp.path();
        let disk = sys_block.join("sda");
        std::fs::create_dir_all(disk.join("queue")).unwrap();
        std::fs::write(disk.join("queue/rotational"), "1\n").unwrap();
        let nvme = sys_block.join("nvme0n1");
        std::fs::create_dir_all(nvme.join("queue")).unwrap();
        std::fs::write(nvme.join("queue/rotational"), "0\n").unwrap();

        // Partition sda1 must resolve to parent disk sda.
        assert_eq!(rotational_of_device("/dev/sda1", sys_block), Some(true));
        assert_eq!(
            rotational_of_device("/dev/nvme0n1p2", sys_block),
            Some(false)
        );

        let mounts = "/dev/sda2 / ext4 rw 0 0\n/dev/nvme0n1p1 /home ext4 rw 0 0\noverlay /var/lib/docker overlay rw 0 0\n";
        assert_eq!(
            rotational_from_mounts(Path::new("/home/user/Downloads"), mounts, sys_block),
            Some(false)
        );
        assert_eq!(
            rotational_from_mounts(Path::new("/etc/hosts"), mounts, sys_block),
            Some(true)
        );
    }
}
