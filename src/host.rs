//! Host capability bridge.
//!
//! The engine owns rule compilation, parsing, and execution semantics, but it
//! does not own the browser, rendering UI, network stack customization, or
//! media playback. Hosts can plug those capabilities in through this module.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use crate::error::{Error, Result};

/// A transport-level HTTP request handed to a host supplied [`HttpTransport`].
#[derive(Debug, Clone, Default)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: HashMap<String, String>,
    pub body: Option<Vec<u8>>,
    pub timeout: Option<Duration>,
    pub follow_redirects: bool,
    /// Active cancellation token, when the request runs under a cancelled
    /// engine operation. Host transports may check it to abort promptly.
    pub cancel: Option<crate::CancelToken>,
}

/// A transport-level HTTP response returned by a host supplied [`HttpTransport`].
#[derive(Debug, Clone, Default)]
pub struct HttpResponse {
    pub status: u16,
    pub final_url: String,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

/// Replaceable HTTP transport.
///
/// The default engine transport is `reqwest`; hosts can provide their own
/// implementation for custom networking, signing, offline cache, or shared
/// cookie/session management. Implementations should follow redirects when
/// `request.follow_redirects` is true and return the final URL in
/// [`HttpResponse::final_url`].
pub trait HttpTransport: Send + Sync {
    fn send(&self, request: HttpRequest) -> Result<HttpResponse>;

    /// Cookie header used by `cookie.getCookie` / JS `cookie` helpers.
    fn cookie_header(&self, _url: &str) -> String {
        String::new()
    }

    /// Store a cookie for the given URL, used by JS `cookie.setCookie` helpers.
    fn set_cookie(&self, _url: &str, _cookie: &str) -> bool {
        false
    }
}

/// Browser/WebView capability request.
#[derive(Debug, Clone, Default)]
pub struct BrowserRequest {
    pub url: String,
    pub html: Option<String>,
    pub method: Option<String>,
    pub headers: HashMap<String, String>,
    pub body: Option<String>,
    /// Optional JS snippet to execute in the page before reading the result.
    pub script: Option<String>,
    pub title: Option<String>,
    /// True when the host should wait for user interaction such as login or
    /// verification before returning the page.
    pub wait_for_user: bool,
    pub timeout_ms: Option<u64>,
    /// Active cancellation token for this browser operation.
    pub cancel: Option<crate::CancelToken>,
}

/// Browser/WebView capability response.
#[derive(Debug, Clone, Default)]
pub struct BrowserResponse {
    pub final_url: String,
    pub html: String,
    pub status: u16,
    pub headers: HashMap<String, String>,
    /// Cookies to store into the engine session after rendering.
    pub cookies: Vec<String>,
}

/// Injectable browser/WebView capability.
///
/// The engine never bundles a browser or WebView. Sources using `webView`,
/// `java.webView`, `java.startBrowser*`, or verification codes call this
/// capability when configured, and return an explicit error otherwise.
pub trait BrowserCapability: Send + Sync {
    fn render(&self, request: BrowserRequest) -> Result<BrowserResponse>;

    /// Open a browser page that may require user interaction (login, anti-bot
    /// verification, etc.) and return the resulting page.
    fn open(&self, request: BrowserRequest) -> Result<BrowserResponse> {
        self.render(request)
    }

    /// Ask the host for a verification code for an image URL or image data.
    fn verification_code(&self, _image_url: &str) -> Result<String> {
        Err(Error::UnsupportedRule {
            rule: "getVerificationCode".to_string(),
            reason: "browser capability does not implement verification_code".to_string(),
        })
    }
}

/// Host supplied capabilities attached to an [`crate::Engine`].
#[derive(Clone, Default)]
pub struct HostBridge {
    transport: Option<Arc<dyn HttpTransport>>,
    browser: Option<Arc<dyn BrowserCapability>>,
}

impl fmt::Debug for HostBridge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostBridge")
            .field("has_transport", &self.transport.is_some())
            .field("has_browser", &self.browser.is_some())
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
}
