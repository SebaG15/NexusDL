import json
import tempfile
from pathlib import Path

import pytest
from websockets.asyncio.client import connect

from core.disk_io import DiskManager
from core.rpc_server import RPCServer
from core.sanitize import sanitize_filename, secure_path
from core.scheduler import TokenBucket
from core.sidecars import SidecarManager
from core.storage import Storage
from schemas.contracts import export_schemas


def test_sanitization():
    assert sanitize_filename("file<name>:test*.ext") == "file_name__test_.ext"
    assert sanitize_filename("CON.txt") == "_CON.txt"
    assert sanitize_filename("nul") == "_nul"

    with tempfile.TemporaryDirectory() as tmp:
        sp = secure_path(tmp, "safe_file.zip")
        assert sp.name == "safe_file.zip"
        
        with pytest.raises(ValueError):
            secure_path(tmp, "../outside.txt")


def test_contracts_export():
    with tempfile.TemporaryDirectory() as tmp:
        paths = export_schemas(tmp)
        assert paths["rpc_protocol"].exists()
        assert paths["native_messaging"].exists()
        
        # Validar que NativeMessagingMessage incluye los nuevos campos
        nm_data = json.loads(paths["native_messaging"].read_text(encoding="utf-8"))
        props = nm_data.get("properties", {})
        assert "cookies" in props
        assert "referrer" in props
        assert "headers" in props
        assert "tab_url" in props
        assert "tab_title" in props


@pytest.mark.asyncio
async def test_storage_and_wal():
    with tempfile.TemporaryDirectory() as tmp:
        db_file = Path(tmp) / "test.db"
        storage = Storage(db_file, preset="eco")
        storage.start()

        await storage.add_task("task_1", "https://example.com/file.zip", tmp, "file.zip")
        t = await storage.get_task("task_1")
        assert t is not None
        assert t["id"] == "task_1"
        assert t["status"] == "pending"

        await storage.update_task_status("task_1", "active", 50.0)
        t2 = await storage.get_task("task_1")
        assert t2["status"] == "active"
        assert t2["progress"] == 50.0

        tasks = await storage.list_tasks()
        assert len(tasks) == 1

        await storage.close()


def test_disk_manager_preallocate():
    with tempfile.TemporaryDirectory() as tmp:
        part = DiskManager.get_part_path(Path(tmp) / "test.bin")
        assert part.name == "test.bin.nxpart"

        with open(part, "wb") as f:
            assert DiskManager.preallocate(f, 1024 * 1024) is True
        
        assert part.stat().st_size >= 1024 * 1024
        final = DiskManager.atomic_finish(part, Path(tmp) / "test.bin")
        assert final.exists()
        assert not part.exists()


@pytest.mark.asyncio
async def test_token_bucket():
    tb = TokenBucket(rate_bytes_per_sec=10000)
    await tb.consume(100)


def test_sidecar_manager():
    sm = SidecarManager()
    scan = sm.scan_all()
    assert "aria2c" in scan
    assert "ffmpeg" in scan
    assert "yt-dlp" in scan
    assert "N_m3u8DL-RE" in scan
    assert "gallery-dl" in scan


@pytest.mark.asyncio
async def test_rpc_server():
    rpc = RPCServer(host="127.0.0.1", port=0)
    await rpc.start()
    port = rpc._server.sockets[0].getsockname()[1]

    async with connect(f"ws://127.0.0.1:{port}") as websocket:
        # Auth fallida
        await websocket.send('{"jsonrpc": "2.0", "method": "auth", "params": ["invalid_token"], "id": "1"}')
        resp = await websocket.recv()
        assert "Unauthorized" in resp

        # Auth exitosa
        payload = json.dumps({"jsonrpc": "2.0", "method": "auth", "params": [rpc.token], "id": "2"})
        await websocket.send(payload)
        resp = await websocket.recv()
        assert "true" in resp or "authenticated" in resp

        # Ping
        await websocket.send('{"jsonrpc": "2.0", "method": "system.ping", "id": "3"}')
        resp = await websocket.recv()
        assert "pong" in resp

    await rpc.stop()
