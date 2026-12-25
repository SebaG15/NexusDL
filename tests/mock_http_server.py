"""Servidor HTTP/1.1 mock 100% asyncio (sin dependencias) para pruebas del motor nativo."""
from __future__ import annotations

import asyncio
import contextlib
import hashlib
import random
import re
from dataclasses import dataclass, field
from typing import Any, Self
from urllib.parse import parse_qs, urlsplit

REASONS = {
    200: "OK",
    206: "Partial Content",
    400: "Bad Request",
    403: "Forbidden",
    405: "Method Not Allowed",
    416: "Range Not Satisfiable",
    429: "Too Many Requests",
    503: "Service Unavailable",
}


def make_test_data(size: int, seed: int = 1) -> bytes:
    return random.Random(seed).randbytes(size)


@dataclass
class RequestRecord:
    method: str
    target: str
    path: str
    headers: dict[str, str]
    token: str | None = None
    range_header: str | None = None
    range_start: int | None = None
    range_end: int | None = None  # exclusivo, convención half-open [start, end)
    bytes_requested: int = 0
    bytes_sent: int = 0
    status: int = 0
    if_range: str | None = None
    extra: dict[str, Any] = field(default_factory=dict)


class MockHTTPServer:
    """Servidor de archivos con rangos, ETag/If-Range, throttling, expiración y mirrors."""

    def __init__(
        self,
        data: bytes,
        *,
        etag: str | None = None,
        last_modified: str = "Wed, 24 Dec 2026 12:00:00 GMT",
        content_type: str = "application/octet-stream",
        content_disposition: str | None = None,
        accept_ranges: bool = True,
        ignore_range: bool = False,
        omit_content_length: bool = False,
        head_supported: bool = True,
        slow_first_range_delay: float | None = None,
        slow_all_delay: float | None = None,
        slow_chunk_size: int = 4096,
        inject_statuses: list[tuple[int, str | None]] | None = None,
        old_token: str | None = None,
        new_token: str | None = None,
        expire_after_bytes: int | None = None,
        valid_tokens: set[str] | None = None,
    ) -> None:
        self.data = data
        self.etag = etag if etag is not None else f'"etag-{hashlib.sha256(data).hexdigest()[:12]}"'
        self.last_modified = last_modified
        self.content_type = content_type
        self.content_disposition = content_disposition
        self.accept_ranges = accept_ranges
        self.ignore_range = ignore_range
        self.omit_content_length = omit_content_length
        self.head_supported = head_supported
        self.slow_first_range_delay = slow_first_range_delay
        self.slow_all_delay = slow_all_delay
        self.slow_chunk_size = slow_chunk_size
        self.inject_statuses: list[tuple[int, str | None]] = list(inject_statuses or [])
        self.old_token = old_token
        self.new_token = new_token
        self.expire_after_bytes = expire_after_bytes
        self.valid_tokens = valid_tokens
        self._old_bytes = 0
        self._old_expired = False
        self._first_range_sent = False
        self.records: list[RequestRecord] = []
        self.bytes_sent_total = 0
        self.host = "127.0.0.1"
        self.port = 0
        self.base_url = ""
        self._server: asyncio.AbstractServer | None = None
        self._tasks: set[asyncio.Task[None]] = set()
        self._sid_conn = 0

    # ---------- ciclo de vida ----------
    async def start(self) -> None:
        self._server = await asyncio.start_server(self._on_connect, self.host, 0)
        sock = self._server.sockets[0]
        self.port = int(sock.getsockname()[1])
        self.base_url = f"http://{self.host}:{self.port}"

    async def stop(self) -> None:
        if self._server is not None:
            self._server.close()
            for task in list(self._tasks):
                if not task.done():
                    task.cancel()
            if self._tasks:
                await asyncio.gather(*list(self._tasks), return_exceptions=True)
            await self._server.wait_closed()
            self._server = None

    def file_url(self, name: str = "file.bin", token: str | None = None) -> str:
        url = f"{self.base_url}/files/{name}"
        if token is not None:
            url += f"?token={token}"
        return url

    def set_resource(self, data: bytes, *, etag: str | None = None, last_modified: str | None = None) -> None:
        self.data = data
        self.etag = etag if etag is not None else f'"etag-{hashlib.sha256(data).hexdigest()[:12]}"'
        if last_modified is not None:
            self.last_modified = last_modified

    def range_records(self, method: str = "GET") -> list[RequestRecord]:
        return [r for r in self.records if r.method == method and r.range_header is not None]

    # ---------- conexiones ----------
    def _on_connect(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        task = asyncio.create_task(self._handle_client(reader, writer))
        self._tasks.add(task)
        task.add_done_callback(self._tasks.discard)

    async def _handle_client(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        try:
            try:
                raw = await reader.readuntil(b"\r\n\r\n")
            except (asyncio.IncompleteReadError, ConnectionResetError, OSError):
                return
            text = raw.decode("latin-1", errors="replace")
            lines = text.split("\r\n")
            if not lines or not lines[0]:
                return
            parts = lines[0].split(" ")
            if len(parts) < 2:
                return
            method = parts[0].upper()
            target = parts[1]
            headers: dict[str, str] = {}
            for line in lines[1:]:
                if ":" not in line:
                    continue
                k, v = line.split(":", 1)
                headers[k.strip().lower()] = v.strip()
            await self._dispatch(writer, method, target, headers)
        except (ConnectionResetError, BrokenPipeError, OSError):
            pass
        except asyncio.CancelledError:
            raise
        finally:
            with contextlib.suppress(Exception):
                writer.close()
            with contextlib.suppress(Exception):
                await writer.wait_closed()

    # ---------- escritura ----------
    async def _write_head(self, writer: asyncio.StreamWriter, status: int, headers: dict[str, str]) -> None:
        reason = REASONS.get(status, "Error")
        lines = [f"HTTP/1.1 {status} {reason}"]
        for k, v in headers.items():
            lines.append(f"{k}: {v}")
        lines.append("Connection: close")
        lines.append("")
        lines.append("")
        try:
            writer.write("\r\n".join(lines).encode("latin-1"))
            await writer.drain()
        except (ConnectionResetError, BrokenPipeError, OSError):
            pass

    async def _simple_response(
        self,
        writer: asyncio.StreamWriter,
        rec: RequestRecord,
        status: int,
        headers: dict[str, str] | None = None,
        body: bytes | None = None,
    ) -> None:
        rec.status = status
        if body is not None:
            hdrs = dict(headers or {})
            hdrs["Content-Length"] = str(len(body))
            await self._write_head(writer, status, hdrs)
            if body:
                with contextlib.suppress(ConnectionResetError, BrokenPipeError, OSError):
                    writer.write(body)
                    await writer.drain()
                    rec.bytes_sent += len(body)
            return
        await self._write_head(writer, status, headers or {})

    async def _send_body(
        self,
        writer: asyncio.StreamWriter,
        rec: RequestRecord,
        data: bytes,
        start: int,
        end_excl: int,
        *,
        delay: float | None,
        chunk_size: int,
        old_token: bool,
    ) -> None:
        pos = start
        end = end_excl
        try:
            while pos < end:
                n = min(chunk_size, end - pos)
                if old_token and self.expire_after_bytes is not None:
                    remaining_global = self.expire_after_bytes - self._old_bytes
                    if remaining_global <= 0:
                        self._old_expired = True
                        break
                    n = min(n, remaining_global)
                writer.write(data[pos : pos + n])
                await writer.drain()
                pos += n
                rec.bytes_sent += n
                self.bytes_sent_total += n
                if old_token:
                    self._old_bytes += n
                    if self.expire_after_bytes is not None and self._old_bytes >= self.expire_after_bytes:
                        self._old_expired = True
                        await asyncio.sleep(0.001)
                        break
                    await asyncio.sleep(0.001)
                if delay:
                    await asyncio.sleep(delay)
        except (ConnectionResetError, BrokenPipeError, OSError):
            return
        except asyncio.CancelledError:
            raise

    # ---------- dispatch ----------
    async def _dispatch(
        self,
        writer: asyncio.StreamWriter,
        method: str,
        target: str,
        headers: dict[str, str],
    ) -> None:
        parsed = urlsplit(target)
        query = parse_qs(parsed.query)
        token_vals = query.get("token")
        token = token_vals[0] if token_vals else None
        rec = RequestRecord(
            method=method,
            target=target,
            path=parsed.path,
            headers=headers,
            token=token,
            range_header=headers.get("range"),
            if_range=headers.get("if-range"),
        )
        self.records.append(rec)

        # Validación de token / expiración
        is_old_token = False
        if self.valid_tokens is not None and token not in self.valid_tokens:
            await self._simple_response(writer, rec, 403, {"Content-Type": "text/plain"})
            return
        if self.old_token is not None:
            if self.new_token is not None and token == self.new_token:
                is_old_token = False
            elif token == self.old_token:
                if self._old_expired or (
                    self.expire_after_bytes is not None and self._old_bytes >= self.expire_after_bytes
                ):
                    self._old_expired = True
                    await self._simple_response(writer, rec, 403, {"Content-Type": "text/plain"})
                    return
                is_old_token = True
            else:
                await self._simple_response(writer, rec, 403, {"Content-Type": "text/plain"})
                return

        if method == "HEAD":
            if not self.head_supported:
                await self._simple_response(writer, rec, 405, {"Content-Length": "0"})
                return
            hdrs = self._file_headers(include_length=not self.omit_content_length, head=True)
            await self._simple_response(writer, rec, 200, hdrs)
            return

        if method != "GET":
            await self._simple_response(writer, rec, 405, {"Content-Length": "0"})
            return

        # Inyección de 429/503 con Retry-After en peticiones Range
        if rec.range_header and self.inject_statuses:
            status, retry_after = self.inject_statuses.pop(0)
            hdrs: dict[str, str] = {"Content-Length": "0"}
            if retry_after is not None:
                hdrs["Retry-After"] = retry_after
            await self._simple_response(writer, rec, status, hdrs)
            return

        range_header = headers.get("range")
        if_range = headers.get("if-range")
        range_parsed: tuple[int, int] | None = None
        if range_header and self.accept_ranges and not self.ignore_range:
            m = re.match(r"bytes=(\d+)-(\d*)", range_header.strip())
            if m:
                r_start = int(m.group(1))
                r_end = int(m.group(2)) if m.group(2) else len(self.data) - 1
                r_end = min(r_end, len(self.data) - 1)
                if r_start >= len(self.data) or r_start > r_end:
                    await self._simple_response(
                        writer,
                        rec,
                        416,
                        {"Content-Range": f"bytes */{len(self.data)}", "Content-Length": "0"},
                    )
                    return
                valid_if_range = if_range is None or (
                    if_range == self.etag or if_range == self.last_modified
                )
                if valid_if_range:
                    range_parsed = (r_start, r_end + 1)
                # Si If-Range no coincide, RFC 9110: devolver 200 con recurso completo.

        hdrs = self._file_headers(include_length=not self.omit_content_length, head=False)
        status = 200
        body_start = 0
        body_end = len(self.data)
        if range_parsed is not None:
            status = 206
            body_start, body_end = range_parsed
            hdrs["Content-Range"] = f"bytes {body_start}-{body_end - 1}/{len(self.data)}"
            if not self.omit_content_length:
                hdrs["Content-Length"] = str(body_end - body_start)
            rec.range_start = body_start
            rec.range_end = body_end
            rec.bytes_requested = body_end - body_start
        else:
            if not self.omit_content_length:
                hdrs["Content-Length"] = str(len(self.data))
            rec.bytes_requested = len(self.data) if not self.omit_content_length else 0

        rec.status = status
        await self._write_head(writer, status, hdrs)

        # Delay de streaming: primer rango lento, o todos los rangos lentos
        delay: float | None = None
        chunk_size = 64 * 1024
        if rec.range_header and range_parsed is not None:
            if self.slow_all_delay is not None:
                delay = self.slow_all_delay
                chunk_size = self.slow_chunk_size
            elif self.slow_first_range_delay is not None and not self._first_range_sent:
                self._first_range_sent = True
                delay = self.slow_first_range_delay
                chunk_size = self.slow_chunk_size
        if is_old_token and self.expire_after_bytes is not None:
            chunk_size = min(chunk_size, 4096)

        await self._send_body(
            writer,
            rec,
            self.data,
            body_start,
            body_end,
            delay=delay,
            chunk_size=chunk_size,
            old_token=is_old_token,
        )

    def _file_headers(self, *, include_length: bool, head: bool) -> dict[str, str]:
        hdrs: dict[str, str] = {
            "Content-Type": self.content_type,
            "ETag": self.etag,
            "Last-Modified": self.last_modified,
        }
        if self.content_disposition:
            hdrs["Content-Disposition"] = self.content_disposition
        if self.accept_ranges and not self.ignore_range:
            hdrs["Accept-Ranges"] = "bytes"
        if include_length:
            hdrs["Content-Length"] = str(len(self.data))
        return hdrs

    async def __aenter__(self) -> Self:
        await self.start()
        return self

    async def __aexit__(self, *_exc: object) -> None:
        await self.stop()
