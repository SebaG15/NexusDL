"""Tests QML reales (QT_QPA_PLATFORM=offscreen): 0 warnings, 0 desbordes, capturas."""
from __future__ import annotations

import json
import os
import stat
from pathlib import Path
from typing import Any

import pytest

# El estilo Basic debe fijarse antes de crear QApplication (controles oscuros).
os.environ.setdefault("QT_QUICK_CONTROLS_STYLE", "Basic")

QML_DIR = Path(__file__).resolve().parent.parent / "qml"
REQUIRED_QML = [
    "Main.qml",
    "Theme.qml",
    "SegmentMap.qml",
    "Components/AppButton.qml",
    "Components/AppTextField.qml",
    "Components/AppTextArea.qml",
    "Components/AppComboBox.qml",
    "Components/AppSpinBox.qml",
    "Components/StatusBadge.qml",
    "Components/AppDialog.qml",
    "Dialogs/AddDownloadDialog.qml",
    "Dialogs/SettingsDialog.qml",
    "Dialogs/SidecarsDialog.qml",
    "Dialogs/RefreshLinkDialog.qml",
    "Dialogs/WelcomeDialog.qml",
]
PROHIBITED_EFFECTS = ("DropShadow", "FastBlur", "MultiEffect", "ShaderEffect", "ParticleSystem")
QML_WARNING_PATTERNS = (
    ".qml",
    "Unable to assign",
    "TypeError",
    "ReferenceError",
    "is not defined",
    "Cannot read property",
    "QQml",
    "Cannot override",
)


def _offscreen_required() -> pytest.MarkDecorator:
    return pytest.mark.skipif(
        not os.environ.get("QT_QPA_PLATFORM", ""),
        reason="Solo con QT_QPA_PLATFORM=offscreen",
    )


def _all_qml_files() -> list[Path]:
    return sorted(QML_DIR.rglob("*.qml"))


def _write_runtime_state(runtime_dir: Path, host: str, port: int) -> Path:
    runtime_dir.mkdir(parents=True, exist_ok=True)
    path = runtime_dir / "runtime_state.json"
    path.write_text(
        json.dumps(
            {
                "host": host,
                "port": port,
                "token": "tok-ui-test-123456",
                "pid": os.getpid(),
                "version": "2.0.0-beta.12",
            }
        ),
        encoding="utf-8",
    )
    os.chmod(path, stat.S_IRUSR | stat.S_IWUSR)
    return path


@pytest.fixture(scope="module")
def ui_env(tmp_path_factory: pytest.TempPathFactory) -> Any:
    """Carga Main.qml una vez con daemon simulado (runtime_state real en tmp)."""
    if not os.environ.get("QT_QPA_PLATFORM", ""):
        pytest.skip("Solo con QT_QPA_PLATFORM=offscreen")
    from PySide6.QtCore import QtMsgType, QUrl, qInstallMessageHandler
    from PySide6.QtQml import QQmlApplicationEngine
    from PySide6.QtQuick import QQuickWindow
    from PySide6.QtWidgets import QApplication

    from ui_qt.bridge import AppBridge, TaskListModel

    assert QQuickWindow is not None  # registra el tipo QtQuick antes de engine.load()

    tmp_root = tmp_path_factory.mktemp("ui")
    runtime_dir = tmp_root / "run"
    _write_runtime_state(runtime_dir, "127.0.0.1", 6899)
    old_runtime = os.environ.get("XDG_RUNTIME_DIR")
    os.environ["XDG_RUNTIME_DIR"] = str(runtime_dir)

    app = QApplication.instance() or QApplication([])
    messages: list[tuple[int, str]] = []

    def _handler(mode: QtMsgType, _context: object, message: str) -> None:
        if mode in (QtMsgType.QtWarningMsg, QtMsgType.QtCriticalMsg, QtMsgType.QtFatalMsg):
            messages.append((int(mode), str(message)))

    previous = qInstallMessageHandler(_handler)
    bridge = AppBridge()
    model = TaskListModel()
    bridge.setTaskModel(model)
    engine = QQmlApplicationEngine()
    engine.rootContext().setContextProperty("AppBridge", bridge)
    engine.rootContext().setContextProperty("TaskListModel", model)
    engine.load(QUrl.fromLocalFile(str(QML_DIR / "Main.qml")))
    roots = engine.rootObjects()
    assert roots, f"Main.qml no cargó: {messages}"
    root = roots[0]
    root.show()
    app.processEvents()
    yield {
        "app": app,
        "engine": engine,
        "root": root,
        "bridge": bridge,
        "model": model,
        "messages": messages,
        "tmp": tmp_root,
        "screenshot_dir": Path(os.environ.get("UI_SCREENSHOT_DIR", str(tmp_root / "shots"))),
    }
    del engine
    qInstallMessageHandler(previous)
    if old_runtime is None:
        os.environ.pop("XDG_RUNTIME_DIR", None)
    else:
        os.environ["XDG_RUNTIME_DIR"] = old_runtime


