"""Runtime state management for Aria2DM.

Handles reading/writing the runtime state file (host, port, token, pid, version)
with atomic writes, platform-specific paths, and PID liveness checking using
only stdlib (no psutil dependency).
"""

import json
import os
import signal
import subprocess
import sys
import tempfile
import time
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

    if (
        not isinstance(token, str)
        or not token
        or not isinstance(port, int)
        or isinstance(port, bool)
        or port <= 0
    ):
        try:
            target.unlink()
        except OSError:
            pass
        return None

    host = str(data.get("host", "127.0.0.1"))
    version = str(data.get("version", "1.0.0"))
    raw_pid = data.get("pid", 0)
    try:
        if isinstance(raw_pid, bool):
            raise TypeError("bool pid")
        pid = int(raw_pid)
    except (TypeError, ValueError):
        try:
            target.unlink()
        except OSError:
            pass
        return None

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


def _process_cmdline(pid: int) -> str:
    """Devuelve la línea de comandos del PID si se puede leer."""
    if pid <= 0:
        return ""
    if sys.platform.startswith("linux"):
        try:
            raw = Path(f"/proc/{pid}/cmdline").read_bytes()
            return raw.replace(b"\x00", b" ").decode("utf-8", errors="replace").strip()
        except OSError:
            return ""
    if sys.platform == "darwin":
        try:
            res = subprocess.run(
                ["ps", "-p", str(pid), "-o", "command="],
                capture_output=True,
                text=True,
                timeout=3,
                check=False,
            )
            return res.stdout.strip()
        except (OSError, subprocess.SubprocessError):
            return ""
    if os.name == "nt":
        try:
            import ctypes

            PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
            kernel32 = ctypes.windll.kernel32
            handle = kernel32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
            if not handle:
                return ""
            try:
                buf = ctypes.create_unicode_buffer(32768)
                size = ctypes.c_ulong(len(buf))
                if kernel32.QueryFullProcessImageNameW(handle, 0, buf, ctypes.byref(size)):
                    return buf.value
                return ""
            finally:
                kernel32.CloseHandle(handle)
        except (AttributeError, OSError):
            return ""
    return ""


def is_aria2dm_process(pid: int) -> bool:
    """True si el PID está vivo y su ejecutable/comando es de Aria2DM."""
    if not _is_pid_alive(pid):
        return False
    cmdline = _process_cmdline(pid).lower()
    if not cmdline:
        return False
    return "aria2dm" in cmdline


def stop_aria2dm_process(pid: int, timeout: float = 3.0) -> bool:
    """Detiene un daemon/GUI viejo de Aria2DM solo si el PID es de Aria2DM.

    No mata procesos ajenos si el PID fue reutilizado por otro programa.
    """
    if not is_aria2dm_process(pid):
        return False
    try:
        os.kill(pid, signal.SIGTERM)
    except OSError:
        return False
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if not _is_pid_alive(pid):
            return True
        time.sleep(0.1)
    try:
        os.kill(pid, signal.SIGKILL if os.name != "nt" else signal.SIGTERM)
    except OSError:
        pass
    time.sleep(0.1)
    return not _is_pid_alive(pid)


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
