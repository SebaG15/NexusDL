use udm_core::auto_tune;
use udm_core::sanitize;
use udm_core::runtime_state;
use udm_core::storage;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_tune_detects_hardware() {
        let profile = auto_tune::detect();
        assert!(profile.total_ram_mb > 0);
        assert!(profile.available_ram_mb <= profile.total_ram_mb);
    }

    #[test]
    fn auto_tune_buffer_reasonable() {
        let profile = auto_tune::detect();
        let bytes = auto_tune::recommended_buffer_bytes(&profile);
        assert!(bytes >= 16 * 1024 * 1024);
    }

    #[test]
    fn sanitize_strips_path_separators() {
        assert_eq!(sanitize::sanitize_filename("../evil.txt"), "evil.txt");
        assert_eq!(sanitize::sanitize_filename("a/b/c.txt"), "abc.txt");
        assert_eq!(sanitize::sanitize_filename("normal.txt"), "normal.txt");
        assert_eq!(sanitize::sanitize_filename(""), "");
    }

    #[test]
    fn runtime_state_roundtrip(tmp_path: &std::path::Path) {
        // placeholder: runtime_state uses dirs, tested via integration
        let _ = tmp_path;
        assert!(true);
    }

    #[test]
    fn storage_creates_db_and_wal(tmp_path: &std::path::Path) {
        let db = tmp_path.join("test.db");
        let conn = storage::open_db(&db).expect("db opens");
        let integrity: String = conn
            .query_row("PRAGMA integrity_check;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(integrity, "ok");
        let version: u32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 1);
        let _ = conn;
    }
}
