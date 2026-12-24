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
fn is_retryable_status(status: u16) -> bool {
    matches!(status, 408 | 425 | 500 | 502 | 503 | 504)
}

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

impl HttpSession {
    pub fn new(
        source: &BookSource,
        timeout: Duration,
        proxy: Option<&str>,
        host: &HostBridge,
    ) -> Result<Self> {
        Self::new_from_parts(
            source.header.as_deref(),
            source.enabled_cookie_jar,
            source.concurrent_rate.as_deref(),
            &source.book_source_url,
            timeout,
            proxy,
            host,
        )
    }

    pub(crate) fn new_from_parts(
        header: Option<&str>,
        enabled_cookie_jar: Option<bool>,
        concurrent_rate: Option<&str>,
        source_url: &str,
        timeout: Duration,
        proxy: Option<&str>,
        host: &HostBridge,
    ) -> Result<Self> {
        let header_js = header.and_then(crate::rule::extract_js_script);
        let source_proxy = extract_proxy_option(header)?;
        let effective_proxy = source_proxy.or_else(|| proxy.map(str::to_string));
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
                let build_client = |headers: HeaderMap,
                                    redirect: Policy,
                                    transparent: bool|
                 -> Result<Client> {
                    let mut builder = Client::builder()
                        .gzip(transparent)
                        .brotli(transparent)
                        // Handle both zlib-wrapped and raw deflate in
                        // `decode_deflate_body`; reqwest only handles zlib.
                        .deflate(false)
                        .timeout(timeout)
                        .connect_timeout(Duration::from_secs(10))
                        .redirect(redirect)
                        .danger_accept_invalid_certs(true)
                        .danger_accept_invalid_hostnames(true)
                        .default_headers(headers);
                    if let Some(shared) = &jar {
                        builder = builder.cookie_provider(shared.clone());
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
                let client = build_client(headers.clone(), Policy::limited(10), true)?;
                let no_redirect_client = build_client(headers.clone(), Policy::none(), true)?;
                let raw_client = build_client(headers.clone(), Policy::limited(10), false)?;
                let raw_no_redirect_client = build_client(headers, Policy::none(), false)?;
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
            rate_limiter: RateLimiter::new(source_url, concurrent_rate),
            cookie_store,
            cache_store: None,
            event_sink,
        })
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
        let mut body = if raw_hex {
            hex::encode(&response.body)
        } else {
            decode_body(&response.body, content_type, forced_charset)
        };
        if !raw_hex
            && content_type.is_some_and(is_xml_content_type)
            && !body
                .trim_start()
                .get(..5)
                .is_some_and(|head| head.eq_ignore_ascii_case("<?xml"))
        {
            body = format!("<?xml version=\"1.0\"?>{body}");
        }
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
        let retries = retry
            .map(|value| value.min(10) as usize)
            .unwrap_or_else(|| {
                let method = method.trim().to_ascii_uppercase();
                if method == "GET" || method == "HEAD" {
                    2
                } else {
                    0
                }
            });
        let mut merged_headers = HashMap::new();
        if matches!(self.backend, Backend::Host(_)) {
            merged_headers.extend(self.default_headers.clone());
        }
        if let Some(script) = &self.header_js {
            for (key, value) in crate::js::eval_source_header(script, &self.source_url) {
                if !key.trim().eq_ignore_ascii_case("proxy") {
                    merged_headers.insert(key, value);
                }
            }
        }
        merged_headers.extend(self.login_headers_for(url));
        merged_headers.extend(headers.clone());
        if let Some(store) = &self.cookie_store {
            let has_cookie = merged_headers
                .keys()
                .any(|name| name.eq_ignore_ascii_case("cookie"));
            if !has_cookie {
                let cookie = store.cookie_header(url);
                if !cookie.trim().is_empty() {
                    merged_headers.insert("Cookie".to_string(), cookie);
                }
            }
        }
        let timeout = timeout_ms
            .filter(|ms| *ms > 0)
            .map(|ms| Duration::from_millis(ms.min(i32::MAX as u64)))
            .unwrap_or(self.default_timeout);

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
                let has_request_header = |needle: &str| {
                    self.default_headers
                        .keys()
                        .chain(merged_headers.keys())
                        .any(|name| name.eq_ignore_ascii_case(needle))
                };
                let transparent =
                    !has_request_header("accept-encoding") && !has_request_header("range");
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
                    let mut request = client.request(method_parsed.clone(), url);
                    if let Some(ms) = timeout_ms.filter(|ms| *ms > 0) {
                        request = request.timeout(Duration::from_millis(ms.min(i32::MAX as u64)));
                    }
                    for (name, value) in &merged_headers {
                        if let (Ok(name), Ok(value)) = (
                            HeaderName::from_bytes(name.as_bytes()),
                            HeaderValue::from_str(value),
                        ) {
                            request = request.header(name, value);
                        }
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
                                let key = name.as_str().to_string();
                                if key.eq_ignore_ascii_case("set-cookie")
                                    && response_headers.contains_key(&key)
                                {
                                    let combined =
                                        response_headers.entry(key).or_insert_with(String::new);
                                    if !combined.is_empty() {
                                        combined.push('\n');
                                    }
                                    combined.push_str(value);
                                } else {
                                    response_headers.insert(key, value.to_string());
                                }
                            }
                            let content_encoding = response_headers
                                .iter()
                                .find(|(name, _)| name.eq_ignore_ascii_case("content-encoding"))
                                .map(|(_, value)| value.to_ascii_lowercase())
                                .unwrap_or_default();
                            let deflate_body = content_encoding
                                .split(',')
                                .any(|part| part.trim() == "deflate");
                            let compressed_body = content_encoding
                                .split(',')
                                .any(|part| matches!(part.trim(), "deflate" | "gzip" | "br"));
                            let bytes = response.bytes().map_err(|error| {
                                Error::Http(format!("read body from {url}: {error}"))
                            })?;
                            let bytes = if transparent && deflate_body {
                                response_headers.retain(|name, _| {
                                    !name.eq_ignore_ascii_case("content-encoding")
                                        && !name.eq_ignore_ascii_case("content-length")
                                });
                                decode_deflate_body(&bytes)?
                            } else if transparent && compressed_body {
                                // reqwest normally strips these while decoding
                                // gzip/br; keep the same contract for any
                                // decoder path that leaves them behind.
                                response_headers.retain(|name, _| {
                                    !name.eq_ignore_ascii_case("content-encoding")
                                        && !name.eq_ignore_ascii_case("content-length")
                                });
                                bytes.to_vec()
                            } else {
                                bytes.to_vec()
                            };
                            let retryable_status = is_retryable_status(status.as_u16());
                            if retryable_status && attempt < retries {
                                crate::cancel::sleep(Duration::from_millis(
                                    100 * (attempt as u64 + 1),
                                ))?;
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
                                crate::cancel::sleep(Duration::from_millis(
                                    100 * (attempt as u64 + 1),
                                ))?;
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
                    let request = HttpRequest {
                        method: method.to_ascii_uppercase(),
                        url: url.to_string(),
                        headers: merged_headers.clone(),
                        body: body.map(|value| value.as_bytes().to_vec()),
                        timeout: Some(timeout),
                        follow_redirects: follow_redirects.unwrap_or(true),
                        cancel: crate::cancel::current(),
                    };
                    match transport.send(request) {
                        Ok(response) => {
                            crate::cancel::check()?;
                            let status = response.status;
                            let retryable_status = is_retryable_status(status);
                            if retryable_status && attempt < retries {
                                crate::cancel::sleep(Duration::from_millis(
                                    100 * (attempt as u64 + 1),
                                ))?;
                                continue;
                            }
                            let final_url = if response.final_url.as_str().trim().is_empty() {
                                url.to_string()
                            } else {
                                response.final_url
                            };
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
                                crate::cancel::sleep(Duration::from_millis(
                                    100 * (attempt as u64 + 1),
                                ))?;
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
fn decode_deflate_body(bytes: &[u8]) -> Result<Vec<u8>> {
    use flate2::read::{DeflateDecoder, ZlibDecoder};
    use std::io::Read;

    let mut out = Vec::new();
    if ZlibDecoder::new(bytes).read_to_end(&mut out).is_ok() {
        return Ok(out);
    }
    out.clear();
    DeflateDecoder::new(bytes)
        .read_to_end(&mut out)
        .map_err(|error| Error::Http(format!("read deflate body: {error}")))?;
    Ok(out)
}

fn header_value<'a>(headers: &'a HashMap<String, String>, needle: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(needle))
        .map(|(_, value)| value.as_str())
}

fn is_xml_content_type(value: &str) -> bool {
    let mime = value
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    (mime.starts_with("application/") || mime.starts_with("text/"))
        && (mime.ends_with("/xml") || mime.ends_with("+xml"))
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

fn decode_body(bytes: &[u8], content_type: Option<&str>, forced_charset: Option<&str>) -> String {
    if let Some(label) = forced_charset.filter(|label| !label.trim().is_empty()) {
        if let Some(encoding) = encoding_rs::Encoding::for_label(label.trim().as_bytes()) {
            let (text, _, _) = encoding.decode(bytes);
            return text.into_owned();
        }
    }
    if let Some((encoding, _bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        let (text, _, _) = encoding.decode(bytes);
        return text.into_owned();
    }
    if let Some(label) = content_type.and_then(content_type_charset) {
        if let Some(encoding) = encoding_rs::Encoding::for_label(label.trim().as_bytes()) {
            let (text, _, _) = encoding.decode(bytes);
            return text.into_owned();
        }
    }
    if let Some(label) = sniff_meta_charset(bytes) {
        if let Some(encoding) = encoding_rs::Encoding::for_label(label.as_bytes()) {
            let (text, _, _) = encoding.decode(bytes);
            return text.into_owned();
        }
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_string();
    }
    let (text, _, _) = encoding_rs::GB18030.decode(bytes);
    text.into_owned()
}

fn content_type_charset(content_type: &str) -> Option<&str> {
    content_type.split(';').find_map(|part| {
        let part = part.trim();
        let value = part
            .strip_prefix("charset=")
            .or_else(|| part.strip_prefix("CHARSET="))?;
        Some(value.trim_matches(['"', '\'']))
    })
}

fn sniff_meta_charset(bytes: &[u8]) -> Option<String> {
    let head_len = bytes.len().min(4096);
    let head = String::from_utf8_lossy(&bytes[..head_len]);
    let lower = head.to_ascii_lowercase();
    let idx = lower.find("charset=")?;
    let rest = &head[idx + "charset=".len()..];
    let rest = rest.trim_start_matches([' ', '"', '\'']);
    let charset: String = rest
        .chars()
        .take_while(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
        .collect();
    (!charset.is_empty()).then_some(charset)
}
