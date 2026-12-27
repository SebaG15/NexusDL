"""Pruebas de actualización segura: reparar sin borrar datos personales."""
from __future__ import annotations

import json
import os
import sqlite3
import tomllib
from pathlib import Path

import pytest

from core import app_paths
from core.disk_io import DiskManager
from core.engines.native_http_engine import NativeDynamicHttpEngine
from core.runtime_state import read_runtime_state, stop_aria2dm_process
from core.sidecars import SidecarManager
from core.storage import Storage
from core.version import APP_VERSION


def test_app_version_matches_pyproject() -> None:
    with Path("pyproject.toml").open("rb") as fh:
        version = tomllib.load(fh)["project"]["version"]
    assert APP_VERSION == version


def test_runtime_state_non_numeric_pid_is_removed(tmp_path: Path) -> None:
    state_file = tmp_path / "runtime_state.json"
    state_file.write_text(
        json.dumps(
            {
                "host": "127.0.0.1",
                "port": 6810,
                "token": "tok",
                "pid": "not-a-number",
                "version": "1.0.0",
            }
        )
    )
    assert read_runtime_state(state_file) is None
    assert not state_file.exists()


def test_stop_aria2dm_process_ignores_foreign_pid() -> None:
    assert stop_aria2dm_process(os.getpid(), timeout=0.2) is False


@pytest.mark.asyncio
async def test_corrupt_db_is_quarantined_and_app_keeps_working(tmp_path: Path) -> None:
    db = tmp_path / "aria2dm.db"
    db.write_bytes(b"esto no es sqlite " * 200)
    storage = Storage(db, preset="eco")
    storage.start()
    try:
        assert storage.recovered_from is not None
        assert storage.recovered_from.exists()
        assert storage.recovered_from.name.startswith("aria2dm.db.corrupt-")
        await storage.add_task("t-new", "https://example.com/a.bin", str(tmp_path), "a.bin")
        task = await storage.get_task("t-new")
        assert task is not None and task["id"] == "t-new"
    finally:
        await storage.close()


@pytest.mark.asyncio
async def test_old_schema_is_migrated_preserving_history(tmp_path: Path) -> None:
    db = tmp_path / "aria2dm.db"
    conn = sqlite3.connect(str(db))
    try:
        conn.execute(
            "CREATE TABLE tasks (id TEXT PRIMARY KEY, url TEXT, dest_dir TEXT, filename TEXT, status TEXT)"
        )
        conn.execute(
            "INSERT INTO tasks (id, url, dest_dir, filename, status) VALUES (?, ?, ?, ?, ?)",
            ("old-1", "https://example.com/old.zip", str(tmp_path), "old.zip", "complete"),
        )
        conn.commit()
    finally:
        conn.close()

    storage = Storage(db, preset="eco")
    storage.start()
    try:
        assert storage.recovered_from is None
        task = await storage.get_task("old-1")
        assert task is not None
        assert task["status"] == "complete"
        assert task["progress"] == 0.0
        tasks = await storage.list_tasks()
        assert [t["id"] for t in tasks] == ["old-1"]
    finally:
        await storage.close()


def test_legacy_db_migrates_to_stable_data_dir(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    data_dir = tmp_path / "data"
    cwd = tmp_path / "cwd"
    cwd.mkdir()
    legacy = cwd / "aria2dm.db"
    conn = sqlite3.connect(str(legacy))
    try:
        conn.execute(
            "CREATE TABLE tasks (id TEXT PRIMARY KEY, url TEXT, dest_dir TEXT, filename TEXT, status TEXT)"
        )
        conn.execute(
            "INSERT INTO tasks (id, url, dest_dir, filename, status) VALUES ('h1', 'u', 'd', 'f', 'complete')"
        )
        conn.commit()
    finally:
        conn.close()

    monkeypatch.chdir(cwd)
    monkeypatch.setattr(app_paths, "get_app_data_dir", lambda: data_dir)
    target = app_paths.get_default_db_path()
    assert target == data_dir / "aria2dm.db"
    assert target.is_file()
    assert legacy.is_file()  # el original se conserva
    conn = sqlite3.connect(str(target))
    try:
        row = conn.execute("SELECT id FROM tasks").fetchone()
        assert row is not None and row[0] == "h1"
    finally:
        conn.close()


@pytest.mark.asyncio
async def test_restore_corrupt_nxpart_resets_partial(tmp_path: Path) -> None:
    storage = Storage(tmp_path / "state.db", preset="eco")
    storage.start()
    try:
        dest = tmp_path / "dl"
        dest.mkdir()
        part = DiskManager.get_part_path(dest / "file.bin")
        payload = {
            "task_id": "t1",
            "sources": [{"url": "http://example.com/file.bin", "headers": {}}],
            "mirror_urls": [],
            "dest_dir": str(dest),
            "filename": "file.bin",
            "status": "paused",
            "total_bytes": 1000,
            "downloaded_bytes": 500,
            "etag": None,
            "last_modified": None,
            "content_type": None,
            "accept_ranges": True,
            "single_stream": False,
            "expected_hash": None,
            "segments": [
                {"index": 0, "start": 0, "end": 1000, "cursor": 500, "status": "active"}
            ],
        }
        await storage.save_engine_state("t1", payload)

        engine = NativeDynamicHttpEngine(storage=storage, preset="eco")
        # .nxpart ausente con progreso guardado -> reinicio limpio
        restored = await engine.restore("t1")
        assert restored is not None
        assert restored.downloaded_bytes == 0
        assert all(seg.cursor == seg.start for seg in restored.segments)

        # .nxpart más pequeño que el cursor guardado -> se descarta y reinicia
        part.write_bytes(b"x" * 100)
        restored2 = await engine.restore("t1")
        assert restored2 is not None
        assert restored2.downloaded_bytes == 0
        assert all(seg.cursor == seg.start for seg in restored2.segments)
        assert not part.exists()
    finally:
        await storage.close()


@pytest.mark.skipif(os.name == "nt", reason="scripts shell POSIX")
def test_corrupt_user_sidecar_falls_back_to_bundled(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    user_dir = tmp_path / "user-bin"
    bundled_dir = tmp_path / "bundled-bin"
    user_dir.mkdir()
    bundled_dir.mkdir()
    bad = user_dir / "aria2c"
    bad.write_text("#!/bin/sh\nexit 1\n", encoding="utf-8")
    bad.chmod(0o755)
    good = bundled_dir / "aria2c"
    good.write_text("#!/bin/sh\necho 'aria2 version 1.37.0'\n", encoding="utf-8")
    good.chmod(0o755)

    monkeypatch.setattr("core.sidecars.get_user_bin_dir", lambda: user_dir)
    monkeypatch.setattr("core.sidecars.get_bundled_bin_dirs", lambda: [bundled_dir])
    monkeypatch.setattr(SidecarManager, "KNOWN_BINARIES", ["aria2c"])
    SidecarManager._VERIFY_CACHE.clear()
    manager = SidecarManager(custom_search_paths=[])
    path, origin = manager.find_binary_with_origin("aria2c")
    assert path == str(good)
    assert origin == "bundled"

    SidecarManager._VERIFY_CACHE.clear()
    scan = SidecarManager(custom_search_paths=[]).scan_all()
    info = scan["aria2c"]
    assert info.available is True
    assert info.origin == "bundled"
    assert info.path == str(good)
    assert "inválido" in (info.warning or "")
    assert bad.exists()  # el binario de usuario no se borra
    assert SidecarManager._VERIFY_CACHE
