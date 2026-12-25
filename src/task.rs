//! Bounded concurrent task execution, deferred host protocol, and cancellation.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::browser::{BrowserBroker, BrowserHandshakeRequest};
use crate::cancel::CancelToken;
use crate::error::{Error, Result};
use crate::event::{EngineEvent, EventSink};
use crate::host::{
    BrowserRequest, BrowserResponse, HostBridge, HttpRequest, HttpResponse, HttpTransport,
};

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
        let current_task = CURRENT_TASK.with(|slot| slot.borrow().clone());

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
                    let _task_guard = current_task.as_ref().map(|(broker, task_id)| {
                        TaskContextGuard::enter(broker.clone(), task_id.clone())
                    });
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

/// Serialized host action emitted by a deferred engine task.
///
/// The request stays active until the host completes it or cancels the task.
/// Unlike error-based control flow, the engine preserves its execution state
/// while waiting, so the host never has to replay the whole operation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum TaskRequest {
    Browser {
        task_id: String,
        request_id: String,
        request: BrowserRequest,
    },
    VerificationCode {
        task_id: String,
        request_id: String,
        image_url: String,
    },
    Http {
        task_id: String,
        request_id: String,
        request: HttpRequest,
    },
}

/// Host response for a pending [`TaskRequest`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum TaskResponse {
    Browser { response: BrowserResponse },
    BrowserError { message: String },
    VerificationCode { code: String },
    VerificationError { message: String },
    Http { response: HttpResponse },
    HttpError { message: String },
}

/// Engine event correlated with the task that emitted it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskEvent {
    pub task_id: String,
    pub event: EngineEvent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskKind {
    Browser,
    VerificationCode,
    Http,
}

#[derive(Default)]
struct TaskBrokerState {
    pending: VecDeque<TaskRequest>,
    active: HashMap<String, TaskKind>,
    request_tasks: HashMap<String, String>,
    browser_results: HashMap<String, Result<BrowserResponse>>,
    code_results: HashMap<String, Result<String>>,
    http_results: HashMap<String, Result<HttpResponse>>,
    events: VecDeque<TaskEvent>,
}

thread_local! {
    static CURRENT_TASK: RefCell<Option<(Arc<TaskBroker>, String)>> = const { RefCell::new(None) };
}

struct TaskContextGuard {
    previous: Option<(Arc<TaskBroker>, String)>,
}

impl TaskContextGuard {
    fn enter(broker: Arc<TaskBroker>, task_id: String) -> Self {
        let previous = CURRENT_TASK.with(|slot| slot.replace(Some((broker, task_id))));
        Self { previous }
    }
}

impl Drop for TaskContextGuard {
    fn drop(&mut self) {
        CURRENT_TASK.with(|slot| {
            *slot.borrow_mut() = self.previous.take();
        });
    }
}

/// Deferred, serializable host capability broker shared by engine tasks.
///
/// Attach it to [`crate::HostBridge::with_transport`] and/or
/// [`crate::HostBridge::with_browser_broker`], spawn tasks with
/// [`TaskHandle::spawn`], then pump [`TaskHandle::next_request_timeout`] from
/// any host thread or event loop and answer with [`TaskHandle::complete`].
/// Multiple tasks can share one broker; requests and cancellation are scoped
/// by task id.
pub struct TaskBroker {
    state: Mutex<TaskBrokerState>,
    wake: Condvar,
    next_task: AtomicU64,
    next_verification: AtomicU64,
    next_http: AtomicU64,
    event_capacity: usize,
}

impl Default for TaskBroker {
    fn default() -> Self {
        Self::new()
    }
}

