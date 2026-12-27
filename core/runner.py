"""Ejecutor real de tareas con fallback automático entre motores.

- Resuelve el motor con `SmartRouter` (probe HTTP incluido).
- Si el motor primario falla por incompatibilidad/binario no disponible
  (no por enlace expirado 401/403 ni por DRM), reintenta con el siguiente
  motor de `RoutingDecision.fallbacks` (máx. 2 saltos, sin bucles).
- Registra la cadena usada en la tarea: p.ej. «Auto: N_m3u8DL-RE → FFmpeg».
- Actualiza progreso, tamaño, motor, cadena y error en SQLite.
"""
from __future__ import annotations

import asyncio
import contextlib
import json
import logging
from typing import Any

from core.engines.base_engine import BaseDownloadEngine, DownloadHandle, EngineError, ExpiredLinkError
from core.engines.http_transport import curl_cffi_available, make_transport
from core.router import (
    _ENGINES,
    SmartRouter,
    canonical_engine,
    engine_label,
    get_default_router,
)
from core.storage import Storage
from schemas.models import Task

logger = logging.getLogger("aria2dm.runner")

_MAX_FALLBACKS = 2

_DISPLAY_NAMES = {
    "native_http": "Motor Nativo",
    "aria2c": "aria2c",
    "torrent": "libtorrent",
    "cloud": "rclone",
    "m3u8": "N_m3u8DL-RE → FFmpeg",
    "yt_dlp": "yt-dlp",
    "gallery": "gallery-dl",
}


def _display_name(engine_name: str) -> str:
    canon = canonical_engine(engine_name) or engine_name
    return _DISPLAY_NAMES.get(canon, engine_label(canon))


def _is_non_fallback_error(exc: BaseException, handle: DownloadHandle | None) -> bool:
    """Errores que NO deben reintentarse con otro motor (enlace expirado/DRM)."""
    if isinstance(exc, ExpiredLinkError):
        return True
    text = f"{exc} {handle.error if handle is not None else ''}".lower()
    if handle is not None and handle.status == "expired_link":
        return True
    if "drm" in text or "widevine" in text or "playready" in text or "fairplay" in text:
        return True
    # 401/403/410: el enlace expiró o falta autorización; otro motor no lo arregla.
    return any(code in text for code in ("http 401", "http 403", "http 410", "link expired", "expired or unauthorized"))


