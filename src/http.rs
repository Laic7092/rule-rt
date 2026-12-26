use std::collections::HashMap;
use std::sync::Arc;
#[cfg(feature = "http")]
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[cfg(feature = "http")]
use reqwest::cookie::{CookieStore, Jar};
#[cfg(feature = "http")]
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
#[cfg(feature = "http")]
use reqwest::redirect::Policy;
#[cfg(feature = "http")]
use reqwest::Client;

use crate::error::{Error, Result};
use crate::event::{EngineEvent, SharedEventSink};
#[cfg(feature = "http")]
use crate::host::HttpResponse;
use crate::host::{HostBridge, HttpRequest, HttpTransport};
#[cfg(feature = "http")]
use crate::net_core::MAX_REDIRECTS;
use crate::net_core::{
    body_too_large_message, decode_body, effective_timeout, ensure_xml_declaration,
    exceeds_body_limit, has_header, insert_cookie_if_absent, is_retryable_status,
    merge_header_layers, remaining_timeout_budget, resolve_retry_count, retry_delay,
};
#[cfg(feature = "http")]
use crate::net_core::{
    compression_action, decode_content_encoded_body_with_limit, push_response_header,
    strip_content_encoding_headers, transparent_decoding_enabled, CompressionAction,
};
use crate::rate_limit::RateLimiter;
use crate::store::{SharedCacheStore, SharedCookieStore};

pub const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Linux; Android 13) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0 Mobile Safari/537.36";

#[cfg(feature = "http")]
#[derive(Clone)]
struct ReqwestTransport {
    client: Client,
    no_redirect_client: Client,
    jar: Option<Arc<Jar>>,
}

#[derive(Clone)]
enum Backend {
    #[cfg(feature = "http")]
    Reqwest(Arc<ReqwestTransport>),
    Host(Arc<dyn HttpTransport>),
    #[cfg(not(feature = "http"))]
    Unavailable,
}

#[derive(Clone)]
pub(crate) struct HttpSession {
    backend: Backend,
    default_headers: HashMap<String, String>,
    header_js: Option<String>,
    source_url: String,
    default_timeout: Duration,
    max_response_bytes: Option<usize>,
    rate_limiter: RateLimiter,
    cookie_store: Option<SharedCookieStore>,
    cache_store: Option<SharedCacheStore>,
    event_sink: Option<SharedEventSink>,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct RequestOptions<'a> {
    pub retry: Option<u32>,
    pub timeout_ms: Option<u64>,
    pub forced_charset: Option<&'a str>,
    pub follow_redirects: Option<bool>,
    pub raw_hex: bool,
}

struct RawResponse {
    final_url: String,
    status: u16,
    headers: HashMap<String, String>,
    set_cookies: Vec<String>,
    body: Vec<u8>,
}

enum SendFailure {
    Fatal(Error),
    Retry(String),
}

/// Retry only transient failures. Client errors such as 429 already ask the
/// caller to slow down; hammering them with blind retries deepens throttling.

#[derive(Debug, Clone)]
pub(crate) struct Fetched {
    pub final_url: String,
    pub body: String,
    pub status: u16,
    pub headers: HashMap<String, String>,
    pub warnings: Vec<String>,
}

/// Raw binary response returned by [`crate::CompiledSource::fetch_bytes`].
#[derive(Debug, Clone)]
pub struct FetchedBytes {
    pub final_url: String,
    pub body: Vec<u8>,
    pub status: u16,
    pub headers: HashMap<String, String>,
}

pub(crate) struct HttpSessionOptions<'a> {
    pub header: Option<&'a str>,
    pub enabled_cookie_jar: Option<bool>,
    pub concurrent_rate: Option<&'a str>,
    pub source_url: &'a str,
    pub timeout: Duration,
    pub proxy: Option<&'a str>,
    pub max_response_bytes: Option<usize>,
}

#[cfg(feature = "http")]
struct SessionCookieProvider {
    jar: Option<Arc<Jar>>,
    store: Option<SharedCookieStore>,
}

