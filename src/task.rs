//! Bounded concurrent task execution with cancellation.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use crate::cancel::CancelToken;
use crate::error::{Error, Result};

/// A reusable bounded-concurrency scope.
///
/// Each task receives a child token; cancelling the scope token cancels all
/// descendants immediately. [`TaskScope::map`] fails fast on the first error
/// and returns results in input order.
#[derive(Debug, Clone)]
pub struct TaskScope {
    token: CancelToken,
    max_concurrency: usize,
}

impl TaskScope {
    /// Create a scope. `max_concurrency` is clamped to at least 1.
    pub fn new(max_concurrency: usize) -> Self {
        Self {
            token: CancelToken::new(),
            max_concurrency: max_concurrency.max(1),
        }
    }

    pub fn token(&self) -> CancelToken {
        self.token.clone()
    }

    pub fn cancel(&self) {
        self.token.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }

    pub fn max_concurrency(&self) -> usize {
        self.max_concurrency
    }

    /// Run `f` over items using at most `max_concurrency` worker threads.
    /// Results preserve input order. Any task error cancels the scope and is
    /// returned after running tasks finish; a pre-cancelled scope returns
    /// [`Error::Cancelled`].
    pub fn map<T, R, F>(&self, items: Vec<T>, f: F) -> Result<Vec<R>>
    where
        T: Send,
        R: Send,
        F: Fn(T, &CancelToken) -> Result<R> + Sync,
    {
        self.token.check()?;
        let len = items.len();
        if len == 0 {
            return Ok(Vec::new());
        }
        let workers = self.max_concurrency.min(len);
        let items: Vec<Mutex<Option<T>>> = items
            .into_iter()
            .map(|item| Mutex::new(Some(item)))
            .collect();
        let results: Vec<Mutex<Option<R>>> = (0..len).map(|_| Mutex::new(None)).collect();
        let next = AtomicUsize::new(0);
        let first_error: Mutex<Option<Error>> = Mutex::new(None);

        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| loop {
                    if self.token.is_cancelled() {
                        break;
                    }
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= len {
                        break;
                    }
                    let task_token = self.token.child();
                    let _guard = crate::cancel::enter(task_token.clone());
                    let item = items[index]
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .take();
                    let Some(item) = item else {
                        continue;
                    };
                    match f(item, &task_token) {
                        Ok(value) => {
                            *results[index]
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(value);
                        }
                        Err(error) => {
                            self.token.cancel();
                            let mut slot = first_error
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            if slot.is_none() {
                                *slot = Some(error);
                            }
                            break;
                        }
                    }
                });
            }
        });

        if let Some(error) = first_error
            .into_inner()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
        {
            return Err(error);
        }
        self.token.check()?;
        let mut output = Vec::with_capacity(len);
        for slot in results {
            let value = slot
                .into_inner()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(value) = value else {
                return Err(Error::Cancelled);
            };
            output.push(value);
        }
        Ok(output)
    }
}
