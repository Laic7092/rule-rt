//! Browser/WebView capability dispatch and asynchronous handshake support.
//!
//! `BrowserBroker` lets hosts complete render/open requests asynchronously
//! (for example from a UI event loop or WebView callback). The engine assigns
//! each request a stable `request_id`, submits it, polls for completion with
//! cancellation and optional timeout handling. `BrowserHandshakeQueue` is a
//! ready-made broker backed by a queue/condvar for host threads.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::cancel::CancelToken;
use crate::error::{Error, Result};
use crate::event;
use crate::host::{BrowserRequest, BrowserResponse, HostBridge};
use crate::net_core::{body_too_large_message, exceeds_body_limit};

/// Request envelope delivered to a [`BrowserBroker`].
#[derive(Debug, Clone)]
pub struct BrowserHandshakeRequest {
    pub request_id: String,
    pub request: BrowserRequest,
}

/// Asynchronous browser/WebView broker.
///
/// The engine calls `submit` and then polls `poll` until the host completes
/// the request. Hosts can drive this from an async UI/WebView event loop:
/// store the request by id, enqueue it to the UI thread, and store the result
/// when the page/login/verification finishes.
pub trait BrowserBroker: Send + Sync {
    /// Enqueue one browser request for asynchronous handling.
    fn submit(&self, request: BrowserHandshakeRequest) -> Result<()>;

    /// Return `Ok(Some(response))` when completed, `Ok(None)` while pending,
    /// or `Err(error)` when the host failed the request.
    fn poll(&self, request_id: &str) -> Result<Option<BrowserResponse>>;

    /// Abort/forget a pending request (called on engine cancellation/timeout).
    fn cancel(&self, request_id: &str);

    /// Optional verification-code hook for `java.getVerificationCode`.
    fn verification_code(&self, _image_url: &str) -> Result<String> {
        Err(Error::UnsupportedRule {
            rule: "getVerificationCode".to_string(),
            reason: "browser broker does not implement verification_code".to_string(),
        })
    }
}

struct QueueState {
    pending: VecDeque<BrowserHandshakeRequest>,
    active: HashSet<String>,
    responses: HashMap<String, Result<BrowserResponse>>,
}

/// Ready-made [`BrowserBroker`] for hosts that complete requests from another
/// thread or an async runtime bridge.
pub struct BrowserHandshakeQueue {
    state: Mutex<QueueState>,
    wake: Condvar,
}

impl Default for BrowserHandshakeQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl BrowserHandshakeQueue {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(QueueState {
                pending: VecDeque::new(),
                active: HashSet::new(),
                responses: HashMap::new(),
            }),
            wake: Condvar::new(),
        }
    }

    /// Pop the next pending request, if any.
    pub fn next_request(&self) -> Option<BrowserHandshakeRequest> {
        self.state.lock().ok()?.pending.pop_front()
    }

    /// Wait up to `timeout` for the next pending request.
    pub fn next_request_timeout(&self, timeout: Duration) -> Option<BrowserHandshakeRequest> {
        let deadline = Instant::now() + timeout;
        let mut state = self.state.lock().ok()?;
        loop {
            if let Some(request) = state.pending.pop_front() {
                return Some(request);
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let remaining = deadline.saturating_duration_since(now);
            let (guard, _) = self.wake.wait_timeout(state, remaining).ok()?;
            state = guard;
        }
    }

    /// Complete a previously submitted request. Returns false when the
    /// request was already cancelled or completed.
    pub fn complete(&self, request_id: &str, result: Result<BrowserResponse>) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if !state.active.contains(request_id) {
            return false;
        }
        state
            .pending
            .retain(|request| request.request_id != request_id);
        state.responses.insert(request_id.to_string(), result);
        self.wake.notify_all();
        true
    }

    /// Cancel/forget a pending or completed request.
    pub fn cancel(&self, request_id: &str) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        let was_active = state.active.remove(request_id);
        state.responses.remove(request_id);
        state
            .pending
            .retain(|request| request.request_id != request_id);
        self.wake.notify_all();
        was_active
    }

    pub fn is_active(&self, request_id: &str) -> bool {
        self.state
            .lock()
            .map(|state| state.active.contains(request_id))
            .unwrap_or(false)
    }
}

