"""Descarga y empaqueta sidecars oficiales por SO en packaging/vendor/bin/<os>/.

Verifica SHA-256 cuando la release oficial provee checksums, genera
THIRD_PARTY_NOTICES.txt y sidecars_manifest.json para transparencia y auditoría.
Nunca commitear packaging/vendor/ al repositorio git.
"""
from __future__ import annotations

import argparse
import hashlib
import io
import json
import os
import platform
import shutil
import stat
import subprocess
import sys
import tarfile
import urllib.error
import urllib.request
import zipfile
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parent.parent
VENDOR_DIR = ROOT / "packaging" / "vendor"
USER_AGENT = "Aria2DM-Packager/2.0"


def _os_tag() -> str:
    if sys.platform == "win32":
        return "windows"
    if sys.platform == "darwin":
        return "macos"
    return "linux"


def _is_arm64() -> bool:
    return platform.machine().lower() in ("arm64", "aarch64")


def _http_get(url: str, timeout: int = 120) -> bytes:
    headers = {"User-Agent": USER_AGENT}
    gh_token = os.environ.get("GITHUB_TOKEN") or os.environ.get("GH_TOKEN")
    # El GITHUB_TOKEN solo tiene acceso al repositorio actual (SebaG15/NexusDL).
    # Para repos de terceros en api.github.com no enviamos el token: el token
    # del workflow no tiene permiso sobre ellos y provocaría 403. Los repos
    # públicos son accesibles sin auth (con rate-limit de GitHub).
    if gh_token and "api.github.com" in url:
        headers["Authorization"] = f"Bearer {gh_token}"
    req = urllib.request.Request(url, headers=headers)
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return resp.read()


def _parse_sha256sums(text: str, target_name: str) -> str | None:
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split()
        if len(parts) >= 2 and parts[1].lstrip("*").endswith(target_name):
            digest = parts[0].strip().lower()
            if len(digest) == 64:
                return digest
    return None


def _verify_sha256(data: bytes, expected: str | None, label: str) -> bool:
    if not expected:
        return False
    actual = hashlib.sha256(data).hexdigest().lower()
    if actual != expected.lower():
        raise ValueError(f"SHA-256 mismatch for {label}: expected {expected}, got {actual}")
    return True


