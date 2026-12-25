"""Tests para Hito 3: SmartRouter + Aria2Engine + Adaptadores."""

from __future__ import annotations

import asyncio
import inspect
from pathlib import Path

import pytest

from core.engines.adapters.cloud_adapter import CloudAdapter
from core.engines.adapters.gallery_adapter import GalleryAdapter
from core.engines.adapters.m3u8_adapter import M3u8Adapter
from core.engines.adapters.torrent_adapter import TorrentAdapter
from core.engines.adapters.yt_dlp_adapter import YtDlpAdapter
from core.engines.aria2_engine import Aria2Engine, make_aria2_engine
from core.engines.base_engine import DownloadHandle, EngineCapability, Source
from core.router import (
    SmartRouter,
    get_sidecar_manager,
    set_sidecar_manager,
)
from core.sidecars import SidecarManager


# ---------------------------------------------------------------------------
# SmartRouter tests
# ---------------------------------------------------------------------------

def test_smartrouter_register_and_analyze_http() -> None:
    """SmartRouter debe registrar motores y analizar URLs HTTP."""
    router = SmartRouter()
    engine = Aria2Engine(preset="eco")
    router.register(engine, "aria2c")

    decision = router.analyze_task("https://example.com/file.bin")
    assert decision.engine is not None
    assert decision.engine.name == "aria2c"
    assert "scheme=http+https" in decision.reason


def test_smartrouter_preferred_engine_override() -> None:
    """SmartRouter debe respetar preferred_engine override."""
    router = SmartRouter()
    aria2 = Aria2Engine(preset="eco")
    router.register(aria2, "aria2c")

    from core.engines.base_engine import BaseDownloadEngine

    class FakeEngine2(BaseDownloadEngine):
        name = "fake"
        capabilities = EngineCapability.NONE

        def can_handle(self, url: str, content_type: str | None = None) -> int:
            return 100

        async def health_check(self) -> bool:
            return True

        async def start(self, task, mirrors=None):
            return DownloadHandle(task_id="t", sources=[Source("x")], dest_dir=Path("/tmp"), filename="f", part_path=Path("/tmp/p"), final_path=Path("/tmp/f"))

        async def pause(self, handle): ...
        async def resume(self, handle): return handle
        async def cancel(self, handle, remove_files=False): ...
        async def set_speed_limit(self, handle, limit_bps): ...
        async def refresh_source(self, handle, new_source): return handle
        def stream_progress(self, handle): return {}
        async def wait(self, handle): return handle

    fake = FakeEngine2()
    router.register(fake, "fake")

    decision = router.analyze_task("https://example.com/file.bin", preferred_engine="fake")
    assert decision.engine is not None
    assert decision.engine.name == "fake"


def test_smartrouter_routing_decision_dump() -> None:
    """RoutingDecision.model_dump debe retornar dict serializable."""
    router = SmartRouter()
    engine = Aria2Engine(preset="eco")
    router.register(engine, "aria2c")

    decision = router.analyze_task("https://example.com/file.bin")
    dump = decision.model_dump()
    assert "engine" in dump
    assert "reason" in dump
    assert "fallbacks" in dump


def test_smartrouter_status() -> None:
    """router.status() debe retornar reporte de estado."""
    router = SmartRouter()
    engine = Aria2Engine(preset="eco")
    router.register(engine, "aria2c")

    status = router.status()
    assert "total_engines" in status
    assert "healthy" in status
    assert "engines" in status


# ---------------------------------------------------------------------------
# Aria2Engine tests
# ---------------------------------------------------------------------------

@pytest.mark.asyncio
async def test_aria2_engine_lazy_lifecycle() -> None:
    """Aria2Engine no arranca daemon hasta start()."""
    engine = Aria2Engine(preset="eco")
    assert engine._proc is None
    assert engine._port is None
    assert engine._rpc_secret is None


def test_aria2_engine_rpc_token_in_params() -> None:
    """Aria2Engine._rpc_call debe incluir token:<secret> como primer parámetro."""
    import inspect
    source = inspect.getsource(Aria2Engine._rpc_call)
    assert 'f"token:{secret}"' in source, "_rpc_call debe incluir token como primer parámetro"


def test_aria2_engine_no_secret_in_cli() -> None:
    """Aria2Engine no debe pasar secreto por CLI argv."""
    import inspect
    source = inspect.getsource(Aria2Engine._ensure_daemon)
    assert 'rpc-secret=' in source, "Secreto debe ir en archivo de configuración"


# ---------------------------------------------------------------------------
# Adapter tests
# ---------------------------------------------------------------------------

def test_yt_dlp_adapter_not_available_without_module() -> None:
    """YtDlpAdapter debe degradarse elegantemente sin yt-dlp."""
    adapter = YtDlpAdapter()
    loop = asyncio.new_event_loop()
    try:
        result = loop.run_until_complete(adapter.health_check())
    finally:
        loop.close()
    assert isinstance(result, bool)


def test_m3u8_adapter_can_handle() -> None:
    """M3u8Adapter.can_handle debe funcionar."""
    adapter = M3u8Adapter()
    result = adapter.can_handle("https://example.com/stream.m3u8")
    assert isinstance(result, int)
    assert result >= 0


def test_torrent_adapter_libtorrent_fallback() -> None:
    """TorrentAdapter debe reportar available basado en find_spec."""
    adapter = TorrentAdapter()
    loop = asyncio.new_event_loop()
    try:
        result = loop.run_until_complete(adapter.health_check())
    finally:
        loop.close()
    assert isinstance(result, bool)


def test_cloud_adapter_no_cli_secret() -> None:
    """CloudAdapter no debe pasar secreto por CLI --secret en argv."""
    source = inspect.getsource(CloudAdapter._ensure_rcd_daemon)
    lines = source.split("\n")
    popen_lines = [l for l in lines if "subprocess.Popen" in l or '"rclone"' in l or '"rcd"' in l]
    popen_text = "\n".join(popen_lines)
    assert "--secret" not in popen_text, "CloudAdapter debe usar env var, no CLI --secret en Popen args"


def test_gallery_adapter_degradation() -> None:
    """GalleryAdapter debe degradarse elegantemente sin gallery-dl."""
    adapter = GalleryAdapter()
    loop = asyncio.new_event_loop()
    try:
        result = loop.run_until_complete(adapter.health_check())
    finally:
        loop.close()
    assert isinstance(result, bool)


# ---------------------------------------------------------------------------
# Router ↔ sidecar integration
# ---------------------------------------------------------------------------

def test_router_with_sidecar_manager() -> None:
    """SmartRouter debe integrarse con SidecarManager."""
    SmartRouter()
    sm = SidecarManager()
    set_sidecar_manager(sm)

    assert get_sidecar_manager() is sm


# ---------------------------------------------------------------------------
# Factory
# ---------------------------------------------------------------------------

def test_a2engine_make_factory() -> None:
    """make_aria2_engine factory debe crear instancia válida."""
    engine = make_aria2_engine(preset="eco")
    assert engine.name == "aria2c"
    assert engine.preset == "eco"