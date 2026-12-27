"""Tests del enrutamiento inteligente, probe HTTP, fallback en runtime y extensión."""
from __future__ import annotations

import asyncio
import base64
import hashlib
import http.server
import json
import os
import struct
import subprocess
import sys
import threading
from pathlib import Path
from typing import Any

import pytest

from core import router as router_mod
from core.engines.base_engine import DownloadHandle, EngineCapability, EngineError, ExpiredLinkError, Source
from core.router import (
    HTML_PAGE_MESSAGE,
    ProbeInfo,
    SmartRouter,
    engine_label,
)
from core.runner import TaskRunner
from core.storage import Storage


class FakeEngine:
    """Motor mínimo que cumple la interfaz usada por el router/runner."""

    name = "fake"
    capabilities = EngineCapability.NONE
    scheduler = None

    def __init__(self, name: str, *, healthy: bool = True, start_error: BaseException | None = None) -> None:
        self.name = name
        self.healthy = healthy
        self.start_error = start_error
        self.start_calls = 0
        self.paused = False
        self.cancelled = False

    async def health_check(self) -> bool:
        return self.healthy

    def can_handle(self, url: str, content_type: str | None = None) -> int:
        return 100

    async def start(self, task: Any, mirrors: list[str] | None = None) -> DownloadHandle:
        self.start_calls += 1
        if self.start_error is not None:
            raise self.start_error
        dest = Path(task.dest_dir)
        return DownloadHandle(
            task_id=task.id,
            sources=[Source(task.url)],
            dest_dir=dest,
            filename="fake.bin",
            part_path=dest / ".fake.nxpart",
            final_path=dest / "fake.bin",
            status="active",
            total_bytes=100,
            downloaded_bytes=0,
        )

    async def pause(self, handle: DownloadHandle) -> None:
        self.paused = True
        handle.status = "paused"

    async def resume(self, handle: DownloadHandle) -> DownloadHandle:
        handle.status = "active"
        return handle

    async def cancel(self, handle: DownloadHandle, remove_files: bool = False) -> None:
        self.cancelled = True
        handle.status = "error"

    async def set_speed_limit(self, handle: DownloadHandle, limit_bps: int) -> None:
        return None

    async def refresh_source(self, handle: DownloadHandle, new_source: Source | str) -> DownloadHandle:
        return handle

    def stream_progress(self, handle: DownloadHandle) -> Any:
        return {}

    async def wait(self, handle: DownloadHandle) -> DownloadHandle:
        if handle.status == "active":
            handle.downloaded_bytes = handle.total_bytes
            handle.status = "complete"
        return handle


@pytest.fixture(autouse=True)
def _isolate_router_state() -> Any:
    old_engines = dict(router_mod._ENGINES)
    old_cache: dict[str, bool] = {}
    router_mod._ENGINES.clear()
    router_mod.reset_default_router()
    yield
    router_mod._ENGINES.clear()
    router_mod._ENGINES.update(old_engines)
    router_mod.reset_default_router()
    del old_cache


def _register_all(router: SmartRouter) -> dict[str, FakeEngine]:
    engines = {
        "native_http": FakeEngine("native_http"),
        "aria2c": FakeEngine("aria2c"),
        "torrent": FakeEngine("torrent"),
        "cloud": FakeEngine("cloud"),
        "m3u8": FakeEngine("m3u8"),
        "yt_dlp": FakeEngine("yt_dlp"),
        "gallery": FakeEngine("gallery"),
    }
    for name, engine in engines.items():
        router.register_simple(engine, name)
    return engines


# ---------------------------------------------------------------------------
# Clasificación automática
# ---------------------------------------------------------------------------

