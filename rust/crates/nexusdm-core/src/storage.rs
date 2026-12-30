//! SQLite storage: bundled SQLite, WAL journal, schema version 1 and
//! `integrity_check` with an automatic `.corrupt-*` backup.

use crate::models::Task;
use rusqlite::{params, Connection, OptionalExtension};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const SCHEMA_VERSION: u32 = 1;
const BUSY_TIMEOUT_MS: u64 = 5_000;

#[derive(Debug)]
pub enum StorageError {
    Sqlite(rusqlite::Error),
    Io(io::Error),
    UnsupportedSchema(u32),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StorageError::Sqlite(err) => write!(f, "error de SQLite: {err}"),
            StorageError::Io(err) => write!(f, "error de E/S: {err}"),
            StorageError::UnsupportedSchema(version) => write!(
                f,
                "versión de esquema no soportada: {version} (máximo {SCHEMA_VERSION})"
            ),
        }
    }
}

impl std::error::Error for StorageError {}

impl From<rusqlite::Error> for StorageError {
    fn from(value: rusqlite::Error) -> Self {
        StorageError::Sqlite(value)
    }
}

impl From<io::Error> for StorageError {
    fn from(value: io::Error) -> Self {
        StorageError::Io(value)
    }
}

const SCHEMA_V1: &str = r#"
CREATE TABLE IF NOT EXISTS tasks (
    id TEXT PRIMARY KEY NOT NULL,
    url TEXT NOT NULL,
    filename TEXT NOT NULL,
    dest_dir TEXT NOT NULL,
    status TEXT NOT NULL,
    total_bytes INTEGER NOT NULL DEFAULT 0,
    downloaded_bytes INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_tasks_status ON tasks(status);
CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS task_files (
    task_id TEXT PRIMARY KEY NOT NULL,
    url TEXT NOT NULL,
    final_url TEXT NOT NULL,
    filename TEXT NOT NULL,
    dest_dir TEXT NOT NULL,
    part_path TEXT NOT NULL,
    total_bytes INTEGER NOT NULL,
    downloaded_bytes INTEGER NOT NULL,
    etag TEXT,
    last_modified TEXT,
    content_type TEXT,
    status TEXT NOT NULL,
    single_stream INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS task_segments (
    task_id TEXT NOT NULL,
    idx INTEGER NOT NULL,
    start INTEGER NOT NULL,
    end INTEGER NOT NULL,
    cursor INTEGER NOT NULL,
    PRIMARY KEY (task_id, idx)
);
PRAGMA user_version = 1;
"#;

/// Opens (and creates or repairs) the SQLite database at `path`.
pub fn open_db(path: &Path) -> Result<Connection, StorageError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let mut conn = match Connection::open(path) {
        Ok(conn) => conn,
        Err(err) => {
            // Unreadable file: back it up and start with a fresh database.
            backup_corrupt(path, &err.to_string())?;
            Connection::open(path)?
        }
    };

    let integrity = conn
        .query_row("PRAGMA integrity_check;", [], |row| row.get::<_, String>(0))
        .unwrap_or_else(|err| format!("error: {err}"));

    if !integrity.eq_ignore_ascii_case("ok") {
        drop(conn);
        backup_corrupt(path, &integrity)?;
        conn = Connection::open(path)?;
    }

    conn.busy_timeout(Duration::from_millis(BUSY_TIMEOUT_MS))?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;",
    )?;

    let version: u32 = conn.query_row("PRAGMA user_version;", [], |row| row.get(0))?;
    match version {
        0 => {
            let tx = conn.transaction()?;
            tx.execute_batch(SCHEMA_V1)?;
            tx.commit()?;
        }
        SCHEMA_VERSION => {
            conn.execute_batch(SCHEMA_V1)?;
        }
        other => return Err(StorageError::UnsupportedSchema(other)),
    }

    Ok(conn)
}

/// Moves a corrupt database (and its WAL/SHM companions) to
/// `<name>.corrupt-<timestamp>` and returns the backup path.
pub fn backup_corrupt(path: &Path, reason: &str) -> Result<Option<PathBuf>, StorageError> {
    if !path.exists() {
        return Ok(None);
    }
    let backup = corrupt_backup_path(path);
    let _ = reason;
    if fs::rename(path, &backup).is_err() {
        fs::copy(path, &backup)?;
        fs::remove_file(path)?;
    }
    for suffix in ["-wal", "-shm"] {
        let sidecar = companion_path(path, suffix);
        if sidecar.exists() {
            let backup_sidecar = companion_path(&backup, suffix);
            if fs::rename(&sidecar, &backup_sidecar).is_err() {
                let _ = fs::copy(&sidecar, &backup_sidecar);
                let _ = fs::remove_file(&sidecar);
            }
        }
    }
    Ok(Some(backup))
}

