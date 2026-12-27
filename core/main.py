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
        self.storage = Storage(db_path, preset=preset)
        self.sidecars = SidecarManager()
        self.scheduler = Scheduler()
        self.event_bus = EventBus(max_hz=12.0)
        self.rpc = RPCServer(host="127.0.0.1", port=port)
        self._running = False
        self._state_path = get_runtime_state_path()

    async def _setup_rpc_handlers(self) -> None:
        async def handle_ping(_params: Any) -> Any:
            return "pong"

        async def handle_task_add(params: Any) -> Any:
            p = params if isinstance(params, dict) else (params[0] if isinstance(params, list) and params else {})
            task_id = p.get("id") or os.urandom(8).hex()
            url = p.get("url", "")
            dest_dir = p.get("dest_dir", ".")
            filename = p.get("filename", "")
            await self.storage.add_task(task_id, url, dest_dir, filename)
            return {"task_id": task_id, "status": "added"}

        async def handle_task_list(_params: Any) -> Any:
            return await self.storage.list_tasks()

        async def handle_task_status(params: Any) -> Any:
            p = params if isinstance(params, dict) else (params[0] if isinstance(params, list) and params else {})
            task_id = p.get("id") or ""
            task = await self.storage.get_task(task_id)
            if task is not None:
                return {
                    "task_id": task["id"],
                    "status": task["status"],
                    "progress": task.get("progress", 0.0),
                    "total_bytes": task.get("total_bytes", 0),
                    "downloaded_bytes": task.get("downloaded_bytes", 0),
                }
            return {"task_id": task_id, "status": "not_found", "progress": 0.0, "total_bytes": 0, "downloaded_bytes": 0}

        async def handle_task_pause(params: Any) -> Any:
            p = params if isinstance(params, dict) else (params[0] if isinstance(params, list) and params else {})
            task_id = p.get("id") or ""
            await self.storage.update_task_status(task_id, "paused")
            return {"task_id": task_id, "status": "paused"}

        async def handle_task_resume(params: Any) -> Any:
            p = params if isinstance(params, dict) else (params[0] if isinstance(params, list) and params else {})
            task_id = p.get("id") or ""
            await self.storage.update_task_status(task_id, "active")
            return {"task_id": task_id, "status": "active"}

        async def handle_task_cancel(params: Any) -> Any:
            p = params if isinstance(params, dict) else (params[0] if isinstance(params, list) and params else {})
            task_id = p.get("id") or ""
            await self.storage.update_task_status(task_id, "error")
            return {"task_id": task_id, "status": "error"}

        async def handle_task_refresh_source(params: Any) -> Any:
            p = params if isinstance(params, dict) else (params[0] if isinstance(params, list) and params else {})
            task_id = p.get("id") or ""
            new_url = p.get("url") or ""
            task = await self.storage.get_task(task_id)
            if task:
                await self.storage.add_task(task_id, new_url, task["dest_dir"], task["filename"])
                return {"task_id": task_id, "status": "source_refreshed"}
            return {"task_id": task_id, "status": "not_found"}

        async def handle_router_explain(params: Any) -> Any:
            p = params if isinstance(params, dict) else (params[0] if isinstance(params, list) and params else {})
            url = p.get("url") or ""
            router = get_default_router()
            decision = router.analyze_task(url)
            return {
                "engine": decision.engine.name if decision.engine else None,
                "reason": decision.reason,
                "fallbacks": decision.fallbacks,
            }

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
            p = params if isinstance(params, dict) else (params[0] if isinstance(params, list) and params else {})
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
            p = params if isinstance(params, dict) else (params[0] if isinstance(params, list) and params else {})
            limit_val = p.get("limit") if isinstance(p, dict) else None
            return {"limit": limit_val}

        async def handle_preset_set(params: Any) -> Any:
            p = params if isinstance(params, dict) else (params[0] if isinstance(params, list) and params else {})
            preset_name = p.get("preset") if isinstance(p, dict) else None
            if isinstance(preset_name, str) and preset_name in PRESETS:
                self.storage.preset = PRESETS[preset_name]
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
        self.rpc.register_method("task.refresh_source", handle_task_refresh_source)
        self.rpc.register_method("router.explain", handle_router_explain)
        self.rpc.register_method("sidecars.status", handle_sidecars_status)
        self.rpc.register_method("sidecars.update", handle_sidecars_update)
        self.rpc.register_method("speed_limit.set", handle_speed_limit_set)
        self.rpc.register_method("preset.set", handle_preset_set)

    async def start(self) -> None:
        self._running = True
        self.storage.start()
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
        logger.info("Aria2DM Daemon iniciado con éxito. Token de sesión generado (no se registra en logs).")

    async def stop(self) -> None:
        if not self._running:
            return
        self._running = False
        logger.info("Cerrando Aria2DM Daemon...")
        remove_runtime_state(expected_pid=os.getpid())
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