def test_classification_vectors_all_url_types() -> None:
    router = SmartRouter()
    _register_all(router)

    d = router.analyze_task("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567")
    assert d.engine is not None and d.engine.name == "torrent"
    assert d.label == "libtorrent"
    assert "aria2c" in d.fallbacks
    assert d.chain[0] == "libtorrent"

    d = router.analyze_task("0123456789abcdef0123456789abcdef01234567")  # infohash
    assert d.engine is not None and d.engine.name == "torrent"

    d = router.analyze_task("https://example.com/ubuntu-24.04.torrent")
    assert d.engine is not None and d.engine.name == "torrent"

    d = router.analyze_task("rclone://gdrive/backup/file.iso")
    assert d.engine is not None and d.engine.name == "cloud"
    assert d.label == "rclone"

    for remote_url in ("gdrive:backup/file.iso", "s3:bucket/key.bin", "mega:folder/a.zip", "webdav:docs/x.pdf", "onedrive:photos/y.jpg"):
        d = router.analyze_task(remote_url)
        assert d.engine is not None and d.engine.name == "cloud", remote_url

    for url in ("ftp://example.com/file.bin", "sftp://example.com/file.bin", "ftps://example.com/file.bin", "https://example.com/archive.metalink", "https://example.com/archive.meta4"):
        d = router.analyze_task(url)
        assert d.engine is not None and d.engine.name == "aria2c", url
        assert "cloud" in d.fallbacks, f"{url} debe tener fallback rclone: {d.fallbacks}"

    d = router.analyze_task("https://cdn.example.com/live/master.m3u8")
    assert d.engine is not None and d.engine.name == "m3u8"
    assert d.chain[0] == "N_m3u8DL-RE (+FFmpeg)"
    assert "yt_dlp" in d.fallbacks

    d = router.analyze_task("https://cdn.example.com/live/manifest.mpd")
    assert d.engine is not None and d.engine.name == "m3u8"

    d = router.analyze_task("https://cdn.example.com/play", mime_type="application/vnd.apple.mpegurl")
    assert d.engine is not None and d.engine.name == "m3u8"

    d = router.analyze_task("https://www.youtube.com/watch?v=abc123")
    assert d.engine is not None and d.engine.name == "yt_dlp"
    assert d.extractor == "yt-dlp"

    d = router.analyze_task("https://www.deviantart.com/user/gallery/123")
    assert d.engine is not None and d.engine.name == "gallery"
    assert d.extractor == "gallery-dl"


def test_magnet_falls_back_to_aria2c_when_libtorrent_missing() -> None:
    router = SmartRouter()
    router.register_simple(FakeEngine("aria2c"), "aria2c")
    d = router.analyze_task("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567")
    assert d.engine is not None and d.engine.name == "aria2c"
    assert d.label == "libtorrent"


def test_preferred_engine_override_accepts_alias_and_label() -> None:
    router = SmartRouter()
    _register_all(router)
    for choice, expected in (("aria2c", "aria2c"), ("native", "native_http"), ("yt-dlp", "yt_dlp"), ("N_m3u8DL-RE", "m3u8")):
        d = router.analyze_task("https://example.com/file.bin", preferred_engine=choice)
        assert d.engine is not None and d.engine.name == expected, choice
        assert "override" in d.reason


def test_decide_with_fallbacks_skips_unhealthy_and_limits_hops() -> None:
    router = SmartRouter()
    torrent = FakeEngine("torrent", healthy=False)
    aria2 = FakeEngine("aria2c", healthy=True)
    native = FakeEngine("native_http", healthy=True)
    router.register(torrent, "torrent")
    router.register(aria2, "aria2c")
    router.register(native, "native_http")

    d = router.decide_with_fallbacks("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567")
    assert d.engine is aria2
    assert len(d.fallbacks) <= 2
    assert "fallback=aria2c" in d.reason


def test_decide_with_fallbacks_all_unhealthy_does_not_loop() -> None:
    router = SmartRouter()
    router.register(FakeEngine("torrent", healthy=False), "torrent")
    router.register(FakeEngine("aria2c", healthy=False), "aria2c")
    d = router.decide_with_fallbacks("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567")
    assert d.engine is not None
    assert "sin motores sanos" in d.reason
    assert d.fallbacks == []


# ---------------------------------------------------------------------------
# Probe HTTP real contra servidor local (rangos, sin rangos, HTML, 403)
# ---------------------------------------------------------------------------

