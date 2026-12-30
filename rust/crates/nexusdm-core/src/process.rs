//! Helpers to launch the sibling binaries (`nexusdm` daemon and `nexusdm-gui`) in the
//! background without a console window on Windows.

use crate::paths::LOCK_FILENAME;
use crate::runtime_state;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Path of a sibling binary next to the current executable (`.exe` on Windows).
pub fn sibling_binary(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    Some(dir.join(file))
}

/// Spawns a detached background process with no inherited stdio and no
/// console window on Windows.
pub fn spawn_detached(program: &Path, args: &[&str]) -> std::io::Result<Child> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.spawn()
}

/// True when a `nexusdm-gui` process holds the single-instance lock in `data_dir`.
pub fn gui_running(data_dir: &Path) -> bool {
    let lock = data_dir.join(LOCK_FILENAME);
    let Ok(raw) = std::fs::read_to_string(lock) else {
        return false;
    };
    match raw.trim().parse::<u32>() {
        Ok(pid) => runtime_state::process_alive(pid),
        Err(_) => false,
    }
}

/// Launches `<exe_dir>/nexusdm-gui --confirm <id>` in the background.
pub fn launch_gui_confirm(confirm_id: &str) -> bool {
    let Some(gui) = sibling_binary("nexusdm-gui") else {
        return false;
    };
    if !gui.is_file() {
        return false;
    }
    spawn_detached(&gui, &["--confirm", confirm_id]).is_ok()
}

/// Launches `<exe_dir>/nexusdm daemon` in the background, optionally on `port`.
pub fn launch_daemon(port: Option<u16>) -> bool {
    let Some(nexusdm) = sibling_binary("nexusdm") else {
        return false;
    };
    if !nexusdm.is_file() {
        return false;
    }
    match port {
        Some(port) if port != 0 => {
            let port = port.to_string();
            spawn_detached(&nexusdm, &["daemon", "--port", &port]).is_ok()
        }
        _ => spawn_detached(&nexusdm, &["daemon"]).is_ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sibling_binary_uses_host_extension() {
        let path = sibling_binary("nexusdm").unwrap();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        assert_eq!(name, format!("nexusdm{}", std::env::consts::EXE_SUFFIX));
        assert!(path.is_absolute());
    }

    #[test]
    fn gui_running_is_false_without_lock_and_true_for_live_pid() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!gui_running(tmp.path()));
        std::fs::write(
            tmp.path().join(LOCK_FILENAME),
            std::process::id().to_string(),
        )
        .unwrap();
        assert!(gui_running(tmp.path()));
        std::fs::write(tmp.path().join(LOCK_FILENAME), "4000000000").unwrap();
        assert!(!gui_running(tmp.path()));
    }
}
