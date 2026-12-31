//! Integration tests for the nexusdm-core public API.

use nexusdm_core::models::{RuntimeState, Task};
use nexusdm_core::native_messaging::NATIVE_HOST_NAME;
use nexusdm_core::runtime_state::{
    self, acquire_single_instance_in, read_state, write_atomic_in, LockError, StateError,
};
use nexusdm_core::{auto_tune, bridge, paths, sanitize, storage};
use serde_json::json;

#[test]
fn auto_tune_never_uses_capped_presets() {
    let hdd = auto_tune::HardwareProfile {
        total_ram_mb: 2048,
        available_ram_mb: 1400,
        disk_kind: auto_tune::DiskKind::Hdd,
        rotational: true,
        cpu_threads: 2,
    };
    let nvme = auto_tune::HardwareProfile {
        total_ram_mb: 32768,
        available_ram_mb: 28000,
        disk_kind: auto_tune::DiskKind::Nvme,
        rotational: false,
        cpu_threads: 16,
    };
    let hdd_cfg = auto_tune::tune(&hdd);
    let nvme_cfg = auto_tune::tune(&nvme);

    assert_eq!(hdd_cfg.writer_threads, 1);
    assert!(hdd_cfg.sequential_flush);
    assert!(hdd_cfg.buffer_bytes <= 16 * auto_tune::MIB);
    assert_eq!(hdd_cfg.speed_limit_bytes_per_sec, 0);

    assert!(nvme_cfg.writer_threads > 1);
    assert!(nvme_cfg.buffer_bytes > hdd_cfg.buffer_bytes);
    assert_eq!(nvme_cfg.speed_limit_bytes_per_sec, 0);
}

#[test]
fn sanitize_always_returns_a_safe_basename() {
    assert_eq!(sanitize::sanitize_filename("../../evil.txt"), "evil.txt");
    assert_eq!(sanitize::sanitize_filename("..\\..\\evil.txt"), "evil.txt");
    assert_eq!(sanitize::sanitize_filename("CON"), "_CON");
    assert_eq!(sanitize::sanitize_filename("a/b/c.txt"), "c.txt");
    for input in ["", "...", "a/b", "NUL", "x:y*z?.bin"] {
        let out = sanitize::sanitize_filename(input);
        assert!(!out.contains('/') && !out.contains('\\'));
        assert!(!out.is_empty());
    }
}

#[test]
fn runtime_state_is_atomic_and_protected_by_expected_pid() {
    let tmp = tempfile::tempdir().unwrap();
    let path = runtime_state::state_path_in(tmp.path());
    let state = RuntimeState {
        host: "127.0.0.1".to_string(),
        port: 47800,
        token: "secret".to_string(),
        pid: 1234,
        version: "3.0.0".to_string(),
    };
    write_atomic_in(&path, &state, 1234).unwrap();
    assert_eq!(read_state(&path).unwrap().unwrap(), state);

    let err = write_atomic_in(&path, &state, 4321).unwrap_err();
    assert!(matches!(
        err,
        StateError::InvalidPid {
            expected: 4321,
            state_pid: 1234
        }
    ));
}

#[test]
fn single_instance_lock_rejects_second_holder() {
    let tmp = tempfile::tempdir().unwrap();
    let lock = acquire_single_instance_in(tmp.path()).unwrap();
    let err = acquire_single_instance_in(tmp.path()).unwrap_err();
    assert!(matches!(err, LockError::AlreadyRunning(pid) if pid == std::process::id()));
    drop(lock);
    acquire_single_instance_in(tmp.path()).unwrap();
}

#[test]
fn storage_persists_tasks_in_wal_database() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join(paths::DB_FILENAME);
    let task = Task {
        id: "task-1".to_string(),
        url: "https://example.com/file.zip".to_string(),
        filename: "file.zip".to_string(),
        dest_dir: tmp.path().join("Downloads").to_string_lossy().to_string(),
        status: "queued".to_string(),
        total_bytes: 4096,
        downloaded_bytes: 0,
    };
    {
        let conn = storage::open_db(&db).unwrap();
        storage::upsert_task(&conn, &task).unwrap();
        let journal: String = conn
            .query_row("PRAGMA journal_mode;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(journal.to_ascii_lowercase(), "wal");
        let version: u32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 1);
    }
    let conn = storage::open_db(&db).unwrap();
    assert_eq!(storage::get_task(&conn, "task-1").unwrap().unwrap(), task);
}

#[test]
fn storage_backs_up_corrupt_db_with_corrupt_suffix() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("nexusdm.db");
    std::fs::write(&db, b"definitely not sqlite").unwrap();
    let conn = storage::open_db(&db).unwrap();
    let integrity: String = conn
        .query_row("PRAGMA integrity_check;", [], |r| r.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    let has_backup = std::fs::read_dir(tmp.path()).unwrap().flatten().any(|e| {
        e.file_name()
            .to_string_lossy()
            .starts_with("nexusdm.db.corrupt-")
    });
    assert!(has_backup);
}

#[test]
fn bridge_queues_sanitized_task_for_extension_payload() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let downloads = tmp.path().join("Downloads");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&downloads).unwrap();

    let response = bridge::handle_message(
        &json!({
            "url": "https://example.com/files/report.pdf",
            "suggested_filename": "C:\\Users\\Seba\\report.pdf",
            "host": NATIVE_HOST_NAME
        }),
        &data,
        &downloads,
        "3.0.0",
    );
    assert_eq!(response["ok"], true);
    assert_eq!(response["queued"], true);
    assert_eq!(response["filename"], "report.pdf");
    assert_eq!(
        response["dest_dir"],
        downloads.join("Documentos").to_string_lossy().to_string()
    );
    assert!(data.join("nexusdm.db").exists());
}
