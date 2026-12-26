"""Detección de hardware y auto-tuning de presets para Aria2DM.

100% stdlib, multiplataforma (Linux, Windows, macOS). Cero dependencias nuevas.

Detecta:
- RAM total del equipo.
- Si el dispositivo de destino del almacenamiento es HDD mecánico o SSD/NVMe.

Provee un preset recomendado (`eco`, `balanced`, `turbo`) que puede ser
sobrescrito por el usuario en Ajustes. Siempre editable/overrideable.
"""
from __future__ import annotations

import ctypes
import platform
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path


@dataclass(frozen=True)
class HardwareProfile:
    """Perfil de hardware detectado."""

    total_ram_gb: float
    is_rotational: bool | None  # None = no se pudo determinar (VM, red, etc.)
    os_name: str
    arch: str
    recommended_preset: str
    reasons: list[str]


def detect_total_ram_gb() -> float:
    """Detecta la RAM total del equipo usando solo stdlib.

    - Linux: /proc/meminfo (MemTotal).
    - Windows: GlobalMemoryStatusEx vía ctypes.
    - macOS: sysctl hw.memsize.
    """
    sysname = platform.system()
    try:
        if sysname == "Linux":
            meminfo = Path("/proc/meminfo")
            if meminfo.is_file():
                for line in meminfo.read_text(encoding="utf-8", errors="ignore").splitlines():
                    if line.startswith("MemTotal:"):
                        # MemTotal:        2048124 kB
                        parts = line.split()
                        if len(parts) >= 2:
                            kib = int(parts[1])
                            return kib / (1024 * 1024)
        elif sysname == "Windows":
            windll = getattr(ctypes, "windll", None)
            if windll is not None:

                class _MemStatus(ctypes.Structure):
                    _fields_ = [
                        ("dwLength", ctypes.c_ulong),
                        ("dwMemoryLoad", ctypes.c_ulong),
                        ("ullTotalPhys", ctypes.c_ulonglong),
                        ("ullAvailPhys", ctypes.c_ulonglong),
                        ("ullTotalPageFile", ctypes.c_ulonglong),
                        ("ullAvailPageFile", ctypes.c_ulonglong),
                        ("ullTotalVirtual", ctypes.c_ulonglong),
                        ("ullAvailVirtual", ctypes.c_ulonglong),
                        ("ullAvailExtendedVirtual", ctypes.c_ulonglong),
                    ]

                stat = _MemStatus()
                stat.dwLength = ctypes.sizeof(_MemStatus)
                if windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(stat)):
                    return float(stat.ullTotalPhys) / (1024**3)
        elif sysname == "Darwin":
            size = _subprocess_check_output(["sysctl", "-n", "hw.memsize"])
            if size is not None:
                return int(size) / (1024**3)
    except (OSError, ValueError, AttributeError, subprocess.SubprocessError):
        pass
    # Fallback conservador: asumir equipo modesto para no sobrecargar RAM.
    return 4.0


def _subprocess_check_output(args: list[str]) -> str | None:
    """Ejecuta un comando y devuelve su stdout, o None si falla."""
    try:
        result = subprocess.run(
            args,
            capture_output=True,
            text=True,
            timeout=5.0,
            check=False,
        )
        if result.returncode == 0:
            return result.stdout.strip()
    except (OSError, subprocess.SubprocessError, ValueError):
        pass
    return None


def _linux_rotational_for_path(dest_dir: Path) -> bool | None:
    """Determina si el dispositivo que alberga `dest_dir` es rotacional (HDD).

    Resuelve el mountpoint y lee /sys/block/<dev>/queue/rotational.
    Retorna None si no se puede determinar.
    """
    try:
        resolved = dest_dir.resolve()
        # Buscar el mountpoint más cercano que exista.
        current: Path | None = resolved if resolved.exists() else resolved.parent
        while current is not None and current != current.parent:
            if current.is_mount():
                break
            current = current.parent
        if current is None or current == current.parent:
            return None

        # /proc/self/mounts para obtener el dispositivo del mountpoint.
        try:
            mounts = Path("/proc/self/mounts").read_text(encoding="utf-8", errors="ignore")
        except OSError:
            return None

        dev_name: str | None = None
        target_mount = str(current)
        for line in mounts.splitlines():
            parts = line.split()
            if len(parts) >= 2 and parts[1] == target_mount:
                dev_name = parts[0]
                break
        if not dev_name or not dev_name.startswith("/dev/"):
            return None

        # /dev/sda1 -> sda; /dev/nvme0n1p1 -> nvme0n1
        base = Path(dev_name).name
        if base.startswith(("dm-", "loop")):
            # Dispositivos mapper/loop: asumir no rotacional por seguridad (SSD/VM).
            return False
        # Quitar sufijos de partición (números finales).
        disk_name = ""
        for ch in base:
            if ch.isdigit():
                break
            disk_name += ch
        if not disk_name:
            return None

        rotational_file = Path("/sys/block") / disk_name / "queue" / "rotational"
        if rotational_file.is_file():
            val = rotational_file.read_text(encoding="utf-8", errors="ignore").strip()
            if val == "1":
                return True
            if val == "0":
                return False
        return None
    except (OSError, ValueError):
        return None


