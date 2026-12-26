"""Almacenamiento transaccional en SQLite con modo WAL y presets de rendimiento."""
import asyncio
import sqlite3
import threading
from dataclasses import dataclass
from pathlib import Path
from typing import Any


@dataclass
class PerformancePreset:
    name: str
    buffer_bytes: int
    checkpoint_interval_sec: float
    sync_mode: str  # NORMAL, FULL


PRESETS = {
    "eco": PerformancePreset("eco", 16 * 1024 * 1024, 2.0, "NORMAL"),
    "balanced": PerformancePreset("balanced", 64 * 1024 * 1024, 5.0, "NORMAL"),
    "turbo": PerformancePreset("turbo", 256 * 1024 * 1024, 10.0, "OFF"),
}


class Storage:
    def __init__(self, db_path: Path | str, preset: str = "balanced") -> None:
        self.db_path = Path(db_path)
        self.preset = PRESETS.get(preset, PRESETS["balanced"])
        self._loop = asyncio.get_event_loop()
        self._thread: threading.Thread | None = None
        self._stop_event = threading.Event()
        self._ready = threading.Event()

    def start(self) -> None:
        self.db_path.parent.mkdir(parents=True, exist_ok=True)
        self._thread = threading.Thread(target=self._worker, daemon=True)
        self._thread.start()
        self._ready.wait(timeout=5.0)

    def _worker(self) -> None:
        try:
            conn = sqlite3.connect(str(self.db_path), check_same_thread=False)
            conn.row_factory = sqlite3.Row
            cur = conn.cursor()
            cur.execute("PRAGMA journal_mode=WAL;")
            cur.execute(f"PRAGMA synchronous={self.preset.sync_mode};")
            cur.execute("""
                CREATE TABLE IF NOT EXISTS tasks (
                    id TEXT PRIMARY KEY,
                    url TEXT NOT NULL,
                    dest_dir TEXT NOT NULL,
                    filename TEXT NOT NULL,
                    status TEXT NOT NULL,
                    progress REAL DEFAULT 0.0,
                    total_bytes INTEGER DEFAULT 0,
                    downloaded_bytes INTEGER DEFAULT 0,
                    created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
                );
            """)
            cur.execute("""
                CREATE TABLE IF NOT EXISTS segments (
                    task_id TEXT,
                    segment_index INTEGER,
                    start_byte INTEGER,
                    end_byte INTEGER,
                    current_byte INTEGER,
                    status TEXT,
                    PRIMARY KEY (task_id, segment_index)
                );
            """)
            cur.execute("""
                CREATE TABLE IF NOT EXISTS engine_state (
                    task_id TEXT PRIMARY KEY,
                    payload TEXT NOT NULL
                );
            """)
            # Versión del esquema SQLite para migraciones futuras (rusqlite en Rust v3).
            cur.execute("PRAGMA user_version = 1;")
            conn.commit()
            self._ready.set()

            while not self._stop_event.is_set():
                self._stop_event.wait(timeout=0.1)
            conn.close()
        except sqlite3.Error:
            pass

    async def add_task(self, task_id: str, url: str, dest_dir: str, filename: str) -> None:
        def _sync_add() -> None:
            conn = sqlite3.connect(str(self.db_path))
            try:
                cur = conn.cursor()
                cur.execute(
                    "INSERT OR REPLACE INTO tasks (id, url, dest_dir, filename, status) VALUES (?, ?, ?, ?, ?)",
                    (task_id, url, str(dest_dir), filename, "pending"),
                )
                conn.commit()
            finally:
                conn.close()
        await asyncio.to_thread(_sync_add)

    async def get_task(self, task_id: str) -> dict[str, Any] | None:
        def _sync_get() -> dict[str, Any] | None:
            conn = sqlite3.connect(str(self.db_path))
            try:
                conn.row_factory = sqlite3.Row
                cur = conn.cursor()
                cur.execute("SELECT * FROM tasks WHERE id = ?", (task_id,))
                row = cur.fetchone()
                return dict(row) if row else None
            finally:
                conn.close()
        return await asyncio.to_thread(_sync_get)

    async def update_task_status(self, task_id: str, status: str, progress: float = 0.0) -> None:
        def _sync_update() -> None:
            conn = sqlite3.connect(str(self.db_path))
            try:
                cur = conn.cursor()
                cur.execute(
                    "UPDATE tasks SET status = ?, progress = ? WHERE id = ?",
                    (status, progress, task_id),
                )
                conn.commit()
            finally:
                conn.close()
        await asyncio.to_thread(_sync_update)

    async def list_tasks(self) -> list[dict[str, Any]]:
        def _sync_list() -> list[dict[str, Any]]:
            conn = sqlite3.connect(str(self.db_path))
            try:
                conn.row_factory = sqlite3.Row
                cur = conn.cursor()
                cur.execute("SELECT * FROM tasks ORDER BY created_at DESC")
                return [dict(r) for r in cur.fetchall()]
            finally:
                conn.close()
        return await asyncio.to_thread(_sync_list)

    async def save_engine_state(self, task_id: str, payload: dict[str, Any]) -> None:
        import json

        serialized = json.dumps(payload)

        def _sync_save() -> None:
            conn = sqlite3.connect(str(self.db_path))
            try:
                conn.execute("PRAGMA journal_mode=WAL;")
                conn.execute("PRAGMA synchronous=NORMAL;")
                conn.execute(
                    "INSERT OR REPLACE INTO engine_state (task_id, payload) VALUES (?, ?)",
                    (task_id, serialized),
                )
                conn.commit()
            finally:
                conn.close()
        await asyncio.to_thread(_sync_save)

    async def load_engine_state(self, task_id: str) -> dict[str, Any] | None:
        import json

        def _sync_load() -> dict[str, Any] | None:
            conn = sqlite3.connect(str(self.db_path))
            try:
                cur = conn.execute("SELECT payload FROM engine_state WHERE task_id = ?", (task_id,))
                row = cur.fetchone()
                if not row:
                    return None
                data: dict[str, Any] = json.loads(row[0])
                return data
            finally:
                conn.close()
        return await asyncio.to_thread(_sync_load)

    async def close(self) -> None:
        self._stop_event.set()
        if self._thread and self._thread.is_alive():
            self._thread.join(timeout=2.0)
