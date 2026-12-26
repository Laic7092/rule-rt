use ego_tree::NodeId;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cbc::cipher::{
    block_padding::{NoPadding, Pkcs7, ZeroPadding},
    BlockDecryptMut, BlockEncryptMut, KeyIvInit,
};
use chrono::{TimeZone, Utc};
use rquickjs::context::EvalOptions;
use rquickjs::{Context, Ctx, Function, Object, Persistent, Runtime, Value as JsValue};
use serde_json::json;
use sha1::Sha1;
use sha2::{Digest, Sha256};

use crate::cancel::CancelToken;
use crate::dom::{self, Item};
use crate::engine::{build_operation_vars, fetch_url_with_context, FetchInput};
use crate::error::{Error, Result};
use crate::host::{BrowserRequest, HostBridge};
use crate::http::HttpSession;
use crate::pipeline::item_to_text;
use crate::rule::{with_compiled_rule, RulePlan};
use crate::spec::{Book, BookSource, Chapter, RssArticle};
use crate::store::{SharedCacheStore, SharedVariableStore};

#[derive(Clone)]
pub struct RuntimeState {
    pub http: Arc<HttpSession>,
    pub host: HostBridge,
    pub source: std::sync::Arc<BookSource>,
    pub source_base: url::Url,
    pub variables: SharedVariableStore,
    pub cache: SharedCacheStore,
    pub key: Option<String>,
    pub page: i32,
    pub book: Option<Arc<Book>>,
    pub chapter: Option<Arc<Chapter>>,
    pub rss_article: Option<Arc<RssArticle>>,
    pub cancel: CancelToken,
    pub js: JsConfig,
    pub workers: std::sync::Arc<crate::async_runtime::WorkerPool>,
}

/// Resource governance for the embedded JavaScript runtime.
#[derive(Debug, Clone)]
pub struct JsConfig {
    /// Wall-clock timeout for a single script evaluation.
    pub timeout: Duration,
    /// QuickJS heap/stack memory limit in bytes.
    pub memory_limit: usize,
    /// QuickJS native stack limit in bytes.
    pub max_stack_size: usize,
}

impl Default for JsConfig {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(8),
            memory_limit: 64 * 1024 * 1024,
            max_stack_size: 1024 * 1024,
        }
    }
}

fn js_config(runtime_state: Option<&RuntimeState>) -> JsConfig {
    runtime_state
        .map(|state| state.js.clone())
        .unwrap_or_default()
}

#[derive(Clone)]
struct JsDeadline {
    state: Arc<Mutex<JsDeadlineState>>,
}

struct JsDeadlineState {
    deadline: Instant,
    paused_at: Option<Instant>,
    pause_depth: usize,
}

struct JsDeadlinePause(JsDeadline);

impl Drop for JsDeadlinePause {
    fn drop(&mut self) {
        self.0.resume();
    }
}

impl JsDeadline {
    fn new(timeout: Duration) -> Self {
        Self {
            state: Arc::new(Mutex::new(JsDeadlineState {
                deadline: Instant::now() + timeout,
                paused_at: None,
                pause_depth: 0,
            })),
        }
    }

    fn expired(&self) -> bool {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = state.paused_at.unwrap_or_else(Instant::now);
        now >= state.deadline
    }

    /// Blocking host calls do not execute JS, so pause the script timeout
    /// while they run and resume with the remaining budget afterwards.
    fn pause(&self) -> JsDeadlinePause {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.pause_depth == 0 {
            state.paused_at = Some(Instant::now());
        }
        state.pause_depth += 1;
        JsDeadlinePause(self.clone())
    }

    fn resume(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.pause_depth == 0 {
            return;
        }
        state.pause_depth -= 1;
        if state.pause_depth == 0 {
            if let Some(paused_at) = state.paused_at.take() {
                let elapsed = Instant::now().saturating_duration_since(paused_at);
                state.deadline += elapsed;
            }
        }
    }

    fn guard(&self) -> JsDeadlinePause {
        self.pause()
    }
}

thread_local! {
    static ACTIVE_JS_DEADLINE: RefCell<Option<JsDeadline>> = const { RefCell::new(None) };
}

fn build_runtime(config: &JsConfig) -> Result<Runtime> {
    let runtime = Runtime::new().map_err(|error| Error::Js(error.to_string()))?;
    runtime.set_max_stack_size(config.max_stack_size.max(64 * 1024));
    runtime.set_memory_limit(config.memory_limit.max(1024 * 1024));
    runtime.set_interrupt_handler(Some(Box::new(|| {
        crate::cancel::is_cancelled()
            || ACTIVE_JS_DEADLINE.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .is_some_and(JsDeadline::expired)
            })
    })));
    Ok(runtime)
}

struct ActiveDeadlineGuard {
    previous: Option<JsDeadline>,
}

impl Drop for ActiveDeadlineGuard {
    fn drop(&mut self) {
        ACTIVE_JS_DEADLINE.with(|slot| *slot.borrow_mut() = self.previous.take());
    }
}

fn install_active_deadline(deadline: JsDeadline) -> ActiveDeadlineGuard {
    let previous = ACTIVE_JS_DEADLINE.with(|slot| slot.borrow_mut().replace(deadline));
    ActiveDeadlineGuard { previous }
}

fn active_deadline() -> Option<JsDeadline> {
    ACTIVE_JS_DEADLINE.with(|slot| slot.borrow().clone())
}

const MAX_SESSION_EVALS: u64 = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
struct JsSessionKey {
    js_lib: String,
    native_js: String,
    source_info: String,
    book_info: String,
    chapter_info: String,
    rss_info: String,
    memory_limit: usize,
    max_stack_size: usize,
}

/// Reusable QuickJS runtime/context for repeated field evaluations on the
/// same thread. Baseline globals (shim + jsLib) are restored before every
/// evaluation and the context is rebuilt periodically to bound mutation leaks.
struct JsSession {
    // Drop order matters: persistent handles must die before the runtime.
    baseline: Option<Persistent<Object<'static>>>,
    context: Context,
    _runtime: Runtime,
    key: JsSessionKey,
    evals: u64,
}

thread_local! {
    static JS_SESSION: RefCell<Option<JsSession>> = const { RefCell::new(None) };
    static JS_SESSION_ACTIVE: Cell<bool> = const { Cell::new(false) };
}

struct SessionActiveGuard {
    previous: bool,
}

impl Drop for SessionActiveGuard {
    fn drop(&mut self) {
        JS_SESSION_ACTIVE.with(|active| active.set(self.previous));
    }
}


pub struct RuntimeGuard {
    previous: Option<Arc<RuntimeState>>,
    _cancel_guard: crate::cancel::CancelGuard,
}

impl Drop for RuntimeGuard {
    fn drop(&mut self) {
        crate::dom::clear_query_cache();
        crate::rule::clear_compiled_rule_cache();
        clear_documents();
        ACTIVE_CONTENT_CACHE.with(|cache| *cache.borrow_mut() = ContentScopeCache::default());
        ACTIVE_RUNTIME.with(|cell| *cell.borrow_mut() = self.previous.take());
    }
}

impl RuntimeState {
    pub fn enter(self) -> RuntimeGuard {
        let _cancel_guard = crate::cancel::enter(self.cancel.clone());
        let previous = ACTIVE_RUNTIME.with(|cell| cell.borrow_mut().replace(Arc::new(self)));
        RuntimeGuard {
            previous,
            _cancel_guard,
        }
    }
}

#[derive(Default)]
struct ContentScopeCache {
    html: Option<Rc<str>>,
    body: Option<ContentBody>,
    base_url: Option<Rc<str>>,
    vars: Option<Rc<HashMap<String, String>>>,
}

thread_local! {
    static ACTIVE_RUNTIME: RefCell<Option<Arc<RuntimeState>>> = const { RefCell::new(None) };
    static ACTIVE_CONTENT: RefCell<Option<Rc<ContentScope>>> = const { RefCell::new(None) };
    static ACTIVE_CONTENT_CACHE: RefCell<ContentScopeCache> =
        RefCell::new(ContentScopeCache::default());
    static ACTIVE_ASYNC_HTTP: RefCell<Option<Rc<AsyncHttpHub>>> = const { RefCell::new(None) };
}

struct AsyncHttpCompletion {
    id: u64,
    result: std::result::Result<String, String>,
}

struct AsyncHttpHub {
    sender: std::sync::mpsc::Sender<AsyncHttpCompletion>,
    receiver: RefCell<std::sync::mpsc::Receiver<AsyncHttpCompletion>>,
    next_id: Cell<u64>,
    pending: Cell<usize>,
    cancel: CancelToken,
}

impl AsyncHttpHub {
    fn new(cancel: CancelToken) -> Self {
        let (sender, receiver) = std::sync::mpsc::channel();
        Self {
            sender,
            receiver: RefCell::new(receiver),
            next_id: Cell::new(0),
            pending: Cell::new(0),
            cancel,
        }
    }
}

struct AsyncHttpHubGuard {
    previous: Option<Rc<AsyncHttpHub>>,
    hub: Rc<AsyncHttpHub>,
}

impl Drop for AsyncHttpHubGuard {
    fn drop(&mut self) {
        self.hub.cancel.cancel();
        ACTIVE_ASYNC_HTTP.with(|slot| *slot.borrow_mut() = self.previous.take());
    }
}

fn install_async_http_hub() -> AsyncHttpHubGuard {
    let cancel = crate::cancel::current()
        .map(|token| token.child())
        .unwrap_or_default();
    let hub = Rc::new(AsyncHttpHub::new(cancel));
    let previous = ACTIVE_ASYNC_HTTP.with(|slot| slot.borrow_mut().replace(hub.clone()));
    AsyncHttpHubGuard { previous, hub }
}

fn active_async_http() -> Option<Rc<AsyncHttpHub>> {
    ACTIVE_ASYNC_HTTP.with(|slot| slot.borrow().clone())
}

struct RegisteredDoc {
    handle: dom::DocumentHandle,
    document_root_id: Option<NodeId>,
    wrapper_root_id: Option<NodeId>,
    #[allow(dead_code)]
    version: u64,
}

impl RegisteredDoc {
    fn root_id(&self, document_mode: bool) -> Option<NodeId> {
        if document_mode {
            self.document_root_id
        } else {
            self.wrapper_root_id
        }
    }
}

thread_local! {
    static DOC_REGISTRY: RefCell<Vec<RegisteredDoc>> = const { RefCell::new(Vec::new()) };
}

fn register_entry(
    handle: dom::DocumentHandle,
    document_root_id: Option<NodeId>,
    wrapper_root_id: Option<NodeId>,
) -> u32 {
    DOC_REGISTRY.with(|cell| {
        let mut registry = cell.borrow_mut();
        if let Some(index) = registry.iter().position(|entry| {
            entry.handle.ptr_eq(&handle)
                && entry.document_root_id == document_root_id
                && entry.wrapper_root_id == wrapper_root_id
        }) {
            return index as u32 + 1;
        }
        registry.push(RegisteredDoc {
            handle,
            document_root_id,
            wrapper_root_id,
            version: 0,
        });
        registry.len() as u32
    })
}

fn register_document(html: &str) -> u32 {
    let handle = dom::DocumentHandle::parse(html);
    let document_root_id = Some(handle.root_id());
    let wrapper_root_id = Some(handle.with(|tree| dom::wrapper_root_id(html, tree)));
    register_entry(handle, document_root_id, wrapper_root_id)
}

fn register_shared_document(
    handle: dom::DocumentHandle,
    wrapper_root_id: NodeId,
    document_root_id: Option<NodeId>,
) -> u32 {
    register_entry(handle, document_root_id, Some(wrapper_root_id))
}

fn clear_documents() {
    DOC_REGISTRY.with(|cell| cell.borrow_mut().clear());
}

#[derive(Clone)]
enum ContentBody {
    Html(Rc<str>),
    Document {
        doc: dom::DocumentHandle,
        node: NodeId,
    },
    Elements(Vec<crate::js::JsElementHandle>),
}

impl ContentBody {
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Html(left), Self::Html(right)) => left == right,
            (
                Self::Document { doc: left, node: left_node },
                Self::Document { doc: right, node: right_node },
            ) => left.ptr_eq(right) && left_node == right_node,
            (Self::Elements(left), Self::Elements(right)) => {
                left.len() == right.len()
                    && left.iter().zip(right).all(|(left, right)| {
                        left.node == right.node && left.doc.ptr_eq(&right.doc)
                    })
            }
            _ => false,
        }
    }
}

struct ContentScope {
    body: ContentBody,
    base_url: Rc<str>,
    vars: Rc<HashMap<String, String>>,
}

struct ContentGuard {
    previous: Option<Rc<ContentScope>>,
}

impl Drop for ContentGuard {
    fn drop(&mut self) {
        ACTIVE_CONTENT.with(|cell| *cell.borrow_mut() = self.previous.take());
    }
}

