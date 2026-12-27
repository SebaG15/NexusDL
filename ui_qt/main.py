"""Entry point de la UI Qt ultraligera para Aria2DM.

Compatible con:
- QT_QPA_PLATFORM=offscreen (headless/servers)
- --offscreen flag
- --software-render + QSG_RENDER_LOOP=basic (GPUs antiguas tipo Intel Bay Trail)
- QSystemTrayIcon opcional (degradación elegante si no hay bandeja / en headless)
- Si falta PySide6, muestra un mensaje claro indicando cómo instalar el extra [gui] y sale con código limpio (sin traceback).

No se asume ningun modulo global; todo se inicializa dentro de main().
"""
import logging
import os
import sys

# Estilo Basic de QtQuick Controls: garantiza que Theme.qml mande en todos los
# controles (Linux Mint, Windows y macOS), sin controles blancos nativos.
# Debe fijarse ANTES de crear QGuiApplication/QApplication.
os.environ.setdefault("QT_QUICK_CONTROLS_STYLE", "Basic")

from core.hardware import detect_total_ram_gb

logger = logging.getLogger("aria2dm.ui_qt.main")

# Intentar importar PySide6 de forma segura (usado solo para banderas;
# en headless/no-install mode simplemente mostramos un mensaje)
_PYSIDE6_INSTALLED = False
try:
    import PySide6  # noqa: F401
    _PYSIDE6_INSTALLED = True
except ImportError:
    pass


def maybe_create_qapp() -> bool:
    """Intenta crear QApplication si PySide6 está disponible.

    Returns True si se pudo crear, False si no.
    """
    if _PYSIDE6_INSTALLED:
        from PySide6.QtWidgets import QApplication

        app = QApplication.instance()
        if app is None:
            app = QApplication(sys.argv)
        return True
    return False


def run_offscreen_mode() -> int:
    """Modo offscreen: QQmlApplicationEngine sin display.

    Carga qml/Main.qml (aún no existe físicamente; el Hito 4.2 lo creará).
    Verifica errores QML y muestra mensaje si Falta PySide6.
    """

    # Configurar renderizado suave para GPUs antiguas (Intel Bay Trail, etc.).
    # Debe hacerse antes de crear QApplication/QGuiApplication.
    # En Linux con RAM <= 3 GB se fuerza QSG_RENDER_LOOP=basic; en offscreen
    # se conserva basic por estabilidad del entorno headless.
    try:
        ram_gb = detect_total_ram_gb()
    except Exception:  # noqa: BLE001
        ram_gb = 4.0
    if sys.platform == "linux" and ram_gb <= 3.0:
        os.environ["QSG_RENDER_LOOP"] = "basic"
        logger.info("QSG_RENDER_LOOP=basic (Linux, RAM=%.1f GB <= 3 GB, GPU antigua)", ram_gb)
    elif os.environ.get("QT_QPA_PLATFORM", "") == "offscreen":
        os.environ["QSG_RENDER_LOOP"] = "basic"
        logger.info("QSG_RENDER_LOOP=basic (modo offscreen/headless)")

    # Forzar estilo Basic también por API (por si el entorno lo cambió).
    try:
        from PySide6.QtQuickControls2 import QQuickStyle

        QQuickStyle.setStyle("Basic")
    except Exception as exc:  # noqa: BLE001
        logger.debug("No se pudo fijar QQuickStyle=Basic: %s", exc)

    # Intentar crear QApplication
    qapp_available = maybe_create_qapp()

    if not qapp_available:
        # PySide6 no disponible: imprimir mensaje y salir limpiamente
        print(
            "Para usar la interfaz gráfica Aria2DM, instala el extra [gui]:",
            "pip install 'aria2dm[gui]'",
            file=sys.stderr,
        )
        return 0

    from pathlib import Path

    meipass = getattr(sys, "_MEIPASS", None)
    candidates = []
    if meipass:
        candidates.append(Path(meipass) / "qml" / "Main.qml")
    candidates.append(Path(__file__).resolve().parent.parent / "qml" / "Main.qml")
    candidates.append(Path(__file__).resolve().parent / "qml" / "Main.qml")

    qml_path = next((p for p in candidates if p.is_file()), candidates[0])

    from PySide6.QtCore import QUrl
    from PySide6.QtQml import QQmlApplicationEngine
    from PySide6.QtQuick import QQuickWindow
    from PySide6.QtWidgets import QApplication

    from ui_qt.bridge import AppBridge, TaskListModel

    bridge = AppBridge()
    task_model = TaskListModel()
    bridge.setTaskModel(task_model)

    engine = QQmlApplicationEngine()
    engine.rootContext().setContextProperty("AppBridge", bridge)
    engine.rootContext().setContextProperty("TaskListModel", task_model)
    engine.load(QUrl.fromLocalFile(str(qml_path)))

    # Verificar errores de carga
    roots = engine.rootObjects()
    if not roots:
        logger.warning("No rootObjects loaded from QML: %s", qml_path)
        print(
            f"No se pudo cargar QML desde {qml_path}",
            file=sys.stderr,
        )
        return 1

    # La raíz debe ser una ventana real (QQuickWindow), no un Item suelto.
    root = roots[0]
    if not isinstance(root, QQuickWindow):
        message = (
            f"El objeto raíz QML no es una ventana (QQuickWindow): "
            f"{type(root).__name__} en {qml_path}"
        )
        logger.error(message)
        print(message, file=sys.stderr)
        return 1

    # Icono de ventana (si el asset está presente en el bundle o en qml/).
    icon_candidates = []
    if meipass:
        icon_candidates.append(Path(meipass) / "assets" / "icon-128.png")
    icon_candidates.append(qml_path.parent / "icon.png")
    icon_path = next((p for p in icon_candidates if p.is_file()), None)
    if icon_path is not None:
        try:
            from PySide6.QtGui import QIcon

            root.setIcon(QIcon(str(icon_path)))
        except Exception as exc:  # noqa: BLE001
            logger.debug("No se pudo cargar el icono %s: %s", icon_path, exc)

    if not root.isVisible():
        root.show()

    qapp = QApplication.instance()
    if qapp is not None:
        qapp.processEvents()

    if not root.isVisible():
        message = f"La ventana principal QML no es visible tras show(): {qml_path}"
        logger.error(message)
        print(message, file=sys.stderr)
        return 1

    if "--smoke-test" in sys.argv:
        logger.info(
            "QML smoke test OK: ventana visible %dx%d '%s' (%s)",
            root.width(),
            root.height(),
            root.title(),
            qml_path,
        )
        return 0

    # Mantener el evento loop activo
    if qapp is None:
        return 0
    return int(qapp.exec())


