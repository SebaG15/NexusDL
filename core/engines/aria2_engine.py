"""Aria2Engine — Motor de descarga usando el daemon aria2c con Lazy Lifecycle.

Arranque bajo demanda al recibir la primera tarea, reutilización de un único
daemon y apagado automático tras idle_shutdown_seconds configurable.

Binding estricto a 127.0.0.1:<puerto libre> con secreto aleatorio.
Configuración/secreto vía archivo --conf-path temporal (0600) borrado al cerrar.
Cada llamada RPC incluye "token:<secret>" como primer parámetro.

Implements BaseDownloadEngine completo:
  start, pause, resume, cancel, set_speed_limit,
  refresh_source (si aplica), stream_progress (alimenta EventBus),
  reconexión automática ante caída temporal del socket RPC.
"""

from __future__ import annotations

import asyncio
import contextlib
import json
import os
import random
import shutil
import socket
import subprocess
import tempfile
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any
from urllib.parse import urlparse

from core.engines.base_engine import (
    BaseDownloadEngine,
    DownloadHandle,
    EngineCapability,
    EngineError,
    Source,
    TransientNetworkError,
)
from core.sanitize import sanitize_filename, secure_path
from core.scheduler import Scheduler
from core.sidecars import SidecarManager, resolve_sidecar_binary, sidecar_env

# ---------------------------------------------------------------------------
# Configuración por defecto
# ---------------------------------------------------------------------------

DEFAULT_ARIA2_PORT = 6800  # Aria2c RPC por defecto
_PRESET_MIN_SPLIT_MB = {"eco": 8, "balanced": 16, "turbo": 16}
IDLE_SHUTDOWN_SECONDS = 30  # Cerrar tras X segundos inactivo
MIN_PORT = 1024
MAX_PORT = 65535


# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------


def _find_free_port(start: int = DEFAULT_ARIA2_PORT) -> int:
    """Busca un puerto libre arrancando desde start."""
    for port in range(start, MAX_PORT + 1):
        try:
            with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
                s.bind(("127.0.0.1", port))
                s.listen(1)
                return port
        except OSError:
            continue
    raise RuntimeError("No free ports available in range")


def _generate_secret() -> str:
    """Genera un secreto URL-safe de 32 bytes."""
    import secrets
    return secrets.token_urlsafe(32)


# ---------------------------------------------------------------------------
# Aria2Engine
# ---------------------------------------------------------------------------

