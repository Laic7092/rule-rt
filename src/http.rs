use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(feature = "http")]
use reqwest::blocking::Client;
#[cfg(feature = "http")]
use reqwest::cookie::{CookieStore, Jar};
#[cfg(feature = "http")]
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
#[cfg(feature = "http")]
use reqwest::redirect::Policy;

use crate::error::{Error, Result};
use crate::event::{EngineEvent, SharedEventSink};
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
use crate::spec::BookSource;
use crate::store::{SharedCacheStore, SharedCookieStore};

pub const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Linux; Android 13) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0 Mobile Safari/537.36";

#[derive(Clone)]
enum Backend {
    #[cfg(feature = "http")]
    Reqwest {
        client: Client,
        no_redirect_client: Client,
        raw_client: Client,
        raw_no_redirect_client: Client,
        jar: Option<Arc<Jar>>,
    },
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
    pub fn new(
        source: &BookSource,
        timeout: Duration,
        proxy: Option<&str>,
        host: &HostBridge,
        max_response_bytes: Option<usize>,
    ) -> Result<Self> {
        Self::new_from_parts(
            host,
            HttpSessionOptions {
                header: source.header.as_deref(),
                enabled_cookie_jar: source.enabled_cookie_jar,
                concurrent_rate: source.concurrent_rate.as_deref(),
                source_url: &source.book_source_url,
                timeout,
                proxy,
                max_response_bytes,
            },
        )
    }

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
                        .gzip(false)
                        .brotli(false)
                        .deflate(false)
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
                let no_redirect_client = build_client(headers.clone(), Policy::none())?;
                let raw_client = build_client(headers.clone(), Policy::limited(MAX_REDIRECTS))?;
                let raw_no_redirect_client = build_client(headers, Policy::none())?;
                Backend::Reqwest {
                    client,
                    no_redirect_client,
                    raw_client,
                    raw_no_redirect_client,
                    jar,
                }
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

