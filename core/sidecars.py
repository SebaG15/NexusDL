"""Gestión dinámica de binarios externos (sidecars) con ciclo de vida Lazy y origen."""
from __future__ import annotations

import asyncio
import hashlib
import importlib.util
import os
import platform
import shutil
import stat
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from datetime import UTC, datetime, timedelta
from pathlib import Path
from typing import ClassVar

import httpx


@dataclass
class SidecarInfo:
    name: str
    path: str | None
    version: str | None
    available: bool
    origin: str = "missing"  # "user" | "bundled" | "system" | "missing"
    warning: str | None = None


def _current_os_tag() -> str:
    if sys.platform == "win32":
        return "windows"
    if sys.platform == "darwin":
        return "macos"
    return "linux"


def get_user_bin_dir() -> Path:
    """Devuelve la carpeta de usuario actualizable para binarios sidecar."""
    if sys.platform == "win32":
        local = os.environ.get("LOCALAPPDATA")
        base = Path(local) if local else (Path.home() / "AppData" / "Local")
        return base / "Aria2DM" / "bin"
    if sys.platform == "darwin":
        return Path.home() / "Library" / "Application Support" / "Aria2DM" / "bin"
    xdg_data = os.environ.get("XDG_DATA_HOME")
    base = Path(xdg_data) if xdg_data else (Path.home() / ".local" / "share")
    return base / "aria2dm" / "bin"


def get_bundled_bin_dirs() -> list[Path]:
    """Devuelve posibles carpetas de binarios empaquetados junto a la app."""
    dirs: list[Path] = []
    meipass = getattr(sys, "_MEIPASS", None)
    if meipass:
        dirs.append(Path(meipass) / "bin")
    exe_dir = Path(sys.executable).resolve().parent
    dirs.append(exe_dir / "bin")
    repo_root = Path(__file__).resolve().parent.parent
    dirs.append(repo_root / "packaging" / "vendor" / "bin" / _current_os_tag())
    dirs.append(repo_root / "bin")
    # Deduplicar preservando orden
    seen: set[Path] = set()
    unique: list[Path] = []
    for d in dirs:
        if d not in seen:
            seen.add(d)
            unique.append(d)
    return unique


def _resolve_ytdlp_asset_name() -> str:
    machine = platform.machine().lower()
    if sys.platform == "win32":
        return "yt-dlp.exe"
    if sys.platform == "darwin":
        return "yt-dlp_macos"
    if machine in ("aarch64", "arm64"):
        return "yt-dlp_linux_aarch64"
    return "yt-dlp_linux"


def _parse_sha256sums(text: str, filename: str) -> str | None:
    for raw_line in text.splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split()
        if len(parts) >= 2:
            digest = parts[0].strip().lower()
            target = parts[1].lstrip("*").strip()
            if target == filename and len(digest) == 64:
                return digest
    return None


