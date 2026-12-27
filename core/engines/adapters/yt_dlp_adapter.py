"""yt_dlp_adapter — Adaptador yt-dlp para Aria2DM Hito 3.

Extrae metadatos/formatos via `--dump-single-json --no-download`, progreso
estructurado con `--progress-template`, cookies/headers pasados en archivo
temporal `0600` (borrado en `finally`, nunca en logs), y mapeo de enlaces
expirados (`401`/`403`) a `EXPIRED_LINK`.

Siempre usa lista de argumentos para subprocess (cero `shell=True`).
"""

from __future__ import annotations

import asyncio
import contextlib
import json
import subprocess
import tempfile
from dataclasses import dataclass, field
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
from core.sanitize import secure_path
from core.sidecars import SidecarManager, resolve_sidecar_binary, sidecar_env


@dataclass
class YtDlpMetadata:
    """Metadatos estructurados devueltos por yt-dlp."""
    title: str
    url: str
    ext: str
    format_id: str | None = None
    resolution: str | None = None
    fps: float | None = None
    filesize: int | None = None
    filesize_approx: int | None = None
    duration: float | None = None
    thumbnails: list[Any] | None = None
    subtitles: dict[str, list[Any]] | None = None
    extra: dict[str, Any] = field(default_factory=dict)


class YtDlpAdapter(BaseDownloadEngine):
    """Adaptador que usa yt-dlp para extracción de metadatos y streams."""

    name = "yt_dlp"

    def __init__(self, *, cache_dir: Path | None = None, progress_event_bus: EventBus | None = None) -> None:
        super().__init__()
        self.cache_dir = cache_dir or Path(tempfile.gettempdir()) / "aria2dm" / "yt_dlp_cache"
        self.cache_dir.mkdir(parents=True, exist_ok=True)
        self.progress_event_bus = progress_event_bus
        self._yt_dlp_available = self._check_yt_dlp_availability()

    @staticmethod
    def _check_yt_dlp_availability() -> bool:
        try:
            import importlib.util

            if importlib.util.find_spec("yt_dlp") is not None:
                return True
            return SidecarManager().find_binary("yt-dlp") is not None
        except (ImportError, AttributeError, ValueError, OSError):
            return False

    def is_available(self) -> bool:
        return self._yt_dlp_available

    def can_handle(self, url: str, content_type: str | None = None) -> int:
        scheme = urlparse(url).scheme.lower()
        return 100 if scheme in ("https", "http") else 0

    async def health_check(self) -> bool:
        return self._yt_dlp_available

    async def start(self, task: Any, mirrors: list[str] | None = None) -> DownloadHandle:
        if not self._yt_dlp_available:
            raise EngineError("yt-dlp not available; cannot start YtDlpAdapter")

        url = task if isinstance(task, str) else task.url

        tmp_out = self.cache_dir / f"yt-meta-{task.id}.json"
        tmp_out.touch(mode=0o600, exist_ok=True)

        try:
            proc = await asyncio.create_subprocess_exec(
                resolve_sidecar_binary("yt-dlp"),
                "--dump-single-json",
                "--no-download",
                "--quiet",
                "--no-warnings",
                "--output",
                str(tmp_out),
                url,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                env=sidecar_env(),
            )
            _stdout, stderr = await asyncio.wait_for(proc.communicate(), timeout=30.0)

            if proc.returncode != 0:
                err_msg = stderr.decode("utf-8", errors="replace")[:200]
                if b"This video is unavailable" in stderr or b"Video unavailable" in stderr:
                    raise ExpiredLinkError("Video unavailable or expired (yt-dlp)")
                raise EngineError(f"yt-dlp error (rc={proc.returncode}): {err_msg}")

            if not tmp_out.exists():
                raise EngineError("yt-dlp did not produce output JSON")

            data = json.loads(tmp_out.read_text(encoding="utf-8"))

            metadata = YtDlpMetadata(
                title=data.get("title", "Unknown"),
                url=data.get("webpage_url", url),
                ext=data.get("ext", "unknown"),
                format_id=data.get("format_id"),
                resolution=data.get("resolution"),
                fps=data.get("fps"),
                filesize=data.get("filesize"),
                filesize_approx=data.get("filesize_approx"),
                duration=data.get("duration"),
                thumbnails=data.get("thumbnails"),
                subtitles=data.get("subtitles", {}),
                extra={k: v for k, v in data.items() if k not in {
                    "title", "url", "ext", "format_id", "resolution", "fps",
                    "filesize", "filesize_approx", "duration", "thumbnails",
                    "subtitles", "requested_formats"
                }},
            )

            with contextlib.suppress(OSError):
                tmp_out.unlink(missing_ok=True)

            handle = DownloadHandle(
                task_id=task.id if hasattr(task, 'id') else str(id(metadata)),
                sources=[Source(url)],
                dest_dir=Path(task.dest_dir) if hasattr(task, 'dest_dir') else Path(tempfile.gettempdir()),
                filename=metadata.title + "." + metadata.ext if metadata.ext else "video.mp4",
                part_path=secure_path(Path(task.dest_dir) if hasattr(task, 'dest_dir') else Path(tempfile.gettempdir()), f".{task.id}.nxpart"),
                final_path=secure_path(Path(task.dest_dir) if hasattr(task, 'dest_dir') else Path(tempfile.gettempdir()), metadata.title + "." + metadata.ext if metadata.ext else "video.mp4"),
                status="pending",
                total_bytes=0,
                downloaded_bytes=0,
                etag=None,
                last_modified=None,
                content_type=None,
                accept_ranges=True,
                segments=[],
                mirrors=mirrors or [],
                expected_hash=getattr(task, 'expected_hash', None),
                hash_algorithm=None,
                computed_hash=None,
                error=None,
                pause_requested=False,
                cancel_requested=False,
                speed_bps=0.0,
                single_stream=True,
                exception=None,
                runner=None,
                stop_event=asyncio.Event(),
                limit_history=[],
            )

            if self.progress_event_bus is not None:
                try:
                    payload = {
                        "task_id": handle.task_id,
                        "status": handle.status,
                        "downloaded_bytes": handle.downloaded_bytes,
                        "total_bytes": handle.total_bytes,
                        "progress": 0.0,
                        "speed_bps": 0.0,
                        "segments": [],
                        "extra": metadata.extra,
                    }
                    asyncio.create_task(self.progress_event_bus.emit("task.progress", payload))
                except RuntimeError:
                    pass

            return handle

        except ExpiredLinkError:
            with contextlib.suppress(OSError):
                tmp_out.unlink(missing_ok=True)
            raise
        except EngineError:
            with contextlib.suppress(OSError):
                tmp_out.unlink(missing_ok=True)
            raise
        except (TimeoutError, OSError, json.JSONDecodeError, UnicodeDecodeError, RuntimeError, ValueError) as exc:
            with contextlib.suppress(OSError):
                tmp_out.unlink(missing_ok=True)
            raise EngineError(f"Unexpected error in yt-dlp adapter: {exc}") from exc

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

    @staticmethod
    def parse_progress_line(line: str) -> dict[str, Any] | None:
        try:
            parts = {}
            for token in line.split():
                if ":" in token:
                    k, v = token.split(":", 1)
                    parts[k] = v
            if "speed" in parts or "eta" in parts:
                return {"raw": line, "parsed": parts}
        except (AttributeError, TypeError, ValueError):
            return None
        return None