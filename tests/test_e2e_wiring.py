"""Pruebas E2E reales de Aria2DM (sin mocks de daemon, RPC ni sidecars).

Cubre:
- Daemon real y auto-arranque en hilo secundario (sin error set_wakeup_fd).
- CLI JSON-RPC sobre WebSocket real (additional_headers) y auth handshake.
- browser_bridge.py con framing binario <I real (ping + add).
- Descarga HTTP real en 127.0.0.1 con verificación SHA-256 exacta.
- SmartRouter enrutando HTTP, magnet, .torrent y .m3u8/MIME.
- Sobres empaquetados (ARIA2DM_BIN): ldd/otool, 7 sidecars bundled, GUI 0 warnings.
"""
from __future__ import annotations

import contextlib
import hashlib
import http.server
import importlib.util
import json
import os
import random
import signal
import socket
import struct
import subprocess
import sys
import threading
import time
from pathlib import Path
from typing import Any

import pytest

ROOT = Path(__file__).resolve().parent.parent
PACKAGED_BIN = os.environ.get("ARIA2DM_BIN")
SIDECAR_NAMES = [
    "libtorrent",
    "aria2c",
    "ffmpeg",
    "yt-dlp",
    "N_m3u8DL-RE",
    "rclone",
    "gallery-dl",
]
QML_WARNING_PATTERNS = (
    "Unable to assign",
    "TypeError",
    "ReferenceError",
    "is not defined",
    "set_wakeup_fd",
    "Traceback (most recent call last)",
    "QQmlApplicationEngine failed",
    "Cannot read property",
)


def _free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def _base_env(tmp_path: Path, *, isolate_path: bool = False) -> dict[str, str]:
    env = dict(os.environ)
    runtime_dir = tmp_path / "run"
    runtime_dir.mkdir(parents=True, exist_ok=True)
    with contextlib.suppress(OSError):
        runtime_dir.chmod(0o700)
    env["XDG_RUNTIME_DIR"] = str(runtime_dir)
    env["QT_QPA_PLATFORM"] = "offscreen"
    if isolate_path:
        if os.name == "nt":
            system_root = env.get("SystemRoot", r"C:\Windows")
            env["PATH"] = f"{system_root}\\System32;{system_root}"
        else:
            env["PATH"] = "/usr/bin:/bin"
    return env


def _cli_cmd(*args: str) -> list[str]:
    if PACKAGED_BIN:
        return [PACKAGED_BIN, *args]
    return [sys.executable, str(ROOT / "cli.py"), *args]


def _bundle_dir() -> Path | None:
    explicit = os.environ.get("ARIA2DM_BUNDLE_DIR")
    if explicit:
        return Path(explicit).resolve()
    if PACKAGED_BIN:
        return Path(PACKAGED_BIN).resolve().parent
    return None


def _wrapper(mode: str) -> list[str] | None:
    bundle = _bundle_dir()
    if bundle is None:
        return None
    if os.name == "nt":
        candidate = bundle / f"aria2dm-{mode}.cmd"
    else:
        candidate = bundle / f"aria2dm-{mode}"
    if not candidate.is_file():
        return None
    if os.name == "nt":
        return [os.environ.get("COMSPEC", "cmd.exe"), "/c", str(candidate)]
    return [str(candidate)]


def _gui_cmd() -> list[str]:
    explicit = os.environ.get("ARIA2DM_GUI_BIN")
    if explicit:
        return [explicit]
    wrapper = _wrapper("gui")
    if wrapper:
        return wrapper
    if PACKAGED_BIN:
        return [PACKAGED_BIN, "--aria2dm-mode", "gui"]
    return [sys.executable, "-m", "ui_qt.main"]


def _bridge_cmd() -> list[str]:
    explicit = os.environ.get("ARIA2DM_BRIDGE_BIN")
    if explicit:
        return [explicit]
    wrapper = _wrapper("bridge")
    if wrapper:
        return wrapper
    if PACKAGED_BIN:
        return [PACKAGED_BIN, "--aria2dm-mode", "bridge"]
    return [sys.executable, str(ROOT / "browser_bridge.py")]


def _state_path(env: dict[str, str]) -> Path:
    return Path(env["XDG_RUNTIME_DIR"]) / "runtime_state.json"


