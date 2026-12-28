use serde::{Deserialize, Serialize};

/// A download task stored in SQLite (`tasks` table).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub url: String,
    pub filename: String,
    pub dest_dir: String,
    pub status: String,
    pub total_bytes: u64,
    pub downloaded_bytes: u64,
}

/// Runtime discovery file (`runtime_state.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeState {
    pub host: String,
    pub port: u16,
    pub token: String,
    pub pid: u32,
    pub version: String,
}
