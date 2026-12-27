"""Puente entre el backend de Aria2DM y la interfaz Qt.

Provee TaskListModel (QAbstractListModel virtualizado) y AppBridge (QObject)
para la comunicación backend↔frontend sin bloquear el hilo UI. Si PySide6 no
está instalado, las clases son placeholders que permiten py_compile y ruff
pasar sin errores.
"""
from __future__ import annotations

import asyncio
import json
import logging
import threading
from typing import Any, ClassVar

from core.app_paths import (
    ensure_writable_dir,
    get_default_download_dir,
    get_settings_path,
)
from core.hardware import detect_hardware
from core.hardware import recommend_preset as _hw_recommend_preset
from core.version import APP_VERSION

logger = logging.getLogger("aria2dm.ui_qt.bridge")

# Flag para saber si PySide6 está disponible al importar tiempo
_PYSIDE_AVAILABLE = False

try:
    from PySide6.QtCore import Property, QAbstractListModel, QObject, Signal

    _PYSIDE_AVAILABLE = True
except ImportError:
    pass


def _qslot(*types: str, result: str | None = None) -> Any:
    """@Slot de PySide6 si está disponible; no-op en modo placeholder."""

    def _decorator(fn: Any) -> Any:
        if not _PYSIDE_AVAILABLE:
            return fn
        from PySide6.QtCore import Slot

        if result is not None:
            return Slot(*types, result=result)(fn)
        if types:
            return Slot(*types)(fn)
        return Slot()(fn)

    return _decorator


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


def recommended_preset() -> str:
    """Devuelve el preset recomendado según hardware detectado (eco <= 3 GB RAM)."""
    preset, _reasons = _hw_recommend_preset()
    return preset


def normalize_task(task: dict[str, Any]) -> dict[str, Any]:
    """Normaliza una fila de SQLite al formato que usa la UI."""
    task_id = str(task.get("taskId") or task.get("id") or "")
    status = str(task.get("status") or "pending")
    if status == "active":
        status = "active"
    total = int(task.get("totalBytes") or task.get("total_bytes") or 0)
    done = int(task.get("downloadedBytes") or task.get("downloaded_bytes") or 0)
    progress = float(task.get("progress") or 0.0)
    if 0.0 < progress <= 1.0 and progress < 1 and done == 0 and total > 0:
        done = int(total * progress)
    if total > 0 and done > 0 and progress == 0.0:
        progress = min(1.0, done / total)
    if status in ("complete", "completed"):
        progress = 1.0
        done = done or total
    segments = task.get("segments")
    if not isinstance(segments, list):
        segments = []
    return {
        "taskId": task_id,
        "filename": str(task.get("filename") or task_id or "descarga"),
        "url": str(task.get("url") or ""),
        "destDir": str(task.get("destDir") or task.get("dest_dir") or ""),
        "status": status,
        "engine": str(task.get("engine") or ""),
        "engineChain": str(task.get("engineChain") or task.get("engine_chain") or ""),
        "progress": max(0.0, min(1.0, progress)),
        "downloadedBytes": done,
        "totalBytes": total,
        "speedBps": float(task.get("speedBps") or 0.0),
        "etaSeconds": int(task.get("etaSeconds") or 0),
        "errorMessage": str(task.get("errorMessage") or task.get("error_message") or ""),
        "segments": segments,
    }


def _status_in_category(status: str, category: str) -> bool:
    if category in ("", "Todas", "todas", "all"):
        return True
    if category in ("downloading", "Descargando"):
        return status in ("active", "pending", "downloading")
    if category in ("paused", "Pausadas"):
        return status == "paused"
    if category in ("completed", "Completadas"):
        return status in ("complete", "completed")
    if category in ("expired", "Expiradas"):
        return status == "expired_link"
    if category in ("error", "Error"):
        return status == "error"
    return True


