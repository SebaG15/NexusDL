"""Tests unitarios e integración para Runtime State y Servidor RPC WebSocket en Aria2DM."""

import json
import os
import stat
import tempfile
from pathlib import Path

import pytest
import websockets

from core.main import Daemon
from core.runtime_state import (
    RuntimeState,
    get_runtime_state_path,
    read_runtime_state,
    remove_runtime_state,
    write_runtime_state,
)


def test_runtime_state_write_read_permissions(tmp_path: Path) -> None:
    state_file = tmp_path / "runtime_state.json"
    state = RuntimeState(
        host="127.0.0.1",
        port=6815,
        token="test_secret_token_12345",
        pid=os.getpid(),
        version="1.0.0",
    )

    written_path = write_runtime_state(state, path=state_file)
    assert written_path == state_file
    assert state_file.exists()

    if os.name == "posix":
        file_stat = os.stat(state_file)
        mode = stat.S_IMODE(file_stat.st_mode)
        assert mode == 0o600

    loaded = read_runtime_state(state_file)
    assert loaded is not None
    assert loaded.host == "127.0.0.1"
    assert loaded.port == 6815
    assert loaded.token == "test_secret_token_12345"
    assert loaded.pid == os.getpid()
    assert loaded.version == "1.0.0"


def test_runtime_state_validation_invalid_token_or_port(tmp_path: Path) -> None:
    state_file = tmp_path / "runtime_state.json"

    with pytest.raises(ValueError, match="Token must not be empty"):
        write_runtime_state(
            RuntimeState(host="127.0.0.1", port=6800, token="", pid=os.getpid()),
            path=state_file,
        )

    with pytest.raises(ValueError, match="Port must be > 0"):
        write_runtime_state(
            RuntimeState(host="127.0.0.1", port=0, token="valid_token", pid=os.getpid()),
            path=state_file,
        )

    # Manual creation of invalid json files to verify read_runtime_state validation & cleanup
    state_file.write_text(json.dumps({"host": "127.0.0.1", "port": 6800, "token": ""}))
    assert read_runtime_state(state_file) is None
    assert not state_file.exists()

    state_file.write_text(json.dumps({"host": "127.0.0.1", "port": -1, "token": "valid_token"}))
    assert read_runtime_state(state_file) is None
    assert not state_file.exists()


def test_runtime_state_stale_pid(tmp_path: Path) -> None:
    state_file = tmp_path / "runtime_state.json"
    # Process ID 9999999 is assumed non-existent
    state_file.write_text(
        json.dumps(
            {
                "host": "127.0.0.1",
                "port": 6800,
                "token": "valid_token_123",
                "pid": 9999999,
                "version": "1.0.0",
            }
        )
    )

    loaded = read_runtime_state(state_file)
    assert loaded is None
    assert not state_file.exists()


def test_runtime_state_remove_expected_pid(tmp_path: Path) -> None:
    state_file = tmp_path / "runtime_state.json"
    state = RuntimeState(
        host="127.0.0.1",
        port=6810,
        token="my_test_token_abc",
        pid=os.getpid(),
    )
    write_runtime_state(state, path=state_file)

    # Attempt removal with mismatched PID (should NOT remove)
    remove_runtime_state(path=state_file, expected_pid=os.getpid() + 999)
    assert state_file.exists()

    # Removal with matching PID (should remove)
    remove_runtime_state(path=state_file, expected_pid=os.getpid())
    assert not state_file.exists()


