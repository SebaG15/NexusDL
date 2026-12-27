"""Script multiplataforma para construir el bundle --onedir "Todo Incluido" de Aria2DM.

Lee la versión dinámicamente desde pyproject.toml, ejecuta PyInstaller con
packaging/aria2dm.spec, copia los sidecars de packaging/vendor/bin/<os>/ a
dist/aria2dm/bin/, copia browser-extension/ (zips + chromium descomprimido),
THIRD_PARTY_NOTICES.txt y crea los wrappers ligeros aria2dm-gui y aria2dm-bridge.
"""
from __future__ import annotations

import os
import re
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

# Librerías base del sistema que NO se copian al bundle Linux.
_BASE_LIBS = {
    "libc.so.6", "libc.so",
    "libm.so.6", "libm.so",
    "libpthread.so.0", "libpthread.so",
    "libdl.so.2", "libdl.so",
    "librt.so.1", "librt.so",
    "libgcc_s.so.1", "libgcc_s.so",
    "libstdc++.so.6", "libstdc++.so",
}

# Módulos Qt6/PySide6 que NO usa la UI QML (recorte de peso).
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


def _ldd_lib_paths(binary: Path) -> list[tuple[str, Path]]:
    """Pares (soname, ruta real) de librerías dinámicas de `binary`."""
    found: list[tuple[str, Path]] = []
    try:
        res = subprocess.run(
            ["ldd", str(binary)], capture_output=True, text=True, timeout=30, check=False
        )
    except (OSError, subprocess.SubprocessError):
        return found
    for line in res.stdout.splitlines():
        if "=>" not in line:
            continue
        left, _, right = line.partition("=>")
        right = right.strip()
        if not right or right.startswith("not found"):
            continue
        parts = right.split()
        if not parts:
            continue
        soname = left.strip().split()[0] if left.strip() else ""
        p = Path(parts[0])
        try:
            if p.is_file():
                found.append((soname or p.name, p.resolve()))
        except OSError:
            continue
    return found


def _collect_nonbase_libs(binary: Path, lib_dir: Path) -> list[str]:
    """Copia (BFS) todas las deps no base de `binary` a `lib_dir`."""
    lib_dir.mkdir(parents=True, exist_ok=True)
    copied: list[str] = []
    seen: set[Path] = set()
    queue: list[Path] = [binary.resolve()]
    while queue:
        current = queue.pop(0)
        for soname, lib in _ldd_lib_paths(current):
            real_name = lib.name
            if (
                soname in _BASE_LIBS
                or real_name in _BASE_LIBS
                or soname.startswith(("ld-linux", "linux-vdso"))
            ):
                continue
            if lib in seen:
                continue
            seen.add(lib)
            dest = lib_dir / real_name
            if not dest.exists():
                shutil.copy2(lib, dest)
            if soname and soname != real_name:
                link = lib_dir / soname
                if not link.exists():
                    os.symlink(real_name, link)
            copied.append(soname or real_name)
            queue.append(lib)
    return copied


def _bundle_linux_libs(dest_bin: Path) -> None:
    """Garantiza lib/ del bundle con libaria2.so.0, libssh2.so.1 y deps de aria2c."""
    if sys.platform != "linux":
        return
    aria2c = dest_bin / "aria2c"
    dest_lib = BUNDLE_DIR / "lib"
    if not aria2c.is_file():
        return
    # Tomar deps del binario real (aún sin rpath) + deps recursivas.
    copied = _collect_nonbase_libs(aria2c, dest_lib)
    vendor_lib = VENDOR_DIR / "lib" / _os_tag()
    if vendor_lib.is_dir():
        for lib in sorted(vendor_lib.iterdir()):
            if lib.is_file() and not (dest_lib / lib.name).exists():
                shutil.copy2(lib, dest_lib / lib.name)
                copied.append(lib.name)
    for required in ("libaria2.so.0", "libssh2.so.1"):
        if not (dest_lib / required).exists():
            for soname, lib in _ldd_lib_paths(aria2c):
                if soname == required or lib.name == required:
                    shutil.copy2(lib, dest_lib / required)
                    copied.append(required)
                    break
    if copied:
        print(f"  [bundled lib] {dest_lib}: {', '.join(sorted(set(copied)))}")
    missing = [lib for lib in ("libaria2.so.0", "libssh2.so.1") if not (dest_lib / lib).exists()]
    if missing:
        print(f"  [warn] librerías no encontradas para empaquetar: {', '.join(missing)}")
    try:
        rpath = subprocess.run(
            ["patchelf", "--force-rpath", "--set-rpath", "$ORIGIN/../lib", str(aria2c)],
            check=False,
        )
        print(f"  [patchelf] rpath $ORIGIN/../lib en {aria2c.name} (rc={rpath.returncode})")
    except OSError as exc:
        print(f"  [warn] no se pudo ejecutar patchelf: {exc}")