def _make_handler() -> type[http.server.BaseHTTPRequestHandler]:
    payload = b"x" * 4096

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, fmt: str, *args: Any) -> None:
            return

        def _respond(self, status: int, body: bytes, ctype: str, extra: dict[str, str] | None = None) -> None:
            self.send_response(status)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(body)))
            for k, v in (extra or {}).items():
                self.send_header(k, v)
            self.send_header("Connection", "close")
            self.end_headers()
            if self.command != "HEAD":
                self.wfile.write(body)

        def do_HEAD(self) -> None:
            self._handle()

        def do_GET(self) -> None:
            self._handle()

        def _handle(self) -> None:
            from urllib.parse import urlsplit

            route = urlsplit(self.path).path
            if route == "/file.bin":
                rng = self.headers.get("Range")
                if rng:
                    self._respond(206, payload[:1], "application/octet-stream", {"Accept-Ranges": "bytes", "Content-Range": f"bytes 0-0/{len(payload)}"})
                else:
                    self._respond(200, payload, "application/octet-stream", {"Accept-Ranges": "bytes"})
                return
            if route == "/norange":
                self._respond(200, payload, "application/octet-stream")
                return
            if route == "/page":
                self._respond(200, b"<html><body>mediafire</body></html>", "text/html; charset=utf-8")
                return
            if route == "/forbidden":
                self._respond(403, b"no", "text/plain")
                return
            self._respond(404, b"nope", "text/plain")

    return Handler


@pytest.fixture()
def local_http() -> Any:
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), _make_handler())
    server.daemon_threads = True
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    yield f"http://127.0.0.1:{server.server_address[1]}"
    server.shutdown()
    server.server_close()
    thread.join(timeout=5)


def test_probe_ranges_selects_native_http_with_fallbacks(local_http: str) -> None:
    router = SmartRouter()
    _register_all(router)
    d = asyncio.run(router.analyze_task_async(f"{local_http}/file.bin"))
    assert d.engine is not None and d.engine.name == "native_http"
    assert d.label.startswith("Motor Nativo")
    assert "ranges-ok" in d.reason
    assert "aria2c" in d.fallbacks
    assert d.error is None


def test_probe_without_ranges_selects_aria2c_fallback_native(local_http: str) -> None:
    router = SmartRouter()
    _register_all(router)
    d = asyncio.run(router.analyze_task_async(f"{local_http}/norange"))
    assert d.engine is not None and d.engine.name == "aria2c"
    assert "sin-rangos" in d.reason
    assert "native_http" in d.fallbacks


def test_probe_html_is_rejected_with_clear_spanish_message(local_http: str) -> None:
    router = SmartRouter()
    _register_all(router)
    d = asyncio.run(router.analyze_task_async(f"{local_http}/page?action=check"))
    assert d.engine is None
    assert d.error == HTML_PAGE_MESSAGE
    assert "página web HTML" in d.error
    assert "no un archivo directo" in d.error


def test_probe_403_uses_curl_cffi_when_available_then_aria2c(local_http: str, monkeypatch: pytest.MonkeyPatch) -> None:
    router = SmartRouter()
    _register_all(router)

    monkeypatch.setattr("core.engines.http_transport.curl_cffi_available", lambda: False)
    d = asyncio.run(router.analyze_task_async(f"{local_http}/forbidden"))
    assert d.engine is not None and d.engine.name == "aria2c"
    assert "curl_cffi→aria2c" in d.reason

    monkeypatch.setattr("core.engines.http_transport.curl_cffi_available", lambda: True)
    d2 = asyncio.run(router.analyze_task_async(f"{local_http}/forbidden"))
    assert d2.engine is not None and d2.engine.name == "native_http"
    assert d2.transport == "curl_cffi"
    assert "aria2c" in d2.fallbacks


def test_analyze_task_sync_with_injected_probe_info() -> None:
    router = SmartRouter()
    _register_all(router)
    probe = ProbeInfo(reachable=True, status=206, content_type="application/octet-stream", accept_ranges=True, total_size=10)
    d = router.analyze_task("https://example.com/file.bin", probe=probe)
    assert d.engine is not None and d.engine.name == "native_http"
    html = ProbeInfo(reachable=True, status=200, content_type="text/html")
    d_html = router.analyze_task("https://example.com/watch", probe=html)
    assert d_html.engine is None and d_html.error == HTML_PAGE_MESSAGE


def test_engine_labels_include_fallback_chain() -> None:
    assert engine_label("m3u8") == "N_m3u8DL-RE (+FFmpeg)"
    assert engine_label("native_http") == "Motor Nativo (work-stealing)"
    assert engine_label("torrent") == "libtorrent"
    assert engine_label("cloud") == "rclone"


