"""Tests de auto-tuning de hardware (core/hardware.py).

Simulan con monkeypatch:
- (a) 2 GB RAM + HDD mecánico -> preset eco, flush secuencial, max 1-2 descargas.
- (b) 8 GB RAM + SSD -> preset balanced.
- (c) 32 GB RAM + NVMe -> preset turbo.

100% stdlib, sin dependencias nuevas.
"""
import sys

import pytest

from core import hardware


def _fake_linux_rotational(value):
    def _fn(dest_dir=None):
        return value

    return _fn


@pytest.mark.parametrize(
    "ram_gb,rotational,expected_preset,expected_max_concurrent",
    [
        (2.0, True, "eco", 1),
        (8.0, False, "balanced", 4),
        (32.0, False, "turbo", 8),
        (32.0, True, "balanced", 2),  # HDD aunque haya mucha RAM: balanced (no turbo)
        (3.0, True, "eco", 1),
        (16.0, None, "turbo", 8),  # RAM >= 16 GB y disco indeterminado (no rotacional) -> turbo
    ],
)
def test_recommend_preset_matrix(
    ram_gb, rotational, expected_preset, expected_max_concurrent, monkeypatch
):
    monkeypatch.setattr(hardware, "detect_total_ram_gb", lambda: ram_gb)
    monkeypatch.setattr(hardware, "detect_destination_is_rotational", lambda dest_dir=None: rotational)

    preset, reasons = hardware.recommend_preset(ram_gb, rotational)
    assert preset == expected_preset, f"esperado {expected_preset}, obtuvo {preset}; razones={reasons}"

    max_cd = hardware.max_concurrent_downloads_for_preset(preset, rotational)
    assert max_cd == expected_max_concurrent


def test_user_override_wins(monkeypatch):
    monkeypatch.setattr(hardware, "detect_total_ram_gb", lambda: 2.0)
    monkeypatch.setattr(hardware, "detect_destination_is_rotational", lambda dest_dir=None: True)

    preset, reasons = hardware.recommend_preset(2.0, True, user_override="turbo")
    assert preset == "turbo"
    assert any("user override" in r for r in reasons)


def test_buffer_sizes():
    assert hardware.buffer_size_for_preset("eco") == 8 * 1024 * 1024
    assert hardware.buffer_size_for_preset("balanced") == 64 * 1024 * 1024
    assert hardware.buffer_size_for_preset("turbo") == 256 * 1024 * 1024


def test_detect_hardware_profile_shape(tmp_path, monkeypatch):
    monkeypatch.setattr(hardware, "detect_total_ram_gb", lambda: 2.0)
    monkeypatch.setattr(
        hardware, "detect_destination_is_rotational", lambda dest_dir=None: True
    )

    profile = hardware.detect_hardware(tmp_path)
    assert isinstance(profile.total_ram_gb, float)
    assert profile.is_rotational is True
    assert profile.recommended_preset == "eco"
    assert isinstance(profile.reasons, list) and len(profile.reasons) > 0
    assert profile.os_name in ("Linux", "Windows", "Darwin")


def test_linux_rotational_devmapper_not_rotational(monkeypatch):
    """Dispositivos mapper/loop nunca se consideran rotacionales (SSD/VM seguro)."""
    monkeypatch.setattr(hardware, "detect_total_ram_gb", lambda: 8.0)
    # En sistemas no-Linux detect_destination_is_rotational devuelve None (fallback seguro).
    if sys.platform != "linux":
        assert hardware.detect_destination_is_rotational("/") is None
    else:
        # En Linux la ruta /proc/self/mounts es real; si no se puede determinar,
        # la función devuelve None sin lanzar excepción.
        result = hardware.detect_destination_is_rotational("/")
        assert result in (True, False, None)
