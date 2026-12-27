"""SmartRouter — Motor de enrutamiento inteligente para Aria2DM Hito 3.

Registra motores y adaptadores, analiza esquemas/extensiones/MIME,
propone cadenas de fallback automáticas y retorna RoutingDecision.
"""

from __future__ import annotations

import asyncio
import logging
from collections.abc import Coroutine
from pathlib import Path
from types import MappingProxyType
from typing import Any
from urllib.parse import urlsplit

logger = logging.getLogger(__name__)

from core.engines.base_engine import BaseDownloadEngine
from core.sidecars import SidecarManager


class RoutingDecision:
    """Resultado del análisis del router."""

    __slots__ = ("engine", "fallbacks", "reason")

    def __init__(self, engine: BaseDownloadEngine | None, reason: str, fallbacks: list[str]) -> None:
        self.engine = engine
        self.reason = reason
        self.fallbacks = fallbacks

    def model_dump(self) -> dict[str, Any]:
        return {
            "engine": self.engine.name if self.engine else None,
            "reason": self.reason,
            "fallbacks": self.fallbacks,
        }

    def __repr__(self) -> str:
        return f"RoutingDecision(engine={self.engine.name if self.engine else None}, reason={self.reason!r}, fallbacks={self.fallbacks})"


_ENGINES: dict[str, BaseDownloadEngine] = {}
_ADAPTERS: dict[str, type[BaseDownloadEngine]] = {}
_SIDECAR: SidecarManager | None = None


def register_engine(name: str, engine: BaseDownloadEngine) -> None:
    _ENGINES[name] = engine


def unregister_engine(name: str) -> None:
    _ENGINES.pop(name, None)


def register_adapter(name: str, adapter: type[BaseDownloadEngine]) -> None:
    _ADAPTERS[name] = adapter


def unregister_adapter(name: str) -> None:
    _ADAPTERS.pop(name, None)


def set_sidecar_manager(sm: SidecarManager) -> None:
    global _SIDECAR
    _SIDECAR = sm


def get_sidecar_manager() -> SidecarManager | None:
    return _SIDECAR


_SCHEME_HANDLERS: MappingProxyType[str, list[str]] = MappingProxyType({
    "http": ["http", "https"],
    "https": ["http", "https"],
    "ftp": ["ftp"],
    "ftps": ["ftp"],
    "magnet": ["torrent"],
    "file": ["http"],
})

_MIME_EXT_MAP: MappingProxyType[str, list[str]] = MappingProxyType({
    "application/x-bittorrent": ["torrent"],
    "application/x-bittorrent+magnet": ["magnet"],
    "audio/mp4": ["m3u8", "mpd"],
    "video/mp4": ["m3u8", "mpd"],
    "application/x-mpegurl": ["m3u8"],
    "application/vnd.apple.mpegurl": ["m3u8"],
    "application/dash+xml": ["mpd"],
    "application/mpeg": ["mpd"],
    "application/ogg": ["torrent"],
    "application/rtsp": ["rtsp"],
})


def _guess_from_scheme(url: str) -> list[str]:
    if "://" in url:
        scheme = url.split("://", 1)[0].lower()
    elif ":" in url:
        scheme = url.split(":", 1)[0].lower()
    else:
        scheme = ""
    handlers = _SCHEME_HANDLERS.get(scheme, [])
    normalized = []
    for h in handlers:
        if h == "magnet":
            normalized.append("torrent")
        else:
            normalized.append(h)
    return normalized


def _guess_from_mime(mime_type: str | None) -> list[str]:
    if not mime_type:
        return []
    candidates = _MIME_EXT_MAP.get(mime_type.lower())
    if candidates:
        return candidates
    return []


def _guess_from_path(path: str | Path) -> list[str]:
    stem = Path(path).suffix.lower()
    ext_map: dict[str, list[str]] = {
        ".torrent": ["torrent"],
        ".meta4": ["torrent"],
        ".magnet": ["torrent"],
        ".m3u8": ["m3u8", "ffmpeg"],
        ".mpd": ["mpd"],
        ".mp4": ["m3u8", "ffmpeg"],
        ".webm": ["m3u8", "ffmpeg"],
        ".mkv": ["m3u8", "ffmpeg"],
        ".avi": ["ffmpeg"],
        ".mov": ["ffmpeg"],
    }
    return ext_map.get(stem, [])


def _run_coro_sync(coro: Coroutine[Any, Any, Any]) -> Any | None:
    """Ejecuta una coroutina si no hay un event loop activo; si lo hay, la descarta."""
    try:
        asyncio.get_running_loop()
    except RuntimeError:
        return asyncio.run(coro)
    coro.close()
    return None


