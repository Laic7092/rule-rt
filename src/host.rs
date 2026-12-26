//! Host capability bridge.
//!
//! The engine owns rule compilation, parsing, and execution semantics, but it
//! does not own the browser, rendering UI, network stack customization, or
//! media playback. Hosts can plug those capabilities in through this module.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::event::{EventSink, SharedEventSink};
use crate::store::{
    CacheStore, CookieStore, SharedCacheStore, SharedCookieStore, SharedVariableStore,
    VariableStore,
};

/// A transport-level HTTP request handed to a host supplied [`HttpTransport`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: HashMap<String, String>,
    pub body: Option<Vec<u8>>,
    #[serde(default, rename = "timeoutMs", with = "optional_duration_millis")]
    pub timeout: Option<Duration>,
    pub follow_redirects: bool,
    /// Active cancellation token, when the request runs under a cancelled
    /// engine operation. Host transports may check it to abort promptly.
    #[serde(skip)]
    pub cancel: Option<crate::CancelToken>,
    /// Optional per-response body limit hint for streaming transports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_response_bytes: Option<usize>,
}

mod optional_duration_millis {
    use serde::{Deserialize, Deserializer, Serializer};
    use std::time::Duration;

    pub fn serialize<S>(value: &Option<Duration>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match value {
            Some(duration) => {
                let millis = duration.as_millis().min(u64::MAX as u128) as u64;
                serializer.serialize_some(&millis)
            }
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<Duration>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let millis = Option::<u64>::deserialize(deserializer)?;
        Ok(millis.map(Duration::from_millis))
    }
}

/// A transport-level HTTP response returned by a host supplied [`HttpTransport`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpResponse {
    pub status: u16,
    pub final_url: String,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

/// Completion callback for an asynchronous [`HttpTransport`] request.
pub type HttpCompletion = Box<dyn FnOnce(Result<HttpResponse>) + Send + 'static>;

/// Completion callback for an asynchronous [`BrowserCapability`] request.
pub type BrowserCompletion = Box<dyn FnOnce(Result<BrowserResponse>) + Send + 'static>;

/// Completion callback for a verification-code request.
pub type VerificationCompletion = Box<dyn FnOnce(Result<String>) + Send + 'static>;

/// Asynchronous HTTP transport.
///
/// `send` must enqueue/start the request and return immediately; the host
/// completes it later through the callback from its async runtime or event
/// loop. The default engine transport is async `reqwest`. Implementations
/// should follow redirects when `request.follow_redirects` is true and return
/// the final URL in [`HttpResponse::final_url`].
pub trait HttpTransport: Send + Sync {
    fn send(&self, request: HttpRequest, done: HttpCompletion);

    /// Cookie header used by `cookie.getCookie` / JS `cookie` helpers.
    fn cookie_header(&self, _url: &str) -> String {
        String::new()
    }

    /// Store a cookie for the given URL, used by JS `cookie.setCookie` helpers.
    fn set_cookie(&self, _url: &str, _cookie: &str) -> bool {
        false
    }

    /// Clear stored cookies for a URL. Hosts without cookie storage may leave
    /// the default false return value.
    fn clear_cookies(&self, _url: &str) -> bool {
        false
    }
}

/// Browser/WebView capability request.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserRequest {
    pub url: String,
    pub html: Option<String>,
    pub method: Option<String>,
    pub headers: HashMap<String, String>,
    pub body: Option<String>,
    /// Optional JS snippet to execute in the page before reading the result.
    pub script: Option<String>,
    /// Optional resource-sniffing regex from `ruleContent.sourceRegex`.
    pub source_regex: Option<String>,
    pub title: Option<String>,
    /// True when the host should wait for user interaction such as login or
    /// verification before returning the page.
    pub wait_for_user: bool,
    pub timeout_ms: Option<u64>,
    /// Active cancellation token for this browser operation.
    #[serde(skip)]
    pub cancel: Option<crate::CancelToken>,
}

/// Browser/WebView capability response.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserResponse {
    pub final_url: String,
    pub html: String,
    pub status: u16,
    pub headers: HashMap<String, String>,
    /// Cookies to store into the engine session after rendering.
    pub cookies: Vec<String>,
}