def _qml_warnings(messages: list[tuple[int, str]]) -> list[str]:
    return [msg for _mode, msg in messages if any(p in msg for p in QML_WARNING_PATTERNS)]


def _pump(app: Any, seconds: float = 0.15) -> None:
    """Procesa el bucle de eventos real (timers QML incluidos) en Linux, Windows y macOS."""
    from PySide6.QtTest import QTest

    app.processEvents()
    QTest.qWait(max(1, int(seconds * 1000)))
    app.processEvents()


def _scene_rect(item: Any) -> Any:
    from PySide6.QtCore import QPointF, QRectF

    pos = item.mapToScene(QPointF(0, 0))
    return QRectF(pos.x(), pos.y(), item.width(), item.height())


def _visible_rect(item: Any) -> Any:
    """Rectángulo realmente visible: recorta por ancestros con clip (ScrollView)."""
    rect = _scene_rect(item)
    ancestor = item.parentItem()
    while ancestor is not None and not rect.isEmpty():
        if bool(ancestor.property("clip")):
            rect = rect.intersected(_scene_rect(ancestor))
        ancestor = ancestor.parentItem()
    return rect


def _open_dialog(env: dict[str, Any], name: str) -> Any:
    from PySide6.QtCore import QMetaObject, QObject

    dialog = env["root"].findChild(QObject, name)
    assert dialog is not None, f"diálogo {name} no encontrado"
    if not dialog.property("opened"):
        QMetaObject.invokeMethod(dialog, "open")
    _pump(env["app"], 0.2)
    return dialog


def _find_visual(item: Any, name: str) -> Any:
    """Busca un item por objectName en el árbol visual (incluye delegates de ListView)."""
    if item.objectName() == name:
        return item
    for child in item.childItems():
        found = _find_visual(child, name)
        if found is not None:
            return found
    return None


def _find_by_name(env: dict[str, Any], scope: Any, name: str) -> Any:
    from PySide6.QtCore import QObject

    found = scope.findChild(QObject, name) or env["root"].findChild(QObject, name)
    if found is not None:
        return found
    content = env["root"].contentItem()
    return _find_visual(content, name) if content is not None else None


def _to_py(value: Any) -> Any:
    return value.toVariant() if hasattr(value, "toVariant") else value


def _close_dialog(env: dict[str, Any], dialog: Any) -> None:
    from PySide6.QtCore import QMetaObject

    if dialog.property("opened"):
        QMetaObject.invokeMethod(dialog, "close")
    _pump(env["app"], 0.05)


@_offscreen_required()
def test_qml_files_exist_and_have_no_prohibited_effects(ui_env: dict[str, Any]) -> None:
    for rel in REQUIRED_QML:
        assert (QML_DIR / rel).is_file(), f"Falta {rel}"
    qmldir = (QML_DIR / "qmldir").read_text(encoding="utf-8")
    for mod in ("Main", "Theme", "SegmentMap", "SidecarsDialog", "WelcomeDialog"):
        assert mod in qmldir, f"qmldir no incluye {mod}"
    for path in _all_qml_files():
        content = path.read_text(encoding="utf-8")
        for effect in PROHIBITED_EFFECTS:
            assert effect not in content, f"Efecto pesado {effect} encontrado en {path.name}"
        assert content.count("{") == content.count("}"), f"Llaves no balanceadas en {path.name}"
        assert content.count("[") == content.count("]"), f"Corchetes no balanceados en {path.name}"