#[cfg(feature = "http")]
impl CookieStore for SessionCookieProvider {
    fn set_cookies(&self, cookie_headers: &mut dyn Iterator<Item = &HeaderValue>, url: &url::Url) {
        if let Some(store) = &self.store {
            for value in cookie_headers {
                if let Ok(cookie) = value.to_str() {
                    store.set_cookie(url.as_str(), cookie);
                }
            }
        } else if let Some(jar) = &self.jar {
            jar.set_cookies(cookie_headers, url);
        }
    }

    fn cookies(&self, url: &url::Url) -> Option<HeaderValue> {
        if let Some(store) = &self.store {
            let raw = store.cookie_header(url.as_str());
            if raw.trim().is_empty() {
                None
            } else {
                HeaderValue::from_str(&raw).ok()
            }
        } else {
            self.jar.as_ref()?.cookies(url)
        }
    }
}

impl HttpSession {
    pub(crate) fn new_from_parts(
        host: &HostBridge,
        options: HttpSessionOptions<'_>,
    ) -> Result<Self> {
        let HttpSessionOptions {
            header,
            enabled_cookie_jar,
            concurrent_rate,
            source_url,
            timeout,
            proxy,
            max_response_bytes,
        } = options;
        let header_js = header.and_then(crate::rule::extract_js_script);
        let source_proxy = extract_proxy_option(header)?;
        #[cfg(feature = "http")]
        let effective_proxy = source_proxy.or_else(|| proxy.map(str::to_string));
        #[cfg(not(feature = "http"))]
        let _ = (source_proxy, proxy);
        let mut default_headers = if header_js.is_some() {
            HashMap::new()
        } else {
            parse_source_headers(header)
        };
        default_headers
            .entry("User-Agent".to_string())
            .or_insert_with(|| DEFAULT_USER_AGENT.to_string());
        default_headers
            .entry("Accept".to_string())
            .or_insert_with(|| {
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8".to_string()
            });
        default_headers
            .entry("Accept-Language".to_string())
            .or_insert_with(|| "zh-CN,zh;q=0.9,en;q=0.7".to_string());

        let cookie_store = host.cookie_store();
        let event_sink = host.event_sink();
        let backend = if let Some(transport) = host.transport() {
            Backend::Host(transport)
        } else {
            #[cfg(feature = "http")]
            {
                let cookie_enabled = enabled_cookie_jar.unwrap_or(true);
                let jar =
                    (cookie_store.is_none() && cookie_enabled).then(|| Arc::new(Jar::default()));
                let cookie_provider = cookie_enabled.then(|| {
                    Arc::new(SessionCookieProvider {
                        jar: jar.clone(),
                        store: cookie_store.clone(),
                    })
                });
                let proxy = effective_proxy;
                let mut headers = HeaderMap::new();
                for (name, value) in &default_headers {
                    if let (Ok(name), Ok(value)) = (
                        HeaderName::from_bytes(name.as_bytes()),
                        HeaderValue::from_str(value),
                    ) {
                        headers.insert(name, value);
                    }
                }
                let build_client = |headers: HeaderMap, redirect: Policy| -> Result<Client> {
                    // Response decoding is handled explicitly in
                    // `request_bytes_inner` so stacked Content-Encoding values
                    // and raw deflate streams are decoded with one shared limit
                    // policy.
                    let mut builder = Client::builder()
                        .timeout(timeout)
                        .connect_timeout(Duration::from_secs(10))
                        .redirect(redirect)
                        .danger_accept_invalid_certs(true)
                        .danger_accept_invalid_hostnames(true)
                        .default_headers(headers);
                    if let Some(provider) = &cookie_provider {
                        builder = builder.cookie_provider(provider.clone());
                    }
                    if let Some(proxy) = proxy.as_deref().filter(|value| !value.trim().is_empty()) {
                        let proxy = reqwest::Proxy::all(proxy).map_err(|error| {
                            Error::Http(format!("invalid proxy `{proxy}`: {error}"))
                        })?;
                        builder = builder.proxy(proxy);
                    }
                    builder
                        .build()
                        .map_err(|error| Error::Http(format!("build http client: {error}")))
                };
                let client = build_client(headers.clone(), Policy::limited(MAX_REDIRECTS))?;
                let no_redirect_client = build_client(headers, Policy::none())?;
                Backend::Reqwest(Arc::new(ReqwestTransport {
                    client,
                    no_redirect_client,
                    jar,
                }))
            }
            #[cfg(not(feature = "http"))]
            {
                let _ = (enabled_cookie_jar, proxy);
                Backend::Unavailable
            }
        };

        Ok(Self {
            backend,
            default_headers,
            header_js,
            source_url: source_url.to_string(),
            default_timeout: timeout,
            max_response_bytes,
            rate_limiter: RateLimiter::new(source_url, concurrent_rate),
            cookie_store,
            cache_store: None,
            event_sink,
        })
    }

