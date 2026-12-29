//! Atomic runtime state (`runtime_state.json`) and the GUI single-instance lock.
//!
//! - State files are written atomically (temp file + sync + rename) with mode
//!   `0600` on POSIX.
//! - `expected_pid` protects a live owner: a process can never overwrite the
//!   state of another running instance.
//! - `acquire_single_instance` prevents two GUIs from starting at the same time.

use crate::models::RuntimeState;
use crate::paths::{self, LOCK_FILENAME, RUNTIME_STATE_FILENAME};
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum StateError {
    Io(io::Error),
    Json(serde_json::Error),
    InvalidPid { expected: u32, state_pid: u32 },
    OwnerAlive(u32),
}

impl fmt::Display for StateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StateError::Io(err) => write!(f, "error de E/S: {err}"),
            StateError::Json(err) => write!(f, "runtime_state inválido: {err}"),
            StateError::InvalidPid {
                expected,
                state_pid,
            } => write!(
                f,
                "el PID del estado ({state_pid}) no coincide con el PID esperado ({expected})"
            ),
            StateError::OwnerAlive(pid) => {
                write!(
                    f,
                    "el runtime_state pertenece a otro proceso activo (PID {pid})"
                )
            }
        }
    }
}

impl std::error::Error for StateError {}

impl From<io::Error> for StateError {
    fn from(value: io::Error) -> Self {
        StateError::Io(value)
    }
}

impl From<serde_json::Error> for StateError {
    fn from(value: serde_json::Error) -> Self {
        StateError::Json(value)
    }
}

#[derive(Debug)]
pub enum LockError {
    AlreadyRunning(u32),
    Io(io::Error),
}

impl fmt::Display for LockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LockError::AlreadyRunning(pid) => {
                write!(f, "Ultra Download Manager ya está en ejecución (PID {pid})")
            }
            LockError::Io(err) => write!(f, "no se pudo crear el bloqueo de instancia: {err}"),
        }
    }
}

impl std::error::Error for LockError {}

impl From<io::Error> for LockError {
    fn from(value: io::Error) -> Self {
        LockError::Io(value)
    }
}

pub fn state_path() -> PathBuf {
    paths::runtime_state_path()
}

pub fn state_path_in(data_dir: &Path) -> PathBuf {
    data_dir.join(RUNTIME_STATE_FILENAME)
}

/// Reads the runtime state, or `None` if the file does not exist yet.
pub fn read_state(path: &Path) -> Result<Option<RuntimeState>, StateError> {
    match fs::read_to_string(path) {
        Ok(raw) => Ok(Some(serde_json::from_str(&raw)?)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(StateError::Io(err)),
    }
}

/// Writes the runtime state atomically to the default data directory.
pub fn write_atomic(state: &RuntimeState, expected_pid: u32) -> Result<(), StateError> {
    write_atomic_in(&state_path(), state, expected_pid)
}

/// Atomic write with PID ownership checks and `0600` permissions on POSIX.
pub fn write_atomic_in(
    path: &Path,
    state: &RuntimeState,
    expected_pid: u32,
) -> Result<(), StateError> {
    if state.pid != expected_pid {
        return Err(StateError::InvalidPid {
            expected: expected_pid,
            state_pid: state.pid,
        });
    }

    if let Ok(Some(existing)) = read_state(path) {
        if existing.pid != expected_pid && process_alive(existing.pid) {
            return Err(StateError::OwnerAlive(existing.pid));
        }
    }

    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }

    let json = serde_json::to_string_pretty(state)?;
    let tmp = tmp_path_for(path, expected_pid);
    let _ = fs::remove_file(&tmp);

    let write_result = (|| -> io::Result<()> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(json.as_bytes())?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
        }
        drop(file);
        replace_file(&tmp, path)
    })();

    if write_result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_result.map_err(StateError::Io)
}

fn tmp_path_for(path: &Path, pid: u32) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(format!(".tmp-{pid}"));
    path.with_file_name(name)
}

fn replace_file(tmp: &Path, dest: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        if dest.exists() {
            let _ = fs::remove_file(dest);
        }
    }
    fs::rename(tmp, dest)
}

/// Removes the state file only when it belongs to `expected_pid`.
pub fn remove_if_owned(path: &Path, expected_pid: u32) -> Result<bool, StateError> {
    match read_state(path) {
        Ok(Some(state)) if state.pid == expected_pid => {
            fs::remove_file(path)?;
            Ok(true)
        }
        Ok(_) => Ok(false),
        Err(StateError::Json(_)) => Ok(false),
        Err(err) => Err(err),
    }
}

/// Returns true when a process with `pid` is currently alive.
pub fn process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        if pid > i32::MAX as u32 {
            return false;
        }
        // SAFETY: kill(pid, 0) only checks existence/permission; no signal is sent.
        let rc = unsafe { libc::kill(pid as i32, 0) };
        if rc == 0 {
            return true;
        }
        io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(windows)]
    {
        use sysinfo::{Pid, ProcessesToUpdate, System};
        let target = Pid::from_u32(pid);
        let mut sys = System::new();
        sys.refresh_processes(ProcessesToUpdate::Some(&[target]), true);
        sys.process(target).is_some()
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

/// Guard returned by [`acquire_single_instance`]. Removes the lock on drop.
#[derive(Debug)]
pub struct SingleInstanceLock {
    path: PathBuf,
    pid: u32,
}

impl SingleInstanceLock {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }
}

