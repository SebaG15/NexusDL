"""Suite real del motor nativo HTTP/HTTPS contra servidor mock asyncio."""
from __future__ import annotations

import asyncio
import sqlite3
import tempfile
import time
from pathlib import Path

import pytest

from core.disk_io import DiskManager
from core.engines.base_engine import (
    IntegrityMismatchError,
    TransientNetworkError,
)
from core.engines.http_transport import (
    CurlCffiTransport,
    HttpxTransport,
    curl_cffi_available,
    if_range_validator,
    make_transport,
    redact_headers,
)
from core.engines.native_http_engine import NativeDynamicHttpEngine
from core.events import EventBus
from core.scheduler import Scheduler
from core.storage import Storage
from schemas.models import Task
from tests.mock_http_server import MockHTTPServer, make_test_data


def digest_of_bytes(data: bytes) -> tuple[str, str]:
    with tempfile.NamedTemporaryFile(delete=False) as fh:
        fh.write(data)
        name = fh.name
    try:
        return DiskManager.hash_file(name)
    finally:
        Path(name).unlink(missing_ok=True)


def assert_contiguous_non_overlapping(segments: list[object], total: int) -> None:
    ordered = sorted(segments, key=lambda s: s.start)  # type: ignore[attr-defined]
    assert ordered, "no segments"
    assert ordered[0].start == 0  # type: ignore[attr-defined]
    pos = 0
    for seg in ordered:
        assert seg.start == pos  # type: ignore[attr-defined]
        assert seg.end > seg.start  # type: ignore[attr-defined]
        assert seg.cursor == seg.end  # type: ignore[attr-defined]
        assert seg.status == "done"  # type: ignore[attr-defined]
        pos = seg.end  # type: ignore[attr-defined]
    assert pos == total


async def wait_until(predicate: object, timeout: float = 5.0) -> None:
    deadline = time.monotonic() + timeout
    while not predicate():  # type: ignore[operator]
        if time.monotonic() > deadline:
            raise AssertionError("timeout waiting for condition")
        await asyncio.sleep(0.01)


@pytest.mark.asyncio
async def test_full_download_rfc5987_hash_and_progress(tmp_path: Path) -> None:
    data = make_test_data(220_000, 1)
    disposition = "attachment; filename=\"fallback.bin\"; filename*=UTF-8''informe%20a%C3%B1o%202026.bin"
    async with MockHTTPServer(
        data,
        content_disposition=disposition,
        content_type="application/zip",
    ) as server:
        bus = EventBus(max_hz=1000.0)
        captured: list[dict[str, object]] = []

        async def on_progress(payload: dict[str, object]) -> None:
            captured.append(payload)

        bus.subscribe("task.progress", on_progress)
        engine = NativeDynamicHttpEngine(
            event_bus=bus,
            min_split_size=16 * 1024,
            checkpoint_interval=0.2,
        )
        task = Task(
            id="full-1",
            url=server.file_url("download", "tok"),
            dest_dir=str(tmp_path),
            filename="",
        )
        handle = await engine.start(task)
        await engine.wait(handle)

        assert handle.status == "complete"
        assert handle.final_path.name == "informe año 2026.bin"
        assert handle.final_path.read_bytes() == data
        assert not handle.part_path.exists()
        algo, digest = await asyncio.to_thread(DiskManager.hash_file, handle.final_path)
        assert handle.computed_hash == digest
        assert handle.hash_algorithm == algo
        assert captured, "no progress events"
        assert any(isinstance(p.get("segments"), list) and p["segments"] for p in captured)
        assert any(p.get("status") == "complete" for p in captured)


@pytest.mark.asyncio
async def test_single_stream_fallback_without_ranges_or_length(tmp_path: Path) -> None:
    data = make_test_data(150_000, 2)

    # Caso A: servidor ignora Range y no anuncia Accept-Ranges (pero sí Content-Length).
    async with MockHTTPServer(data, accept_ranges=False, ignore_range=True) as server:
        engine = NativeDynamicHttpEngine(preset="eco", min_split_size=16 * 1024)
        task = Task(
            id="single-a",
            url=server.file_url("file.bin", "tok"),
            dest_dir=str(tmp_path / "a"),
            filename="a.bin",
        )
        handle = await engine.start(task)
        await engine.wait(handle)
        assert handle.single_stream is True
        assert handle.status == "complete"
        assert handle.final_path.read_bytes() == data
        assert all(r.status != 206 for r in server.range_records())

    # Caso B: HEAD no soportado + sin Content-Length + sin rangos -> descarga hasta EOF.
    async with MockHTTPServer(
        data,
        accept_ranges=False,
        ignore_range=True,
        omit_content_length=True,
        head_supported=False,
    ) as server:
        engine = NativeDynamicHttpEngine(preset="eco", min_split_size=16 * 1024)
        task = Task(
            id="single-b",
            url=server.file_url("stream.bin", "tok"),
            dest_dir=str(tmp_path / "b"),
            filename="stream.bin",
        )
        handle = await engine.start(task)
        await engine.wait(handle)
        assert handle.status == "complete"
        assert handle.single_stream is True
        assert handle.total_bytes == len(data)
        assert handle.final_path.read_bytes() == data