    pub(crate) fn enforce_body_limit(&self, url: &str, len: usize) -> Result<()> {
        if let Some(limit) = exceeds_body_limit(len, self.max_response_bytes) {
            return Err(Error::Http(format!(
                "read body from {url}: {}",
                body_too_large_message(limit)
            )));
        }
        Ok(())
    }

    pub(crate) fn max_response_bytes(&self) -> Option<usize> {
        self.max_response_bytes
    }

    pub(crate) fn attach_cache_store(&mut self, cache: SharedCacheStore) {
        self.cache_store = Some(cache);
    }

    fn login_headers_for(&self, url: &str) -> HashMap<String, String> {
        let Some(cache) = &self.cache_store else {
            return HashMap::new();
        };
        if !is_login_header_site(&self.source_url, url) {
            return HashMap::new();
        }
        let key = format!("loginHeader_{}", self.source_url);
        let Some(raw) = cache.get(&crate::store::source_namespace(&self.source_url), &key) else {
            return HashMap::new();
        };
        parse_source_headers(Some(&raw))
    }

    pub fn request_options(
        &self,
        method: &str,
        url: &str,
        headers: &HashMap<String, String>,
        body: Option<&str>,
        options: RequestOptions<'_>,
    ) -> Result<Fetched> {
        let raw_hex = options.raw_hex;
        let forced_charset = options.forced_charset;
        let response = self.request_bytes(method, url, headers, body, options)?;
        let content_type = header_value(&response.headers, "content-type");
        let body = if raw_hex {
            hex::encode(&response.body)
        } else {
            let decoded = decode_body(&response.body, content_type, forced_charset);
            ensure_xml_declaration(decoded, content_type)
        };
        Ok(Fetched {
            final_url: response.final_url,
            body,
            status: response.status,
            headers: response.headers,
            warnings: Vec::new(),
        })
    }

    pub(crate) fn request_bytes(
        &self,
        method: &str,
        url: &str,
        headers: &HashMap<String, String>,
        body: Option<&str>,
        options: RequestOptions<'_>,
    ) -> Result<FetchedBytes> {
        crate::cancel::check()?;
        self.rate_limiter.acquire()?;
        let method_label = method.trim().to_ascii_uppercase();
        let started = Instant::now();
        crate::event::emit(
            self.event_sink.as_ref(),
            EngineEvent::HttpStarted {
                source_url: self.source_url.clone(),
                method: method_label.clone(),
                url: url.to_string(),
            },
        );
        let result = self.request_bytes_inner(method, url, headers, body, options);
        match &result {
            Ok(response) => crate::event::emit(
                self.event_sink.as_ref(),
                EngineEvent::HttpFinished {
                    source_url: self.source_url.clone(),
                    method: method_label,
                    url: response.final_url.clone(),
                    status: Some(response.status),
                    error: None,
                    elapsed_ms: started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
                },
            ),
            Err(error) => crate::event::emit(
                self.event_sink.as_ref(),
                EngineEvent::HttpFinished {
                    source_url: self.source_url.clone(),
                    method: method_label,
                    url: url.to_string(),
                    status: None,
                    error: Some(error.to_string()),
                    elapsed_ms: started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
                },
            ),
        }
        result
    }