/// Injectable asynchronous browser/WebView capability.
///
/// The engine never bundles a browser or WebView. Sources using `webView`,
/// `java.webView`, `java.startBrowser*`, or verification codes call this
/// capability when configured, and return an explicit error otherwise.
/// Methods must return immediately and complete later through the callback.
pub trait BrowserCapability: Send + Sync {
    fn render(&self, request: BrowserRequest, done: BrowserCompletion);

    /// Open a browser page that may require user interaction (login,
    /// anti-bot verification, etc) and complete through the callback.
    fn open(&self, request: BrowserRequest, done: BrowserCompletion) {
        self.render(request, done);
    }

    /// Ask the host for a verification code for an image URL or image data.
    fn verification_code(&self, _image_url: &str, done: VerificationCompletion) {
        done(Err(Error::UnsupportedRule {
            rule: "getVerificationCode".to_string(),
            reason: "browser capability does not implement verification_code".to_string(),
        }));
    }
}

/// Host supplied capabilities attached to an [`crate::Engine`].
#[derive(Clone, Default)]
pub struct HostBridge {
    transport: Option<Arc<dyn HttpTransport>>,
    browser: Option<Arc<dyn BrowserCapability>>,
    variable_store: Option<SharedVariableStore>,
    cache_store: Option<SharedCacheStore>,
    cookie_store: Option<SharedCookieStore>,
    event_sink: Option<SharedEventSink>,
}

impl fmt::Debug for HostBridge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostBridge")
            .field("has_transport", &self.transport.is_some())
            .field("has_browser", &self.browser.is_some())
            .field("has_variable_store", &self.variable_store.is_some())
            .field("has_cache_store", &self.cache_store.is_some())
            .field("has_cookie_store", &self.cookie_store.is_some())
            .field("has_event_sink", &self.event_sink.is_some())
            .finish()
    }
}

impl HostBridge {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_transport(mut self, transport: Arc<dyn HttpTransport>) -> Self {
        self.transport = Some(transport);
        self
    }

    pub fn with_browser(mut self, browser: Arc<dyn BrowserCapability>) -> Self {
        self.browser = Some(browser);
        self
    }

    /// Supply a persistent variable store shared across source instances.
    pub fn with_variable_store(mut self, store: Arc<dyn VariableStore>) -> Self {
        self.variable_store = Some(store as SharedVariableStore);
        self
    }

    /// Supply a persistent cache store with TTL support.
    pub fn with_cache_store(mut self, store: Arc<dyn CacheStore>) -> Self {
        self.cache_store = Some(store as SharedCacheStore);
        self
    }

    /// Supply a persistent cookie/session store.
    pub fn with_cookie_store(mut self, store: Arc<dyn CookieStore>) -> Self {
        self.cookie_store = Some(store as SharedCookieStore);
        self
    }

    /// Receive structured events from HTTP, browser, JS, progress, and warnings.
    pub fn with_event_sink(mut self, sink: Arc<dyn EventSink>) -> Self {
        self.event_sink = Some(sink as SharedEventSink);
        self
    }

    pub fn transport(&self) -> Option<Arc<dyn HttpTransport>> {
        self.transport.clone()
    }

    pub fn browser(&self) -> Option<Arc<dyn BrowserCapability>> {
        self.browser.clone()
    }

    pub fn has_transport(&self) -> bool {
        self.transport.is_some()
    }

    pub fn has_browser(&self) -> bool {
        self.browser.is_some()
    }

    pub(crate) fn variable_store(&self) -> Option<SharedVariableStore> {
        self.variable_store.clone()
    }

    pub(crate) fn cache_store(&self) -> Option<SharedCacheStore> {
        self.cache_store.clone()
    }

    pub(crate) fn cookie_store(&self) -> Option<SharedCookieStore> {
        self.cookie_store.clone()
    }

    pub(crate) fn event_sink(&self) -> Option<SharedEventSink> {
        self.event_sink.clone()
    }
}