fn activate_content(
    body: ContentBody,
    base_url: Rc<str>,
    vars: Rc<HashMap<String, String>>,
) -> ContentGuard {
    ACTIVE_CONTENT.with(|cell| {
        let mut slot = cell.borrow_mut();
        let previous = slot.take();
        let current = match &previous {
            Some(previous)
                if previous.body.same(&body)
                    && previous.base_url == base_url
                    && previous.vars.as_ref() == vars.as_ref() =>
            {
                Rc::clone(previous)
            }
            _ => Rc::new(ContentScope {
                body,
                base_url,
                vars,
            }),
        };
        *slot = Some(current);
        ContentGuard { previous }
    })
}

fn content_scope_body(
    body: ContentBody,
    base_url: &str,
    vars: &HashMap<String, String>,
) -> ContentGuard {
    let (body, base_url, vars) = ACTIVE_CONTENT_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.body = Some(body.clone());
        let base_url = reuse_or_replace_str(&mut cache.base_url, base_url);
        let vars = match &cache.vars {
            Some(existing) if existing.as_ref() == vars => Rc::clone(existing),
            _ => {
                let value = Rc::new(vars.clone());
                cache.vars = Some(Rc::clone(&value));
                value
            }
        };
        (body, base_url, vars)
    });
    activate_content(body, base_url, vars)
}

fn content_scope(html: &str, base_url: &str, vars: &HashMap<String, String>) -> ContentGuard {
    let (body, base_url, vars) = ACTIVE_CONTENT_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let html = reuse_or_replace_str(&mut cache.html, html);
        let body = ContentBody::Html(html);
        cache.body = Some(body.clone());
        let base_url = reuse_or_replace_str(&mut cache.base_url, base_url);
        let vars = match &cache.vars {
            Some(existing) if existing.as_ref() == vars => Rc::clone(existing),
            _ => {
                let value = Rc::new(vars.clone());
                cache.vars = Some(Rc::clone(&value));
                value
            }
        };
        (body, base_url, vars)
    });
    activate_content(body, base_url, vars)
}

fn content_scope_input(
    input: &JsInput,
    base_url: &str,
    vars: &HashMap<String, String>,
) -> ContentGuard {
    match input {
        JsInput::Text(text) => content_scope(text, base_url, vars),
        JsInput::Html(html) => content_scope(html, base_url, vars),
        JsInput::Elements(items) => content_scope(&items.join("\n"), base_url, vars),
        JsInput::Json(value) => content_scope(&value.to_string(), base_url, vars),
        JsInput::Document { doc, node } => content_scope_body(
            ContentBody::Document {
                doc: doc.clone(),
                node: *node,
            },
            base_url,
            vars,
        ),
        JsInput::DocumentElements(handles) => content_scope_body(
            ContentBody::Elements(handles.clone()),
            base_url,
            vars,
        ),
    }
}

fn reuse_or_replace_str(slot: &mut Option<Rc<str>>, value: &str) -> Rc<str> {
    if let Some(existing) = slot {
        if existing.as_ref() == value {
            return Rc::clone(existing);
        }
    }
    let owned: Rc<str> = Rc::from(value);
    *slot = Some(Rc::clone(&owned));
    owned
}

fn active_runtime() -> Option<Arc<RuntimeState>> {
    ACTIVE_RUNTIME.with(|cell| cell.borrow().clone())
}

fn active_content() -> Option<Rc<ContentScope>> {
    ACTIVE_CONTENT.with(|cell| cell.borrow().clone())
}

#[derive(Debug, Clone)]
pub enum JsInput {
    Text(String),
    Html(String),
    Elements(Vec<String>),
    Json(serde_json::Value),
    Document {
        doc: dom::DocumentHandle,
        node: NodeId,
    },
    DocumentElements(Vec<crate::js::JsElementHandle>),
}

thread_local! {
    static HEADER_EVAL_ACTIVE: Cell<bool> = const { Cell::new(false) };
}

pub fn eval_source_header(script: &str, source_url: &str) -> HashMap<String, String> {
    if HEADER_EVAL_ACTIVE.with(|active| active.replace(true)) {
        return HashMap::new();
    }
    let result = eval_js(
        script,
        &JsInput::Text(String::new()),
        source_url,
        &HashMap::new(),
    );
    HEADER_EVAL_ACTIVE.with(|active| active.set(false));
    let Ok(text) = result else {
        return HashMap::new();
    };
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(&text)
    else {
        return HashMap::new();
    };
    map.into_iter()
        .filter(|(_, value)| !value.is_null())
        .map(|(key, value)| {
            let value = match value {
                serde_json::Value::String(text) => text,
                other => other.to_string(),
            };
            (key, value)
        })
        .collect()
}

pub fn eval_js(
    script: &str,
    input: &JsInput,
    base_url: &str,
    vars: &HashMap<String, String>,
) -> Result<String> {
    eval_js_with_bindings(script, input, base_url, vars, &[])
}

/// Evaluate a script whose result is consumed as scalar text (a field, URL
/// fragment, or template expression). A JavaScript Array coerces through
/// `String(array)` like Rhino's `NativeArray.toString()` instead of leaking a
/// JSON array representation into string rules. List-producing callers keep
/// using [`eval_js`] so arrays remain structured for item expansion.
pub fn eval_js_scalar(
    script: &str,
    input: &JsInput,
    base_url: &str,
    vars: &HashMap<String, String>,
) -> Result<String> {
    eval_js_with_bindings_mode(script, input, base_url, vars, &[], true)
}

/// Evaluate a script after exposing typed global bindings to it.
pub fn eval_js_with_bindings(
    script: &str,
    input: &JsInput,
    base_url: &str,
    vars: &HashMap<String, String>,
    bindings: &[(&str, serde_json::Value)],
) -> Result<String> {
    eval_js_with_bindings_mode(script, input, base_url, vars, bindings, false)
}

fn eval_js_with_bindings_mode(
    script: &str,
    input: &JsInput,
    base_url: &str,
    vars: &HashMap<String, String>,
    bindings: &[(&str, serde_json::Value)],
    scalar: bool,
) -> Result<String> {
    crate::cancel::check()?;
    let runtime_state = active_runtime();
    let _content = content_scope_input(input, base_url, vars);

    with_js_context(runtime_state.as_ref(), |ctx| {
        set_input(ctx, input, base_url, vars, runtime_state.as_deref())?;
        set_bindings(ctx, bindings)?;
        run_script_mode(ctx, script, scalar)
    })
}

/// Evaluate `loginCheckJs` with the response exposed as a `StrResponse`.
///
/// The script sees `result.body()`, `result.url()`, `result.code()`,
/// `result.headers()` and may assign a new `StrResponse` back to `result`.
pub fn eval_login_check_response(
    script: &str,
    body: &str,
    url: &str,
    status: u16,
    headers: &HashMap<String, String>,
    vars: &HashMap<String, String>,
) -> Result<Option<crate::js::LoginCheckResponse>> {
    crate::cancel::check()?;
    let script = script.trim();
    if script.is_empty() {
        return Ok(None);
    }
    let runtime_state = active_runtime();
    let _content = content_scope(body, url, vars);
    let output = with_js_context(runtime_state.as_ref(), |ctx| {
        set_input(
            ctx,
            &JsInput::Text(body.to_string()),
            url,
            vars,
            runtime_state.as_deref(),
        )?;
        let envelope = json!({
            "body": body,
            "url": url,
            "code": status,
            "headers": headers,
            "isSuccessful": (200..300).contains(&status),
        });
        let setup = format!(
            "globalThis.result = globalThis.__makeStrResponse({});\
             globalThis.__initialResult = globalThis.result;",
            envelope
        );
        eval_raw(ctx, &setup).map_err(Error::Js)?;
        let mut value = match eval_raw(ctx, script) {
            Ok(value) => value,
            Err(error) => {
                let wrapped = format!("(function() {{\n{script}\n}})()");
                eval_raw(ctx, &wrapped).map_err(|second| {
                    if error.contains("return") || second.contains("return") {
                        Error::Js(second)
                    } else {
                        Error::Js(error)
                    }
                })?
            }
        };
        if value.is_undefined() || value.is_null() {
            if let Ok(fallback) = eval_raw(
                ctx,
                "(function(){ return (result !== __initialResult) ? result : undefined; })()",
            ) {
                if !fallback.is_undefined() && !fallback.is_null() {
                    value = fallback;
                }
            }
        }
        ctx.globals()
            .set("__loginResultForOutput", value)
            .map_err(js_err)?;
        let out = eval_raw(ctx, "globalThis.__loginCheckOutput(__loginResultForOutput)")
            .map_err(Error::Js)?;
        Ok::<String, Error>(
            out.as_string()
                .and_then(|value| value.to_string().ok())
                .unwrap_or_default(),
        )
    })?;
    Ok(parse_login_check_output(&output, body, url, status))
}

fn parse_login_check_output(
    output: &str,
    body: &str,
    _url: &str,
    _status: u16,
) -> Option<crate::js::LoginCheckResponse> {
    let trimmed = output.trim();
    if trimmed.is_empty() || trimmed == "undefined" || trimmed == "null" {
        return None;
    }
    if let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(trimmed) {
        if let Some(body_value) = map.get("body") {
            let body = match body_value {
                serde_json::Value::String(text) => text.clone(),
                serde_json::Value::Null => String::new(),
                other => other.to_string(),
            };
            return Some(crate::js::LoginCheckResponse {
                body,
                url: map
                    .get("url")
                    .and_then(serde_json::Value::as_str)
                    .filter(|value| !value.trim().is_empty())
                    .map(str::to_string),
                status: map
                    .get("code")
                    .and_then(serde_json::Value::as_u64)
                    .map(|code| code.min(u16::MAX as u64) as u16),
            });
        }
    }
    (trimmed != body.trim()).then(|| crate::js::LoginCheckResponse {
        body: trimmed.to_string(),
        url: None,
        status: None,
    })
}

fn set_bindings(ctx: &Ctx<'_>, bindings: &[(&str, serde_json::Value)]) -> Result<()> {
    let globals = ctx.globals();
    for (name, value) in bindings {
        let parsed: JsValue = ctx
            .json_parse(value.to_string())
            .map_err(|error| Error::Js(error.to_string()))?;
        globals.set(*name, parsed).map_err(js_err)?;
    }
    Ok(())
}

pub fn eval_url_script(
    script: &str,
    base_url: &str,
    vars: &HashMap<String, String>,
    result_input: &str,
) -> Result<String> {
    crate::cancel::check()?;
    let runtime_state = active_runtime();
    let _content = content_scope("", base_url, vars);
    with_js_context(runtime_state.as_ref(), |ctx| {
        set_input(
            ctx,
            &JsInput::Text(result_input.to_string()),
            base_url,
            vars,
            runtime_state.as_deref(),
        )?;
        run_script(ctx, script)
    })
}

fn install_runtime_libraries(ctx: &Ctx<'_>) -> Result<()> {
    eval_raw(ctx, include_str!("js_shim.js")).map_err(Error::Js)?;
    eval_raw(ctx, include_str!("js_shim_native.js")).map_err(Error::Js)?;
    Ok(())
}

fn eval_source_lib(ctx: &Ctx<'_>, state: Option<&RuntimeState>) -> Result<()> {
    let Some(source) = state else {
        return Ok(());
    };
    if let Some(lib) = source
        .source
        .js_lib
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        eval_raw(ctx, lib)
            .map_err(|error| Error::Js(format!("jsLib failed: {error}")))?;
    }
    if let Some(native) = source
        .source
        .native_js
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        eval_raw(ctx, native)
            .map_err(|error| Error::Js(format!("native JS source failed to load: {error}")))?;
    }
    Ok(())
}

fn source_info_value(source: &BookSource) -> serde_json::Value {
    json!({
        "key": source.book_source_url,
        "bookSourceUrl": source.book_source_url,
        "name": source.book_source_name,
        "comment": source.book_source_comment.clone().unwrap_or_default(),
        "variableComment": source.variable_comment.clone().unwrap_or_default(),
        "type": source.source_type(),
    })
}

fn book_info_value(source: &BookSource, book: Option<&Book>) -> serde_json::Value {
    let default_book = Book::default();
    let book = book.unwrap_or(&default_book);
    let mut value = serde_json::to_value(book).unwrap_or_else(|_| json!({}));
    if let Some(map) = value.as_object_mut() {
        map.entry("origin".to_string())
            .or_insert_with(|| json!(source.book_source_url));
        map.entry("originName".to_string())
            .or_insert_with(|| json!(source.book_source_name));
        map.entry("latestChapterTitle".to_string())
            .or_insert_with(|| json!(book.last_chapter));
        map.entry("latestChapterTime".to_string())
            .or_insert_with(|| json!(book.update_time));
        map.entry("customTag".to_string())
            .or_insert_with(|| json!(book.kind));
        map.entry("customCoverUrl".to_string())
            .or_insert_with(|| json!(book.cover_url));
        map.entry("customIntro".to_string())
            .or_insert_with(|| json!(book.intro));
        map.entry("charset".to_string()).or_insert_with(|| json!(""));
        map.entry("type".to_string())
            .or_insert_with(|| json!(source.source_type()));
        map.entry("group".to_string())
            .or_insert_with(|| json!(source.book_source_group.clone().unwrap_or_default()));
        map.entry("originOrder".to_string())
            .or_insert_with(|| json!(source.custom_order.unwrap_or(0)));
        map.entry("lastCheckTime".to_string()).or_insert_with(|| json!(0));
        map.entry("lastCheckCount".to_string()).or_insert_with(|| json!(0));
        map.entry("totalChapterNum".to_string()).or_insert_with(|| json!(0));
        map.entry("durChapterTitle".to_string()).or_insert_with(|| json!(""));
        map.entry("durChapterIndex".to_string()).or_insert_with(|| json!(0));
        map.entry("durChapterPos".to_string()).or_insert_with(|| json!(0));
        map.entry("durChapterTime".to_string()).or_insert_with(|| json!(0));
        map.entry("canUpdate".to_string()).or_insert_with(|| json!(true));
        map.entry("order".to_string()).or_insert_with(|| json!(0));
        map.entry("variable".to_string()).or_insert_with(|| json!(""));
    }
    value
}