class _BridgeActionsMixin:
    """Acciones compartidas entre AppBridge real y placeholder."""

    def _load_runtime(self) -> Any:
        from core.runtime_state import read_runtime_state

        try:
            return read_runtime_state()
        except Exception:  # noqa: BLE001
            return None

    def defaultDownloadDir(self) -> str:
        saved = self._settings_from_disk().get("default_download_dir")
        if isinstance(saved, str) and saved.strip():
            ok, _msg = ensure_writable_dir(saved)
            if ok:
                return saved.strip()
        return str(get_default_download_dir())

    def chromiumExtensionId(self) -> str:
        from core.browser_hosts import DEFAULT_CHROMIUM_EXT_ID

        return DEFAULT_CHROMIUM_EXT_ID

    def firefoxExtensionId(self) -> str:
        from core.browser_hosts import DEFAULT_FIREFOX_EXT_ID

        return DEFAULT_FIREFOX_EXT_ID

    def validateDestDir(self, path: str) -> str:
        ok, message = ensure_writable_dir(path)
        return "" if ok else message

    def explainUrl(self, url: str) -> dict[str, Any]:
        """Analiza la URL con probe corto y devuelve la decisión para la UI."""
        cleaned = (url or "").strip()
        if not cleaned:
            return {
                "engine": None,
                "label": "",
                "reason": "",
                "chain": [],
                "fallbacks": [],
                "transport": None,
                "error": None,
                "extractor": None,
            }
        try:
            from core.router import SmartRouter

            decision = SmartRouter().analyze_url(cleaned, probe=True, timeout=1.8)
            data = decision.model_dump()
        except Exception as exc:  # noqa: BLE001
            logger.warning("explainUrl falló para %s: %s", cleaned, exc)
            data = {
                "engine": None,
                "label": "Automático",
                "reason": f"error: {type(exc).__name__}",
                "chain": [],
                "fallbacks": [],
                "transport": None,
                "error": None,
                "extractor": None,
            }
        return data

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
        order = ["libtorrent", "aria2c", "yt-dlp", "ffmpeg", "N_m3u8DL-RE", "rclone", "gallery-dl"]
        names = [n for n in order if n in scan] + [n for n in scan if n not in order]
        rows: list[dict[str, Any]] = []
        for key in names:
            info = scan[key]
            version = (info.version or "").strip()
            rows.append(
                {
                    "name": info.name,
                    "status": "available" if info.available else "missing",
                    "version": version if version else "No disponible",
                    "path": info.path or "No encontrado",
                    "origin": info.origin,
                    "warnings": [info.warning] if info.warning else [],
                }
            )
        return rows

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
        return self._load_runtime() is not None

    def _compute_hardware_summary(self) -> str:
        try:
            profile = detect_hardware(get_default_download_dir())
            disk = "HDD" if profile.is_rotational is True else ("SSD" if profile.is_rotational is False else "disco ?")
            return f"{profile.recommended_preset} · {profile.total_ram_gb:.1f} GB RAM · {disk}"
        except Exception:  # noqa: BLE001
            return f"{recommended_preset()} · RAM ?"

    def _compute_extension_status(self) -> str:
        try:
            from core.browser_hosts import NATIVE_HOST_NAME, _browser_manifest_targets

            for target in _browser_manifest_targets():
                manifest_dir = target["dir"]
                profile_root = manifest_dir.parent
                candidate = manifest_dir / f"{NATIVE_HOST_NAME}.json"
                if candidate.is_file() and profile_root.is_dir():
                    return "Extensión: lista"
        except Exception:  # noqa: BLE001, S110
            pass
        return "Extensión: pendiente"

    def _settings_from_disk(self) -> dict[str, Any]:
        try:
            path = get_settings_path()
            if path.is_file():
                data = json.loads(path.read_text(encoding="utf-8"))
                if isinstance(data, dict):
                    return data
        except (OSError, ValueError):
            pass
        return {}

    def saveSettings(self, host: str, port: int, preset: str, limit_kb: int) -> str:
        """Persiste ajustes y aplica preset/límite al daemon si está conectado."""
        host_clean = (host or "").strip() or "127.0.0.1"
        try:
            port_clean = int(port)
        except (TypeError, ValueError):
            return "Puerto inválido."
        if not (1 <= port_clean <= 65535):
            return "El puerto debe estar entre 1 y 65535."
        if preset not in ("eco", "balanced", "turbo"):
            preset = "balanced"
        limit_bytes = max(0, int(limit_kb or 0)) * 1024
        payload = {
            "host": host_clean,
            "port": port_clean,
            "preset": preset,
            "speed_limit_bytes": limit_bytes,
        }
        try:
            path = get_settings_path()
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(json.dumps(payload, indent=2), encoding="utf-8")
        except OSError as exc:
            return f"No se pudieron guardar los ajustes: {exc}"
        self._apply_preset(preset)
        self._apply_speed_limit(limit_bytes)
        return ""

    def _rpc_sync(self, method: str, params: dict[str, Any], timeout: float = 4.0) -> dict[str, Any]:
        state = self._load_runtime()
        if state is None:
            return {"error": "Core Daemon is not running"}
        from core.ws_compat import rpc_call

        async def _call() -> dict[str, Any]:
            return await asyncio.wait_for(
                rpc_call(f"ws://{state.host}:{state.port}", state.token, method, params),
                timeout=timeout,
            )

        try:
            return asyncio.run(_call())
        except Exception as exc:  # noqa: BLE001
            return {"error": f"{type(exc).__name__}: {exc}"}

    def _spawn_rpc(self, method: str, params: dict[str, Any]) -> None:
        threading.Thread(target=self._rpc_sync, args=(method, params), daemon=True).start()

    def _apply_preset(self, preset: str) -> None:
        self._spawn_rpc("preset.set", {"preset": preset})

    def _apply_speed_limit(self, limit_bytes: int) -> None:
        self._spawn_rpc("speed_limit.set", {"limit": int(limit_bytes)})


