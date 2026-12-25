"""Transporte HTTP asíncrono (httpx por defecto, curl_cffi opcional) para el motor nativo."""
from __future__ import annotations

import importlib
import importlib.util
import re
from abc import ABC, abstractmethod
from collections.abc import AsyncGenerator, Mapping
from dataclasses import dataclass, field
from typing import Any
from urllib.parse import unquote

import httpx

from core.engines.base_engine import (
    EngineError,
    ExpiredLinkError,
    ResourceChangedError,
    Source,
    TransientNetworkError,
)

SENSITIVE_HEADERS = {"authorization", "cookie", "proxy-authorization", "set-cookie"}


def redact_headers(headers: Mapping[str, str]) -> dict[str, str]:
    """Devuelve una copia segura de headers, ocultando credenciales."""
    return {k: ("***" if k.lower() in SENSITIVE_HEADERS else v) for k, v in headers.items()}


@dataclass
class ProbeResult:
    url: str
    final_url: str
    total_size: int
    accept_ranges: bool
    etag: str | None = None
    last_modified: str | None = None
    content_type: str | None = None
    content_disposition: str | None = None
    headers: dict[str, str] = field(default_factory=dict)


def parse_retry_after(value: str | None) -> float | None:
    if not value:
        return None
    try:
        return max(0.0, float(value.strip()))
    except ValueError:
        return None


def parse_content_range(value: str | None) -> tuple[int, int, int] | None:
    """Parsea 'bytes start-end/total' y devuelve (start, end_inclusive, total)."""
    if not value:
        return None
    m = re.match(r"bytes\s+(\d+)-(\d+)/(\d+|\*)", value.strip())
    if not m:
        return None
    start = int(m.group(1))
    end = int(m.group(2))
    total = int(m.group(3)) if m.group(3) != "*" else -1
    return start, end, total


def parse_content_disposition(value: str | None) -> str | None:
    """Extrae filename* (RFC 5987/6266) o filename de Content-Disposition."""
    if not value:
        return None
    m = re.search(r"filename\*\s*=\s*(?:UTF-8|utf-8)''([^;]+)", value)
    if m:
        return unquote(m.group(1).strip().strip('"'))
    m2 = re.search(r'filename\s*=\s*"([^"]+)"', value)
    if m2:
        return m2.group(1)
    m3 = re.search(r"filename\s*=\s*([^;]+)", value)
    if m3:
        return m3.group(1).strip()
    return None


def if_range_validator(etag: str | None, last_modified: str | None) -> str | None:
    """RFC 9110: If-Range solo acepta ETag fuerte (no W/) o Last-Modified."""
    if etag:
        candidate = etag.strip()
        if candidate and not candidate.startswith("W/"):
            return candidate
    if last_modified:
        candidate = last_modified.strip()
        if candidate:
            return candidate
    return None


def _headers_lower(headers: Any) -> dict[str, str]:
    result: dict[str, str] = {}
    try:
        items = headers.items()
    except AttributeError:
        return result
    for key, value in items:
        result[str(key).lower()] = str(value)
    return result


def _raise_for_status(status: int, headers: Mapping[str, str]) -> None:
    if status in (401, 403, 410):
        raise ExpiredLinkError(f"HTTP {status}: link expired or unauthorized")
    if status in (429, 503):
        raise TransientNetworkError(
            f"HTTP {status}: throttled",
            retry_after=parse_retry_after(headers.get("retry-after")),
            status_code=status,
        )
    if status == 416:
        raise ResourceChangedError("HTTP 416: range not satisfiable")
    if status >= 500 or status == 408:
        raise TransientNetworkError(f"HTTP {status}: transient server error", status_code=status)
    if status >= 400:
        raise EngineError(f"HTTP {status}: request failed")


def _wrap_network_error(exc: BaseException) -> TransientNetworkError:
    # No se incluye str(exc) para no exponer headers/URLs con credenciales.
    return TransientNetworkError(f"HTTP transport error: {type(exc).__name__}")


class HttpTransport(ABC):
    @abstractmethod
    async def probe(self, source: Source) -> ProbeResult: ...

    @abstractmethod
    def stream_range(
        self,
        source: Source,
        start: int,
        end: int,
        extra_headers: dict[str, str] | None = None,
        timeout: float = 10.0,
    ) -> AsyncGenerator[bytes, None]: ...

    @abstractmethod
    def stream_full(
        self,
        source: Source,
        extra_headers: dict[str, str] | None = None,
        timeout: float = 10.0,
    ) -> AsyncGenerator[bytes, None]: ...


