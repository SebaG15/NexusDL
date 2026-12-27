"""Tests para el hito 4.2: QML ultraligero + integración con bridge."""
import os

import pytest


@pytest.mark.skipif(
    not os.environ.get("QT_QPA_PLATFORM", ""), reason="Solo con QT_QPA_PLATFORM=offscreen"
)
def test_qml_files_exist():
    """Verificar estructura QML existe y es válida."""
    qml_dir = "qml"
    assert os.path.isdir(qml_dir), f"Directorio {qml_dir} no existe"

    # Verificar qmldir
    qmldir_path = os.path.join(qml_dir, "qmldir")
    assert os.path.isfile(qmldir_path), "qmldir no encontrado"

    with open(qmldir_path, "r") as f:
        qmldir_content = f.read()

    # Verificar archivos QML principales
    main_qml = os.path.join(qml_dir, "Main.qml")
    theme_qml = os.path.join(qml_dir, "Theme.qml")
    segment_qml = os.path.join(qml_dir, "SegmentMap.qml")
    assert os.path.isfile(main_qml), "Main.qml no encontrado"
    assert os.path.isfile(theme_qml), "Theme.qml no encontrado"
    assert os.path.isfile(segment_qml), "SegmentMap.qml no encontrado"

    # Verificar diálogos
    dialogs = [
        "Dialogs/AddDownloadDialog.qml",
        "Dialogs/RefreshLinkDialog.qml",
        "Dialogs/SettingsDialog.qml",
        "Dialogs/SidecarsDialog.qml"
    ]
    for dlg in dialogs:
        path = os.path.join(qml_dir, dlg)
        assert os.path.isfile(path), f"Diálogo {dlg} no encontrado"

    # Verificar contenido de qmldir contiene los archivos
    expected_modules = ["Main", "Theme", "SegmentMap"]
    for mod in expected_modules:
        assert mod in qmldir_content, f"qmldir no incluye {mod}"


@pytest.mark.skipif(
    not os.environ.get("QT_QPA_PLATFORM", ""), reason="Solo con QT_QPA_PLATFORM=offscreen"
)
def test_qml_no_prohibited_effects():
    """Verificar QML no usa efectos pesados prohibidos."""
    prohibited = ["DropShadow", "FastBlur", "MultiEffect", "ShaderEffect", "ParticleSystem"]
    qml_files = [
        "qml/Main.qml",
        "qml/Theme.qml",
        "qml/SegmentMap.qml",
        "qml/Dialogs/AddDownloadDialog.qml",
        "qml/Dialogs/RefreshLinkDialog.qml",
        "qml/Dialogs/SettingsDialog.qml",
        "qml/Dialogs/SidecarsDialog.qml"
    ]

    for file in qml_files:
        if not os.path.isfile(file):
            continue
        with open(file, "r") as f:
            content = f.read()
        for p in prohibited:
            assert p not in content, f"Efecto prohibido {p} encontrado en {file}"


@pytest.mark.skipif(
    not os.environ.get("QT_QPA_PLATFORM", ""), reason="Solo con QT_QPA_PLATFORM=offscreen"
)
def test_qml_syntax_balanced():
    """Verificar llaves QML están balanceadas."""
    qml_files = [
        "qml/Main.qml",
        "qml/Theme.qml",
        "qml/SegmentMap.qml",
        "qml/Dialogs/AddDownloadDialog.qml",
        "qml/Dialogs/RefreshLinkDialog.qml",
        "qml/Dialogs/SettingsDialog.qml",
        "qml/Dialogs/SidecarsDialog.qml"
    ]

    for file in qml_files:
        if not os.path.isfile(file):
            continue
        with open(file, "r") as f:
            content = f.read()
        # Contar llaves simples y dobles
        single = content.count("{") - content.count("}")
        double = content.count("[") - content.count("]")
        assert single == 0, f"Llaves simples no balanceadas en {file}"
        assert double == 0, f"Llaves dobles no balanceadas en {file}"


def test_no_pyqt_in_bridge():
    """Verificar bridge.py no usa pyqtSignal/Slot/Property."""
    bridge_path = "ui_qt/bridge.py"
    assert os.path.isfile(bridge_path), "bridge.py no encontrado"

    with open(bridge_path, "r") as f:
        content = f.read()

    prohibited = ["pyqtSignal", "pyqtSlot", "pyqtProperty"]
    for p in prohibited:
        assert p not in content, "pyqtSignal/Slot/Property encontrado en bridge.py"

    # Verificar solo PySide6.QtCore usado
    assert "PySide6.QtCore" in content, "PySide6.QtCore no importado"
    assert "PySide6.QtGui" not in content, "PySide6.QtGui importado inesperadamente"
    assert "PySide6.QtWidgets" not in content, "PySide6.QtWidgets importado inesperadamente"


