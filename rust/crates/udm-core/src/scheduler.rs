//! Token bucket rate limiting (global and per task).
//!
//! The limit is optional and manual: `0` means unlimited and takes a fast path
//! with a single atomic load and no lock. Rates can be changed at runtime
//! (`set_rate`), e.g. from the GUI.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct TokenBucket {
    rate: AtomicU64,
    state: Mutex<BucketState>,
}

#[derive(Debug)]
struct BucketState {
    tokens: f64,
    last: Instant,
}

/// Burst capacity: a quarter of a second of traffic (at least one byte), so a
/// low limit is felt quickly and still allows small bursts.
fn burst_for(rate: u64) -> f64 {
    ((rate as f64) * 0.25).max(1.0)
}

fn lock_state(state: &Mutex<BucketState>) -> std::sync::MutexGuard<'_, BucketState> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl TokenBucket {
    pub fn new(bytes_per_sec: u64) -> Self {
        let bucket = Self {
            rate: AtomicU64::new(0),
            state: Mutex::new(BucketState {
                tokens: 0.0,
                last: Instant::now(),
            }),
        };
        bucket.set_rate(bytes_per_sec);
        bucket
    }

    pub fn unlimited() -> Self {
        Self::new(0)
    }

    /// Current limit in bytes per second; `0` means unlimited.
    pub fn rate(&self) -> u64 {
        self.rate.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn is_unlimited(&self) -> bool {
        self.rate.load(Ordering::Relaxed) == 0
    }

    /// Changes the rate in hot mode. `0` disables limiting immediately.
    pub fn set_rate(&self, bytes_per_sec: u64) {
        let mut state = lock_state(&self.state);
        self.rate.store(bytes_per_sec, Ordering::Relaxed);
        state.last = Instant::now();
        state.tokens = if bytes_per_sec == 0 {
            0.0
        } else {
            burst_for(bytes_per_sec)
        };
    }

    /// Waits until `bytes` tokens are available. Unlimited buckets return
    /// immediately without locking.
    pub async fn acquire(&self, bytes: u64) {
        if self.is_unlimited() || bytes == 0 {
            return;
        }
        self.acquire_limited(bytes).await;
    }

    async fn acquire_limited(&self, bytes: u64) {
        let remaining = bytes as f64;
        loop {
            let wait = {
                let rate = self.rate.load(Ordering::Relaxed);
                if rate == 0 {
                    return;
                }
                let mut state = lock_state(&self.state);
                let now = Instant::now();
                let elapsed = now.duration_since(state.last).as_secs_f64();
                state.last = now;
                let burst = burst_for(rate);
                state.tokens = (state.tokens + elapsed * rate as f64).min(burst);
                if state.tokens >= remaining {
                    state.tokens -= remaining;
                    return;
                }
                if state.tokens >= burst {
                    // The request is larger than the burst capacity: after
                    // waiting for a full bucket, take the remainder as debt so
                    // it can never stall forever.
                    state.tokens -= remaining;
                    return;
                }
                let need = remaining.min(burst);
                let missing = (need - state.tokens).max(0.0);
                Duration::from_secs_f64((missing / rate as f64).clamp(0.0005, 3600.0))
            };
            tokio::time::sleep(wait).await;
        }
    }
}

/// Pair of global + per-task buckets applied to every network chunk.
#[derive(Debug, Clone)]
pub struct RateLimiter {
    global: Arc<TokenBucket>,
    task: Arc<TokenBucket>,
}

impl RateLimiter {
    pub fn new(global: Option<Arc<TokenBucket>>, task_bytes_per_sec: u64) -> Self {
        Self {
            global: global.unwrap_or_else(|| Arc::new(TokenBucket::unlimited())),
            task: Arc::new(TokenBucket::new(task_bytes_per_sec)),
        }
    }

    pub fn from_buckets(global: Arc<TokenBucket>, task: Arc<TokenBucket>) -> Self {
        Self { global, task }
    }

    pub fn global_bucket(&self) -> Arc<TokenBucket> {
        Arc::clone(&self.global)
    }

    pub fn task_bucket(&self) -> Arc<TokenBucket> {
        Arc::clone(&self.task)
    }

    /// Consumes from the global bucket and the task bucket. Both fast-path when
    /// unlimited.
    pub async fn acquire(&self, bytes: u64) {
        if !self.global.is_unlimited() {
            self.global.acquire(bytes).await;
        }
        if !self.task.is_unlimited() {
            self.task.acquire(bytes).await;
        }
    }

    pub fn set_task_limit(&self, bytes_per_sec: u64) {
        self.task.set_rate(bytes_per_sec);
    }

    pub fn set_global_limit(&self, bytes_per_sec: u64) {
        self.global.set_rate(bytes_per_sec);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unlimited_bucket_has_zero_overhead_fast_path() {
        let bucket = TokenBucket::unlimited();
        assert!(bucket.is_unlimited());
        assert_eq!(bucket.rate(), 0);
        let start = Instant::now();
        for _ in 0..10_000 {
            bucket.acquire(1024 * 1024).await;
        }
        assert!(start.elapsed() < Duration::from_millis(200));
    }

    #[tokio::test]
    async fn limited_bucket_waits_and_hot_change_unlocks() {
        // 40 KB/s with a 10 KB burst: three 8 KB chunks need ~0.3 s total.
        let bucket = TokenBucket::new(40 * 1024);
        let start = Instant::now();
        for _ in 0..3 {
            bucket.acquire(8 * 1024).await;
        }
        assert!(start.elapsed() >= Duration::from_millis(50));

        // Switching to 0 (unlimited) releases immediately.
        let limiter = RateLimiter::from_buckets(
            Arc::new(TokenBucket::unlimited()),
            Arc::new(TokenBucket::new(1)),
        );
        limiter.acquire(1024).await;
        limiter.set_task_limit(0);
        let start = Instant::now();
        limiter.acquire(10 * 1024 * 1024).await;
        assert!(start.elapsed() < Duration::from_millis(50));
    }

    #[tokio::test]
    async fn global_and_task_limits_both_apply() {
        let limiter = RateLimiter::new(Some(Arc::new(TokenBucket::new(32 * 1024))), 0);
        let start = Instant::now();
        for _ in 0..3 {
            limiter.acquire(8 * 1024).await;
        }
        assert!(start.elapsed() >= Duration::from_millis(50));
        limiter.set_global_limit(0);
        limiter.set_task_limit(32 * 1024);
        let start = Instant::now();
        for _ in 0..3 {
            limiter.acquire(8 * 1024).await;
        }
        assert!(start.elapsed() >= Duration::from_millis(50));
    }
}