class HttpxTransport(HttpTransport):
    def __init__(self, chunk_size: int = 64 * 1024) -> None:
        self.chunk_size = chunk_size

    async def probe(self, source: Source) -> ProbeResult:
        timeout = httpx.Timeout(10.0)
        try:
            async with httpx.AsyncClient(follow_redirects=True, timeout=timeout) as client:
                hdrs = dict(source.headers)
                head_resp: httpx.Response | None = None
                try:
                    head_resp = await client.head(source.url, headers=hdrs)
                except httpx.HTTPError as exc:
                    raise _wrap_network_error(exc) from None
                head_headers = _headers_lower(head_resp.headers)
                # Algunos servidores no soportan HEAD (405/501): caer a GET Range 0-0.
                head_unsupported = head_resp.status_code in (405, 501)
                if not head_unsupported:
                    _raise_for_status(head_resp.status_code, head_headers)
                if (
                    not head_unsupported
                    and head_resp.status_code < 300
                    and "content-length" in head_headers
                ):
                    cl = head_headers.get("content-length", "")
                    total = int(cl) if cl.isdigit() else 0
                    if total > 0 or head_resp.status_code == 200:
                        return ProbeResult(
                            url=source.url,
                            final_url=str(head_resp.url),
                            total_size=total,
                            accept_ranges="bytes" in head_headers.get("accept-ranges", "").lower()
                            and total > 0,
                            etag=head_headers.get("etag"),
                            last_modified=head_headers.get("last-modified"),
                            content_type=head_headers.get("content-type"),
                            content_disposition=head_headers.get("content-disposition"),
                            headers=head_headers,
                        )
                # Fallback: GET Range bytes=0-0 para obtener tamaño y soporte de rangos.
                get_headers = dict(hdrs)
                get_headers["Range"] = "bytes=0-0"
                try:
                    async with client.stream("GET", source.url, headers=get_headers) as r:
                        headers = _headers_lower(r.headers)
                        _raise_for_status(r.status_code, headers)
                        total = 0
                        accept = False
                        if r.status_code == 206:
                            cr = parse_content_range(headers.get("content-range"))
                            if cr and cr[2] >= 0:
                                total = cr[2]
                            accept = True
                        else:
                            cl_value = headers.get("content-length")
                            if cl_value and cl_value.isdigit():
                                total = int(cl_value)
                            accept = "bytes" in headers.get("accept-ranges", "").lower() and total > 0
                        return ProbeResult(
                            url=source.url,
                            final_url=str(r.url),
                            total_size=total,
                            accept_ranges=accept,
                            etag=headers.get("etag"),
                            last_modified=headers.get("last-modified"),
                            content_type=headers.get("content-type"),
                            content_disposition=headers.get("content-disposition"),
                            headers=headers,
                        )
                except httpx.HTTPError as exc:
                    raise _wrap_network_error(exc) from None
        except EngineError:
            raise
        except Exception as exc:  # noqa: BLE001
            raise _wrap_network_error(exc) from None

    async def stream_range(
        self,
        source: Source,
        start: int,
        end: int,
        extra_headers: dict[str, str] | None = None,
        timeout: float = 10.0,
    ) -> AsyncGenerator[bytes, None]:
        headers = dict(source.headers)
        if extra_headers:
            headers.update(extra_headers)
        headers["Range"] = f"bytes={start}-{end - 1}"
        try:
            async with (
                httpx.AsyncClient(follow_redirects=True, timeout=httpx.Timeout(timeout)) as client,
                client.stream("GET", source.url, headers=headers) as r,
            ):
                response_headers = _headers_lower(r.headers)
                _raise_for_status(r.status_code, response_headers)
                if r.status_code == 200:
                    raise ResourceChangedError("Server returned 200 OK ignoring Range; resource may have changed")
                if r.status_code != 206:
                    raise ResourceChangedError(f"Expected 206 Partial Content, got {r.status_code}")
                cr = parse_content_range(response_headers.get("content-range"))
                if cr is None or cr[0] != start:
                    raise ResourceChangedError("Content-Range mismatch")
                async for chunk in r.aiter_bytes():
                    if chunk:
                        yield chunk
        except EngineError:
            raise
        except httpx.HTTPError as exc:
            raise _wrap_network_error(exc) from None
        except TimeoutError as exc:
            raise _wrap_network_error(exc) from None

    async def stream_full(
        self,
        source: Source,
        extra_headers: dict[str, str] | None = None,
        timeout: float = 10.0,
    ) -> AsyncGenerator[bytes, None]:
        headers = dict(source.headers)
        if extra_headers:
            headers.update(extra_headers)
        try:
            async with (
                httpx.AsyncClient(follow_redirects=True, timeout=httpx.Timeout(timeout)) as client,
                client.stream("GET", source.url, headers=headers) as r,
            ):
                _raise_for_status(r.status_code, _headers_lower(r.headers))
                async for chunk in r.aiter_bytes():
                    if chunk:
                        yield chunk
        except EngineError:
            raise
        except httpx.HTTPError as exc:
            raise _wrap_network_error(exc) from None
        except TimeoutError as exc:
            raise _wrap_network_error(exc) from None


def curl_cffi_available() -> bool:
    try:
        return importlib.util.find_spec("curl_cffi") is not None
    except (ImportError, ValueError):
        return False