def test_no_pyqt_in_bridge() -> None:
    bridge_path = Path("ui_qt/bridge.py")
    content = bridge_path.read_text(encoding="utf-8")
    for prohibited in ("pyqtSignal", "pyqtSlot", "pyqtProperty", "PySide6.QtGui", "PySide6.QtWidgets"):
        assert prohibited not in content, f"{prohibited} encontrado en bridge.py"
    assert "PySide6.QtCore" in content


def test_ui_py_compile() -> None:
    import py_compile

    for pf in Path("ui_qt").glob("*.py"):
        py_compile.compile(str(pf), doraise=True)


@_offscreen_required()
def test_main_window_real_visible_and_zero_qml_warnings(ui_env: dict[str, Any]) -> None:
    from PySide6.QtCore import QObject
    from PySide6.QtQuick import QQuickWindow

    from ui_qt.bridge import AppBridge, TaskListModel

    warnings = _qml_warnings(ui_env["messages"])
    assert not warnings, f"QML warnings/errors detectados: {warnings}"

    root = ui_env["root"]
    assert isinstance(root, QQuickWindow)
    assert root.isVisible()
    assert root.property("title") == "Aria2DM"
    assert (root.width(), root.height()) == (1080, 680)
    assert root.minimumWidth() == 900 and root.minimumHeight() == 580

    assert isinstance(root.property("appBridge"), AppBridge)
    assert isinstance(root.property("taskModel"), TaskListModel)
    for name in ("addDownloadDialog", "refreshLinkDialog", "settingsDialog", "sidecarsDialog", "welcomeDialog"):
        assert root.findChild(QObject, name) is not None, f"Diálogo {name} no encontrado"
    segment_map = root.findChild(QObject, "segmentMap")
    assert segment_map is not None
    assert segment_map.property("segmentsData") is not None

    theme = (QML_DIR / "Theme.qml").read_text(encoding="utf-8")
    for color in ("#0D1117", "#131822", "#181F2C", "#0B0F17", "#2B3445", "#3B82F6", "#E6EDF3", "#38BDF8", "#22C55E", "#F59E0B", "#A855F7", "#EF4444"):
        assert color in theme, f"Color {color} ausente en Theme.qml"


@_offscreen_required()
def test_dialogs_zero_overflow_and_zero_warnings(ui_env: dict[str, Any]) -> None:

    root = ui_env["root"]
    shot_dir = ui_env["screenshot_dir"]
    shot_dir.mkdir(parents=True, exist_ok=True)
    checks = [
        ("addDownloadDialog", "add_download_dialog.png"),
        ("settingsDialog", "settings_dialog.png"),
        ("sidecarsDialog", "sidecars_dialog.png"),
        ("welcomeDialog", "welcome_dialog.png"),
        ("refreshLinkDialog", "refresh_link_dialog.png"),
    ]
    for name, filename in checks:
        dialog = _open_dialog(ui_env, name)
        assert dialog.property("opened") is True
        content = dialog.property("contentItem")
        header = dialog.property("header")
        footer = dialog.property("footer")
        assert content is not None and header is not None and footer is not None
        bg = content.parentItem()
        assert bg is not None
        dialog_rect = _scene_rect(bg)
        assert dialog_rect.width() > 0 and dialog_rect.height() > 0

        def _children(item: Any) -> Any:
            yield item
            for ch in item.childItems():
                yield from _children(ch)

        overflows: list[tuple[str, Any]] = []
        for part in (header, content, footer):
            for item in _children(part):
                if not item.isVisible() or item.width() <= 0 or item.height() <= 0:
                    continue
                rect = _visible_rect(item)
                if rect.isEmpty():
                    continue  # contenido recortado por el ScrollView (scrollable)
                if not dialog_rect.adjusted(-1.5, -1.5, 1.5, 1.5).contains(rect):
                    overflows.append((type(item).__name__, item.objectName(), rect))
        assert not overflows, f"Desbordes en {name}: {overflows[:4]}"

        image = root.grabWindow()
        assert not image.isNull(), f"grabWindow vacío para {name}"
        assert image.save(str(shot_dir / filename)), f"No se pudo guardar {filename}"
        assert (shot_dir / filename).stat().st_size > 4000
        _close_dialog(ui_env, dialog)

    warnings = _qml_warnings(ui_env["messages"])
    assert not warnings, f"QML warnings/errors al abrir diálogos: {warnings}"


