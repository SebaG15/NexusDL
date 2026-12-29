//! Progress events for the GUI/CLI.
//!
//! Events are throttled to ~10-15 Hz. State changes (Paused, Completed,
//! ExpiredLink, Failed, ...) are emitted immediately. Every event carries the
//! real filename and a `Vec<SegmentProgress>` for the future segmented IDM
//! style bar in Slint.

use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// Minimum interval between progress events while downloading (~12.5 Hz).
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(80);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentProgress {
    /// Inclusive start byte.
    pub start: u64,
    /// Exclusive end byte.
    pub end: u64,
    /// Bytes already stored for this segment (`cursor - start`).
    pub downloaded: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadStatus {
    Queued,
    Probing,
    Downloading,
    Paused,
    ExpiredLink,
    Verifying,
    Completed,
    Failed,
}

impl DownloadStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            DownloadStatus::Queued => "queued",
            DownloadStatus::Probing => "probing",
            DownloadStatus::Downloading => "downloading",
            DownloadStatus::Paused => "paused",
            DownloadStatus::ExpiredLink => "expired_link",
            DownloadStatus::Verifying => "verifying",
            DownloadStatus::Completed => "completed",
            DownloadStatus::Failed => "failed",
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            DownloadStatus::Completed | DownloadStatus::Failed | DownloadStatus::Paused
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DownloadEvent {
    pub task_id: String,
    pub status: DownloadStatus,
    /// Real, sanitized filename (updated from Content-Disposition or URL).
    pub filename: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub speed_bps: u64,
    pub eta_secs: Option<u64>,
    pub active_connections: usize,
    pub segments: Vec<SegmentProgress>,
    pub error: Option<String>,
}

/// Data supplied by the engine when it wants to publish a progress snapshot.
#[derive(Debug, Clone)]
pub struct ProgressSnapshot {
    pub status: DownloadStatus,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub active_connections: usize,
    pub segments: Vec<SegmentProgress>,
    pub error: Option<String>,
}

/// Throttled event emitter with exponential moving average speed and ETA.
pub struct EventEmitter {
    tx: Option<mpsc::UnboundedSender<DownloadEvent>>,
    task_id: String,
    filename: String,
    min_interval: Duration,
    last_emit: Option<Instant>,
    last_sample_time: Instant,
    last_sample_bytes: u64,
    speed_ema: f64,
}

impl EventEmitter {
    pub fn new(
        task_id: impl Into<String>,
        filename: impl Into<String>,
        tx: Option<mpsc::UnboundedSender<DownloadEvent>>,
    ) -> Self {
        Self {
            tx,
            task_id: task_id.into(),
            filename: filename.into(),
            min_interval: PROGRESS_INTERVAL,
            last_emit: None,
            last_sample_time: Instant::now(),
            last_sample_bytes: 0,
            speed_ema: 0.0,
        }
    }

    pub fn has_sink(&self) -> bool {
        self.tx.is_some()
    }

    pub fn filename(&self) -> &str {
        &self.filename
    }

    /// Updates the real filename; never accepts an empty name.
    pub fn set_filename(&mut self, name: &str) {
        if !name.is_empty() {
            self.filename = name.to_string();
        }
    }

    /// True when enough time passed since the last emitted progress event.
    pub fn should_emit(&self) -> bool {
        match self.last_emit {
            None => true,
            Some(last) => last.elapsed() >= self.min_interval,
        }
    }

    /// Emits a throttled progress event. Non-`Downloading` states are always
    /// emitted immediately.
    pub fn try_emit(&mut self, snapshot: ProgressSnapshot) {
        let force = snapshot.status != DownloadStatus::Downloading;
        if !force && !self.should_emit() {
            return;
        }
        self.emit(snapshot);
    }

    /// Emits immediately, ignoring the throttle window.
    pub fn force_emit(&mut self, snapshot: ProgressSnapshot) {
        self.emit(snapshot);
    }

    fn emit(&mut self, snapshot: ProgressSnapshot) {
        let Some(tx) = &self.tx else {
            return;
        };
        let now = Instant::now();
        if snapshot.status == DownloadStatus::Downloading {
            let elapsed = now.duration_since(self.last_sample_time).as_secs_f64();
            if elapsed >= 0.02 {
                if snapshot.downloaded_bytes >= self.last_sample_bytes {
                    let instant =
                        (snapshot.downloaded_bytes - self.last_sample_bytes) as f64 / elapsed;
                    self.speed_ema = if self.speed_ema <= 0.0 {
                        instant
                    } else {
                        self.speed_ema * 0.6 + instant * 0.4
                    };
                } else {
                    self.speed_ema = 0.0;
                }
                self.last_sample_time = now;
                self.last_sample_bytes = snapshot.downloaded_bytes;
            }
        } else {
            self.speed_ema = 0.0;
            self.last_sample_time = now;
            self.last_sample_bytes = snapshot.downloaded_bytes;
        }

        let speed_bps = self.speed_ema.max(0.0).round() as u64;
        let eta_secs = if snapshot.status == DownloadStatus::Downloading
            && snapshot.total_bytes > snapshot.downloaded_bytes
            && self.speed_ema >= 1.0
        {
            Some(
                ((snapshot.total_bytes - snapshot.downloaded_bytes) as f64 / self.speed_ema).ceil()
                    as u64,
            )
        } else {
            None
        };

        let event = DownloadEvent {
            task_id: self.task_id.clone(),
            status: snapshot.status,
            filename: self.filename.clone(),
            downloaded_bytes: snapshot.downloaded_bytes,
            total_bytes: snapshot.total_bytes,
            speed_bps,
            eta_secs,
            active_connections: snapshot.active_connections,
            segments: snapshot.segments,
            error: snapshot.error,
        };
        let _ = tx.send(event);
        self.last_emit = Some(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(status: DownloadStatus, downloaded: u64, total: u64) -> ProgressSnapshot {
        ProgressSnapshot {
            status,
            downloaded_bytes: downloaded,
            total_bytes: total,
            active_connections: 2,
            segments: vec![SegmentProgress {
                start: 0,
                end: total,
                downloaded,
            }],
            error: None,
        }
    }

    #[tokio::test]
    async fn throttles_progress_events_but_emits_state_changes_immediately() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut emitter = EventEmitter::new("task-1", "archive.zip", Some(tx));

        emitter.set_filename("real-name.zip");
        for i in 0..50u64 {
            emitter.try_emit(snapshot(DownloadStatus::Downloading, i * 1024, 100_000));
        }
        // All 50 calls happened within the throttle window: only the first emits.
        assert!(rx.try_recv().is_ok());
        assert!(rx.try_recv().is_err());

        // A terminal state bypasses the throttle.
        emitter.try_emit(snapshot(DownloadStatus::Paused, 4096, 100_000));
        let paused = rx.try_recv().unwrap();
        assert_eq!(paused.status, DownloadStatus::Paused);
        assert_eq!(paused.filename, "real-name.zip");
        assert_eq!(paused.segments.len(), 1);
    }

    #[tokio::test]
    async fn computes_speed_and_eta_over_time() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut emitter = EventEmitter::new("task-2", "file.bin", Some(tx));
        emitter.try_emit(snapshot(DownloadStatus::Downloading, 0, 1_000_000));
        let _ = rx.try_recv();
        tokio::time::sleep(Duration::from_millis(120)).await;
        emitter.try_emit(snapshot(DownloadStatus::Downloading, 120_000, 1_000_000));
        let event = rx.try_recv().unwrap();
        assert!(event.speed_bps > 0);
        assert!(event.eta_secs.is_some());
        assert_eq!(event.filename, "file.bin");
    }
}