fn chapter_info_value(book: Option<&Book>, chapter: Option<&Chapter>) -> serde_json::Value {
    let default_chapter = Chapter::default();
    let chapter = chapter.unwrap_or(&default_chapter);
    let mut value = serde_json::to_value(chapter).unwrap_or_else(|_| json!({}));
    if let Some(map) = value.as_object_mut() {
        map.entry("baseUrl".to_string())
            .or_insert_with(|| json!(chapter.url));
        map.entry("bookUrl".to_string()).or_insert_with(|| {
            json!(book.map(|book| book.book_url.clone()).unwrap_or_default())
        });
        map.entry("index".to_string())
            .or_insert_with(|| json!(chapter.index));
        map.entry("resourceUrl".to_string())
            .or_insert_with(|| json!(chapter.url));
        map.entry("tag".to_string())
            .or_insert_with(|| json!(chapter.update_time));
        map.entry("start".to_string()).or_insert_with(|| json!(0));
        map.entry("end".to_string()).or_insert_with(|| json!(0));
        map.entry("variable".to_string()).or_insert_with(|| json!(""));
    }
    value
}

fn rss_info_value(article: Option<&RssArticle>) -> serde_json::Value {
    let default_article = RssArticle::default();
    serde_json::to_value(article.unwrap_or(&default_article)).unwrap_or_else(|_| json!({}))
}