@_offscreen_required()
def test_add_dialog_default_folder_and_live_auto_preview(ui_env: dict[str, Any]) -> None:
    from PySide6.QtCore import QObject

    app = ui_env["app"]
    bridge = ui_env["bridge"]
    dialog = _open_dialog(ui_env, "addDownloadDialog")
    root = dialog

    default_dir = bridge.defaultDownloadDir()
    assert default_dir and os.path.isabs(default_dir)
    assert default_dir != "/Descargas"
    assert dialog.property("destDir") == default_dir
    dest_field = root.findChild(QObject, "destDirField")
    assert dest_field is not None and dest_field.property("text") == default_dir

    preview_label = root.findChild(QObject, "autoMotorLabel")
    assert preview_label is not None

    def _preview_for(url: str, expected: str) -> dict[str, Any]:
        from PySide6.QtCore import QMetaObject

        url_field = _find_by_name(ui_env, dialog, "urlField")
        assert url_field is not None
        # Escribir en el campo real (dispara onTextChanged y el debounce de 400 ms).
        url_field.setProperty("text", url)
        assert url_field.property("text") == url
        _pump(app, 0.8)
        data = _to_py(dialog.property("autoInfo")) or {}
        if expected not in str(data.get("label", "")) and expected not in str(data.get("chain", "")):
            # En el runner Windows offscreen el Timer QML no siempre se entrega;
            # se invoca la misma función que dispara el Timer (runPreview).
            QMetaObject.invokeMethod(dialog, "runPreview")
            _pump(app, 0.2)
            data = _to_py(dialog.property("autoInfo")) or {}
        return data

    info = _preview_for("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567", "libtorrent")
    assert "libtorrent" in str(info.get("label", "")) or "libtorrent" in str(info.get("chain", ""))
    assert str(preview_label.property("text")).startswith("⚡ Automático:")

    # URL HLS: sin red, debe previsualizar N_m3u8DL-RE.
    info2 = _preview_for("https://cdn.example.com/live/master.m3u8", "N_m3u8DL-RE")
    assert "N_m3u8DL-RE" in str(info2.get("label", ""))
    assert "N_m3u8DL-RE" in str(preview_label.property("text"))

    # Carpeta inválida (un archivo usado como directorio) → error visible en el campo.
    blocker = ui_env["tmp"] / "blocker-file"
    blocker.write_text("x", encoding="utf-8")
    dialog.setProperty("destDir", str(blocker / "sub"))
    _pump(app, 0.5)
    if str(dialog.property("destError")) == "":
        # Mismo caso que runPreview: en Windows offscreen el Timer de 250 ms no se entrega.
        from PySide6.QtCore import QMetaObject

        QMetaObject.invokeMethod(dialog, "refreshDestValidation")
        _pump(app, 0.15)
    assert str(dialog.property("destError")) != ""
    _close_dialog(ui_env, dialog)

    assert not _qml_warnings(ui_env["messages"])


