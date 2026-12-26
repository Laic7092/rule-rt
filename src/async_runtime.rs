//! Runtime-neutral async I/O support: bounded worker pool, blocking wait for
//! callback completions on engine worker threads, and bounded task scopes.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::cancel::CancelToken;
use crate::error::{Error, Result};

/// A callback completion delivered by an async host transport/capability.
pub(crate) type Completion<T> = Box<dyn FnOnce(Result<T>) + Send + 'static>;

/// Run an internal engine worker wait for a callback completion. The host
/// capability returns immediately and calls `done` from its own async context;
/// only the engine's worker thread waits here, checking cancellation/timeout.
pub(crate) fn wait_for_completion<T: Send + 'static>(
    timeout: Option<Duration>,
    operation: &str,
    start: impl FnOnce(Completion<T>),
) -> Result<T> {
    let (tx, rx) = std::sync::mpsc::sync_channel::<Result<T>>(1);
    start(Box::new(move |result| {
        let _ = tx.send(result);
    }));
    let started = Instant::now();
    loop {
        if let Ok(result) = rx.try_recv() {
            return result;
        }
        crate::cancel::check()?;
        if let Some(timeout) = timeout {
            if started.elapsed() >= timeout {
                return Err(Error::Timeout {
                    operation: operation.to_string(),
                    after_ms: timeout.as_millis().min(u128::from(u64::MAX)) as u64,
                });
            }
        }
        let wait = match timeout {
            Some(timeout) => timeout
                .saturating_sub(started.elapsed())
                .min(Duration::from_millis(10)),
            None => Duration::from_millis(10),
        };
        match rx.recv_timeout(wait) {
            Ok(result) => return result,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err(Error::Host(format!(
                    "{operation} callback dropped without a result"
                )));
            }
        }
    }
}

type Job = Box<dyn FnOnce() + Send + 'static>;

struct PoolState {
    queue: VecDeque<Job>,
    idle: usize,
    workers: usize,
    shutdown: bool,
    handles: Vec<JoinHandle<()>>,
}

struct PoolShared {
    state: Mutex<PoolState>,
    wake: Condvar,
}

fn worker_loop(shared: Arc<PoolShared>) {
    loop {
        let job = {
            let mut state = shared
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            while state.queue.is_empty() && !state.shutdown {
                state.idle += 1;
                state = shared
                    .wake
                    .wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state.idle -= 1;
            }
            if state.shutdown {
                return;
            }
            state.queue.pop_front()
        };
        if let Some(job) = job {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
        }
    }
}

/// Lazy bounded worker pool used for engine background I/O operations.
pub(crate) struct WorkerPool {
    shared: Arc<PoolShared>,
    max_workers: usize,
}

impl WorkerPool {
    pub(crate) fn new(max_workers: usize) -> Self {
        Self {
            shared: Arc::new(PoolShared {
                state: Mutex::new(PoolState {
                    queue: VecDeque::new(),
                    idle: 0,
                    workers: 0,
                    shutdown: false,
                    handles: Vec::new(),
                }),
                wake: Condvar::new(),
            }),
            max_workers: max_workers.max(1),
        }
    }

    pub(crate) fn spawn(&self, job: impl FnOnce() + Send + 'static) -> Result<()> {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.shutdown {
            return Err(Error::Cancelled);
        }
        if state.idle == 0 && state.workers < self.max_workers {
            state.workers += 1;
            let shared = self.shared.clone();
            match std::thread::Builder::new()
                .name("rule-rt-io".to_string())
                .spawn(move || worker_loop(shared))
            {
                Ok(handle) => state.handles.push(handle),
                Err(error) => {
                    state.workers -= 1;
                    return Err(Error::Host(format!("spawn worker thread: {error}")));
                }
            }
        }
        state.queue.push_back(Box::new(job));
        self.shared.wake.notify_one();
        Ok(())
    }
}

impl Drop for WorkerPool {
    fn drop(&mut self) {
        let handles = {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.shutdown = true;
            state.queue.clear();
            self.shared.wake.notify_all();
            std::mem::take(&mut state.handles)
        };
        // A worker may drop the last pool reference from inside one of its
        // own jobs; detach rather than self-join. Shutdown wakes idle workers
        // so they exit promptly.
        drop(handles);
    }
}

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
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        f(item, &task_token)
                    }))
                    .unwrap_or_else(|_| Err(Error::Host("task scope worker panicked".to_string())));
                    match outcome {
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
