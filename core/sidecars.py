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


def sidecar_env() -> dict[str, str]:
    """Entorno limpio para lanzar sidecars externos desde el bundle.

    PyInstaller añade `_MEIPASS` a `LD_LIBRARY_PATH`. Eso hace que binarios
    externos (aria2c, ffmpeg, rclone...) carguen las libs de Qt/Python del
    bundle. Se elimina `_MEIPASS` y se restaura `LD_LIBRARY_PATH_ORIG` si existe.
    """
    env = dict(os.environ)
    meipass = getattr(sys, "_MEIPASS", None)
    original = env.pop("LD_LIBRARY_PATH_ORIG", None)
    if meipass:
        meipass_str = str(Path(meipass).resolve())
        raw = env.get("LD_LIBRARY_PATH", "")
        parts = [p for p in raw.split(os.pathsep) if p]
        kept = [p for p in parts if meipass_str not in str(Path(p).resolve() if p else p)]
        if original:
            kept.append(original)
        if kept:
            env["LD_LIBRARY_PATH"] = os.pathsep.join(kept)
        else:
            env.pop("LD_LIBRARY_PATH", None)
    elif original is not None:
        if original:
            env["LD_LIBRARY_PATH"] = original
        else:
            env.pop("LD_LIBRARY_PATH", None)
    return env


