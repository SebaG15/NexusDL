"""SmartRouter — enrutamiento automático (modo «auto») para Aria2DM.

Clasifica la URL/MIME, hace un probe HTTP ligero (HEAD / GET Range 0-0) cuando
hace falta y propone una cadena de motores con fallbacks. El modo por defecto es
automático: el usuario pega una URL o descarga desde el navegador sin elegir
motor.
"""
from __future__ import annotations

import asyncio
import logging
import re
import ssl
from collections.abc import Coroutine
from dataclasses import dataclass, field
from types import MappingProxyType
from typing import Any
from urllib.parse import urlsplit

import httpx

logger = logging.getLogger(__name__)

from core.engines.base_engine import BaseDownloadEngine
from core.sidecars import SidecarManager

# Mensaje claro para páginas HTML intermedias (no son un archivo directo).
HTML_PAGE_MESSAGE = (
    "Esta URL es una página web HTML, no un archivo directo. "
    "Haz clic en Descargar en tu navegador con la extensión conectada "
    "o pega el enlace directo."
)

# Carpetas de usuario/redirecciones que yt-dlp y gallery-dl saben extraer.
YTDLP_DOMAINS: frozenset[str] = frozenset(
    {
        "youtube.com", "youtu.be", "vimeo.com", "dailymotion.com", "twitch.tv",
        "soundcloud.com", "bandcamp.com", "tiktok.com", "twitter.com", "x.com",
        "instagram.com", "facebook.com", "fb.watch", "reddit.com", "redd.it",
        "bilibili.com", "b23.tv", "nicovideo.jp", "ok.ru", "vk.com", "rumble.com",
        "odysee.com", "streamable.com", "pinterest.com", "imgur.com", "tumblr.com",
        "ted.com", "crunchyroll.com", "spotify.com", "mixcloud.com", "archive.org",
    }
)
GALLERY_DOMAINS: frozenset[str] = frozenset(
    {
        "flickr.com", "deviantart.com", "artstation.com", "pixiv.net",
        "danbooru.donmai.us", "gelbooru.com", "safebooru.org", "konachan.com",
        "yande.re", "newgrounds.com", "hentaifoundry.com", "blogspot.com",
        "kissmanga.com", "mangadex.org", "mangareader.net", "readcomiconline.li",
        "exhentai.org", "e-hentai.org", "nijie.info", "patreon.com", "fanbox.cc",
    }
)
CLOUD_REMOTES: frozenset[str] = frozenset(
    {
        "gdrive", "s3", "mega", "webdav", "onedrive", "dropbox", "box", "b2",
        "gcs", "azure", "azureblob", "swift", "sharepoint", "yandex", "pcloud",
        "jottacloud", "seafile", "koofr", "opendrive", "sugarfile", "drive",
        "googlephotos", "iclouddrive", "premiumizeme", "putio", "uptobox",
    }
)
CLOUD_SCHEMES: frozenset[str] = frozenset({"rclone", "gdrive", "s3", "mega", "webdav", "onedrive", "dropbox"})

_HLS_DASH_MIMES: frozenset[str] = frozenset(
    {
        "application/x-mpegurl",
        "application/vnd.apple.mpegurl",
        "audio/mpegurl",
        "application/dash+xml",
        "application/mpeg",
    }
)

# Nombres canónicos de motor y etiquetas visibles en la UI.
ENGINE_LABELS: MappingProxyType[str, str] = MappingProxyType(
    {
        "native_http": "Motor Nativo (work-stealing)",
        "aria2c": "aria2c",
        "torrent": "libtorrent",
        "cloud": "rclone",
        "m3u8": "N_m3u8DL-RE (+FFmpeg)",
        "yt_dlp": "yt-dlp",
        "gallery": "gallery-dl",
    }
)

# Alias aceptados (override manual, nombres antiguos de motores registrados).
_ALIASES: MappingProxyType[str, str] = MappingProxyType(
    {
        "native": "native_http",
        "native_http": "native_http",
        "nativehttp": "native_http",
        "http": "native_http",
        "httpx": "native_http",
        "aria2": "aria2c",
        "aria2c": "aria2c",
        "libtorrent": "torrent",
        "torrent": "torrent",
        "rclone": "cloud",
        "cloud": "cloud",
        "n_m3u8dl-re": "m3u8",
        "nm3u8dl-re": "m3u8",
        "m3u8": "m3u8",
        "yt-dlp": "yt_dlp",
        "yt_dlp": "yt_dlp",
        "youtube-dl": "yt_dlp",
        "gallery-dl": "gallery",
        "gallery": "gallery",
    }
)