def _wait_for_state(env: dict[str, str], timeout: float = 30.0) -> dict[str, Any]:
    state_file = _state_path(env)
    deadline = time.monotonic() + timeout
    last_error = "runtime_state.json no apareció"
    while time.monotonic() < deadline:
        if state_file.is_file():
            try:
                data = json.loads(state_file.read_text(encoding="utf-8"))
                if isinstance(data, dict) and data.get("port") and data.get("token"):
                    return data
            except (OSError, json.JSONDecodeError) as exc:
                last_error = str(exc)
        time.sleep(0.1)
    raise AssertionError(f"Daemon no arrancó en {timeout}s: {last_error}")


def _terminate(proc: subprocess.Popen[Any]) -> None:
    if proc.poll() is not None:
        return
    with contextlib.suppress(OSError):
        if os.name == "nt":
            proc.terminate()
        else:
            os.killpg(os.getpgid(proc.pid), signal.SIGTERM)
    try:
        proc.wait(timeout=8)
    except subprocess.TimeoutExpired:
        with contextlib.suppress(OSError):
            if os.name == "nt":
                proc.kill()
            else:
                os.killpg(os.getpgid(proc.pid), signal.SIGKILL)
        with contextlib.suppress(subprocess.TimeoutExpired):
            proc.wait(timeout=5)


def _thread_daemon_script(port: int) -> str:
    return (
        "import asyncio, threading, time\n"
        "from core.main import run_daemon\n"
        "def _run():\n"
        f"    asyncio.run(run_daemon(preset='eco', port={port}))\n"
        "t = threading.Thread(target=_run, name='aria2dm-gui-daemon', daemon=True)\n"
        "t.start()\n"
        "while t.is_alive():\n"
        "    time.sleep(0.2)\n"
    )


def _spawn_daemon(env: dict[str, str], tmp_path: Path, port: int) -> tuple[subprocess.Popen[Any], Path]:
    log_path = tmp_path / "daemon.log"
    log_file = log_path.open("wb")
    if PACKAGED_BIN:
        cmd = _cli_cmd("daemon", "--preset", "eco", "--port", str(port))
        proc = subprocess.Popen(
            cmd,
            cwd=ROOT,
            env=env,
            stdout=log_file,
            stderr=subprocess.STDOUT,
            start_new_session=os.name != "nt",
        )
    else:
        script = _thread_daemon_script(port)
        proc = subprocess.Popen(
            [sys.executable, "-c", script],
            cwd=ROOT,
            env=env,
            stdout=log_file,
            stderr=subprocess.STDOUT,
            start_new_session=os.name != "nt",
        )
    log_file.close()
    return proc, log_path


def _run_json(cmd: list[str], env: dict[str, str], *, timeout: float = 45.0) -> dict[str, Any]:
    result = subprocess.run(
        cmd,
        cwd=ROOT,
        env=env,
        capture_output=True,
        text=True,
        timeout=timeout,
        check=False,
    )
    assert result.returncode == 0, f"{cmd} rc={result.returncode}\nstdout={result.stdout}\nstderr={result.stderr}"
    text = result.stdout.strip()
    try:
        parsed = json.loads(text)
    except json.JSONDecodeError as exc:
        raise AssertionError(f"Salida no JSON de {cmd}: {text!r}\nstderr={result.stderr}") from exc
    assert isinstance(parsed, dict)
    return parsed


def _frame(payload: dict[str, Any]) -> bytes:
    raw = json.dumps(payload).encode("utf-8")
    return struct.pack("<I", len(raw)) + raw


def _parse_frames(data: bytes) -> list[dict[str, Any]]:
    messages: list[dict[str, Any]] = []
    pos = 0
    while pos < len(data):
        assert pos + 4 <= len(data), "prefijo <I incompleto"
        (length,) = struct.unpack("<I", data[pos : pos + 4])
        pos += 4
        assert pos + length <= len(data), "payload incompleto"
        msg = json.loads(data[pos : pos + length].decode("utf-8"))
        assert isinstance(msg, dict)
        messages.append(msg)
        pos += length
    return messages


def _gui_available() -> bool:
    return bool(PACKAGED_BIN) or importlib.util.find_spec("PySide6") is not None


# ---------------------------------------------------------------------------
# Daemon real en hilo secundario (como aria2dm-gui)
# ---------------------------------------------------------------------------

def test_daemon_secondary_thread_no_set_wakeup_fd_error(tmp_path: Path) -> None:
    env = _base_env(tmp_path)
    port = _free_port()
    log_path = tmp_path / "thread_daemon.log"
    script = _thread_daemon_script(port)
    with log_path.open("wb") as log_file:
        proc = subprocess.Popen(
            [sys.executable, "-c", script],
            cwd=ROOT,
            env=env,
            stdout=log_file,
            stderr=subprocess.STDOUT,
            start_new_session=os.name != "nt",
        )
        try:
            state = _wait_for_state(env, timeout=20.0)
            assert int(state["port"]) == port
            time.sleep(0.5)
        finally:
            _terminate(proc)
    log = log_path.read_text(encoding="utf-8", errors="replace")
    assert "set_wakeup_fd" not in log, log
    assert "Traceback" not in log, log
    assert "RuntimeError" not in log, log