    fn request_bytes_inner(
        &self,
        method: &str,
        url: &str,
        headers: &HashMap<String, String>,
        body: Option<&str>,
        options: RequestOptions<'_>,
    ) -> Result<FetchedBytes> {
        let RequestOptions {
            retry,
            timeout_ms,
            follow_redirects,
            ..
        } = options;
        let retries = resolve_retry_count(method, retry);
        let dynamic_headers = if let Some(script) = &self.header_js {
            let mut dynamic = HashMap::new();
            for (key, value) in crate::js::eval_source_header(script, &self.source_url) {
                if !key.trim().eq_ignore_ascii_case("proxy") {
                    dynamic.insert(key, value);
                }
            }
            dynamic
        } else {
            HashMap::new()
        };
        let login_headers = self.login_headers_for(url);
        let empty_headers = HashMap::new();
        let base_headers = if matches!(self.backend, Backend::Host(_)) {
            &self.default_headers
        } else {
            &empty_headers
        };
        let mut merged_headers =
            merge_header_layers(base_headers, &dynamic_headers, &login_headers, headers);
        if let Some(store) = &self.cookie_store {
            if !has_header(&merged_headers, "cookie") {
                let cookie = store.cookie_header(url);
                insert_cookie_if_absent(&mut merged_headers, &cookie);
            }
        }
        let timeout = effective_timeout(self.default_timeout, timeout_ms);
        let budget_started = Instant::now();
        let timeout_error = || Error::Timeout {
            operation: format!("{method} {url}"),
            after_ms: timeout.as_millis().min(u128::from(u64::MAX)) as u64,
        };
        let retry_wait = |attempt: usize| -> Result<()> {
            let delay = retry_delay(attempt);
            let Some(remaining) = remaining_timeout_budget(timeout, budget_started.elapsed())
            else {
                return Err(timeout_error());
            };
            if delay >= remaining {
                return Err(timeout_error());
            }
            crate::cancel::sleep(delay)
        };

        let mut last_error = None;
        for attempt in 0..=retries {
            crate::cancel::check()?;
            let remaining = remaining_timeout_budget(timeout, budget_started.elapsed())
                .ok_or_else(timeout_error)?;
            let response = match self.send_once(
                method,
                url,
                &merged_headers,
                body,
                follow_redirects,
                remaining,
            ) {
                Ok(response) => response,
                Err(SendFailure::Fatal(error)) => return Err(error),
                Err(SendFailure::Retry(message)) => {
                    last_error = Some(message);
                    if attempt < retries {
                        retry_wait(attempt)?;
                    }
                    continue;
                }
            };
            crate::cancel::check()?;
            if is_retryable_status(response.status) && attempt < retries {
                retry_wait(attempt)?;
                continue;
            }
            self.enforce_body_limit(&response.final_url, response.body.len())?;
            if let Some(store) = &self.cookie_store {
                for cookie in &response.set_cookies {
                    store.set_cookie(&response.final_url, cookie);
                }
            }
            return Ok(FetchedBytes {
                final_url: response.final_url,
                body: response.body,
                status: response.status,
                headers: response.headers,
            });
        }
        Err(Error::Http(format!(
            "{method} {url} failed: {}",
            last_error.unwrap_or_else(|| "unknown error".to_string())
        )))
    }