        match &self.backend {
            #[cfg(feature = "http")]
            Backend::Reqwest {
                client,
                no_redirect_client,
                raw_client,
                raw_no_redirect_client,
                ..
            } => {
                let method_parsed = reqwest::Method::from_bytes(method.as_bytes())
                    .map_err(|error| Error::Http(format!("invalid method `{method}`: {error}")))?;
                let transparent =
                    transparent_decoding_enabled(&self.default_headers, &merged_headers);
                if transparent {
                    merged_headers.insert(
                        "Accept-Encoding".to_string(),
                        "gzip, deflate, br".to_string(),
                    );
                }
                let client = match (follow_redirects == Some(false), transparent) {
                    (true, true) => no_redirect_client,
                    (false, true) => client,
                    (true, false) => raw_no_redirect_client,
                    (false, false) => raw_client,
                };
                let mut last_error = None;
                for attempt in 0..=retries {
                    crate::cancel::check()?;
                    let remaining = remaining_timeout_budget(timeout, budget_started.elapsed())
                        .ok_or_else(timeout_error)?;
                    let mut request = client.request(method_parsed.clone(), url);
                    request = request.timeout(remaining);
                    for (name, value) in &merged_headers {
                        let header_name =
                            HeaderName::from_bytes(name.as_bytes()).map_err(|error| {
                                Error::Http(format!(
                                    "invalid request header name `{name}`: {error}"
                                ))
                            })?;
                        let header_value = HeaderValue::from_str(value).map_err(|error| {
                            Error::Http(format!(
                                "invalid request header value for `{name}`: {error}"
                            ))
                        })?;
                        request = request.header(header_name, header_value);
                    }
                    if let Some(body) = body {
                        request = request.body(body.to_string());
                    }
                    match request.send() {
                        Ok(response) => {
                            crate::cancel::check()?;
                            let status = response.status();
                            let final_url = response.url().to_string();
                            if let Some(store) = &self.cookie_store {
                                for value in response.headers().get_all(reqwest::header::SET_COOKIE)
                                {
                                    if let Ok(cookie) = value.to_str() {
                                        store.set_cookie(&final_url, cookie);
                                    }
                                }
                            }
                            let mut response_headers = HashMap::new();
                            for (name, value) in response.headers() {
                                let Ok(value) = value.to_str() else {
                                    continue;
                                };
                                push_response_header(
                                    &mut response_headers,
                                    name.as_str().to_string(),
                                    value.to_string(),
                                );
                            }
                            let action = compression_action(
                                transparent,
                                header_value(&response_headers, "content-encoding"),
                            );
                            let bytes =
                                read_response_bytes(response, self.max_response_bytes, url)?;
                            let bytes = match action {
                                CompressionAction::Decode(encodings) => {
                                    let decoded = decode_content_encoded_body_with_limit(
                                        &bytes,
                                        &encodings,
                                        self.max_response_bytes,
                                    )?;
                                    strip_content_encoding_headers(&mut response_headers);
                                    decoded
                                }
                                CompressionAction::Raw => bytes,
                            };
                            let retryable_status = is_retryable_status(status.as_u16());
                            if retryable_status && attempt < retries {
                                retry_wait(attempt)?;
                                continue;
                            }
                            return Ok(FetchedBytes {
                                final_url,
                                body: bytes,
                                status: status.as_u16(),
                                headers: response_headers,
                            });
                        }
                        Err(error) => {
                            crate::cancel::check()?;
                            last_error = Some(error.to_string());
                            if attempt < retries {
                                retry_wait(attempt)?;
                            }
                        }
                    }
                }
                Err(Error::Http(format!(
                    "{method} {url} failed: {}",
                    last_error.unwrap_or_else(|| "unknown error".to_string())
                )))
            }
            Backend::Host(transport) => {
                let mut last_error = None;
                for attempt in 0..=retries {
                    crate::cancel::check()?;
                    let remaining = remaining_timeout_budget(timeout, budget_started.elapsed())
                        .ok_or_else(timeout_error)?;
                    let request = HttpRequest {
                        method: method.to_ascii_uppercase(),
                        url: url.to_string(),
                        headers: merged_headers.clone(),
                        body: body.map(|value| value.as_bytes().to_vec()),
                        timeout: Some(remaining),
                        follow_redirects: follow_redirects.unwrap_or(true),
                        cancel: crate::cancel::current(),
                    };
                    match transport.send(request) {
                        Ok(response) => {
                            crate::cancel::check()?;
                            let status = response.status;
                            let retryable_status = is_retryable_status(status);
                            if retryable_status && attempt < retries {
                                retry_wait(attempt)?;
                                continue;
                            }
                            let final_url = if response.final_url.as_str().trim().is_empty() {
                                url.to_string()
                            } else {
                                response.final_url
                            };
                            self.enforce_body_limit(&final_url, response.body.len())?;
                            if let Some(store) = &self.cookie_store {
                                for (name, value) in &response.headers {
                                    if name.eq_ignore_ascii_case("set-cookie") {
                                        store.set_cookie(&final_url, value);
                                    }
                                }
                            }
                            return Ok(FetchedBytes {
                                final_url,
                                body: response.body,
                                status: response.status,
                                headers: response.headers,
                            });
                        }
                        Err(error) => {
                            crate::cancel::check()?;
                            last_error = Some(error.to_string());
                            if attempt < retries {
                                retry_wait(attempt)?;
                            }
                        }
                    }
                }
                Err(Error::Http(format!(
                    "{method} {url} failed: {}",
                    last_error.unwrap_or_else(|| "unknown error".to_string())
                )))
            }
            #[cfg(not(feature = "http"))]
            Backend::Unavailable => Err(Error::UnsupportedRule {
                rule: "http".to_string(),
                reason: "no host HttpTransport configured and the `http` feature is disabled"
                    .to_string(),
            }),
        }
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
            Backend::Reqwest { jar, .. } => {
                let Some(jar) = jar else {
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
            Backend::Reqwest { .. } => false,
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
            Backend::Reqwest { jar, .. } => {
                let Some(jar) = jar else {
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
fn read_response_bytes(
    mut response: reqwest::blocking::Response,
    max_bytes: Option<usize>,
    url: &str,
) -> Result<Vec<u8>> {
    use std::io::Read;

    if let Some(limit) = max_bytes {
        if response
            .content_length()
            .is_some_and(|length| length > limit as u64)
        {
            return Err(Error::Http(format!(
                "read body from {url}: {}",
                body_too_large_message(limit)
            )));
        }
    }
    let mut body = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        crate::cancel::check()?;
        let read = response
            .read(&mut chunk)
            .map_err(|error| Error::Http(format!("read body from {url}: {error}")))?;
        crate::cancel::check()?;
        if read == 0 {
            break;
        }
        if let Some(limit) = exceeds_body_limit(body.len().saturating_add(read), max_bytes) {
            return Err(Error::Http(format!(
                "read body from {url}: {}",
                body_too_large_message(limit)
            )));
        }
        body.extend_from_slice(&chunk[..read]);
    }
    Ok(body)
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