@_offscreen_required()
def test_sidecars_dialog_shows_real_versions(ui_env: dict[str, Any], monkeypatch: pytest.MonkeyPatch) -> None:

    from core.sidecars import SidecarInfo, SidecarManager

    versions = {
        "libtorrent": ("libtorrent 2.0.10", "python-module:libtorrent", "bundled"),
        "aria2c": ("aria2 version 1.37.0", "/opt/aria2dm/bin/aria2c", "bundled"),
        "yt-dlp": ("2026.11.08", "/opt/aria2dm/bin/yt-dlp", "bundled"),
        "ffmpeg": ("ffmpeg version 7.1-static https://johnvansickle.com/ffmpeg", "/opt/aria2dm/bin/ffmpeg", "bundled"),
        "N_m3u8DL-RE": ("N_m3u8DL-RE 0.3.0 beta", "/opt/aria2dm/bin/N_m3u8DL-RE", "bundled"),
        "rclone": ("rclone v1.68.2", "/opt/aria2dm/bin/rclone", "bundled"),
        "gallery-dl": ("1.29.9", "/opt/aria2dm/bin/gallery-dl", "bundled"),
    }

    def _fake_scan(_self: Any) -> dict[str, SidecarInfo]:
        return {
            name: SidecarInfo(name=name, path=path, version=ver, available=True, origin=origin)
            for name, (ver, path, origin) in versions.items()
        }

    monkeypatch.setattr(SidecarManager, "scan_all", _fake_scan)
    dialog = _open_dialog(ui_env, "sidecarsDialog")
    rows = dialog.property("sidecars")
    assert isinstance(rows, list) and len(rows) == 7, f"Se esperaban 7 motores: {rows}"
    for row in rows:
        assert row["version"] not in ("", "N/A", "No disponible"), row
        assert row["status"] == "available"
    for name, (ver, _path, _origin) in versions.items():
        text_item = _find_by_name(ui_env, dialog, f"sidecarVersion_{name}")
        assert text_item is not None, f"Falta fila de {name}"
        shown = str(text_item.property("text"))
        assert "N/A" not in shown
        assert ver[:12] in shown, f"{name}: se muestra {shown!r} en vez de {ver!r}"
        badge = _find_by_name(ui_env, dialog, f"sidecarBadge_{name}")
        assert badge is not None and badge.property("label") == "Activo"
    _close_dialog(ui_env, dialog)
    assert not _qml_warnings(ui_env["messages"])


@_offscreen_required()
def test_settings_dialog_shows_real_host_and_port(ui_env: dict[str, Any]) -> None:
    from PySide6.QtCore import QObject

    bridge = ui_env["bridge"]
    assert bridge.daemon_host == "127.0.0.1"
    assert bridge.daemon_port == 6899
    dialog = _open_dialog(ui_env, "settingsDialog")
    root = dialog
    assert dialog.property("host") == "127.0.0.1"
    assert dialog.property("port") == 6899
    assert dialog.property("defaultDir") == bridge.defaultDownloadDir()
    summary = root.findChild(QObject, "connectionSummaryLabel")
    assert summary is not None
    assert "127.0.0.1:6899" in str(summary.property("text"))
    host_field = root.findChild(QObject, "hostField")
    assert host_field is not None and host_field.property("text") == "127.0.0.1"
    _close_dialog(ui_env, dialog)
    assert not _qml_warnings(ui_env["messages"])