# --- Placeholder classes with ClassVar to avoid RUF012 ---


class _TaskListModel:
    """Placeholder base para TaskListModel cuando PySide6 no está disponible."""

    RoleRoles: ClassVar[dict[bytes, int]] = {}

    def rowCount(self, *args: Any) -> int:
        return 0

    def data(self, *args: Any) -> object | None:
        return None

    def update_tasks(self, *args: Any, **kwargs: Any) -> None:
        pass

    def get_task(self, *args: Any) -> dict[str, Any] | None:
        return None

    def roleNames(self) -> dict[int, bytes]:
        return {}


class _AppBridge(_BridgeActionsMixin):
    """Placeholder base para AppBridge cuando PySide6 no está disponible."""

    connected: ClassVar[bool] = False
    preset: ClassVar[str] = "balanced"
    category_filter: ClassVar[str] = "Todas"
    global_speed: ClassVar[float] = 0.0
    daemon_host: ClassVar[str] = "127.0.0.1"
    daemon_port: ClassVar[int] = 6810
    task_counts: ClassVar[dict[str, int]] = {}
    hardware_summary: ClassVar[str] = ""
    extension_status: ClassVar[str] = ""
    selected_task_id: ClassVar[str] = ""
    selected_task_title: ClassVar[str] = ""
    selected_task_url: ClassVar[str] = ""
    selected_task_error: ClassVar[str] = ""
    selected_task_status: ClassVar[str] = ""
    selected_task_chain: ClassVar[str] = ""
    selected_segments: ClassVar[list[dict[str, Any]]] = []
    toast_message: ClassVar[str] = ""
    toast_kind: ClassVar[str] = "info"

    def setTaskModel(self, model: Any) -> None:
        self._task_model = model

    def connectDaemon(self) -> bool:
        return False

    def refreshStatus(self) -> None:
        pass

    def refreshTasks(self) -> None:
        pass

    def setCategory(self, category: str) -> None:
        self.category_filter = category

    def selectTask(self, task_id: str) -> None:
        self.selected_task_id = task_id

    def addDownload(
        self,
        url: str = "",
        filename: str = "",
        dest_dir: str = "",
        engine: str = "",
        mirrors: str = "",
        speed_limit: int = 0,
    ) -> str:
        return "PySide6 no disponible"

    def pauseTask(self, task_id: str) -> None:
        pass

    def resumeTask(self, task_id: str) -> None:
        pass

    def cancelTask(self, task_id: str) -> None:
        pass

    def refreshLink(self, task_id: str, new_url: str) -> None:
        pass

    def setPreset(self, name: str) -> None:
        self.preset = name

    def setGlobalSpeedLimit(self, limit: int) -> None:
        self.global_speed = float(limit)

    def chromiumExtensionId(self) -> str:
        return ""

    def firefoxExtensionId(self) -> str:
        return ""

    def showToast(self, message: str, kind: str = "info") -> None:
        self.toast_message = message
        self.toast_kind = kind


