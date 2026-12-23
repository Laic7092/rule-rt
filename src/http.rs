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
use crate::store::SharedCookieStore;

pub const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Linux; Android 13) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0 Mobile Safari/537.36";

#[derive(Clone)]
enum Backend {
    #[cfg(feature = "http")]
    Reqwest {
        client: Client,
        no_redirect_client: Client,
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
                let proxy = proxy.map(str::to_string);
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
                    let mut builder = Client::builder()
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
                let client = build_client(headers.clone(), Policy::limited(10))?;
                let no_redirect_client = build_client(headers, Policy::none())?;
                Backend::Reqwest {
                    client,
                    no_redirect_client,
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
            event_sink,
        })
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
        let body = if raw_hex {
            hex::encode(&response.body)
        } else {
            let content_type = header_value(&response.headers, "content-type");
            decode_body(&response.body, content_type, forced_charset)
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
            merged_headers.extend(crate::js::eval_source_header(script, &self.source_url));
        }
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
            .map(|ms| Duration::from_millis(ms.min(120_000)))
            .unwrap_or(self.default_timeout);

        match &self.backend {
            #[cfg(feature = "http")]
            Backend::Reqwest {
                client,
                no_redirect_client,
                ..
            } => {
                let method_parsed = reqwest::Method::from_bytes(method.as_bytes())
                    .map_err(|error| Error::Http(format!("invalid method `{method}`: {error}")))?;
                let client = if follow_redirects == Some(false) {
                    no_redirect_client
                } else {
                    client
                };
                let mut last_error = None;
                for attempt in 0..=retries {
                    crate::cancel::check()?;
                    let mut request = client.request(method_parsed.clone(), url);
                    if let Some(ms) = timeout_ms.filter(|ms| *ms > 0) {
                        request = request.timeout(Duration::from_millis(ms.min(120_000)));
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
                            let bytes = response.bytes().map_err(|error| {
                                Error::Http(format!("read body from {url}: {error}"))
                            })?;
                            let retryable_status =
                                !status.is_success() && !(300..400).contains(&status.as_u16());
                            if retryable_status && attempt < retries {
                                crate::cancel::sleep(Duration::from_millis(
                                    100 * (attempt as u64 + 1),
                                ))?;
                                continue;
                            }
                            return Ok(FetchedBytes {
                                final_url,
                                body: bytes.to_vec(),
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
                            let retryable_status =
                                !(200..300).contains(&status) && !(300..400).contains(&status);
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
            headers.extend(crate::js::eval_source_header(script, &self.source_url));
        }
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

fn header_value<'a>(headers: &'a HashMap<String, String>, needle: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(needle))
        .map(|(_, value)| value.as_str())
}

fn parse_source_headers(header: Option<&str>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(raw) = header.map(str::trim).filter(|raw| !raw.is_empty()) else {
        return map;
    };
    let value: serde_json::Value = match serde_json::from_str(raw) {
        Ok(value) => value,
        Err(_) => match normalize_single_quoted_json(raw)
            .and_then(|normalized| serde_json::from_str(&normalized).ok())
        {
            Some(value) => value,
            None => return map,
        },
    };
    let serde_json::Value::Object(entries) = value else {
        return map;
    };
    for (key, value) in entries {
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

/// Gson (used by upstream Legado) accepts single-quoted object keys and string
/// values. Normalize that common header-map dialect into JSON before parsing.
fn normalize_single_quoted_json(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if !trimmed.starts_with('{') || !trimmed.contains('\'') {
        return None;
    }
    let mut out = String::with_capacity(trimmed.len() + 8);
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in trimmed.chars() {
        match quote {
            None => {
                if ch == '\'' {
                    quote = Some('\'');
                    out.push('"');
                } else if ch == '"' {
                    quote = Some('"');
                    out.push('"');
                } else {
                    out.push(ch);
                }
            }
            Some('\'') => {
                if escaped {
                    escaped = false;
                    match ch {
                        '\'' => out.push('\''),
                        '"' => out.push_str("\\\""),
                        '\\' => out.push_str("\\\\"),
                        other => {
                            out.push('\\');
                            out.push(other);
                        }
                    }
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '\'' {
                    quote = None;
                    out.push('"');
                } else if ch == '"' {
                    out.push_str("\\\"");
                } else {
                    out.push(ch);
                }
            }
            Some('"') => {
                if escaped {
                    escaped = false;
                    out.push('\\');
                    out.push(ch);
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    quote = None;
                    out.push('"');
                } else {
                    out.push(ch);
                }
            }
            Some(_) => unreachable!(),
        }
    }
    if quote.is_some() {
        return None;
    }
    Some(out)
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