    fn send_once(
        &self,
        method: &str,
        url: &str,
        headers: &HashMap<String, String>,
        body: Option<&str>,
        follow_redirects: Option<bool>,
        timeout: Duration,
    ) -> std::result::Result<RawResponse, SendFailure> {
        #[cfg(feature = "http")]
        let is_reqwest = matches!(self.backend, Backend::Reqwest(_));
        let mut request_headers = headers.clone();
        #[cfg(feature = "http")]
        let transparent =
            is_reqwest && transparent_decoding_enabled(&self.default_headers, &request_headers);
        #[cfg(not(feature = "http"))]
        let transparent = false;
        if transparent && !has_header(&request_headers, "accept-encoding") {
            request_headers.insert(
                "Accept-Encoding".to_string(),
                "gzip, deflate, br".to_string(),
            );
        }
        let request = HttpRequest {
            method: method.to_ascii_uppercase(),
            url: url.to_string(),
            headers: request_headers,
            body: body.map(|value| value.as_bytes().to_vec()),
            timeout: Some(timeout),
            follow_redirects: follow_redirects.unwrap_or(true),
            cancel: crate::cancel::current(),
            max_response_bytes: self.max_response_bytes,
        };
        let backend = self.backend.clone();
        let result =
            crate::async_runtime::wait_for_completion(Some(timeout), "http request", move |done| {
                match backend {
                    Backend::Host(transport) => transport.send(request, done),
                    #[cfg(feature = "http")]
                    Backend::Reqwest(transport) => {
                        tokio_runtime().spawn(async move {
                            let result = reqwest_send(transport, request).await;
                            done(result);
                        });
                    }
                    #[cfg(not(feature = "http"))]
                    Backend::Unavailable => done(Err(Error::UnsupportedRule {
                        rule: "http".to_string(),
                        reason:
                            "no host HttpTransport configured and the `http` feature is disabled"
                                .to_string(),
                    })),
                }
            });
        let response = match result {
            Ok(response) => response,
            Err(Error::Cancelled) => return Err(SendFailure::Fatal(Error::Cancelled)),
            Err(error @ Error::Timeout { .. }) => return Err(SendFailure::Fatal(error)),
            Err(error @ Error::UnsupportedRule { .. }) => return Err(SendFailure::Fatal(error)),
            Err(error) => {
                crate::cancel::check().map_err(SendFailure::Fatal)?;
                let message = error.to_string();
                if message.contains("exceeds limit")
                    || message.contains("invalid method")
                    || message.contains("invalid request header")
                {
                    return Err(SendFailure::Fatal(error));
                }
                return Err(SendFailure::Retry(message));
            }
        };
        crate::cancel::check().map_err(SendFailure::Fatal)?;
        let final_url = if response.final_url.trim().is_empty() {
            url.to_string()
        } else {
            response.final_url
        };
        let mut set_cookies = Vec::new();
        for (name, value) in &response.headers {
            if name.eq_ignore_ascii_case("set-cookie") {
                for line in value.split('\n') {
                    let line = line.trim();
                    if !line.is_empty() {
                        set_cookies.push(line.to_string());
                    }
                }
            }
        }
        #[cfg_attr(not(feature = "http"), allow(unused_mut))]
        let mut raw = RawResponse {
            final_url,
            status: response.status,
            headers: response.headers,
            set_cookies,
            body: response.body,
        };
        #[cfg(feature = "http")]
        if is_reqwest {
            let action =
                compression_action(transparent, header_value(&raw.headers, "content-encoding"));
            if let CompressionAction::Decode(encodings) = action {
                let decoded = decode_content_encoded_body_with_limit(
                    &raw.body,
                    &encodings,
                    self.max_response_bytes,
                )
                .map_err(SendFailure::Fatal)?;
                strip_content_encoding_headers(&mut raw.headers);
                raw.body = decoded;
            }
        }
        Ok(raw)
    }

    pub(crate) fn acquire_rate_limit(&self) -> Result<()> {
        self.rate_limiter.acquire()
    }

    pub fn request_headers_for(&self, url: &str) -> HashMap<String, String> {
        let mut headers = self.default_headers.clone();
        if let Some(script) = &self.header_js {
            for (key, value) in crate::js::eval_source_header(script, &self.source_url) {
                if !key.trim().eq_ignore_ascii_case("proxy") {
                    headers.insert(key, value);
                }
            }
        }
        headers.extend(self.login_headers_for(url));
        let cookie = self.cookie_get(url);
        if !cookie.trim().is_empty() {
            headers.insert("Cookie".to_string(), cookie);
        }
        headers
    }