impl Drop for SingleInstanceLock {
    fn drop(&mut self) {
        if read_lock_pid(&self.path) == Some(self.pid) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn read_lock_pid(path: &Path) -> Option<u32> {
    fs::read_to_string(path).ok()?.trim().parse::<u32>().ok()
}

/// Acquires the GUI single-instance lock in the default data directory.
pub fn acquire_single_instance() -> Result<SingleInstanceLock, LockError> {
    acquire_single_instance_in(&paths::data_dir())
}

/// Acquires the single-instance lock inside `data_dir`. Stale locks from dead
/// processes are removed automatically.
pub fn acquire_single_instance_in(data_dir: &Path) -> Result<SingleInstanceLock, LockError> {
    fs::create_dir_all(data_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(data_dir, fs::Permissions::from_mode(0o700));
    }
    let path = data_dir.join(LOCK_FILENAME);

    for _ in 0..3 {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        let opened = options.open(&path);
        match opened {
            Ok(mut file) => {
                let pid = std::process::id();
                file.write_all(pid.to_string().as_bytes())?;
                file.sync_all()?;
                return Ok(SingleInstanceLock { path, pid });
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                if let Some(owner) = read_lock_pid(&path) {
                    if process_alive(owner) {
                        return Err(LockError::AlreadyRunning(owner));
                    }
                }
                // Stale or unreadable lock: remove it and retry.
                let _ = fs::remove_file(&path);
            }
            Err(err) => return Err(LockError::Io(err)),
        }
    }
    Err(LockError::AlreadyRunning(read_lock_pid(&path).unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_state(pid: u32) -> RuntimeState {
        RuntimeState {
            host: "127.0.0.1".to_string(),
            port: 47800,
            token: "token".to_string(),
            pid,
            version: "3.0.0".to_string(),
        }
    }

    #[test]
    fn writes_and_reads_state_atomically() {
        let tmp = tempfile::tempdir().unwrap();
        let path = state_path_in(tmp.path());
        let state = sample_state(std::process::id());

        write_atomic_in(&path, &state, state.pid).unwrap();
        let read = read_state(&path).unwrap().unwrap();
        assert_eq!(read, state);

        let leftovers: Vec<_> = fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "temporary files must be renamed");
    }

    #[cfg(unix)]
    #[test]
    fn state_file_permissions_are_0600() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = state_path_in(tmp.path());
        let state = sample_state(std::process::id());
        write_atomic_in(&path, &state, state.pid).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn rejects_writes_when_pid_does_not_match_expected() {
        let tmp = tempfile::tempdir().unwrap();
        let path = state_path_in(tmp.path());
        let state = sample_state(4242);
        let err = write_atomic_in(&path, &state, 9999).unwrap_err();
        assert!(matches!(
            err,
            StateError::InvalidPid {
                expected: 9999,
                state_pid: 4242
            }
        ));
        assert!(!path.exists());
    }

    #[test]
    fn refuses_to_overwrite_state_of_live_owner() {
        let tmp = tempfile::tempdir().unwrap();
        let path = state_path_in(tmp.path());
        let owner = std::process::id();
        write_atomic_in(&path, &sample_state(owner), owner).unwrap();

        let other = owner.wrapping_add(1).max(1);
        let err = write_atomic_in(&path, &sample_state(other), other).unwrap_err();
        assert!(matches!(err, StateError::OwnerAlive(pid) if pid == owner));
        assert_eq!(read_state(&path).unwrap().unwrap().pid, owner);
    }

    #[test]
    fn removes_state_only_when_owned() {
        let tmp = tempfile::tempdir().unwrap();
        let path = state_path_in(tmp.path());
        let owner = std::process::id();
        write_atomic_in(&path, &sample_state(owner), owner).unwrap();
        assert!(!remove_if_owned(&path, owner.wrapping_add(1)).unwrap());
        assert!(path.exists());
        assert!(remove_if_owned(&path, owner).unwrap());
        assert!(!path.exists());
    }

    #[test]
    fn single_instance_lock_blocks_second_instance_and_releases_on_drop() {
        let tmp = tempfile::tempdir().unwrap();
        let lock = acquire_single_instance_in(tmp.path()).unwrap();
        let pid = std::process::id();
        assert_eq!(lock.pid(), pid);

        let err = acquire_single_instance_in(tmp.path()).unwrap_err();
        assert!(matches!(err, LockError::AlreadyRunning(owner) if owner == pid));

        drop(lock);
        assert!(!lock_path_exists(tmp.path()));
        let lock = acquire_single_instance_in(tmp.path()).unwrap();
        drop(lock);
    }

    fn lock_path_exists(dir: &Path) -> bool {
        dir.join(LOCK_FILENAME).exists()
    }

    #[test]
    fn stale_lock_from_dead_process_is_recovered() {
        let tmp = tempfile::tempdir().unwrap();
        let stale_pid = 4_000_000_000u32;
        assert!(!process_alive(stale_pid));
        fs::write(tmp.path().join(LOCK_FILENAME), stale_pid.to_string()).unwrap();
        let lock = acquire_single_instance_in(tmp.path()).unwrap();
        assert_eq!(lock.pid(), std::process::id());
        drop(lock);
    }

    #[test]
    fn current_process_is_alive_and_zero_is_not() {
        assert!(process_alive(std::process::id()));
        assert!(!process_alive(0));
    }
}
