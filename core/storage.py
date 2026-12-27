"""Almacenamiento transaccional en SQLite con modo WAL y presets de rendimiento."""
import asyncio
import logging
import sqlite3
import threading
from dataclasses import dataclass
from datetime import UTC, datetime
from pathlib import Path
from typing import Any

logger = logging.getLogger("aria2dm.storage")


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

# Columnas esperadas para migrar bases antiguas sin perder historial.
_EXPECTED_COLUMNS: dict[str, dict[str, str]] = {
    "tasks": {
        "id": "TEXT",
        "url": "TEXT",
        "dest_dir": "TEXT",
        "filename": "TEXT",
        "status": "TEXT",
        "progress": "REAL DEFAULT 0.0",
        "total_bytes": "INTEGER DEFAULT 0",
        "downloaded_bytes": "INTEGER DEFAULT 0",
        "created_at": "TIMESTAMP",
        "engine": "TEXT DEFAULT ''",
        "engine_chain": "TEXT DEFAULT ''",
        "error_message": "TEXT DEFAULT ''",
        "headers_json": "TEXT DEFAULT '{}'",
    },
    "segments": {
        "task_id": "TEXT",
        "segment_index": "INTEGER",
        "start_byte": "INTEGER",
        "end_byte": "INTEGER",
        "current_byte": "INTEGER",
        "status": "TEXT",
    },
    "engine_state": {
        "task_id": "TEXT",
        "payload": "TEXT",
    },
}


def _quarantine_db(db_path: Path) -> Path | None:
    """Conserva una BD dañada como `*.corrupt-<fecha>` (no borra historial)."""
    if not db_path.exists():
        return None
    stamp = datetime.now(UTC).strftime("%Y%m%d-%H%M%S")
    target = db_path.with_name(f"{db_path.name}.corrupt-{stamp}")
    counter = 1
    while target.exists():
        target = db_path.with_name(f"{db_path.name}.corrupt-{stamp}-{counter}")
        counter += 1
    try:
        db_path.replace(target)
    except OSError as exc:
        logger.error("No se pudo apartar la BD dañada %s: %s", db_path, exc)
        return None
    for suffix in ("-wal", "-shm"):
        sidecar = Path(f"{db_path}{suffix}")
        if sidecar.exists():
            try:
                sidecar.replace(Path(f"{target}{suffix}"))
            except OSError:
                pass
    return target


def _configure_connection(conn: sqlite3.Connection, preset: PerformancePreset) -> None:
    """Valida integridad, crea tablas y migra columnas faltantes sin perder filas."""
    integrity = conn.execute("PRAGMA integrity_check").fetchone()
    if not integrity or str(integrity[0]).lower() != "ok":
        raise sqlite3.DatabaseError(f"integrity_check falló: {integrity}")
    conn.row_factory = sqlite3.Row
    cur = conn.cursor()
    cur.execute("PRAGMA journal_mode=WAL;")
    cur.execute(f"PRAGMA synchronous={preset.sync_mode};")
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
    for table, columns in _EXPECTED_COLUMNS.items():
        existing = {str(row[1]) for row in cur.execute(f"PRAGMA table_info({table})").fetchall()}
        for column, ddl in columns.items():
            if column not in existing:
                cur.execute(f"ALTER TABLE {table} ADD COLUMN {column} {ddl}")
                logger.info("Migrada columna %s.%s en %s", table, column, conn.execute("PRAGMA database_list").fetchone()[2])
    # Versión del esquema SQLite para migraciones futuras (rusqlite en Rust v3).
    cur.execute("PRAGMA user_version = 1;")
    conn.commit()


class Storage:
    def __init__(self, db_path: Path | str, preset: str = "balanced") -> None:
        self.db_path = Path(db_path)
        self.preset = PRESETS.get(preset, PRESETS["balanced"])
        self._loop = asyncio.get_event_loop()
        self._thread: threading.Thread | None = None
        self._stop_event = threading.Event()
        self._ready = threading.Event()
        self.recovered_from: Path | None = None

    def start(self) -> None:
        self.db_path.parent.mkdir(parents=True, exist_ok=True)
        self._thread = threading.Thread(target=self._worker, daemon=True)
        self._thread.start()
        self._ready.wait(timeout=5.0)

    def _worker(self) -> None:
        conn: sqlite3.Connection | None = None
        try:
            for attempt in range(2):
                try:
                    conn = sqlite3.connect(str(self.db_path), check_same_thread=False)
                    _configure_connection(conn, self.preset)
                    break
                except sqlite3.Error as exc:
                    if conn is not None:
                        try:
                            conn.close()
                        except sqlite3.Error:
                            pass
                        conn = None
                    if attempt == 0:
                        quarantined = _quarantine_db(self.db_path)
                        if quarantined is not None:
                            self.recovered_from = quarantined
                            logger.warning(
                                "BD dañada o incompatible apartada en %s; se crea una base nueva: %s",
                                quarantined,
                                exc,
                            )
                            continue
                    logger.error("No se pudo inicializar la BD %s: %s", self.db_path, exc)
                    return
            assert conn is not None
            self._ready.set()
            while not self._stop_event.is_set():
                self._stop_event.wait(timeout=0.1)
            conn.close()
        finally:
            self._ready.set()

    async def add_task(
        self,
        task_id: str,
        url: str,
        dest_dir: str,
        filename: str,
        *,
        headers: dict[str, str] | None = None,
    ) -> None:
        import json

        def _sync_add() -> None:
            conn = sqlite3.connect(str(self.db_path))
            try:
                cur = conn.cursor()
                cur.execute(
                    "INSERT OR REPLACE INTO tasks (id, url, dest_dir, filename, status, headers_json) "
                    "VALUES (?, ?, ?, ?, ?, ?)",
                    (task_id, url, str(dest_dir), filename, "pending", json.dumps(headers or {})),
                )
                conn.commit()
            finally:
                conn.close()
        await asyncio.to_thread(_sync_add)

    async def update_task_fields(self, task_id: str, **fields: Any) -> None:
        """Actualiza campos permitidos de una tarea (motor, cadena, error, progreso...)."""
        allowed = {
            "status",
            "progress",
            "total_bytes",
            "downloaded_bytes",
            "engine",
            "engine_chain",
            "error_message",
            "filename",
            "dest_dir",
            "url",
        }
        updates = {k: v for k, v in fields.items() if k in allowed}
        if not updates:
            return

        def _sync_fields() -> None:
            conn = sqlite3.connect(str(self.db_path))
            try:
                assignments = ", ".join(f"{k} = ?" for k in updates)
                conn.execute(
                    f"UPDATE tasks SET {assignments} WHERE id = ?",
                    (*updates.values(), task_id),
                )
                conn.commit()
            finally:
                conn.close()
        await asyncio.to_thread(_sync_fields)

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