impl BrowserBroker for BrowserHandshakeQueue {
    fn submit(&self, request: BrowserHandshakeRequest) -> Result<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| Error::Http("browser handshake queue lock poisoned".to_string()))?;
        state.active.insert(request.request_id.clone());
        state.pending.push_back(request);
        self.wake.notify_all();
        Ok(())
    }

    fn poll(&self, request_id: &str) -> Result<Option<BrowserResponse>> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| Error::Http("browser handshake queue lock poisoned".to_string()))?;
        if let Some(result) = state.responses.remove(request_id) {
            state.active.remove(request_id);
            return result.map(Some);
        }
        if !state.active.contains(request_id) {
            return Err(Error::Cancelled);
        }
        Ok(None)
    }

    fn cancel(&self, request_id: &str) {
        self.cancel(request_id);
    }
}

static NEXT_BROWSER_REQUEST: AtomicU64 = AtomicU64::new(1);

pub(crate) fn browser_request(
    host: &HostBridge,
    source_url: Option<String>,
    mut request: BrowserRequest,
    open: bool,
    max_response_bytes: Option<usize>,
) -> Result<BrowserResponse> {
    let request_url = request.url.clone();
    if request.cancel.is_none() {
        request.cancel = crate::cancel::current();
    }
    let enforce_limit = move |response: BrowserResponse| -> Result<BrowserResponse> {
        if let Some(limit) = exceeds_body_limit(response.html.len(), max_response_bytes) {
            let url = if response.final_url.trim().is_empty() {
                request_url.as_str()
            } else {
                response.final_url.as_str()
            };
            return Err(Error::Http(format!(
                "browser response for {url}: {}",
                body_too_large_message(limit)
            )));
        }
        Ok(response)
    };
    let wait_for_user = open || request.wait_for_user;
    let has_script = request
        .script
        .as_deref()
        .is_some_and(|script| !script.trim().is_empty());
    let event_url = request.url.clone();

    if let Some(broker) = host.browser_broker() {
        let request_id = format!(
            "browser-{}",
            NEXT_BROWSER_REQUEST.fetch_add(1, Ordering::Relaxed)
        );
        event::browser_started(
            host,
            source_url.clone(),
            &event_url,
            wait_for_user,
            has_script,
            Some(&request_id),
        );
        let timeout = request
            .timeout_ms
            .filter(|ms| *ms > 0)
            .map(|ms| Duration::from_millis(ms.min(120_000)));
        let cancel_token = request.cancel.clone();
        let delayed = BrowserHandshakeRequest {
            request_id: request_id.clone(),
            request,
        };
        let result = (|| -> Result<BrowserResponse> {
            broker.submit(delayed)?;
            let started = Instant::now();
            loop {
                crate::cancel::check()?;
                if let Some(token) = &cancel_token {
                    token.check()?;
                }
                if let Some(response) = broker.poll(&request_id)? {
                    return enforce_limit(response);
                }
                if let Some(limit) = timeout {
                    if started.elapsed() >= limit {
                        return Err(Error::Timeout {
                            operation: "browser handshake".to_string(),
                            after_ms: limit.as_millis() as u64,
                        });
                    }
                }
                crate::cancel::sleep(Duration::from_millis(5))?;
            }
        })();
        let cancel_request = matches!(&result, Err(Error::Cancelled))
            || cancel_token.as_ref().is_some_and(CancelToken::is_cancelled)
            || matches!(&result, Err(Error::Timeout { .. }));
        if cancel_request {
            broker.cancel(&request_id);
        }
        event::browser_finished(host, source_url, &event_url, &result, Some(&request_id));
        return result;
    }

    if let Some(browser) = host.browser() {
        event::browser_started(
            host,
            source_url.clone(),
            &event_url,
            wait_for_user,
            has_script,
            None,
        );
        let result = if open {
            browser.open(request)
        } else {
            browser.render(request)
        }
        .and_then(&enforce_limit);
        event::browser_finished(host, source_url, &event_url, &result, None);
        return result;
    }

    Err(Error::UnsupportedRule {
        rule: "webView".to_string(),
        reason: "browser requests require a host BrowserCapability or BrowserBroker".to_string(),
    })
}

pub(crate) fn browser_verification_code(
    host: &HostBridge,
    source_url: Option<String>,
    image_url: &str,
) -> Result<String> {
    if let Some(broker) = host.browser_broker() {
        event::verification_requested(host, source_url, image_url);
        return broker.verification_code(image_url);
    }
    if let Some(browser) = host.browser() {
        event::verification_requested(host, source_url, image_url);
        return browser.verification_code(image_url);
    }
    Err(Error::UnsupportedRule {
        rule: "getVerificationCode".to_string(),
        reason: "browser capability is not configured".to_string(),
    })
}