    pub fn cookie_get(&self, url: &str) -> String {
        if let Some(store) = &self.cookie_store {
            return store.cookie_header(url);
        }
        match &self.backend {
            #[cfg(feature = "http")]
            Backend::Reqwest(transport) => {
                let Some(jar) = &transport.jar else {
                    return String::new();
                };
                let Ok(url) = url::Url::parse(url) else {
                    return String::new();
                };
                jar.cookies(&url)
                    .and_then(|value| value.to_str().ok().map(str::to_string))
                    .unwrap_or_default()
            }
            Backend::Host(transport) => transport.cookie_header(url),
            #[cfg(not(feature = "http"))]
            Backend::Unavailable => String::new(),
        }
    }

    pub fn cookie_clear(&self, url: &str) -> bool {
        if let Some(store) = &self.cookie_store {
            store.clear_cookies(url);
            return true;
        }
        match &self.backend {
            #[cfg(feature = "http")]
            Backend::Reqwest(_) => false,
            Backend::Host(transport) => transport.clear_cookies(url),
            #[cfg(not(feature = "http"))]
            Backend::Unavailable => false,
        }
    }

    pub fn cookie_set(&self, url: &str, cookie: &str) -> bool {
        if let Some(store) = &self.cookie_store {
            store.set_cookie(url, cookie);
            return true;
        }
        match &self.backend {
            #[cfg(feature = "http")]
            Backend::Reqwest(transport) => {
                let Some(jar) = &transport.jar else {
                    return false;
                };
                let Ok(url) = url::Url::parse(url) else {
                    return false;
                };
                jar.add_cookie_str(cookie, &url);
                true
            }
            Backend::Host(transport) => transport.set_cookie(url, cookie),
            #[cfg(not(feature = "http"))]
            Backend::Unavailable => false,
        }
    }
}

fn effective_domain(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url.trim()).ok()?;
    let host = parsed
        .host_str()?
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    if host.parse::<std::net::IpAddr>().is_ok() || host == "localhost" {
        return Some(host);
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() <= 2 {
        return Some(host);
    }
    let last = labels[labels.len() - 1];
    let second = labels[labels.len() - 2];
    let multi_suffix = matches!(
        (second, last),
        (
            "com" | "net" | "org" | "gov" | "edu" | "co" | "ac",
            "cn" | "uk" | "jp" | "au" | "hk" | "tw" | "sg" | "br" | "nz" | "kr" | "in"
        )
    );
    let take = if multi_suffix { 3 } else { 2 };
    Some(labels[labels.len() - take..].join("."))
}

fn is_login_header_site(source_key: &str, target_url: &str) -> bool {
    let Some(source_domain) = effective_domain(source_key) else {
        return true;
    };
    let target = target_url.trim();
    if !target.to_ascii_lowercase().starts_with("http") {
        return true;
    }
    let Some(target_domain) = effective_domain(target) else {
        return true;
    };
    target_domain.eq_ignore_ascii_case(&source_domain)
}

#[cfg(feature = "http")]
#[cfg(feature = "http")]
fn tokio_runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("rule-rt-http")
            .enable_all()
            .build()
            .expect("build reqwest tokio runtime")
    })
}