@pytest.mark.asyncio
async def test_work_stealing_real_splits_and_early_stream_close(tmp_path: Path) -> None:
    data = make_test_data(300_000, 3)
    async with MockHTTPServer(data, slow_first_range_delay=0.02, slow_chunk_size=4096) as server:
        engine = NativeDynamicHttpEngine(
            preset="eco",
            min_split_size=16 * 1024,
            checkpoint_interval=0.5,
        )
        task = Task(
            id="steal-1",
            url=server.file_url("file.bin", "tok"),
            dest_dir=str(tmp_path),
            filename="steal.bin",
        )
        handle = await engine.start(task)
        await engine.wait(handle)

        assert handle.status == "complete"
        assert handle.final_path.read_bytes() == data
        assert len(handle.segments) > 2, "work-stealing should have split at least one segment"
        assert_contiguous_non_overlapping(list(handle.segments), len(data))
        ranges = server.range_records()
        assert len(ranges) >= 3
        slow = ranges[0]
        assert slow.bytes_requested > 0
        assert slow.bytes_sent < slow.bytes_requested, "victim stream should be closed early after split"


@pytest.mark.asyncio
async def test_no_overlap_many_concurrent_splits(tmp_path: Path) -> None:
    data = make_test_data(420_000, 4)
    async with MockHTTPServer(data, slow_first_range_delay=0.02, slow_chunk_size=4096) as server:
        engine = NativeDynamicHttpEngine(
            preset="balanced",
            min_split_size=8 * 1024,
            checkpoint_interval=0.5,
        )
        task = Task(
            id="overlap-1",
            url=server.file_url("file.bin", "tok"),
            dest_dir=str(tmp_path),
            filename="overlap.bin",
        )
        handle = await engine.start(task)
        await engine.wait(handle)

        assert handle.status == "complete"
        assert handle.final_path.read_bytes() == data
        assert len(handle.segments) >= 5
        assert_contiguous_non_overlapping(list(handle.segments), len(data))