class SidecarManager:
    KNOWN_BINARIES: ClassVar[list[str]] = [
        "aria2c",
        "ffmpeg",
        "yt-dlp",
        "N_m3u8DL-RE",
        "rclone",
        "gallery-dl",
    ]

    YTDLP_RELEASE_BASE: ClassVar[str] = "https://github.com/yt-dlp/yt-dlp/releases/latest/download"

    def __init__(self, custom_search_paths: list[Path | str] | None = None) -> None:
        self.custom_paths = [str(Path(p).resolve()) for p in (custom_search_paths or [])]
        self._daemons: dict[str, asyncio.subprocess.Process] = {}
        self._last_used: dict[str, float] = {}

    @staticmethod
    def _find_in_dir(directory: Path, name: str) -> str | None:
        if not directory.is_dir():
            return None
        candidates = [directory / f"{name}.exe", directory / name] if sys.platform == "win32" else [
            directory / name,
            directory / f"{name}.exe",
        ]
        for candidate in candidates:
            if candidate.is_file() and (sys.platform == "win32" or os.access(candidate, os.X_OK)):
                return str(candidate)
        return None

    def find_binary_with_origin(self, name: str) -> tuple[str | None, str]:
        """Localiza un binario con orden estricto: user -> bundled -> system."""
        # 1. Rutas personalizadas explícitas (prioridad máxima, tratado como "user")
        for p in self.custom_paths:
            found = self._find_in_dir(Path(p), name)
            if found:
                return found, "user"

        # 2. Carpeta de usuario actualizable
        user_found = self._find_in_dir(get_user_bin_dir(), name)
        if user_found:
            return user_found, "user"

        # 3. Carpeta empaquetada dentro del instalador
        for bundled_dir in get_bundled_bin_dirs():
            bundled_found = self._find_in_dir(bundled_dir, name)
            if bundled_found:
                return bundled_found, "bundled"

        # 4. PATH del sistema
        sys_found = shutil.which(name)
        if sys_found:
            return sys_found, "system"

        return None, "missing"

    def find_binary(self, name: str) -> str | None:
        """Localiza un binario en orden user -> bundled -> system."""
        path, _origin = self.find_binary_with_origin(name)
        return path

    def get_version(self, bin_path: str) -> str | None:
        """Obtiene la versión del binario de forma segura (sin shell=True)."""
        args = [bin_path, "-version"] if Path(bin_path).stem.lower() == "ffmpeg" else [bin_path, "--version"]
        try:
            res = subprocess.run(
                args,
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
        try:
            date_str = version[:10]
            ver_date = datetime.strptime(date_str, "%Y.%m.%d").replace(tzinfo=UTC)
            if datetime.now(UTC) - ver_date > timedelta(days=365):
                return "yt-dlp is more than a year old. Please update to avoid extraction errors."
        except (ValueError, TypeError):
            return None
        return None

    def scan_all(self) -> dict[str, SidecarInfo]:
        """Escanea todos los binarios conocidos y devuelve su estado y origen."""
        results: dict[str, SidecarInfo] = {}
        libtorrent_path: str | None = None
        libtorrent_origin = "missing"
        try:
            if importlib.util.find_spec("libtorrent") is not None:
                libtorrent_path = "python-module:libtorrent"
                libtorrent_origin = "bundled" if getattr(sys, "_MEIPASS", None) else "system"
        except (ImportError, ValueError):
            libtorrent_path = None
        results["libtorrent"] = SidecarInfo(
            name="libtorrent",
            path=libtorrent_path,
            version=None,
            available=libtorrent_path is not None,
            origin=libtorrent_origin,
        )
        for name in self.KNOWN_BINARIES:
            bin_path, origin = self.find_binary_with_origin(name)
            ver = self.get_version(bin_path) if bin_path else None
            warning = self._check_ytdlp_age(ver) if name == "yt-dlp" else None
            results[name] = SidecarInfo(
                name=name,
                path=bin_path,
                version=ver,
                available=bin_path is not None,
                origin=origin,
                warning=warning,
            )
        return results

    async def update_sidecar(
        self,
        name: str,
        *,
        download_url: str | None = None,
        expected_sha256: str | None = None,
        dest_dir: Path | None = None,
    ) -> SidecarInfo:
        """Descarga/actualiza un sidecar en la carpeta de usuario de forma atómica.

        Verifica SHA-256 cuando se proporciona o cuando la release oficial publica
        SHA2-256SUMS (como yt-dlp), y asigna permisos +x en sistemas POSIX.
        """
        target_dir = dest_dir or get_user_bin_dir()
        target_dir.mkdir(parents=True, exist_ok=True)
        exe_name = f"{name}.exe" if sys.platform == "win32" else name
        target_path = target_dir / exe_name

        url = download_url
        sha256_expected = expected_sha256.lower().strip() if expected_sha256 else None

        async with httpx.AsyncClient(follow_redirects=True, timeout=60.0) as client:
            if name == "yt-dlp" and url is None:
                asset_name = _resolve_ytdlp_asset_name()
                url = f"{self.YTDLP_RELEASE_BASE}/{asset_name}"
                if sha256_expected is None:
                    try:
                        sums_resp = await client.get(f"{self.YTDLP_RELEASE_BASE}/SHA2-256SUMS")
                        if sums_resp.status_code == 200:
                            sha256_expected = _parse_sha256sums(sums_resp.text, asset_name)
                    except httpx.HTTPError:
                        pass

            if not url:
                return SidecarInfo(
                    name=name,
                    path=self.find_binary(name),
                    version=None,
                    available=False,
                    origin="missing",
                    warning=f"No hay URL de actualización automática definida para '{name}'.",
                )

            fd, tmp_name = tempfile.mkstemp(prefix=f".{name}-", dir=target_dir)
            tmp_path = Path(tmp_name)
            os.close(fd)
            hasher = hashlib.sha256()
            try:
                async with client.stream("GET", url) as resp:
                    resp.raise_for_status()
                    fh = await asyncio.to_thread(tmp_path.open, "wb")
                    try:
                        async for chunk in resp.aiter_bytes(chunk_size=65536):
                            await asyncio.to_thread(fh.write, chunk)
                            hasher.update(chunk)
                    finally:
                        await asyncio.to_thread(fh.close)

                actual_sha = hasher.hexdigest().lower()
                if sha256_expected and actual_sha != sha256_expected:
                    raise ValueError(
                        f"Checksum SHA-256 inválido para {name}: esperado {sha256_expected}, obtenido {actual_sha}"
                    )

                if sys.platform != "win32":
                    current_mode = tmp_path.stat().st_mode
                    tmp_path.chmod(current_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)

                os.replace(tmp_path, target_path)
            except Exception:
                tmp_path.unlink(missing_ok=True)
                raise

        ver = self.get_version(str(target_path))
        return SidecarInfo(
            name=name,
            path=str(target_path),
            version=ver,
            available=True,
            origin="user",
            warning=self._check_ytdlp_age(ver) if name == "yt-dlp" else None,
        )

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