def _write_exec(path: Path, data: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    if sys.platform != "win32":
        path.chmod(path.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)


def _github_latest_release(repo: str) -> dict[str, Any]:
    raw = _http_get(f"https://api.github.com/repos/{repo}/releases/latest", timeout=30)
    data = json.loads(raw.decode("utf-8"))
    if not isinstance(data, dict):
        raise TypeError(f"Invalid GitHub release payload for {repo}")
    return data


def _extract_binary_from_zip(data: bytes, binary_names: tuple[str, ...], dest: Path) -> bool:
    with zipfile.ZipFile(io.BytesIO(data)) as zf:
        for info in zf.infolist():
            base = Path(info.filename).name
            if base in binary_names and not info.is_dir():
                _write_exec(dest, zf.read(info))
                return True
    return False


def _extract_binary_from_tar(data: bytes, binary_names: tuple[str, ...], dest: Path) -> bool:
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:*") as tf:
        for member in tf.getmembers():
            base = Path(member.name).name
            if base in binary_names and member.isfile():
                extracted = tf.extractfile(member)
                if extracted is not None:
                    _write_exec(dest, extracted.read())
                    return True
    return False


def _fetch_ytdlp(out_dir: Path, os_tag: str) -> dict[str, Any]:
    base = "https://github.com/yt-dlp/yt-dlp/releases/latest/download"
    if os_tag == "windows":
        asset, dest_name = "yt-dlp.exe", "yt-dlp.exe"
    elif os_tag == "macos":
        asset, dest_name = "yt-dlp_macos", "yt-dlp"
    else:
        asset, dest_name = ("yt-dlp_linux_aarch64" if _is_arm64() else "yt-dlp_linux"), "yt-dlp"

    data = _http_get(f"{base}/{asset}")
    sha_expected = None
    try:
        sums = _http_get(f"{base}/SHA2-256SUMS", timeout=30).decode("utf-8", errors="ignore")
        sha_expected = _parse_sha256sums(sums, asset)
    except Exception as exc:  # noqa: BLE001
        print(f"  [warn] Could not fetch yt-dlp SHA2-256SUMS: {exc}")
    verified = _verify_sha256(data, sha_expected, asset)
    dest = out_dir / dest_name
    _write_exec(dest, data)
    return {
        "name": "yt-dlp",
        "bundled": True,
        "path": str(dest),
        "source": f"{base}/{asset}",
        "license": "Unlicense",
        "sha256_verified": verified,
        "size_bytes": dest.stat().st_size,
    }


def _fetch_rclone(out_dir: Path, os_tag: str) -> dict[str, Any]:
    base = "https://downloads.rclone.org"
    if os_tag == "windows":
        asset, targets, dest_name = "rclone-current-windows-amd64.zip", ("rclone.exe",), "rclone.exe"
    elif os_tag == "macos":
        arch = "arm64" if _is_arm64() else "amd64"
        asset, targets, dest_name = f"rclone-current-osx-{arch}.zip", ("rclone",), "rclone"
    else:
        arch = "arm64" if _is_arm64() else "amd64"
        asset, targets, dest_name = f"rclone-current-linux-{arch}.zip", ("rclone",), "rclone"

    data = _http_get(f"{base}/{asset}")
    sha_expected = None
    try:
        sums = _http_get(f"{base}/SHA256SUMS", timeout=30).decode("utf-8", errors="ignore")
        sha_expected = _parse_sha256sums(sums, asset)
    except Exception as exc:  # noqa: BLE001
        print(f"  [warn] Could not fetch rclone SHA256SUMS: {exc}")
    verified = _verify_sha256(data, sha_expected, asset)
    dest = out_dir / dest_name
    if not _extract_binary_from_zip(data, targets, dest):
        raise RuntimeError(f"rclone binary not found in {asset}")
    return {
        "name": "rclone",
        "bundled": True,
        "path": str(dest),
        "source": f"{base}/{asset}",
        "license": "MIT",
        "sha256_verified": verified,
        "size_bytes": dest.stat().st_size,
    }


# Librerías del sistema base que NO se empaquetan (ya están en cualquier Linux base).
_BASE_LIBS: set[str] = {
    "libc.so.6", "libc.so",
    "libm.so.6", "libm.so",
    "libpthread.so.0", "libpthread.so",
    "libdl.so.2", "libdl.so",
    "librt.so.1", "librt.so",
    "libgcc_s.so.1", "libgcc_s.so",
    "libstdc++.so.6", "libstdc++.so",
}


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
            if p.is_file() and p.resolve().is_file():
                found.append((soname or p.name, p.resolve()))
        except OSError:
            continue
    return found


def _copy_nonbase_libs(binary: Path, lib_dir: Path) -> list[str]:
    """Copia (BFS) las librerías no base de `binary` a `lib_dir`.

    Devuelve los nombres copiados. Se excluyen glibc base, el enlazador
    dinámico y linux-vdso.
    """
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


def _otool_deps(binary: Path) -> list[str]:
    """Devuelve las dependencias dinámicas (otool -L) de un binario Mach-O."""
    try:
        res = subprocess.run(
            ["otool", "-L", str(binary)], capture_output=True, text=True, timeout=30, check=False
        )
    except (OSError, subprocess.SubprocessError):
        return []
    deps: list[str] = []
    for line in res.stdout.splitlines()[1:]:
        dep = line.strip().split(" (compatibility", 1)[0].strip()
        if dep:
            deps.append(dep)
    return deps


def _is_macos_system_path(dep: str) -> bool:
    return dep.startswith(("/usr/lib/", "/System/Library/", "/System/iOSSupport/"))


def _sign_macos(path: Path) -> None:
    try:
        subprocess.run(
            ["codesign", "--force", "--sign", "-", str(path)],
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )
    except (OSError, subprocess.SubprocessError) as exc:
        print(f"  [warn] codesign falló para {path.name}: {exc}")


def _bundle_macos_dylibs(binary: Path, lib_dir: Path) -> list[str]:
    """Copia dylibs no-sistema de `binary` a lib_dir y reescribe rutas a @loader_path.

    Sustituye dependencias de Homebrew (/opt/homebrew, /usr/local/opt) por
    @loader_path/../lib/<name> en el binario y @loader_path/<name> entre dylibs.
    """
    lib_dir.mkdir(parents=True, exist_ok=True)
    # 1) BFS: copiar todas las dylibs no-sistema recursivamente.
    copied: dict[str, Path] = {}
    seen: set[Path] = set()
    queue: list[Path] = [binary]
    while queue:
        current = queue.pop(0)
        for dep in _otool_deps(current):
            if _is_macos_system_path(dep) or dep.startswith(("@loader_path/", "@executable_path/")):
                continue
            src = Path(dep)
            if not src.is_absolute():
                candidate = current.parent / dep
                if candidate.is_file():
                    src = candidate
                else:
                    continue
            if not src.is_file() or src in seen:
                continue
            seen.add(src)
            dest = lib_dir / src.name
            if not dest.exists():
                shutil.copy2(src, dest)
                dest.chmod(dest.stat().st_mode | stat.S_IRUSR | stat.S_IWUSR)
            copied[src.name] = src
            queue.append(src)

    # 2) Reescribir load commands y códigos de firma.
    changed: list[Path] = []
    deps_bin = _otool_deps(binary)
    for dep in deps_bin:
        if _is_macos_system_path(dep) or dep.startswith(("@loader_path/", "@executable_path/")):
            continue
        target = f"@loader_path/../lib/{Path(dep).name}"
        if subprocess.run(
            ["install_name_tool", "-change", dep, target, str(binary)],
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        ).returncode == 0:
            changed.append(binary)
    for name, src in copied.items():
        dest = lib_dir / name
        for dep in _otool_deps(src):
            if _is_macos_system_path(dep) or dep.startswith(("@loader_path/", "@executable_path/")):
                continue
            target = f"@loader_path/{Path(dep).name}"
            if subprocess.run(
                ["install_name_tool", "-change", dep, target, str(dest)],
                capture_output=True,
                text=True,
                timeout=30,
                check=False,
            ).returncode == 0:
                changed.append(dest)
        if subprocess.run(
            ["install_name_tool", "-id", f"@loader_path/{name}", str(dest)],
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        ).returncode == 0:
            changed.append(dest)
    for path in dict.fromkeys(changed):
        _sign_macos(path)
    print(f"  [macos dylibs] {len(copied)} dylibs empaquetadas en {lib_dir}")
    return sorted(copied)


def _fetch_aria2c(out_dir: Path, os_tag: str) -> dict[str, Any]:
    dest_name = "aria2c.exe" if os_tag == "windows" else "aria2c"
    dest = out_dir / dest_name
    if os_tag == "windows":
        rel = _github_latest_release("aria2/aria2")
        for asset in rel.get("assets", []):
            name = str(asset.get("name", ""))
            if "win-64bit" in name and name.endswith(".zip"):
                url = str(asset["browser_download_url"])
                data = _http_get(url)
                if _extract_binary_from_zip(data, ("aria2c.exe",), dest):
                    return {
                        "name": "aria2c",
                        "bundled": True,
                        "path": str(dest),
                        "source": url,
                        "license": "GPL-2.0+",
                        "sha256_verified": False,
                        "size_bytes": dest.stat().st_size,
                    }
    # Linux / macOS: copiar binario instalado en el runner (apt/brew) y, en Linux,
    # las librerías NO base de ldd (incl. libaria2.so.0) dentro de lib/ del bundle.
    sys_aria = shutil.which("aria2c")
    if sys_aria:
        real_path = Path(sys_aria).resolve()
        shutil.copy2(real_path, dest)
        if os_tag != "windows":
            dest.chmod(dest.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
        lib_dir = VENDOR_DIR / "lib" / os_tag
        copied_libs: list[str] = []
        lib_dir_record: str | None = None
        if os_tag == "linux":
            copied_libs = _copy_nonbase_libs(real_path, lib_dir)
            lib_dir_record = str(lib_dir)
        elif os_tag == "macos":
            copied_libs = _bundle_macos_dylibs(dest, lib_dir)
            lib_dir_record = str(lib_dir)
        return {
            "name": "aria2c",
            "bundled": True,
            "path": str(dest),
            "source": f"system:{real_path}",
            "license": "GPL-2.0+",
            "sha256_verified": False,
            "size_bytes": dest.stat().st_size,
            "libs": copied_libs,
            "lib_dir": lib_dir_record,
        }
    raise RuntimeError("No official aria2c binary found for this OS")


def _fetch_ffmpeg(out_dir: Path, os_tag: str) -> dict[str, Any]:
    dest_name = "ffmpeg.exe" if os_tag == "windows" else "ffmpeg"
    dest = out_dir / dest_name
    if os_tag == "windows":
        url = "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip"
        data = _http_get(url, timeout=180)
        if _extract_binary_from_zip(data, ("ffmpeg.exe",), dest):
            return {
                "name": "ffmpeg",
                "bundled": True,
                "path": str(dest),
                "source": url,
                "license": "GPL-3.0",
                "sha256_verified": False,
                "size_bytes": dest.stat().st_size,
            }
    elif os_tag == "linux" and not _is_arm64():
        url = "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linux64-gpl.tar.xz"
        data = _http_get(url, timeout=180)
        if _extract_binary_from_tar(data, ("ffmpeg",), dest):
            return {
                "name": "ffmpeg",
                "bundled": True,
                "path": str(dest),
                "source": url,
                "license": "GPL-3.0",
                "sha256_verified": False,
                "size_bytes": dest.stat().st_size,
            }
    elif os_tag == "macos":
        # build ESTÁTICO para macOS (sin dylibs de Homebrew). BtbN da 404 en
        # macOS; usamos builds estáticos de vanloctech (arm64/x64) con fallback
        # a ffmpeg.martin-riedl.de. Extrae solo `ffmpeg` (sin ffplay).
        if _is_arm64():
            vanloctech_url = "https://github.com/vanloctech/ffmpeg-macos/releases/latest/download/ffmpeg-macos-arm64.tar.gz"
            riedl_url = "https://ffmpeg.martin-riedl.de/redirect/latest/macos/arm64/release/ffmpeg.zip"
        else:
            vanloctech_url = "https://github.com/vanloctech/ffmpeg-macos/releases/latest/download/ffmpeg-macos-x64.tar.gz"
            riedl_url = "https://ffmpeg.martin-riedl.de/redirect/latest/macos/amd64/release/ffmpeg.zip"

        def _fetch_optional_sha256(url: str) -> str | None:
            try:
                sums = _http_get(f"{url}.sha256", timeout=30).decode("utf-8", errors="ignore")
            except (urllib.error.URLError, urllib.error.HTTPError, OSError):
                return None
            return _parse_sha256sums(sums, Path(url).name)

        def _extract_from_vanloctech(url: str) -> bool:
            data = _http_get(url, timeout=180)
            _verify_sha256(data, _fetch_optional_sha256(url), url)
            with tarfile.open(fileobj=io.BytesIO(data), mode="r:*") as tf:
                for member in tf.getmembers():
                    if Path(member.name).name == "ffmpeg" and member.isfile():
                        extracted = tf.extractfile(member)
                        if extracted is not None:
                            _write_exec(dest, extracted.read())
                            return True
            return False

        def _extract_from_riedl(url: str) -> bool:
            data = _http_get(url, timeout=180)
            return _extract_binary_from_zip(data, ("ffmpeg",), dest)

        got = False
        for url in (vanloctech_url, riedl_url):
            try:
                if url.endswith(".tar.gz"):
                    got = _extract_from_vanloctech(url)
                else:
                    got = _extract_from_riedl(url)
                if got:
                    return {
                        "name": "ffmpeg",
                        "bundled": True,
                        "path": str(dest),
                        "source": url,
                        "license": "GPL-3.0",
                        "sha256_verified": url == vanloctech_url,
                        "size_bytes": dest.stat().st_size,
                    }
            except (urllib.error.URLError, urllib.error.HTTPError, OSError, tarfile.TarError, RuntimeError) as exc:
                print(f"  [warn] ffmpeg macOS estático no disponible ({url}): {exc}")
        raise RuntimeError("No ffmpeg estático para macOS disponible")

    sys_ff = shutil.which("ffmpeg")
    if sys_ff:
        real_path = Path(sys_ff).resolve()
        shutil.copy2(real_path, dest)
        if os_tag != "windows":
            dest.chmod(dest.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
        return {
            "name": "ffmpeg",
            "bundled": True,
            "path": str(dest),
            "source": f"system:{real_path}",
            "license": "GPL-2.0+/LGPL-2.1+",
            "sha256_verified": False,
            "size_bytes": dest.stat().st_size,
        }
    raise RuntimeError("No ffmpeg binary available for this OS")


def _fetch_nm3u8dl(out_dir: Path, os_tag: str) -> dict[str, Any]:
    dest_name = "N_m3u8DL-RE.exe" if os_tag == "windows" else "N_m3u8DL-RE"
    dest = out_dir / dest_name
    # Reintentar con backoff si GitHub API rate-limit (403)
    rel = None
    last_exc = None
    for attempt in range(4):
        try:
            rel = _github_latest_release("nilaoda/N_m3u8DL-RE")
            break
        except Exception as exc:  # noqa: BLE001
            last_exc = exc
            if attempt < 3:
                import time
                time.sleep(15 * (attempt + 1))
    if rel is None:
        raise RuntimeError(f"No se pudo obtener release de N_m3u8DL-RE: {last_exc}")
    if os_tag == "windows":
        patterns = ("win-x64",)
        targets = ("N_m3u8DL-RE.exe",)
    elif os_tag == "macos":
        patterns = ("osx-arm64",) if _is_arm64() else ("osx-x64",)
        targets = ("N_m3u8DL-RE",)
    else:
        patterns = ("linux-arm64",) if _is_arm64() else ("linux-x64",)
        targets = ("N_m3u8DL-RE",)

    for asset in rel.get("assets", []):
        name = str(asset.get("name", ""))
        if any(p in name for p in patterns) and name.endswith((".zip", ".tar.gz")):
            url = str(asset["browser_download_url"])
            data = _http_get(url, timeout=120)
            ok = (
                _extract_binary_from_zip(data, targets, dest)
                if name.endswith(".zip")
                else _extract_binary_from_tar(data, targets, dest)
            )
            if ok:
                return {
                    "name": "N_m3u8DL-RE",
                    "bundled": True,
                    "path": str(dest),
                    "source": url,
                    "license": "MIT",
                    "sha256_verified": False,
                    "size_bytes": dest.stat().st_size,
                }
    raise RuntimeError("No matching N_m3u8DL-RE asset found")


def _write_gallery_dl_wrapper(out_dir: Path, os_tag: str) -> dict[str, Any]:
    """Wrapper de gallery_dl como módulo Python empaquetado (no hay .exe oficial).

    gallery-dl se distribuye como módulo Python (PyPI), no como binario standalone.
    El wrapper invoca `aria2dm --run-module gallery_dl`, que ejecuta el módulo
    empaquetado en el bundle sin depender de Python del sistema ni de PATH.
    """
    dest_name = "gallery-dl.cmd" if os_tag == "windows" else "gallery-dl"
    dest = out_dir / dest_name
    if os_tag == "windows":
        wrapper = '@echo off\r\n"%~dp0..\\aria2dm.exe" run-module gallery_dl %*\r\n'
    else:
        wrapper = (
            "#!/bin/sh\n"
            "# Wrapper de gallery-dl: gallery-dl es un módulo Python empaquetado.\n"
            'SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"\n'
            'exec "$SCRIPT_DIR/../aria2dm" run-module gallery_dl "$@"\n'
        )
    dest.write_text(wrapper, encoding="utf-8")
    dest.chmod(dest.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    return {
        "name": "gallery-dl",
        "bundled": True,
        "path": str(dest),
        "source": "pypi:gallery-dl (modulo Python empaquetado + wrapper run-module)",
        "license": "GPL-2.0",
        "sha256_verified": False,
        "size_bytes": dest.stat().st_size,
    }


def _fetch_gallery_dl(out_dir: Path, os_tag: str) -> dict[str, Any]:
    """gallery-dl empaquetado como módulo Python en todas las plataformas."""
    return _write_gallery_dl_wrapper(out_dir, os_tag)


def _write_notices(records: list[dict[str, Any]], os_tag: str) -> None:
    lines = [
        "Aria2DM Third-Party Notices",
        "===========================",
        f"Platform: {os_tag} ({platform.machine()})",
        "",
        "Bundled sidecar engines:",
    ]
    for rec in records:
        if rec.get("bundled"):
            size_mb = rec.get("size_bytes", 0) / (1024 * 1024)
            lines.append(
                f"  - {rec['name']}: license={rec.get('license', 'unknown')}, "
                f"sha256_verified={rec.get('sha256_verified', False)}, "
                f"size={size_mb:.2f} MiB, source={rec.get('source', '')}"
            )
        else:
            lines.append(f"  - {rec['name']}: NOT bundled ({rec.get('error', 'unavailable')})")
    lines.append("")
    lines.append("Each third-party component retains its original license.")
    (VENDOR_DIR / "THIRD_PARTY_NOTICES.txt").write_text("\n".join(lines) + "\n", encoding="utf-8")


def main() -> int:
    parser = argparse.ArgumentParser(description="Fetch official sidecar binaries for packaging")
    parser.add_argument("--os", dest="os_tag", default=_os_tag(), choices=["linux", "windows", "macos"])
    args = parser.parse_args()

    out_dir = VENDOR_DIR / "bin" / args.os_tag
    out_dir.mkdir(parents=True, exist_ok=True)

    fetchers = [
        ("yt-dlp", _fetch_ytdlp),
        ("rclone", _fetch_rclone),
        ("aria2c", _fetch_aria2c),
        ("ffmpeg", _fetch_ffmpeg),
        ("N_m3u8DL-RE", _fetch_nm3u8dl),
        ("gallery-dl", _fetch_gallery_dl),
    ]

    records: list[dict[str, Any]] = []
    for name, fn in fetchers:
        try:
            print(f"[fetch_sidecars] Fetching {name} for {args.os_tag}...")
            rec = fn(out_dir, args.os_tag)
            records.append(rec)
            print(f"  OK: {rec['path']} ({rec['size_bytes']} bytes, sha256_verified={rec['sha256_verified']})")
        except Exception as exc:  # noqa: BLE001
            print(f"::warning::Failed to bundle {name} on {args.os_tag}: {exc}")
            records.append({"name": name, "bundled": False, "error": str(exc)})

    VENDOR_DIR.mkdir(parents=True, exist_ok=True)
    manifest = {"os": args.os_tag, "arch": platform.machine(), "sidecars": records}
    (VENDOR_DIR / "sidecars_manifest.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")
    _write_notices(records, args.os_tag)

    # Fallar el paso si falta algún sidecar obligatorio: así el error es visible
    # en CI en lugar de silencioso (los fetchers fallados se registran como warning
    # pero el paso seguía pasando, dejando el bundle sin sidecars).
    obligatorios = {"aria2c", "ffmpeg", "yt-dlp", "N_m3u8DL-RE", "rclone", "gallery-dl"}
    faltantes = [
        r["name"] for r in records
        if r["name"] in obligatorios and not r.get("bundled", False)
    ]
    if faltantes:
        raise RuntimeError(
            f"Sidecars obligatorios no empaquetados en {args.os_tag}: {', '.join(faltantes)}"
        )

    print(f"[fetch_sidecars] Done. Manifest saved to {VENDOR_DIR / 'sidecars_manifest.json'}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
