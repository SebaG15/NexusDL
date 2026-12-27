"""Punto de entrada del Core Daemon de Aria2DM con shutdown gracioso."""
import asyncio
import os
import signal
import threading
from pathlib import Path
from typing import Any

from core.app_paths import get_default_db_path
from core.events import EventBus
from core.hardware import detect_hardware
from core.logging_config import setup_logging
from core.router import get_default_router
from core.rpc_server import RPCServer
from core.runner import TaskRunner
from core.runtime_state import (
    RuntimeState,
    get_runtime_state_path,
    remove_runtime_state,
    write_runtime_state,
)
from core.scheduler import Scheduler
from core.sidecars import SidecarManager
from core.storage import PRESETS, Storage
from core.version import APP_VERSION

logger = setup_logging()


def _as_params(params: Any) -> dict[str, Any]:
    if isinstance(params, dict):
        return params
    if isinstance(params, list) and params and isinstance(params[0], dict):
        return params[0]
    return {}


class Daemon:
    def __init__(
        self,
        db_path: Path | str | None = None,
        preset: str | None = None,
        port: int = 6810,
        dest_dir: str | Path | None = None,
    ) -> None:
        if db_path is None:
            db_path = get_default_db_path()
        # Auto-tuning de hardware: si el usuario no especificó preset, se elige
        # automático según RAM y tipo de disco del destino. Siempre editable.
        if preset is None:
            profile = detect_hardware(dest_dir)
            preset = profile.recommended_preset
            logger.info(
                "Auto-tuning hardware: preset=%s (RAM=%.1f GB, rotational=%s)",
                preset,
                profile.total_ram_gb,
                profile.is_rotational,
            )
            for reason in profile.reasons:
                logger.info("  hw-tune: %s", reason)
        self.preset_name = preset
        self.storage = Storage(db_path, preset=preset)
        self.sidecars = SidecarManager()
        self.scheduler = Scheduler()
        self.event_bus = EventBus(max_hz=12.0)
        self.rpc = RPCServer(host="127.0.0.1", port=port)
        self.runner = TaskRunner(self.storage, preset=preset)
        self._running = False
        self._state_path = get_runtime_state_path()

    async def _setup_rpc_handlers(self) -> None:
        async def handle_ping(_params: Any) -> Any:
            return "pong"

        async def handle_task_add(params: Any) -> Any:
            p = _as_params(params)
            task_id = p.get("id") or os.urandom(8).hex()
            url = str(p.get("url") or "").strip()
            if not url:
                raise ValueError("URL vacía")
            dest_dir = str(p.get("dest_dir") or ".").strip() or "."
            filename = str(p.get("filename") or "")
            headers_raw = p.get("headers")
            headers = headers_raw if isinstance(headers_raw, dict) else {}
            clean_headers = {str(k): str(v) for k, v in headers.items()}
            await self.storage.add_task(task_id, url, dest_dir, filename, headers=clean_headers)
            engine_hint = p.get("engine")
            if isinstance(engine_hint, str) and engine_hint.strip():
                await self.storage.update_task_fields(
                    task_id, engine=engine_hint.strip()
                )
            auto_start = p.get("auto_start", True)
            if auto_start is not False:
                self.runner.submit(task_id)
            return {"task_id": task_id, "status": "added", "auto": bool(auto_start is not False)}

        async def handle_task_list(_params: Any) -> Any:
            return await self.storage.list_tasks()

        async def handle_task_status(params: Any) -> Any:
            p = _as_params(params)
            task_id = p.get("id") or ""
            task = await self.storage.get_task(task_id)
            if task is not None:
                return {
                    "task_id": task["id"],
                    "status": task["status"],
                    "progress": task.get("progress", 0.0),
                    "total_bytes": task.get("total_bytes", 0),
                    "downloaded_bytes": task.get("downloaded_bytes", 0),
                    "engine": task.get("engine", ""),
                    "engine_chain": task.get("engine_chain", ""),
                    "error_message": task.get("error_message", ""),
                }
            return {
                "task_id": task_id,
                "status": "not_found",
                "progress": 0.0,
                "total_bytes": 0,
                "downloaded_bytes": 0,
                "engine": "",
                "engine_chain": "",
                "error_message": "",
            }

        async def handle_task_pause(params: Any) -> Any:
            p = _as_params(params)
            task_id = p.get("id") or ""
            await self.runner.pause(task_id)
            await self.storage.update_task_fields(task_id, status="paused")
            return {"task_id": task_id, "status": "paused"}

        async def handle_task_resume(params: Any) -> Any:
            p = _as_params(params)
            task_id = p.get("id") or ""
            await self.storage.update_task_fields(task_id, status="active", error_message="")
            await self.runner.resume(task_id)
            return {"task_id": task_id, "status": "active"}

        async def handle_task_cancel(params: Any) -> Any:
            p = _as_params(params)
            task_id = p.get("id") or ""
            await self.runner.cancel(task_id)
            await self.storage.update_task_fields(task_id, status="error", error_message="Cancelado")
            return {"task_id": task_id, "status": "error"}

        async def handle_task_segments(params: Any) -> Any:
            p = _as_params(params)
            task_id = str(p.get("id") or "")
            state = await self.storage.load_engine_state(task_id)
            if isinstance(state, dict) and isinstance(state.get("segments"), list):
                return state["segments"]
            task = await self.storage.get_task(task_id)
            if task is None:
                return []
            return [
                {
                    "index": 0,
                    "start": 0,
                    "end": int(task.get("total_bytes") or 0),
                    "cursor": int(task.get("downloaded_bytes") or 0),
                    "status": "done" if task.get("status") in ("complete", "completed") else "pending",
                }
            ]

        async def handle_task_refresh_source(params: Any) -> Any:
            p = _as_params(params)
            task_id = p.get("id") or ""
            new_url = str(p.get("url") or "").strip()
            task = await self.storage.get_task(task_id)
            if task and new_url:
                await self.storage.update_task_fields(
                    task_id,
                    url=new_url,
                    status="pending",
                    progress=0.0,
                    downloaded_bytes=0,
                    total_bytes=0,
                    engine="",
                    engine_chain="",
                    error_message="",
                )
                self.runner.submit(task_id)
                return {"task_id": task_id, "status": "source_refreshed"}
            return {"task_id": task_id, "status": "not_found"}

        async def handle_router_explain(params: Any) -> Any:
            p = _as_params(params)
            url = str(p.get("url") or "")
            router = get_default_router()
            preferred = p.get("engine") if isinstance(p.get("engine"), str) else None
            if p.get("probe"):
                decision = await router.analyze_task_async(url, preferred_engine=preferred, probe=True)
            else:
                decision = router.analyze_task(
                    url, preferred_engine=preferred, mime_type=p.get("mime_type")
                )
            return decision.model_dump()

        async def handle_sidecars_status(_params: Any) -> Any:
            scan = self.sidecars.scan_all()
            return {
                k: {
                    "available": v.available,
                    "version": v.version,
                    "path": v.path,
                    "origin": v.origin,
                    "warning": v.warning,
                }
                for k, v in scan.items()
            }

        async def handle_sidecars_update(params: Any) -> Any:
            p = _as_params(params)
            name = str(p.get("name") or "yt-dlp").strip()
            info = await self.sidecars.update_sidecar(name)
            return {
                "name": info.name,
                "available": info.available,
                "version": info.version,
                "path": info.path,
                "origin": info.origin,
                "warning": info.warning,
            }

        async def handle_speed_limit_set(params: Any) -> Any:
            p = _as_params(params)
            limit_val = p.get("limit")
            if isinstance(limit_val, int) and limit_val >= 0:
                for engine in getattr(self.runner, "_engines", {}).values():
                    scheduler = getattr(engine, "scheduler", None)
                    if scheduler is not None and hasattr(scheduler, "rate_limiter"):
                        scheduler.rate_limiter.set_rate(limit_val)
            return {"limit": limit_val}

        async def handle_preset_set(params: Any) -> Any:
            p = _as_params(params)
            preset_name = p.get("preset") if isinstance(p, dict) else None
            if isinstance(preset_name, str) and preset_name in PRESETS:
                self.storage.preset = PRESETS[preset_name]
                self.preset_name = preset_name
            return {"preset": preset_name}

        self.rpc.register_method("ping", handle_ping)
        self.rpc.register_method("task.add", handle_task_add)
        self.rpc.register_method("tasks.add", handle_task_add)
        self.rpc.register_method("task.list", handle_task_list)
        self.rpc.register_method("tasks.list", handle_task_list)
        self.rpc.register_method("task.status", handle_task_status)
        self.rpc.register_method("task.pause", handle_task_pause)
        self.rpc.register_method("task.resume", handle_task_resume)
        self.rpc.register_method("task.cancel", handle_task_cancel)
        self.rpc.register_method("task.segments", handle_task_segments)
        self.rpc.register_method("task.refresh_source", handle_task_refresh_source)
        self.rpc.register_method("router.explain", handle_router_explain)
        self.rpc.register_method("sidecars.status", handle_sidecars_status)
        self.rpc.register_method("sidecars.update", handle_sidecars_update)
        self.rpc.register_method("speed_limit.set", handle_speed_limit_set)
        self.rpc.register_method("preset.set", handle_preset_set)

    async def start(self) -> None:
        self._running = True
        self.storage.start()
        self.runner.register_default_engines()
        await self._setup_rpc_handlers()
        await self.rpc.start()
        write_runtime_state(
            RuntimeState(
                host=self.rpc.host,
                port=self.rpc.port,
                token=self.rpc.token,
                pid=os.getpid(),
                version=APP_VERSION,
            )
        )
        logger.info(
            "Aria2DM Daemon iniciado con éxito (preset=%s). Token de sesión generado (no se registra en logs).",
            self.preset_name,
        )

    async def stop(self) -> None:
        if not self._running:
            return
        self._running = False
        logger.info("Cerrando Aria2DM Daemon...")
        remove_runtime_state(expected_pid=os.getpid())
        await self.runner.stop_all()
        await self.rpc.stop()
        await self.sidecars.stop_all_daemons()
        await self.storage.close()
        logger.info("Aria2DM Daemon detenido limpiamente.")


async def run_daemon(
    preset: str = "balanced",
    port: int = 6810,
    install_signal_handlers: bool | None = None,
) -> None:
    daemon = Daemon(preset=preset, port=port)
    loop = asyncio.get_running_loop()

    stop_event = asyncio.Event()

    def _sig_handler() -> None:
        stop_event.set()

    # set_wakeup_fd solo funciona en el hilo principal del intérprete principal.
    # aria2dm-gui arranca el daemon en un hilo secundario: no instalar señales allí.
    is_main_thread = threading.current_thread() is threading.main_thread()
    if install_signal_handlers is None:
        install_signal_handlers = is_main_thread
    if install_signal_handlers and is_main_thread:
        for s in (signal.SIGINT, signal.SIGTERM):
            try:
                loop.add_signal_handler(s, _sig_handler)
            except (NotImplementedError, RuntimeError, ValueError):
                pass

    await daemon.start()
    try:
        await stop_event.wait()
    finally:
        await daemon.stop()


if __name__ == "__main__":
    asyncio.run(run_daemon())
