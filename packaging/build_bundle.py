"""Script multiplataforma para construir el bundle --onedir "Todo Incluido" de Aria2DM.

Lee la versión dinámicamente desde pyproject.toml, ejecuta PyInstaller con
packaging/aria2dm.spec, copia los sidecars de packaging/vendor/bin/<os>/ a
dist/aria2dm/bin/, copia browser-extension/ (zips + chromium descomprimido),
THIRD_PARTY_NOTICES.txt y crea los wrappers ligeros aria2dm-gui y aria2dm-bridge.
"""
from __future__ import annotations

import os
import shutil
import stat
import subprocess
import sys
import tomllib
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SPEC_PATH = ROOT / "packaging" / "aria2dm.spec"
VENDOR_DIR = ROOT / "packaging" / "vendor"
DIST_DIR = ROOT / "dist"
BUNDLE_DIR = DIST_DIR / "aria2dm"


def _os_tag() -> str:
    if sys.platform == "win32":
        return "windows"
    if sys.platform == "darwin":
        return "macos"
    return "linux"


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


def _copy_vendor_assets() -> None:
    os_tag = _os_tag()
    vendor_bin = VENDOR_DIR / "bin" / os_tag
    if vendor_bin.is_dir():
        dest_bin = BUNDLE_DIR / "bin"
        dest_bin.mkdir(parents=True, exist_ok=True)
        for item in sorted(vendor_bin.iterdir()):
            if not item.is_file():
                continue
            if item.name in ("ffplay", "ffplay.exe"):
                print(f"  [skip] {item.name} (ffplay no se empaqueta)")
                continue
            target = dest_bin / item.name
            shutil.copy2(item, target)
            if sys.platform != "win32":
                target.chmod(target.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
            print(f"  [bundled bin] {item.name} ({item.stat().st_size} bytes)")

        # Librerías compartidas no base (p. ej. libaria2.so.0) junto a bin/.
        vendor_lib = VENDOR_DIR / "lib" / os_tag
        if vendor_lib.is_dir():
            dest_lib = BUNDLE_DIR / "lib"
            if dest_lib.exists():
                shutil.rmtree(dest_lib)
            shutil.copytree(vendor_lib, dest_lib)
            print(f"  [bundled lib] {dest_lib}")
            # rpath relativo para que bin/aria2c encuentre lib/ del bundle.
            if sys.platform == "linux":
                aria2c = dest_bin / "aria2c"
                if aria2c.is_file():
                    subprocess.run(
                        ["patchelf", "--set-rpath", "$ORIGIN/../lib", str(aria2c)],
                        check=False,
                    )
                    print(f"  [patchelf] rpath $ORIGIN/../lib en {aria2c.name}")

        # Strip seguro de los binarios sidecar standalone (ELF ejecutables),
        # nunca de los modulos Python/Qt de _internal/ ni del ejecutable principal.
        if sys.platform == "linux":
            sidecar_names = {"aria2c", "ffmpeg", "yt-dlp", "N_m3u8DL-RE", "rclone", "gallery-dl"}
            for item in sorted(dest_bin.iterdir()):
                if item.name in sidecar_names and item.is_file() and os.access(item, os.X_OK):
                    subprocess.run(["strip", "--strip-unneeded", str(item)], check=False)
                    print(f"  [strip] {item.name}")

    notices = VENDOR_DIR / "THIRD_PARTY_NOTICES.txt"
    if notices.is_file():
        shutil.copy2(notices, BUNDLE_DIR / "THIRD_PARTY_NOTICES.txt")

    manifest = VENDOR_DIR / "sidecars_manifest.json"
    if manifest.is_file():
        shutil.copy2(manifest, BUNDLE_DIR / "sidecars_manifest.json")

    vendor_ext = VENDOR_DIR / "browser-extension"
    if vendor_ext.is_dir():
        dest_ext = BUNDLE_DIR / "browser-extension"
        if dest_ext.exists():
            shutil.rmtree(dest_ext)
        shutil.copytree(vendor_ext, dest_ext)
        chromium_zip = dest_ext / "nexusdl-ext-chromium.zip"
        unpacked_dir = dest_ext / "chromium-unpacked"
        if chromium_zip.is_file() and not unpacked_dir.exists():
            unpacked_dir.mkdir(parents=True, exist_ok=True)
            with zipfile.ZipFile(chromium_zip) as zf:
                zf.extractall(unpacked_dir)
        print(f"  [bundled ext] {dest_ext}")


def _write_bundle_readme(version: str) -> None:
    readme = f"""Aria2DM v{version} (Todo Incluido --onedir bundle)
====================================================

Modos de ejecucion (comparten la misma carpeta _internal/):
  - aria2dm         : CLI y daemon (ej: aria2dm --help, aria2dm sidecars)
  - aria2dm-gui     : Interfaz grafica PySide6 / QML (auto-inicia daemon y registra navegadores)
  - aria2dm-bridge  : Native Messaging Host para navegadores

Carpetas incluidas:
  - bin/               : Motores sidecar empaquetados (yt-dlp, aria2c, ffmpeg, rclone, etc.)
  - browser-extension/ : Extensiones MV3 (nexusdl-ext-chromium.zip, nexusdl-ext-firefox.zip y chromium-unpacked/)
  - THIRD_PARTY_NOTICES.txt : Licencias y fuentes de los binarios de terceros
"""
    (BUNDLE_DIR / "README.txt").write_text(readme, encoding="utf-8")

    if sys.platform == "darwin":
        mac_readme = f"""Aria2DM v{version} para macOS
==============================

1. Arrastra la carpeta 'aria2dm' a /Applications (o a tu carpeta de usuario).
2. Si macOS muestra aviso de app no firmada, haz clic derecho -> Abrir
   o ejecuta en Terminal: xattr -dr com.apple.quarantine /Applications/aria2dm
3. Abre 'aria2dm-gui' (arranca el daemon automaticamente y registra los navegadores).
4. Para la extension de navegador, revisa la carpeta 'browser-extension/'.
"""
        (BUNDLE_DIR / "README_MACOS.txt").write_text(mac_readme, encoding="utf-8")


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

    _copy_vendor_assets()
    _write_bundle_readme(version)

    print(f"Bundle listo en {BUNDLE_DIR}")
    for entry in sorted(BUNDLE_DIR.iterdir()):
        print(f"  - {entry.name}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