def canonical_engine(name: str | None) -> str | None:
    """Traduce alias/nombre visible a nombre canónico de motor."""
    if not name:
        return None
    key = name.strip().lower()
    if key in _ALIASES:
        return _ALIASES[key]
    if key in ENGINE_LABELS:
        return key
    return None


def engine_label(name: str | None) -> str:
    """Etiqueta legible de un motor (para la UI y la cadena de la tarea)."""
    if not name:
        return "Automático"
    canon = canonical_engine(name) or name
    return ENGINE_LABELS.get(canon, name)


@dataclass
class ProbeInfo:
    """Resultado del probe HTTP ligero (HEAD / GET Range 0-0)."""

    reachable: bool = False
    status: int | None = None
    content_type: str | None = None
    accept_ranges: bool = False
    total_size: int = 0
    final_url: str = ""
    error_kind: str | None = None  # forbidden | tls | network | http
    error: str | None = None

    @property
    def is_html(self) -> bool:
        return bool(self.content_type and self.content_type.split(";")[0].strip().lower() == "text/html")


@dataclass
class _Classification:
    primary: str | None
    fallbacks: list[str] = field(default_factory=list)
    reason: str = ""
    needs_probe: bool = False
    extractor: str | None = None


class RoutingDecision:
    """Resultado del análisis del router."""

    __slots__ = ("chain", "engine", "error", "extractor", "fallbacks", "label", "reason", "transport")

    def __init__(
        self,
        engine: BaseDownloadEngine | None,
        reason: str,
        fallbacks: list[str],
        *,
        label: str | None = None,
        chain: list[str] | None = None,
        transport: str | None = None,
        error: str | None = None,
        extractor: str | None = None,
    ) -> None:
        self.engine = engine
        self.reason = reason
        self.fallbacks = fallbacks
        self.label = label or (engine_label(engine.name) if engine else "Automático")
        self.chain = chain or []
        self.transport = transport
        self.error = error
        self.extractor = extractor

    def model_dump(self) -> dict[str, Any]:
        return {
            "engine": self.engine.name if self.engine else None,
            "reason": self.reason,
            "fallbacks": self.fallbacks,
            "label": self.label,
            "chain": self.chain,
            "transport": self.transport,
            "error": self.error,
            "extractor": self.extractor,
        }

    def __repr__(self) -> str:
        return (
            f"RoutingDecision(engine={self.engine.name if self.engine else None}, "
            f"reason={self.reason!r}, fallbacks={self.fallbacks}, label={self.label!r})"
        )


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


_SCHEME_HANDLERS: MappingProxyType[str, list[str]] = MappingProxyType(
    {
        "http": ["http", "https"],
        "https": ["http", "https"],
        "ftp": ["aria2c"],
        "ftps": ["aria2c"],
        "sftp": ["aria2c"],
        "magnet": ["torrent"],
        "file": ["native_http"],
    }
)

_MIME_EXT_MAP: MappingProxyType[str, list[str]] = MappingProxyType(
    {
        "application/x-bittorrent": ["torrent"],
        "application/x-bittorrent+magnet": ["torrent"],
        "application/x-mpegurl": ["m3u8"],
        "application/vnd.apple.mpegurl": ["m3u8"],
        "application/dash+xml": ["m3u8"],
        "application/mpeg": ["m3u8"],
        "application/metalink4+xml": ["aria2c"],
        "application/metalink+xml": ["aria2c"],
    }
)

_INFOHASH_RE = re.compile(r"^(?:[0-9a-fA-F]{40}|[A-Z2-7]{32})$")
_TORRENT_EXTENSIONS = {".torrent"}
_METALINK_EXTENSIONS = {".metalink", ".meta4"}
_STREAM_EXTENSIONS = {".m3u8", ".mpd"}
_CLOUD_REMOTE_RE = re.compile(r"^([A-Za-z][A-Za-z0-9_+-]*):(?!//)")


