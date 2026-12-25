"""Gestión dinámica de binarios externos (sidecars) con ciclo de vida Lazy."""
import asyncio
import importlib.util
import os
import shutil
import subprocess
from dataclasses import dataclass
from datetime import UTC, datetime, timedelta
from pathlib import Path
from typing import ClassVar


@dataclass
class SidecarInfo:
    name: str
    path: str | None
    version: str | None
    available: bool
    warning: str | None = None


class SidecarManager:
    KNOWN_BINARIES: ClassVar[list[str]] = [
        "aria2c",
        "ffmpeg",
        "yt-dlp",
        "N_m3u8DL-RE",
        "rclone",
        "gallery-dl",
    ]

    def __init__(self, custom_search_paths: list[Path | str] | None = None) -> None:
        self.custom_paths = [str(Path(p).resolve()) for p in (custom_search_paths or [])]
        self._daemons: dict[str, asyncio.subprocess.Process] = {}
        self._last_used: dict[str, float] = {}

    def find_binary(self, name: str) -> str | None:
        """Localiza un binario en rutas personalizadas o en el PATH del sistema."""
        for p in self.custom_paths:
            candidate = Path(p) / name
            if candidate.is_file() and os.access(candidate, os.X_OK):
                return str(candidate)
            candidate_exe = Path(p) / f"{name}.exe"
            if candidate_exe.is_file() and os.access(candidate_exe, os.X_OK):
                return str(candidate_exe)

        found = shutil.which(name)
        return found

    def get_version(self, bin_path: str) -> str | None:
        """Obtiene la versión del binario de forma segura."""
        try:
            res = subprocess.run(
                [bin_path, "--version"],
                capture_output=True,
                text=True,
                timeout=5.0,
                check=False,
            )
            out = res.stdout.strip() or res.stderr.strip()
            return out.split("\n")[0] if out else None
        except Exception:  # noqa: BLE001
            return None

    def _check_ytdlp_age(self, version: str | None) -> str | None:
        """Aviso si yt-dlp es más antiguo de 1 año."""
        if not version:
            return None
        # Formatos comunes: 2024.04.09 o 2024.04.09.232731
        try:
            # Extraer los primeros 10 caracteres (YYYY.MM.DD)
            date_str = version[:10]
            ver_date = datetime.strptime(date_str, "%Y.%m.%d").replace(tzinfo=UTC)
            if datetime.now(UTC) - ver_date > timedelta(days=365):
                return "yt-dlp is more than a year old. Please update to avoid extraction errors."
        except (ValueError, TypeError):
            return None
        return None

    def scan_all(self) -> dict[str, SidecarInfo]:
        """Escanea todos los binarios conocidos y devuelve su estado."""
        results: dict[str, SidecarInfo] = {}
        libtorrent_path: str | None = None
        try:
            if importlib.util.find_spec("libtorrent") is not None:
                libtorrent_path = "python-module:libtorrent"
        except (ImportError, ValueError):
            libtorrent_path = None
        results["libtorrent"] = SidecarInfo(
            name="libtorrent",
            path=libtorrent_path,
            version=None,
            available=libtorrent_path is not None,
        )
        for name in self.KNOWN_BINARIES:
            bin_path = self.find_binary(name)
            ver = self.get_version(bin_path) if bin_path else None
            warning = None
            if name == "yt-dlp":
                warning = self._check_ytdlp_age(ver)
            
            results[name] = SidecarInfo(
                name=name,
                path=bin_path,
                version=ver,
                available=bin_path is not None,
                warning=warning
            )
        return results

    async def stop_all_daemons(self) -> None:
        """Detiene limpiamente cualquier daemon en ejecución."""
        for name, proc in list(self._daemons.items()):
            if proc.returncode is None:
                proc.terminate()
                try:
                    await asyncio.wait_for(proc.wait(), timeout=2.0)
                except TimeoutError:
                    proc.kill()
            self._daemons.pop(name, None)
