"""m3u8_adapter — Adaptador para streams HLS (.m3u8) y DASH (.mpd).

Usa N_m3u8DL-RE como motor preferente; fallback automático a FFmpeg
(`-c copy`) cuando N_m3u8DL-RE no está disponible o detecta DRM.

Error claro si detecta DRM (sin eludir DRM). Siempre lista de argumentos
para subprocess (cero `shell=True`).
"""

from __future__ import annotations

import asyncio
import contextlib
import json
import logging
import tempfile

logger = logging.getLogger(__name__)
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


def _nm3u8dlre_available() -> bool:
    try:
        return SidecarManager().find_binary("N_m3u8DL-RE") is not None
    except (ModuleNotFoundError, ValueError, OSError) as exc:
        logger.debug("find_spec falló para N_m3u8DL-RE: %s", exc)
        return False


def _ffmpeg_available() -> bool:
    try:
        return SidecarManager().find_binary("ffmpeg") is not None
    except OSError as exc:
        logger.debug("shutil.which falló: %s", exc)
        return False


@dataclass
class M3u8Result:
    """Resultado estructurado de la descarga HLS/DASH."""
    title: str
    url: str
    ext: str
    format: str | None = None
    duration: float | None = None
    size: int | None = None
    drm_detected: bool = False
    error: str | None = None
    extra: dict[str, Any] = field(default_factory=dict)


