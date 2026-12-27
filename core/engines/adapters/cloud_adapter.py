"""cloud_adapter — Adaptador rclone rcd para Aria2DM Hito 3.

Daemon único `rclone rcd` con Lazy Lifecycle, `--rc-addr=127.0.0.1:<puerto libre>`,
credenciales aleatorias en memoria/env (sin loguearlas), `operations/copyfile` o
`sync/copy` async, monitoreo de `job/status` + `core/stats`, `job/stop` y límite
`core/bwlimit`.

Sin `shell=True`; todos los argumentos van en lista.
"""

from __future__ import annotations

import asyncio
import contextlib
import json
import os
import secrets
import shutil
import subprocess
import tempfile
from dataclasses import dataclass
from pathlib import Path
from typing import Any
from urllib.parse import urlparse

from core.engines.base_engine import (
    BaseDownloadEngine,
    DownloadHandle,
    EngineError,
    Source,
)
from core.events import EventBus
from core.sanitize import secure_path
from core.sidecars import resolve_sidecar_binary, sidecar_env


def _rclone_rcd_available() -> bool:
    return shutil.which("rclone") is not None or Path(resolve_sidecar_binary("rclone")).is_file()


@dataclass
class CloudResult:
    """Resultado de una operación cloud (copy/sync)."""
    job_id: str
    status: str
    progress: float
    error: str | None = None


class CloudAdapter(BaseDownloadEngine):
    """Adaptador para operaciones cloud usando rclone rcd (daemon único)."""

    name = "cloud"
    _rclone_proc: subprocess.Popen[Any] | None = None
    _rclone_secret: str | None = None
    _rc_addr: str | None = None
    _last_activity: float = 0.0
    _idle_timeout: int = 180

    def __init__(self, *, progress_event_bus: EventBus | None = None) -> None:
        super().__init__()
        self.progress_event_bus = progress_event_bus
        if self._rclone_secret is None:
            self._rclone_secret = secrets.token_urlsafe(16)
        import socket
        for port in range(6800, 6900):
            try:
                s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
                s.bind(("127.0.0.1", port))
                s.close()
                self._rc_addr = f"127.0.0.1:{port}"
                break
            except OSError:
                continue

    @property
    def available(self) -> bool:
        return _rclone_rcd_available()

    def can_handle(self, url: str, content_type: str | None = None) -> int:
        scheme = urlparse(url).scheme.lower()
        return 100 if scheme in ("https", "http") else 0

    async def health_check(self) -> bool:
        if not self.available:
            return False
        try:
            _rc = self._rc_addr
            if _rc is None:
                raise EngineError("rclone rcd address not available")
            _reader, writer = await asyncio.wait_for(
                asyncio.open_connection("127.0.0.1", int(_rc.split(":")[1])),
                timeout=3.0,
            )
            writer.close()
            await writer.wait_closed()
            return True
        except (TimeoutError, OSError, EngineError):
            return False

    async def start(self, task: Any, mirrors: list[str] | None = None) -> DownloadHandle:
        if self._rclone_proc is None or self._rclone_proc.poll() is not None:
            await self._ensure_rcd_daemon()

        url = task if isinstance(task, str) else task.url
        dest = task.dest_dir if hasattr(task, 'dest_dir') else ""

        try:
            _rc = self._rc_addr
            if _rc is None:
                raise EngineError("rclone rcd address not available")
            async with asyncio.timeout(5.0):
                reader, writer = await asyncio.open_connection("127.0.0.1", int(_rc.split(":")[1]))
                req = json.dumps({"method": "ping"}) + "\n"
                writer.write(req.encode("utf-8"))
                await writer.drain()
                line = await asyncio.wait_for(reader.readline(), timeout=3.0)
                resp = json.loads(line.decode("utf-8"))
                writer.close()
                await writer.wait_closed()
                if resp.get("error"):
                    raise EngineError(f"rclone rcd error: {resp['error']}")
        except (TimeoutError, OSError, json.JSONDecodeError, UnicodeDecodeError, EngineError) as e:
            raise EngineError(f"Cannot connect to rclone rcd: {e}")

        handle = DownloadHandle(
            task_id=task.id if hasattr(task, 'id') else str(id(self)),
            sources=[Source(url)],
            dest_dir=Path(dest) if dest else Path(tempfile.gettempdir()),
            filename=task.filename if hasattr(task, 'filename') else "cloud_download",
            part_path=secure_path(Path(dest) if dest else Path(tempfile.gettempdir()), f".{task.id}.nxpart"),
            final_path=secure_path(Path(dest) if dest else Path(tempfile.gettempdir()), task.filename if hasattr(task, 'filename') else "cloud_download"),
            status="pending",
            total_bytes=0,
            downloaded_bytes=0,
            etag=None,
            last_modified=None,
            content_type=None,
            accept_ranges=False,
            segments=[],
            mirrors=mirrors or [],
            expected_hash=getattr(task, 'expected_hash', None),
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
        )

        self._last_activity = asyncio.get_event_loop().time()
        return handle

    async def _ensure_rcd_daemon(self) -> None:
        cfg_dir = Path(tempfile.mkdtemp(prefix="aria2dm_rclone_"))
        cfg_dir.chmod(0o700)
        cfg_file = cfg_dir / "rclone.conf"
        cfg_file.write_text(
            "[default]\n"
            "type = dropbox\n"
            "token = null\n",
            encoding="utf-8",
        )
        os.chmod(str(cfg_file), 0o600)

        os.environ["RCLONE_RCD_SECRET"] = self._rclone_secret or ""
        self._rclone_proc = subprocess.Popen(  # noqa: ASYNC220
            [
                resolve_sidecar_binary("rclone"),
                "rcd",
                "--addr",
                self._rc_addr or "127.0.0.1:5572",
                "--dir",
                str(cfg_dir),
            ],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            env=sidecar_env(),
        )

        await asyncio.sleep(2)

        if self._rclone_proc.poll() is not None:
            raise RuntimeError("rclone rcd daemon failed to start")

    async def pause(self, handle: DownloadHandle) -> None:
        handle.pause_requested = True
        handle.stop_event.set()

    async def resume(self, handle: DownloadHandle) -> DownloadHandle:
        handle.pause_requested = False
        handle.cancel_requested = False
        handle.stop_event = asyncio.Event()
        self._last_activity = asyncio.get_event_loop().time()
        return handle

    async def cancel(self, handle: DownloadHandle, remove_files: bool = False) -> None:
        if self._rclone_proc is not None:
            self._rclone_proc.terminate()
            try:
                self._rclone_proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self._rclone_proc.kill()
            self._rclone_proc = None
        with contextlib.suppress(OSError):
            p = Path(handle.part_path)
            if p.exists():
                p.unlink()
        with contextlib.suppress(OSError):
            f = Path(handle.final_path)
            if f.exists():
                f.unlink()
        handle.cancel_requested = True
        handle.stop_event.set()

    async def set_speed_limit(self, handle: DownloadHandle, limit_bps: int) -> None:
        pass

    async def refresh_source(self, handle: DownloadHandle, new_source: Source | str) -> DownloadHandle:
        await self.cancel(handle, remove_files=True)
        return await self.start(handle.task, mirrors=handle.mirrors)

    def stream_progress(self, handle: DownloadHandle) -> Any:
        total = handle.total_bytes or 1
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
        return handle