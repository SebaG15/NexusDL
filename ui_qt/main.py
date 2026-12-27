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

    # Configurar renderizado suave para GPUs antiguas (Intel Bay Trail, etc.).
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
    from PySide6.QtWidgets import QApplication

    from ui_qt.bridge import AppBridge, TaskListModel

    bridge = AppBridge()
    task_model = TaskListModel()

    engine = QQmlApplicationEngine()
    engine.rootContext().setContextProperty("AppBridge", bridge)
    engine.rootContext().setContextProperty("TaskListModel", task_model)
    engine.load(QUrl.fromLocalFile(str(qml_path)))

    # Verificar errores de carga
    if not engine.rootObjects():
        logger.warning("No rootObjects loaded from QML: %s", qml_path)
        print(
            f"No se pudo cargar QML desde {qml_path}",
            file=sys.stderr,
        )
        return 1 if "--smoke-test" in sys.argv else 0

    if "--smoke-test" in sys.argv:
        logger.info("QML smoke test OK: %s", qml_path)
        return 0

    # Mantener el evento loop activo
    qapp = QApplication.instance()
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
            from core.runtime_state import read_runtime_state

            if read_runtime_state() is not None:
                return
            from core.main import run_daemon
            from ui_qt.bridge import recommended_preset

            preset = recommended_preset()
            logger.info("Iniciando Core Daemon automáticamente (preset=%s)...", preset)
            asyncio.run(run_daemon(preset=preset, install_signal_handlers=False))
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