fn companion_path(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

fn corrupt_backup_path(path: &Path) -> PathBuf {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let base_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "nexusdm.db".to_string());
    let mut attempt = 0u32;
    loop {
        let suffix = if attempt == 0 {
            format!("{millis}")
        } else {
            format!("{millis}-{attempt}")
        };
        let candidate = path.with_file_name(format!("{base_name}.corrupt-{suffix}"));
        if !candidate.exists() {
            return candidate;
        }
        attempt += 1;
    }
}

/// One byte range of a download checkpoint (`[start, end)` half-open).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSegment {
    pub start: u64,
    pub end: u64,
    pub cursor: u64,
}

/// Durable state of an in-progress or paused download, stored in SQLite WAL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    pub task_id: String,
    pub url: String,
    pub final_url: String,
    pub filename: String,
    pub dest_dir: String,
    pub part_path: String,
    pub total_bytes: u64,
    pub downloaded_bytes: u64,
    /// Strong ETag only (weak ETags are never persisted for `If-Range`).
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub content_type: Option<String>,
    /// `downloading`, `paused`, `expired_link` or `completed`.
    pub status: String,
    pub single_stream: bool,
    pub segments: Vec<StoredSegment>,
}

/// Persists a checkpoint atomically: task row, task_files row and all segments.
pub fn save_checkpoint(conn: &Connection, cp: &Checkpoint) -> Result<(), StorageError> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "INSERT INTO task_files (task_id, url, final_url, filename, dest_dir, part_path,
             total_bytes, downloaded_bytes, etag, last_modified, content_type, status, single_stream)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
         ON CONFLICT(task_id) DO UPDATE SET
             url = excluded.url,
             final_url = excluded.final_url,
             filename = excluded.filename,
             dest_dir = excluded.dest_dir,
             part_path = excluded.part_path,
             total_bytes = excluded.total_bytes,
             downloaded_bytes = excluded.downloaded_bytes,
             etag = excluded.etag,
             last_modified = excluded.last_modified,
             content_type = excluded.content_type,
             status = excluded.status,
             single_stream = excluded.single_stream",
        params![
            cp.task_id,
            cp.url,
            cp.final_url,
            cp.filename,
            cp.dest_dir,
            cp.part_path,
            cp.total_bytes as i64,
            cp.downloaded_bytes as i64,
            cp.etag,
            cp.last_modified,
            cp.content_type,
            cp.status,
            if cp.single_stream { 1_i64 } else { 0_i64 },
        ],
    )?;
    tx.execute(
        "DELETE FROM task_segments WHERE task_id = ?1",
        params![cp.task_id],
    )?;
    {
        let mut stmt = tx.prepare(
            "INSERT INTO task_segments (task_id, idx, start, end, cursor) VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        for (idx, seg) in cp.segments.iter().enumerate() {
            stmt.execute(params![
                cp.task_id,
                idx as i64,
                seg.start as i64,
                seg.end as i64,
                seg.cursor as i64,
            ])?;
        }
    }
    let task = Task {
        id: cp.task_id.clone(),
        url: cp.url.clone(),
        filename: cp.filename.clone(),
        dest_dir: cp.dest_dir.clone(),
        status: cp.status.clone(),
        total_bytes: cp.total_bytes,
        downloaded_bytes: cp.downloaded_bytes,
    };
    upsert_task(&tx, &task)?;
    tx.commit()?;
    Ok(())
}