impl TaskBroker {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(TaskBrokerState::default()),
            wake: Condvar::new(),
            next_task: AtomicU64::new(1),
            next_verification: AtomicU64::new(1),
            next_http: AtomicU64::new(1),
            event_capacity: 4096,
        }
    }

    /// Bound the queued event backlog; oldest events are dropped first.
    pub fn with_event_capacity(mut self, capacity: usize) -> Self {
        self.event_capacity = capacity.max(1);
        self
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, TaskBrokerState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn current_task(&self) -> String {
        CURRENT_TASK.with(|slot| match slot.borrow().as_ref() {
            Some((owner, task_id)) if std::ptr::eq(Arc::as_ptr(owner), self) => task_id.clone(),
            _ => "default".to_string(),
        })
    }

    /// Build a host bridge that routes HTTP, browser, verification, and events
    /// through this broker. Hosts add stores or other capabilities afterwards.
    pub fn host_bridge(self: &Arc<Self>) -> HostBridge {
        HostBridge::new()
            .with_transport(self.clone())
            .with_browser_broker(self.clone())
            .with_event_sink(self.clone())
    }

    fn next_event_matching(
        &self,
        task_id: Option<&str>,
        timeout: Option<Duration>,
    ) -> Option<TaskEvent> {
        let deadline = timeout.map(|timeout| Instant::now() + timeout);
        let mut state = self.lock();
        loop {
            if let Some(index) = state
                .events
                .iter()
                .position(|event| task_id.is_none_or(|id| event.task_id == id))
            {
                return state.events.remove(index);
            }
            let deadline = deadline?;
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let remaining = deadline.saturating_duration_since(now);
            let (guard, _) = self
                .wake
                .wait_timeout(state, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = guard;
        }
    }

    /// Pop the next queued engine event from any task, if any.
    pub fn next_event(&self) -> Option<TaskEvent> {
        self.next_event_matching(None, None)
    }

    /// Wait up to `timeout` for the next queued engine event from any task.
    pub fn next_event_timeout(&self, timeout: Duration) -> Option<TaskEvent> {
        self.next_event_matching(None, Some(timeout))
    }

    /// Pop the next queued engine event for one task, if any.
    pub fn next_event_for(&self, task_id: &str) -> Option<TaskEvent> {
        self.next_event_matching(Some(task_id), None)
    }

    /// Wait up to `timeout` for the next queued engine event for one task.
    pub fn next_event_timeout_for(&self, task_id: &str, timeout: Duration) -> Option<TaskEvent> {
        self.next_event_matching(Some(task_id), Some(timeout))
    }

    fn next_task_id(&self) -> String {
        format!("task-{}", self.next_task.fetch_add(1, Ordering::Relaxed))
    }

    /// Pop the next pending host request from any task, if any.
    pub fn next_request(&self) -> Option<TaskRequest> {
        self.lock().pending.pop_front()
    }

    /// Wait up to `timeout` for the next pending host request from any task.
    pub fn next_request_timeout(&self, timeout: Duration) -> Option<TaskRequest> {
        self.next_request_matching(None, timeout)
    }

    /// Pop the next pending host request for one task, if any.
    pub fn next_request_for(&self, task_id: &str) -> Option<TaskRequest> {
        let mut state = self.lock();
        let index = state
            .pending
            .iter()
            .position(|request| request.task_id() == task_id)?;
        state.pending.remove(index)
    }

    /// Wait up to `timeout` for a request belonging to one task.
    pub fn next_request_timeout_for(
        &self,
        task_id: &str,
        timeout: Duration,
    ) -> Option<TaskRequest> {
        self.next_request_matching(Some(task_id), timeout)
    }

    fn next_request_matching(
        &self,
        task_id: Option<&str>,
        timeout: Duration,
    ) -> Option<TaskRequest> {
        let deadline = Instant::now() + timeout;
        let mut state = self.lock();
        loop {
            if let Some(index) = state
                .pending
                .iter()
                .position(|request| task_id.is_none_or(|id| request.task_id() == id))
            {
                return state.pending.remove(index);
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let remaining = deadline.saturating_duration_since(now);
            let (guard, _) = self
                .wake
                .wait_timeout(state, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = guard;
        }
    }

    /// Complete an active request. Returns false for unknown, already
    /// completed, cancelled, or response-kind-mismatched requests.
    pub fn complete(&self, request_id: &str, response: TaskResponse) -> bool {
        let mut state = self.lock();
        let Some(kind) = state.active.get(request_id).copied() else {
            return false;
        };
        match (kind, response) {
            (TaskKind::Browser, TaskResponse::Browser { response }) => {
                state.active.remove(request_id);
                state
                    .browser_results
                    .insert(request_id.to_string(), Ok(response));
            }
            (TaskKind::Browser, TaskResponse::BrowserError { message }) => {
                state.active.remove(request_id);
                state
                    .browser_results
                    .insert(request_id.to_string(), Err(Error::Host(message)));
            }
            (TaskKind::VerificationCode, TaskResponse::VerificationCode { code }) => {
                state.active.remove(request_id);
                state.code_results.insert(request_id.to_string(), Ok(code));
            }
            (TaskKind::VerificationCode, TaskResponse::VerificationError { message }) => {
                state.active.remove(request_id);
                state
                    .code_results
                    .insert(request_id.to_string(), Err(Error::Host(message)));
            }
            (TaskKind::Http, TaskResponse::Http { response }) => {
                state.active.remove(request_id);
                state
                    .http_results
                    .insert(request_id.to_string(), Ok(response));
            }
            (TaskKind::Http, TaskResponse::HttpError { message }) => {
                state.active.remove(request_id);
                state
                    .http_results
                    .insert(request_id.to_string(), Err(Error::Http(message)));
            }
            _ => return false,
        }
        state
            .pending
            .retain(|request| request.request_id() != request_id);
        self.wake.notify_all();
        true
    }

    /// Cancel one pending or active request.
    pub fn cancel(&self, request_id: &str) -> bool {
        let mut state = self.lock();
        let was_active = state.active.remove(request_id).is_some();
        state.request_tasks.remove(request_id);
        state.browser_results.remove(request_id);
        state.code_results.remove(request_id);
        state.http_results.remove(request_id);
        state
            .pending
            .retain(|request| request.request_id() != request_id);
        self.wake.notify_all();
        was_active
    }

    /// Cancel every pending, active, or completed-but-unconsumed request owned
    /// by one task. Other tasks sharing this broker are unaffected.
    pub fn cancel_task(&self, task_id: &str) -> bool {
        let mut state = self.lock();
        let ids: Vec<String> = state
            .request_tasks
            .iter()
            .filter(|(_, owner)| owner.as_str() == task_id)
            .map(|(request_id, _)| request_id.clone())
            .collect();
        if ids.is_empty() {
            return false;
        }
        for request_id in &ids {
            state.active.remove(request_id);
            state.request_tasks.remove(request_id);
            state.browser_results.remove(request_id);
            state.code_results.remove(request_id);
            state.http_results.remove(request_id);
            state
                .pending
                .retain(|request| request.request_id() != request_id);
        }
        self.wake.notify_all();
        true
    }

    /// Cancel every pending/active request across all tasks.
    pub fn cancel_all(&self) {
        let mut state = self.lock();
        state.pending.clear();
        state.active.clear();
        state.request_tasks.clear();
        state.browser_results.clear();
        state.code_results.clear();
        state.http_results.clear();
        self.wake.notify_all();
    }

    pub fn is_active(&self, request_id: &str) -> bool {
        self.lock().active.contains_key(request_id)
    }

    fn take_code_result(&self, request_id: &str) -> Result<Option<Result<String>>> {
        let mut state = self.lock();
        if let Some(result) = state.code_results.remove(request_id) {
            state.active.remove(request_id);
            state.request_tasks.remove(request_id);
            return Ok(Some(result));
        }
        if !state.active.contains_key(request_id) {
            return Err(Error::Cancelled);
        }
        Ok(None)
    }

    fn take_http_result(&self, request_id: &str) -> Result<Option<Result<HttpResponse>>> {
        let mut state = self.lock();
        if let Some(result) = state.http_results.remove(request_id) {
            state.active.remove(request_id);
            state.request_tasks.remove(request_id);
            return Ok(Some(result));
        }
        if !state.active.contains_key(request_id) {
            return Err(Error::Cancelled);
        }
        Ok(None)
    }

    fn wait_code_result(&self, request_id: &str, wait: Duration) -> Result<()> {
        let mut state = self.lock();
        if state.code_results.contains_key(request_id) {
            return Ok(());
        }
        if !state.active.contains_key(request_id) {
            return Err(Error::Cancelled);
        }
        let (guard, _) = self
            .wake
            .wait_timeout(state, wait)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state = guard;
        if state.code_results.contains_key(request_id) || state.active.contains_key(request_id) {
            Ok(())
        } else {
            Err(Error::Cancelled)
        }
    }

    fn wait_http_result(&self, request_id: &str, wait: Duration) -> Result<()> {
        let mut state = self.lock();
        if state.http_results.contains_key(request_id) {
            return Ok(());
        }
        if !state.active.contains_key(request_id) {
            return Err(Error::Cancelled);
        }
        let (guard, _) = self
            .wake
            .wait_timeout(state, wait)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state = guard;
        if state.http_results.contains_key(request_id) || state.active.contains_key(request_id) {
            Ok(())
        } else {
            Err(Error::Cancelled)
        }
    }
}

impl TaskRequest {
    pub fn request_id(&self) -> &str {
        match self {
            Self::Browser { request_id, .. }
            | Self::VerificationCode { request_id, .. }
            | Self::Http { request_id, .. } => request_id,
        }
    }

    pub fn task_id(&self) -> &str {
        match self {
            Self::Browser { task_id, .. }
            | Self::VerificationCode { task_id, .. }
            | Self::Http { task_id, .. } => task_id,
        }
    }
}

impl EventSink for TaskBroker {
    fn emit(&self, event: EngineEvent) {
        let task_id = self.current_task();
        let mut state = self.lock();
        while state.events.len() >= self.event_capacity {
            state.events.pop_front();
        }
        state.events.push_back(TaskEvent { task_id, event });
        self.wake.notify_all();
    }
}

impl BrowserBroker for TaskBroker {
    fn submit(&self, request: BrowserHandshakeRequest) -> Result<()> {
        let task_id = self.current_task();
        let mut state = self.lock();
        if request.request_id.trim().is_empty() {
            return Err(Error::Host("browser request_id is empty".to_string()));
        }
        if state.active.contains_key(&request.request_id) {
            return Err(Error::Host(format!(
                "duplicate browser request_id `{}`",
                request.request_id
            )));
        }
        state
            .active
            .insert(request.request_id.clone(), TaskKind::Browser);
        state
            .request_tasks
            .insert(request.request_id.clone(), task_id.clone());
        state.pending.push_back(TaskRequest::Browser {
            task_id,
            request_id: request.request_id,
            request: request.request,
        });
        self.wake.notify_all();
        Ok(())
    }

    fn poll(&self, request_id: &str) -> Result<Option<BrowserResponse>> {
        let mut state = self.lock();
        if let Some(result) = state.browser_results.remove(request_id) {
            state.active.remove(request_id);
            state.request_tasks.remove(request_id);
            return result.map(Some);
        }
        if !state.active.contains_key(request_id) {
            return Err(Error::Cancelled);
        }
        Ok(None)
    }

    fn cancel(&self, request_id: &str) {
        TaskBroker::cancel(self, request_id);
    }

    fn verification_code(&self, image_url: &str) -> Result<String> {
        crate::cancel::check()?;
        let task_id = self.current_task();
        let request_id = format!(
            "verify-{}",
            self.next_verification.fetch_add(1, Ordering::Relaxed)
        );
        {
            let mut state = self.lock();
            state
                .active
                .insert(request_id.clone(), TaskKind::VerificationCode);
            state
                .request_tasks
                .insert(request_id.clone(), task_id.clone());
            state.pending.push_back(TaskRequest::VerificationCode {
                task_id,
                request_id: request_id.clone(),
                image_url: image_url.to_string(),
            });
            self.wake.notify_all();
        }
        let started = Instant::now();
        let timeout = Duration::from_secs(120);
        let result = loop {
            if let Err(error) = crate::cancel::check() {
                break Err(error);
            }
            match self.take_code_result(&request_id) {
                Ok(Some(result)) => break result,
                Ok(None) => {}
                Err(error) => break Err(error),
            }
            if started.elapsed() >= timeout {
                break Err(Error::Timeout {
                    operation: "verification code".to_string(),
                    after_ms: timeout.as_millis() as u64,
                });
            }
            let remaining = timeout.saturating_sub(started.elapsed());
            if let Err(error) =
                self.wait_code_result(&request_id, remaining.min(Duration::from_millis(20)))
            {
                break Err(error);
            }
        };
        if result.is_err() {
            self.cancel(&request_id);
        }
        result
    }
}

/// Worker-backed task with explicit, structured host interaction.
///
/// The closure runs on a dedicated worker thread with a task-scoped cancel
/// token installed as the active engine cancellation context. Browser and
/// verification calls become [`TaskRequest`] values instead of errors, so the
/// engine suspends in place and resumes when the host replies.
pub struct TaskHandle<T> {
    broker: Arc<TaskBroker>,
    task_id: String,
    cancel: CancelToken,
    join: Option<JoinHandle<Result<T>>>,
}

impl<T: Send + 'static> TaskHandle<T> {
    pub fn spawn<F>(broker: Arc<TaskBroker>, task: F) -> Result<Self>
    where
        F: FnOnce() -> Result<T> + Send + 'static,
    {
        let task_id = broker.next_task_id();
        let thread_task_id = task_id.clone();
        let thread_broker = broker.clone();
        let cancel = CancelToken::new();
        let thread_cancel = cancel.clone();
        let join = std::thread::Builder::new()
            .name("rule-rt-task".to_string())
            .spawn(move || {
                let _task_guard = TaskContextGuard::enter(thread_broker, thread_task_id);
                let _guard = crate::cancel::enter(thread_cancel.clone());
                thread_cancel.check()?;
                task()
            })
            .map_err(|error| Error::Host(format!("spawn task worker: {error}")))?;
        Ok(Self {
            broker,
            task_id,
            cancel,
            join: Some(join),
        })
    }

    pub fn task_id(&self) -> &str {
        &self.task_id
    }

    pub fn broker(&self) -> Arc<TaskBroker> {
        self.broker.clone()
    }

    pub fn cancel_token(&self) -> CancelToken {
        self.cancel.clone()
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
        self.broker.cancel_task(&self.task_id);
    }

    pub fn is_finished(&self) -> bool {
        self.join.as_ref().is_some_and(|join| join.is_finished())
    }

    pub fn next_request(&self) -> Option<TaskRequest> {
        self.broker.next_request_for(&self.task_id)
    }

    pub fn next_request_timeout(&self, timeout: Duration) -> Option<TaskRequest> {
        self.broker.next_request_timeout_for(&self.task_id, timeout)
    }

    pub fn complete(&self, request_id: &str, response: TaskResponse) -> bool {
        self.broker.complete(request_id, response)
    }

    pub fn is_active(&self, request_id: &str) -> bool {
        self.broker.is_active(request_id)
    }

    pub fn next_event(&self) -> Option<TaskEvent> {
        self.broker.next_event_for(&self.task_id)
    }

    pub fn next_event_timeout(&self, timeout: Duration) -> Option<TaskEvent> {
        self.broker.next_event_timeout_for(&self.task_id, timeout)
    }

    pub fn wait(mut self) -> Result<T> {
        let join = self
            .join
            .take()
            .ok_or_else(|| Error::Host("task already joined".to_string()))?;
        let result = match join.join() {
            Ok(result) => result,
            Err(_) => Err(Error::Host("task worker panicked".to_string())),
        };
        // A finished worker can no longer consume pending/active requests;
        // clean up any leftovers even when it returned an ordinary error.
        self.broker.cancel_task(&self.task_id);
        result
    }
}

impl<T> Drop for TaskHandle<T> {
    fn drop(&mut self) {
        if self.join.is_some() {
            self.cancel.cancel();
            self.broker.cancel_task(&self.task_id);
        }
    }
}

impl HttpTransport for TaskBroker {
    fn send(&self, request: HttpRequest) -> Result<HttpResponse> {
        let task_id = self.current_task();
        let request_id = format!("http-{}", self.next_http.fetch_add(1, Ordering::Relaxed));
        let cancel_token = request.cancel.clone();
        let timeout = request.timeout.unwrap_or(Duration::from_secs(120));
        crate::cancel::check()?;
        if let Some(token) = &cancel_token {
            token.check()?;
        }
        {
            let mut state = self.lock();
            state.active.insert(request_id.clone(), TaskKind::Http);
            state
                .request_tasks
                .insert(request_id.clone(), task_id.clone());
            state.pending.push_back(TaskRequest::Http {
                task_id,
                request_id: request_id.clone(),
                request,
            });
            self.wake.notify_all();
        }
        let started = Instant::now();
        let result = loop {
            if let Err(error) = crate::cancel::check() {
                break Err(error);
            }
            if let Some(token) = &cancel_token {
                if let Err(error) = token.check() {
                    break Err(error);
                }
            }
            match self.take_http_result(&request_id) {
                Ok(Some(result)) => break result,
                Ok(None) => {}
                Err(error) => break Err(error),
            }
            if started.elapsed() >= timeout {
                break Err(Error::Timeout {
                    operation: "http request".to_string(),
                    after_ms: timeout.as_millis() as u64,
                });
            }
            let remaining = timeout.saturating_sub(started.elapsed());
            if let Err(error) =
                self.wait_http_result(&request_id, remaining.min(Duration::from_millis(20)))
            {
                break Err(error);
            }
        };
        if result.is_err() {
            self.cancel(&request_id);
        }
        result
    }
}
