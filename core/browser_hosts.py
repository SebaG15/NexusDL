"""Detección de navegadores y registro de Native Messaging Hosts para Aria2DM."""
from __future__ import annotations

import json
import os
import shutil
import sys
from pathlib import Path
from typing import Any

NATIVE_HOST_NAME = "com.aria2dm.bridge"
# ID fijo derivado de la clave pública RSA de `extension/manifest.chromium.json`.
# Al cargar la extensión descomprimida, Chrome/Brave/Edge/Opera/Vivaldi usan
# siempre este mismo ID. La clave privada (.pem) nunca se guarda en el repo.
DEFAULT_CHROMIUM_EXT_ID = "mfkkeoegfmljkgjdmcfgalogffadmheo"
# Debe coincidir con `browser_specific_settings.gecko.id` de manifest.firefox.json.
DEFAULT_FIREFOX_EXT_ID = "aria2dm@nexusdl.local"


def _detect_bridge_executable() -> str:
    """Localiza el ejecutable aria2dm-bridge instalado o empaquetado."""
    if getattr(sys, "frozen", False):
        exe_dir = Path(sys.executable).resolve().parent
        # Preferir el wrapper real del puente (incluye .cmd en Windows y .exe).
        for name in ("aria2dm-bridge", "aria2dm-bridge.cmd", "aria2dm-bridge.exe", "aria2dm.exe", "aria2dm"):
            candidate = exe_dir / name
            if candidate.is_file():
                return str(candidate)
    # Instalación .deb: /opt/aria2dm/aria2dm-bridge (ruta absoluta real incluso si
    # el PATH no incluye /opt/aria2dm).
    for installed in (Path("/opt/aria2dm/aria2dm-bridge"), Path("/usr/bin/aria2dm-bridge")):
        if installed.is_file():
            return str(installed)
    which_bridge = shutil.which("aria2dm-bridge")
    if which_bridge:
        return which_bridge
    return str(Path(__file__).resolve().parent.parent / "browser_bridge.py")


def get_extension_dir() -> Path | None:
    """Localiza la carpeta browser-extension/ empaquetada o de desarrollo."""
    candidates: list[Path] = []
    meipass = getattr(sys, "_MEIPASS", None)
    if meipass:
        candidates.append(Path(meipass) / "browser-extension")
    exe_dir = Path(sys.executable).resolve().parent
    candidates.append(exe_dir / "browser-extension")
    repo_root = Path(__file__).resolve().parent.parent
    candidates.append(repo_root / "packaging" / "vendor" / "browser-extension")
    candidates.append(repo_root / "extension" / "dist")
    for c in candidates:
        if c.is_dir():
            return c
    return None


def _browser_manifest_targets(home: Path | None = None) -> list[dict[str, Any]]:
    """Lista los directorios NativeMessagingHosts para navegadores soportados."""
    base_home = home or Path.home()
    if sys.platform == "darwin":
        app_support = base_home / "Library" / "Application Support"
        return [
            {"browser": "chrome", "family": "chromium", "dir": app_support / "Google/Chrome/NativeMessagingHosts"},
            {"browser": "chromium", "family": "chromium", "dir": app_support / "Chromium/NativeMessagingHosts"},
            {"browser": "brave", "family": "chromium", "dir": app_support / "BraveSoftware/Brave-Browser/NativeMessagingHosts"},
            {"browser": "edge", "family": "chromium", "dir": app_support / "Microsoft Edge/NativeMessagingHosts"},
            {"browser": "vivaldi", "family": "chromium", "dir": app_support / "Vivaldi/NativeMessagingHosts"},
            {"browser": "opera", "family": "chromium", "dir": app_support / "com.operasoftware.Opera/NativeMessagingHosts"},
            {"browser": "firefox", "family": "firefox", "dir": app_support / "Mozilla/NativeMessagingHosts"},
            {"browser": "librewolf", "family": "firefox", "dir": app_support / "LibreWolf/NativeMessagingHosts"},
            {"browser": "waterfox", "family": "firefox", "dir": app_support / "Waterfox/NativeMessagingHosts"},
            {"browser": "floorp", "family": "firefox", "dir": app_support / "Floorp/NativeMessagingHosts"},
            {"browser": "zen", "family": "firefox", "dir": app_support / "Zen/NativeMessagingHosts"},
        ]

    if sys.platform == "win32":
        local = Path(os.environ.get("LOCALAPPDATA", str(base_home / "AppData/Local")))
        host_dir = local / "Aria2DM" / "native-hosts"
        return [
            {"browser": "chrome", "family": "chromium", "dir": host_dir},
            {"browser": "brave", "family": "chromium", "dir": host_dir},
            {"browser": "edge", "family": "chromium", "dir": host_dir},
            {"browser": "vivaldi", "family": "chromium", "dir": host_dir},
            {"browser": "opera", "family": "chromium", "dir": host_dir},
            {"browser": "firefox", "family": "firefox", "dir": host_dir},
        ]

    cfg = base_home / ".config"
    return [
        {"browser": "chrome", "family": "chromium", "dir": cfg / "google-chrome/NativeMessagingHosts"},
        {"browser": "chromium", "family": "chromium", "dir": cfg / "chromium/NativeMessagingHosts"},
        {"browser": "brave", "family": "chromium", "dir": cfg / "BraveSoftware/Brave-Browser/NativeMessagingHosts"},
        {"browser": "edge", "family": "chromium", "dir": cfg / "microsoft-edge/NativeMessagingHosts"},
        {"browser": "vivaldi", "family": "chromium", "dir": cfg / "vivaldi/NativeMessagingHosts"},
        {"browser": "opera", "family": "chromium", "dir": cfg / "opera/NativeMessagingHosts"},
        {"browser": "firefox", "family": "firefox", "dir": base_home / ".mozilla/native-messaging-hosts"},
        {"browser": "librewolf", "family": "firefox", "dir": base_home / ".librewolf/native-messaging-hosts"},
        {"browser": "waterfox", "family": "firefox", "dir": base_home / ".waterfox/native-messaging-hosts"},
        {"browser": "floorp", "family": "firefox", "dir": base_home / ".floorp/native-messaging-hosts"},
        {"browser": "zen", "family": "firefox", "dir": base_home / ".zen/native-messaging-hosts"},
    ]