/// Loads a checkpoint and its segments, if present.
pub fn load_checkpoint(
    conn: &Connection,
    task_id: &str,
) -> Result<Option<Checkpoint>, StorageError> {
    let row = conn
        .query_row(
            "SELECT task_id, url, final_url, filename, dest_dir, part_path, total_bytes,
                    downloaded_bytes, etag, last_modified, content_type, status, single_stream
             FROM task_files WHERE task_id = ?1",
            params![task_id],
            |row| {
                Ok(Checkpoint {
                    task_id: row.get(0)?,
                    url: row.get(1)?,
                    final_url: row.get(2)?,
                    filename: row.get(3)?,
                    dest_dir: row.get(4)?,
                    part_path: row.get(5)?,
                    total_bytes: row.get::<_, i64>(6)?.max(0) as u64,
                    downloaded_bytes: row.get::<_, i64>(7)?.max(0) as u64,
                    etag: row.get(8)?,
                    last_modified: row.get(9)?,
                    content_type: row.get(10)?,
                    status: row.get(11)?,
                    single_stream: row.get::<_, i64>(12)? != 0,
                    segments: Vec::new(),
                })
            },
        )
        .optional()?;
    let Some(mut cp) = row else {
        return Ok(None);
    };
    let mut stmt = conn.prepare(
        "SELECT start, end, cursor FROM task_segments WHERE task_id = ?1 ORDER BY idx ASC",
    )?;
    let segments = stmt.query_map(params![task_id], |row| {
        Ok(StoredSegment {
            start: row.get::<_, i64>(0)?.max(0) as u64,
            end: row.get::<_, i64>(1)?.max(0) as u64,
            cursor: row.get::<_, i64>(2)?.max(0) as u64,
        })
    })?;
    for seg in segments {
        cp.segments.push(seg?);
    }
    Ok(Some(cp))
}

/// Removes a checkpoint and its segments (after completion).
pub fn delete_checkpoint(conn: &Connection, task_id: &str) -> Result<(), StorageError> {
    conn.execute(
        "DELETE FROM task_segments WHERE task_id = ?1",
        params![task_id],
    )?;
    conn.execute(
        "DELETE FROM task_files WHERE task_id = ?1",
        params![task_id],
    )?;
    Ok(())
}

/// Removes a task row from `tasks` (and its checkpoint if any).
pub fn delete_task(conn: &Connection, id: &str) -> Result<(), StorageError> {
    delete_checkpoint(conn, id)?;
    conn.execute("DELETE FROM tasks WHERE id = ?1", params![id])?;
    Ok(())
}

/// Removes every completed task from `tasks` and returns how many were removed.
pub fn clear_completed_tasks(conn: &Connection) -> Result<usize, StorageError> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "DELETE FROM task_segments WHERE task_id IN (SELECT id FROM tasks WHERE status = 'completed')",
        [],
    )?;
    tx.execute(
        "DELETE FROM task_files WHERE task_id IN (SELECT id FROM tasks WHERE status = 'completed')",
        [],
    )?;
    let removed = tx.execute("DELETE FROM tasks WHERE status = 'completed'", [])?;
    tx.commit()?;
    Ok(removed)
}

/// Reads a settings value.
pub fn get_setting(conn: &Connection, key: &str) -> Result<Option<String>, StorageError> {
    let value = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            params![key],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    Ok(value)
}

/// Writes a settings value.
pub fn set_setting(conn: &Connection, key: &str, value: &str) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

/// Inserts or replaces a task.
pub fn upsert_task(conn: &Connection, task: &Task) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO tasks (id, url, filename, dest_dir, status, total_bytes, downloaded_bytes)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(id) DO UPDATE SET
             url = excluded.url,
             filename = excluded.filename,
             dest_dir = excluded.dest_dir,
             status = excluded.status,
             total_bytes = excluded.total_bytes,
             downloaded_bytes = excluded.downloaded_bytes",
        params![
            task.id,
            task.url,
            task.filename,
            task.dest_dir,
            task.status,
            task.total_bytes as i64,
            task.downloaded_bytes as i64,
        ],
    )?;
    Ok(())
}

/// Reads a single task by id.
pub fn get_task(conn: &Connection, id: &str) -> Result<Option<Task>, StorageError> {
    let task = conn
        .query_row(
            "SELECT id, url, filename, dest_dir, status, total_bytes, downloaded_bytes
             FROM tasks WHERE id = ?1",
            params![id],
            row_to_task,
        )
        .optional()?;
    Ok(task)
}

/// Lists every task in insertion order.
pub fn list_tasks(conn: &Connection) -> Result<Vec<Task>, StorageError> {
    let mut stmt = conn.prepare(
        "SELECT id, url, filename, dest_dir, status, total_bytes, downloaded_bytes
         FROM tasks ORDER BY rowid ASC",
    )?;
    let rows = stmt.query_map([], row_to_task)?;
    let mut tasks = Vec::new();
    for row in rows {
        tasks.push(row?);
    }
    Ok(tasks)
}

