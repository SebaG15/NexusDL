"""Rutas estables de datos de usuario para Aria2DM.

La base de datos de historial vive en una carpeta de datos de usuario, no en
el directorio de trabajo actual. Así sobrevive a actualizaciones y a cambios de
directorio. Si existe una base legada `aria2dm.db` en el cwd o en el home y la
nueva no existe, se copia con `sqlite3.backup` sin tocar el archivo original.
"""
from __future__ import annotations

import logging
import os
import sqlite3
import sys
from pathlib import Path

from core.version import APP_VERSION

logger = logging.getLogger("aria2dm.app_paths")


def get_app_data_dir() -> Path:
    """Carpeta de datos de usuario para la app (sin binarios sidecar)."""
    if sys.platform == "win32":
        local = os.environ.get("LOCALAPPDATA")
        base = Path(local) if local else (Path.home() / "AppData" / "Local")
        return base / "Aria2DM"
    if sys.platform == "darwin":
        return Path.home() / "Library" / "Application Support" / "Aria2DM"
    xdg_data = os.environ.get("XDG_DATA_HOME")
    base = Path(xdg_data) if xdg_data else (Path.home() / ".local" / "share")
    return base / "aria2dm"


def _is_healthy_sqlite(path: Path) -> bool:
    try:
        conn = sqlite3.connect(str(path))
        try:
            row = conn.execute("PRAGMA integrity_check").fetchone()
            return bool(row and str(row[0]).lower() == "ok")
        finally:
            conn.close()
    except sqlite3.Error:
        return False


def _migrate_legacy_db(target: Path) -> None:
    if target.exists():
        return
    candidates: list[Path] = []
    for candidate in (Path.cwd() / "aria2dm.db", Path.home() / "aria2dm.db"):
        try:
            resolved = candidate.resolve()
        except OSError:
            continue
        if resolved not in {c.resolve() for c in candidates} and candidate.is_file():
            candidates.append(candidate)
    for legacy in candidates:
        if not _is_healthy_sqlite(legacy):
            logger.warning("Base legada %s dañada; se conserva sin migrar.", legacy)
            continue
        target.parent.mkdir(parents=True, exist_ok=True)
        tmp = target.with_name(f".{target.name}.migrating")
        tmp.unlink(missing_ok=True)
        try:
            src = sqlite3.connect(str(legacy))
            try:
                dst = sqlite3.connect(str(tmp))
                try:
                    src.backup(dst)
                finally:
                    dst.close()
            finally:
                src.close()
            if not _is_healthy_sqlite(tmp):
                raise sqlite3.DatabaseError("migrated database failed integrity_check")
            os.replace(tmp, target)
            logger.info("Historial migrado desde %s a %s", legacy, target)
            return
        except (sqlite3.Error, OSError) as exc:
            logger.warning("No se pudo migrar la base legada %s: %s", legacy, exc)
            tmp.unlink(missing_ok=True)


def get_default_db_path() -> Path:
    """Devuelve la BD estable e intenta migrar una BD legada sin perderla."""
    target = get_app_data_dir() / "aria2dm.db"
    if not target.exists():
        _migrate_legacy_db(target)
    return target


def get_version_marker_path() -> Path:
    """Marcador de última versión ejecutada (para auto-reparación al actualizar)."""
    return get_app_data_dir() / f".last-version-{APP_VERSION}"


def get_settings_path() -> Path:
    """Archivo JSON de ajustes de usuario (preset, límite, host/puerto)."""
    return get_app_data_dir() / "settings.json"


def _xdg_download_dir() -> Path | None:
    """Lee la carpeta de descargas real del usuario (xdg-user-dir o user-dirs.dirs)."""
    import shutil
    import subprocess

    tool = shutil.which("xdg-user-dir")
    if tool:
        try:
            res = subprocess.run([tool, "DOWNLOAD"], capture_output=True, text=True, timeout=3, check=False)
            candidate = res.stdout.strip()
            if res.returncode == 0 and candidate:
                path = Path(candidate).expanduser()
                if str(path) not in ("/", "/Descargas"):
                    return path
        except (OSError, subprocess.SubprocessError):
            pass
    config_home = os.environ.get("XDG_CONFIG_HOME")
    base = Path(config_home) if config_home else Path.home() / ".config"
    dirs_file = base / "user-dirs.dirs"
    if dirs_file.is_file():
        try:
            for line in dirs_file.read_text(encoding="utf-8", errors="ignore").splitlines():
                if line.startswith("XDG_DOWNLOAD_DIR="):
                    value = line.split("=", 1)[1].strip().strip('"')
                    value = value.replace("$HOME", str(Path.home()))
                    if value:
                        return Path(value)
        except OSError:
            pass
    return None


def get_default_download_dir() -> Path:
    """Carpeta de descargas real del usuario (nunca «/Descargas").

    Linux: xdg-user-dir DOWNLOAD o ~/.config/user-dirs.dirs.
    Windows/macOS: carpeta «Downloads» del perfil del usuario.
    Fallback: ~/Descargas o ~/Downloads si existe; si no, ~/Downloads.
    """
    home = Path.home()
    if sys.platform == "win32":
        return home / "Downloads"
    if sys.platform == "darwin":
        return home / "Downloads"
    xdg = _xdg_download_dir()
    if xdg is not None and (xdg.is_dir() or xdg.parent.is_dir()):
        return xdg
    for candidate in (home / "Descargas", home / "Downloads"):
        if candidate.is_dir():
            return candidate
    return home / "Downloads"


def ensure_writable_dir(path: str | Path) -> tuple[bool, str]:
    """Valida que la carpeta destino exista (o se pueda crear) y sea escribible."""
    raw = str(path or "").strip()
    if not raw:
        return False, "Indica una carpeta de destino."
    target = Path(raw).expanduser()
    if target.exists():
        if not target.is_dir():
            return False, "La ruta existe, pero no es una carpeta."
        if not os.access(target, os.W_OK):
            return False, "No hay permiso de escritura en esa carpeta."
        return True, ""
    parent = target if target.parent.exists() else None
    while parent is not None and not parent.exists():
        parent = parent.parent
    if parent is None or not parent.is_dir():
        return False, "La carpeta no existe y su ruta padre tampoco."
    if not os.access(parent, os.W_OK):
        return False, "No hay permiso para crear la carpeta."
    return True, ""