@pytest.mark.asyncio
async def test_if_range_remote_change_restarts_cleanly(tmp_path: Path) -> None:
    old_data = make_test_data(400_000, 5)
    new_data = make_test_data(400_000, 6)
    async with MockHTTPServer(old_data, slow_first_range_delay=0.02, slow_chunk_size=4096) as server:
        engine = NativeDynamicHttpEngine(
            preset="balanced",
            min_split_size=10 * 1024 * 1024,
            checkpoint_interval=0.2,
        )
        task = Task(
            id="ifrange-1",
            url=server.file_url("file.bin", "tok"),
            dest_dir=str(tmp_path),
            filename="ifrange.bin",
        )
        handle = await engine.start(task)
        await wait_until(
            lambda: 3 * (len(old_data) // 4) <= handle.downloaded_bytes < len(old_data),
            timeout=5.0,
        )
        await engine.pause(handle)
        assert handle.status == "paused"
        assert 0 < handle.downloaded_bytes < len(old_data)
        old_etag = server.etag
        old_round = len(server.records)

        server.set_resource(
            new_data,
            last_modified="Thu, 25 Dec 2026 12:00:00 GMT",
        )
        new_etag = server.etag
        assert new_etag != old_etag

        await engine.resume(handle)
        await engine.wait(handle)

        assert handle.status == "complete"
        assert handle.etag == new_etag
        assert handle.final_path.read_bytes() == new_data
        assert handle.computed_hash == digest_of_bytes(new_data)[1]
        after = server.records[old_round:]
        mismatch_responses = [
            r for r in after if r.method == "GET" and r.if_range == old_etag and r.status == 200
        ]
        assert mismatch_responses, "expected 200 response for stale If-Range"


def test_if_range_rejects_weak_etag_rfc9110() -> None:
    assert if_range_validator("W/\"weak\"", "Wed, 24 Dec 2026 12:00:00 GMT") == "Wed, 24 Dec 2026 12:00:00 GMT"
    assert if_range_validator("W/\"weak\"", None) is None
    assert if_range_validator("\"strong\"", "Wed, 24 Dec 2026 12:00:00 GMT") == "\"strong\""


@pytest.mark.asyncio
async def test_429_503_aimd_reduces_concurrency_and_completes(tmp_path: Path) -> None:
    data = make_test_data(400_000, 7)
    async with MockHTTPServer(
        data,
        inject_statuses=[(429, "0.05"), (503, "0.05")],
    ) as server:
        engine = NativeDynamicHttpEngine(
            preset="balanced",
            min_split_size=10 * 1024 * 1024,
            checkpoint_interval=0.5,
        )
        task = Task(
            id="aimd-1",
            url=server.file_url("file.bin", "tok"),
            dest_dir=str(tmp_path),
            filename="aimd.bin",
        )
        started = time.monotonic()
        handle = await engine.start(task)
        await engine.wait(handle)
        elapsed = time.monotonic() - started

        assert handle.status == "complete"
        assert handle.final_path.read_bytes() == data
        statuses = [r.status for r in server.range_records()]
        assert 429 in statuses and 503 in statuses
        assert handle.limit_history, "AIMD history missing"
        assert handle.limit_history[0] == 4
        assert min(handle.limit_history) <= 2
        assert elapsed >= 0.04, "Retry-After was not respected"


@pytest.mark.asyncio
async def test_refresh_source_expired_link_and_rejects_incompatible(tmp_path: Path) -> None:
    data = make_test_data(400_000, 8)
    bad_data = make_test_data(300_000, 99)
    async with MockHTTPServer(
        data,
        old_token="old",
        new_token="new",
        expire_after_bytes=40_000,
    ) as server, MockHTTPServer(bad_data) as bad_server:
        engine = NativeDynamicHttpEngine(
            preset="balanced",
            min_split_size=10 * 1024 * 1024,
            checkpoint_interval=0.2,
        )
        task = Task(
            id="refresh-1",
            url=server.file_url("file.bin", "old"),
            dest_dir=str(tmp_path),
            filename="refresh.bin",
        )
        handle = await engine.start(task)
        await engine.wait(handle)

        assert handle.status == "expired_link"
        assert handle.exception is None
        assert 0 < handle.downloaded_bytes < len(data)
        assert handle.part_path.exists()
        assert any(r.status == 403 for r in server.records)
        missing_intervals = [
            (s.cursor, s.end) for s in handle.segments if s.cursor < s.end
        ]
        missing_before = sum(end - start for start, end in missing_intervals)
        assert missing_before == len(data) - handle.downloaded_bytes
        old_url = handle.sources[0].url

        with pytest.raises(IntegrityMismatchError):
            await engine.refresh_source(handle, bad_server.file_url("bad.bin", "tok"))
        assert handle.status == "expired_link"
        assert handle.sources[0].url == old_url
        assert sum(s.end - s.cursor for s in handle.segments if s.cursor < s.end) == missing_before

        records_before = len(server.records)
        await engine.refresh_source(handle, server.file_url("file.bin", "new"))
        await engine.wait(handle)

        assert handle.status == "complete"
        assert handle.final_path.read_bytes() == data
        assert handle.computed_hash == digest_of_bytes(data)[1]
        new_records = [
            r for r in server.records[records_before:] if r.method == "GET" and r.token == "new"
        ]
        assert new_records
        assert all(r.range_start is not None and r.range_end is not None for r in new_records)
        assert sum(r.bytes_requested for r in new_records) == missing_before
        assert sum(r.bytes_sent for r in new_records) == missing_before
        for rec in new_records:
            assert rec.range_start is not None and rec.range_end is not None
            assert any(
                start <= rec.range_start and rec.range_end <= end
                for start, end in missing_intervals
            ), "refresh re-downloaded an already completed range"


@pytest.mark.asyncio
async def test_mirror_racing_fast_preferred_and_incompatible_rejected(tmp_path: Path) -> None:
    data = make_test_data(400_000, 10)
    incompatible_etag = make_test_data(400_000, 11)
    incompatible_size = make_test_data(300_000, 12)
    async with (
        MockHTTPServer(data, slow_all_delay=0.004, slow_chunk_size=4096) as slow_primary,
        MockHTTPServer(data) as fast_mirror,
        MockHTTPServer(incompatible_etag) as bad_etag,
        MockHTTPServer(incompatible_size) as bad_size,
    ):
        engine = NativeDynamicHttpEngine(
            preset="balanced",
            min_split_size=16 * 1024,
            checkpoint_interval=0.5,
        )
        task = Task(
            id="mirror-1",
            url=slow_primary.file_url("file.bin", "tok"),
            dest_dir=str(tmp_path),
            filename="mirror.bin",
        )
        mirrors = [
            fast_mirror.file_url("file.bin", "tok"),
            bad_etag.file_url("file.bin", "tok"),
            bad_size.file_url("file.bin", "tok"),
        ]
        handle = await engine.start(task, mirrors=mirrors)
        await engine.wait(handle)

        assert handle.status == "complete"
        assert handle.final_path.read_bytes() == data
        states = {m.source.url: m for m in handle.mirrors}
        fast_url = fast_mirror.file_url("file.bin", "tok")
        slow_url = slow_primary.file_url("file.bin", "tok")
        assert states[slow_url].compatible is True
        assert states[fast_url].compatible is True
        assert states[bad_etag.file_url("file.bin", "tok")].compatible is False
        assert states[bad_size.file_url("file.bin", "tok")].compatible is False
        assert fast_mirror.bytes_sent_total > 0
        assert states[fast_url].bytes_served > states[slow_url].bytes_served
        assert not bad_etag.range_records()
        assert not bad_size.range_records()


@pytest.mark.asyncio
async def test_pause_and_restore_from_sqlite_wal_new_engine(tmp_path: Path) -> None:
    data = make_test_data(512_000, 13)
    db_path = tmp_path / "state.db"
    dest = tmp_path / "downloads"
    async with MockHTTPServer(data, slow_first_range_delay=0.02, slow_chunk_size=4096) as server:
        storage = Storage(db_path, preset="eco")
        storage.start()
        engine1 = NativeDynamicHttpEngine(
            storage=storage,
            preset="balanced",
            min_split_size=10 * 1024 * 1024,
            checkpoint_interval=0.1,
        )
        task = Task(
            id="resume-1",
            url=server.file_url("file.bin", "tok"),
            dest_dir=str(dest),
            filename="resume.bin",
        )
        handle = await engine1.start(task)
        threshold = 3 * (len(data) // 4) + 4096
        await wait_until(
            lambda: threshold <= handle.downloaded_bytes < len(data),
            timeout=5.0,
        )
        await engine1.pause(handle)

        assert handle.status == "paused"
        assert handle.part_path.exists()
        downloaded_before = handle.downloaded_bytes
        missing_before = sum(s.end - s.cursor for s in handle.segments)
        assert missing_before == len(data) - downloaded_before
        done_intervals = [
            (s.start, s.end) for s in handle.segments if s.cursor >= s.end
        ]
        saved_segments = [
            (s.index, s.start, s.end, s.cursor, s.status) for s in handle.segments
        ]

        conn = sqlite3.connect(str(db_path))
        try:
            journal_mode = conn.execute("PRAGMA journal_mode").fetchone()[0]
        finally:
            conn.close()
        assert str(journal_mode).lower() == "wal"

        records_before = len(server.records)
        engine2 = NativeDynamicHttpEngine(
            storage=storage,
            preset="balanced",
            min_split_size=10 * 1024 * 1024,
            checkpoint_interval=0.1,
        )
        restored = await engine2.restore("resume-1")
        assert restored is not None
        assert restored.status == "paused"
        assert restored.downloaded_bytes == downloaded_before
        assert [s.index for s in restored.segments] == [s[0] for s in saved_segments]
        assert [
            (s.index, s.start, s.end, s.cursor) for s in restored.segments
        ] == [(s[0], s[1], s[2], s[3]) for s in saved_segments]

        await engine2.resume(restored)
        await engine2.wait(restored)

        assert restored.status == "complete"
        assert restored.final_path.read_bytes() == data
        assert restored.computed_hash == digest_of_bytes(data)[1]
        assert not restored.part_path.exists()
        new_records = [
            r for r in server.records[records_before:] if r.method == "GET" and r.range_header
        ]
        assert new_records
        assert sum(r.bytes_requested for r in new_records) == missing_before
        assert sum(r.bytes_sent for r in new_records) == missing_before
        for rec in new_records:
            assert rec.range_start is not None and rec.range_end is not None
            for start, end in done_intervals:
                assert not (rec.range_start < end and rec.range_end > start)
        await storage.close()


@pytest.mark.asyncio
async def test_token_bucket_speed_limit_and_expected_hash_ok_and_fail(tmp_path: Path) -> None:
    data = make_test_data(350_000, 14)
    async with MockHTTPServer(data) as server:
        scheduler = Scheduler(global_rate_limit=250_000)
        engine = NativeDynamicHttpEngine(
            scheduler=scheduler,
            preset="eco",
            min_split_size=10 * 1024 * 1024,
            checkpoint_interval=0.5,
        )
        task = Task(
            id="bucket-1",
            url=server.file_url("file.bin", "tok"),
            dest_dir=str(tmp_path / "bucket"),
            filename="bucket.bin",
        )
        started = time.monotonic()
        handle = await engine.start(task)
        await engine.wait(handle)
        elapsed = time.monotonic() - started
        assert handle.status == "complete"
        assert handle.final_path.read_bytes() == data
        assert elapsed >= 0.25, "token bucket did not throttle download"

    # Hash esperado correcto
    async with MockHTTPServer(data) as server:
        engine = NativeDynamicHttpEngine(preset="eco", min_split_size=16 * 1024)
        _algo, expected = digest_of_bytes(data)
        task = Task(
            id="hash-ok",
            url=server.file_url("file.bin", "tok"),
            dest_dir=str(tmp_path / "ok"),
            filename="ok.bin",
            expected_hash=expected,
        )
        handle = await engine.start(task)
        await engine.wait(handle)
        assert handle.status == "complete"
        assert handle.computed_hash == expected
        assert handle.final_path.exists()

    # Hash esperado incorrecto -> IntegrityMismatchError sin renombrar
    async with MockHTTPServer(data) as server:
        engine = NativeDynamicHttpEngine(preset="eco", min_split_size=16 * 1024)
        task = Task(
            id="hash-bad",
            url=server.file_url("file.bin", "tok"),
            dest_dir=str(tmp_path / "bad"),
            filename="bad.bin",
            expected_hash="0" * 64,
        )
        handle = await engine.start(task)
        with pytest.raises(IntegrityMismatchError):
            await engine.wait(handle)
        assert handle.status == "error"
        assert isinstance(handle.exception, IntegrityMismatchError)
        assert not handle.final_path.exists()
        # El .nxpart con hash incorrecto se descarta y el estado se reinicia.
        assert not handle.part_path.exists()
        assert handle.downloaded_bytes == 0


def test_curl_cffi_factory_degradation_and_redaction() -> None:
    auto = make_transport("auto")
    forced = make_transport("curl_cffi")
    plain = make_transport("httpx")
    assert isinstance(plain, HttpxTransport)
    if curl_cffi_available():
        assert isinstance(auto, CurlCffiTransport)
        assert isinstance(forced, CurlCffiTransport)
    else:
        assert isinstance(auto, HttpxTransport)
        assert isinstance(forced, HttpxTransport)

    redacted = redact_headers(
        {
            "Authorization": "Bearer super-secret",
            "Cookie": "session=abc123",
            "X-Test": "visible",
        }
    )
    assert redacted["Authorization"] == "***"
    assert redacted["Cookie"] == "***"
    assert redacted["X-Test"] == "visible"
    assert "super-secret" not in str(redacted)
    assert "abc123" not in str(redacted)

    err = TransientNetworkError("HTTP transport error: ReadTimeout")
    assert "Authorization" not in str(err)


@pytest.mark.asyncio
async def test_curl_cffi_real_streaming_when_installed_or_fallback(tmp_path: Path) -> None:
    data = make_test_data(180_000, 15)
    transport = make_transport("curl_cffi")
    if curl_cffi_available():
        assert isinstance(transport, CurlCffiTransport)
    else:
        assert isinstance(transport, HttpxTransport)

    # Rango + probe fallback (HEAD no soportado) -> ejercita probe GET Range y stream_range.
    async with MockHTTPServer(data, head_supported=False) as server:
        engine = NativeDynamicHttpEngine(
            transport=transport,
            preset="eco",
            min_split_size=10 * 1024 * 1024,
        )
        task = Task(
            id="tls-range",
            url=server.file_url("file.bin", "tok"),
            dest_dir=str(tmp_path / "range"),
            filename="tls-range.bin",
        )
        handle = await engine.start(task)
        await engine.wait(handle)
        assert handle.status == "complete"
        assert handle.single_stream is False
        assert handle.final_path.read_bytes() == data

    # Flujo único -> ejercita stream_full.
    async with MockHTTPServer(data, accept_ranges=False, ignore_range=True) as server:
        engine = NativeDynamicHttpEngine(
            transport=transport,
            preset="eco",
            min_split_size=10 * 1024 * 1024,
        )
        task = Task(
            id="tls-full",
            url=server.file_url("file.bin", "tok"),
            dest_dir=str(tmp_path / "full"),
            filename="tls-full.bin",
        )
        handle = await engine.start(task)
        await engine.wait(handle)
        assert handle.status == "complete"
        assert handle.single_stream is True
        assert handle.final_path.read_bytes() == data
