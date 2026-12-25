//! Source-level `concurrentRate` limiter matching upstream Legado semantics.
//!
//! The rate string is either `<interval_ms>` (one request per interval) or
//! `<access_limit>/<interval_ms>` (up to `access_limit` requests per
//! `interval_ms` window). `"0"`, empty, or malformed values disable limiting.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowDecision {
    Allow,
    Wait(Duration),
}

#[derive(Debug)]
struct LimiterState {
    spec: Option<RateSpec>,
    window_start: Instant,
    frequency: usize,
}

impl LimiterState {
    fn new(spec: Option<RateSpec>, now: Instant) -> Self {
        Self {
            spec,
            window_start: now,
            frequency: 0,
        }
    }

    fn set_spec(&mut self, spec: Option<RateSpec>) {
        self.spec = spec;
    }

    /// Pure window transition. `Allow` means the caller may issue a request
    /// now; `Wait(d)` means the caller must wait `d` before trying again.
    fn acquire_at(&mut self, now: Instant) -> WindowDecision {
        let Some(spec) = self.spec else {
            return WindowDecision::Allow;
        };
        let next_window = self.window_start.checked_add(spec.interval);
        let in_window = self.frequency > 0 && next_window.is_some_and(|next| now < next);
        if !in_window {
            self.window_start = now;
            self.frequency = 1;
            return WindowDecision::Allow;
        }
        if self.frequency < spec.limit {
            self.frequency += 1;
            return WindowDecision::Allow;
        }
        let wait = next_window
            .map(|next| next.saturating_duration_since(now))
            .unwrap_or(spec.interval);
        WindowDecision::Wait(wait)
    }
}

fn registry() -> &'static Mutex<HashMap<String, Weak<Mutex<LimiterState>>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<String, Weak<Mutex<LimiterState>>>>> = OnceLock::new();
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
        let key = source_key.trim().to_string();
        let mut map = registry()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.retain(|_, weak| weak.strong_count() > 0);
        let state = match map.get(&key).and_then(Weak::upgrade) {
            Some(state) => state,
            None => {
                let state = Arc::new(Mutex::new(LimiterState::new(spec, Instant::now())));
                map.insert(key, Arc::downgrade(&state));
                state
            }
        };
        {
            let mut record = state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            record.set_spec(spec);
        }
        Self { state }
    }

    /// Wait until the source's concurrency window allows another request.
    /// Cancellation aborts the wait promptly.
    pub(crate) fn acquire(&self) -> crate::error::Result<()> {
        loop {
            crate::cancel::check()?;
            let decision = {
                let mut record = self
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                record.acquire_at(Instant::now())
            };
            match decision {
                WindowDecision::Allow => return Ok(()),
                WindowDecision::Wait(Duration::ZERO) => continue,
                WindowDecision::Wait(wait) => crate::cancel::sleep(wait)?,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rate_specs_and_rejects_disabled_or_malformed_values() {
        assert_eq!(RateSpec::parse(None), None);
        assert_eq!(RateSpec::parse(Some("")), None);
        assert_eq!(RateSpec::parse(Some("0")), None);
        assert_eq!(RateSpec::parse(Some("1/0")), None);
        assert_eq!(RateSpec::parse(Some("0/1000")), None);
        assert_eq!(RateSpec::parse(Some("abc")), None);
        assert_eq!(RateSpec::parse(Some("/1000")), None);
        assert_eq!(RateSpec::parse(Some("2/abc")), None);
        assert_eq!(
            RateSpec::parse(Some("1000")),
            Some(RateSpec {
                limit: 1,
                interval: Duration::from_millis(1000),
            })
        );
        assert_eq!(
            RateSpec::parse(Some("3/500")),
            Some(RateSpec {
                limit: 3,
                interval: Duration::from_millis(500),
            })
        );
    }

    #[test]
    fn window_allows_limit_then_waits_until_next_window() {
        let start = Instant::now();
        let mut state = LimiterState::new(
            Some(RateSpec {
                limit: 2,
                interval: Duration::from_millis(1000),
            }),
            start,
        );

        assert_eq!(state.acquire_at(start), WindowDecision::Allow);
        assert_eq!(state.frequency, 1);
        assert_eq!(
            state.acquire_at(start + Duration::from_millis(100)),
            WindowDecision::Allow
        );
        assert_eq!(state.frequency, 2);
        assert_eq!(
            state.acquire_at(start + Duration::from_millis(200)),
            WindowDecision::Wait(Duration::from_millis(800))
        );

        // A new window resets the counter and allows again.
        let next = start + Duration::from_millis(1000);
        assert_eq!(state.acquire_at(next), WindowDecision::Allow);
        assert_eq!(state.frequency, 1);
        assert_eq!(state.window_start, next);
    }

    #[test]
    fn disabled_or_malformed_spec_never_waits() {
        let start = Instant::now();
        let mut state = LimiterState::new(None, start);
        for offset in [0, 0, 0, 10] {
            assert_eq!(
                state.acquire_at(start + Duration::from_millis(offset)),
                WindowDecision::Allow
            );
        }
        // Updating an existing shared limiter to disabled also unblocks it.
        let mut state = LimiterState::new(RateSpec::parse(Some("1/1000")), start);
        assert_eq!(state.acquire_at(start), WindowDecision::Allow);
        assert_eq!(
            state.acquire_at(start),
            WindowDecision::Wait(Duration::from_millis(1000))
        );
        state.set_spec(None);
        assert_eq!(state.acquire_at(start), WindowDecision::Allow);
    }

    #[test]
    fn zero_wait_at_window_boundary_is_not_a_wait() {
        let start = Instant::now();
        let mut state = LimiterState::new(
            Some(RateSpec {
                limit: 1,
                interval: Duration::from_millis(100),
            }),
            start,
        );
        assert_eq!(state.acquire_at(start), WindowDecision::Allow);
        assert_eq!(
            state.acquire_at(start + Duration::from_millis(100)),
            WindowDecision::Allow
        );
    }

    #[test]
    fn registry_entries_are_weak_and_pruned_after_limiter_drops() {
        let key = "rate-limit-weak-registry-test";
        {
            let first = RateLimiter::new(key, Some("1/1000"));
            let second = RateLimiter::new(key, Some("1/1000"));
            assert!(Arc::ptr_eq(&first.state, &second.state));
            assert!(registry().lock().unwrap().contains_key(key));
        }
        let dead = registry().lock().unwrap();
        assert!(dead.get(key).is_none_or(|weak| weak.strong_count() == 0));
        drop(dead);
        let replacement = RateLimiter::new(key, Some("1/500"));
        assert!(replacement.state.lock().is_ok());
        drop(replacement);
        // Creating a fresh key prunes the dead entry left by the dropped limiter.
        let other = RateLimiter::new("rate-limit-weak-registry-other", None);
        let snapshot = registry().lock().unwrap();
        assert!(snapshot
            .get("rate-limit-weak-registry-other")
            .and_then(Weak::upgrade)
            .is_some());
        assert!(snapshot
            .get(key)
            .is_none_or(|weak| weak.strong_count() == 0));
        drop(snapshot);
        drop(other);
    }
}
