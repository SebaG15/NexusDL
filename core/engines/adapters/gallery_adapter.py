"""gallery_adapter — Adaptador gallery-dl para Aria2DM Hito 3.

Progreso/salida estructurada, destino sanitizado y degradación elegante.

Siempre lista de argumentos para subprocess (cero `shell=True`).
"""

from __future__ import annotations

import asyncio
import contextlib
import importlib.util
import json
import subprocess
import tempfile
from pathlib import Path
from typing import Any
from urllib.parse import urlparse

from core.engines.base_engine import (
    BaseDownloadEngine,
    DownloadHandle,
    EngineError,
    ExpiredLinkError,
    Source,
)
from core.events import EventBus
from core.sanitize import sanitize_filename, secure_path
from core.sidecars import SidecarManager, resolve_sidecar_binary, sidecar_env


def _gallery_dl_available() -> bool:
    try:
        if importlib.util.find_spec("gallery_dl") is not None:
            return True
        return SidecarManager().find_binary("gallery-dl") is not None
    except (ImportError, AttributeError, ValueError, OSError):
        return False


class GalleryAdapter(BaseDownloadEngine):
    """Adaptador para galerías de imágenes usando gallery-dl."""

    name = "gallery"
    _available: bool | None = None

    def __init__(self, *, progress_event_bus: EventBus | None = None) -> None:
        super().__init__()
        self.progress_event_bus: EventBus | None = progress_event_bus

    @property
    def available(self) -> bool:
        if self._available is None:
            self._available = _gallery_dl_available()
        return self._available

    async def health_check(self) -> bool:
        return self.available

    def can_handle(self, url: str, content_type: str | None = None) -> int:
        scheme = urlparse(url).scheme.lower()
        return 100 if scheme in ("https", "http") else 0

    async def start(self, task: Any, mirrors: list[str] | None = None) -> DownloadHandle:
        if not self.available:
            raise EngineError(
                "gallery-dl not available; cannot start GalleryAdapter. "
                "Install gallery-dl to proceed."
            )

        url = task if isinstance(task, str) else task.url

        tmp_out = Path(tempfile.mkdtemp(prefix="aria2dm_gallery_")) / "meta.json"
        tmp_out.touch(mode=0o600, exist_ok=True)

        try:
            proc = await asyncio.create_subprocess_exec(
                resolve_sidecar_binary("gallery-dl"),
                "--metadata",
                "--json",
                "--output",
                str(tmp_out),
                "--progress",
                "bar",
                url,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                env=sidecar_env(),
            )
            _stdout, stderr = await asyncio.wait_for(proc.communicate(), timeout=60.0)

            if proc.returncode != 0:
                err_msg = stderr.decode("utf-8", errors="replace")[:300]
                if b"This content is unavailable" in stderr or "unavailable" in err_msg.lower():
                    raise ExpiredLinkError("Gallery content unavailable or expired")
                raise EngineError(f"gallery-dl error (rc={proc.returncode}): {err_msg}")

            if not tmp_out.exists():
                raise EngineError("gallery-dl did not produce metadata JSON")

            data = json.loads(tmp_out.read_text(encoding="utf-8"))

            with contextlib.suppress(OSError):
                tmp_out.unlink(missing_ok=True)

            title = data.get("title", "gallery")
            items = data.get("items", [])
            first_item = items[0] if items else {}
            ext = first_item.get("ext", "jpg")
            url_first = first_item.get("url", url)

            handle = DownloadHandle(
                task_id=task.id if hasattr(task, 'id') else str(id(data)),
                sources=[Source(url_first)],
                dest_dir=Path(task.dest_dir) if hasattr(task, 'dest_dir') else Path(tempfile.gettempdir()),
                filename=sanitize_filename(title) + "." + ext if ext else sanitize_filename(title),
                part_path=secure_path(Path(task.dest_dir) if hasattr(task, 'dest_dir') else Path(tempfile.gettempdir()), f".{task.id}.nxpart"),
                final_path=secure_path(Path(task.dest_dir) if hasattr(task, 'dest_dir') else Path(tempfile.gettempdir()), sanitize_filename(title) + "." + ext if ext else sanitize_filename(title)),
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

            if self.progress_event_bus is not None:
                payload = {
                    "task_id": handle.task_id,
                    "status": handle.status,
                    "downloaded_bytes": handle.downloaded_bytes,
                    "total_bytes": handle.total_bytes,
                    "progress": 0.0,
                    "speed_bps": 0.0,
                    "segments": [],
                    "extra": {"title": title, "items": len(items)},
                }
                asyncio.create_task(self.progress_event_bus.emit("task.progress", payload))

            return handle

        except ExpiredLinkError:
            with contextlib.suppress(OSError):
                tmp_out.unlink(missing_ok=True)
            raise
        except EngineError:
            with contextlib.suppress(OSError):
                tmp_out.unlink(missing_ok=True)
            raise
        except (TimeoutError, OSError, json.JSONDecodeError, UnicodeDecodeError, subprocess.SubprocessError, RuntimeError) as exc:
            with contextlib.suppress(OSError):
                tmp_out.unlink(missing_ok=True)
            raise EngineError(f"Unexpected error in gallery adapter: {exc}") from exc

    async def pause(self, handle: DownloadHandle) -> None:
        handle.pause_requested = True
        handle.stop_event.set()

    async def resume(self, handle: DownloadHandle) -> DownloadHandle:
        handle.status = "paused"
        return handle

    async def cancel(self, handle: DownloadHandle, remove_files: bool = False) -> None:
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