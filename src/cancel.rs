//! Cooperative cancellation for engine operations and host tasks.
//!
//! Cancellation is cooperative: the engine checks tokens before and between
//! HTTP/browser calls, during retry/rate-limit waits, in pagination loops, and
//! from the QuickJS interrupt handler. Host transports and browser backends
//! also receive the active token on their request DTOs so they can abort
//! in-flight work promptly.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::error::{Error, Result};

#[derive(Debug)]
struct CancelState {
    cancelled: AtomicBool,
    parents: Vec<CancelToken>,
}

/// A cloneable cancellation token.
///
/// Clones share the same cancellation state. Calling [`CancelToken::cancel`]
/// on a child token only cancels that child branch; cancelling a parent also
/// cancels every descendant created with [`CancelToken::child`].
#[derive(Debug, Clone)]
pub struct CancelToken {
    inner: Arc<CancelState>,
}

impl Default for CancelToken {
    fn default() -> Self {
        Self {
            inner: Arc::new(CancelState {
                cancelled: AtomicBool::new(false),
                parents: Vec::new(),
            }),
        }
    }
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a child token that is cancelled when either this token or the
    /// child itself is cancelled.
    pub fn child(&self) -> Self {
        Self {
            inner: Arc::new(CancelState {
                cancelled: AtomicBool::new(false),
                parents: vec![self.clone()],
            }),
        }
    }

    fn combined(tokens: Vec<CancelToken>) -> Self {
        if tokens.len() == 1 {
            return tokens.into_iter().next().expect("one token");
        }
        Self {
            inner: Arc::new(CancelState {
                cancelled: AtomicBool::new(false),
                parents: tokens,
            }),
        }
    }

    /// Request cancellation of this token and all of its descendants.
    pub fn cancel(&self) {
        self.inner.cancelled.store(true, Ordering::SeqCst);
    }

    /// Whether this token or any ancestor has been cancelled.
    pub fn is_cancelled(&self) -> bool {
        if self.inner.cancelled.load(Ordering::SeqCst) {
            return true;
        }
        self.inner.parents.iter().any(CancelToken::is_cancelled)
    }

    /// Return [`Error::Cancelled`] if this token has been cancelled.
    pub fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Cancellation-aware sleep. Returns promptly with [`Error::Cancelled`]
    /// when cancellation is requested.
    pub fn sleep(&self, duration: Duration) -> Result<()> {
        sleep_with(duration, || self.is_cancelled())
    }
}

thread_local! {
    static ACTIVE_CANCEL: RefCell<Vec<CancelToken>> = const { RefCell::new(Vec::new()) };
}

pub(crate) struct CancelGuard;

impl Drop for CancelGuard {
    fn drop(&mut self) {
        ACTIVE_CANCEL.with(|stack| {
            stack.borrow_mut().pop();
        });
    }
}

pub(crate) fn enter(token: CancelToken) -> CancelGuard {
    ACTIVE_CANCEL.with(|stack| stack.borrow_mut().push(token));
    CancelGuard
}

/// Most recently entered token on this thread, if any.
pub(crate) fn current() -> Option<CancelToken> {
    ACTIVE_CANCEL.with(|stack| {
        let stack = stack.borrow();
        if stack.is_empty() {
            None
        } else {
            Some(CancelToken::combined(stack.clone()))
        }
    })
}

/// Whether any active token on this thread is cancelled.
pub(crate) fn is_cancelled() -> bool {
    ACTIVE_CANCEL.with(|stack| stack.borrow().iter().any(CancelToken::is_cancelled))
}

/// Check every active token on this thread.
pub(crate) fn check() -> Result<()> {
    if is_cancelled() {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

/// Sleep while checking all active tokens on the current thread.
pub(crate) fn sleep(duration: Duration) -> Result<()> {
    sleep_with(duration, is_cancelled)
}

fn sleep_with(duration: Duration, cancelled: impl Fn() -> bool) -> Result<()> {
    if cancelled() {
        return Err(Error::Cancelled);
    }
    if duration.is_zero() {
        return Ok(());
    }
    let deadline = Instant::now() + duration;
    loop {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let now = Instant::now();
        if now >= deadline {
            return Ok(());
        }
        let remaining = deadline - now;
        std::thread::sleep(remaining.min(Duration::from_millis(5)));
    }
}