def resolve_sidecar_binary(name: str) -> str:
    """Devuelve la ruta del sidecar (user -> bundled -> system) o el nombre."""
    found = SidecarManager().find_binary(name)
    return found or name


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

    _VERIFY_CACHE: ClassVar[dict[tuple[str, int, int], tuple[str | None, str | None]]] = {}

    def __init__(self, custom_search_paths: list[Path | str] | None = None) -> None:
        self.custom_paths = [str(Path(p).resolve()) for p in (custom_search_paths or [])]
        self._daemons: dict[str, asyncio.subprocess.Process] = {}
        self._last_used: dict[str, float] = {}
        self._fallback_warnings: dict[str, str] = {}

    def _probe_cached(self, bin_path: str) -> tuple[str | None, str | None]:
        """Sondea versión una vez por archivo (ruta+mtime+tamaño)."""
        try:
            st = os.stat(bin_path)
            key = (bin_path, int(st.st_mtime_ns), int(st.st_size))
        except OSError:
            return self.probe_version(bin_path)
        cached = self._VERIFY_CACHE.get(key)
        if cached is None:
            cached = self.probe_version(bin_path)
            self._VERIFY_CACHE[key] = cached
        return cached

    @staticmethod
    def _find_in_dir(directory: Path, name: str) -> str | None:
        if not directory.is_dir():
            return None
        candidates = (
            [
                directory / f"{name}.exe",
                directory / f"{name}.cmd",
                directory / f"{name}.bat",
                directory / name,
            ]
            if sys.platform == "win32"
            else [directory / name, directory / f"{name}.exe"]
        )
        for candidate in candidates:
            if candidate.is_file() and (sys.platform == "win32" or os.access(candidate, os.X_OK)):
                return str(candidate)
        return None

    def find_binary_with_origin(self, name: str) -> tuple[str | None, str]:
        """Localiza un binario válido: user -> bundled -> system.

        Si un binario de usuario está dañado (falla `--version`), no bloquea la
        app: se ignora y se usa el del bundle o del sistema. El archivo dañado
        no se borra.
        """
        def _valid(candidate: str | None) -> bool:
            if not candidate:
                return False
            _ver, error = self._probe_cached(candidate)
            return error is None

        # 1. Rutas personalizadas explícitas (prioridad máxima, tratado como "user")
        for p in self.custom_paths:
            found = self._find_in_dir(Path(p), name)
            if found:
                _ver, error = self._probe_cached(found)
                if error is None:
                    return found, "user"
                self._fallback_warnings[name] = f"sidecar de usuario {found} inválido: {error}"

        # 2. Carpeta de usuario actualizable
        user_found = self._find_in_dir(get_user_bin_dir(), name)
        if user_found:
            _ver, error = self._probe_cached(user_found)
            if error is None:
                return user_found, "user"
            self._fallback_warnings[name] = f"sidecar de usuario {user_found} inválido: {error}"

        # 3. Carpeta empaquetada dentro del instalador
        for bundled_dir in get_bundled_bin_dirs():
            bundled_found = self._find_in_dir(bundled_dir, name)
            if bundled_found and _valid(bundled_found):
                return bundled_found, "bundled"

        # 4. PATH del sistema
        sys_found = shutil.which(name)
        if _valid(sys_found):
            return sys_found, "system"

        return None, "missing"

    def find_binary(self, name: str) -> str | None:
        """Localiza un binario en orden user -> bundled -> system."""
        path, _origin = self.find_binary_with_origin(name)
        return path

    @staticmethod
    def _version_timeout(bin_path: str) -> float:
        """yt-dlp self-extracting es lento en CPUs de 2 núcleos (Celeron N2805)."""
        if Path(bin_path).stem.lower().startswith("yt-dlp"):
            return 15.0
        return 5.0

    def probe_version(self, bin_path: str) -> tuple[str | None, str | None]:
        """Obtiene (version, error) del binario de forma segura (sin shell=True).

        Si el proceso falla (returncode != 0 o timeout), la versión es None y
        el detalle se devuelve en `error` (para `warning`).
        """
        flag = "-version" if Path(bin_path).stem.lower() == "ffmpeg" else "--version"
        if sys.platform == "win32" and Path(bin_path).suffix.lower() in (".cmd", ".bat"):
            args = [os.environ.get("COMSPEC", "cmd.exe"), "/c", bin_path, flag]
        else:
            args = [bin_path, flag]
        try:
            res = subprocess.run(
                args,
                capture_output=True,
                text=True,
                timeout=self._version_timeout(bin_path),
                check=False,
                env=sidecar_env(),
            )
        except subprocess.TimeoutExpired:
            return None, f"version check timed out for {bin_path}"
        except Exception as exc:  # noqa: BLE001
            return None, f"failed to run {bin_path}: {exc}"
        output = res.stdout.strip() or res.stderr.strip()
        first_line = output.split("\n")[0].strip() if output else ""
        if res.returncode != 0:
            detail = first_line or f"returncode {res.returncode}"
            return None, f"version check failed (rc={res.returncode}): {detail}"
        return (first_line or None), None

    def get_version(self, bin_path: str) -> str | None:
        """Obtiene la versión del binario (None si falla)."""
        version, _error = self.probe_version(bin_path)
        return version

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
        libtorrent_version: str | None = None
        libtorrent_warning: str | None = None
        libtorrent_available = False
        try:
            if importlib.util.find_spec("libtorrent") is not None:
                libtorrent_path = "python-module:libtorrent"
                frozen = bool(getattr(sys, "frozen", False) or getattr(sys, "_MEIPASS", None))
                libtorrent_origin = "bundled" if frozen else "system"
                module = importlib.import_module("libtorrent")
                raw_ver = getattr(module, "__version__", None)
                if raw_ver is not None:
                    libtorrent_version = str(raw_ver).strip() or None
                libtorrent_available = True
        except (ImportError, ValueError, OSError) as exc:
            libtorrent_path = None
            libtorrent_origin = "missing"
            libtorrent_version = None
            libtorrent_warning = f"libtorrent import failed: {exc}"
            libtorrent_available = False
        results["libtorrent"] = SidecarInfo(
            name="libtorrent",
            path=libtorrent_path,
            version=libtorrent_version,
            available=libtorrent_available,
            origin=libtorrent_origin,
            warning=libtorrent_warning,
        )
        for name in self.KNOWN_BINARIES:
            bin_path, origin = self.find_binary_with_origin(name)
            ver: str | None = None
            warning: str | None = self._fallback_warnings.pop(name, None)
            available = bin_path is not None
            if bin_path:
                ver, probe_error = self._probe_cached(bin_path)
                if probe_error is not None:
                    available = False
                    warning = probe_error
                elif name == "yt-dlp":
                    age_warning = self._check_ytdlp_age(ver)
                    if age_warning:
                        warning = f"{warning}; {age_warning}" if warning else age_warning
            elif warning is None:
                warning = "binario no encontrado en user, bundled ni system"
            results[name] = SidecarInfo(
                name=name,
                path=bin_path,
                version=ver,
                available=available,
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

        ver, probe_error = self.probe_version(str(target_path))
        warning = probe_error if probe_error is not None else (
            self._check_ytdlp_age(ver) if name == "yt-dlp" else None
        )
        return SidecarInfo(
            name=name,
            path=str(target_path),
            version=ver,
            available=probe_error is None,
            origin="user",
            warning=warning,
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
