# -*- mode: python ; coding: utf-8 -*-
"""PyInstaller spec (--onedir) para Aria2DM.

Política de rendimiento para equipos de bajos recursos (2 GB RAM):
- Usa --onedir (COLLECT), NO --onefile, para evitar descomprimir >100 MB
  en /tmp en cada arranque.
- Empaqueta un único bundle compartido con wrappers delgados para:
  aria2dm (CLI/daemon), aria2dm-gui (PySide6/QML) y aria2dm-bridge (Native Messaging).
"""
from __future__ import annotations

import importlib.util
import re
from pathlib import Path

from PyInstaller.utils.hooks import collect_data_files, collect_submodules

ROOT = Path(SPECPATH).resolve().parent  # type: ignore[name-defined]  # noqa: F821

datas: list[tuple[str, str]] = [
    (str(ROOT / "qml"), "qml"),
    (str(ROOT / "schemas" / "*.json"), "schemas"),
]

icon_png = ROOT / "extension" / "icons" / "icon-128.png"
if icon_png.is_file():
    datas.append((str(icon_png), "assets"))

hiddenimports: list[str] = [
    "cli",
    "browser_bridge",
    "ui_qt",
    "ui_qt.main",
    "ui_qt.bridge",
]
hiddenimports += collect_submodules("core")
hiddenimports += collect_submodules("schemas")

binaries = []

# Extras opcionales: incluir solo si están instalados en el runner
if importlib.util.find_spec("curl_cffi") is not None:
    try:
        datas += collect_data_files("curl_cffi")
        hiddenimports += collect_submodules("curl_cffi")
    except Exception:
        pass

if importlib.util.find_spec("blake3") is not None:
    hiddenimports.append("blake3")

if importlib.util.find_spec("libtorrent") is not None:
    try:
        hiddenimports.append("libtorrent")
        binaries += collect_data_files("libtorrent", include_py_files=False)
    except Exception:
        pass

# gallery-dl como módulo Python (necesario en macOS; en Linux/Windows usamos el
# binario standalone, pero empaquetar el módulo no perjudica y da un fallback).
# IMPORTANTE: collect_submodules incluye gallery_dl.__main__ (no lo añade
# solo hiddenimports.append("gallery_dl")); sin __main__.py runpy falla con
# "No module named gallery_dl.__main__".
if importlib.util.find_spec("gallery_dl") is not None:
    try:
        datas += collect_data_files("gallery_dl")
    except Exception:
        pass
    hiddenimports += collect_submodules("gallery_dl")

# yt-dlp como módulo Python (macOS usa wrapper run-module en vez del onefile).
if importlib.util.find_spec("yt_dlp") is not None:
    try:
        datas += collect_data_files("yt_dlp")
    except Exception:
        pass
    hiddenimports += collect_submodules("yt_dlp")

# Icono opcional del ejecutable
exe_icon = None
candidate_ico = ROOT / "build" / "aria2dm.ico"
if candidate_ico.is_file():
    exe_icon = str(candidate_ico)

a = Analysis(  # type: ignore[name-defined]  # noqa: F821
    [str(ROOT / "packaging" / "entrypoint.py")],
    pathex=[str(ROOT)],
    binaries=binaries,
    datas=datas,
    hiddenimports=hiddenimports,
    hookspath=[],
    hooksconfig={},
    runtime_hooks=[],
    excludes=[
        "tkinter",
        "unittest",
        "pytest",
        "ruff",
        "mypy",
        "pip",
        "setuptools",
        # Qt6 modulos NO usados por la UI (QML ligero): se excluyen para adelgazar
        # el bundle. Se conservan QtCore, QtGui, QtQml, QtQuick, QtQuickControls2,
        # QtQuickLayouts, QtWidgets, QtNetwork, QtSvg, QtOpenGL.
        "PySide6.QtWebEngine", "PySide6.QtWebEngineCore", "PySide6.QtWebEngineWidgets",
        "PySide6.Qt3D", "PySide6.Qt3DCore", "PySide6.Qt3DRender", "PySide6.Qt3DInput",
        "PySide6.Qt3DAnimation", "PySide6.Qt3DExtras",
        "PySide6.QtQuick3D", "PySide6.QtQuick3DUtils",
        "PySide6.QtPdf", "PySide6.QtPdfWidgets",
        "PySide6.QtCharts",
        "PySide6.QtDataVisualization",
        "PySide6.QtMultimedia", "PySide6.QtMultimediaWidgets",
        "PySide6.QtBluetooth",
        "PySide6.QtNfc",
        "PySide6.QtSensors",
        "PySide6.QtPositioning",
        "PySide6.QtLocation",
        "PySide6.QtSql",
        "PySide6.QtTest",
        "PySide6.QtDesigner",
        "PySide6.QtHelp",
        "PySide6.QtRemoteObjects",
        "PySide6.QtScxml",
        "PySide6.QtSpatialAudio",
        "PySide6.QtTextToSpeech",
        "PySide6.QtVirtualKeyboard",
        "PySide6.QtWebSockets",
        "PySide6.QtWebChannel",
    ],
    noarchive=False,
    optimize=1,
)

pyz = PYZ(a.pure)  # type: ignore[name-defined]  # noqa: F821

# --- Recorte de peso: excluir Qt6/PySide6 no usados, traducciones y plugins extra ---
_EXCLUDED_QT_RE = re.compile(
    r"(?:^|/)(?:lib)?Qt6?(?:"
    r"WebEngine\w*|WebView\w*|WebChannel\w*|WebSockets\w*|"
    r"3D\w*|Quick3D\w*|Pdf\w*|Charts\w*|DataVisualization\w*|Graphs\w*|"
    r"Multimedia\w*|Bluetooth\w*|Nfc\w*|Sensors\w*|Positioning\w*|Location\w*|"
    r"Sql\w*|Test\w*|QuickTest\w*|Designer\w*|Help\w*|RemoteObjects\w*|Scxml\w*|"
    r"SpatialAudio\w*|TextToSpeech\w*|VirtualKeyboard\w*)"
    r"(?:\.|/|$)"
)
_ALLOWED_QT_PLUGIN_DIRS = {"platforms", "imageformats", "xcbglintegrations"}


def _keep_bundle_entry(dest: str, src: str) -> bool:
    src_name = Path(str(src)).name
    path = f"{dest}/{src_name}".replace("\\", "/")
    if src_name in ("ffplay", "ffplay.exe"):
        return False
    if "/translations/" in f"/{path}" or path.endswith("/translations"):
        return False
    if _EXCLUDED_QT_RE.search(path):
        return False
    if "/plugins/" in f"/{path}":
        plugin_dir = path.split("/plugins/", 1)[1].split("/", 1)[0]
        if plugin_dir not in _ALLOWED_QT_PLUGIN_DIRS:
            return False
    return True


a.binaries = [entry for entry in a.binaries if _keep_bundle_entry(entry[0], entry[1])]  # type: ignore[name-defined]  # noqa: F821
a.datas = [entry for entry in a.datas if _keep_bundle_entry(entry[0], entry[1])]  # type: ignore[name-defined]  # noqa: F821

exe = EXE(  # type: ignore[name-defined]  # noqa: F821
    pyz,
    a.scripts,
    [],
    exclude_binaries=True,
    name="aria2dm",
    debug=False,
    bootloader_ignore_signals=False,
    strip=False,
    upx=False,
    console=True,
    icon=exe_icon,
)

coll = COLLECT(  # type: ignore[name-defined]  # noqa: F821
    exe,
    a.binaries,
    a.datas,
    strip=False,
    upx=False,
    upx_exclude=[],
    name="aria2dm",
)