# ---------------------------------------------------------------------------
# CLI <-> Daemon <-> Bridge (WebSocket real + framing binario <I)
# ---------------------------------------------------------------------------

def test_cli_daemon_bridge_real_wiring(tmp_path: Path) -> None:
    env = _base_env(tmp_path)
    port = _free_port()
    proc, log_path = _spawn_daemon(env, tmp_path, port)
    try:
        state = _wait_for_state(env, timeout=20.0)
        assert state["port"] == port
        assert state["token"]

        # 1) CLI explain por WebSocket real (auth + additional_headers)
        explained = _run_json(_cli_cmd("explain", "https://example.com/file.iso"), env)
        assert "error" not in explained, explained
        explain_result = explained.get("result")
        assert isinstance(explain_result, dict)
        assert "reason" in explain_result
        assert "fallbacks" in explain_result
        assert explain_result.get("engine") in ("native_http", "aria2c")

        # 2) CLI add / list / cancel
        dest_dir = tmp_path / "downloads"
        dest_dir.mkdir()
        added = _run_json(
            _cli_cmd("add", "https://example.com/file.iso", "--dest", str(dest_dir), "--filename", "cli.iso"),
            env,
        )
        cli_task_id = added["result"]["task_id"]
        assert added["result"]["status"] == "added"

        listed = _run_json(_cli_cmd("list"), env)
        ids = {task["id"] for task in listed["result"]}
        assert cli_task_id in ids

        cancelled = _run_json(_cli_cmd("cancel", cli_task_id), env)
        assert cancelled["result"]["status"] == "error"

        # 3) browser_bridge.py: ping + add con framing binario <I real
        bridge_payload = _frame({"type": "ping"}) + _frame(
            {
                "type": "add",
                "url": "https://example.com/bridge-file.bin",
                "dest_dir": str(dest_dir),
                "suggested_filename": "bridge-file.bin",
            }
        )
        bridge_res = subprocess.run(
            _bridge_cmd(),
            cwd=ROOT,
            env=env,
            input=bridge_payload,
            capture_output=True,
            timeout=45.0,
            check=False,
        )
        assert bridge_res.returncode == 0, bridge_res.stderr.decode("utf-8", errors="replace")
        responses = _parse_frames(bridge_res.stdout)
        assert len(responses) == 2, responses
        ping_resp, add_resp = responses
        assert ping_resp.get("ok") is True
        assert ping_resp.get("daemon_running") is True
        assert add_resp.get("result", {}).get("status") == "added", add_resp
        bridge_task_id = add_resp["result"]["task_id"]

        listed2 = _run_json(_cli_cmd("list"), env)
        ids2 = {task["id"] for task in listed2["result"]}
        assert bridge_task_id in ids2
        assert cli_task_id in ids2

        log = log_path.read_text(encoding="utf-8", errors="replace")
        assert "set_wakeup_fd" not in log, log
        assert "Traceback" not in log, log
    finally:
        _terminate(proc)


# ---------------------------------------------------------------------------
# Descarga HTTP real en 127.0.0.1 + SHA-256 exacto
# ---------------------------------------------------------------------------

class _RangeHTTPServer(http.server.ThreadingHTTPServer):
    daemon_threads = True
    allow_reuse_address = True


def _make_range_handler(payload: bytes) -> type[http.server.BaseHTTPRequestHandler]:
    etag = '"' + hashlib.sha256(payload).hexdigest()[:16] + '"'

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, fmt: str, *args: Any) -> None:
            return

        def _send_head(self, content_length: int, status: int = 200, extra: dict[str, str] | None = None) -> None:
            self.send_response(status)
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Length", str(content_length))
            self.send_header("Accept-Ranges", "bytes")
            self.send_header("ETag", etag)
            self.send_header("Connection", "close")
            for key, value in (extra or {}).items():
                self.send_header(key, value)
            self.end_headers()

        def do_HEAD(self) -> None:
            self._send_head(len(payload))

        def do_GET(self) -> None:
            range_header = self.headers.get("Range")
            start, end = 0, len(payload) - 1
            status = 200
            extra: dict[str, str] = {}
            if range_header and range_header.startswith("bytes="):
                spec = range_header.split("=", 1)[1]
                first, _, last = spec.partition("-")
                try:
                    start = int(first)
                    end = int(last) if last else len(payload) - 1
                except ValueError:
                    start, end = 0, len(payload) - 1
                start = max(0, start)
                end = min(end, len(payload) - 1)
                status = 206
                extra["Content-Range"] = f"bytes {start}-{end}/{len(payload)}"
            body = payload[start : end + 1]
            self._send_head(len(body), status, extra)
            self.wfile.write(body)

    return Handler