# ---------------------------------------------------------------------------
# Fallback automático en tiempo de ejecución (TaskRunner)
# ---------------------------------------------------------------------------

@pytest.mark.asyncio
async def test_runner_runtime_fallback_chain_visible(tmp_path: Path) -> None:
    storage = Storage(tmp_path / "db.sqlite", preset="eco")
    storage.start()
    try:
        router = SmartRouter()
        m3u8 = FakeEngine("m3u8", start_error=EngineError("N_m3u8DL-RE binario no disponible"))
        yt_dlp = FakeEngine("yt_dlp")
        router.register_simple(m3u8, "m3u8")
        router.register_simple(yt_dlp, "yt_dlp")

        runner = TaskRunner(storage, preset="eco")
        runner.router = router
        runner._engines = {"m3u8": m3u8, "yt_dlp": yt_dlp}
        await storage.add_task("t-fb", "https://cdn.example.com/live/master.m3u8", str(tmp_path), "video.mp4")
        runner.submit("t-fb")
        for _ in range(80):
            task = await storage.get_task("t-fb")
            if task and task["status"] in ("complete", "error", "expired_link"):
                break
            await asyncio.sleep(0.05)
        task = await storage.get_task("t-fb")
        assert task is not None
        assert task["status"] == "complete", task
        assert m3u8.start_calls == 1
        assert yt_dlp.start_calls == 1
        assert task["engine"] == "yt_dlp"
        assert task["engine_chain"] == "Auto: N_m3u8DL-RE → FFmpeg → yt-dlp", task["engine_chain"]
    finally:
        await storage.close()


@pytest.mark.asyncio
async def test_runner_does_not_fallback_on_expired_link_or_drm(tmp_path: Path) -> None:
    storage = Storage(tmp_path / "db.sqlite", preset="eco")
    storage.start()
    try:
        router = SmartRouter()
        primary = FakeEngine("m3u8", start_error=ExpiredLinkError("HTTP 403: link expired"))
        backup = FakeEngine("yt_dlp")
        router.register_simple(primary, "m3u8")
        router.register_simple(backup, "yt_dlp")
        runner = TaskRunner(storage, preset="eco")
        runner.router = router
        runner._engines = {"m3u8": primary, "yt_dlp": backup}
        await storage.add_task("t-exp", "https://cdn.example.com/live/master.m3u8", str(tmp_path), "video.mp4")
        runner.submit("t-exp")
        for _ in range(60):
            task = await storage.get_task("t-exp")
            if task and task["status"] in ("complete", "error", "expired_link"):
                break
            await asyncio.sleep(0.05)
        task = await storage.get_task("t-exp")
        assert task is not None
        assert task["status"] == "expired_link", task
        assert primary.start_calls == 1
        assert backup.start_calls == 0, "No debe reintentar con otro motor si el enlace expiró (403)"
    finally:
        await storage.close()


# ---------------------------------------------------------------------------
# Extensión: ID fijo y puente con stdout puro
# ---------------------------------------------------------------------------

REPO = Path(__file__).resolve().parent.parent


def _extension_id_from_key(key_b64: str) -> str:
    digest = hashlib.sha256(base64.b64decode(key_b64)).hexdigest()[:32]
    return "".join(chr(ord("a") + int(ch, 16)) for ch in digest)


def test_chromium_manifest_key_matches_installed_host_id() -> None:
    from core.browser_hosts import (
        DEFAULT_CHROMIUM_EXT_ID,
        DEFAULT_FIREFOX_EXT_ID,
        build_host_manifest,
    )

    chromium = json.loads((REPO / "extension" / "manifest.chromium.json").read_text(encoding="utf-8"))
    assert "key" in chromium and isinstance(chromium["key"], str) and len(chromium["key"]) > 100
    derived = _extension_id_from_key(chromium["key"])
    assert derived == DEFAULT_CHROMIUM_EXT_ID, f"ID del manifiesto {derived} != host {DEFAULT_CHROMIUM_EXT_ID}"
    chromium_manifest = build_host_manifest("chromium", "/opt/aria2dm/aria2dm-bridge")
    assert chromium_manifest["allowed_origins"] == [f"chrome-extension://{DEFAULT_CHROMIUM_EXT_ID}/"]

    firefox = json.loads((REPO / "extension" / "manifest.firefox.json").read_text(encoding="utf-8"))
    gecko_id = firefox["browser_specific_settings"]["gecko"]["id"]
    assert gecko_id == DEFAULT_FIREFOX_EXT_ID
    firefox_manifest = build_host_manifest("firefox", "/opt/aria2dm/aria2dm-bridge")
    assert firefox_manifest["allowed_extensions"] == [gecko_id]
    # La clave privada nunca debe estar en el repo (ignorando dependencias instaladas).
    ignored_dirs = {".venv", "node_modules", ".git", ".mypy_cache", ".ruff_cache"}
    repo_pems = [p for p in REPO.rglob("*.pem") if not ignored_dirs.intersection(p.parts)]
    assert not repo_pems, f"Clave privada .pem en el repo: {repo_pems}"