if _PYSIDE_AVAILABLE:
    from PySide6.QtCore import Property, QAbstractListModel, QObject, Signal

    class TaskListModel(QAbstractListModel):
        """Modelo virtualizado de tareas para la UI Qt."""

        _ROLE_SPEC: ClassVar[list[tuple[str, int]]] = [
            ("taskId", 0),
            ("filename", 1),
            ("url", 2),
            ("status", 3),
            ("engine", 4),
            ("progress", 5),
            ("downloadedBytes", 6),
            ("totalBytes", 7),
            ("speedBps", 8),
            ("etaSeconds", 9),
            ("errorMessage", 10),
            ("segments", 11),
            ("engineChain", 12),
            ("destDir", 13),
        ]
        RoleRoles: ClassVar[dict[bytes, int]] = {name.encode(): idx for name, idx in _ROLE_SPEC}

        def __init__(self, parent: Any = None) -> None:
            super().__init__(parent)
            self._tasks: dict[str, dict[str, Any]] = {}
            self._rows: list[dict[str, Any]] = []
            self._filter: str | None = None

        def roleNames(self) -> dict[int, bytes]:
            return {idx: name.encode() for name, idx in self._ROLE_SPEC}

        def rowCount(self, parent: Any = None) -> int:
            if parent is not None and getattr(parent, "isValid", lambda: False)():
                return 0
            return len(self._rows)

        def data(self, index: Any, role: Any = None) -> Any:
            if not index.isValid():
                return None
            row = index.row()
            if row < 0 or row >= len(self._rows):
                return None
            task = self._rows[row]
            if role is None or role == b"display":
                return str(task.get("filename", ""))
            if isinstance(role, int):
                for name, idx in self._ROLE_SPEC:
                    if idx == role:
                        return task.get(name, "")
                return None
            if isinstance(role, bytes):
                name_str = role.decode("utf-8", errors="ignore")
                return task.get(name_str, "")
            if isinstance(role, str):
                return task.get(role, "")
            return None

        def update_tasks(self, tasks: dict[str, dict[str, Any]] | list[dict[str, Any]] | None, filter_cat: str | None = None) -> None:
            self.beginResetModel()
            items = list(tasks.values()) if isinstance(tasks, dict) else list(tasks or [])
            normalized = [normalize_task(t) for t in items]
            self._tasks = {t["taskId"]: t for t in normalized}
            self._filter = filter_cat
            cat = filter_cat or "Todas"
            self._rows = [t for t in normalized if _status_in_category(t["status"], cat)]
            self.endResetModel()

        def get_task(self, task_id: str) -> dict[str, Any] | None:
            return self._tasks.get(task_id)

        def all_tasks(self) -> list[dict[str, Any]]:
            return list(self._tasks.values())

    class AppBridge(_BridgeActionsMixin, QObject):
        """Bridge Qt con acciones de sidecars, extensión, daemon y tareas.

        Expone propiedades Qt reales para que QML nunca reciba `undefined`.
        """

        presetChanged = Signal()
        globalSpeedChanged = Signal()
        statusChanged = Signal()
        categoryChanged = Signal()
        tasksChanged = Signal()
        selectionChanged = Signal()
        toastChanged = Signal()

        def __init__(self, parent: Any = None) -> None:
            super().__init__(parent)
            self._task_model: Any = None
            self._all_tasks: dict[str, dict[str, Any]] = {}
            self._connected = False
            self._preset = recommended_preset()
            self._category_filter = "Todas"
            self._global_speed = 0.0
            self._daemon_host = "127.0.0.1"
            self._daemon_port = 6810
            self._task_counts: dict[str, int] = {
                "Todas": 0,
                "downloading": 0,
                "paused": 0,
                "completed": 0,
                "expired": 0,
                "error": 0,
            }
            self._hardware_summary = self._compute_hardware_summary()
            self._extension_status = self._compute_extension_status()
            self._selected_task_id = ""
            self._selected_task_title = ""
            self._selected_task_url = ""
            self._selected_task_error = ""
            self._selected_task_status = ""
            self._selected_task_chain = ""
            self._selected_segments: list[dict[str, Any]] = []
            self._toast_message = ""
            self._toast_kind = "info"
            self._prev_bytes: dict[str, int] = {}
            self._prev_time: float = 0.0
            self._refresh_runtime_fields()

        # ---------- Propiedades ----------
        def _get_connected(self) -> bool:
            return self._connected

        def _get_preset(self) -> str:
            return self._preset

        def _set_preset(self, name: str) -> None:
            if isinstance(name, str) and name in ("eco", "balanced", "turbo") and name != self._preset:
                self._preset = name
                self.presetChanged.emit()

        def _get_category_filter(self) -> str:
            return self._category_filter

        def _get_global_speed(self) -> float:
            return self._global_speed

        def _set_global_speed(self, value: int) -> None:
            try:
                new_value = float(value) if int(value) >= 0 else 0.0
            except (TypeError, ValueError):
                new_value = 0.0
            if new_value != self._global_speed:
                self._global_speed = new_value
                self.globalSpeedChanged.emit()

        def _get_daemon_host(self) -> str:
            return self._daemon_host

        def _get_daemon_port(self) -> int:
            return self._daemon_port

        def _get_task_counts(self) -> dict[str, int]:
            return self._task_counts

        def _get_hardware_summary(self) -> str:
            return self._hardware_summary

        def _get_extension_status(self) -> str:
            return self._extension_status

        def _get_selected_task_id(self) -> str:
            return self._selected_task_id

        def _get_selected_task_title(self) -> str:
            return self._selected_task_title

        def _get_selected_task_url(self) -> str:
            return self._selected_task_url

        def _get_selected_task_error(self) -> str:
            return self._selected_task_error

        def _get_selected_task_status(self) -> str:
            return self._selected_task_status

        def _get_selected_task_chain(self) -> str:
            return self._selected_task_chain

        def _get_selected_segments(self) -> list[dict[str, Any]]:
            return self._selected_segments

        def _set_selected_segments(self, segments: Any) -> None:
            if isinstance(segments, list):
                self._selected_segments = segments
                self.selectionChanged.emit()

        def _get_toast_message(self) -> str:
            return self._toast_message

        def _get_toast_kind(self) -> str:
            return self._toast_kind

        connected = Property(bool, _get_connected, notify=statusChanged)
        preset = Property(str, _get_preset, _set_preset, notify=presetChanged)
        category_filter = Property(str, _get_category_filter, notify=categoryChanged)
        global_speed = Property(float, _get_global_speed, _set_global_speed, notify=globalSpeedChanged)
        daemon_host = Property(str, _get_daemon_host, notify=statusChanged)
        daemon_port = Property(int, _get_daemon_port, notify=statusChanged)
        task_counts = Property("QVariantMap", _get_task_counts, notify=tasksChanged)
        hardware_summary = Property(str, _get_hardware_summary, notify=statusChanged)
        extension_status = Property(str, _get_extension_status, notify=statusChanged)
        selected_task_id = Property(str, _get_selected_task_id, notify=selectionChanged)
        selected_task_title = Property(str, _get_selected_task_title, notify=selectionChanged)
        selected_task_url = Property(str, _get_selected_task_url, notify=selectionChanged)
        selected_task_error = Property(str, _get_selected_task_error, notify=selectionChanged)
        selected_task_status = Property(str, _get_selected_task_status, notify=selectionChanged)
        selected_task_chain = Property(str, _get_selected_task_chain, notify=selectionChanged)
        selected_segments = Property("QVariantList", _get_selected_segments, _set_selected_segments, notify=selectionChanged)
        toast_message = Property(str, _get_toast_message, notify=toastChanged)
        toast_kind = Property(str, _get_toast_kind, notify=toastChanged)

        # ---------- Internos ----------
        def _refresh_runtime_fields(self) -> None:
            state = self._load_runtime()
            if state is not None:
                self._connected = True
                self._daemon_host = state.host
                self._daemon_port = state.port
            else:
                self._connected = False
                settings = self._settings_from_disk()
                if isinstance(settings.get("host"), str) and settings["host"]:
                    self._daemon_host = settings["host"]
                if isinstance(settings.get("port"), int) and settings["port"] > 0:
                    self._daemon_port = settings["port"]
            self._hardware_summary = self._compute_hardware_summary()
            self._extension_status = self._compute_extension_status()

        def _set_toast(self, message: str, kind: str = "info") -> None:
            self._toast_message = message
            self._toast_kind = kind
            self.toastChanged.emit()

        @_qslot("QObject")
        def setTaskModel(self, model: Any) -> None:
            self._task_model = model

        @_qslot(result="bool")
        def connectDaemon(self) -> bool:
            state = self._load_runtime()
            if state is None:
                self._connected = False
                self.statusChanged.emit()
                self._set_toast("Daemon desconectado. Se iniciará automáticamente al abrir la app.", "error")
                return False
            response = self._rpc_sync("ping", {}, timeout=2.0)
            ok = response.get("result") == "pong"
            self._connected = ok
            self._daemon_host = state.host
            self._daemon_port = state.port
            self.statusChanged.emit()
            if ok:
                self.refreshTasks()
                self._set_toast("Conectado al daemon.", "success")
            else:
                self._set_toast("El daemon no responde. Reintenta en unos segundos.", "error")
            return ok

        @_qslot()
        def refreshStatus(self) -> None:
            previous = (self._connected, self._daemon_host, self._daemon_port)
            self._refresh_runtime_fields()
            if previous != (self._connected, self._daemon_host, self._daemon_port):
                self.statusChanged.emit()

        @_qslot()
        def refreshTasks(self) -> None:
            state = self._load_runtime()
            if state is None:
                self._connected = False
                self.statusChanged.emit()
                return
            response = self._rpc_sync("task.list", {}, timeout=2.0)
            result = response.get("result")
            if not isinstance(result, list):
                return
            normalized = [normalize_task(t) for t in result]
            import time as _time

            now = _time.monotonic()
            dt = now - self._prev_time if self._prev_time > 0 else 0.0
            total_speed = 0.0
            for t in normalized:
                tid = t["taskId"]
                done = int(t.get("downloadedBytes") or 0)
                speed = 0.0
                if t["status"] in ("active", "pending") and dt > 0.1:
                    prev = self._prev_bytes.get(tid, done)
                    speed = max(0.0, (done - prev) / dt)
                t["speedBps"] = speed
                total = int(t.get("totalBytes") or 0)
                t["etaSeconds"] = int((total - done) / speed) if speed > 0 and total > done else 0
                total_speed += speed
                self._prev_bytes[tid] = done
            self._prev_time = now
            self._all_tasks = {t["taskId"]: t for t in normalized}
            self._recompute_counts()
            self._set_global_speed(total_speed)
            if self._task_model is not None:
                self._task_model.update_tasks(self._all_tasks, self._category_filter)
            self.tasksChanged.emit()
            if self._selected_task_id:
                self._apply_selection(self._selected_task_id, emit=False)

        def _recompute_counts(self) -> None:
            counts = {"Todas": len(self._all_tasks), "downloading": 0, "paused": 0, "completed": 0, "expired": 0, "error": 0}
            for task in self._all_tasks.values():
                status = task["status"]
                if status in ("active", "pending", "downloading"):
                    counts["downloading"] += 1
                elif status == "paused":
                    counts["paused"] += 1
                elif status in ("complete", "completed"):
                    counts["completed"] += 1
                elif status == "expired_link":
                    counts["expired"] += 1
                elif status == "error":
                    counts["error"] += 1
            self._task_counts = counts

        @_qslot("QString")
        def setCategory(self, category: str) -> None:
            if category == self._category_filter:
                return
            self._category_filter = category
            self.categoryChanged.emit()
            if self._task_model is not None:
                self._task_model.update_tasks(self._all_tasks, category)

        def _synthetic_segments(self, progress: float, status: str) -> list[dict[str, Any]]:
            count = 8
            done = round(max(0.0, min(1.0, progress)) * count)
            rows: list[dict[str, Any]] = []
            for i in range(count):
                if i < done or status in ("complete", "completed"):
                    seg_status = "done"
                elif i == done and status in ("active", "pending", "downloading"):
                    seg_status = "active"
                else:
                    seg_status = "pending"
                rows.append({"index": i, "status": seg_status})
            return rows

        def _apply_selection(self, task_id: str, *, emit: bool = True) -> None:
            task = self._all_tasks.get(task_id)
            if task is None:
                self._selected_task_id = ""
                self._selected_task_title = ""
                self._selected_task_url = ""
                self._selected_task_error = ""
                self._selected_task_status = ""
                self._selected_task_chain = ""
                self._selected_segments = []
            else:
                self._selected_task_id = task_id
                self._selected_task_title = task["filename"]
                self._selected_task_url = task["url"]
                self._selected_task_error = task["errorMessage"]
                self._selected_task_status = task["status"]
                self._selected_task_chain = task["engineChain"]
                segments = task.get("segments") or []
                if not segments and self._connected:
                    response = self._rpc_sync("task.segments", {"id": task_id}, timeout=1.5)
                    result = response.get("result")
                    if isinstance(result, list):
                        segments = result
                if segments:
                    self._selected_segments = segments
                else:
                    self._selected_segments = self._synthetic_segments(task["progress"], task["status"])
            if emit:
                self.selectionChanged.emit()

        @_qslot("QString")
        def selectTask(self, task_id: str) -> None:
            self._apply_selection(task_id)

        @_qslot("QString", "QString", "QString", "QString", "QString", "int", result="QString")
        def addDownload(
            self,
            url: str,
            filename: str = "",
            dest_dir: str = "",
            engine: str = "",
            mirrors: str = "",
            speed_limit: int = 0,
        ) -> str:
            cleaned = (url or "").strip()
            if not cleaned:
                return "Pega una URL para descargar."
            target_dir = (dest_dir or "").strip() or self.defaultDownloadDir()
            ok, message = ensure_writable_dir(target_dir)
            if not ok:
                return message
            state = self._load_runtime()
            if state is None:
                self._set_toast("Daemon desconectado. Espera a que termine de iniciar.", "error")
                return "Daemon desconectado. Espera a que termine de iniciar."
            params: dict[str, Any] = {
                "url": cleaned,
                "dest_dir": target_dir,
                "filename": (filename or "").strip(),
                "auto": True,
            }
            if engine and engine not in ("auto", "Automático (Recomendado)", "Automático"):
                params["engine"] = engine
            if mirrors and mirrors.strip():
                params["mirrors"] = [m.strip() for m in mirrors.splitlines() if m.strip()]
            if speed_limit and speed_limit > 0:
                params["speed_limit"] = int(speed_limit) * 1024

            def _worker() -> None:
                response = self._rpc_sync("task.add", params, timeout=6.0)
                if isinstance(response, dict) and response.get("error"):
                    err = response["error"]
                    detail = err.get("message") if isinstance(err, dict) else str(err)
                    self._set_toast(f"No se pudo añadir: {detail}", "error")
                else:
                    self._set_toast("Descarga añadida en modo automático.", "success")
                    self.refreshTasks()

            threading.Thread(target=_worker, daemon=True).start()
            return ""

        @_qslot("QString")
        def pauseTask(self, task_id: str) -> None:
            self._spawn_rpc("task.pause", {"id": task_id})
            self._set_toast("Pausando descarga…", "info")

        @_qslot("QString")
        def resumeTask(self, task_id: str) -> None:
            self._spawn_rpc("task.resume", {"id": task_id})
            self._set_toast("Reanudando descarga…", "info")

        @_qslot("QString")
        def cancelTask(self, task_id: str) -> None:
            self._spawn_rpc("task.cancel", {"id": task_id})
            self._set_toast("Descarga cancelada.", "info")

        @_qslot("QString", "QString")
        def refreshLink(self, task_id: str, new_url: str) -> None:
            if not task_id or not new_url.strip():
                self._set_toast("Indica el nuevo enlace.", "error")
                return
            self._spawn_rpc("task.refresh_source", {"id": task_id, "url": new_url.strip()})
            self._set_toast("Enlace actualizado. Reanudando…", "success")

        @_qslot("QString")
        def setPreset(self, name: str) -> None:
            if name not in ("eco", "balanced", "turbo"):
                return
            self._set_preset(name)
            self._apply_preset(name)
            self._set_toast(f"Preset cambiado a {name}.", "info")

        @_qslot("int")
        def setGlobalSpeedLimit(self, limit: int) -> None:
            self._apply_speed_limit(int(limit) * 1024)
            self._set_toast("Límite de velocidad actualizado." if limit > 0 else "Sin límite de velocidad.", "info")

        @_qslot(result="QString")
        def defaultDownloadDir(self) -> str:
            return _BridgeActionsMixin.defaultDownloadDir(self)

        @_qslot(result="QString")
        def chromiumExtensionId(self) -> str:
            return _BridgeActionsMixin.chromiumExtensionId(self)

        @_qslot(result="QString")
        def firefoxExtensionId(self) -> str:
            return _BridgeActionsMixin.firefoxExtensionId(self)

        @_qslot("QString", result="QString")
        def validateDestDir(self, path: str) -> str:
            ok, message = ensure_writable_dir(path)
            return "" if ok else message

        @_qslot("QString", result="QVariantMap")
        def explainUrl(self, url: str) -> dict[str, Any]:
            return _BridgeActionsMixin.explainUrl(self, url)

        @_qslot("QString", "int", "QString", "int", result="QString")
        def saveSettings(self, host: str, port: int, preset: str, limit_kb: int) -> str:
            message = _BridgeActionsMixin.saveSettings(self, host, port, preset, limit_kb)
            if not message:
                self._daemon_host = (host or "").strip() or "127.0.0.1"
                self._daemon_port = int(port)
                self._set_preset(preset)
                self.statusChanged.emit()
                self._set_toast("Ajustes guardados.", "success")
            return message

        @_qslot("QString")
        def showToast(self, message: str, kind: str = "info") -> None:
            self._set_toast(message, kind)

        @_qslot(result="QVariantList")
        def refreshSidecars(self) -> list[dict[str, Any]]:
            return _BridgeActionsMixin.refreshSidecars(self)

        @_qslot("QString")
        def updateSidecar(self, name: str = "yt-dlp") -> None:
            _BridgeActionsMixin.updateSidecar(self, name)
            self._set_toast(f"Actualizando {name} en segundo plano…", "info")

        @_qslot(result="QString")
        def getExtensionPath(self) -> str:
            return _BridgeActionsMixin.getExtensionPath(self)

        @_qslot(result="bool")
        def openExtensionFolder(self) -> bool:
            return _BridgeActionsMixin.openExtensionFolder(self)

        @_qslot(result="QVariantList")
        def detectBrowsers(self) -> list[dict[str, Any]]:
            return _BridgeActionsMixin.detectBrowsers(self)

        @_qslot(result="QVariantMap")
        def installBrowserHosts(self) -> dict[str, Any]:
            return _BridgeActionsMixin.installBrowserHosts(self)

        @_qslot(result="bool")
        def pingExtensionBridge(self) -> bool:
            return _BridgeActionsMixin.pingExtensionBridge(self)
else:
    TaskListModel = _TaskListModel  # type: ignore
    AppBridge = _AppBridge  # type: ignore

__all__ = ["AppBridge", "TaskListModel", "__version__", "recommended_preset"]
__version__ = APP_VERSION