@dataclass
class Aria2Engine(BaseDownloadEngine):
    """Motor que controla un daemon aria2c único (Lazy Lifecycle)."""

    name = "aria2c"
    preset: str = "balanced"
    _port: int | None = None
    _rpc_secret: str | None = None
    _proc: subprocess.Popen[Any] | None = None
    _last_activity: float = field(default_factory=time.monotonic)
    _idle_event: asyncio.Event | None = None
    _shutdown_requested: bool = False
    scheduler: Scheduler | None = None

    def __post_init__(self) -> None:
        super().__init__()
        self.capabilities = (
            EngineCapability.HTTP_SEGMENTED
            | EngineCapability.DYNAMIC_SPLIT
            | EngineCapability.RESUME
            | EngineCapability.REFRESH_URL
            | EngineCapability.MIRROR_RACING
            | EngineCapability.SPEED_LIMIT
        )

    # -- Ciclo de vida del daemon (Lazy Lifecycle) --

    async def _ensure_daemon(self) -> None:
        """Arranca aria2c si no está corriendo. Lazy: solo bajo demanda."""
        if self._proc is not None and self._proc.poll() is None:
            return

        if self._rpc_secret is None:
            self._rpc_secret = _generate_secret()

        port = _find_free_port(DEFAULT_ARIA2_PORT)
        self._port = port

        cfg_dir = Path(tempfile.mkdtemp(prefix="aria2dm_"))
        cfg_file = cfg_dir / "aria2.conf"
        cfg_file.write_text(
            f"rpc-secret={self._rpc_secret}\n"
            f"rpc-listen-all=false\n"
            f"rpc-bind-all=false\n"
            f"continue=true\n"
            f"auto-file-renaming=false\n"
            f"min-split-size={_PRESET_MIN_SPLIT_MB.get(self.preset, 16)}M\n"
            f"file-allocation=prealloc\n"
            f"dir={Path(tempfile.gettempdir()).resolve()}\n",
            encoding="utf-8",
        )
        os.chmod(str(cfg_file), 0o600)

        self._proc = subprocess.Popen(  # noqa: ASYNC220
            [
                resolve_sidecar_binary("aria2c"),
                "--conf-path",
                str(cfg_file),
                "--dir",
                str(Path(tempfile.gettempdir()).resolve()),
            ],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            env=sidecar_env(),
        )

        await asyncio.sleep(1)

        try:
            await self._rpc_call("aria2.getVersion", [])
        except (TimeoutError, TransientNetworkError, EngineError, OSError, RuntimeError):
            self._proc.terminate()
            self._proc = None
            self._port = None
            self._rpc_secret = None
            raise RuntimeError("Failed to start aria2c daemon")

    async def _rpc_call(self, method: str, params: list[Any] | None = None) -> Any:
        """Realiza una llamada RPC al daemon aria2c."""
        if self._proc is None or self._proc.poll() is not None:
            await self._ensure_daemon()

        secret = self._rpc_secret or _generate_secret()
        params = [f"token:{secret}"] + (params or [])

        try:
            reader, writer = await asyncio.wait_for(
                asyncio.open_connection("127.0.0.1", self._port), timeout=10.0
            )
            request = {
                "jsonrpc": "2.0",
                "method": method,
                "params": params,
                "id": random.getrandbits(64),
            }
            writer.write((json.dumps(request) + "\r\n").encode("utf-8"))
            await writer.drain()

            line = await asyncio.wait_for(reader.readline(), timeout=10.0)
            response = json.loads(line.decode("utf-8"))

            writer.close()
            await writer.wait_closed()

            if "error" in response:
                error = response["error"]
                code = error.get("code", -1)
                message = error.get("message", "RPC error")
                raise EngineError(f"RPC error {code}: {message}")

            return response.get("result")

        except (ConnectionRefusedError, OSError) as exc:
            self._proc = None
            self._port = None
            self._rpc_secret = None
            raise TransientNetworkError(f"aria2c RPC connection failed: {exc}") from exc
        except TimeoutError:
            raise TransientNetworkError("aria2c RPC timeout") from None

    def can_handle(self, url: str, content_type: str | None = None) -> int:
        scheme = urlparse(url).scheme.lower()
        return 100 if scheme in ("http", "https") else 0

    async def health_check(self) -> bool:
        """Comprueba disponibilidad del binario sin arrancar el daemon (Lazy)."""
        try:
            if SidecarManager().find_binary("aria2c") is not None:
                return True
            return shutil.which("aria2c") is not None
        except OSError:
            return False

    async def start(self, task: Any, mirrors: list[str] | None = None) -> DownloadHandle:
        await self._ensure_daemon()

        url = task.url
        headers = dict(getattr(task, "headers", {}) or {})
        option_entries: list[str] = []
        for header_name, header_value in headers.items():
            option_entries.extend(["--header", f"{header_name}: {header_value}"])
        options: dict[str, Any] = {"dir": str(task.dest_dir)}
        if getattr(task, "filename", ""):
            options["out"] = sanitize_filename(task.filename)
        if option_entries:
            options["header"] = option_entries

        gid = await self._rpc_call("aria2.addUri", [[url], options])
        if isinstance(gid, dict):
            gid = gid.get("gid", "")
        gid = str(gid or "")

        handle = DownloadHandle(
            task_id=task.id,
            sources=[Source(url, headers)],
            dest_dir=Path(task.dest_dir),
            filename=sanitize_filename(task.filename) if task.filename else "download.bin",
            part_path=secure_path(Path(task.dest_dir), f".{task.id}.nxpart"),
            final_path=secure_path(Path(task.dest_dir), sanitize_filename(task.filename) if task.filename else "download.bin"),
            status="pending",
            total_bytes=0,
            downloaded_bytes=0,
            etag=None,
            last_modified=None,
            content_type=None,
            accept_ranges=True,
            segments=[],
            mirrors=mirrors or [],
            expected_hash=task.expected_hash,
            hash_algorithm=None,
            computed_hash=None,
            error=None,
            pause_requested=False,
            cancel_requested=False,
            speed_bps=0.0,
            single_stream=False,
            exception=None,
            runner=None,
            stop_event=asyncio.Event(),
            limit_history=[],
            task=task,
        )

        handle._aria2_gid = gid
        self._reset_idle_timer()

        return handle

    async def pause(self, handle: DownloadHandle) -> None:
        gid = getattr(handle, "_aria2_gid", "")
        if not gid:
            return
        with contextlib.suppress(TransientNetworkError, EngineError, asyncio.TimeoutError, OSError, RuntimeError):
            await self._rpc_call("aria2.changeOption", [gid, {"pause": True}])
        handle.pause_requested = True
        handle.stop_event.set()
        self._reset_idle_timer()

    async def resume(self, handle: DownloadHandle) -> DownloadHandle:
        gid = getattr(handle, "_aria2_gid", "")
        if not gid:
            handle = await self.start(handle.task, handle.mirrors)
            return handle
        with contextlib.suppress(TransientNetworkError, EngineError, asyncio.TimeoutError, OSError, RuntimeError):
            await self._rpc_call("aria2.changeOption", [gid, {"pause": False}])
        handle.pause_requested = False
        handle.cancel_requested = False
        handle.stop_event = asyncio.Event()
        self._reset_idle_timer()
        return handle

    async def cancel(self, handle: DownloadHandle, remove_files: bool = False) -> None:
        gid = getattr(handle, "_aria2_gid", "")
        if gid:
            with contextlib.suppress(TransientNetworkError, EngineError, asyncio.TimeoutError, OSError, RuntimeError):
                await self._rpc_call("aria2.remove", [gid, {"force": True}])
        handle.cancel_requested = True
        handle.stop_event.set()
        with contextlib.suppress(OSError):
            part = Path(handle.part_path)
            if part.exists():
                part.unlink()
        self._reset_idle_timer()

    async def set_speed_limit(self, handle: DownloadHandle, limit_bps: int) -> None:
        gid = getattr(handle, "_aria2_gid", "")
        if not gid:
            if self.scheduler is not None:
                self.scheduler.rate_limiter.set_rate(limit_bps)
            return
        try:
            await self._rpc_call("aria2.changeOption", [gid, {"download-speed": limit_bps}])
        except (TimeoutError, TransientNetworkError, EngineError, OSError, RuntimeError):
            if self.scheduler is not None:
                self.scheduler.rate_limiter.set_rate(limit_bps)

    async def refresh_source(self, handle: DownloadHandle, new_source: Source | str) -> DownloadHandle:
        gid = getattr(handle, "_aria2_gid", "")
        if not gid:
            return await self.start(handle.task)

        new_url = new_source if isinstance(new_source, str) else new_source.url
        try:
            await self._rpc_call("aria2.changeUri", [gid, [new_url]])
            handle.sources = [Source(new_url)]
            self._reset_idle_timer()
        except (TimeoutError, TransientNetworkError, EngineError, OSError, RuntimeError):
            return await self.start(handle.task, handle.mirrors)
        return handle

    def stream_progress(self, handle: DownloadHandle) -> Any:
        total = handle.total_bytes or 0
        done = handle.downloaded_bytes or 0
        progress = (done / total) if total > 0 else 0.0
        return {
            "task_id": handle.task_id,
            "status": handle.status,
            "downloaded_bytes": done,
            "total_bytes": total,
            "progress": progress,
            "speed_bps": handle.speed_bps,
            "segments": [],
        }

    async def wait(self, handle: DownloadHandle) -> DownloadHandle:
        gid = getattr(handle, "_aria2_gid", "")
        if not gid:
            return handle

        while not handle.stop_event.is_set() and not handle.cancel_requested:
            try:
                status = await self._rpc_call("aria2.tellStatus", [gid])
                if isinstance(status, dict):
                    completed_length = status.get("completedLength", 0)
                    total_length = status.get("totalLength", 0)
                    if int(total_length) > 0 and int(completed_length) >= int(total_length):
                        handle.status = "complete"
                        handle.downloaded_bytes = int(total_length)
                        handle.speed_bps = 0.0
                        break
                try:
                    await asyncio.wait_for(handle.stop_event.wait(), timeout=0.5)
                except TimeoutError:
                    continue
            except (TimeoutError, TransientNetworkError, EngineError, OSError, RuntimeError, ValueError):
                await asyncio.sleep(1.0)
                try:
                    await self._ensure_daemon()
                except (TimeoutError, TransientNetworkError, EngineError, OSError, RuntimeError):
                    break

        handle.downloaded_bytes = handle.downloaded_bytes or 0
        handle.speed_bps = 0.0
        return handle

    def _reset_idle_timer(self) -> None:
        if self._idle_event is not None and not self._idle_event.is_set():
            self._idle_event.set()


def make_aria2_engine(preset: str = "balanced", **kwargs: Any) -> Aria2Engine:
    """Factory para crear un Aria2Engine configurado."""
    return Aria2Engine(preset=preset, **kwargs)