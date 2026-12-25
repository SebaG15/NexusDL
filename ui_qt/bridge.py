"""Pontesco entre el backend de Aria2DM y la interfaz Qt.

Provee TaskListModel (QAbstractListModel virtualizado) y AppBridge (QObject
con Property/Signal/Slot) para la comunicación backend↔frontend sin bloquear
el hilo UI. Si PySide6 no está instalado, las clases son *placeholders* que
permiten py_compile y ruff pasar sin errores.

Las reales se conectan vía WebSocket JSON-RPC en un hilo asyncio secundario
y emiten señales queued() a Qt.
"""
import logging
from typing import ClassVar

logger = logging.getLogger("aria2dm.ui_qt.bridge")

# Flag para saber si PySide6 está disponible al importar tiempo
_PYSIDE_AVAILABLE = False

try:
    from PySide6.QtCore import QAbstractListModel, QObject
    _PYSIDE_AVAILABLE = True
except ImportError:
    pass


# --- Placeholder classes with ClassVar to avoid RUF012 ---

class _TaskListModel:
    """Placeholder base para TaskListModel cuando PySide6 no está disponible."""

    # Usar ClassVar para evitar RUF012 (atributos de clase inmutables por tipo)
    RoleRoles: ClassVar[dict[bytes, int]] = {}

    def rowCount(self, *args) -> int:
        return 0

    def data(self, *args) -> object | None:
        return None

    def update_tasks(self, *args) -> None:
        pass

    def get_task(self, *args) -> dict | None:
        return None


class _AppBridge:
    """Placeholder base para AppBridge cuando PySide6 no está disponible."""

    # Usar ClassVar para atributos de clase inmutables por tipo
    connected: ClassVar[bool] = False
    preset: ClassVar[str] = "balanced"
    category_filter: ClassVar[str] = "Todas"
    active_segments: ClassVar[list[str]] = []
    global_speed: ClassVar[float] = 0.0

    def connectDaemon(self) -> None:
        logger.info("connectDaemon placeholder llamado")

    def addDownload(self, url: str | None = None,
                    filename: str | None = None,
                    dest_dir: str | None = None,
                    **kwargs) -> None:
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

    def refreshSidecars(self) -> None:
        logger.info("refreshSidecars placeholder llamado")


# --- Condición en tiempo real: si PySide6 está, sobrescribir con clases reales ---
# Este bloque se ejecuta al importar el módulo. Usamos ClassVar en las clases
# reales también para satisfacer al linter.

if _PYSIDE_AVAILABLE:
    from PySide6.QtCore import QAbstractListModel, QObject

    class TaskListModel(QAbstractListModel):
        """Modelo virtualizado de tareas para la UI Qt."""

        # ClassVar para RUF012 compliance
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

        def __init__(self, parent=None):
            super().__init__(parent)
            self._tasks: dict[str, dict] = {}

        def rowCount(self, parent=None) -> int:
            return len(self._tasks)

        def data(self, index, role=None):
            if not index.isValid():
                return None
            row = index.row()
            if row < 0 or row >= len(self._tasks):
                return None
            task = self._tasks[row]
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

        def update_tasks(self, tasks: dict[str, dict], filter_cat: str | None = None) -> None:
            self.beginResetModel()
            self._tasks = tasks or {}
            self._filter = filter_cat
            self.endResetModel()

        def get_task(self, task_id: str) -> dict | None:
            return self._tasks.get(task_id)

    class AppBridge(QObject):
        """Bridge Qt con Property/Signal/Slot para la UI."""

        # ClassVar para RUF012 compliance (instead of instance init)
        connected: ClassVar[bool] = False
        preset: ClassVar[str] = "balanced"
        category_filter: ClassVar[str] = "Todas"
        active_segments: ClassVar[list[str]] = []
        global_speed: ClassVar[float] = 0.0

        def connectDaemon(self) -> None:
            logger.info("connectDaemon solicitado")

        def addDownload(self, url: str | None = None,
                        filename: str | None = None,
                        dest_dir: str | None = None,
                        **kwargs) -> None:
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

        def refreshSidecars(self) -> None:
            logger.info("refreshSidecars")
else:
    # PySide6 no disponible: mantener placeholders como objetos del módulo
    TaskListModel = _TaskListModel  # type: ignore
    AppBridge = _AppBridge  # type: ignore

# Asegurar que las nombres del módulo sean consistentes para el linter
__all__ = ["AppBridge", "TaskListModel", "__version__"]
__version__ = "4.2.0"
