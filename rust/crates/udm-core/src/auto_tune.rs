use sysinfo::System;

#[derive(Debug, Clone)]
pub struct HardwareProfile {
    pub total_ram_mb: u64,
    pub available_ram_mb: u64,
    pub rotational: bool,
}

pub fn detect() -> HardwareProfile {
    let mut sys = System::new_all();
    sys.refresh_memory();
    let total = sys.total_memory() / 1024 / 1024;
    let available = sys.available_memory() / 1024 / 1024;

    // Rotational detection: Linux /sys/block/*/queue/rotational
    let mut rotational = false;
    #[cfg(target_os = "linux")]
    {
        if let Ok(entries) = std::fs::read_dir("/sys/block") {
            for e in entries.flatten() {
                let p = e.path().join("queue/rotational");
                if let Ok(v) = std::fs::read_to_string(&p) {
                    if v.trim() == "1" {
                        rotational = true;
                    }
                }
            }
        }
    }

    HardwareProfile {
        total_ram_mb: total,
        available_ram_mb: available,
        rotational,
    }
}

/// Returns recommended buffer size in bytes. No artificial cap.
pub fn recommended_buffer_bytes(profile: &HardwareProfile) -> usize {
    // Use a fraction of available RAM, larger on NVMe+high RAM.
    let base = (profile.available_ram_mb as usize) * 1024 * 1024 / 8;
    if profile.rotational {
        // HDD: avoid thrashing, cap to 64 MiB.
        base.min(64 * 1024 * 1024).max(16 * 1024 * 1024)
    } else {
        base.max(64 * 1024 * 1024)
    }
}