def _prune_qt_bundle() -> None:
    """Elimina Qt6/PySide6 no usados, traducciones, plugins extra y ffplay."""
    internal = BUNDLE_DIR / "_internal"
    if not internal.is_dir():
        return
    removed_bytes = 0
    removed_files = 0
    for path in sorted(internal.rglob("*"), key=lambda p: len(p.parts), reverse=True):
        if not path.exists():
            continue
        rel = path.relative_to(internal).as_posix()
        name = path.name
        drop = False
        if path.is_file():
            drop = (
                name in ("ffplay", "ffplay.exe")
                or "/translations" in f"/{rel}"
                or bool(_EXCLUDED_QT_RE.search(rel))
                or bool(_EXCLUDED_QT_RE.search(name))
            )
            full = f"/{rel}"
            if not drop and "/plugins/" in full:
                plugin_dir = full.split("/plugins/", 1)[1].split("/", 1)[0]
                drop = plugin_dir not in _ALLOWED_QT_PLUGIN_DIRS
            if not drop and "/qml/" in full:
                qml_segment = full.split("/qml/", 1)[1].split("/", 1)[0]
                drop = bool(_EXCLUDED_QT_RE.search(qml_segment))
        if drop:
            try:
                removed_bytes += path.stat().st_size
                path.unlink()
                removed_files += 1
            except OSError:
                pass
    # Directorios vacíos
    for path in sorted(internal.rglob("*"), key=lambda p: len(p.parts), reverse=True):
        if path.is_dir():
            try:
                if not any(path.iterdir()):
                    path.rmdir()
            except OSError:
                pass
    print(f"  [prune Qt] {removed_files} archivos eliminados ({removed_bytes / (1024 * 1024):.1f} MB)")


def _verify_qt_qml_modules() -> None:
    """Falla si el recorte Qt eliminó módulos QML necesarios para la ventana."""
    internal = BUNDLE_DIR / "_internal"
    if not internal.is_dir():
        return
    required = ("Controls", "Layouts", "Window")
    qt_quick_dirs = [p for p in internal.rglob("qml/QtQuick") if p.is_dir()]
    for qt_quick in qt_quick_dirs:
        if all((qt_quick / mod).is_dir() for mod in required):
            print(f"  [qml ok] {qt_quick}: QtQuick.Controls, QtQuick.Layouts, QtQuick.Window")
            return
    raise RuntimeError(
        "El bundle no conserva QtQuick.Controls/Layouts/Window tras el recorte Qt: "
        f"{qt_quick_dirs}"
    )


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

        # Librerías compartidas no base (libaria2.so.0, libssh2.so.1, deps) en lib/.
        vendor_lib = VENDOR_DIR / "lib" / os_tag
        if vendor_lib.is_dir() and sys.platform != "linux":
            dest_lib = BUNDLE_DIR / "lib"
            if dest_lib.exists():
                shutil.rmtree(dest_lib)
            shutil.copytree(vendor_lib, dest_lib)
            print(f"  [bundled lib] {dest_lib}")
        if sys.platform == "linux":
            _bundle_linux_libs(dest_bin)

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

    _prune_qt_bundle()
    _verify_qt_qml_modules()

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