fn session_key(state: Option<&RuntimeState>) -> JsSessionKey {
    let config = js_config(state);
    let js_lib = state
        .and_then(|state| {
            state
                .source
                .js_lib
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
        .unwrap_or("")
        .to_string();
    JsSessionKey {
        js_lib,
        native_js: state
            .and_then(|state| state.source.native_js.clone())
            .unwrap_or_default(),
        source_info: state
            .map(|state| source_info_value(&state.source).to_string())
            .unwrap_or_default(),
        book_info: state
            .map(|state| {
                book_info_value(&state.source, state.book.as_deref()).to_string()
            })
            .unwrap_or_default(),
        chapter_info: state
            .map(|state| {
                chapter_info_value(state.book.as_deref(), state.chapter.as_deref()).to_string()
            })
            .unwrap_or_default(),
        rss_info: state
            .map(|state| {
                rss_info_value(state.rss_article.as_deref()).to_string()
            })
            .unwrap_or_default(),
        memory_limit: config.memory_limit,
        max_stack_size: config.max_stack_size,
    }
}

fn snapshot_baseline(ctx: &Ctx<'_>) -> Result<Persistent<Object<'static>>> {
    let value = eval_raw(
        ctx,
        "(function(){ var holder = {}; var keys = Object.getOwnPropertyNames(globalThis); \
         for (var i = 0; i < keys.length; i++) { \
           var key = keys[i]; \
           holder[key] = Object.getOwnPropertyDescriptor(globalThis, key); \
         } \
         return holder; })()",
    )
    .map_err(Error::Js)?;
    let object = value
        .into_object()
        .ok_or_else(|| Error::Js("baseline snapshot is not an object".to_string()))?;
    Ok(Persistent::save(ctx, object))
}

fn reset_baseline(ctx: &Ctx<'_>, baseline: &Persistent<Object<'static>>) -> Result<()> {
    let holder = baseline.clone().restore(ctx).map_err(js_err)?;
    let globals = ctx.globals();
    globals
        .set("__engineResetHolder", holder)
        .map_err(js_err)?;
    eval_raw(
        ctx,
        "(function(){ \
           var holder = globalThis.__engineResetHolder; \
           try { delete globalThis.__engineResetHolder; } catch (e) {} \
           if (!holder) return; \
           var keep = {}; \
           var keys = Object.keys(holder); \
           for (var i = 0; i < keys.length; i++) { \
             var key = keys[i]; \
             keep[key] = true; \
             try { Object.defineProperty(globalThis, key, holder[key]); } catch (e) {} \
           } \
           var current = Object.getOwnPropertyNames(globalThis); \
           for (var j = 0; j < current.length; j++) { \
             var key = current[j]; \
             if (!keep[key] && key.indexOf('__engineReset') !== 0) { \
               try { delete globalThis[key]; } catch (e) {} \
             } \
           } \
           if (typeof globalThis.__engineResetShim === 'function') { \
             try { globalThis.__engineResetShim(); } catch (e) {} \
           } \
         })()",
    )
    .map_err(Error::Js)?;
    Ok(())
}

fn build_session(
    key: JsSessionKey,
    state: Option<&Arc<RuntimeState>>,
    config: &JsConfig,
    deadline: &JsDeadline,
) -> Result<JsSession> {
    let runtime = build_runtime(config)?;
    let context = Context::full(&runtime).map_err(|error| Error::Js(error.to_string()))?;
    let baseline = context.with(|ctx| {
        install_host(&ctx, state, deadline.clone())?;
        install_runtime_libraries(&ctx)?;
        eval_source_lib(&ctx, state.map(|state| state.as_ref()))?;
        snapshot_baseline(&ctx)
    })?;
    Ok(JsSession {
        baseline: Some(baseline),
        context,
        _runtime: runtime,
        key,
        evals: 0,
    })
}

fn with_js_context<R>(
    state: Option<&Arc<RuntimeState>>,
    f: impl FnOnce(&Ctx<'_>) -> Result<R>,
) -> Result<R> {
    crate::cancel::check()?;
    let state_ref = state.map(|state| state.as_ref());
    let config = js_config(state_ref);
    let timeout = config.timeout;
    let deadline = JsDeadline::new(timeout);
    let _deadline_guard = install_active_deadline(deadline.clone());
    let nested = JS_SESSION_ACTIVE.with(|active| active.replace(true));
    let _active_guard = SessionActiveGuard { previous: nested };
    let _async_http_guard = install_async_http_hub();
    let result = if nested {
        // Re-entrant evaluation (for example a JS rule calling a Java helper
        // that evaluates another rule) cannot share the locked session runtime.
        let runtime = build_runtime(&config)?;
        let context = Context::full(&runtime).map_err(|error| Error::Js(error.to_string()))?;
        context.with(|ctx| {
            install_host(&ctx, state, deadline.clone())?;
            install_runtime_libraries(&ctx)?;
            eval_source_lib(&ctx, state_ref)?;
            f(&ctx)
        })
    } else {
        let key = session_key(state_ref);
        JS_SESSION.with(|slot| {
            let mut slot = slot.borrow_mut();
            let rebuild = slot
                .as_ref()
                .is_none_or(|session| session.key != key || session.evals >= MAX_SESSION_EVALS);
            if rebuild {
                *slot = Some(build_session(key.clone(), state, &config, &deadline)?);
            }
            let session = slot.as_mut().expect("session was just built");
            session.evals += 1;
            let baseline = session
                .baseline
                .as_ref()
                .expect("session baseline exists")
                .clone();
            session.context.with(|ctx| {
                reset_baseline(&ctx, &baseline)?;
                install_host(&ctx, state, deadline.clone())?;
                f(&ctx)
            })
        })
    };
    if crate::cancel::is_cancelled() {
        return Err(Error::Cancelled);
    }
    if deadline.expired() {
        return Err(Error::Timeout {
            operation: "javascript evaluation".to_string(),
            after_ms: timeout.as_millis() as u64,
        });
    }
    result
}

fn secure_random_int() -> f64 {
    let mut bytes = [0u8; 4];
    if getrandom::getrandom(&mut bytes).is_err() {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        std::time::Instant::now().hash(&mut hasher);
        std::thread::current().id().hash(&mut hasher);
        return (hasher.finish() as u32 as i32) as f64;
    }
    i32::from_ne_bytes(bytes) as f64
}

fn doc_op(
    doc_id: u32,
    document_mode: bool,
    path_json: &str,
    op: &str,
    arg1: &str,
    arg2: &str,
) -> String {
    let path: Vec<usize> = serde_json::from_str(path_json).unwrap_or_default();
    DOC_REGISTRY.with(|cell| {
        let registry = cell.borrow();
        let Some(entry) = doc_id
            .checked_sub(1)
            .and_then(|index| registry.get(index as usize))
        else {
            return match op {
                "context" => "null".to_string(),
                "select" | "childrenContext" => "[]".to_string(),
                _ => String::new(),
            };
        };
        let root_id = entry.root_id(document_mode);
        entry.handle.with(|tree| {
            let element = root_id.and_then(|root_id| dom::element_at_root_path(tree, root_id, &path));
            match op {
                "text" => element
                    .map(|element| dom::element_text(&element))
                    .unwrap_or_default(),
                "ownText" => element
                    .map(|element| dom::own_text(&element))
                    .unwrap_or_default(),
                "innerHtml" => element
                    .map(|element| dom::inner_html(&element))
                    .unwrap_or_default(),
                "outerHtml" => element
                    .map(|element| dom::outer_html(&element))
                    .unwrap_or_default(),
                "documentHtml" => dom::serialize_document(tree),
                "attr" => element
                    .and_then(|element| dom::element_attr_value(&element, arg1))
                    .unwrap_or_default(),
                "hasAttr" => {
                    if element
                        .and_then(|element| dom::element_attr_value(&element, arg1))
                        .is_some()
                    {
                        "1".to_string()
                    } else {
                        String::new()
                    }
                }
                "data" => element
                    .map(|element| dom::element_data_value(&element))
                    .unwrap_or_default(),
                "tagName" => element
                    .map(|element| element.value().name().to_string())
                    .unwrap_or_default(),
                "title" => element
                    .map(|element| dom::element_title_value(&element))
                    .unwrap_or_default(),
                "hasClass" => {
                    if element.is_some_and(|element| dom::element_has_class_value(&element, arg1)) {
                        "1".to_string()
                    } else {
                        String::new()
                    }
                }
                "childrenContext" => {
                    let contexts = element
                        .map(dom::element_children_contexts)
                        .unwrap_or_default();
                    serde_json::to_string(&contexts).unwrap_or_else(|_| "[]".to_string())
                }
                "context" => root_id
                    .and_then(|root_id| dom::context_at_root_in_doc(tree, root_id, &path))
                    .and_then(|context| serde_json::to_string(&context).ok())
                    .unwrap_or_else(|| "null".to_string()),
                "select" => {
                    let root = if arg2 == "document" {
                        Some(tree.root_element())
                    } else {
                        element
                    };
                    let contexts = match root {
                        Some(root) => dom::select_contexts_in_element(tree, root, arg1),
                        None => Vec::new(),
                    };
                    serde_json::to_string(&contexts).unwrap_or_else(|_| "[]".to_string())
                }
                _ => String::new(),
            }
        })
    })
}

fn doc_select_by(
    doc_id: u32,
    document_mode: bool,
    path_json: &str,
    op: &str,
    key: &str,
    value: &str,
) -> String {
    let path: Vec<usize> = serde_json::from_str(path_json).unwrap_or_default();
    DOC_REGISTRY.with(|cell| {
        let registry = cell.borrow();
        let Some(entry) = doc_id
            .checked_sub(1)
            .and_then(|index| registry.get(index as usize))
        else {
            return "[]".to_string();
        };
        let contexts = entry.handle.with(|tree| {
            let Some(root) = entry
                .root_id(document_mode)
                .and_then(|root_id| dom::element_at_root_path(tree, root_id, &path))
            else {
                return Vec::new();
            };
            dom::select_by_in_element(root, op, key, value)
        });
        serde_json::to_string(&contexts).unwrap_or_else(|_| "[]".to_string())
    })
}

fn mutate_document(
    doc_id: u32,
    document_mode: bool,
    path_json: &str,
    op: &str,
    name: &str,
    value: &str,
) -> String {
    let Some(path) = serde_json::from_str::<Vec<usize>>(path_json).ok() else {
        return "{\"found\":false}".to_string();
    };
    DOC_REGISTRY.with(|cell| {
        let mut registry = cell.borrow_mut();
        let Some(entry) = doc_id
            .checked_sub(1)
            .and_then(|index| registry.get_mut(index as usize))
        else {
            return "{\"found\":false}".to_string();
        };
        let Some(root_id) = entry.root_id(document_mode) else {
            return "{\"found\":false}".to_string();
        };
        let mutation = entry.handle.with_mut(|tree| {
            dom::mutate_document_tree(tree, root_id, &path, op, name, value)
        });
        let Some(mutation) = mutation else {
            return "{\"found\":false}".to_string();
        };
        if entry.document_root_id == Some(root_id) {
            entry.document_root_id = mutation.root_id;
        }
        if entry.wrapper_root_id == Some(root_id) {
            entry.wrapper_root_id = mutation.root_id;
        }
        entry.version += 1;
        serde_json::json!({
            "found": true,
            "root": mutation.root,
            "target": mutation.target,
        })
        .to_string()
    })
}
fn install_host(ctx: &Ctx<'_>, state: Option<&Arc<RuntimeState>>, _deadline: JsDeadline) -> Result<()> {
    let globals = ctx.globals();
    let host_ready: bool = globals.get("__engineHostReady").unwrap_or(false);
    if !host_ready {
        install_host_functions(ctx, &globals)?;
        globals.set("__engineHostReady", true).map_err(js_err)?;
    }
    if let Some(state) = state {
        let source_info = source_info_value(&state.source);
        let source_value: JsValue = ctx
            .json_parse(source_info.to_string())
            .map_err(|error| Error::Js(error.to_string()))?;
        globals.set("__sourceInfo", source_value).map_err(js_err)?;
        let book_json = book_info_value(&state.source, state.book.as_deref());
        let book_value: JsValue = ctx
            .json_parse(book_json.to_string())
            .map_err(|error| Error::Js(error.to_string()))?;
        globals.set("__bookInfo", book_value).map_err(js_err)?;
        let chapter_json = chapter_info_value(state.book.as_deref(), state.chapter.as_deref());
        let chapter_value: JsValue = ctx
            .json_parse(chapter_json.to_string())
            .map_err(|error| Error::Js(error.to_string()))?;
        globals
            .set("__chapterInfo", chapter_value)
            .map_err(js_err)?;
        let rss_json = rss_info_value(state.rss_article.as_deref());
        let rss_value: JsValue = ctx
            .json_parse(rss_json.to_string())
            .map_err(|error| Error::Js(error.to_string()))?;
        globals.set("__rssArticleInfo", rss_value).map_err(js_err)?;
        globals
            .set("__key", state.key.clone().unwrap_or_default())
            .map_err(js_err)?;
        globals.set("__page", state.page).map_err(js_err)?;
    }
    Ok(())
}

fn install_host_functions<'js>(ctx: &Ctx<'js>, globals: &Object<'js>) -> Result<()> {
    // The JS shim caches `globalThis.__native`; callbacks read the active
    // runtime/deadline from thread-local state so the table is installed once
    // per JS context instead of rebuilt on every evaluation.
    let native: Object = match globals.get("__native") {
        Ok(native) => native,
        Err(_) => Object::new(ctx.clone()).map_err(js_err)?,
    };

    native
        .set(
            "registerDoc",
            Function::new(ctx.clone(), |html: String| -> u32 { register_document(&html) })
                .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "docOp",
            Function::new(
                ctx.clone(),
                |doc_id: u32,
                 document_mode: bool,
                 path_json: String,
                 op: String,
                 arg1: String,
                 arg2: String|
                 -> String {
                    doc_op(
                        doc_id,
                        document_mode,
                        &path_json,
                        &op,
                        &arg1,
                        &arg2,
                    )
                },
            )
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "docSelectBy",
            Function::new(
                ctx.clone(),
                |doc_id: u32,
                 document_mode: bool,
                 path_json: String,
                 op: String,
                 key: String,
                 value: String|
                 -> String {
                    doc_select_by(doc_id, document_mode, &path_json, &op, &key, &value)
                },
            )
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "mutateAt",
            Function::new(
                ctx.clone(),
                |doc_id: u32,
                 document_mode: bool,
                 path_json: String,
                 op: String,
                 name: String,
                 value: String|
                 -> String {
                    mutate_document(doc_id, document_mode, &path_json, &op, &name, &value)
                },
            )
            .map_err(js_err)?,
        )
        .map_err(js_err)?;

    native
        .set(
            "cryptoRandomInt",
            Function::new(ctx.clone(), secure_random_int).map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "cryptoJsSource",
            Function::new(ctx.clone(), || -> &'static str { include_str!("assets/cryptojs.min.js") })
                .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "javaShimSource",
            Function::new(ctx.clone(), || -> &'static str { include_str!("js_shim_java.js") })
                .map_err(js_err)?,
        )
        .map_err(js_err)?;

    native
        .set(
            "http",
            Function::new(
                ctx.clone(),
                move |method: String, url: String, body: String, headers_json: String| -> String {
                    let _deadline_refresh = active_deadline().map(|deadline| deadline.guard());
                    let Some(state) = active_runtime() else {
                        return json!({"ok": false, "error": "no active http session"}).to_string();
                    };
                    let spec = crate::request::UrlSpec::parse(url.trim());
                    let extra_headers: HashMap<String, String> =
                        serde_json::from_str(&headers_json).unwrap_or_default();
                    let effective_method = spec
                        .method
                        .clone()
                        .unwrap_or_else(|| method.trim().to_ascii_uppercase());
                    let default_body =
                        (!body.is_empty() || effective_method == "POST").then_some(body.as_str());
                    let vars = build_operation_vars(
                        &state.source,
                        &state.variables,
                        state.key.as_deref(),
                        state.page,
                        state.book.as_deref(),
                        state.chapter.as_deref(),
                    );
                    match fetch_url_with_context(
                        &state.http,
                        &state.host,
                        &state.source,
                        &state.source_base,
                        FetchInput {
                            spec: &spec,
                            extra_headers: &extra_headers,
                            default_method: Some(method.as_str()),
                            default_body,
                            source_regex: None,
                        },
                        &vars,
                    ) {
                        Ok(fetched) => json!({
                            "ok": true,
                            "body": fetched.body,
                            "url": fetched.final_url,
                            "code": fetched.status,
                            "headers": fetched.headers,
                        })
                        .to_string(),
                        Err(error) => {
                            json!({"ok": false, "error": error.to_string(), "body": ""}).to_string()
                        }
                    }
                },
            )
            .map_err(js_err)?,
        )
        .map_err(js_err)?;

    native
        .set(
            "browserRender",
            Function::new(
                ctx.clone(),
                move |url: String, html: String, script: String| -> String {
                    let _deadline_refresh = active_deadline().map(|deadline| deadline.guard());
                    let Some(state) = active_runtime() else {
                        return json!({"ok": false, "error": "browser capability is not configured"})
                            .to_string();
                    };
                    if !state.host.has_browser() {
                        return json!({"ok": false, "error": "browser capability is not configured"})
                            .to_string();
                    }
                    if crate::cancel::is_cancelled() {
                        return json!({"ok": false, "error": "operation cancelled", "body": ""})
                            .to_string();
                    }
                    if let Err(error) = state.http.acquire_rate_limit() {
                        return json!({"ok": false, "error": error.to_string(), "body": ""})
                            .to_string();
                    }
                    if crate::cancel::is_cancelled() {
                        return json!({"ok": false, "error": "operation cancelled", "body": ""})
                            .to_string();
                    }
                    let has_script = !script.trim().is_empty();
                    let request = BrowserRequest {
                        headers: state.http.request_headers_for(&url),
                        url: url.clone(),
                        html: (!html.is_empty()).then_some(html),
                        script: has_script.then_some(script),
                        cancel: crate::cancel::current(),
                        ..Default::default()
                    };
                    let rendered = crate::browser::browser_request(
                        &state.host,
                        Some(state.source.book_source_url.clone()),
                        request,
                        false,
                        state.http.max_response_bytes(),
                    );
                    match rendered {
                        Ok(response) => {
                            let final_url = if response.final_url.trim().is_empty() {
                                url
                            } else {
                                response.final_url
                            };
                            for cookie in &response.cookies {
                                state.http.cookie_set(&final_url, cookie);
                            }
                            json!({
                                "ok": true,
                                "body": response.html,
                                "url": final_url,
                                "code": if response.status == 0 { 200 } else { response.status },
                                "headers": response.headers,
                            })
                            .to_string()
                        }
                        Err(error) => {
                            json!({"ok": false, "error": error.to_string(), "body": ""}).to_string()
                        }
                    }
                },
            )
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "browserOpen",
            Function::new(
                ctx.clone(),
                move |url: String, title: String, html: String| -> String {
                    let _deadline_refresh = active_deadline().map(|deadline| deadline.guard());
                    let Some(state) = active_runtime() else {
                        return json!({"ok": false, "error": "browser capability is not configured"})
                            .to_string();
                    };
                    if !state.host.has_browser() {
                        return json!({"ok": false, "error": "browser capability is not configured"})
                            .to_string();
                    }
                    if crate::cancel::is_cancelled() {
                        return json!({"ok": false, "error": "operation cancelled", "body": ""})
                            .to_string();
                    }
                    if let Err(error) = state.http.acquire_rate_limit() {
                        return json!({"ok": false, "error": error.to_string(), "body": ""})
                            .to_string();
                    }
                    if crate::cancel::is_cancelled() {
                        return json!({"ok": false, "error": "operation cancelled", "body": ""})
                            .to_string();
                    }
                    let request = BrowserRequest {
                        headers: state.http.request_headers_for(&url),
                        url: url.clone(),
                        html: (!html.is_empty()).then_some(html),
                        title: (!title.is_empty()).then_some(title),
                        wait_for_user: true,
                        cancel: crate::cancel::current(),
                        ..Default::default()
                    };
                    let opened = crate::browser::browser_request(
                        &state.host,
                        Some(state.source.book_source_url.clone()),
                        request,
                        true,
                        state.http.max_response_bytes(),
                    );
                    match opened {
                        Ok(response) => {
                            let final_url = if response.final_url.trim().is_empty() {
                                url
                            } else {
                                response.final_url
                            };
                            for cookie in &response.cookies {
                                state.http.cookie_set(&final_url, cookie);
                            }
                            json!({
                                "ok": true,
                                "body": response.html,
                                "url": final_url,
                                "code": if response.status == 0 { 200 } else { response.status },
                                "headers": response.headers,
                            })
                            .to_string()
                        }
                        Err(error) => {
                            json!({"ok": false, "error": error.to_string(), "body": ""}).to_string()
                        }
                    }
                },
            )
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "browserVerificationCode",
            Function::new(ctx.clone(), move |image_url: String| -> String {
                let _deadline_refresh = active_deadline().map(|deadline| deadline.guard());
                let Some(state) = active_runtime() else {
                    return json!({"ok": false, "error": "browser capability is not configured"})
                        .to_string();
                };
                if !state.host.has_browser() {
                    return json!({"ok": false, "error": "browser capability is not configured"})
                        .to_string();
                }
                match crate::browser::browser_verification_code(
                    &state.host,
                    Some(state.source.book_source_url.clone()),
                    &image_url,
                ) {
                    Ok(code) => json!({"ok": true, "code": code}).to_string(),
                    Err(error) => json!({"ok": false, "error": error.to_string()}).to_string(),
                }
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;

    native
        .set(
            "body",
            Function::new(ctx.clone(), |html: String| -> String {
                dom::html_node_body(&html)
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "head",
            Function::new(ctx.clone(), |html: String| -> String {
                dom::html_node_head(&html)
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "wrapDepth",
            Function::new(ctx.clone(), |html: String| -> usize {
                dom::html_node_wrapper_depth(&html)
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;

    native
        .set(
            "getString",
            Function::new(ctx.clone(), |rule: String| -> String {
                get_string_from_content(&rule).unwrap_or_default()
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "getStringList",
            Function::new(ctx.clone(), |rule: String| -> String {
                get_string_list_from_content(&rule)
                    .map(|values| serde_json::to_string(&values).unwrap_or_else(|_| "[]".into()))
                    .unwrap_or_else(|_| "[]".to_string())
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "getElements",
            Function::new(ctx.clone(), |rule: String| -> String {
                get_elements_from_content(&rule)
                    .map(|values| serde_json::to_string(&values).unwrap_or_else(|_| "[]".into()))
                    .unwrap_or_else(|_| "[]".to_string())
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "getStringIn",
            Function::new(ctx.clone(), |rule: String, html: String| -> String {
                get_string_from_html(&rule, &html).unwrap_or_default()
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "getStringListIn",
            Function::new(ctx.clone(), |rule: String, html: String| -> String {
                get_string_list_from_html(&rule, &html)
                    .map(|values| serde_json::to_string(&values).unwrap_or_else(|_| "[]".into()))
                    .unwrap_or_else(|_| "[]".to_string())
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "getElementsIn",
            Function::new(ctx.clone(), |rule: String, html: String| -> String {
                get_elements_from_html(&rule, &html)
                    .map(|values| serde_json::to_string(&values).unwrap_or_else(|_| "[]".into()))
                    .unwrap_or_else(|_| "[]".to_string())
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;

    native
        .set(
            "sourceVarGet",
            Function::new(ctx.clone(), move || -> String {
                let state_clone = active_runtime();
                state_clone
                    .as_ref()
                    .and_then(|state| {
                        state.variables.get(
                            &crate::store::source_namespace(&state.source.book_source_url),
                            "__source_variable",
                        )
                    })
                    .unwrap_or_default()
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "sourceVarSet",
            Function::new(ctx.clone(), move |value: String| -> bool {
                let Some(state) = active_runtime() else {
                    return false;
                };
                state.variables.set(
                    &crate::store::source_namespace(&state.source.book_source_url),
                    "__source_variable",
                    &value,
                );
                true
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "cacheGet",
            Function::new(ctx.clone(), move |key: String| -> Option<String> {
                let state_clone = active_runtime();
                state_clone.as_ref().and_then(|state| {
                    state.cache.get(
                        &crate::store::source_namespace(&state.source.book_source_url),
                        &key,
                    )
                })
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "cacheSet",
            Function::new(ctx.clone(), move |key: String, value: String| -> bool {
                let Some(state) = active_runtime() else {
                    return false;
                };
                state.cache.set(
                    &crate::store::source_namespace(&state.source.book_source_url),
                    &key,
                    &value,
                    None,
                );
                true
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "sourceGet",
            Function::new(ctx.clone(), move |key: String| -> String {
                let state_clone = active_runtime();
                state_clone
                    .as_ref()
                    .and_then(|state| {
                        state.variables.get(
                            &crate::store::source_namespace(&state.source.book_source_url),
                            &format!("__source_kv:{key}"),
                        )
                    })
                    .unwrap_or_default()
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "sourcePut",
            Function::new(ctx.clone(), move |key: String, value: String| -> String {
                if let Some(state) = active_runtime() {
                    state.variables.set(
                        &crate::store::source_namespace(&state.source.book_source_url),
                        &format!("__source_kv:{key}"),
                        &value,
                    );
                }
                value
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "bookVarGet",
            Function::new(ctx.clone(), move |key: String| -> String {
                let state_clone = active_runtime();
                state_clone
                    .as_ref()
                    .and_then(|state| {
                        let book = state.book.as_deref()?;
                        state.variables.get(
                            &crate::store::book_namespace(
                                &state.source.book_source_url,
                                &book.book_url,
                            ),
                            &key,
                        )
                    })
                    .unwrap_or_default()
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "bookVarSet",
            Function::new(ctx.clone(), move |key: String, value: String| -> bool {
                let Some(state) = active_runtime() else {
                    return false;
                };
                let Some(book) = state.book.as_deref() else {
                    return false;
                };
                state.variables.set(
                    &crate::store::book_namespace(&state.source.book_source_url, &book.book_url),
                    &key,
                    &value,
                );
                true
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "chapterVarGet",
            Function::new(ctx.clone(), move |key: String| -> String {
                let state_clone = active_runtime();
                state_clone
                    .as_ref()
                    .and_then(|state| {
                        let chapter = state.chapter.as_deref()?;
                        state.variables.get(
                            &crate::store::chapter_namespace(
                                &state.source.book_source_url,
                                &chapter.url,
                            ),
                            &key,
                        )
                    })
                    .unwrap_or_default()
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "chapterVarSet",
            Function::new(ctx.clone(), move |key: String, value: String| -> bool {
                let Some(state) = active_runtime() else {
                    return false;
                };
                let Some(chapter) = state.chapter.as_deref() else {
                    return false;
                };
                state.variables.set(
                    &crate::store::chapter_namespace(&state.source.book_source_url, &chapter.url),
                    &key,
                    &value,
                );
                true
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "cacheDelete",
            Function::new(ctx.clone(), move |key: String| -> bool {
                let state_clone = active_runtime();
                state_clone
                    .as_ref()
                    .map(|state| {
                        state.cache.remove(
                            &crate::store::source_namespace(&state.source.book_source_url),
                            &key,
                        )
                    })
                    .unwrap_or(false)
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "cookieGet",
            Function::new(ctx.clone(), move |url: String| -> String {
                let state_clone = active_runtime();
                state_clone
                    .as_ref()
                    .map(|state| state.http.cookie_get(&url))
                    .unwrap_or_default()
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "cookieSet",
            Function::new(ctx.clone(), move |url: String, cookie: String| -> bool {
                let state_clone = active_runtime();
                state_clone
                    .as_ref()
                    .map(|state| state.http.cookie_set(&url, &cookie))
                    .unwrap_or(false)
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;

    native
        .set(
            "log",
            Function::new(ctx.clone(), move |message: String| {
                if let Some(state) = active_runtime() {
                    let sink = state.host.event_sink();
                    crate::event::emit(
                        sink.as_ref(),
                        crate::event::EngineEvent::JsLog {
                            source_url: Some(state.source.book_source_url.clone()),
                            message,
                        },
                    );
                }
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "sleep",
            Function::new(ctx.clone(), move |ms: f64| {
                if ms.is_finite() && ms > 0.0 {
                    let total = Duration::from_millis(ms.min(10_000.0) as u64);
                    let until = Instant::now() + total;
                    let Some(deadline) = active_deadline() else {
                        return;
                    };
                    while !crate::cancel::is_cancelled() && !deadline.expired() {
                        let now = Instant::now();
                        if now >= until {
                            break;
                        }
                        std::thread::sleep((until - now).min(Duration::from_millis(10)));
                    }
                }
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "md5",
            Function::new(ctx.clone(), |text: String| -> String {
                let digest = md5::Md5::digest(text.as_bytes());
                hex::encode(digest)
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "md5_16",
            Function::new(ctx.clone(), |text: String| -> String {
                let digest = hex::encode(md5::Md5::digest(text.as_bytes()));
                digest.get(8..24).unwrap_or_default().to_string()
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "sha1",
            Function::new(ctx.clone(), |text: String| -> String {
                hex::encode(Sha1::digest(text.as_bytes()))
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "sha256",
            Function::new(ctx.clone(), |text: String| -> String {
                hex::encode(Sha256::digest(text.as_bytes()))
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "base64Encode",
            Function::new(ctx.clone(), |text: String| -> String {
                use base64::Engine as _;
                base64::engine::general_purpose::STANDARD.encode(text.as_bytes())
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "base64EncodeBytes",
            Function::new(ctx.clone(), |bytes_json: String| -> String {
                use base64::Engine as _;
                let bytes: Vec<u8> = serde_json::from_str(&bytes_json).unwrap_or_default();
                base64::engine::general_purpose::STANDARD.encode(bytes)
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "base64Decode",
            Function::new(ctx.clone(), |text: String| -> String {
                let bytes = decode_base64_bytes(&text);
                String::from_utf8_lossy(&bytes).into_owned()
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "base64DecodeBytes",
            Function::new(ctx.clone(), |text: String| -> String {
                serde_json::to_string(&decode_base64_bytes(&text))
                    .unwrap_or_else(|_| "[]".to_string())
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "strToBytes",
            Function::new(ctx.clone(), |text: String, charset: String| -> String {
                let bytes = encode_text_charset(&text, &charset);
                serde_json::to_string(&bytes).unwrap_or_else(|_| "[]".to_string())
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "bytesToStr",
            Function::new(
                ctx.clone(),
                |bytes_json: String, charset: String| -> String {
                    let bytes: Vec<u8> = serde_json::from_str(&bytes_json).unwrap_or_default();
                    decode_text_charset(&bytes, &charset)
                },
            )
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "digestHex",
            Function::new(ctx.clone(), |alg: String, text: String| -> String {
                let alg = alg.to_ascii_lowercase();
                if alg.contains("md5") {
                    hex::encode(md5::Md5::digest(text.as_bytes()))
                } else if alg.contains("sha-256") || alg.contains("sha256") {
                    hex::encode(Sha256::digest(text.as_bytes()))
                } else if alg.contains("sha-1") || alg.contains("sha1") {
                    hex::encode(Sha1::digest(text.as_bytes()))
                } else {
                    hex::encode(md5::Md5::digest(text.as_bytes()))
                }
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "urlEncode",
            Function::new(ctx.clone(), |text: String| -> String {
                urlencoding::encode(&text).into_owned()
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "hmacBytes",
            Function::new(
                ctx.clone(),
                |alg: String, key_json: String, msg_json: String| -> String {
                    let key: Vec<u8> = serde_json::from_str(&key_json).unwrap_or_default();
                    let msg: Vec<u8> = serde_json::from_str(&msg_json).unwrap_or_default();
                    let out = hmac_bytes(&alg, &key, &msg);
                    serde_json::to_string(&out).unwrap_or_else(|_| "[]".to_string())
                },
            )
            .map_err(js_err)?,
        )
        .map_err(js_err)?;

    native
        .set(
            "ruleString",
            Function::new(
                ctx.clone(),
                |rule: String, html: String, base_url: String| -> String {
                    rule_string_with_base(&rule, &html, &base_url)
                },
            )
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "ruleList",
            Function::new(
                ctx.clone(),
                |rule: String, html: String, base_url: String| -> String {
                    rule_list_with_base(&rule, &html, &base_url)
                },
            )
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "ruleElements",
            Function::new(
                ctx.clone(),
                |rule: String, html: String, base_url: String| -> String {
                    rule_elements_with_base(&rule, &html, &base_url)
                },
            )
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "renderRule",
            Function::new(ctx.clone(), |template: String, base_url: String| -> String {
                render_rule_with_base(&template, &base_url)
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "fetchRuleAsync",
            Function::new(ctx.clone(), |template: String, base_url: String| -> String {
                start_async_fetch_rule(&template, &base_url)
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "httpAsync",
            Function::new(
                ctx.clone(),
                |method: String,
                 url: String,
                 body: String,
                 headers_json: String,
                 _base_url: String|
                 -> String {
                    let extra_headers: HashMap<String, String> =
                        serde_json::from_str(&headers_json).unwrap_or_default();
                    let method_upper = method.trim().to_ascii_uppercase();
                    let default_method = Some(method_upper.clone());
                    let default_body =
                        (!body.is_empty() || method_upper == "POST").then_some(body);
                    start_async_http_job(url, extra_headers, default_method, default_body)
                },
            )
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "resolveUrl",
            Function::new(ctx.clone(), |value: String, base_url: String| -> String {
                resolve_url_with_base(&value, &base_url)
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "replaceRegex",
            Function::new(
                ctx.clone(),
                |text: String, raw: String, base_url: String| -> String {
                    replace_regex_text(&text, &raw, &base_url)
                },
            )
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "evalScriptIn",
            Function::new(
                ctx.clone(),
                |script: String, html: String, base_url: String| -> String {
                    eval_script_in(&script, &html, &base_url)
                },
            )
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "jsonPath",
            Function::new(ctx.clone(), |json: String, path: String| -> String {
                let value: serde_json::Value =
                    serde_json::from_str(&json).unwrap_or(serde_json::Value::Null);
                let path = path.trim();
                let normalized = if path.starts_with('$') {
                    path.to_string()
                } else if let Some(rest) = path.strip_prefix('.') {
                    format!("${rest}")
                } else {
                    format!("$.{path}")
                };
                match jsonpath_lib::select(&value, &normalized) {
                    Ok(mut items) if items.len() == 1 => {
                        serde_json::to_string(items.remove(0)).unwrap_or_else(|_| "null".into())
                    }
                    Ok(items) => serde_json::to_string(&items).unwrap_or_else(|_| "null".into()),
                    Err(_) => "null".to_string(),
                }
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "symmetric",
            Function::new(ctx.clone(), |payload: String| -> String {
                symmetric_js(&payload)
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "timeFormatUTC",
            Function::new(
                ctx.clone(),
                |timestamp: f64, format: String, sh: i64| -> String {
                    java_time_format_utc(timestamp, &format, sh)
                },
            )
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
    native
        .set(
            "toNumChapter",
            Function::new(ctx.clone(), |input: String| -> String {
                java_to_num_chapter(&input)
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;

    globals.set("__native", native).map_err(js_err)?;
    Ok(())
}

fn set_input(
    ctx: &Ctx<'_>,
    input: &JsInput,
    base_url: &str,
    vars: &HashMap<String, String>,
    state: Option<&RuntimeState>,
) -> Result<()> {
    let globals = ctx.globals();
    let result_v: JsValue = match input {
        JsInput::Text(text) => ctx
            .json_parse(serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into()))
            .map_err(js_err)?,
        JsInput::Html(html) => {
            let doc_id = register_document(html);
            globals.set("__initialDocId", doc_id).map_err(js_err)?;
            // `__wrapDom` is installed by the JS shim and creates a Jsoup-like
            // element wrapper backed by the registered document handle.
            eval_raw(ctx, "(__wrapDom(__initialDocId))").map_err(Error::Js)?
        }
        JsInput::Elements(items) => {
            let doc_ids: Vec<u32> = items
                .iter()
                .map(|item| register_document(item))
                .collect();
            globals
                .set(
                    "__initialDocIds",
                    serde_json::to_string(&doc_ids).unwrap_or_else(|_| "[]".into()),
                )
                .map_err(js_err)?;
            eval_raw(ctx, "(__wrapDomElements(__initialDocIds))").map_err(Error::Js)?
        }
        JsInput::Json(value) => ctx
            .json_parse(value.to_string())
            .map_err(|error| Error::Js(error.to_string()))?,
        JsInput::Document { doc, node } => {
            let document_root = doc.root_id();
            let doc_id = register_shared_document(doc.clone(), *node, Some(document_root));
            globals.set("__initialDocId", doc_id).map_err(js_err)?;
            eval_raw(ctx, "(__wrapDom(__initialDocId))").map_err(Error::Js)?
        }
        JsInput::DocumentElements(handles) => {
            let doc_ids: Vec<u32> = handles
                .iter()
                .map(|handle| {
                    let document_root = handle.doc.root_id();
                    register_shared_document(
                        handle.doc.clone(),
                        handle.node,
                        Some(document_root),
                    )
                })
                .collect();
            globals
                .set(
                    "__initialDocIds",
                    serde_json::to_string(&doc_ids).unwrap_or_else(|_| "[]".into()),
                )
                .map_err(js_err)?;
            eval_raw(ctx, "(__wrapDomElements(__initialDocIds))").map_err(Error::Js)?
        }
    };
    globals.set("result", result_v.clone()).map_err(js_err)?;
    globals.set("__initialResult", result_v).map_err(js_err)?;
    let input_text = eval_raw(ctx, "__engineConvert(__initialResult)")
        .map_err(Error::Js)?
        .as_string()
        .and_then(|value| value.to_string().ok())
        .unwrap_or_default();
    globals.set("input", input_text.clone()).map_err(js_err)?;
    globals.set("src", input_text).map_err(js_err)?;
    if matches!(input, JsInput::Json(_)) {
        eval_raw(
            ctx,
            "(function(){ try { if (globalThis.result && typeof globalThis.result === 'object') { \
             globalThis.__resultJson = JSON.stringify(globalThis.result); \
             Object.defineProperty(globalThis.result, '__toOutput', {value: function(){ return JSON.stringify(this); }, configurable: true}); \
             Object.defineProperty(globalThis.result, 'toString', {value: function(){ return JSON.stringify(this); }, configurable: true}); \
             Object.defineProperty(globalThis.result, Symbol.toPrimitive, {value: function(){ return JSON.stringify(this); }, configurable: true}); } } catch(e) {} })()",
        )
        .map_err(Error::Js)?;
    }
    globals.set("base_url", base_url).map_err(js_err)?;
    globals.set("baseUrl", base_url).map_err(js_err)?;
    globals.set("url", base_url).map_err(js_err)?;
    globals
        .set("key", state.and_then(|s| s.key.clone()).unwrap_or_default())
        .map_err(js_err)?;
    globals
        .set("page", state.map(|s| s.page).unwrap_or(1))
        .map_err(js_err)?;
    if !vars.is_empty() {
        let filtered: serde_json::Map<String, serde_json::Value> = vars
            .iter()
            .filter(|(name, _)| name.as_str() != "key" && name.as_str() != "page")
            .map(|(name, value)| (name.clone(), serde_json::Value::String(value.clone())))
            .collect();
        let parsed: JsValue = ctx
            .json_parse(serde_json::Value::Object(filtered).to_string())
            .map_err(|error| Error::Js(error.to_string()))?;
        globals.set("__engineVars", parsed).map_err(js_err)?;
        // Only expose operation variables that do not collide with engine or
        // compatibility-layer globals (`result`, `url`, `java`, `source`, ...).
        eval_raw(
            ctx,
            "(function(){ var v = globalThis.__engineVars; try { delete globalThis.__engineVars; } catch (e) {} \
             if (!v || typeof v !== 'object') return; \
             var keys = Object.keys(v); \
             for (var i = 0; i < keys.length; i++) { \
               var k = keys[i]; \
               if (k === 'key' || k === 'page' || k === '__engineVars') continue; \
               try { if (k in globalThis) continue; globalThis[k] = v[k]; } catch (e) {} \
             } })()",
        )
        .map_err(Error::Js)?;
    }
    Ok(())
}

fn run_script(ctx: &Ctx<'_>, script: &str) -> Result<String> {
    run_script_mode(ctx, script, false)
}

fn wait_async_http_completion() -> Result<Option<AsyncHttpCompletion>> {
    let Some(hub) = active_async_http() else {
        return Ok(None);
    };
    if hub.pending.get() == 0 {
        return Ok(None);
    }
    // Waiting for network I/O is not JavaScript execution time.
    let _deadline_guard = active_deadline().map(|deadline| deadline.guard());
    loop {
        crate::cancel::check()?;
        let receiver = hub.receiver.borrow();
        match receiver.try_recv() {
            Ok(completion) => {
                drop(receiver);
                hub.pending.set(hub.pending.get().saturating_sub(1));
                return Ok(Some(completion));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                return Err(Error::Host(
                    "async HTTP completion channel disconnected".to_string(),
                ));
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
        match receiver.recv_timeout(Duration::from_millis(10)) {
            Ok(completion) => {
                drop(receiver);
                hub.pending.set(hub.pending.get().saturating_sub(1));
                return Ok(Some(completion));
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err(Error::Host(
                    "async HTTP completion channel disconnected".to_string(),
                ));
            }
        }
    }
}

fn settle_async_http_completion(ctx: &Ctx<'_>, completion: AsyncHttpCompletion) -> Result<()> {
    let settle: Function = ctx
        .globals()
        .get("__nativeSettleAsync")
        .map_err(js_err)?;
    let id = completion.id.to_string();
    let call_result = match completion.result {
        Ok(payload) => settle.call::<_, ()>((id, true, payload)),
        Err(error) => settle.call::<_, ()>((id, false, error)),
    };
    call_result.map_err(|error| {
        let caught = ctx.catch();
        if let Some(exception) = caught.as_exception() {
            let message = exception.message().unwrap_or_default();
            return Error::Js(format!("async HTTP settle failed: {message}"));
        }
        Error::Js(format!("async HTTP settle failed: {error}"))
    })
}

fn resolve_script_value<'js>(ctx: &Ctx<'js>, value: JsValue<'js>) -> Result<JsValue<'js>> {
    let mut current = value;
    loop {
        let Some(promise) = current.as_promise() else {
            return Ok(current);
        };
        let resolved = loop {
            crate::cancel::check()?;
            if active_deadline().is_some_and(|deadline| deadline.expired()) {
                return Err(Error::Timeout {
                    operation: "javascript promise".to_string(),
                    after_ms: js_config(active_runtime().as_deref()).timeout.as_millis() as u64,
                });
            }
            match promise.result::<JsValue>() {
                Some(Ok(value)) => break value,
                Some(Err(_)) => {
                    let caught = ctx.catch();
                    let message = if let Some(exception) = caught.as_exception() {
                        let message = exception.message().unwrap_or_default();
                        let stack = exception.stack().unwrap_or_default();
                        format!("{message}\n{stack}").trim().to_string()
                    } else if let Some(string) = caught.as_string() {
                        string.to_string().unwrap_or_default()
                    } else {
                        "promise rejected".to_string()
                    };
                    return Err(Error::Js(message));
                }
                None => {
                    if ctx.execute_pending_job() {
                        continue;
                    }
                    if let Some(completion) = wait_async_http_completion()? {
                        settle_async_http_completion(ctx, completion)?;
                        continue;
                    }
                    return Err(Error::Js(
                        "Promise is still pending after all queued jobs and host requests completed"
                            .to_string(),
                    ));
                }
            }
        };
        current = resolved;
    }
}

fn run_script_mode(ctx: &Ctx<'_>, script: &str, scalar: bool) -> Result<String> {
    let mut value = match eval_raw(ctx, script) {
        Ok(value) => value,
        Err(error) => {
            let wrapped = format!("(function() {{\n{script}\n}})()");
            eval_raw(ctx, &wrapped).map_err(|second| {
                if error.contains("return") || second.contains("return") {
                    Error::Js(second)
                } else {
                    Error::Js(error)
                }
            })?
        }
    };
    if value.is_undefined() || value.is_null() {
        if let Ok(fallback) = eval_raw(
            ctx,
            "(function(){ return (result !== __initialResult) ? result : undefined; })()",
        ) {
            if !fallback.is_undefined() && !fallback.is_null() {
                value = fallback;
            }
        }
    }
    value = resolve_script_value(ctx, value)?;
    let scalar_array = scalar && value.is_array();
    ctx.globals()
        .set("__resultForOutput", value)
        .map_err(js_err)?;
    let text = if scalar_array {
        eval_raw(ctx, "String(__resultForOutput)").map_err(Error::Js)?
    } else {
        eval_raw(ctx, "__engineConvert(__resultForOutput)").map_err(Error::Js)?
    };
    Ok(text
        .as_string()
        .and_then(|value| value.to_string().ok())
        .unwrap_or_default())
}

fn eval_raw<'js>(ctx: &Ctx<'js>, code: &str) -> std::result::Result<JsValue<'js>, String> {
    // rquickjs evaluates strict-mode scripts by default; upstream Rhino runs
    // legacy source scripts in sloppy mode (implicit globals, `with`, etc.).
    let mut options: EvalOptions = Default::default();
    options.strict = false;
    match ctx.eval_with_options::<JsValue, _>(code.to_string(), options) {
        Ok(value) => Ok(value),
        Err(error) => {
            let caught = ctx.catch();
            if let Some(exception) = caught.as_exception() {
                let message = exception.message().unwrap_or_default();
                let stack = exception.stack().unwrap_or_default();
                return Err(format!("{message}\n{stack}").trim().to_string());
            }
            if let Some(string) = caught.as_string() {
                return Err(string.to_string().unwrap_or_default());
            }
            Err(error.to_string())
        }
    }
}

fn content_elements_html(handles: &[crate::js::JsElementHandle]) -> String {
    handles
        .iter()
        .map(|handle| dom::node_outer_html(&handle.doc, handle.node).unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n")
}

fn content_item(body: &ContentBody) -> Option<Item<'static>> {
    match body {
        ContentBody::Document { doc, node } => Some(Item::Node {
            doc: doc.clone(),
            node: *node,
        }),
        _ => None,
    }
}

fn content_html(body: &ContentBody) -> Option<String> {
    match body {
        ContentBody::Html(html) => Some(html.to_string()),
        ContentBody::Elements(handles) => Some(content_elements_html(handles)),
        ContentBody::Document { .. } => None,
    }
}

fn get_string_from_content(rule: &str) -> Option<String> {
    let content = active_content()?;
    if let Some(item) = content_item(&content.body) {
        return with_compiled_rule(rule, |plan| {
            let _scope = content_scope_body(
                content.body.clone(),
                content.base_url.as_ref(),
                content.vars.as_ref(),
            );
            plan.eval_string(&item, &content.base_url, &content.vars)
                .ok()
                .flatten()
        });
    }
    let html = content_html(&content.body)?;
    get_string_from_html_in(rule, &html, &content)
}

fn get_string_from_html(rule: &str, html: &str) -> Option<String> {
    let content = active_content()?;
    get_string_from_html_in(rule, html, &content)
}

enum CachedBody {
    Html(std::rc::Rc<scraper::Html>),
    Json(serde_json::Value),
    Text,
}

impl CachedBody {
    fn parse(html: &str) -> Self {
        let trimmed = html.trim_start_matches('\u{feff}').trim();
        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
                return Self::Json(value);
            }
            return Self::Text;
        }
        Self::Html(dom::cached_document(html))
    }

    fn item<'a>(&'a self, raw: &'a str) -> Item<'a> {
        match self {
            Self::Html(doc) => Item::Element(doc.root_element()),
            Self::Json(value) => Item::Json(value),
            Self::Text => Item::Text(std::borrow::Cow::Borrowed(raw)),
        }
    }

    fn select_list<'a>(
        &'a self,
        plan: &RulePlan,
        raw: &'a str,
        base_url: &str,
        vars: &HashMap<String, String>,
    ) -> Result<Vec<Item<'a>>> {
        match self {
            Self::Html(doc) => plan.select_list_html(doc, base_url, vars),
            Self::Json(value) => plan.select_list_json(value, base_url, vars),
            Self::Text => plan.select_list_text(raw, base_url, vars),
        }
    }
}

fn get_string_from_html_in(rule: &str, html: &str, content: &ContentScope) -> Option<String> {
    let body = CachedBody::parse(html);
    let item = body.item(html);
    with_compiled_rule(rule, |plan| {
        let _scope = content_scope(html, content.base_url.as_ref(), content.vars.as_ref());
        plan.eval_string(&item, &content.base_url, &content.vars)
            .ok()
            .flatten()
    })
}

fn get_string_list_from_content(rule: &str) -> Result<Vec<String>> {
    let content = active_content().ok_or_else(|| Error::Js("no content".to_string()))?;
    if let Some(item) = content_item(&content.body) {
        return with_compiled_rule(rule, |plan| {
            let _scope = content_scope_body(
                content.body.clone(),
                content.base_url.as_ref(),
                content.vars.as_ref(),
            );
            if let Some(value) = plan.eval_string(&item, &content.base_url, &content.vars)? {
                if !value.trim().is_empty() {
                    return Ok(value
                        .lines()
                        .map(str::trim)
                        .filter(|line| !line.is_empty())
                        .map(str::to_string)
                        .collect());
                }
            }
            let items = match &content.body {
                ContentBody::Document { doc, node } => {
                    plan.select_list_node(doc, *node, &content.base_url, &content.vars)?
                }
                _ => Vec::new(),
            };
            if items.is_empty() {
                return Ok(Vec::new());
            }
            Ok(items.iter().filter_map(item_to_text).collect())
        });
    }
    let html = content_html(&content.body).ok_or_else(|| Error::Js("no content".to_string()))?;
    get_string_list_from_html_in(rule, &html, &content)
}

fn get_string_list_from_html(rule: &str, html: &str) -> Result<Vec<String>> {
    let content = active_content().ok_or_else(|| Error::Js("no content".to_string()))?;
    get_string_list_from_html_in(rule, html, &content)
}

fn get_string_list_from_html_in(
    rule: &str,
    html: &str,
    content: &ContentScope,
) -> Result<Vec<String>> {
    let body = CachedBody::parse(html);
    let item = body.item(html);
    with_compiled_rule(rule, |plan| {
        if let Some(value) = plan.eval_string(&item, &content.base_url, &content.vars)? {
            if !value.trim().is_empty() {
                return Ok(value
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(str::to_string)
                    .collect());
            }
        }
        let items = body.select_list(plan, html, &content.base_url, &content.vars)?;
        if items.is_empty() {
            return Ok(Vec::new());
        }
        Ok(items.iter().filter_map(item_to_text).collect())
    })
}

fn get_elements_from_content(rule: &str) -> Result<Vec<String>> {
    let content = active_content().ok_or_else(|| Error::Js("no content".to_string()))?;
    if let ContentBody::Document { doc, node } = &content.body {
        return with_compiled_rule(rule, |plan| {
            let _scope = content_scope_body(
                content.body.clone(),
                content.base_url.as_ref(),
                content.vars.as_ref(),
            );
            let items = plan.select_list_node(doc, *node, &content.base_url, &content.vars)?;
            Ok(items
                .iter()
                .map(|item| match item {
                    Item::Element(element) => dom::outer_html(element),
                    Item::Node { doc, node } => {
                        dom::node_outer_html(doc, *node).unwrap_or_default()
                    }
                    Item::Markup(markup) | Item::Text(markup) => markup.to_string(),
                    Item::Json(value) => value.to_string(),
                    Item::OwnedJson(value) => value.to_string(),
                })
                .filter(|value| !value.trim().is_empty())
                .collect())
        });
    }
    let html = content_html(&content.body).ok_or_else(|| Error::Js("no content".to_string()))?;
    get_elements_from_html_in(rule, &html, &content)
}

fn get_elements_from_html(rule: &str, html: &str) -> Result<Vec<String>> {
    let content = active_content().ok_or_else(|| Error::Js("no content".to_string()))?;
    get_elements_from_html_in(rule, html, &content)
}

fn get_elements_from_html_in(
    rule: &str,
    html: &str,
    content: &ContentScope,
) -> Result<Vec<String>> {
    let body = CachedBody::parse(html);
    with_compiled_rule(rule, |plan| {
        let items = body.select_list(plan, html, &content.base_url, &content.vars)?;
        Ok(items
            .iter()
            .map(|item| match item {
                Item::Element(element) => dom::outer_html(element),
                Item::Node { doc, node } => {
                    dom::node_outer_html(doc, *node).unwrap_or_default()
                }
                Item::Markup(markup) | Item::Text(markup) => markup.to_string(),
                Item::Json(value) => value.to_string(),
                Item::OwnedJson(value) => value.to_string(),
            })
            .filter(|value| !value.trim().is_empty())
            .collect())
    })
}

fn current_operation_vars() -> HashMap<String, String> {
    if let Some(state) = active_runtime() {
        return build_operation_vars(
            &state.source,
            &state.variables,
            state.key.as_deref(),
            state.page,
            state.book.as_deref(),
            state.chapter.as_deref(),
        );
    }
    active_content()
        .map(|content| content.vars.as_ref().clone())
        .unwrap_or_default()
}

fn current_base_url(fallback: &str) -> String {
    if !fallback.trim().is_empty() {
        return fallback.trim().to_string();
    }
    if let Some(content) = active_content() {
        if !content.base_url.trim().is_empty() {
            return content.base_url.to_string();
        }
    }
    active_runtime()
        .map(|state| state.source_base.to_string())
        .unwrap_or_default()
}

fn content_scope_with_base(html: &str, base_url: &str) -> ContentScope {
    let base = current_base_url(base_url);
    ContentScope {
        body: ContentBody::Html(Rc::from(html)),
        base_url: Rc::from(base.as_str()),
        vars: Rc::new(current_operation_vars()),
    }
}

fn rule_string_with_base(rule: &str, html: &str, base_url: &str) -> String {
    let content = content_scope_with_base(html, base_url);
    get_string_from_html_in(rule, html, &content).unwrap_or_default()
}

fn rule_list_with_base(rule: &str, html: &str, base_url: &str) -> String {
    let content = content_scope_with_base(html, base_url);
    get_string_list_from_html_in(rule, html, &content)
        .map(|values| serde_json::to_string(&values).unwrap_or_else(|_| "[]".into()))
        .unwrap_or_else(|_| "[]".to_string())
}

fn rule_elements_with_base(rule: &str, html: &str, base_url: &str) -> String {
    let content = content_scope_with_base(html, base_url);
    get_elements_from_html_in(rule, html, &content)
        .map(|values| serde_json::to_string(&values).unwrap_or_else(|_| "[]".into()))
        .unwrap_or_else(|_| "[]".to_string())
}

fn render_rule_with_base(template: &str, base_url: &str) -> String {
    let base = current_base_url(base_url);
    let base = if base.is_empty() {
        active_runtime()
            .map(|state| state.source.book_source_url.clone())
            .unwrap_or_default()
    } else {
        base
    };
    let vars = current_operation_vars();
    crate::rule::render_url_rule(template, &base, &vars).unwrap_or_else(|_| template.to_string())
}

fn resolve_url_with_base(value: &str, base_url: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        return String::new();
    }
    let base = current_base_url(base_url);
    let parsed = url::Url::parse(&base)
        .ok()
        .or_else(|| active_runtime().map(|state| state.source_base.clone()));
    match parsed {
        Some(base) => crate::engine::resolve_url_string(&base, value),
        None => value.to_string(),
    }
}

fn start_async_fetch_rule(template: &str, base_url: &str) -> String {
    let Some(state) = active_runtime() else {
        return json!({"ok": false, "error": "no active http session"}).to_string();
    };
    let base = current_base_url(base_url);
    let base = if base.is_empty() {
        state.source.book_source_url.trim().to_string()
    } else {
        base
    };
    let vars = current_operation_vars();
    match crate::rule::render_url_rule(template, &base, &vars) {
        Ok(rendered) => start_async_http_job(rendered, HashMap::new(), None, None),
        Err(error) => json!({"ok": false, "error": error.to_string()}).to_string(),
    }
}

fn start_async_http_job(
    rendered: String,
    extra_headers: HashMap<String, String>,
    default_method: Option<String>,
    default_body: Option<String>,
) -> String {
    let Some(state) = active_runtime() else {
        return json!({"ok": false, "error": "no active http session"}).to_string();
    };
    let Some(hub) = active_async_http() else {
        return json!({"ok": false, "error": "no active async HTTP context"}).to_string();
    };
    let id = hub.next_id.get().saturating_add(1);
    hub.next_id.set(id);
    let vars = current_operation_vars();
    let sender = hub.sender.clone();
    let worker_cancel = hub.cancel.child();
    let worker_state = state.as_ref().clone();
    hub.pending.set(hub.pending.get().saturating_add(1));
    let spawned = state.workers.spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut worker_state = worker_state;
            worker_state.cancel = worker_cancel.clone();
            let http = worker_state.http.clone();
            let host = worker_state.host.clone();
            let source = worker_state.source.clone();
            let source_base = worker_state.source_base.clone();
            let _runtime_guard = worker_state.enter();
            if crate::cancel::is_cancelled() {
                return Err("operation cancelled".to_string());
            }
            let spec = crate::request::UrlSpec::parse(rendered.trim());
            match fetch_url_with_context(
                &http,
                &host,
                &source,
                &source_base,
                FetchInput {
                    spec: &spec,
                    extra_headers: &extra_headers,
                    default_method: default_method.as_deref(),
                    default_body: default_body.as_deref(),
                    source_regex: None,
                },
                &vars,
            ) {
                Ok(fetched) => Ok(json!({
                    "body": fetched.body,
                    "url": fetched.final_url,
                    "code": fetched.status,
                    "headers": fetched.headers,
                })
                .to_string()),
                Err(error) => Err(error.to_string()),
            }
        }))
        .unwrap_or_else(|_| Err("async HTTP worker panicked".to_string()));
        let _ = sender.send(AsyncHttpCompletion { id, result });
    });
    if let Err(error) = spawned {
        hub.pending.set(hub.pending.get().saturating_sub(1));
        return json!({"ok": false, "error": error.to_string()}).to_string();
    }
    json!({"ok": true, "id": id}).to_string()
}

fn replace_regex_text(text: &str, raw: &str, base_url: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return text.to_string();
    }
    let rule = if raw.starts_with("##") {
        format!("content{raw}")
    } else {
        format!("content##{raw}")
    };
    let plan = RulePlan::compile(&rule);
    let Some(transform) = plan.transform.as_ref() else {
        return text.to_string();
    };
    let item = Item::Json(&serde_json::Value::String(text.to_string()));
    let base = current_base_url(base_url);
    let vars = current_operation_vars();
    transform
        .apply_in(text, &item, &base, &vars)
        .unwrap_or_else(|_| text.to_string())
}

fn eval_script_in(script: &str, html: &str, base_url: &str) -> String {
    let base = current_base_url(base_url);
    let vars = current_operation_vars();
    crate::js::eval_url_script(script, &base, &vars, html).unwrap_or_default()
}

fn hmac_bytes(alg: &str, key: &[u8], message: &[u8]) -> Vec<u8> {
    use hmac::Mac;
    let alg_lower = alg.to_ascii_lowercase();
    if alg_lower.contains("sha1") {
        let mut mac = <hmac::Hmac<Sha1> as hmac::Mac>::new_from_slice(key)
            .expect("hmac accepts any key length");
        mac.update(message);
        mac.finalize().into_bytes().to_vec()
    } else {
        let mut mac = <hmac::Hmac<Sha256> as hmac::Mac>::new_from_slice(key)
            .expect("hmac accepts any key length");
        mac.update(message);
        mac.finalize().into_bytes().to_vec()
    }
}

fn js_err(error: impl std::fmt::Display) -> Error {
    Error::Js(error.to_string())
}

#[derive(Clone, Copy)]
enum CipherMode {
    Ecb,
    Cbc,
}

#[derive(Clone, Copy)]
enum CipherPadding {
    Pkcs7,
    None,
    Zero,
}

macro_rules! block_crypt {
    ($cipher:ty, $encrypt:expr, $mode:expr, $padding:expr, $key:expr, $iv:expr, $data:expr) => {{
        let block = <$cipher as cbc::cipher::BlockSizeUser>::block_size();
        let data: &[u8] = $data;
        let key: &[u8] = $key;
        let mut iv: Vec<u8> = $iv.to_vec();
        iv.resize(block, 0);
        let bad = |e: &dyn std::fmt::Display| format!("{e}");
        use cbc::cipher::KeyInit as _;
        if $encrypt {
            let mut buf = data.to_vec();
            buf.resize(data.len() + block, 0);
            let len = data.len();
            let out: std::result::Result<&[u8], _> = match ($mode, $padding) {
                (CipherMode::Cbc, CipherPadding::Pkcs7) => {
                    cbc::Encryptor::<$cipher>::new_from_slices(key, &iv)
                        .map_err(|e| bad(&e))?
                        .encrypt_padded_mut::<Pkcs7>(&mut buf, len)
                }
                (CipherMode::Cbc, CipherPadding::None) => {
                    cbc::Encryptor::<$cipher>::new_from_slices(key, &iv)
                        .map_err(|e| bad(&e))?
                        .encrypt_padded_mut::<NoPadding>(&mut buf, len)
                }
                (CipherMode::Cbc, CipherPadding::Zero) => {
                    cbc::Encryptor::<$cipher>::new_from_slices(key, &iv)
                        .map_err(|e| bad(&e))?
                        .encrypt_padded_mut::<ZeroPadding>(&mut buf, len)
                }
                (CipherMode::Ecb, CipherPadding::Pkcs7) => {
                    ecb::Encryptor::<$cipher>::new_from_slice(key)
                        .map_err(|e| bad(&e))?
                        .encrypt_padded_mut::<Pkcs7>(&mut buf, len)
                }
                (CipherMode::Ecb, CipherPadding::None) => {
                    ecb::Encryptor::<$cipher>::new_from_slice(key)
                        .map_err(|e| bad(&e))?
                        .encrypt_padded_mut::<NoPadding>(&mut buf, len)
                }
                (CipherMode::Ecb, CipherPadding::Zero) => {
                    ecb::Encryptor::<$cipher>::new_from_slice(key)
                        .map_err(|e| bad(&e))?
                        .encrypt_padded_mut::<ZeroPadding>(&mut buf, len)
                }
            };
            out.map(|s| s.to_vec()).map_err(|e| bad(&e))
        } else {
            let mut buf = data.to_vec();
            let out: std::result::Result<&[u8], _> = match ($mode, $padding) {
                (CipherMode::Cbc, CipherPadding::Pkcs7) => {
                    cbc::Decryptor::<$cipher>::new_from_slices(key, &iv)
                        .map_err(|e| bad(&e))?
                        .decrypt_padded_mut::<Pkcs7>(&mut buf)
                }
                (CipherMode::Cbc, CipherPadding::None) => {
                    cbc::Decryptor::<$cipher>::new_from_slices(key, &iv)
                        .map_err(|e| bad(&e))?
                        .decrypt_padded_mut::<NoPadding>(&mut buf)
                }
                (CipherMode::Cbc, CipherPadding::Zero) => {
                    cbc::Decryptor::<$cipher>::new_from_slices(key, &iv)
                        .map_err(|e| bad(&e))?
                        .decrypt_padded_mut::<ZeroPadding>(&mut buf)
                }
                (CipherMode::Ecb, CipherPadding::Pkcs7) => {
                    ecb::Decryptor::<$cipher>::new_from_slice(key)
                        .map_err(|e| bad(&e))?
                        .decrypt_padded_mut::<Pkcs7>(&mut buf)
                }
                (CipherMode::Ecb, CipherPadding::None) => {
                    ecb::Decryptor::<$cipher>::new_from_slice(key)
                        .map_err(|e| bad(&e))?
                        .decrypt_padded_mut::<NoPadding>(&mut buf)
                }
                (CipherMode::Ecb, CipherPadding::Zero) => {
                    ecb::Decryptor::<$cipher>::new_from_slice(key)
                        .map_err(|e| bad(&e))?
                        .decrypt_padded_mut::<ZeroPadding>(&mut buf)
                }
            };
            out.map(|s| s.to_vec()).map_err(|e| bad(&e))
        }
    }};
}

fn symmetric_crypt(
    encrypt: bool,
    transformation: &str,
    key: &[u8],
    iv: &[u8],
    data: &[u8],
) -> std::result::Result<Vec<u8>, String> {
    let mut parts = transformation
        .split('/')
        .map(|part| part.trim().to_ascii_uppercase());
    let algorithm = parts.next().unwrap_or_default();
    let mode = match parts.next().as_deref() {
        Some("CBC") => CipherMode::Cbc,
        Some("ECB") | Some("") | None => CipherMode::Ecb,
        Some(other) => return Err(format!("unsupported cipher mode {other}")),
    };
    let padding = match parts.next().as_deref() {
        Some("NOPADDING") => CipherPadding::None,
        Some("ZEROPADDING") => CipherPadding::Zero,
        _ => CipherPadding::Pkcs7,
    };
    match algorithm.as_str() {
        "AES" => match key.len() {
            16 => block_crypt!(aes::Aes128, encrypt, mode, padding, key, iv, data),
            24 => block_crypt!(aes::Aes192, encrypt, mode, padding, key, iv, data),
            32 => block_crypt!(aes::Aes256, encrypt, mode, padding, key, iv, data),
            n => Err(format!("invalid AES key length {n}")),
        },
        "DES" => block_crypt!(
            des::Des,
            encrypt,
            mode,
            padding,
            &key[..key.len().min(8)],
            iv,
            data
        ),
        "DESEDE" | "TRIPLEDES" | "3DES" => {
            let mut key24 = key.to_vec();
            if key24.len() == 16 {
                key24.extend_from_slice(&key[..8]);
            }
            key24.truncate(24);
            block_crypt!(des::TdesEde3, encrypt, mode, padding, &key24, iv, data)
        }
        other => Err(format!("unsupported cipher algorithm {other}")),
    }
}

fn crypto_bytes(value: Option<&serde_json::Value>, bytes_flag: bool) -> Vec<u8> {
    let Some(value) = value else {
        return Vec::new();
    };
    if bytes_flag {
        if let Some(array) = value.as_array() {
            return array
                .iter()
                .filter_map(|item| item.as_u64().map(|v| (v & 0xff) as u8))
                .collect();
        }
    }
    if let Some(text) = value.as_str() {
        return text.as_bytes().to_vec();
    }
    if let Some(array) = value.as_array() {
        return array
            .iter()
            .filter_map(|item| item.as_u64().map(|v| (v & 0xff) as u8))
            .collect();
    }
    Vec::new()
}

fn symmetric_js(payload_json: &str) -> String {
    let envelope = (|| -> std::result::Result<String, String> {
        let payload: serde_json::Value =
            serde_json::from_str(payload_json).map_err(|e| e.to_string())?;
        let op = payload.get("op").and_then(|v| v.as_str()).unwrap_or("dec");
        let transformation = payload
            .get("transformation")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let key_bytes_flag = payload
            .get("key_is_bytes")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let iv_bytes_flag = payload
            .get("iv_is_bytes")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let data_bytes_flag = payload
            .get("data_is_bytes")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let key = crypto_bytes(payload.get("key"), key_bytes_flag);
        let iv = crypto_bytes(payload.get("iv"), iv_bytes_flag);
        let format = payload
            .get("format")
            .and_then(|v| v.as_str())
            .unwrap_or("auto");
        if op == "enc" {
            let data = crypto_bytes(payload.get("data"), data_bytes_flag);
            let out = symmetric_crypt(true, transformation, &key, &iv, &data)?;
            if format == "raw-bytes" {
                return Ok(serde_json::to_string(&out).unwrap_or_else(|_| "[]".to_string()));
            }
            let encoded = if format == "hex" {
                hex::encode(out)
            } else {
                use base64::Engine as _;
                base64::engine::general_purpose::STANDARD.encode(out)
            };
            return Ok(encoded);
        }
        let raw = payload
            .get("data")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let bytes = if data_bytes_flag || format == "raw" || format == "raw-bytes" {
            crypto_bytes(payload.get("data"), data_bytes_flag)
        } else if format == "hex" {
            hex::decode(&raw).map_err(|e| e.to_string())?
        } else if format == "auto"
            && !raw.is_empty()
            && raw.len().is_multiple_of(2)
            && raw.chars().all(|c| c.is_ascii_hexdigit())
        {
            hex::decode(&raw).map_err(|e| e.to_string())?
        } else {
            decode_base64_bytes(&raw)
        };
        let out = symmetric_crypt(false, transformation, &key, &iv, &bytes)?;
        if format == "raw-bytes" {
            return Ok(serde_json::to_string(&out).unwrap_or_else(|_| "[]".to_string()));
        }
        Ok(String::from_utf8_lossy(&out).into_owned())
    })();
    match envelope {
        Ok(value) => json!({"ok": true, "value": value}).to_string(),
        Err(error) => json!({"ok": false, "error": error}).to_string(),
    }
}

fn java_time_format_utc(timestamp: f64, format: &str, sh: i64) -> String {
    let timestamp = if timestamp.is_finite() {
        timestamp as i64
    } else {
        0
    };
    let secs = if !(-1_000_000_000_000..=1_000_000_000_000).contains(&timestamp) {
        timestamp / 1000
    } else {
        timestamp
    };
    let fmt = if format.is_empty() {
        "%Y-%m-%d %H:%M".to_string()
    } else {
        java_date_format_to_chrono(format)
    };
    let Some(moment) = Utc.timestamp_opt(secs, 0).single() else {
        return String::new();
    };
    let shifted = moment + chrono::Duration::hours(sh);
    shifted.format(&fmt).to_string()
}

fn java_date_format_to_chrono(format: &str) -> String {
    let mut out = String::with_capacity(format.len() * 2);
    let chars: Vec<char> = format.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' {
            if let Some(end) = chars[i + 1..].iter().position(|&ch| ch == '\'') {
                let literal: String = chars[i + 1..i + 1 + end].iter().collect();
                out.push_str(&literal);
                i = i + 1 + end + 1;
            } else {
                i += 1;
            }
            continue;
        }
        let mut j = i + 1;
        while j < chars.len() && chars[j] == c {
            j += 1;
        }
        let replacement = match c {
            'y' => "%Y",
            'M' => "%m",
            'd' => "%d",
            'H' => "%H",
            'm' => "%M",
            's' => "%S",
            'S' => "%f",
            'E' => "%A",
            'a' => "%p",
            'G' => "%E",
            'w' => "%W",
            'D' => "%j",
            'z' | 'Z' => "%z",
            _ => {
                let literal: String = chars[i..j].iter().collect();
                out.push_str(&literal);
                i = j;
                continue;
            }
        };
        out.push_str(replacement);
        i = j;
    }
    out
}

fn full_to_half(input: &str) -> String {
    input
        .chars()
        .map(|c| {
            if c == '\u{3000}' {
                ' '
            } else if ('\u{ff01}'..='\u{ff5e}').contains(&c) {
                char::from_u32(c as u32 - 0xfee0).unwrap_or(c)
            } else {
                c
            }
        })
        .collect()
}

fn chinese_num_to_int(input: &str) -> i32 {
    fn value(c: char) -> Option<i32> {
        match c {
            '零' | '〇' => Some(0),
            '一' | '壹' => Some(1),
            '二' | '贰' | '两' => Some(2),
            '三' | '叁' => Some(3),
            '四' | '肆' => Some(4),
            '五' | '伍' => Some(5),
            '六' | '陆' => Some(6),
            '七' | '柒' => Some(7),
            '八' | '捌' => Some(8),
            '九' | '玖' => Some(9),
            '十' | '拾' => Some(10),
            '百' | '佰' => Some(100),
            '千' | '仟' => Some(1000),
            '万' => Some(10_000),
            '亿' => Some(100_000_000),
            _ => None,
        }
    }
    let chars: Vec<char> = input.chars().collect();
    if chars.is_empty() {
        return -1;
    }
    let all_digits = chars.iter().all(|c| {
        matches!(
            c,
            '零' | '〇'
                | '一'
                | '壹'
                | '二'
                | '贰'
                | '三'
                | '叁'
                | '四'
                | '肆'
                | '五'
                | '伍'
                | '六'
                | '陆'
                | '七'
                | '柒'
                | '八'
                | '捌'
                | '九'
                | '玖'
        )
    });
    if chars.len() > 1 && all_digits {
        let mut digits = String::new();
        for c in &chars {
            let Some(v) = value(*c) else { return -1 };
            digits.push(char::from_digit(v as u32, 10).unwrap_or('0'));
        }
        return digits.parse().unwrap_or(-1);
    }
    let mut result = 0i32;
    let mut tmp = 0i32;
    let mut billion = 0i32;
    for (i, c) in chars.iter().enumerate() {
        let Some(num) = value(*c) else {
            return -1;
        };
        if num == 100_000_000 {
            result = (result + tmp) * num;
            billion = billion * num + result;
            result = 0;
            tmp = 0;
        } else if num == 10_000 {
            result = (result + tmp) * num;
            tmp = 0;
        } else if num >= 10 {
            if tmp == 0 {
                tmp = 1;
            }
            result += num * tmp;
            tmp = 0;
        } else {
            tmp = if i >= 2 && i == chars.len() - 1 && value(chars[i - 1]).unwrap_or(0) > 10 {
                num * value(chars[i - 1]).unwrap_or(1) / 10
            } else {
                tmp * 10 + num
            };
        }
    }
    result + tmp + billion
}

fn string_to_int(input: &str) -> i32 {
    let normalized: String = full_to_half(input)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    normalized
        .parse::<i32>()
        .unwrap_or_else(|_| chinese_num_to_int(&normalized))
}

fn java_to_num_chapter(input: &str) -> String {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"(第)(.+?)(章)").expect("valid chapter regex"));
    if let Some(caps) = re.captures(input) {
        let number = string_to_int(caps.get(2).map(|m| m.as_str()).unwrap_or(""));
        let prefix = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        let suffix = caps.get(3).map(|m| m.as_str()).unwrap_or("");
        format!("{prefix}{number}{suffix}")
    } else {
        input.to_string()
    }
}

fn decode_base64_bytes(text: &str) -> Vec<u8> {
    use base64::Engine as _;
    let trimmed = text.trim();
    let mut padded = trimmed.to_string();
    match trimmed.len() % 4 {
        2 => padded.push_str("=="),
        3 => padded.push('='),
        _ => {}
    }
    base64::engine::general_purpose::STANDARD
        .decode(padded.as_bytes())
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(trimmed.as_bytes()))
        .unwrap_or_default()
}

fn encode_text_charset(text: &str, charset: &str) -> Vec<u8> {
    let encoding =
        encoding_rs::Encoding::for_label(charset.trim().as_bytes()).unwrap_or(encoding_rs::UTF_8);
    let (bytes, _, _) = encoding.encode(text);
    bytes.into_owned()
}

fn decode_text_charset(bytes: &[u8], charset: &str) -> String {
    let encoding =
        encoding_rs::Encoding::for_label(charset.trim().as_bytes()).unwrap_or(encoding_rs::UTF_8);
    let (text, _, _) = encoding.decode(bytes);
    text.into_owned()
}