@pytest.mark.asyncio
async def test_daemon_rpc_lifecycle_and_all_exposed_methods() -> None:
    with tempfile.TemporaryDirectory() as tmp_dir:
        db_path = Path(tmp_dir) / "test_aria2dm.db"
        daemon = Daemon(db_path=db_path, port=0)

        await daemon.start()

        state_path = get_runtime_state_path()
        assert state_path.exists()

        state = read_runtime_state(state_path)
        assert state is not None
        assert state.port > 0
        assert state.token != ""
        assert state.pid == os.getpid()

        ws_url = f"ws://127.0.0.1:{state.port}"

        async with websockets.connect(ws_url) as ws:
            # 1. Auth method
            await ws.send(json.dumps({"jsonrpc": "2.0", "method": "auth", "params": [state.token], "id": 1}))
            auth_res = json.loads(await ws.recv())
            assert auth_res.get("result", {}).get("authenticated") is True

            # 2. ping method
            await ws.send(json.dumps({"jsonrpc": "2.0", "method": "ping", "params": [], "id": 2}))
            res = json.loads(await ws.recv())
            assert res.get("result") == "pong"

            # 3. task.add method
            task_payload = {"id": "task_1", "url": "https://example.com/file.zip", "dest_dir": "/tmp", "filename": "file.zip"}
            await ws.send(json.dumps({"jsonrpc": "2.0", "method": "task.add", "params": task_payload, "id": 3}))
            res = json.loads(await ws.recv())
            assert res.get("result", {}).get("task_id") == "task_1"
            assert res.get("result", {}).get("status") == "added"

            # 4. task.list method
            await ws.send(json.dumps({"jsonrpc": "2.0", "method": "task.list", "params": [], "id": 4}))
            res = json.loads(await ws.recv())
            tasks = res.get("result", [])
            assert len(tasks) == 1
            assert tasks[0]["id"] == "task_1"

            # 5. task.status method
            await ws.send(json.dumps({"jsonrpc": "2.0", "method": "task.status", "params": {"id": "task_1"}, "id": 5}))
            res = json.loads(await ws.recv())
            assert res.get("result", {}).get("task_id") == "task_1"

            # 6. task.pause method
            await ws.send(json.dumps({"jsonrpc": "2.0", "method": "task.pause", "params": {"id": "task_1"}, "id": 6}))
            res = json.loads(await ws.recv())
            assert res.get("result", {}).get("status") == "paused"

            # 7. task.resume method
            await ws.send(json.dumps({"jsonrpc": "2.0", "method": "task.resume", "params": {"id": "task_1"}, "id": 7}))
            res = json.loads(await ws.recv())
            assert res.get("result", {}).get("status") == "active"

            # 8. task.refresh_source method
            refresh_payload = {"id": "task_1", "url": "https://example.com/file_v2.zip"}
            await ws.send(json.dumps({"jsonrpc": "2.0", "method": "task.refresh_source", "params": refresh_payload, "id": 8}))
            res = json.loads(await ws.recv())
            assert res.get("result", {}).get("status") == "source_refreshed"

            # 9. router.explain method
            await ws.send(json.dumps({"jsonrpc": "2.0", "method": "router.explain", "params": {"url": "https://example.com/test.mp4"}, "id": 9}))
            res = json.loads(await ws.recv())
            assert "engine" in res.get("result", {})
            assert "reason" in res.get("result", {})

            # 10. sidecars.status method
            await ws.send(json.dumps({"jsonrpc": "2.0", "method": "sidecars.status", "params": [], "id": 10}))
            res = json.loads(await ws.recv())
            assert isinstance(res.get("result"), dict)

            # 11. speed_limit.set method
            await ws.send(json.dumps({"jsonrpc": "2.0", "method": "speed_limit.set", "params": {"limit": 1048576}, "id": 11}))
            res = json.loads(await ws.recv())
            assert res.get("result", {}).get("limit") == 1048576

            # 12. preset.set method
            await ws.send(json.dumps({"jsonrpc": "2.0", "method": "preset.set", "params": {"preset": "fast"}, "id": 12}))
            res = json.loads(await ws.recv())
            assert res.get("result", {}).get("preset") == "fast"

            # 13. task.cancel method
            await ws.send(json.dumps({"jsonrpc": "2.0", "method": "task.cancel", "params": {"id": "task_1"}, "id": 13}))
            res = json.loads(await ws.recv())
            assert res.get("result", {}).get("status") == "error"

        await daemon.stop()

        assert not state_path.exists()
