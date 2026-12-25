"""Puente entre el backend de Aria2DM y la interfaz Qt.

Provee TaskListModel (QAbstractListModel virtualizado) y AppBridge (QObject)
para la comunicación backend↔frontend sin bloquear el hilo UI. Si PySide6 no
está instalado, las clases son placeholders que permiten py_compile y ruff
pasar sin errores.
"""
from __future__ import annotations

import asyncio
import logging
import threading
from typing import Any, ClassVar

logger = logging.getLogger("aria2dm.ui_qt.bridge")

# Flag para saber si PySide6 está disponible al importar tiempo
_PYSIDE_AVAILABLE = False

try:
    from PySide6.QtCore import QAbstractListModel, QObject

    _PYSIDE_AVAILABLE = True
except ImportError:
    pass


def _open_path_with_os(path_str: str) -> None:
    """Abre una carpeta usando el explorador nativo del sistema sin shell=True."""
    import subprocess
    import sys

    if sys.platform == "win32":
        subprocess.Popen(["explorer", path_str])
    elif sys.platform == "darwin":
        subprocess.Popen(["open", path_str])
    else:
        subprocess.Popen(["xdg-open", path_str])


def _detect_total_ram_gb() -> float:
    """Detecta la RAM total del equipo usando solo stdlib."""
    import os
    import sys

    try:
        if sys.platform == "win32":
            import ctypes

            class _MemStatus(ctypes.Structure):
                _fields_: ClassVar[list[tuple[str, Any]]] = [
                    ("dwLength", ctypes.c_ulong),
                    ("dwMemoryLoad", ctypes.c_ulong),
                    ("ullTotalPhys", ctypes.c_ulonglong),
                    ("ullAvailPhys", ctypes.c_ulonglong),
                    ("ullTotalPageFile", ctypes.c_ulonglong),
                    ("ullAvailPageFile", ctypes.c_ulonglong),
                    ("ullTotalVirtual", ctypes.c_ulonglong),
                    ("ullAvailVirtual", ctypes.c_ulonglong),
                    ("ullAvailExtendedVirtual", ctypes.c_ulonglong),
                ]

            stat = _MemStatus()
            stat.dwLength = ctypes.sizeof(_MemStatus)
            windll = getattr(ctypes, "windll", None)
            if windll is not None and windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(stat)):
                return float(stat.ullTotalPhys) / (1024**3)
        elif hasattr(os, "sysconf"):
            pages = os.sysconf("SC_PHYS_PAGES")
            page_size = os.sysconf("SC_PAGE_SIZE")
            return float(pages * page_size) / (1024**3)
    except (OSError, ValueError, AttributeError):
        pass
    return 4.0


def recommended_preset() -> str:
    """Devuelve 'eco' en equipos de <= 3 GB RAM, si no 'balanced'."""
    return "eco" if _detect_total_ram_gb() <= 3.0 else "balanced"


class _BridgeActionsMixin:
    """Acciones compartidas entre AppBridge real y placeholder."""

    def getExtensionPath(self) -> str:
        from core.browser_hosts import get_extension_dir

        ext_dir = get_extension_dir()
        return str(ext_dir) if ext_dir else ""

    def openExtensionFolder(self) -> bool:
        path = self.getExtensionPath()
        if not path:
            logger.warning("Carpeta browser-extension/ no encontrada.")
            return False
        try:
            _open_path_with_os(path)
            return True
        except Exception as exc:  # noqa: BLE001
            logger.error("No se pudo abrir la carpeta de extensión: %s", exc)
            return False

    def detectBrowsers(self) -> list[dict[str, Any]]:
        from core.browser_hosts import detect_installed_browsers

        return detect_installed_browsers()

    def installBrowserHosts(self) -> dict[str, Any]:
        from core.browser_hosts import install_browser_hosts

        return install_browser_hosts(only_installed=True)

    def refreshSidecars(self) -> list[dict[str, Any]]:
        from core.sidecars import SidecarManager

        scan = SidecarManager().scan_all()
        return [
            {
                "name": info.name,
                "status": "available" if info.available else "missing",
                "version": info.version or "N/A",
                "path": info.path or "No encontrado",
                "origin": info.origin,
                "warnings": [info.warning] if info.warning else [],
            }
            for info in scan.values()
        ]

    def updateSidecar(self, name: str = "yt-dlp") -> None:
        """Actualiza un sidecar en un hilo secundario sin bloquear la UI."""

        def _worker() -> None:
            from core.sidecars import SidecarManager

            try:
                info = asyncio.run(SidecarManager().update_sidecar(name))
                logger.info("Sidecar %s actualizado (%s, origin=%s)", info.name, info.version, info.origin)
            except Exception as exc:  # noqa: BLE001
                logger.error("Error actualizando sidecar %s: %s", name, exc)

        threading.Thread(target=_worker, daemon=True).start()

    def pingExtensionBridge(self) -> bool:
        from core.runtime_state import read_runtime_state

        return read_runtime_state() is not None


# --- Placeholder classes with ClassVar to avoid RUF012 ---


class _TaskListModel:
    """Placeholder base para TaskListModel cuando PySide6 no está disponible."""

    RoleRoles: ClassVar[dict[bytes, int]] = {}

    def rowCount(self, *args: Any) -> int:
        return 0

    def data(self, *args: Any) -> object | None:
        return None

    def update_tasks(self, *args: Any) -> None:
        pass

    def get_task(self, *args: Any) -> dict[str, Any] | None:
        return None