class SmartRouter:
    def __init__(self) -> None:
        self._health_check_cache: dict[str, bool] = {}
        self._last_health_check: float = 0.0

    def register(self, engine: BaseDownloadEngine, name: str | None = None) -> str:
        eng_name = name or engine.name
        register_engine(eng_name, engine)
        try:
            result = _run_coro_sync(engine.health_check())
            is_healthy = bool(result) if result is not None else False
        except Exception as exc:  # noqa: BLE001 -- health check debe capturar cualquier excepción para no romper el enrutamiento
            logger.warning("Health check falló para %s: %s", eng_name, exc)
            is_healthy = False
        self._health_check_cache[eng_name] = is_healthy
        return eng_name

    def unregister(self, name: str) -> None:
        unregister_engine(name)
        self._health_check_cache.pop(name, None)

    def analyze_task(
        self,
        url: str,
        *,
        preferred_engine: str | None = None,
        mime_type: str | None = None,
        sidecar: bool = False,
    ) -> RoutingDecision:
        if preferred_engine and preferred_engine in _ENGINES:
            eng = _ENGINES[preferred_engine]
            healthy = self._health_check_cache.get(preferred_engine, False)
            if not healthy:
                try:
                    result = _run_coro_sync(eng.health_check())
                    if result is not None:
                        self._health_check_cache[preferred_engine] = bool(result)
                except Exception as exc:  # noqa: BLE001 -- health check debe capturar cualquier excepción para no romper el enrutamiento
                    logger.warning("Re-check health falló para %s: %s", preferred_engine, exc)
            return RoutingDecision(
                engine=eng,
                reason=f"override: {preferred_engine}",
                fallbacks=[n for n in _ENGINES if n != preferred_engine],
            )

        scheme_candidates = _guess_from_scheme(url)
        mime_candidates = _guess_from_mime(mime_type) if mime_type else []
        path_candidates = _guess_from_path(urlsplit(url).path) if "://" in url else []

        candidates: list[str] = []
        for s in scheme_candidates:
            if s not in candidates:
                candidates.append(s)
        for p in path_candidates:
            if p not in candidates:
                candidates.append(p)
        for m in mime_candidates:
            if m not in candidates:
                candidates.append(m)
        candidates.extend(["aria2c", "httpx"])

        selected: str | None = None
        reason_parts: list[str] = []

        for cand in candidates:
            if cand in _ENGINES:
                selected = cand
                break

        if selected is None:
            if "aria2c" not in _ENGINES:
                from core.engines.aria2_engine import Aria2Engine
                aria2 = Aria2Engine(preset="eco")
                selected = self.register(aria2, "aria2c")
            selected = "aria2c"
            reason_parts.append("default-http")

        if scheme_candidates:
            reason_parts.append(f"scheme={'+'.join(scheme_candidates)}")
        if path_candidates:
            reason_parts.append(f"path={'+'.join(path_candidates)}")
        if mime_candidates:
            reason_parts.append(f"mime={'+'.join(mime_candidates)}")

        reason = "SmartRouter: " + "+".join(reason_parts) if reason_parts else "SmartRouter default"

        eng_sel: BaseDownloadEngine | None = _ENGINES.get(selected)
        if eng_sel is not None:
            healthy = self._health_check_cache.get(selected, False)
            if not healthy:
                try:
                    result = _run_coro_sync(eng_sel.health_check())
                    if result is not None:
                        self._health_check_cache[selected] = bool(result)
                except Exception as exc:  # noqa: BLE001 -- health check debe capturar cualquier excepción para no romper el enrutamiento
                    logger.warning("Health check falló para %s: %s", selected, exc)
                    self._health_check_cache[selected] = False

        fallbacks = [n for n in _ENGINES if n != selected] if selected else list(_ENGINES.keys())

        return RoutingDecision(
            engine=_ENGINES[selected],
            reason=reason,
            fallbacks=fallbacks,
        )

    async def health_check_all(self) -> dict[str, bool]:
        results: dict[str, bool] = {}
        for name, engine in _ENGINES.items():
            try:
                is_healthy = await engine.health_check()
                results[name] = is_healthy
                self._health_check_cache[name] = is_healthy
            except Exception as exc:  # noqa: BLE001 -- health check debe capturar cualquier excepción para no romper el enrutamiento
                logger.warning("Health check falló para %s: %s", name, exc)
                results[name] = False
                self._health_check_cache[name] = False
        return results

    def decide_with_fallbacks(self, url: str, **kwargs: Any) -> RoutingDecision:
        initial = self.analyze_task(url, **kwargs)
        if initial.engine is None:
            return RoutingDecision(engine=None, reason="no engines registered", fallbacks=[])

        eng = initial.engine
        eng_name = eng.name
        healthy = self._health_check_cache.get(eng_name, True)

        if not healthy:
            try:
                result = _run_coro_sync(eng.health_check())
                if result is not None:
                    healthy = bool(result)
                self._health_check_cache[eng_name] = healthy
            except Exception as exc:  # noqa: BLE001 -- health check debe capturar cualquier excepción para no romper el enrutamiento
                logger.warning("Health check fallback falló para %s: %s", eng_name, exc)
                self._health_check_cache[eng_name] = False

        if not self._health_check_cache.get(eng_name, False):
            fallbacks = [n for n in _ENGINES if n != eng_name]
            if fallbacks:
                return self.decide_with_fallbacks(url, **kwargs)
            return RoutingDecision(
                engine=eng,
                reason=f"{eng_name} unhealthy, no fallbacks available",
                fallbacks=[],
            )

        return initial

    def status(self) -> dict[str, Any]:
        healthy_count = sum(1 for v in self._health_check_cache.values() if v)
        total = len(self._health_check_cache)
        return {
            "total_engines": total,
            "healthy": healthy_count,
            "engines": {
                name: {
                    "healthy": self._health_check_cache.get(name, False),
                    "capabilities": str(_ENGINES[name].capabilities),
                }
                for name in _ENGINES
            },
            "adapters": list(_ADAPTERS.keys()),
        }


_default_router: SmartRouter | None = None


def get_default_router() -> SmartRouter:
    global _default_router
    if _default_router is None:
        _default_router = SmartRouter()
    return _default_router


def reset_default_router() -> None:
    global _default_router
    _default_router = None