def _host_of(url: str) -> str:
    try:
        return (urlsplit(url).hostname or "").lower()
    except ValueError:
        return ""


def _host_in(host: str, domains: frozenset[str]) -> bool:
    return any(host == d or host.endswith("." + d) for d in domains)


def classify_url(url: str, mime_type: str | None = None) -> _Classification:
    """Clasifica una URL/MIME sin red y devuelve el plan de motores."""
    raw = (url or "").strip()
    if not raw:
        return _Classification(None, [], "URL vacía", extractor=None)

    if _INFOHASH_RE.match(raw):
        return _Classification("torrent", ["aria2c"], "infohash")

    if raw.lower().startswith("magnet:"):
        return _Classification("torrent", ["aria2c"], "scheme=magnet")

    parts = urlsplit(raw)
    scheme = (parts.scheme or "").lower()
    path = parts.path or ""
    suffix = "." + path.rsplit(".", 1)[1].lower() if "." in path.rsplit("/", 1)[-1] else ""
    host = _host_of(raw)

    if scheme == "rclone" or (
        not parts.scheme.startswith("http") and _CLOUD_REMOTE_RE.match(raw) and raw.split(":", 1)[0].lower() in CLOUD_REMOTES
    ):
        return _Classification("cloud", ["aria2c"], f"remote={raw.split(':', 1)[0].lower()}")

    if scheme in ("ftp", "sftp", "ftps"):
        return _Classification("aria2c", ["cloud", "native_http"], f"scheme={scheme}")

    if suffix in _METALINK_EXTENSIONS:
        return _Classification("aria2c", ["cloud", "native_http"], f"path={suffix[1:]}")

    if suffix in _TORRENT_EXTENSIONS:
        return _Classification("torrent", ["aria2c"], f"path={suffix[1:]}")

    mime = (mime_type or "").split(";")[0].strip().lower()
    if suffix in _STREAM_EXTENSIONS or mime in _HLS_DASH_MIMES:
        reason = f"path={suffix[1:]}" if suffix in _STREAM_EXTENSIONS else f"mime={mime}"
        return _Classification("m3u8", ["yt_dlp", "native_http"], reason)

    if scheme in ("http", "https"):
        if _host_in(host, GALLERY_DOMAINS):
            return _Classification("gallery", ["yt_dlp", "native_http", "aria2c"], f"gallery-dl:{host}", extractor="gallery-dl")
        if _host_in(host, YTDLP_DOMAINS):
            return _Classification("yt_dlp", ["m3u8", "native_http", "aria2c"], f"yt-dlp:{host}", extractor="yt-dlp")
        return _Classification(None, ["native_http", "aria2c"], "http-direct", needs_probe=True)

    if scheme == "file":
        return _Classification("native_http", ["aria2c"], "scheme=file")

    mime_candidates = _MIME_EXT_MAP.get(mime, [])
    if mime_candidates:
        return _Classification(mime_candidates[0], ["aria2c"], f"mime={mime}")

    return _Classification("native_http", ["aria2c"], f"scheme={scheme or 'desconocido'}")


def _probe_from_response(resp: httpx.Response) -> ProbeInfo:
    headers = {k.lower(): v for k, v in resp.headers.items()}
    content_type = headers.get("content-type")
    status = int(resp.status_code)
    cr = headers.get("content-range", "")
    total = 0
    match = re.search(r"/(\d+)$", cr.strip())
    if match:
        total = int(match.group(1))
    elif headers.get("content-length", "").isdigit():
        total = int(headers["content-length"])
    accept = status == 206 or "bytes" in headers.get("accept-ranges", "").lower()
    error_kind: str | None = None
    if status in (401, 403, 410):
        error_kind = "forbidden"
    elif status >= 400:
        error_kind = "http"
    return ProbeInfo(
        reachable=status < 500,
        status=status,
        content_type=content_type,
        accept_ranges=accept,
        total_size=total,
        final_url=str(resp.url),
        error_kind=error_kind,
        error=None if error_kind is None else f"HTTP {status}",
    )


def _classify_probe_exception(exc: BaseException) -> ProbeInfo:
    text = str(exc).lower()
    if isinstance(exc, ssl.SSLError) or "certificate" in text or "ssl" in text or "tls" in text:
        return ProbeInfo(error_kind="tls", error=type(exc).__name__)
    return ProbeInfo(error_kind="network", error=type(exc).__name__)