class CurlCffiTransport(HttpTransport):
    """Adaptador opcional con curl_cffi (import lazy, nunca falla si falta el extra tls)."""

    def __init__(self, chunk_size: int = 64 * 1024, impersonate: str = "chrome") -> None:
        self.chunk_size = chunk_size
        self.impersonate = impersonate

    def _session(self) -> Any:
        mod = importlib.import_module("curl_cffi.requests")
        return mod.AsyncSession(impersonate=self.impersonate)

    async def probe(self, source: Source) -> ProbeResult:
        try:
            session = self._session()
            async with session:
                headers_in = dict(source.headers)
                head = await session.head(
                    source.url,
                    headers=headers_in,
                    allow_redirects=True,
                    timeout=10.0,
                )
                head_headers = _headers_lower(head.headers)
                head_status = int(head.status_code)
                head_unsupported = head_status in (405, 501)
                if not head_unsupported:
                    _raise_for_status(head_status, head_headers)
                if (
                    not head_unsupported
                    and head_status < 300
                    and "content-length" in head_headers
                ):
                    cl = head_headers.get("content-length", "")
                    total = int(cl) if cl.isdigit() else 0
                    if total > 0 or head_status == 200:
                        return ProbeResult(
                            url=source.url,
                            final_url=str(getattr(head, "url", source.url)),
                            total_size=total,
                            accept_ranges="bytes" in head_headers.get("accept-ranges", "").lower()
                            and total > 0,
                            etag=head_headers.get("etag"),
                            last_modified=head_headers.get("last-modified"),
                            content_type=head_headers.get("content-type"),
                            content_disposition=head_headers.get("content-disposition"),
                            headers=head_headers,
                        )
                get_headers = dict(headers_in)
                get_headers["Range"] = "bytes=0-0"
                async with session.stream(
                    "GET",
                    source.url,
                    headers=get_headers,
                    allow_redirects=True,
                    timeout=10.0,
                ) as resp:
                    resp_headers = _headers_lower(resp.headers)
                    status = int(resp.status_code)
                    _raise_for_status(status, resp_headers)
                    total = 0
                    accept = False
                    if status == 206:
                        cr = parse_content_range(resp_headers.get("content-range"))
                        if cr and cr[2] >= 0:
                            total = cr[2]
                        accept = True
                    else:
                        cl_value = resp_headers.get("content-length")
                        if cl_value and cl_value.isdigit():
                            total = int(cl_value)
                        accept = "bytes" in resp_headers.get("accept-ranges", "").lower() and total > 0
                    return ProbeResult(
                        url=source.url,
                        final_url=str(getattr(resp, "url", source.url)),
                        total_size=total,
                        accept_ranges=accept,
                        etag=resp_headers.get("etag"),
                        last_modified=resp_headers.get("last-modified"),
                        content_type=resp_headers.get("content-type"),
                        content_disposition=resp_headers.get("content-disposition"),
                        headers=resp_headers,
                    )
        except EngineError:
            raise
        except Exception as exc:  # noqa: BLE001
            raise _wrap_network_error(exc) from None

    async def stream_range(
        self,
        source: Source,
        start: int,
        end: int,
        extra_headers: dict[str, str] | None = None,
        timeout: float = 10.0,
    ) -> AsyncGenerator[bytes, None]:
        headers = dict(source.headers)
        if extra_headers:
            headers.update(extra_headers)
        headers["Range"] = f"bytes={start}-{end - 1}"
        try:
            session = self._session()
            async with session, session.stream(
                "GET",
                source.url,
                headers=headers,
                allow_redirects=True,
                timeout=timeout,
            ) as resp:
                resp_headers = _headers_lower(resp.headers)
                status = int(resp.status_code)
                _raise_for_status(status, resp_headers)
                if status == 200:
                    raise ResourceChangedError("Server returned 200 OK ignoring Range; resource may have changed")
                if status != 206:
                    raise ResourceChangedError(f"Expected 206 Partial Content, got {status}")
                cr = parse_content_range(resp_headers.get("content-range"))
                if cr is None or cr[0] != start:
                    raise ResourceChangedError("Content-Range mismatch")
                async for chunk in resp.aiter_content():
                    if chunk:
                        yield bytes(chunk)
        except EngineError:
            raise
        except Exception as exc:  # noqa: BLE001
            raise _wrap_network_error(exc) from None

    async def stream_full(
        self,
        source: Source,
        extra_headers: dict[str, str] | None = None,
        timeout: float = 10.0,
    ) -> AsyncGenerator[bytes, None]:
        headers = dict(source.headers)
        if extra_headers:
            headers.update(extra_headers)
        try:
            session = self._session()
            async with session, session.stream(
                "GET",
                source.url,
                headers=headers,
                allow_redirects=True,
                timeout=timeout,
            ) as resp:
                _raise_for_status(int(resp.status_code), _headers_lower(resp.headers))
                async for chunk in resp.aiter_content():
                    if chunk:
                        yield bytes(chunk)
        except EngineError:
            raise
        except Exception as exc:  # noqa: BLE001
            raise _wrap_network_error(exc) from None


def make_transport(kind: str = "auto") -> HttpTransport:
    """auto: curl_cffi si está instalado, si no httpx. curl_cffi ausente degrada a httpx."""
    if kind == "httpx":
        return HttpxTransport()
    if kind == "curl_cffi":
        if curl_cffi_available():
            return CurlCffiTransport()
        return HttpxTransport()
    if curl_cffi_available():
        return CurlCffiTransport()
    return HttpxTransport()