@pytest.mark.asyncio
async def test_real_http_download_sha256_exact(tmp_path: Path) -> None:
    from core.engines.native_http_engine import NativeDynamicHttpEngine
    from schemas.models import Task

    payload = random.Random(2026).randbytes(300_000)
    expected_sha = hashlib.sha256(payload).hexdigest()
    server = _RangeHTTPServer(("127.0.0.1", 0), _make_range_handler(payload))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        port = server.server_address[1]
        url = f"http://127.0.0.1:{port}/e2e-file.bin"
        engine = NativeDynamicHttpEngine(preset="eco", min_split_size=16 * 1024, checkpoint_interval=0.2)
        task = Task(id="e2e-http", url=url, dest_dir=str(tmp_path), filename="e2e-file.bin")
        handle = await engine.start(task)
        await engine.wait(handle)

        assert handle.status == "complete", handle.status
        final_path = tmp_path / "e2e-file.bin"
        assert final_path.is_file()
        actual_sha = hashlib.sha256(final_path.read_bytes()).hexdigest()
        assert actual_sha == expected_sha
        if importlib.util.find_spec("blake3") is not None:
            import blake3

            assert handle.computed_hash == blake3.blake3(payload).hexdigest()
        else:
            assert handle.computed_hash == expected_sha
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5.0)


# ---------------------------------------------------------------------------
# SmartRouter enruta cada tipo de URL
# ---------------------------------------------------------------------------

def test_smart_router_routes_each_url_type() -> None:
    from core.engines.adapters.m3u8_adapter import M3u8Adapter
    from core.engines.adapters.torrent_adapter import TorrentAdapter
    from core.engines.aria2_engine import Aria2Engine
    from core.router import SmartRouter, reset_default_router

    router = SmartRouter()
    router.register(Aria2Engine(preset="eco"), "aria2c")
    router.register(M3u8Adapter(), "m3u8")
    router.register(TorrentAdapter(), "torrent")

    http_decision = router.analyze_task("https://example.com/file.iso")
    assert http_decision.engine is not None
    assert http_decision.engine.name == "aria2c"
    assert "scheme=http+https" in http_decision.reason

    magnet_decision = router.analyze_task("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567")
    assert magnet_decision.engine is not None
    assert magnet_decision.engine.name == "torrent"

    torrent_decision = router.analyze_task("https://example.com/ubuntu-24.04.torrent")
    assert torrent_decision.engine is not None
    assert torrent_decision.engine.name == "torrent"

    m3u8_decision = router.analyze_task("https://example.com/live/stream.m3u8")
    assert m3u8_decision.engine is not None
    assert m3u8_decision.engine.name == "m3u8"

    mime_decision = router.analyze_task("https://example.com/play", mime_type="application/x-mpegurl")
    assert mime_decision.engine is not None
    assert mime_decision.engine.name == "m3u8"

    reset_default_router()


# ---------------------------------------------------------------------------
# Sobres empaquetados (se ejecutan en CI package con ARIA2DM_BIN)
# ---------------------------------------------------------------------------

@pytest.mark.skipif(
    not (PACKAGED_BIN and sys.platform.startswith("linux")),
    reason="Solo con binario empaquetado en Linux (ARIA2DM_BIN)",
)
def test_packaged_linux_ldd_aria2c_uses_bundle_lib() -> None:
    bundle = _bundle_dir()
    assert bundle is not None
    aria2c = bundle / "bin" / "aria2c"
    assert aria2c.is_file(), f"falta {aria2c}"
    env = dict(os.environ)
    env.pop("LD_LIBRARY_PATH", None)
    result = subprocess.run(["ldd", str(aria2c)], capture_output=True, text=True, env=env, check=False)
    out = result.stdout
    assert result.returncode == 0, out + result.stderr
    assert "not found" not in out, out
    lib_dir = (bundle / "lib").resolve()

    def _resolved(soname: str) -> Path | None:
        line = next((ln for ln in out.splitlines() if soname in ln), None)
        assert line is not None, f"{soname} ausente en ldd: {out}"
        right = line.split("=>", 1)[1].strip().split()
        assert right and not right[0].startswith("not found"), line
        # ldd puede imprimir .../bin/../lib/...; canonicalizar antes de comparar.
        resolved = Path(right[0]).resolve()
        assert resolved.parent == lib_dir, f"{soname} no se resolvió en {lib_dir}: {line}"
        assert not str(resolved).startswith(("/usr/lib/", "/lib/")), line
        return resolved

    _resolved("libaria2.so.0")
    if any("libssh2.so.1" in line for line in out.splitlines()):
        _resolved("libssh2.so.1")