async def probe_http_async(url: str, *, timeout: float = 4.0, headers: dict[str, str] | None = None) -> ProbeInfo:
    """Probe ligero: HEAD y, si hace falta, GET Range bytes=0-0."""
    try:
        async with httpx.AsyncClient(follow_redirects=True, timeout=httpx.Timeout(timeout)) as client:
            hdrs = dict(headers or {})
            try:
                head = await client.head(url, headers=hdrs)
                info = _probe_from_response(head)
            except httpx.HTTPError as exc:
                return _classify_probe_exception(exc)
            # HEAD sin tipo/rangos o no soportado: confirmar con Range 0-0.
            if info.status in (405, 501) or info.content_type is None or not info.accept_ranges:
                get_headers = dict(hdrs)
                get_headers["Range"] = "bytes=0-0"
                try:
                    async with client.stream("GET", url, headers=get_headers) as resp:
                        info = _probe_from_response(resp)
                except httpx.HTTPError as exc:
                    if info.status is None:
                        return _classify_probe_exception(exc)
            return info
    except Exception as exc:  # noqa: BLE001 -- el probe nunca debe tumbar el enrutamiento
        return _classify_probe_exception(exc)


def probe_http_sync(url: str, *, timeout: float = 2.5, headers: dict[str, str] | None = None) -> ProbeInfo:
    """Probe ligero síncrono para la previsualización de la UI (timeout corto)."""
    try:
        with httpx.Client(follow_redirects=True, timeout=httpx.Timeout(timeout)) as client:
            hdrs = dict(headers or {})
            try:
                head = client.head(url, headers=hdrs)
                info = _probe_from_response(head)
            except httpx.HTTPError as exc:
                return _classify_probe_exception(exc)
            if info.status in (405, 501) or info.content_type is None or not info.accept_ranges:
                get_headers = dict(hdrs)
                get_headers["Range"] = "bytes=0-0"
                try:
                    with client.stream("GET", url, headers=get_headers) as resp:
                        info = _probe_from_response(resp)
                except httpx.HTTPError as exc:
                    if info.status is None:
                        return _classify_probe_exception(exc)
            return info
    except Exception as exc:  # noqa: BLE001
        return _classify_probe_exception(exc)


def _run_coro_sync(coro: Coroutine[Any, Any, Any]) -> Any | None:
    """Ejecuta una coroutina si no hay un event loop activo; si lo hay, la descarta."""
    try:
        asyncio.get_running_loop()
    except RuntimeError:
        return asyncio.run(coro)
    coro.close()
    return None


def _resolve_registered(role: str | None) -> str | None:
    """Devuelve el nombre registrado para un rol canónico (o alias)."""
    if not role:
        return None
    canon = canonical_engine(role) or role
    for candidate in (canon, role):
        if candidate in _ENGINES:
            return candidate
    # Compatibilidad: motores registrados con alias (p.ej. "N_m3u8DL-RE").
    for name in _ENGINES:
        if canonical_engine(name) == canon:
            return name
    return None