def detect_destination_is_rotational(dest_dir: str | Path | None = None) -> bool | None:
    """Detecta si el destino de almacenamiento es un HDD mecánico.

    - Linux: lee /sys/block/<dev>/queue/rotacional resolviendo el mountpoint.
    - Windows/macOS: None (fallback seguro, no se asume HDD).
    """
    if sys.platform != "linux":
        return None
    if dest_dir is None:
        return None
    return _linux_rotational_for_path(Path(dest_dir))


def recommend_preset(
    total_ram_gb: float | None = None,
    is_rotational: bool | None = None,
    user_override: str | None = None,
) -> tuple[str, list[str]]:
    """Devuelve el preset recomendado y las razones.

    Reglas de auto-tuning:
    - RAM <= 3 GB: eco (buffer 8-16 MiB, pocas conexiones, Lazy Lifecycle agresivo).
    - HDD mecánico: flush secuencial agrupado, max 1-2 descargas simultáneas,
      .nxpart en la misma partición del destino.
    - SSD/NVMe + >= 16 GB RAM: turbo.
    - Lo contrario: balanced.

    `user_override` gana siempre si es un preset válido.
    """
    if total_ram_gb is None:
        total_ram_gb = detect_total_ram_gb()

    reasons: list[str] = []

    if user_override in ("eco", "balanced", "turbo"):
        return user_override, [f"user override: {user_override}"]

    preset = "balanced"
    reasons.append(f"RAM total detectada: {total_ram_gb:.1f} GB")

    if total_ram_gb <= 3.0:
        preset = "eco"
        reasons.append("RAM <= 3 GB -> preset eco (buffer 8-16 MiB, Lazy Lifecycle agresivo)")
    elif total_ram_gb >= 16.0 and not is_rotational:
        preset = "turbo"
        reasons.append("RAM >= 16 GB y disco no rotacional -> preset turbo")

    if is_rotational is True:
        reasons.append("HDD mecánico detectado -> flush secuencial agrupado, max 1-2 descargas, .nxpart misma partición")
    elif is_rotational is False:
        reasons.append("Disco SSD/NVMe detectado -> concurrencia estándar")
    else:
        reasons.append("tipo de disco indeterminado -> comportamiento por defecto")

    return preset, reasons


def detect_hardware(dest_dir: str | Path | None = None) -> HardwareProfile:
    """Ejecuta la detección completa de hardware y devuelve el perfil."""
    ram = detect_total_ram_gb()
    rotational = detect_destination_is_rotational(dest_dir)
    preset, reasons = recommend_preset(ram, rotational)
    return HardwareProfile(
        total_ram_gb=ram,
        is_rotational=rotational,
        os_name=platform.system(),
        arch=platform.machine(),
        recommended_preset=preset,
        reasons=reasons,
    )


def buffer_size_for_preset(preset: str) -> int:
    """Tamaño de buffer global de escritura en disco por preset (bytes)."""
    return {
        "eco": 8 * 1024 * 1024,  # 8 MiB
        "balanced": 64 * 1024 * 1024,  # 64 MiB
        "turbo": 256 * 1024 * 1024,  # 256 MiB
    }.get(preset, 64 * 1024 * 1024)


def max_concurrent_downloads_for_preset(
    preset: str,
    is_rotational: bool | None = None,
) -> int:
    """Máximo de descargas simultáneas recomendado por preset y tipo de disco."""
    if preset == "eco":
        return 1
    if preset == "turbo":
        return 8
    # balanced
    if is_rotational is True:
        return 2
    return 4


__all__ = [
    "HardwareProfile",
    "buffer_size_for_preset",
    "detect_destination_is_rotational",
    "detect_hardware",
    "detect_total_ram_gb",
    "max_concurrent_downloads_for_preset",
    "recommend_preset",
]