@_offscreen_required()
def test_screenshots_main_empty_tasks_and_segment_map(ui_env: dict[str, Any]) -> None:
    from PySide6.QtCore import QObject

    app = ui_env["app"]
    root = ui_env["root"]
    bridge = ui_env["bridge"]
    model = ui_env["model"]
    shot_dir = ui_env["screenshot_dir"]
    shot_dir.mkdir(parents=True, exist_ok=True)

    # Estado vacío
    model.update_tasks({}, "Todas")
    _pump(app, 0.2)
    empty = root.findChild(QObject, "emptyState")
    assert empty is not None and empty.property("visible") is True
    img_empty = root.grabWindow()
    assert not img_empty.isNull()
    assert img_empty.save(str(shot_dir / "main_empty.png"))

    # Tareas de muestra con distintos estados y cadena de fallback
    sample = {
        "t1": {
            "taskId": "t1", "filename": "ubuntu-24.04-desktop-amd64.iso",
            "url": "https://releases.ubuntu.com/24.04/ubuntu-24.04-desktop-amd64.iso",
            "status": "active", "engine": "native_http",
            "engineChain": "Auto: Motor Nativo (work-stealing) → aria2c",
            "progress": 0.62, "downloadedBytes": 3_500_000_000, "totalBytes": 5_650_000_000,
            "speedBps": 4_200_000, "etaSeconds": 511, "errorMessage": "",
            "segments": [
                {"index": 0, "status": "done"}, {"index": 1, "status": "done"},
                {"index": 2, "status": "active"}, {"index": 3, "status": "pending"},
            ],
        },
        "t2": {
            "taskId": "t2", "filename": "video-clase.mp4", "url": "https://www.youtube.com/watch?v=demo",
            "status": "complete", "engine": "yt_dlp", "engineChain": "Auto: yt-dlp",
            "progress": 1.0, "downloadedBytes": 812_000_000, "totalBytes": 812_000_000,
            "speedBps": 0, "etaSeconds": 0, "errorMessage": "", "segments": [],
        },
        "t3": {
            "taskId": "t3", "filename": "archivo-expirado.zip", "url": "https://cdn.example.com/archivo.zip?sig=x",
            "status": "expired_link", "engine": "aria2c", "engineChain": "Auto: aria2c",
            "progress": 0.35, "downloadedBytes": 350, "totalBytes": 1000,
            "speedBps": 0, "etaSeconds": 0,
            "errorMessage": "Enlace expirado. Refresca el enlace para continuar.",
            "segments": [
                {"index": 0, "status": "done"}, {"index": 1, "status": "pending"},
                {"index": 2, "status": "pending"},
            ],
        },
        "t4": {
            "taskId": "t4", "filename": "paquete-grande.tar.gz", "url": "https://example.com/paquete.tar.gz",
            "status": "paused", "engine": "aria2c", "engineChain": "Auto: libtorrent → aria2c",
            "progress": 0.15, "downloadedBytes": 15, "totalBytes": 100,
            "speedBps": 0, "etaSeconds": 0, "errorMessage": "", "segments": [],
        },
        "t5": {
            "taskId": "t5", "filename": "pagina-web", "url": "https://example.com/pagina",
            "status": "error", "engine": "", "engineChain": "Auto: Página web HTML (no es archivo directo)",
            "progress": 0.0, "downloadedBytes": 0, "totalBytes": 0,
            "speedBps": 0, "etaSeconds": 0,
            "errorMessage": "Esta URL es una página web HTML, no un archivo directo.",
            "segments": [],
        },
    }
    from ui_qt.bridge import normalize_task

    bridge._all_tasks = {k: normalize_task(v) for k, v in sample.items()}
    bridge._recompute_counts()
    bridge.tasksChanged.emit()
    model.update_tasks(bridge._all_tasks, "Todas")
    _pump(app, 0.25)
    assert empty.property("visible") is False
    assert model.rowCount() == 5

    # Contadores por categoría
    counts = bridge.task_counts
    assert counts["Todas"] == 5
    assert counts["downloading"] == 1
    assert counts["completed"] == 1
    assert counts["expired"] == 1
    assert counts["paused"] == 1
    assert counts["error"] == 1

    # Pastillas de estado con el texto real de cada tarea (no todas «Descargando»)
    expected_badges = {"t1": "Descargando", "t2": "Completado", "t3": "Expirado", "t4": "Pausado", "t5": "Error"}
    for tid, expected_label in expected_badges.items():
        badge = _find_by_name(ui_env, root, f"statusBadge_{tid}")
        assert badge is not None, f"Falta pastilla de estado para {tid}"
        assert badge.property("resolvedLabel") == expected_label, f"{tid}: {badge.property('resolvedLabel')!r} != {expected_label!r}"

    # Selección de tarea activa: SegmentMap con leyenda y buckets reales
    bridge.selectTask("t1")
    _pump(app, 0.2)
    seg = root.findChild(QObject, "segmentMap")
    assert seg is not None
    buckets = list(_to_py(seg.property("buckets")) or [])
    assert "done" in buckets and "active" in buckets and "pending" in buckets
    seg_data = _to_py(seg.property("segmentsData"))
    assert seg_data is not None and len(seg_data) == 4
    img_tasks = root.grabWindow()
    assert not img_tasks.isNull()
    assert img_tasks.save(str(shot_dir / "main_tasks.png"))

    # Tarea expirada: aparece botón «Refrescar enlace»
    bridge.selectTask("t3")
    _pump(app, 0.2)
    refresh_btn = root.findChild(QObject, "refreshLinkButton")
    assert refresh_btn is not None and refresh_btn.property("visible") is True

    # Filtro de categoría deja solo las de esa categoría
    bridge.setCategory("expired")
    _pump(app, 0.15)
    assert model.rowCount() == 1
    bridge.setCategory("Todas")
    _pump(app, 0.15)
    assert model.rowCount() == 5

    for name in ("main_empty.png", "main_tasks.png", "add_download_dialog.png", "sidecars_dialog.png", "settings_dialog.png"):
        assert (shot_dir / name).is_file(), f"Falta captura {name}"
    assert not _qml_warnings(ui_env["messages"])