#[cfg(feature = "http")]
async fn reqwest_send(
    transport: Arc<ReqwestTransport>,
    request: HttpRequest,
) -> Result<HttpResponse> {
    let method = reqwest::Method::from_bytes(request.method.as_bytes())
        .map_err(|error| Error::Http(format!("invalid method `{}`: {error}", request.method)))?;
    let client = if request.follow_redirects {
        &transport.client
    } else {
        &transport.no_redirect_client
    };
    let mut builder = client.request(method, &request.url);
    if let Some(timeout) = request.timeout {
        builder = builder.timeout(timeout);
    }
    for (name, value) in &request.headers {
        let header_name = HeaderName::from_bytes(name.as_bytes()).map_err(|error| {
            Error::Http(format!("invalid request header name `{name}`: {error}"))
        })?;
        let header_value = HeaderValue::from_str(value).map_err(|error| {
            Error::Http(format!(
                "invalid request header value for `{name}`: {error}"
            ))
        })?;
        builder = builder.header(header_name, header_value);
    }
    if let Some(body) = &request.body {
        builder = builder.body(body.clone());
    }
    crate::cancel::check()?;
    let mut response = match builder.send().await {
        Ok(response) => response,
        Err(error) => {
            crate::cancel::check()?;
            return Err(Error::Http(error.to_string()));
        }
    };
    crate::cancel::check()?;
    let status = response.status();
    let final_url = response.url().to_string();
    let mut headers = HashMap::new();
    for (name, value) in response.headers() {
        let Ok(value) = value.to_str() else {
            continue;
        };
        push_response_header(&mut headers, name.as_str().to_string(), value.to_string());
    }
    if let (Some(limit), Some(length)) = (request.max_response_bytes, response.content_length()) {
        if exceeds_body_limit(length.min(usize::MAX as u64) as usize, Some(limit)).is_some() {
            return Err(Error::Http(format!(
                "read body from {}: {}",
                request.url,
                body_too_large_message(limit)
            )));
        }
    }
    let mut body = Vec::new();
    loop {
        crate::cancel::check()?;
        let chunk = match response.chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(error) => {
                return Err(Error::Http(format!(
                    "read body from {}: {error}",
                    request.url
                )));
            }
        };
        crate::cancel::check()?;
        if let Some(limit) = exceeds_body_limit(
            body.len().saturating_add(chunk.len()),
            request.max_response_bytes,
        ) {
            return Err(Error::Http(format!(
                "read body from {}: {}",
                request.url,
                body_too_large_message(limit)
            )));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(HttpResponse {
        status: status.as_u16(),
        final_url,
        headers,
        body,
    })
}

fn header_value<'a>(headers: &'a HashMap<String, String>, needle: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(needle))
        .map(|(_, value)| value.as_str())
}

fn extract_proxy_option(header: Option<&str>) -> Result<Option<String>> {
    let Some(raw) = header.map(str::trim).filter(|raw| !raw.is_empty()) else {
        return Ok(None);
    };
    if crate::rule::extract_js_script(raw).is_some() {
        return Ok(None);
    }
    let Ok(serde_json::Value::Object(entries)) = crate::json_lenient::parse_lenient_json(raw)
    else {
        return Ok(None);
    };
    let mut proxy_option: Option<String> = None;
    for (key, value) in entries {
        if !key.trim().eq_ignore_ascii_case("proxy") {
            continue;
        }
        let option = match value {
            serde_json::Value::String(text) => text.trim().to_string(),
            serde_json::Value::Null => String::new(),
            other => other.to_string().trim().to_string(),
        };
        if let Some(existing) = &proxy_option {
            if existing != &option {
                return Err(Error::Http("Conflicting proxy options".to_string()));
            }
        }
        proxy_option = Some(option);
    }
    Ok(proxy_option.filter(|value| !value.is_empty()))
}

fn parse_source_headers(header: Option<&str>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(raw) = header.map(str::trim).filter(|raw| !raw.is_empty()) else {
        return map;
    };
    let Ok(value) = crate::json_lenient::parse_lenient_json(raw) else {
        return map;
    };
    let serde_json::Value::Object(entries) = value else {
        return map;
    };
    for (key, value) in entries {
        if key.trim().eq_ignore_ascii_case("proxy") {
            continue;
        }
        let value = match value {
            serde_json::Value::String(text) => text,
            other => other.to_string(),
        };
        // Some imported sources contain malformed header entries (for example
        // newlines inside a value). Skip them instead of failing compilation.
        #[cfg(feature = "http")]
        let invalid = HeaderName::from_bytes(key.as_bytes()).is_err()
            || HeaderValue::from_str(&value).is_err();
        #[cfg(not(feature = "http"))]
        let invalid = key.is_empty()
            || !key
                .bytes()
                .all(|b| b.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?={}".contains(&b))
            || value.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0);
        if invalid {
            continue;
        }
        map.insert(key, value);
    }
    map
}