def _pick_engine_name(role: str | None) -> str | None:
    found = _resolve_registered(role)
    if found:
        return found
    if role == "aria2c":
        return None
    # Si el motor preferente no está registrado, intentar aria2c para HTTP.
    return _resolve_registered("aria2c")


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
        except Exception as exc:  # noqa: BLE001 -- health check debe capturar cualquier excepción
            logger.warning("Health check falló para %s: %s", eng_name, exc)
            is_healthy = False
        self._health_check_cache[eng_name] = is_healthy
        return eng_name

    def register_simple(self, engine: BaseDownloadEngine, name: str | None = None) -> str:
        """Registra un motor sin ejecutar health_check (seguro dentro de un loop)."""
        eng_name = name or engine.name
        register_engine(eng_name, engine)
        return eng_name

    def unregister(self, name: str) -> None:
        unregister_engine(name)
        self._health_check_cache.pop(name, None)

    def _cached_health(self, eng_name: str) -> bool:
        if eng_name in self._health_check_cache:
            return self._health_check_cache[eng_name]
        eng = _ENGINES.get(eng_name)
        if eng is None:
            return False
        try:
            result = _run_coro_sync(eng.health_check())
            healthy = bool(result) if result is not None else True  # loop activo: asumir sano
        except Exception as exc:  # noqa: BLE001
            logger.warning("Health check falló para %s: %s", eng_name, exc)
            healthy = False
        self._health_check_cache[eng_name] = healthy
        return healthy

    def _ensure_aria2c(self) -> str | None:
        if "aria2c" in _ENGINES:
            return "aria2c"
        try:
            from core.engines.aria2_engine import Aria2Engine

            engine = Aria2Engine(preset="eco")
            register_engine("aria2c", engine)
            return "aria2c"
        except Exception as exc:  # noqa: BLE001
            logger.warning("No se pudo registrar aria2c por defecto: %s", exc)
            return None

    def _decision_from(
        self,
        cls: _Classification,
        *,
        probe: ProbeInfo | None,
        preferred_engine: str | None,
    ) -> RoutingDecision:
        if preferred_engine:
            canon = canonical_engine(preferred_engine) or preferred_engine
            eng = _ENGINES.get(preferred_engine) or _ENGINES.get(canon) or _resolve_registered(preferred_engine)
            if isinstance(eng, str):
                eng = _ENGINES.get(eng)
            if eng is not None:
                name = eng.name if eng.name in _ENGINES else canon
                role = canonical_engine(name) or name
                return RoutingDecision(
                    engine=eng,
                    reason=f"override: {preferred_engine}",
                    fallbacks=self._registered_fallbacks(["native_http", "aria2c", "torrent", "cloud", "m3u8", "yt_dlp", "gallery"], exclude=name),
                    label=engine_label(role),
                    chain=[engine_label(role)],
                )

        primary_role = cls.primary
        fallback_roles = list(cls.fallbacks)
        reason = f"Auto: {cls.reason}"
        transport: str | None = None
        error: str | None = None
        extractor = cls.extractor

        if cls.needs_probe:
            if probe is not None:
                if probe.is_html and not extractor:
                    return RoutingDecision(
                        engine=None,
                        reason=f"{reason}+probe=text/html",
                        fallbacks=[],
                        label="Página web HTML (no es archivo directo)",
                        chain=[],
                        error=HTML_PAGE_MESSAGE,
                    )
                if probe.error_kind in ("forbidden", "tls", "network") or (probe.status is not None and probe.status >= 400):
                    reason = f"{reason}+probe={probe.error_kind or probe.status}"
                    try:
                        from core.engines.http_transport import curl_cffi_available

                        cffi_ok = curl_cffi_available()
                    except Exception:  # noqa: BLE001
                        cffi_ok = False
                    if cffi_ok and probe.error_kind != "network":
                        primary_role = "native_http"
                        transport = "curl_cffi"
                        fallback_roles = ["aria2c", "native_http"]
                        reason += "+transporte=curl_cffi"
                    else:
                        primary_role = "aria2c"
                        fallback_roles = ["native_http", "aria2c"]
                        reason += "+fallback=curl_cffi→aria2c"
                elif probe.accept_ranges or (probe.total_size > 0 and probe.accept_ranges):
                    primary_role = "native_http"
                    fallback_roles = ["aria2c"]
                    reason = f"{reason}+probe=ranges-ok"
                else:
                    primary_role = "aria2c"
                    fallback_roles = ["native_http"]
                    reason = f"{reason}+probe=sin-rangos"
            else:
                primary_role = "native_http"
                fallback_roles = ["aria2c"]
                reason = f"{reason}+scheme=http+https"

        selected_name = _pick_engine_name(primary_role)
        if selected_name is None:
            selected_name = self._ensure_aria2c()
        selected_engine = _ENGINES.get(selected_name) if selected_name else None
        if selected_engine is not None and selected_name is not None:
            self._cached_health(selected_name)

        fallback_names = self._registered_fallbacks(fallback_roles, exclude=selected_name)
        chain_labels: list[str] = []
        if primary_role:
            chain_labels.append(engine_label(primary_role))
            for role in fallback_roles:
                label = engine_label(role)
                if label not in chain_labels:
                    chain_labels.append(label)
        label = engine_label(primary_role) if primary_role else (engine_label(selected_engine.name) if selected_engine else "Automático")
        if transport:
            label = f"{label} (transporte {transport})"

        return RoutingDecision(
            engine=selected_engine,
            reason=reason,
            fallbacks=fallback_names,
            label=label,
            chain=chain_labels,
            transport=transport,
            error=error,
            extractor=extractor,
        )

    @staticmethod
    def _registered_fallbacks(roles: list[str], *, exclude: str | None) -> list[str]:
        names: list[str] = []
        for role in roles:
            resolved = _resolve_registered(role)
            if resolved and resolved != exclude and resolved not in names:
                names.append(resolved)
        return names

    def analyze_task(
        self,
        url: str,
        *,
        preferred_engine: str | None = None,
        mime_type: str | None = None,
        sidecar: bool = False,
        probe: ProbeInfo | None = None,
    ) -> RoutingDecision:
        cls = classify_url(url, mime_type)
        return self._decision_from(cls, probe=probe, preferred_engine=preferred_engine)

    async def analyze_task_async(
        self,
        url: str,
        *,
        preferred_engine: str | None = None,
        mime_type: str | None = None,
        probe: bool = True,
        timeout: float = 4.0,
        headers: dict[str, str] | None = None,
    ) -> RoutingDecision:
        cls = classify_url(url, mime_type)
        probe_info: ProbeInfo | None = None
        if cls.needs_probe and probe and not preferred_engine:
            probe_info = await probe_http_async(url, timeout=timeout, headers=headers)
        return self._decision_from(cls, probe=probe_info, preferred_engine=preferred_engine)

    def analyze_url(self, url: str, *, probe: bool = True, timeout: float = 2.5) -> RoutingDecision:
        """Análisis síncrono para la UI (previsualización con probe corto)."""
        cls = classify_url(url)
        probe_info: ProbeInfo | None = None
        if cls.needs_probe and probe:
            probe_info = probe_http_sync(url, timeout=timeout)
        return self._decision_from(cls, probe=probe_info, preferred_engine=None)

    async def health_check_all(self) -> dict[str, bool]:
        results: dict[str, bool] = {}
        for name, engine in _ENGINES.items():
            try:
                is_healthy = await engine.health_check()
                results[name] = is_healthy
                self._health_check_cache[name] = is_healthy
            except Exception as exc:  # noqa: BLE001
                logger.warning("Health check falló para %s: %s", name, exc)
                results[name] = False
                self._health_check_cache[name] = False
        return results

    def decide_with_fallbacks(self, url: str, **kwargs: Any) -> RoutingDecision:
        """Elige el primer motor sano y limita los fallbacks (máx. 2 saltos)."""
        initial = self.analyze_task(url, **kwargs)
        if initial.engine is None:
            return RoutingDecision(
                engine=None,
                reason=initial.reason,
                fallbacks=[],
                label=initial.label,
                chain=initial.chain,
                transport=initial.transport,
                error=initial.error,
                extractor=initial.extractor,
            )

        ordered: list[str] = []
        first_name = initial.engine.name
        # Nombre real registrado (puede diferir de engine.name si se registró con alias).
        for reg_name, eng in _ENGINES.items():
            if eng is initial.engine:
                first_name = reg_name
                break
        ordered.append(first_name)
        for name in initial.fallbacks:
            if name not in ordered:
                ordered.append(name)
        ordered = ordered[:3]  # primario + máx. 2 saltos

        for name in ordered:
            candidate = _ENGINES.get(name)
            if candidate is None:
                continue
            if self._cached_health(name):
                chain = [engine_label(canonical_engine(n) or n) for n in ordered]
                return RoutingDecision(
                    engine=candidate,
                    reason=initial.reason if name == first_name else f"{initial.reason}+fallback={name}",
                    fallbacks=[n for n in ordered if n != name],
                    label=initial.label if name == first_name else engine_label(canonical_engine(name) or name),
                    chain=chain,
                    transport=initial.transport,
                    error=initial.error,
                    extractor=initial.extractor,
                )
        return RoutingDecision(
            engine=initial.engine,
            reason=f"{initial.reason} (sin motores sanos; se intenta el primario)",
            fallbacks=[],
            label=initial.label,
            chain=initial.chain,
            transport=initial.transport,
            error=initial.error,
            extractor=initial.extractor,
        )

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
