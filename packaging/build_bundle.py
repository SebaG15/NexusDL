"""Script multiplataforma para construir el bundle --onedir de Aria2DM.

Lee la versión dinámicamente desde pyproject.toml, ejecuta PyInstaller con
packaging/aria2dm.spec y crea los wrappers ligeros aria2dm-gui y aria2dm-bridge
compartiendo el mismo directorio _internal/ (sin triplicar peso).
"""
from __future__ import annotations

import os
import shutil
import stat
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SPEC_PATH = ROOT / "packaging" / "aria2dm.spec"
DIST_DIR = ROOT / "dist"
BUNDLE_DIR = DIST_DIR / "aria2dm"


def read_version() -> str:
    pyproject = ROOT / "pyproject.toml"
    with pyproject.open("rb") as fh:
        data = tomllib.load(fh)
    version = data.get("project", {}).get("version")
    if not isinstance(version, str) or not version.strip():
        raise RuntimeError("No se encontró project.version en pyproject.toml")
    return version.strip()


def _write_posix_wrapper(path: Path, mode: str) -> None:
    script = f"""#!/bin/sh
# Wrapper ligero para Aria2DM ({mode}) compartiendo el bundle --onedir
target="$0"
while [ -L "$target" ]; do
  dir="$(CDPATH= cd -- "$(dirname -- "$target")" && pwd)"
  target="$(readlink "$target")"
  case "$target" in
    /*) ;;
    *) target="$dir/$target" ;;
  esac
done
dir="$(CDPATH= cd -- "$(dirname -- "$target")" && pwd)"
exec "$dir/aria2dm" --aria2dm-mode {mode} "$@"
"""
    path.write_text(script, encoding="utf-8")
    current_mode = path.stat().st_mode
    path.chmod(current_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)


def _write_windows_wrapper(path: Path, mode: str) -> None:
    script = f'@echo off\r\n"%~dp0aria2dm.exe" --aria2dm-mode {mode} %*\r\n'
    path.write_text(script, encoding="utf-8")


def _write_bundle_readme(version: str) -> None:
    readme = f"""Aria2DM v{version} (portable --onedir bundle)
================================================

Modos de ejecucion (comparten la misma carpeta _internal/):
  - aria2dm         : CLI y daemon (ej: aria2dm --help, aria2dm daemon --preset eco)
  - aria2dm-gui     : Interfaz grafica PySide6 / QML (en Windows: aria2dm-gui.cmd)
  - aria2dm-bridge  : Native Messaging Host para navegador (en Windows: aria2dm-bridge.cmd)

Tambien puedes invocar cualquier modo desde el binario principal:
  aria2dm --aria2dm-mode gui
  aria2dm --aria2dm-mode bridge
"""
    (BUNDLE_DIR / "README.txt").write_text(readme, encoding="utf-8")


def main() -> int:
    version = read_version()
    print(f"Building Aria2DM v{version} (--onedir)...")

    if BUNDLE_DIR.exists():
        shutil.rmtree(BUNDLE_DIR)

    cmd = [
        sys.executable,
        "-m",
        "PyInstaller",
        "--noconfirm",
        "--clean",
        str(SPEC_PATH),
    ]
    subprocess.run(cmd, cwd=ROOT, check=True)

    if not BUNDLE_DIR.is_dir():
        raise RuntimeError(f"PyInstaller no generó el directorio esperado: {BUNDLE_DIR}")

    if os.name == "nt":
        _write_windows_wrapper(BUNDLE_DIR / "aria2dm-gui.cmd", "gui")
        _write_windows_wrapper(BUNDLE_DIR / "aria2dm-bridge.cmd", "bridge")
    else:
        _write_posix_wrapper(BUNDLE_DIR / "aria2dm-gui", "gui")
        _write_posix_wrapper(BUNDLE_DIR / "aria2dm-bridge", "bridge")

    _write_bundle_readme(version)

    print(f"Bundle listo en {BUNDLE_DIR}")
    for entry in sorted(BUNDLE_DIR.iterdir()):
        print(f"  - {entry.name}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