def test_install_browser_hosts_writes_same_ids(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    from core.browser_hosts import DEFAULT_CHROMIUM_EXT_ID, DEFAULT_FIREFOX_EXT_ID, install_browser_hosts

    home = tmp_path / "home"
    (home / ".config" / "google-chrome").mkdir(parents=True)
    (home / ".mozilla").mkdir(parents=True)
    local_app = tmp_path / "localappdata"
    monkeypatch.setenv("LOCALAPPDATA", str(local_app))
    monkeypatch.setattr("core.browser_hosts._register_windows_registry", lambda *a, **k: None)
    result = install_browser_hosts(dry_run=False, home=home)
    assert result["written"]
    search_root = local_app if sys.platform == "win32" else home
    hosts = list(search_root.rglob("com.aria2dm.bridge*.json"))
    assert hosts
    # Clasificar por contenido (los directorios cambian entre Linux/macOS/Windows).
    chromium_hosts = []
    firefox_hosts = []
    for host_file in hosts:
        data = json.loads(host_file.read_text(encoding="utf-8"))
        if "allowed_origins" in data:
            chromium_hosts.append(data)
        elif "allowed_extensions" in data:
            firefox_hosts.append(data)
    assert chromium_hosts and firefox_hosts, f"manifiestos insuficientes: {hosts}"
    c_json = chromium_hosts[0]
    f_json = firefox_hosts[0]
    assert c_json["allowed_origins"] == [f"chrome-extension://{DEFAULT_CHROMIUM_EXT_ID}/"]
    assert f_json["allowed_extensions"] == [DEFAULT_FIREFOX_EXT_ID]
    assert c_json.get("path")


def _frame(payload: dict[str, Any]) -> bytes:
    raw = json.dumps(payload).encode("utf-8")
    return struct.pack("<I", len(raw)) + raw


def _parse_frames(data: bytes) -> list[dict[str, Any]]:
    messages: list[dict[str, Any]] = []
    pos = 0
    while pos < len(data):
        assert pos + 4 <= len(data), f"prefijo <I incompleto: {data!r}"
        (length,) = struct.unpack("<I", data[pos : pos + 4])
        pos += 4
        assert pos + length <= len(data), "payload incompleto"
        messages.append(json.loads(data[pos : pos + length].decode("utf-8")))
        pos += length
    return messages


def test_browser_bridge_stdout_is_pure_frames(tmp_path: Path) -> None:
    runtime_dir = tmp_path / "run"
    runtime_dir.mkdir()
    env = dict(os.environ)
    env["XDG_RUNTIME_DIR"] = str(runtime_dir)
    env["PYTHONPATH"] = str(REPO)
    payload = _frame({"type": "ping"}) + struct.pack("<I", 7) + b"notjson"
    proc = subprocess.run(
        [sys.executable, str(REPO / "browser_bridge.py")],
        cwd=str(REPO),
        env=env,
        input=payload,
        capture_output=True,
        timeout=30,
        check=False,
    )
    assert proc.returncode == 0, proc.stderr.decode("utf-8", errors="replace")
    frames = _parse_frames(proc.stdout)
    assert len(frames) == 2, frames
    assert frames[0]["ok"] is False
    assert frames[0]["daemon_running"] is False
    assert frames[0]["code"] == "daemon_down"
    assert frames[1]["ok"] is False and frames[1]["code"] == "bad_json"
    # Cualquier log debe ir a stderr, nunca intercalado en stdout.
    assert b"WARNING" not in proc.stdout and b"ERROR" not in proc.stdout