def test_ui_py_compile():
    """Compilar ui_qt/*.py con py_compile."""
    import py_compile

    py_files = []
    for f in os.listdir("ui_qt"):
        if f.endswith(".py"):
            py_files.append(os.path.join("ui_qt", f))

    for pf in py_files:
        py_compile.compile(pf, doraise=True)


@pytest.mark.skipif(
    not os.environ.get("QT_QPA_PLATFORM", ""), reason="Solo con QT_QPA_PLATFORM=offscreen"
)
def test_ui_qml_integration():
    """Cargar QML y verificar integración con bridge."""
    # Importar bridge y QML engine
    import os as _os

    from PySide6.QtCore import QObject, QtMsgType, QUrl, qInstallMessageHandler
    from PySide6.QtQml import QQmlApplicationEngine

    # Importar QQuickWindow ANTES de cargar QML para que el wrapper de la raíz
    # se resuelva como QQuickWindow y no como su base QWindow.
    from PySide6.QtQuick import QQuickWindow

    # Crear aplicación QML
    from PySide6.QtWidgets import QApplication

    from ui_qt.bridge import AppBridge, TaskListModel
    app = QApplication.instance()
    if app is None:
        app = QApplication([])

    bridge = AppBridge()
    task_model = TaskListModel()

    engine = QQmlApplicationEngine()
    engine.rootContext().setContextProperty("AppBridge", bridge)
    engine.rootContext().setContextProperty("TaskListModel", task_model)

    qt_messages: list[tuple[QtMsgType, str]] = []

    def _message_handler(mode: QtMsgType, _context: object, message: str) -> None:
        qt_messages.append((mode, str(message)))

    previous_handler = qInstallMessageHandler(_message_handler)
    try:
        # Cargar Main.qml
        qml_path = _os.path.join(_os.path.dirname(_os.path.abspath(__file__)), "..", "qml", "Main.qml")
        engine.load(QUrl.fromLocalFile(qml_path))
    finally:
        qInstallMessageHandler(previous_handler)

    qml_warnings = [
        msg for mode, msg in qt_messages
        if mode in (QtMsgType.QtWarningMsg, QtMsgType.QtCriticalMsg, QtMsgType.QtFatalMsg)
        and (
            ".qml" in msg
            or "Unable to assign" in msg
            or "TypeError" in msg
            or "ReferenceError" in msg
            or "QQml" in msg
        )
    ]
    assert not qml_warnings, f"QML warnings detectados: {qml_warnings}"

    # Verificar root objects cargados y que la raíz sea una ventana visible
    assert engine.rootObjects(), "Root objects no cargados"
    root = engine.rootObjects()[0]

    assert isinstance(root, QQuickWindow), (
        f"La raíz QML debe ser QQuickWindow (ApplicationWindow/Window), no {type(root).__name__}"
    )
    assert root.isVisible(), "La ventana principal QML no es visible"
    assert root.property("title") == "Aria2DM", f"title inesperado: {root.property('title')}"
    assert root.width() == 800 and root.height() == 600, (
        f"tamaño inicial inesperado: {root.width()}x{root.height()}"
    )

    # Verificar propiedades de AppBridge expuestas en QML
    app_bridge_prop = root.property("appBridge")
    assert app_bridge_prop is not None, "AppBridge no expuesto en QML"
    assert isinstance(app_bridge_prop, AppBridge), "appBridge no es instancia de AppBridge"

    # Verificar modelo de tareas
    task_model_prop = root.property("taskModel")
    assert task_model_prop is not None, "TaskListModel no expuesto en QML"
    assert isinstance(task_model_prop, TaskListModel), "TaskListModel no es QAbstractListModel"

    # Verificar diálogos accesibles
    dialogs = [
        "addDownloadDialog",
        "refreshLinkDialog",
        "settingsDialog",
        "sidecarsDialog",
    ]
    for dlg_name in dialogs:
        dlg_obj = root.findChild(QObject, dlg_name)
        assert dlg_obj is not None, f"Diálogo {dlg_name} no encontrado"

    # Verificar SegmentMap
    segment_map = root.findChild(QObject, "segmentMap")
    assert segment_map is not None, "SegmentMap no encontrado"
    assert segment_map.property("segmentsModel") is not None, "SegmentMap no tiene segmentsModel"

    # Limpiar
    del engine
    del app