fn row_to_task(row: &rusqlite::Row<'_>) -> rusqlite::Result<Task> {
    Ok(Task {
        id: row.get(0)?,
        url: row.get(1)?,
        filename: row.get(2)?,
        dest_dir: row.get(3)?,
        status: row.get(4)?,
        total_bytes: row.get::<_, i64>(5)?.max(0) as u64,
        downloaded_bytes: row.get::<_, i64>(6)?.max(0) as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_task(id: &str) -> Task {
        Task {
            id: id.to_string(),
            url: "https://example.com/file.zip".to_string(),
            filename: "file.zip".to_string(),
            dest_dir: "/home/user/Downloads".to_string(),
            status: "queued".to_string(),
            total_bytes: 1024,
            downloaded_bytes: 0,
        }
    }

    #[test]
    fn creates_schema_v1_in_wal_mode_with_clean_integrity() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("nexusdm.db");
        let conn = open_db(&db).expect("db opens");

        let integrity: String = conn
            .query_row("PRAGMA integrity_check;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(integrity, "ok");
        let version: u32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let journal: String = conn
            .query_row("PRAGMA journal_mode;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(journal.to_ascii_lowercase(), "wal");
    }

    #[test]
    fn roundtrips_tasks_and_persists_after_reopen() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("nexusdm.db");
        {
            let conn = open_db(&db).unwrap();
            upsert_task(&conn, &sample_task("t1")).unwrap();
            upsert_task(&conn, &sample_task("t2")).unwrap();
            let mut updated = sample_task("t1");
            updated.status = "completed".to_string();
            updated.downloaded_bytes = 1024;
            upsert_task(&conn, &updated).unwrap();
        }
        let conn = open_db(&db).unwrap();
        let tasks = list_tasks(&conn).unwrap();
        assert_eq!(tasks.len(), 2);
        assert_eq!(get_task(&conn, "t1").unwrap().unwrap().status, "completed");
        assert_eq!(get_task(&conn, "missing").unwrap(), None);
    }

    #[test]
    fn checkpoints_roundtrip_segments_and_delete_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("nexusdm.db");
        let conn = open_db(&db).unwrap();
        let cp = Checkpoint {
            task_id: "t1".to_string(),
            url: "https://example.com/file.zip".to_string(),
            final_url: "https://cdn.example.com/file.zip".to_string(),
            filename: "file.zip".to_string(),
            dest_dir: tmp.path().to_string_lossy().to_string(),
            part_path: tmp
                .path()
                .join("file.zip.udmpart")
                .to_string_lossy()
                .to_string(),
            total_bytes: 4096,
            downloaded_bytes: 2048,
            etag: Some("\"v1\"".to_string()),
            last_modified: Some("Wed, 21 Oct 2015 07:28:00 GMT".to_string()),
            content_type: Some("application/zip".to_string()),
            status: "paused".to_string(),
            single_stream: false,
            segments: vec![
                StoredSegment {
                    start: 0,
                    end: 2048,
                    cursor: 2048,
                },
                StoredSegment {
                    start: 2048,
                    end: 4096,
                    cursor: 2048,
                },
            ],
        };
        save_checkpoint(&conn, &cp).unwrap();
        let loaded = load_checkpoint(&conn, "t1").unwrap().unwrap();
        assert_eq!(loaded, cp);
        assert_eq!(get_task(&conn, "t1").unwrap().unwrap().status, "paused");

        delete_checkpoint(&conn, "t1").unwrap();
        assert!(load_checkpoint(&conn, "t1").unwrap().is_none());
    }

    #[test]
    fn corrupt_database_is_backed_up_and_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("nexusdm.db");
        fs::write(&db, b"this is not a valid sqlite database file at all").unwrap();

        let conn = open_db(&db).expect("fresh database must open");
        let version: u32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);

        let backups: Vec<String> = fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|name| name.starts_with("nexusdm.db.corrupt-"))
            .collect();
        assert_eq!(backups.len(), 1, "got: {backups:?}");
    }

    #[test]
    fn truncating_corrupt_database_is_backed_up() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("nexusdm.db");
        fs::write(&db, b"SQLite format 3\0garbage").unwrap();
        let conn = open_db(&db).unwrap();
        let integrity: String = conn
            .query_row("PRAGMA integrity_check;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(integrity, "ok");
        assert!(fs::read_dir(tmp.path()).unwrap().flatten().any(|e| e
            .file_name()
            .to_string_lossy()
            .starts_with("nexusdm.db.corrupt-")));
    }
}