class _AppBridge(_BridgeActionsMixin):
    """Placeholder base para AppBridge cuando PySide6 no está disponible."""

    connected: ClassVar[bool] = False
    preset: ClassVar[str] = "balanced"
    category_filter: ClassVar[str] = "Todas"
    active_segments: ClassVar[list[str]] = []
    global_speed: ClassVar[float] = 0.0

    def connectDaemon(self) -> None:
        logger.info("connectDaemon placeholder llamado")

    def addDownload(
        self,
        url: str | None = None,
        filename: str | None = None,
        dest_dir: str | None = None,
        **kwargs: Any,
    ) -> None:
        logger.info("addDownload placeholder: %s", url)

    def pauseTask(self, task_id: str) -> None:
        logger.info("pauseTask placeholder: %s", task_id)

    def resumeTask(self, task_id: str) -> None:
        logger.info("resumeTask placeholder: %s", task_id)

    def cancelTask(self, task_id: str) -> None:
        logger.info("cancelTask placeholder: %s", task_id)

    def refreshLink(self, task_id: str, new_url: str) -> None:
        logger.info("refreshLink placeholder: %s -> %s", task_id, new_url)

    def setPreset(self, name: str) -> None:
        logger.info("setPreset placeholder: %s", name)

    def setGlobalSpeedLimit(self, limit: int) -> None:
        logger.info("setGlobalSpeedLimit placeholder: %s", limit)

    def explainUrl(self, url: str) -> None:
        logger.info("explainUrl placeholder: %s", url)


if _PYSIDE_AVAILABLE:
    from PySide6.QtCore import QAbstractListModel, QObject

    class TaskListModel(QAbstractListModel):
        """Modelo virtualizado de tareas para la UI Qt."""

        RoleRoles: ClassVar[dict[bytes, int]] = {
            b"taskId": 0,
            b"filename": 1,
            b"url": 2,
            b"status": 3,
            b"engine": 4,
            b"progress": 5,
            b"downloadedBytes": 6,
            b"totalBytes": 7,
            b"speedBps": 8,
            b"etaSeconds": 9,
            b"errorMessage": 10,
            b"segments": 11,
        }

        def __init__(self, parent: Any = None) -> None:
            super().__init__(parent)
            self._tasks: dict[str, dict[str, Any]] = {}
            self._filter: str | None = None

        def rowCount(self, parent: Any = None) -> int:
            return len(self._tasks)

        def data(self, index: Any, role: Any = None) -> Any:
            if not index.isValid():
                return None
            row = index.row()
            if row < 0 or row >= len(self._tasks):
                return None
            task = list(self._tasks.values())[row]
            if role is None or role == b"display":
                return str(task.get("filename", ""))
            for rb, ri in self.RoleRoles.items():
                if role == ri:
                    return task.get(self._role_name(rb), "")
            return None

        def _role_name(self, rb: bytes) -> str:
            names = {
                b"taskId": "taskId",
                b"filename": "filename",
                b"url": "url",
                b"status": "status",
                b"engine": "engine",
                b"progress": "progress",
                b"downloadedBytes": "downloadedBytes",
                b"totalBytes": "totalBytes",
                b"speedBps": "speedBps",
                b"etaSeconds": "etaSeconds",
                b"errorMessage": "errorMessage",
                b"segments": "segments",
            }
            return names.get(rb, "")

        def update_tasks(self, tasks: dict[str, dict[str, Any]], filter_cat: str | None = None) -> None:
            self.beginResetModel()
            self._tasks = tasks or {}
            self._filter = filter_cat
            self.endResetModel()

        def get_task(self, task_id: str) -> dict[str, Any] | None:
            return self._tasks.get(task_id)

    class AppBridge(_BridgeActionsMixin, QObject):
        """Bridge Qt con acciones de sidecars, extensión y daemon."""

        connected: ClassVar[bool] = False
        preset: ClassVar[str] = "balanced"
        category_filter: ClassVar[str] = "Todas"
        active_segments: ClassVar[list[str]] = []
        global_speed: ClassVar[float] = 0.0

        def connectDaemon(self) -> None:
            logger.info("connectDaemon solicitado")

        def addDownload(
            self,
            url: str | None = None,
            filename: str | None = None,
            dest_dir: str | None = None,
            **kwargs: Any,
        ) -> None:
            logger.info("addDownload: %s", url)

        def pauseTask(self, task_id: str) -> None:
            logger.info("pauseTask: %s", task_id)

        def resumeTask(self, task_id: str) -> None:
            logger.info("resumeTask: %s", task_id)

        def cancelTask(self, task_id: str) -> None:
            logger.info("cancelTask: %s", task_id)

        def refreshLink(self, task_id: str, new_url: str) -> None:
            logger.info("refreshLink: %s -> %s", task_id, new_url)

        def setPreset(self, name: str) -> None:
            if name in ("eco", "balanced", "turbo"):
                self.preset = name  # type: ignore[assignment]

        def setGlobalSpeedLimit(self, limit: int) -> None:
            self.global_speed = float(limit) if limit >= 0 else 0.0  # type: ignore[assignment]

        def explainUrl(self, url: str) -> None:
            logger.info("explainUrl: %s", url)
else:
    TaskListModel = _TaskListModel  # type: ignore
    AppBridge = _AppBridge  # type: ignore

__all__ = ["AppBridge", "TaskListModel", "__version__", "recommended_preset"]
__version__ = "2.0.0"