def detect_installed_browsers(home: Path | None = None) -> list[dict[str, Any]]:
    """Detecta navegadores instalados comprobando su carpeta de perfil padre o ejecutable."""
    detected: list[dict[str, Any]] = []
    for target in _browser_manifest_targets(home=home):
        profile_root = Path(target["dir"]).parent
        installed = profile_root.is_dir() or (shutil.which(target["browser"]) is not None)
        detected.append(
            {
                "browser": target["browser"],
                "family": target["family"],
                "manifest_dir": str(target["dir"]),
                "installed": installed,
            }
        )
    return detected


def build_host_manifest(
    family: str,
    bridge_path: str,
    chromium_id: str | None = None,
    firefox_id: str | None = None,
) -> dict[str, Any]:
    """Construye el JSON oficial de Native Messaging Host."""
    manifest: dict[str, Any] = {
        "name": NATIVE_HOST_NAME,
        "description": "Aria2DM Universal Native Messaging Bridge",
        "path": bridge_path,
        "type": "stdio",
    }
    if family == "firefox":
        manifest["allowed_extensions"] = [firefox_id or DEFAULT_FIREFOX_EXT_ID]
    else:
        ext_id = chromium_id or DEFAULT_CHROMIUM_EXT_ID
        manifest["allowed_origins"] = [f"chrome-extension://{ext_id}/"]
    return manifest


def _register_windows_registry(family: str, manifest_path: Path) -> None:
    if sys.platform != "win32":
        return
    try:
        import winreg
    except ImportError:
        return
    keys = (
        [rf"Software\Mozilla\NativeMessagingHosts\{NATIVE_HOST_NAME}"]
        if family == "firefox"
        else [
            rf"Software\Google\Chrome\NativeMessagingHosts\{NATIVE_HOST_NAME}",
            rf"Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\{NATIVE_HOST_NAME}",
            rf"Software\Microsoft\Edge\NativeMessagingHosts\{NATIVE_HOST_NAME}",
            rf"Software\Vivaldi\NativeMessagingHosts\{NATIVE_HOST_NAME}",
        ]
    )
    for key_path in keys:
        try:
            with winreg.CreateKey(winreg.HKEY_CURRENT_USER, key_path) as key:
                winreg.SetValueEx(key, "", 0, winreg.REG_SZ, str(manifest_path))
        except OSError:
            pass


def install_browser_hosts(
    *,
    dry_run: bool = False,
    chromium_id: str | None = None,
    home: Path | None = None,
    only_installed: bool = False,
) -> dict[str, Any]:
    """Instala manifests Native Messaging para navegadores soportados."""
    bridge_path = _detect_bridge_executable()
    written: list[str] = []
    skipped: list[str] = []

    for target in _browser_manifest_targets(home=home):
        manifest_dir = Path(target["dir"])
        profile_root = manifest_dir.parent
        if only_installed and sys.platform != "win32" and not profile_root.is_dir():
            skipped.append(target["browser"])
            continue
        suffix = f".{target['family']}.json" if sys.platform == "win32" else ".json"
        manifest_file = manifest_dir / f"{NATIVE_HOST_NAME}{suffix}"
        if not dry_run:
            manifest_dir.mkdir(parents=True, exist_ok=True)
            manifest = build_host_manifest(target["family"], bridge_path, chromium_id=chromium_id)
            manifest_file.write_text(json.dumps(manifest, indent=2), encoding="utf-8")
            if sys.platform == "win32":
                _register_windows_registry(target["family"], manifest_file)
        written.append(str(manifest_file))

    return {
        "host_name": NATIVE_HOST_NAME,
        "bridge_path": bridge_path,
        "dry_run": dry_run,
        "written": written,
        "skipped": skipped,
    }


def uninstall_browser_hosts(*, dry_run: bool = False, home: Path | None = None) -> dict[str, Any]:
    """Elimina los manifests Native Messaging instalados."""
    removed: list[str] = []
    for target in _browser_manifest_targets(home=home):
        manifest_dir = Path(target["dir"])
        for filename in (
            f"{NATIVE_HOST_NAME}.json",
            f"{NATIVE_HOST_NAME}.chromium.json",
            f"{NATIVE_HOST_NAME}.firefox.json",
        ):
            candidate = manifest_dir / filename
            if candidate.exists():
                if not dry_run:
                    candidate.unlink(missing_ok=True)
                removed.append(str(candidate))
    return {"host_name": NATIVE_HOST_NAME, "dry_run": dry_run, "removed": removed}
