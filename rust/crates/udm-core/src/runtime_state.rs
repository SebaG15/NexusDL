use crate::models::RuntimeState;
use std::fs;
use std::io::Write;
use std::path::PathBuf;

pub fn state_path() -> PathBuf {
    let base = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("Ultra Download Manager")
        .join("runtime_state.json")
}

pub fn write_atomic(state: &RuntimeState, expected_pid: u32) -> std::io::Result<()> {
    let path = state_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(state).unwrap();
    let tmp = path.with_extension("json.tmp");
    let mut f = fs::File::create(&tmp)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    }
    f.write_all(json.as_bytes())?;
    f.sync_all()?;
    fs::rename(&tmp, &path)?;
    let _ = expected_pid;
    Ok(())
}
