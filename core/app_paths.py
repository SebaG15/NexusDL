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
