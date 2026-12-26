// Explicit fallback when the `js` feature is disabled.
//
// The public runtime types stay available so HTTP-only hosts can compile
// sources that do not use JavaScript, but any attempt to execute a JS rule
// fails with a clear unsupported error.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use crate::cancel::CancelToken;
use crate::error::{Error, Result};
use crate::host::HostBridge;
use crate::http::HttpSession;
use crate::spec::{Book, BookSource, Chapter, RssArticle};
use crate::store::{SharedCacheStore, SharedVariableStore};

/// Resource governance for the embedded JavaScript runtime.
///
/// The fields are honoured when the `js` feature is enabled. Without the
/// feature JavaScript execution is rejected before any runtime is created.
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

pub struct RuntimeGuard {
    _cancel_guard: crate::cancel::CancelGuard,
}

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
    pub workers: Arc<crate::async_runtime::WorkerPool>,
}

impl RuntimeState {
    pub fn enter(self) -> RuntimeGuard {
        let _cancel_guard = crate::cancel::enter(self.cancel);
        RuntimeGuard { _cancel_guard }
    }
}

#[derive(Debug, Clone)]
pub enum JsInput {
    Text(String),
    Html(String),
    Elements(Vec<String>),
    Json(serde_json::Value),
    Document {
        doc: crate::dom::DocumentHandle,
        node: ego_tree::NodeId,
    },
    DocumentElements(Vec<JsElementHandle>),
}

fn disabled() -> Error {
    Error::UnsupportedRule {
        rule: "js".to_string(),
        reason: "JavaScript support is disabled; rebuild with the `js` feature".to_string(),
    }
}

pub fn eval_source_header(_script: &str, _source_url: &str) -> HashMap<String, String> {
    HashMap::new()
}

pub fn eval_js(
    _script: &str,
    _input: &JsInput,
    _base_url: &str,
    _vars: &HashMap<String, String>,
) -> Result<String> {
    Err(disabled())
}

pub fn eval_js_with_bindings(
    _script: &str,
    _input: &JsInput,
    _base_url: &str,
    _vars: &HashMap<String, String>,
    _bindings: &[(&str, serde_json::Value)],
) -> Result<String> {
    Err(disabled())
}

pub fn eval_js_scalar(
    script: &str,
    input: &JsInput,
    base_url: &str,
    vars: &HashMap<String, String>,
) -> Result<String> {
    eval_js(script, input, base_url, vars)
}

pub fn eval_url_script(
    _script: &str,
    _base_url: &str,
    _vars: &HashMap<String, String>,
    _result_input: &str,
) -> Result<String> {
    Err(disabled())
}

pub fn eval_login_check_response(
    _script: &str,
    _body: &str,
    _url: &str,
    _status: u16,
    _headers: &HashMap<String, String>,
    _vars: &HashMap<String, String>,
) -> Result<Option<crate::js::LoginCheckResponse>> {
    Err(disabled())
}
