"""Interfaz común de motores de descarga y jerarquía de errores."""
from __future__ import annotations

import asyncio
from abc import ABC, abstractmethod
from collections.abc import AsyncIterator
from dataclasses import dataclass, field
from enum import Flag, auto
from pathlib import Path
from typing import Any

from schemas.models import TaskStatus


class EngineCapability(Flag):
    NONE = 0
    HTTP_SEGMENTED = auto()
    DYNAMIC_SPLIT = auto()
    RESUME = auto()
    REFRESH_URL = auto()
    MIRROR_RACING = auto()
    HLS_DASH = auto()
    SITE_EXTRACTOR = auto()
    TORRENT = auto()
    CLOUD_REMOTE = auto()
    GALLERY = auto()
    SPEED_LIMIT = auto()


class EngineError(Exception):
    """Error base de un motor de descarga."""


class ExpiredLinkError(EngineError):
    """El enlace expiró (401/403/410)."""


class RangeNotSupportedError(EngineError):
    """El servidor no soporta peticiones por rangos."""


class IntegrityMismatchError(EngineError):
    """El recurso remoto cambió o el hash no coincide."""


class ResourceChangedError(IntegrityMismatchError):
    """El servidor devolvió 200/cambio de recurso al reanudar; requiere reinicio limpio."""


class DiskSpaceError(EngineError):
    """No hay espacio suficiente en disco."""


class TransientNetworkError(EngineError):
    """Error de red transitorio (429/503, timeouts, stalls)."""

    def __init__(
        self,
        message: str,
        retry_after: float | None = None,
        status_code: int | None = None,
    ) -> None:
        super().__init__(message)
        self.retry_after = retry_after
        self.status_code = status_code


@dataclass
class Source:
    url: str
    headers: dict[str, str] = field(default_factory=dict)


@dataclass
class DownloadHandle:
    task_id: str
    sources: list[Source]
    dest_dir: Path
    filename: str
    part_path: Path
    final_path: Path
    status: TaskStatus = "pending"
    total_bytes: int = 0
    downloaded_bytes: int = 0
    etag: str | None = None
    last_modified: str | None = None
    content_type: str | None = None
    accept_ranges: bool = True
    segments: list[Any] = field(default_factory=list)
    mirrors: list[Any] = field(default_factory=list)
    expected_hash: str | None = None
    hash_algorithm: str | None = None
    computed_hash: str | None = None
    error: str | None = None
    pause_requested: bool = False
    cancel_requested: bool = False
    speed_bps: float = 0.0
    single_stream: bool = False
    exception: BaseException | None = None
    runner: asyncio.Task[None] | None = None
    stop_event: asyncio.Event = field(default_factory=asyncio.Event)
    limit_history: list[int] = field(default_factory=list)
    _aria2_gid: str | None = None
    task: Any | None = None


class BaseDownloadEngine(ABC):
    name: str = "base"
    capabilities: EngineCapability = EngineCapability.NONE

    @abstractmethod
    async def health_check(self) -> bool: ...

    @abstractmethod
    def can_handle(self, url: str, content_type: str | None = None) -> int: ...

    @abstractmethod
    async def start(self, task: Any, mirrors: list[str] | None = None) -> DownloadHandle: ...

    @abstractmethod
    async def pause(self, handle: DownloadHandle) -> None: ...

    @abstractmethod
    async def resume(self, handle: DownloadHandle) -> DownloadHandle: ...

    @abstractmethod
    async def cancel(self, handle: DownloadHandle, remove_files: bool = False) -> None: ...

    @abstractmethod
    async def set_speed_limit(self, handle: DownloadHandle, limit_bps: int) -> None: ...

    @abstractmethod
    async def refresh_source(self, handle: DownloadHandle, new_source: Source | str) -> DownloadHandle: ...

    @abstractmethod
    def stream_progress(self, handle: DownloadHandle) -> AsyncIterator[dict[str, Any]]: ...