def run_cli_mode() -> int:
    """Modo CLI puro: apenas enunciar ayuda o delegar al core daemon."""
    from core.runtime_state import read_runtime_state

    state = read_runtime_state()
    if state:
        print(f"Daemon running at {state.host}:{state.port}, token present (not logged)")
    else:
        print("Core Daemon no está corriendo. Use 'aria2dm daemon --help' para iniciarlo.")

    return 0


def _bootstrap_background_services() -> None:
    """Auto-registra manifests de navegador y arranca el Core Daemon en segundo plano."""
    import asyncio
    import threading

    def _register_hosts() -> None:
        try:
            from core.browser_hosts import install_browser_hosts

            install_browser_hosts(only_installed=True)
        except Exception as exc:  # noqa: BLE001
            logger.warning("No se pudieron auto-registrar navegadores: %s", exc)

    def _ensure_daemon() -> None:
        try:
            from core.runtime_state import (
                read_runtime_state,
                remove_runtime_state,
                stop_aria2dm_process,
            )
            from core.version import APP_VERSION

            state = read_runtime_state()
            if state is not None:
                if state.version == APP_VERSION:
                    return
                # Daemon de una versión anterior: detenerlo solo si el PID es de
                # Aria2DM y arrancar el daemon nuevo sobre la misma BD/historial.
                logger.info(
                    "Daemon de versión anterior detectado (%s, pid=%s); reiniciando para %s",
                    state.version,
                    state.pid,
                    APP_VERSION,
                )
                if state.pid > 0:
                    stop_aria2dm_process(state.pid)
                remove_runtime_state()
            from core.app_paths import get_settings_path
            from core.main import run_daemon
            from ui_qt.bridge import recommended_preset

            preset = recommended_preset()
            port = 6810
            try:
                import json as _json

                settings_file = get_settings_path()
                if settings_file.is_file():
                    saved = _json.loads(settings_file.read_text(encoding="utf-8"))
                    if isinstance(saved.get("preset"), str) and saved["preset"] in ("eco", "balanced", "turbo"):
                        preset = saved["preset"]
                    if isinstance(saved.get("port"), int) and 1024 <= saved["port"] <= 65535:
                        port = saved["port"]
            except (OSError, ValueError, TypeError):
                pass
            logger.info("Iniciando Core Daemon automáticamente (preset=%s, port=%s)...", preset, port)
            asyncio.run(run_daemon(preset=preset, port=port, install_signal_handlers=False))
        except Exception as exc:  # noqa: BLE001
            logger.warning("No se pudo auto-iniciar Core Daemon: %s", exc)

    threading.Thread(target=_register_hosts, daemon=True).start()
    threading.Thread(target=_ensure_daemon, daemon=True).start()


def main() -> int:
    """Punto de entrada principal de la UI Qt.

    Returns
    -------
    Código de salida al sistema operativo.
    """
    is_smoke = "--smoke-test" in sys.argv
    # --offscreen/--smoke-test deben fijar la plataforma ANTES de crear QApplication.
    if "--offscreen" in sys.argv or is_smoke:
        os.environ["QT_QPA_PLATFORM"] = "offscreen"

    # Single-instance: hacer doble clic en el icono no abre dos ventanas.
    # (--smoke-test y --offscreen no toman el lock para no interferir con tests.)
    lock = None
    if not is_smoke and "--offscreen" not in sys.argv and _PYSIDE6_INSTALLED and os.environ.get("QT_QPA_PLATFORM", "") != "offscreen":
        try:
            from PySide6.QtCore import QLockFile

            from core.runtime_state import get_runtime_state_path

            lock_path = get_runtime_state_path().parent / "aria2dm-gui.lock"
            lock = QLockFile(str(lock_path))
            lock.setStaleLockTime(0)
            if not lock.tryLock(100):
                print("Aria2DM ya está abierto.", file=sys.stderr)
                return 0
        except Exception as exc:  # noqa: BLE001
            logger.debug("Single-instance lock no disponible: %s", exc)
            lock = None

    if not is_smoke and _PYSIDE6_INSTALLED:
        _bootstrap_background_services()

    # Determinar modo: offscreen si no hay PySide6 o se pide --offscreen/--smoke-test
    if (
        not _PYSIDE6_INSTALLED
        or os.environ.get("QT_QPA_PLATFORM", "") == "offscreen"
        or "--offscreen" in sys.argv
        or is_smoke
    ):
        return run_offscreen_mode()

    # Modo "normal" (con PySide6 y display): lanzar UI QML completa
    return run_offscreen_mode()


if __name__ == "__main__":
    sys.exit(main())
