"""Motor nativo HTTP/HTTPS dinámico: work-stealing, AIMD, mirrors, refresh y verificación."""
from __future__ import annotations

import asyncio
import contextlib
import logging
import random
import time
from collections.abc import AsyncIterator
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any
from urllib.parse import unquote, urlparse

from core.disk_io import DiskManager
from core.engines.base_engine import (
    BaseDownloadEngine,
    DiskSpaceError,
    DownloadHandle,
    EngineCapability,
    EngineError,
    ExpiredLinkError,
    IntegrityMismatchError,
    ResourceChangedError,
    Source,
    TransientNetworkError,
)
from core.engines.http_transport import (
    HttpTransport,
    HttpxTransport,
    ProbeResult,
    if_range_validator,
    parse_content_disposition,
)
from core.events import EventBus
from core.sanitize import sanitize_filename, secure_path
from core.scheduler import Scheduler
from core.storage import Storage
from schemas.models import SegmentModel, SegmentStatus, Task

logger = logging.getLogger("aria2dm.native_http_engine")


@dataclass
class EnginePreset:
    initial_connections: int
    max_connections: int
    min_split_size: int
    buffer_size: int
    checkpoint_interval: float


PRESETS: dict[str, EnginePreset] = {
    "eco": EnginePreset(2, 4, 256 * 1024, 64 * 1024, 1.0),
    "balanced": EnginePreset(4, 8, 1024 * 1024, 64 * 1024, 1.0),
    "turbo": EnginePreset(8, 16, 4 * 1024 * 1024, 256 * 1024, 1.0),
}


@dataclass
class Segment:
    index: int
    start: int
    end: int
    cursor: int
    status: SegmentStatus = "pending"

    @property
    def remaining(self) -> int:
        return max(0, self.end - self.cursor)

    def to_model(self) -> SegmentModel:
        return SegmentModel(
            index=self.index,
            start=self.start,
            end=self.end,
            cursor=self.cursor,
            status=self.status,
        )


@dataclass
class MirrorState:
    source: Source
    probe: ProbeResult
    compatible: bool = True
    ema_bps: float = 0.0
    errors: int = 0
    bytes_served: int = 0
    _last_t: float = field(default_factory=time.monotonic)

    def record(self, nbytes: int) -> None:
        now = time.monotonic()
        dt = max(now - self._last_t, 1e-6)
        self._last_t = now
        inst = nbytes / dt
        self.ema_bps = inst if self.ema_bps <= 0 else 0.8 * self.ema_bps + 0.2 * inst
        self.bytes_served += nbytes


@dataclass
class _RunContext:
    handle: DownloadHandle
    lock: asyncio.Lock
    work_event: asyncio.Event
    abort_event: asyncio.Event
    retire: set[int]
    worker_tasks: dict[int, asyncio.Task[None]]
    limit: int
    next_worker_id: int = 0
    throttle_events: int = 0
    last_throttle_seen: int = 0
    errors: list[BaseException] = field(default_factory=list)


def _probe_equivalent(base: ProbeResult, other: ProbeResult) -> bool:
    if base.total_size > 0 and other.total_size != base.total_size:
        return False
    if base.etag and other.etag and base.etag.strip() != other.etag.strip():
        return False
    return not (base.last_modified and other.last_modified and base.last_modified != other.last_modified)


