"""Punto de entrada del Core Daemon de Aria2DM con shutdown gracioso."""
import asyncio
import os
import signal
from pathlib import Path
from typing import Any

from core.events import EventBus
from core.logging_config import setup_logging
from core.rpc_server import RPCServer
from core.scheduler import Scheduler
from core.sidecars import SidecarManager
from core.storage import Storage

logger = setup_logging()


class Daemon:
    def __init__(self, db_path: Path | str = "aria2dm.db", preset: str = "balanced", port: int = 6810) -> None:
        self.storage = Storage(db_path, preset=preset)
        self.sidecars = SidecarManager()
        self.scheduler = Scheduler()
        self.event_bus = EventBus(max_hz=12.0)
        self.rpc = RPCServer(host="127.0.0.1", port=port)
        self._running = False

    async def _setup_rpc_handlers(self) -> None:
        async def handle_tasks_add(params: Any) -> Any:
            p = params if isinstance(params, dict) else (params[0] if params else {})
            task_id = p.get("id") or os.urandom(8).hex()
            await self.storage.add_task(task_id, p["url"], p["dest_dir"], p["filename"])
            return {"task_id": task_id, "status": "added"}

        async def handle_tasks_list(_params: Any) -> Any:
            return await self.storage.list_tasks()

        async def handle_sidecars_status(_params: Any) -> Any:
            scan = self.sidecars.scan_all()
            return {k: {"available": v.available, "version": v.version, "path": v.path, "warning": v.warning} for k, v in scan.items()}

        self.rpc.register_method("tasks.add", handle_tasks_add)
        self.rpc.register_method("tasks.list", handle_tasks_list)
        self.rpc.register_method("sidecars.status", handle_sidecars_status)

    async def start(self) -> None:
        self._running = True
        self.storage.start()
        await self._setup_rpc_handlers()
        await self.rpc.start()
        logger.info("Aria2DM Daemon iniciado con éxito. Token de sesión generado (no se registra en logs).")

    async def stop(self) -> None:
        if not self._running:
            return
        self._running = False
        logger.info("Cerrando Aria2DM Daemon...")
        await self.rpc.stop()
        await self.sidecars.stop_all_daemons()
        await self.storage.close()
        logger.info("Aria2DM Daemon detenido limpiamente.")


async def run_daemon() -> None:
    daemon = Daemon()
    loop = asyncio.get_running_loop()

    stop_event = asyncio.Event()

    def _sig_handler() -> None:
        stop_event.set()

    for s in (signal.SIGINT, signal.SIGTERM):
        try:
            loop.add_signal_handler(s, _sig_handler)
        except NotImplementedError:
            pass

    await daemon.start()
    try:
        await stop_event.wait()
    finally:
        await daemon.stop()


if __name__ == "__main__":
    asyncio.run(run_daemon())
