//! Source-level `concurrentRate` limiter matching upstream Legado semantics.
//!
//! The rate string is either `<interval_ms>` (one request per interval) or
//! `<access_limit>/<interval_ms>` (up to `access_limit` requests per
//! `interval_ms` window). `"0"`, empty, or malformed values disable limiting.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy)]
struct RateSpec {
    limit: usize,
    interval: Duration,
}

impl RateSpec {
    fn parse(raw: Option<&str>) -> Option<Self> {
        let raw = raw?.trim();
        if raw.is_empty() || raw == "0" {
            return None;
        }
        let (limit, interval) = match raw.split_once('/') {
            Some((limit, interval)) if !limit.is_empty() => {
                (limit.parse::<usize>().ok()?, interval.parse::<u64>().ok()?)
            }
            Some(_) => return None,
            None => (1, raw.parse::<u64>().ok()?),
        };
        if limit == 0 || interval == 0 {
            return None;
        }
        Some(Self {
            limit,
            interval: Duration::from_millis(interval),
        })
    }
}

struct LimiterState {
    spec: Option<RateSpec>,
    window_start: Instant,
    frequency: usize,
}

fn registry() -> &'static Mutex<HashMap<String, Arc<Mutex<LimiterState>>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<String, Arc<Mutex<LimiterState>>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Shared per-source rate limiter record, keyed by source URL.
#[derive(Clone)]
pub(crate) struct RateLimiter {
    state: Arc<Mutex<LimiterState>>,
}

impl RateLimiter {
    pub(crate) fn new(source_key: &str, concurrent_rate: Option<&str>) -> Self {
        let spec = RateSpec::parse(concurrent_rate);
        let mut map = registry()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let state = map
            .entry(source_key.trim().to_string())
            .or_insert_with(|| {
                Arc::new(Mutex::new(LimiterState {
                    spec,
                    window_start: Instant::now(),
                    frequency: 0,
                }))
            })
            .clone();
        if let Ok(mut record) = state.lock() {
            record.spec = spec;
        }
        Self { state }
    }

    /// Wait until the source's concurrency window allows another request.
    /// Cancellation aborts the wait promptly.
    pub(crate) fn acquire(&self) -> crate::error::Result<()> {
        loop {
            crate::cancel::check()?;
            let wait = {
                let mut record = self
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let Some(spec) = record.spec else {
                    return Ok(());
                };
                let now = Instant::now();
                let next_window = record.window_start + spec.interval;
                if record.frequency == 0 || now >= next_window {
                    record.window_start = now;
                    record.frequency = 1;
                    return Ok(());
                }
                if record.frequency < spec.limit {
                    record.frequency += 1;
                    return Ok(());
                }
                next_window.saturating_duration_since(now)
            };
            if wait.is_zero() {
                continue;
            }
            crate::cancel::sleep(wait)?;
        }
    }
}
