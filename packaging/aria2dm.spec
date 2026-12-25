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
    ],
    noarchive=False,
    optimize=1,
)

pyz = PYZ(a.pure)  # type: ignore[name-defined]  # noqa: F821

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