class TaskRunner:
    """Gestiona descargas activas del daemon y el fallback automático."""

    def __init__(self, storage: Storage, preset: str = "balanced") -> None:
        self.storage = storage
        self.preset = preset
        self.router: SmartRouter = get_default_router()
        self._runners: dict[str, asyncio.Task[None]] = {}
        self._handles: dict[str, tuple[BaseDownloadEngine, DownloadHandle]] = {}
        self._paused: set[str] = set()
        self._cancelled: set[str] = set()
        self._engines: dict[str, BaseDownloadEngine] = {}

    # ---------- Registro de motores ----------
    def register_default_engines(self) -> dict[str, BaseDownloadEngine]:
        """Registra los 7 motores disponibles con nombres canónicos."""
        from core.engines.adapters.cloud_adapter import CloudAdapter
        from core.engines.adapters.gallery_adapter import GalleryAdapter
        from core.engines.adapters.m3u8_adapter import M3u8Adapter
        from core.engines.adapters.torrent_adapter import TorrentAdapter
        from core.engines.adapters.yt_dlp_adapter import YtDlpAdapter
        from core.engines.aria2_engine import Aria2Engine
        from core.engines.native_http_engine import NativeDynamicHttpEngine

        transport = make_transport("auto")
        engines: dict[str, BaseDownloadEngine] = {
            "native_http": NativeDynamicHttpEngine(
                storage=self.storage,
                transport=transport,
                preset=self.preset,
            ),
            "aria2c": Aria2Engine(preset=self.preset),
            "torrent": TorrentAdapter(),
            "cloud": CloudAdapter(),
            "m3u8": M3u8Adapter(),
            "yt_dlp": YtDlpAdapter(),
            "gallery": GalleryAdapter(),
        }
        for name, engine in engines.items():
            if name not in _ENGINES:
                self.router.register_simple(engine, name)
            else:
                _ENGINES.setdefault(name, engine)
        self._engines = {name: _ENGINES.get(name, engine) for name, engine in engines.items()}
        return self._engines

    # ---------- API pública ----------
    def submit(self, task_id: str) -> None:
        """Arranca una tarea en segundo plano (una sola vez por task_id)."""
        self._cancelled.discard(task_id)
        self._paused.discard(task_id)
        existing = self._runners.get(task_id)
        if existing is not None and not existing.done():
            return
        self._runners[task_id] = asyncio.create_task(self._run_task(task_id))

    async def pause(self, task_id: str) -> bool:
        self._paused.add(task_id)
        pair = self._handles.get(task_id)
        if pair is not None:
            engine, handle = pair
            with contextlib.suppress(Exception):
                await engine.pause(handle)
            return True
        runner = self._runners.get(task_id)
        if runner is not None and not runner.done():
            runner.cancel()
        return False

    async def resume(self, task_id: str) -> bool:
        self._paused.discard(task_id)
        pair = self._handles.pop(task_id, None)
        if pair is not None:
            engine, handle = pair
            try:
                await engine.resume(handle)
            except Exception:  # noqa: BLE001
                self.submit(task_id)
                return True
            self._runners[task_id] = asyncio.create_task(self._watch(task_id, engine, handle))
            await self.storage.update_task_fields(task_id, status="active", error_message="")
            return True
        self.submit(task_id)
        return True

    async def cancel(self, task_id: str) -> bool:
        self._cancelled.add(task_id)
        self._paused.discard(task_id)
        pair = self._handles.pop(task_id, None)
        if pair is not None:
            engine, handle = pair
            with contextlib.suppress(Exception):
                await engine.cancel(handle, remove_files=True)
        runner = self._runners.get(task_id)
        if runner is not None and not runner.done():
            runner.cancel()
        await self.storage.update_task_fields(task_id, status="error", error_message="Cancelado")
        return True

    async def stop_all(self) -> None:
        for task_id, runner in list(self._runners.items()):
            if not runner.done():
                runner.cancel()
        for pair in list(self._handles.values()):
            engine, handle = pair
            with contextlib.suppress(Exception):
                await engine.pause(handle)
        self._runners.clear()
        self._handles.clear()

    # ---------- Internos ----------
    async def _update_progress(self, task_id: str, handle: DownloadHandle) -> None:
        total = int(handle.total_bytes or 0)
        done = int(handle.downloaded_bytes or 0)
        progress = min(1.0, done / total) if total > 0 else 0.0
        fields: dict[str, Any] = {
            "total_bytes": total,
            "downloaded_bytes": done,
            "progress": progress,
        }
        if handle.status not in ("complete", "error", "expired_link", "paused"):
            fields["status"] = "active"
        await self.storage.update_task_fields(task_id, **fields)

    async def _run_task(self, task_id: str) -> None:
        await self.storage.update_task_fields(task_id, status="active", error_message="")
        row = await self.storage.get_task(task_id)
        if row is None:
            return
        url = str(row.get("url") or "")
        dest_dir = str(row.get("dest_dir") or ".")
        filename = str(row.get("filename") or "")
        try:
            raw_headers = json.loads(row.get("headers_json") or "{}")
            headers = {str(k): str(v) for k, v in raw_headers.items()} if isinstance(raw_headers, dict) else {}
        except (ValueError, TypeError):
            headers = {}

        hint = str(row.get("engine") or "").strip() or None
        try:
            decision = await self.router.analyze_task_async(
                url, probe=True, headers=headers, preferred_engine=hint
            )
        except Exception as exc:  # noqa: BLE001
            logger.warning("No se pudo analizar %s: %s", url, exc)
            decision = self.router.analyze_task(url, preferred_engine=hint)

        if decision.error and decision.engine is None:
            await self.storage.update_task_fields(
                task_id,
                status="error",
                error_message=decision.error,
                engine_chain=f"Auto: {decision.label}",
            )
            return

        candidates: list[tuple[str, BaseDownloadEngine]] = []
        seen_engines: set[str] = set()

        def _add(name: str | None) -> None:
            if not name or name in seen_engines:
                return
            eng = _ENGINES.get(name)
            if eng is not None:
                seen_engines.add(name)
                candidates.append((name, eng))

        primary_name: str | None = None
        if decision.engine is not None:
            for reg_name, eng in _ENGINES.items():
                if eng is decision.engine:
                    primary_name = reg_name
                    break
            if primary_name is None:
                primary_name = canonical_engine(decision.engine.name) or decision.engine.name
        _add(primary_name)
        for fb in decision.fallbacks:
            _add(fb)
        candidates = candidates[: 1 + _MAX_FALLBACKS]

        if not candidates:
            await self.storage.update_task_fields(
                task_id, status="error", error_message="No hay motores disponibles para esta URL."
            )
            return

        # Transporte curl_cffi cuando el probe detectó 403/TLS/anti-bot.
        if decision.transport == "curl_cffi" and curl_cffi_available():
            for name, eng in candidates:
                if canonical_engine(name) == "native_http":
                    with contextlib.suppress(Exception):
                        if hasattr(eng, "transport"):
                            eng.transport = make_transport("curl_cffi")

        tried_labels: list[str] = []
        last_error = "No se pudo iniciar la descarga"

        for index, (eng_name, engine) in enumerate(candidates):
            if task_id in self._cancelled:
                return
            label = _display_name(eng_name)
            if index == 0 and "N_m3u8DL-RE" in label:
                tried_labels.append("N_m3u8DL-RE")
                tried_labels.append("FFmpeg")
            else:
                tried_labels.append(label)
            chain = "Auto: " + " → ".join(tried_labels)
            await self.storage.update_task_fields(
                task_id,
                engine=canonical_engine(eng_name) or eng_name,
                engine_chain=chain,
            )

            handle: DownloadHandle | None = None
            try:
                task_model = Task(
                    id=task_id,
                    url=url,
                    dest_dir=dest_dir,
                    filename=filename,
                    headers=headers,
                )
                handle = await engine.start(task_model)
                self._handles[task_id] = (engine, handle)
                if task_id in self._paused:
                    with contextlib.suppress(Exception):
                        await engine.pause(handle)
                    await self.storage.update_task_fields(task_id, status="paused")
                    return
                await self._watch(task_id, engine, handle)
                if task_id in self._cancelled or task_id in self._paused:
                    return
                if handle.status == "expired_link":
                    await self.storage.update_task_fields(
                        task_id,
                        status="expired_link",
                        downloaded_bytes=int(handle.downloaded_bytes or 0),
                        total_bytes=int(handle.total_bytes or 0),
                        error_message=handle.error or "Enlace expirado. Refresca el enlace para continuar.",
                    )
                    return
                if handle.status == "error" or handle.exception is not None:
                    engine_exc: BaseException = handle.exception or EngineError(handle.error or "Error del motor")
                    last_error = str(engine_exc)
                    if _is_non_fallback_error(engine_exc, handle):
                        await self.storage.update_task_fields(
                            task_id,
                            status="error",
                            error_message=last_error,
                        )
                        return
                    logger.info("Motor %s falló para %s: %s; probando fallback", eng_name, task_id, last_error)
                    self._handles.pop(task_id, None)
                    continue

                total = int(handle.total_bytes or 0)
                done = int(handle.downloaded_bytes or 0)
                await self.storage.update_task_fields(
                    task_id,
                    status="complete",
                    progress=1.0 if total > 0 else 0.0,
                    total_bytes=total,
                    downloaded_bytes=done or total,
                    engine_chain=chain,
                    error_message="",
                )
                self._handles.pop(task_id, None)
                return
            except asyncio.CancelledError:
                raise
            except ExpiredLinkError as exc:
                self._handles.pop(task_id, None)
                await self.storage.update_task_fields(
                    task_id, status="expired_link", error_message=str(exc) or "Enlace expirado."
                )
                return
            except Exception as exc:  # noqa: BLE001
                last_error = str(exc) or type(exc).__name__
                self._handles.pop(task_id, None)
                if _is_non_fallback_error(exc, handle):
                    await self.storage.update_task_fields(task_id, status="error", error_message=last_error)
                    return
                logger.info("Motor %s no disponible para %s: %s; probando fallback", eng_name, task_id, last_error)
                continue

        if task_id not in self._cancelled and task_id not in self._paused:
            await self.storage.update_task_fields(
                task_id,
                status="error",
                error_message=f"No se pudo completar con ningún motor. Último error: {last_error}",
                engine_chain="Auto: " + " → ".join(tried_labels) if tried_labels else "",
            )

    async def _watch(self, task_id: str, engine: BaseDownloadEngine, handle: DownloadHandle) -> None:
        """Espera a que el motor termine, actualizando progreso en SQLite."""
        wait_task: asyncio.Task[DownloadHandle] | None = None
        wait_fn = getattr(engine, "wait", None)
        if callable(wait_fn):
            wait_task = asyncio.create_task(wait_fn(handle))
        try:
            while True:
                if task_id in self._cancelled:
                    if wait_task is not None and not wait_task.done():
                        wait_task.cancel()
                    return
                if task_id in self._paused:
                    if wait_task is not None and not wait_task.done():
                        wait_task.cancel()
                    return
                if wait_task is not None and wait_task.done():
                    with contextlib.suppress(Exception):
                        wait_task.result()
                    break
                await self._update_progress(task_id, handle)
                if handle.status in ("complete", "error", "expired_link"):
                    break
                await asyncio.sleep(0.3)
        finally:
            if wait_task is not None and not wait_task.done():
                wait_task.cancel()
                with contextlib.suppress(asyncio.CancelledError, Exception):
                    await wait_task
        await self._update_progress(task_id, handle)