class NativeDynamicHttpEngine(BaseDownloadEngine):
    name = "native_http"
    capabilities = (
        EngineCapability.HTTP_SEGMENTED
        | EngineCapability.DYNAMIC_SPLIT
        | EngineCapability.RESUME
        | EngineCapability.REFRESH_URL
        | EngineCapability.MIRROR_RACING
        | EngineCapability.SPEED_LIMIT
    )

    def __init__(
        self,
        storage: Storage | None = None,
        transport: HttpTransport | None = None,
        event_bus: EventBus | None = None,
        scheduler: Scheduler | None = None,
        preset: str = "balanced",
        min_split_size: int | None = None,
        checkpoint_interval: float | None = None,
        read_timeout: float = 5.0,
        max_retries: int = 20,
    ) -> None:
        self.preset = PRESETS.get(preset, PRESETS["balanced"])
        self.min_split_size = min_split_size if min_split_size is not None else self.preset.min_split_size
        self.checkpoint_interval = (
            checkpoint_interval if checkpoint_interval is not None else self.preset.checkpoint_interval
        )
        self.storage = storage
        self.transport: HttpTransport = transport or HttpxTransport()
        self.event_bus = event_bus or EventBus()
        self.scheduler = scheduler or Scheduler()
        self.read_timeout = read_timeout
        self.max_retries = max_retries
        self._files: dict[str, Any] = {}
        self._mirrors: dict[str, list[MirrorState]] = {}

    # ---------- BaseDownloadEngine API ----------
    async def health_check(self) -> bool:
        return True

    def can_handle(self, url: str, content_type: str | None = None) -> int:
        scheme = urlparse(url).scheme.lower()
        return 100 if scheme in ("http", "https") else 0

    async def start(self, task: Any, mirrors: list[str] | None = None) -> DownloadHandle:
        if not isinstance(task, Task):
            raise EngineError("start() expects a schemas.models.Task")
        handle = await self._prepare(task, mirrors or [])
        self._start_runner(handle)
        return handle

    async def pause(self, handle: DownloadHandle) -> None:
        handle.pause_requested = True
        handle.stop_event.set()
        if handle.runner is not None:
            if not handle.runner.done():
                handle.runner.cancel()
            with contextlib.suppress(asyncio.CancelledError):
                await handle.runner
        if handle.status not in ("complete", "error", "expired_link"):
            handle.status = "paused"
        for seg in handle.segments:
            if seg.status == "active":
                seg.status = "pending"
        await self._persist(handle)
        await self._emit(handle)

    async def resume(self, handle: DownloadHandle) -> DownloadHandle:
        handle.pause_requested = False
        handle.cancel_requested = False
        handle.stop_event = asyncio.Event()
        handle.exception = None
        handle.error = None
        handle.status = "pending"
        self._start_runner(handle)
        return handle

    async def cancel(self, handle: DownloadHandle, remove_files: bool = False) -> None:
        handle.cancel_requested = True
        handle.stop_event.set()
        if handle.runner is not None:
            if not handle.runner.done():
                handle.runner.cancel()
            with contextlib.suppress(asyncio.CancelledError):
                await handle.runner
        handle.status = "error"
        handle.error = "Cancelled"
        if remove_files:
            with contextlib.suppress(OSError):
                handle.part_path.unlink()
            with contextlib.suppress(OSError):
                handle.final_path.unlink()
        await self._persist(handle)
        await self._emit(handle)

    async def set_speed_limit(self, handle: DownloadHandle, limit_bps: int) -> None:
        self.scheduler.rate_limiter.set_rate(limit_bps)

    async def refresh_source(self, handle: DownloadHandle, new_source: Source | str) -> DownloadHandle:
        src = new_source if isinstance(new_source, Source) else Source(new_source)
        if handle.runner is not None and not handle.runner.done():
            handle.stop_event.set()
            handle.runner.cancel()
            with contextlib.suppress(asyncio.CancelledError):
                await handle.runner
        probe = await self.transport.probe(src)
        if handle.total_bytes > 0 and probe.total_size != handle.total_bytes:
            raise IntegrityMismatchError("Refreshed source size mismatch")
        if handle.etag and probe.etag and handle.etag.strip() != probe.etag.strip():
            raise IntegrityMismatchError("Refreshed source ETag mismatch")
        if handle.last_modified and probe.last_modified and handle.last_modified != probe.last_modified:
            raise IntegrityMismatchError("Refreshed source Last-Modified mismatch")
        if handle.etag and not probe.etag:
            raise IntegrityMismatchError("Refreshed source did not provide ETag; cannot validate")
        handle.sources = [src]
        handle.etag = probe.etag or handle.etag
        handle.last_modified = probe.last_modified or handle.last_modified
        if handle.total_bytes == 0 and probe.total_size > 0:
            handle.total_bytes = probe.total_size
        mirrors = [MirrorState(source=src, probe=probe, compatible=True, ema_bps=0.0)]
        self._mirrors[handle.task_id] = mirrors
        handle.mirrors = mirrors
        handle.pause_requested = False
        handle.cancel_requested = False
        handle.stop_event = asyncio.Event()
        handle.exception = None
        handle.error = None
        handle.status = "pending"
        for seg in handle.segments:
            if seg.status == "active":
                seg.status = "pending"
        await self._persist(handle)
        self._start_runner(handle)
        return handle

    async def stream_progress(self, handle: DownloadHandle) -> AsyncIterator[dict[str, Any]]:
        yield self._progress_payload(handle)

    async def wait(self, handle: DownloadHandle) -> DownloadHandle:
        if handle.runner is not None:
            with contextlib.suppress(asyncio.CancelledError):
                await handle.runner
        if handle.exception is not None:
            raise handle.exception
        return handle

    # ---------- Preparación, persistencia y restore ----------
    def _guess_filename(self, probe: ProbeResult) -> str:
        cd_name = parse_content_disposition(probe.content_disposition)
        if cd_name:
            return sanitize_filename(cd_name)
        path = Path(unquote(urlparse(probe.final_url).path))
        if path.name:
            return sanitize_filename(path.name)
        return "download.bin"

    async def _prepare(self, task: Task, mirrors: list[str]) -> DownloadHandle:
        primary = Source(task.url, dict(getattr(task, "headers", {}) or {}))
        try:
            probe = await self.transport.probe(primary)
        except (ExpiredLinkError, TransientNetworkError):
            # Fallback automático de transporte: httpx -> curl_cffi (si está instalado)
            # ante 403/TLS/anti-bot. Si curl_cffi tampoco puede, se propaga el error.
            from core.engines.http_transport import CurlCffiTransport, HttpxTransport, curl_cffi_available

            if isinstance(self.transport, HttpxTransport) and curl_cffi_available():
                self.transport = CurlCffiTransport()
                probe = await self.transport.probe(primary)
            else:
                raise
        dest_dir = Path(task.dest_dir)
        dest_dir.mkdir(parents=True, exist_ok=True)
        filename = sanitize_filename(task.filename) if task.filename else self._guess_filename(probe)
        final_path = secure_path(dest_dir, filename)
        part_path = DiskManager.get_part_path(final_path)
        total = probe.total_size
        if total > 0 and not DiskManager.check_free_space(dest_dir, total):
            raise DiskSpaceError("Not enough free disk space")
        single_stream = (not probe.accept_ranges) or total <= 0
        handle = DownloadHandle(
            task_id=task.id,
            sources=[primary],
            dest_dir=dest_dir,
            filename=filename,
            part_path=part_path,
            final_path=final_path,
            status="pending",
            total_bytes=total,
            etag=probe.etag,
            last_modified=probe.last_modified,
            content_type=probe.content_type,
            accept_ranges=probe.accept_ranges and total > 0,
            expected_hash=task.expected_hash,
            single_stream=single_stream,
        )
        handle.segments = self._initial_segments(handle)
        mirror_states: list[MirrorState] = [MirrorState(source=primary, probe=probe, ema_bps=0.0)]
        for mirror_url in mirrors:
            msrc = Source(mirror_url)
            try:
                mprobe = await self.transport.probe(msrc)
            except EngineError:
                continue
            if mprobe.etag is None and probe.etag is not None:
                continue
            ok = _probe_equivalent(probe, mprobe)
            mirror_states.append(MirrorState(source=msrc, probe=mprobe, compatible=ok, ema_bps=0.0))
        self._mirrors[handle.task_id] = mirror_states
        handle.mirrors = mirror_states
        return handle

    def _initial_segments(self, handle: DownloadHandle) -> list[Segment]:
        if handle.single_stream:
            return [Segment(0, 0, max(0, handle.total_bytes), 0, "pending")]
        total = handle.total_bytes
        n = max(1, min(self.preset.initial_connections, total))
        base = total // n
        rest = total % n
        pos = 0
        segs: list[Segment] = []
        for i in range(n):
            size = base + (1 if i < rest else 0)
            if size <= 0:
                continue
            segs.append(Segment(i, pos, pos + size, pos, "pending"))
            pos += size
        handle.total_bytes = total
        return segs

    def _serialize(self, handle: DownloadHandle) -> dict[str, Any]:
        return {
            "task_id": handle.task_id,
            "sources": [{"url": s.url, "headers": dict(s.headers)} for s in handle.sources],
            "mirror_urls": [
                m.source.url for m in self._mirrors.get(handle.task_id, []) if m.compatible and m.source.url != handle.sources[0].url
            ],
            "dest_dir": str(handle.dest_dir),
            "filename": handle.filename,
            "status": handle.status,
            "total_bytes": handle.total_bytes,
            "downloaded_bytes": handle.downloaded_bytes,
            "etag": handle.etag,
            "last_modified": handle.last_modified,
            "content_type": handle.content_type,
            "accept_ranges": handle.accept_ranges,
            "single_stream": handle.single_stream,
            "expected_hash": handle.expected_hash,
            "segments": [
                {"index": s.index, "start": s.start, "end": s.end, "cursor": s.cursor, "status": s.status}
                for s in handle.segments
            ],
        }

    async def _persist(self, handle: DownloadHandle) -> None:
        if self.storage is None:
            return
        await self.storage.save_engine_state(handle.task_id, self._serialize(handle))
        progress = (handle.downloaded_bytes / handle.total_bytes) if handle.total_bytes > 0 else 0.0
        await self.storage.update_task_status(handle.task_id, str(handle.status), progress)

    async def restore(self, task_id: str) -> DownloadHandle | None:
        if self.storage is None:
            return None
        data = await self.storage.load_engine_state(task_id)
        if data is None:
            return None
        dest_dir = Path(str(data["dest_dir"]))
        filename = str(data["filename"])
        final_path = secure_path(dest_dir, filename)
        handle = DownloadHandle(
            task_id=task_id,
            sources=[Source(str(s["url"]), dict(s.get("headers", {}))) for s in data["sources"]],
            dest_dir=dest_dir,
            filename=filename,
            part_path=DiskManager.get_part_path(final_path),
            final_path=final_path,
            status="paused",
            total_bytes=int(data["total_bytes"]),
            downloaded_bytes=int(data["downloaded_bytes"]),
            etag=data.get("etag"),
            last_modified=data.get("last_modified"),
            content_type=data.get("content_type"),
            accept_ranges=bool(data["accept_ranges"]),
            single_stream=bool(data.get("single_stream", False)),
            expected_hash=data.get("expected_hash"),
        )
        restored_segments: list[Segment] = []
        for raw_seg in data["segments"]:
            raw_status = str(raw_seg["status"])
            seg_status: SegmentStatus = (
                "done" if raw_status == "done" else "active" if raw_status == "active" else "pending"
            )
            restored_segments.append(
                Segment(
                    int(raw_seg["index"]),
                    int(raw_seg["start"]),
                    int(raw_seg["end"]),
                    int(raw_seg["cursor"]),
                    seg_status,
                )
            )
        handle.segments = restored_segments
        if not self._restored_state_is_valid(handle):
            logger.warning(
                "Estado/parte corrupto para tarea %s; se reinicia la descarga parcial",
                task_id,
            )
            with contextlib.suppress(OSError):
                handle.part_path.unlink()
            handle.downloaded_bytes = 0
            handle.segments = self._initial_segments(handle)
        primary = handle.sources[0]
        probe = ProbeResult(
            url=primary.url,
            final_url=primary.url,
            total_size=handle.total_bytes,
            accept_ranges=handle.accept_ranges,
            etag=handle.etag,
            last_modified=handle.last_modified,
            content_type=handle.content_type,
        )
        mirrors = [MirrorState(source=primary, probe=probe, compatible=True, ema_bps=0.0)]
        self._mirrors[task_id] = mirrors
        handle.mirrors = mirrors
        return handle

    # ---------- Runner ----------
    def _start_runner(self, handle: DownloadHandle) -> None:
        handle.pause_requested = False
        handle.cancel_requested = False
        handle.stop_event = asyncio.Event()
        handle.runner = asyncio.create_task(self._run(handle))

    def _all_done(self, handle: DownloadHandle) -> bool:
        return bool(handle.segments) and all(s.cursor >= s.end for s in handle.segments)

    def _progress_payload(self, handle: DownloadHandle) -> dict[str, Any]:
        total = handle.total_bytes
        done = sum(max(0, s.cursor - s.start) for s in handle.segments)
        progress = (done / total) if total > 0 else 0.0
        segs = sorted(handle.segments, key=lambda s: s.start)
        return {
            "task_id": handle.task_id,
            "status": handle.status,
            "downloaded_bytes": done,
            "total_bytes": total,
            "progress": progress,
            "speed_bps": handle.speed_bps,
            "segments": [s.to_model().model_dump() for s in segs],
        }

    async def _emit(self, handle: DownloadHandle) -> None:
        with contextlib.suppress(Exception):
            await self.event_bus.emit("task.progress", self._progress_payload(handle))

    async def _run(self, handle: DownloadHandle) -> None:
        try:
            await self._run_inner(handle)
        except asyncio.CancelledError:
            if handle.cancel_requested:
                handle.status = "error"
                handle.error = "Cancelled"
            else:
                handle.status = "paused"
                for seg in handle.segments:
                    if seg.status == "active":
                        seg.status = "pending"
        except IntegrityMismatchError as exc:
            # Archivo parcial corrupto/no coincide con el hash: se descarta el
            # temporal y se reinicia el estado para que el próximo intento baje
            # limpio sin arrastrar bytes dañados.
            with contextlib.suppress(OSError):
                handle.part_path.unlink(missing_ok=True)
            handle.downloaded_bytes = 0
            handle.segments = self._initial_segments(handle)
            handle.status = "error"
            handle.error = str(exc)
            handle.exception = exc
        except EngineError as exc:
            handle.status = "error"
            handle.error = str(exc)
            handle.exception = exc
        except Exception as exc:  # noqa: BLE001
            handle.status = "error"
            handle.error = f"{type(exc).__name__}: {exc}"
            handle.exception = EngineError(handle.error)
        finally:
            await self._close_file(handle)
            with contextlib.suppress(Exception):
                await self._persist(handle)
            await self._emit(handle)

    async def _run_inner(self, handle: DownloadHandle) -> None:
        handle.status = "active"
        handle.exception = None
        handle.error = None
        self._open_part(handle)
        if handle.single_stream:
            await self._run_single(handle)
            return
        while True:
            try:
                completed = await self._run_segmented_pass(handle)
                if completed:
                    await self._finalize(handle)
                return
            except ResourceChangedError:
                if handle.stop_event.is_set() or handle.pause_requested or handle.cancel_requested:
                    return
                await self._restart_for_changed_resource(handle)
                if handle.single_stream:
                    await self._run_single(handle)
                    return

    async def _restart_for_changed_resource(self, handle: DownloadHandle) -> None:
        await self._close_file(handle)
        probe = await self.transport.probe(handle.sources[0])
        if probe.total_size > 0 and not DiskManager.check_free_space(handle.dest_dir, probe.total_size):
            raise DiskSpaceError("Not enough free disk space after resource change")
        handle.total_bytes = probe.total_size
        handle.etag = probe.etag
        handle.last_modified = probe.last_modified
        handle.content_type = probe.content_type
        handle.accept_ranges = probe.accept_ranges and probe.total_size > 0
        handle.single_stream = not handle.accept_ranges
        handle.downloaded_bytes = 0
        handle.limit_history.clear()
        with contextlib.suppress(OSError):
            handle.part_path.unlink()
        handle.segments = self._initial_segments(handle)
        mirrors = [MirrorState(source=handle.sources[0], probe=probe, compatible=True, ema_bps=0.0)]
        self._mirrors[handle.task_id] = mirrors
        handle.mirrors = mirrors
        self._open_part(handle)

    @staticmethod
    def _restored_state_is_valid(handle: DownloadHandle) -> bool:
        """Valida coherencia estructural de segmentos y tamaño del .nxpart."""
        if handle.total_bytes < 0:
            return False
        if not handle.segments:
            return False
        seen_indexes: set[int] = set()
        max_cursor = 0
        computed_downloaded = 0
        for seg in handle.segments:
            if seg.index in seen_indexes:
                return False
            seen_indexes.add(seg.index)
            if seg.start < 0 or seg.end < seg.start or seg.cursor < seg.start or seg.cursor > seg.end:
                return False
            if handle.total_bytes > 0 and seg.end > handle.total_bytes:
                return False
            max_cursor = max(max_cursor, seg.cursor)
            computed_downloaded += max(0, seg.cursor - seg.start)
        if computed_downloaded != handle.downloaded_bytes:
            return False
        if max_cursor > 0:
            if not handle.part_path.exists():
                return False
            try:
                if handle.part_path.stat().st_size < max_cursor:
                    return False
            except OSError:
                return False
        return True

    # ---------- Checkpoint / eventos ----------
    async def _checkpoint_loop(self, handle: DownloadHandle) -> None:
        while True:
            await asyncio.sleep(self.checkpoint_interval)
            with contextlib.suppress(Exception):
                await self._persist(handle)
            await self._emit(handle)

    # ---------- Archivo ----------
    def _open_part(self, handle: DownloadHandle) -> Any:
        handle.dest_dir.mkdir(parents=True, exist_ok=True)
        if handle.part_path.exists():
            file_obj = handle.part_path.open("r+b")
        else:
            file_obj = handle.part_path.open("w+b")
        self._files[handle.task_id] = file_obj
        if handle.total_bytes > 0:
            size = file_obj.seek(0, 2)
            if size < handle.total_bytes:
                DiskManager.preallocate(file_obj, handle.total_bytes)
            elif size > handle.total_bytes:
                file_obj.truncate(handle.total_bytes)
                file_obj.seek(0)
            else:
                file_obj.seek(0)
        return file_obj

    async def _close_file(self, handle: DownloadHandle) -> None:
        file_obj = self._files.pop(handle.task_id, None)
        if file_obj is not None:
            try:
                file_obj.flush()
            finally:
                file_obj.close()

    async def _finalize(self, handle: DownloadHandle) -> None:
        file_obj = self._files.get(handle.task_id)
        if file_obj is not None:
            try:
                file_obj.flush()
            finally:
                await self._close_file(handle)
        algo, digest = await asyncio.to_thread(DiskManager.hash_file, handle.part_path)
        handle.hash_algorithm = algo
        handle.computed_hash = digest
        if handle.expected_hash and digest.lower() != handle.expected_hash.lower():
            raise IntegrityMismatchError(f"Hash mismatch: expected {handle.expected_hash}, got {digest}")
        DiskManager.atomic_finish(handle.part_path, handle.final_path)
        handle.status = "complete"
        handle.downloaded_bytes = handle.total_bytes or handle.downloaded_bytes
        handle.speed_bps = 0.0
        await self._persist(handle)

    @staticmethod
    def verify_hash(path: Path | str, expected_hex: str) -> bool:
        _algo, digest = DiskManager.hash_file(path)
        return digest.lower() == expected_hex.lower()

    # ---------- Single stream fallback ----------
    async def _run_single(self, handle: DownloadHandle) -> None:
        handle.status = "active"
        seg = handle.segments[0] if handle.segments else Segment(0, 0, max(0, handle.total_bytes), 0, "pending")
        if not handle.segments:
            handle.segments = [seg]
        seg.status = "active"
        if seg.cursor > 0:
            # Sin soporte de rangos no se puede reanudar a mitad: reiniciar limpio desde 0.
            seg.cursor = 0
            handle.downloaded_bytes = 0
            file_obj = self._files.get(handle.task_id)
            if file_obj is not None:
                file_obj.seek(0)
                file_obj.truncate(0)
                if handle.total_bytes > 0:
                    DiskManager.preallocate(file_obj, handle.total_bytes)
        attempts = 0
        while not handle.stop_event.is_set() and not handle.cancel_requested:
            if handle.pause_requested:
                handle.status = "paused"
                return
            mir = self._pick_mirror(handle, 0)
            source = mir.source if mir is not None else handle.sources[0]
            produced = 0
            try:
                file_obj = self._files.get(handle.task_id)
                async with contextlib.aclosing(self.transport.stream_full(source, timeout=self.read_timeout)) as gen:
                    async for chunk in gen:
                        if not chunk:
                            continue
                        if handle.stop_event.is_set() or handle.pause_requested or handle.cancel_requested:
                            return
                        if file_obj is None:
                            raise EngineError("Internal error: part file not open")
                        cur = seg.cursor
                        allowed = len(chunk)
                        if seg.end > 0:
                            allowed = min(allowed, seg.end - cur)
                            if allowed <= 0:
                                break
                        DiskManager.write_at(file_obj, chunk[:allowed], cur)
                        seg.cursor = cur + allowed
                        handle.downloaded_bytes = seg.cursor
                        produced += allowed
                        if mir is not None:
                            mir.record(allowed)
                        await self.scheduler.rate_limiter.consume(allowed)
                        host = urlparse(source.url).hostname or "localhost"
                        await self.scheduler.get_host_limiter(host).consume(allowed)
                        if seg.end > 0 and seg.cursor >= seg.end:
                            break
                if handle.stop_event.is_set() or handle.pause_requested or handle.cancel_requested:
                    if handle.pause_requested:
                        handle.status = "paused"
                    return
                seg.end = seg.cursor
                handle.total_bytes = seg.cursor
                seg.status = "done"
                await self._finalize(handle)
                return
            except ExpiredLinkError:
                handle.status = "expired_link"
                handle.error = "Link expired"
                handle.exception = None
                return
            except TransientNetworkError as exc:
                if mir is not None:
                    mir.errors += 1
                attempts = 1 if produced > 0 else attempts + 1
                if attempts > self.max_retries:
                    raise EngineError(f"Too many retries: {exc}") from None
                delay = exc.retry_after
                if delay is None or delay <= 0:
                    delay = min(2.0, 0.05 * (2 ** min(attempts, 5))) + random.uniform(0, 0.05)
                await asyncio.sleep(float(delay))
                # Sin soporte de rangos no se puede reanudar: reiniciar flujo único limpiamente.
                seg.cursor = 0
                handle.downloaded_bytes = 0
                with contextlib.suppress(OSError):
                    file_obj = self._files.get(handle.task_id)
                    if file_obj is not None:
                        file_obj.seek(0)
                        file_obj.truncate(0)
                        if handle.total_bytes > 0:
                            DiskManager.preallocate(file_obj, handle.total_bytes)
                continue
            except (TimeoutError, OSError) as exc:
                if mir is not None:
                    mir.errors += 1
                attempts += 1
                if attempts > self.max_retries:
                    raise EngineError(f"Too many retries: {type(exc).__name__}") from None
                await asyncio.sleep(min(1.0, 0.05 * (2 ** min(attempts, 4))) + random.uniform(0, 0.03))
                seg.cursor = 0
                handle.downloaded_bytes = 0
                with contextlib.suppress(OSError):
                    file_obj = self._files.get(handle.task_id)
                    if file_obj is not None:
                        file_obj.seek(0)
                        file_obj.truncate(0)
                        if handle.total_bytes > 0:
                            DiskManager.preallocate(file_obj, handle.total_bytes)
                continue

    # ---------- Segmentos: acquire con work-stealing ----------
    def _trace_limit(self, handle: DownloadHandle, limit: int) -> None:
        if not handle.limit_history or handle.limit_history[-1] != limit:
            handle.limit_history.append(limit)

    def _pick_mirror(self, handle: DownloadHandle, wid: int) -> MirrorState | None:
        mirrors = [m for m in self._mirrors.get(handle.task_id, []) if m.compatible]
        if not mirrors:
            return None
        if all(m.ema_bps <= 0 for m in mirrors):
            return mirrors[wid % len(mirrors)]
        return max(mirrors, key=lambda m: m.ema_bps / (1.0 + float(m.errors)))

    async def _acquire_segment(self, ctx: _RunContext, wid: int) -> Segment | None:
        handle = ctx.handle
        while not handle.stop_event.is_set() and not ctx.abort_event.is_set():
            if wid in ctx.retire:
                return None
            async with ctx.lock:
                if handle.stop_event.is_set() or ctx.abort_event.is_set():
                    return None
                if wid in ctx.retire:
                    return None
                segments: list[Segment] = handle.segments
                for seg in segments:
                    if seg.status == "pending" and seg.cursor < seg.end:
                        seg.status = "active"
                        return seg
                if self._all_done(handle):
                    ctx.work_event.set()
                    return None
                candidates: list[Segment] = [
                    s
                    for s in segments
                    if s.status == "active" and s.remaining >= 2 * self.min_split_size
                ]
                if candidates:
                    victim = max(candidates, key=lambda s: s.remaining)
                    rem = victim.remaining
                    mid = victim.cursor + rem // 2
                    old_end = victim.end
                    victim.end = mid
                    new_seg = Segment(
                        index=max((s.index for s in segments), default=-1) + 1,
                        start=mid,
                        end=old_end,
                        cursor=mid,
                        status="active",
                    )
                    handle.segments.append(new_seg)
                    ctx.work_event.set()
                    return new_seg
            ctx.work_event.clear()
            with contextlib.suppress(asyncio.TimeoutError):
                await asyncio.wait_for(ctx.work_event.wait(), timeout=0.05)
        return None

    async def _download_segment(self, ctx: _RunContext, seg: Segment, wid: int) -> None:
        handle = ctx.handle
        file_obj = self._files.get(handle.task_id)
        attempts = 0
        mirror_slot = wid
        while not handle.stop_event.is_set() and not ctx.abort_event.is_set():
            if handle.pause_requested or handle.cancel_requested:
                return
            async with ctx.lock:
                if seg.cursor >= seg.end:
                    seg.status = "done"
                    ctx.work_event.set()
                    return
                start_pos = seg.cursor
            mir = self._pick_mirror(handle, mirror_slot)
            source = mir.source if mir is not None else handle.sources[0]
            validator = if_range_validator(handle.etag, handle.last_modified)
            extra_headers: dict[str, str] = {}
            if validator:
                extra_headers["If-Range"] = validator
            produced = 0
            try:
                stream = self.transport.stream_range(
                    source,
                    start_pos,
                    seg.end,
                    extra_headers=extra_headers,
                    timeout=self.read_timeout,
                )
                async with contextlib.aclosing(stream) as gen:
                    async for chunk in gen:
                        if not chunk:
                            continue
                        if (
                            handle.stop_event.is_set()
                            or handle.pause_requested
                            or handle.cancel_requested
                            or ctx.abort_event.is_set()
                        ):
                            return
                        # Lock atómico: comprobar límites + escribir + avanzar cursor.
                        # El split también ocurre bajo este lock, por lo que es imposible
                        # que un chunk cruce el nuevo end de un segmento partido.
                        async with ctx.lock:
                            cur = seg.cursor
                            if cur >= seg.end:
                                break
                            allowed = min(len(chunk), seg.end - cur)
                            if allowed <= 0:
                                break
                            if file_obj is None:
                                raise EngineError("Internal error: part file not open")
                            DiskManager.write_at(file_obj, chunk[:allowed], cur)
                            seg.cursor = cur + allowed
                            handle.downloaded_bytes += allowed
                            produced += allowed
                            if seg.cursor >= seg.end:
                                seg.status = "done"
                                ctx.work_event.set()
                            reached_end = seg.cursor >= seg.end
                        if mir is not None:
                            mir.record(allowed)
                        await self.scheduler.rate_limiter.consume(allowed)
                        host = urlparse(source.url).hostname or "localhost"
                        await self.scheduler.get_host_limiter(host).consume(allowed)
                        if reached_end:
                            # Salir del async for cierra el generador/stream HTTP de inmediato.
                            break
                async with ctx.lock:
                    if seg.cursor >= seg.end:
                        seg.status = "done"
                        ctx.work_event.set()
                        return
                attempts = 1 if produced > 0 else attempts + 1
                if attempts > self.max_retries:
                    raise EngineError("Too many retries downloading segment")
                await asyncio.sleep(min(0.5, 0.02 * attempts))
                continue
            except ResourceChangedError:
                raise
            except ExpiredLinkError:
                raise
            except IntegrityMismatchError:
                raise
            except TransientNetworkError as exc:
                if mir is not None:
                    mir.errors += 1
                if exc.status_code in (429, 503):
                    ctx.throttle_events += 1
                mirror_slot += 1
                attempts = 1 if produced > 0 else attempts + 1
                if attempts > self.max_retries:
                    raise EngineError(f"Too many retries: {exc}") from None
                delay = exc.retry_after
                if delay is None or delay <= 0:
                    delay = min(2.0, 0.05 * (2 ** min(attempts, 5))) + random.uniform(0, 0.05)
                else:
                    delay = min(float(delay), 30.0) + random.uniform(0, 0.01)
                await asyncio.sleep(delay)
                continue
            except (TimeoutError, OSError) as exc:
                if mir is not None:
                    mir.errors += 1
                attempts += 1
                if attempts > self.max_retries:
                    raise EngineError(f"Too many retries: {type(exc).__name__}") from None
                await asyncio.sleep(min(1.0, 0.05 * (2 ** min(attempts, 4))) + random.uniform(0, 0.03))
                continue

    async def _worker(self, ctx: _RunContext, wid: int) -> None:
        handle = ctx.handle
        try:
            while not handle.stop_event.is_set() and not ctx.abort_event.is_set():
                if wid in ctx.retire:
                    return
                seg = await self._acquire_segment(ctx, wid)
                if seg is None:
                    return
                await self._download_segment(ctx, seg, wid)
        except asyncio.CancelledError:
            raise
        except BaseException as exc:  # noqa: BLE001
            ctx.errors.append(exc)
            ctx.abort_event.set()
            ctx.work_event.set()

    async def _cancel_workers(self, ctx: _RunContext) -> None:
        tasks = list(ctx.worker_tasks.values())
        for task in tasks:
            if not task.done():
                task.cancel()
        if tasks:
            with contextlib.suppress(asyncio.CancelledError):
                await asyncio.gather(*tasks, return_exceptions=True)
        ctx.worker_tasks.clear()

    async def _run_segmented_pass(self, handle: DownloadHandle) -> bool:
        handle.status = "active"
        for seg in handle.segments:
            if seg.status == "active":
                seg.status = "pending"
        ctx = _RunContext(
            handle=handle,
            lock=asyncio.Lock(),
            work_event=asyncio.Event(),
            abort_event=asyncio.Event(),
            retire=set(),
            worker_tasks={},
            limit=min(self.preset.initial_connections, self.preset.max_connections) if handle.segments else 1,
        )
        self._trace_limit(handle, ctx.limit)
        checkpoint = asyncio.create_task(self._checkpoint_loop(handle))
        window_start = time.monotonic()
        window_bytes = handle.downloaded_bytes
        prev_rate = 0.0
        try:
            while not handle.stop_event.is_set() and not ctx.abort_event.is_set():
                for wid, task in list(ctx.worker_tasks.items()):
                    if task.done():
                        ctx.worker_tasks.pop(wid, None)
                        if not task.cancelled():
                            exc = task.exception()
                            if exc is not None and exc not in ctx.errors:
                                ctx.errors.append(exc)
                                ctx.abort_event.set()
                if ctx.errors:
                    break
                if self._all_done(handle):
                    ctx.work_event.set()
                    break
                while len(ctx.worker_tasks) < ctx.limit:
                    wid = ctx.next_worker_id
                    ctx.next_worker_id += 1
                    ctx.worker_tasks[wid] = asyncio.create_task(self._worker(ctx, wid))
                # AIMD: reducción multiplicativa ante throttling 429/503.
                if ctx.throttle_events > ctx.last_throttle_seen:
                    pending_events = ctx.throttle_events - ctx.last_throttle_seen
                    ctx.last_throttle_seen = ctx.throttle_events
                    new_limit = ctx.limit
                    for _ in range(pending_events):
                        new_limit = max(1, new_limit // 2)
                    if new_limit != ctx.limit:
                        ctx.limit = new_limit
                        self._trace_limit(handle, ctx.limit)
                        for rid in sorted(ctx.worker_tasks.keys(), reverse=True):
                            active_count = len([w for w in ctx.worker_tasks if w not in ctx.retire])
                            if active_count <= ctx.limit:
                                break
                            ctx.retire.add(rid)
                        ctx.work_event.set()
                now = time.monotonic()
                if now - window_start >= 0.15:
                    cur_bytes = handle.downloaded_bytes
                    rate = max(0.0, (cur_bytes - window_bytes) / (now - window_start))
                    handle.speed_bps = rate
                    if (
                        rate > 0
                        and prev_rate > 0
                        and rate >= prev_rate * 1.05
                        and ctx.limit < self.preset.max_connections
                        and ctx.throttle_events == ctx.last_throttle_seen
                    ):
                        ctx.limit += 1
                        self._trace_limit(handle, ctx.limit)
                    prev_rate = rate
                    window_bytes = cur_bytes
                    window_start = now
                await asyncio.sleep(0.02)
            if ctx.errors:
                await self._cancel_workers(ctx)
                first = ctx.errors[0]
                if isinstance(first, ExpiredLinkError):
                    handle.status = "expired_link"
                    handle.error = "Link expired"
                    handle.exception = None
                    return False
                if isinstance(first, EngineError):
                    raise first
                raise EngineError(f"{type(first).__name__}: {first}")
            if self._all_done(handle) and not handle.stop_event.is_set():
                ctx.work_event.set()
                await asyncio.gather(*list(ctx.worker_tasks.values()), return_exceptions=True)
                ctx.worker_tasks.clear()
                if ctx.errors:
                    first = ctx.errors[0]
                    if isinstance(first, ExpiredLinkError):
                        handle.status = "expired_link"
                        handle.error = "Link expired"
                        handle.exception = None
                        return False
                    if isinstance(first, EngineError):
                        raise first
                    raise EngineError(f"{type(first).__name__}: {first}")
                return True
            await self._cancel_workers(ctx)
            if handle.pause_requested:
                handle.status = "paused"
                for seg in handle.segments:
                    if seg.status == "active":
                        seg.status = "pending"
            return False
        finally:
            checkpoint.cancel()
            with contextlib.suppress(asyncio.CancelledError):
                await checkpoint
            await self._cancel_workers(ctx)