@pytest.mark.skipif(
    not (PACKAGED_BIN and sys.platform == "darwin"),
    reason="Solo con binario empaquetado en macOS (ARIA2DM_BIN)",
)
def test_packaged_macos_otool_no_homebrew() -> None:
    bundle = _bundle_dir()
    assert bundle is not None
    for name in ("ffmpeg", "aria2c"):
        binary = bundle / "bin" / name
        assert binary.is_file(), f"falta {binary}"
        result = subprocess.run(["otool", "-L", str(binary)], capture_output=True, text=True, check=False)
        assert result.returncode == 0, result.stderr
        assert "/opt/homebrew/" not in result.stdout, result.stdout
        assert "/usr/local/opt/" not in result.stdout, result.stdout


@pytest.mark.skipif(not PACKAGED_BIN, reason="Solo con binario empaquetado (ARIA2DM_BIN)")
def test_packaged_sidecars_json_all_bundled(tmp_path: Path) -> None:
    env = _base_env(tmp_path, isolate_path=True)
    env["HOME"] = str(tmp_path / "home")
    (tmp_path / "home").mkdir(exist_ok=True)
    data = _run_json(_cli_cmd("sidecars"), env, timeout=120.0)
    payload = data.get("result", data)
    assert isinstance(payload, dict)
    for name in SIDECAR_NAMES:
        info = payload.get(name)
        assert isinstance(info, dict), f"sidecar {name} ausente: {payload}"
        assert info.get("available") is True, f"{name} no disponible: {info}"
        assert info.get("origin") == "bundled", f"{name} origin incorrecto: {info}"
        version = info.get("version")
        assert isinstance(version, str) and version.strip(), f"{name} version inválida: {info}"
        lowered = version.lower()
        assert "error while loading" not in lowered, f"{name}: {version}"
        assert "not found" not in lowered, f"{name}: {version}"


@pytest.mark.skipif(not _gui_available(), reason="GUI requiere PySide6 o binario empaquetado")
def test_gui_smoke_test_zero_qml_warnings(tmp_path: Path) -> None:
    env = _base_env(tmp_path)
    env["HOME"] = str(tmp_path / "home")
    (tmp_path / "home").mkdir(exist_ok=True)
    result = subprocess.run(
        [*_gui_cmd(), "--offscreen", "--smoke-test"],
        cwd=ROOT,
        env=env,
        capture_output=True,
        text=True,
        timeout=90.0,
        check=False,
    )
    output = result.stdout + result.stderr
    assert result.returncode == 0, f"GUI smoke rc={result.returncode}\n{output}"
    for pattern in QML_WARNING_PATTERNS:
        assert pattern not in output, f"Warning/error QML detectado ({pattern}):\n{output}"


@pytest.mark.skipif(not _gui_available(), reason="GUI requiere PySide6 o binario empaquetado")
def test_gui_autostarts_daemon_in_background(tmp_path: Path) -> None:
    env = _base_env(tmp_path)
    env["HOME"] = str(tmp_path / "home")
    (tmp_path / "home").mkdir(exist_ok=True)
    log_path = tmp_path / "gui.log"
    with log_path.open("wb") as log_file:
        proc = subprocess.Popen(
            [*_gui_cmd(), "--offscreen"],
            cwd=ROOT,
            env=env,
            stdout=log_file,
            stderr=subprocess.STDOUT,
            start_new_session=os.name != "nt",
        )
        try:
            state = _wait_for_state(env, timeout=45.0)
            assert state["port"] and state["token"]
            time.sleep(0.5)
            assert proc.poll() is None, "aria2dm-gui terminó inesperadamente"
        finally:
            _terminate(proc)
    output = log_path.read_text(encoding="utf-8", errors="replace")
    for pattern in QML_WARNING_PATTERNS:
        assert pattern not in output, f"Warning/error en auto-arranque ({pattern}):\n{output}"
