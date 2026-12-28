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
        .unwrap_or_else(|| "udm.db".to_string());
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
        let db = tmp.path().join("udm.db");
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
        let db = tmp.path().join("udm.db");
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
    fn corrupt_database_is_backed_up_and_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("udm.db");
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
            .filter(|name| name.starts_with("udm.db.corrupt-"))
            .collect();
        assert_eq!(backups.len(), 1, "got: {backups:?}");
    }

    #[test]
    fn truncating_corrupt_database_is_backed_up() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("udm.db");
        fs::write(&db, b"SQLite format 3\0garbage").unwrap();
        let conn = open_db(&db).unwrap();
        let integrity: String = conn
            .query_row("PRAGMA integrity_check;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(integrity, "ok");
        assert!(fs::read_dir(tmp.path()).unwrap().flatten().any(|e| e
            .file_name()
            .to_string_lossy()
            .starts_with("udm.db.corrupt-")));
    }
}