class M3u8Adapter(BaseDownloadEngine):
    """Adaptador para streams HLS (.m3u8) y DASH (.mpd)."""

    name = "m3u8"
    _nm3u8dlre_available: bool | None = None

    def __init__(self, *, progress_event_bus: EventBus | None = None) -> None:
        super().__init__()
        self.progress_event_bus = progress_event_bus

    @staticmethod
    def _is_available_cached() -> bool:
        if M3u8Adapter._nm3u8dlre_available is None:
            M3u8Adapter._nm3u8dlre_available = _nm3u8dlre_available()
        return M3u8Adapter._nm3u8dlre_available

    def can_handle(self, url: str, content_type: str | None = None) -> int:
        scheme = urlparse(url).scheme.lower()
        return 100 if scheme in ("https", "http") else 0

    async def health_check(self) -> bool:
        return self._is_available_cached() or _ffmpeg_available()

    async def start(self, task: Any, mirrors: list[str] | None = None) -> DownloadHandle:
        url = task if isinstance(task, str) else task.url

        drm_keywords = ["widevine", "playready", "fairplay", "commercial"]
        detected_drm = any(k in url.lower() for k in drm_keywords)

        if self._is_available_cached():
            try:
                result = await self._download_with_nm3u8dlre(url, task, mirrors)
                if result.drm_detected:
                    raise EngineError("DRM detected in stream; cannot play without decryption keys. "
                                      "Use --no-drm flag or a compatible player.")
                # Construct DownloadHandle from M3u8Result
                handle = DownloadHandle(
                    task_id=task.id if hasattr(task, 'id') else str(id(result)),
                    sources=[Source(url)],
                    dest_dir=Path(tempfile.gettempdir()),
                    filename=result.title + "." + result.ext,
                    part_path=secure_path(
                        Path(tempfile.gettempdir()), f".{task.id if hasattr(task, 'id') else id(result)}.nxpart"
                    ),
                    final_path=secure_path(
                        Path(tempfile.gettempdir()), result.title + "." + result.ext
                    ),
                    status="pending",
                    total_bytes=result.size or 0,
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
                    error=result.error,
                    pause_requested=False,
                    cancel_requested=False,
                    speed_bps=0.0,
                    single_stream=True,
                    exception=None,
                    runner=None,
                    stop_event=asyncio.Event(),
                    limit_history=[],
                )
                return handle
            except EngineError as exc:
                logger.warning("EngineError en m3u8_adapter: %s", exc, exc_info=True)
            except Exception:
                logger.exception("Error inesperado en m3u8_adapter")

        if _ffmpeg_available():
            return await self._download_with_ffmpeg(url, task, mirrors, detected_drm)

        raise EngineError(
            "Neither N_m3u8DL-RE nor FFmpeg available for HLS/DASH download. "
            "Install N_m3u8DL-RE or FFmpeg to proceed."
        )

    async def _download_with_nm3u8dlre(self, url: str, task: Any, mirrors: list[str] | None) -> M3u8Result:
        out_dir = Path(tempfile.mkdtemp(prefix="aria2dm_nm3u8_"))
        out_dir.chmod(0o700)
        try:
            output_file = out_dir / "output"
            cmd = [resolve_sidecar_binary("N_m3u8DL-RE"), "-o", str(output_file), url]

            proc = await asyncio.create_subprocess_exec(
                *cmd,
                stdout=asyncio.subprocess.PIPE,
                stderr=asyncio.subprocess.PIPE,
                env=sidecar_env(),
            )
            _stdout, stderr = await asyncio.wait_for(proc.communicate(), timeout=60.0)

            error_msg = stderr.decode("utf-8", errors="replace")[:300]
            if proc.returncode != 0:
                if "DRM" in error_msg or "decrypt" in error_msg.lower():
                    return M3u8Result(
                        title="DRM-protected stream",
                        url=url,
                        ext="mp4",
                        drm_detected=True,
                        error=f"N_m3u8DL-RE DRM error: {error_msg}",
                    )
                return M3u8Result(
                    title="Download failed",
                    url=url,
                    ext="mp4",
                    error=f"N_m3u8DL-RE error (rc={proc.returncode}): {error_msg}",
                )

            if output_file.exists():
                data = json.loads(output_file.read_text(encoding="utf-8") if output_file.suffix == ".json" else "{}")
            else:
                data = {}

            try:
                import shutil as _sh
                _sh.rmtree(str(out_dir), ignore_errors=True)
            except OSError as exc:
                logger.debug("No se pudo limpiar directorio temporal: %s", exc)

            return M3u8Result(
                title=data.get("title", "HLS stream"),
                url=url,
                ext="mp4",
                format=data.get("format", "hls"),
                duration=data.get("duration"),
                size=data.get("size"),
                drm_detected=False,
                extra=data,
            )

        except ExpiredLinkError:
            raise
        except Exception as e:
            logger.exception("Error inesperado en _download_with_nm3u8dlre")
            try:
                import shutil as _sh
                _sh.rmtree(str(out_dir), ignore_errors=True)
            except OSError as exc:
                logger.debug("No se pudo limpiar directorio temporal: %s", exc)
            raise EngineError(f"N_m3u8DL-RE exception: {e}")

    async def _download_with_ffmpeg(self, url: str, task: Any, mirrors: list[str] | None, drm_detected: bool) -> DownloadHandle:
        out_file = Path(tempfile.mkstemp(suffix=".mp4")[1])
        out_file.chmod(0o600)

        try:
            ffmpeg_bin = resolve_sidecar_binary("ffmpeg")
            cmd = [ffmpeg_bin, "-i", url, "-c", "copy", "-bsf:a", "aac_adtstoasc", "-y", str(out_file)]

            proc = await asyncio.create_subprocess_exec(
                *cmd,
                stdout=asyncio.subprocess.PIPE,
                stderr=asyncio.subprocess.PIPE,
                env=sidecar_env(),
            )
            _stdout, stderr = await asyncio.wait_for(proc.communicate(), timeout=120.0)

            if proc.returncode != 0:
                err = stderr.decode("utf-8", errors="replace")[:300]
                raise EngineError(f"FFmpeg error (rc={proc.returncode}): {err}")

            meta_cmd = [ffmpeg_bin, "-i", str(out_file), "-show_format", "-show_streams", "-of", "json", "-hide_banner"]
            meta_proc = await asyncio.create_subprocess_exec(
                *meta_cmd,
                stdout=asyncio.subprocess.PIPE,
                stderr=asyncio.subprocess.PIPE,
                env=sidecar_env(),
            )
            meta_out, _ = await asyncio.wait_for(meta_proc.communicate(), timeout=30.0)

            try:
                meta = json.loads(meta_out.decode("utf-8", errors="replace"))
                fmt = meta.get("format", {})
                size = int(fmt.get("size", 0)) if fmt.get("size") else None
            except Exception as exc:  # noqa: BLE001 -- capturar cualquier error de parseo para establecer size=None
                logger.warning("No se pudo parsear metadata de FFmpeg: %s", exc)
                size = None

            handle = DownloadHandle(
                task_id=task.id if hasattr(task, 'id') else str(id(out_file)),
                sources=[Source(url)],
                dest_dir=Path(task.dest_dir) if hasattr(task, 'dest_dir') else out_file.parent,
                filename=out_file.name,
                part_path=secure_path(Path(task.dest_dir) if hasattr(task, 'dest_dir') else out_file.parent, f".{task.id}.nxpart"),
                final_path=secure_path(out_file.parent, out_file.name),
                status="pending",
                total_bytes=size or 0,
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
                    }
                    asyncio.create_task(self.progress_event_bus.emit("task.progress", payload))
                except Exception as exc:  # noqa: BLE001 -- capturar cualquier error de progreso sin interrumpir el download
                    logger.warning("No se pudo emitir evento de progreso: %s", exc)

            return handle

        except EngineError:
            raise
        except Exception as e:
            with contextlib.suppress(OSError):
                out_file.unlink(missing_ok=True)
            raise EngineError(f"FFmpeg download error: {e}") from e

    async def pause(self, handle: DownloadHandle) -> None:
        handle.pause_requested = True
        handle.stop_event.set()

    async def resume(self, handle: DownloadHandle) -> DownloadHandle:
        handle.pause_requested = False
        handle.cancel_requested = False
        handle.stop_event = asyncio.Event()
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
        await self.cancel(handle, remove_files=True)
        return handle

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