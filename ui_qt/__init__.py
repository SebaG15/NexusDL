"""UI Qt ultraligero para Aria2DM.

Este módulo provee la interfaz gráfica PySide6 para el gestor de descargas Aria2DM.
Diseñado para ser compatible con QT_QPA_PLATFORM=offscreen y ejecución headless.

Soporta:
- TaskListModel virtualizado con roles claros
- AppBridge con Property/Signal/Slot para comunicación backend↔frontend
- Cliente WebSocket JSON-RPC en hilo secundario asyncio
- Modo offscreen y software rendering para GPUs antiguas
- QSystemTrayIcon con degradación elegante
- Mensajes claros cuando PySide6 no está instalado
"""
import logging

logger = logging.getLogger("aria2dm.ui_qt")

# Versión del módulo UI
UI_VERSION = "4.2.0"

# Símbolos públicos que pueden importarse sin PySide6
__all__ = [
    "UI_VERSION",
    "AppBridge",
    "TaskListModel",
    "main",
]
