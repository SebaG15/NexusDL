"""Runtime state management for Aria2DM.

Handles reading/writing the runtime state file (host, port, token, pid, version)
with atomic writes, platform-specific paths, and PID liveness checking using
only stdlib (no psutil dependency).
"""

import json
import os
import tempfile
from dataclasses import dataclass
from pathlib import Path


def _is_pid_alive(pid: int) -> bool:
    """Check if a process with the given PID is still alive using stdlib only.

    POSIX (Linux/macOS): os.kill(pid, 0) raises ProcessLookupError if dead,
    raises PermissionError if the pid exists but we don't have permission
    (treat as alive).

    Windows: ctypes.windll.kernel32.OpenProcess(..., False) returns non-NULL
    if the process exists.
    """
    if pid <= 0:
        return False

    if os.name == "nt":
        try:
            import ctypes as _ctypes

            windll = getattr(_ctypes, "windll", None)
            if windll is not None:
                handle = windll.kernel32.OpenProcess(
                    0x0400 | 0x0010,  # PROCESS_QUERY_INFORMATION | SYNCHRONIZE
                    False,
                    pid,
                )
                if handle:
                    windll.kernel32.CloseHandle(handle)
                    return True
            return False
        except (AttributeError, OSError):
            return False
    else:
        try:
            os.kill(pid, 0)
            return True
        except ProcessLookupError:
            return False
        except PermissionError:
            return True
        except OSError:
            return False


def _get_runtime_dir() -> Path:
    """Return the platform-appropriate runtime directory.

    Priority:
      1. XDG_RUNTIME_DIR (Linux)
      2. LOCALAPPDATA on Windows
      3. ~/Library/Application Support on macOS
      4. ~/.aria2dm fallback
    """
    xdg = os.environ.get("XDG_RUNTIME_DIR")
    if xdg:
        return Path(xdg)

    if os.name == "nt":
        local = os.environ.get("LOCALAPPDATA")
        if local:
            return Path(local)

    if hasattr(os, "uname") and os.uname().sysname == "Darwin":
        return Path.home() / "Library" / "Application Support"

    return Path.home() / ".aria2dm"


def get_runtime_state_path() -> Path:
    """Return the platform-appropriate runtime state file path.

    The file is consistently named `runtime_state.json`.
    """
    runtime_dir = _get_runtime_dir()
    runtime_dir.mkdir(parents=True, exist_ok=True)
    return runtime_dir / "runtime_state.json"


@dataclass
class RuntimeState:
    """Runtime state dataclass holding connection info for the Aria2DM daemon."""

    host: str = "127.0.0.1"
    port: int = 6800
    token: str = ""
    pid: int = 0
    version: str = "1.0.0"


def _strip_token(value: str) -> str:
    """Return a masked version of the token for safe logging."""
    if not value:
        return "****"
    if len(value) <= 8:
        return "*" * len(value)
    return value[:4] + "*" * (len(value) - 8) + value[-4:]


def write_runtime_state(state: RuntimeState, path: Path | None = None) -> Path:
    """Atomically write the runtime state to disk.

    Validates that token is non-empty and port > 0.
    Uses a temp file + rename (atomic on POSIX). Sets permissions to 0600 on
    POSIX systems. The token is never logged.

    Returns the Path written to.
    """
    if not state.token or not state.token.strip():
        raise ValueError("Token must not be empty")
    if state.port <= 0:
        raise ValueError("Port must be > 0")

    target = path or get_runtime_state_path()
    target.parent.mkdir(parents=True, exist_ok=True)

    fd, tmp_path = tempfile.mkstemp(
        prefix=".runtime_state-", dir=target.parent
    )
    try:
        data = {
            "host": state.host,
            "port": state.port,
            "token": state.token,
            "pid": state.pid,
            "version": state.version,
        }
        with os.fdopen(fd, "w") as f:
            json.dump(data, f, indent=2)
        os.replace(tmp_path, target)
        if os.name == "posix":
            try:
                os.chmod(target, 0o600)
            except OSError:
                pass
    except Exception:
        try:
            if os.path.exists(tmp_path):
                os.unlink(tmp_path)
        except OSError:
            pass
        raise

    return target


def read_runtime_state(path: Path | None = None) -> RuntimeState | None:
    """Read and validate the runtime state from disk.

    If the file exists but the stored PID is no longer alive (stale state),
    the file is removed and None is returned.

    If the file has an empty token or port <= 0, it is considered invalid
    and the file is removed, returning None.

    Returns a RuntimeState instance or None if the file is missing/invalid.
    """
    target = path or get_runtime_state_path()

    if not target.exists():
        return None

    try:
        with open(target, "r") as f:
            data = json.load(f)
    except (json.JSONDecodeError, OSError):
        try:
            target.unlink()
        except OSError:
            pass
        return None

    if not isinstance(data, dict):
        try:
            target.unlink()
        except OSError:
            pass
        return None

    token = data.get("token", "")
    port = data.get("port", 0)

    if not isinstance(token, str) or not token or not isinstance(port, int) or port <= 0:
        try:
            target.unlink()
        except OSError:
            pass
        return None

    host = str(data.get("host", "127.0.0.1"))
    version = str(data.get("version", "1.0.0"))
    pid = int(data.get("pid", 0))

    if pid > 0 and not _is_pid_alive(pid):
        try:
            target.unlink()
        except OSError:
            pass
        return None

    return RuntimeState(
        host=host,
        port=port,
        token=token,
        pid=pid,
        version=version,
    )


def remove_runtime_state(
    path: Path | None = None, expected_pid: int | None = None
) -> None:
    """Remove the runtime state file.

    If expected_pid is provided, the file is only removed if the current
    stored PID matches expected_pid (or if no state file exists).
    If the PID does not match, the file is left untouched.

    Returns None.
    """
    target = path or get_runtime_state_path()

    if not target.exists():
        return

    if expected_pid is not None:
        state = read_runtime_state(target)
        if state is None or state.pid != expected_pid:
            return

    try:
        target.unlink()
    except OSError:
        pass
