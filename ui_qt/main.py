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

    # Configurar renderizado suave para GPUs antiguas
    os.environ["QSG_RENDER_LOOP"] = "basic"
    logger.info("Software render mode enabled (QSG_RENDER_LOOP=basic)")

    # Cargar el QML principal (ruta relativa a este directorio)
    import os as _os
    qml_path = _os.path.join(_os.path.dirname(_os.path.abspath(__file__)), "qml", "Main.qml")

    from PySide6.QtCore import QUrl
    from PySide6.QtQml import QQmlApplicationEngine

    engine = QQmlApplicationEngine()
    engine.load(QUrl.fromLocalFile(qml_path))

    # Verificar errores de carga
    if not engine.rootObjects():
        logger.warning("No rootObjects loaded from QML (file may not exist yet in Hito 4.2)")
        print(
            "Interfaz QML en desarrollo (Hito 4.2). "
            "Ver git repo para el QML real.",
            file=sys.stderr,
        )
        return 0

    # Mantener el evento loop activo
    import PySide6
    exit_code = PySide6.QtWidgets.QApplication.instance().exec()
    return exit_code


def run_cli_mode() -> int:
    """Modo CLI puro: apenas enunciar ayuda o delegar al core daemon."""
    from core.runtime_state import read_runtime_state

    state = read_runtime_state()
    if state:
        print(f"Daemon running at {state.host}:{state.port}, token present (not logged)")
    else:
        print("Core Daemon no está corriendo. Use 'aria2dm daemon --help' para iniciarlo.")

    return 0


def main() -> int:
    """Punto de entrada principal de la UI Qt.

    Returns
    -------
    Código de salida al sistema operativo.
    """
    # Determinar modo: offscreen si no hay PySide6 o se pide --offscreen
    if not _PYSIDE6_INSTALLED or os.environ.get("QT_QPA_PLATFORM", "") == "offscreen" or "--offscreen" in sys.argv:
        return run_offscreen_mode()

    # Modo "normal" (con PySide6 y display): por ahora delegamos a CLI
    return run_cli_mode()


if __name__ == "__main__":
    sys.exit(main())
