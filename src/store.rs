//! Injectable persistence stores for variables, caches, and cookies.
//!
//! Hosts can supply implementations through [`crate::HostBridge`] so state
//! survives across compiled sources and process runs. When no store is
//! configured the engine uses in-memory defaults equivalent to the old
//! per-source behavior.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::net_core::{cookie_domain_matches, cookie_path_matches, default_cookie_path};

/// Key/value storage for source, book, and chapter variables.
///
/// The engine passes logical namespaces such as `source:<url>`,
/// `book:<url>`, and `chapter:<url>` so one host store can host many sources.
pub trait VariableStore: Send + Sync {
    fn get(&self, namespace: &str, key: &str) -> Option<String>;
    fn set(&self, namespace: &str, key: &str, value: &str);
    fn remove(&self, namespace: &str, key: &str) -> bool;

    /// List key/values in a namespace. The default is empty; implementations
    /// that support enumeration can expose values to `@get`/template vars.
    fn list(&self, _namespace: &str) -> HashMap<String, String> {
        HashMap::new()
    }
}

/// In-memory [`VariableStore`] with namespace isolation.
#[derive(Default)]
pub struct MemoryVariableStore {
    entries: Mutex<HashMap<(String, String), String>>,
}

impl MemoryVariableStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn snapshot(&self) -> HashMap<(String, String), String> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl VariableStore for MemoryVariableStore {
    fn get(&self, namespace: &str, key: &str) -> Option<String> {
        self.entries
            .lock()
            .ok()?
            .get(&(namespace.to_string(), key.to_string()))
            .cloned()
    }

    fn set(&self, namespace: &str, key: &str, value: &str) {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert((namespace.to_string(), key.to_string()), value.to_string());
    }

    fn remove(&self, namespace: &str, key: &str) -> bool {
        self.entries
            .lock()
            .ok()
            .and_then(|mut entries| entries.remove(&(namespace.to_string(), key.to_string())))
            .is_some()
    }

    fn list(&self, namespace: &str) -> HashMap<String, String> {
        self.entries
            .lock()
            .map(|entries| {
                entries
                    .iter()
                    .filter(|((ns, _), _)| ns == namespace)
                    .map(|((_, key), value)| (key.clone(), value.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// Storage for the source-scoped `cache.*` / `source.putLoginInfo` APIs.
pub trait CacheStore: Send + Sync {
    fn get(&self, namespace: &str, key: &str) -> Option<String>;
    fn set(&self, namespace: &str, key: &str, value: &str, ttl: Option<Duration>);
    fn remove(&self, namespace: &str, key: &str) -> bool;
    fn clear(&self, namespace: &str);
}

#[derive(Clone)]
struct CacheSlot {
    value: String,
    expires_at: Option<Instant>,
    last_access: u64,
}

struct CacheInner {
    entries: HashMap<(String, String), CacheSlot>,
    clock: u64,
}

impl CacheInner {
    fn purge_expired(&mut self, now: Instant) {
        self.entries
            .retain(|_, slot| slot.expires_at.is_none_or(|deadline| deadline > now));
    }
}

/// In-memory [`CacheStore`] with expiry and least-recently-used eviction.
pub struct MemoryCacheStore {
    inner: Mutex<CacheInner>,
    capacity: usize,
    default_ttl: Option<Duration>,
}

impl Default for MemoryCacheStore {
    fn default() -> Self {
        Self::new(1024)
    }
}

impl MemoryCacheStore {
    pub fn new(capacity: usize) -> Self {
        Self {
            inner: Mutex::new(CacheInner {
                entries: HashMap::new(),
                clock: 0,
            }),
            capacity: capacity.max(1),
            default_ttl: None,
        }
    }

    pub fn with_default_ttl(mut self, ttl: Duration) -> Self {
        self.default_ttl = Some(ttl);
        self
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.inner
            .lock()
            .map(|inner| inner.entries.len())
            .unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl CacheStore for MemoryCacheStore {
    fn get(&self, namespace: &str, key: &str) -> Option<String> {
        let now = Instant::now();
        let mut inner = self.inner.lock().ok()?;
        let lookup = (namespace.to_string(), key.to_string());
        if inner
            .entries
            .get(&lookup)
            .and_then(|slot| slot.expires_at)
            .is_some_and(|deadline| deadline <= now)
        {
            inner.entries.remove(&lookup);
            return None;
        }
        inner.clock = inner.clock.wrapping_add(1);
        let clock = inner.clock;
        let slot = inner.entries.get_mut(&lookup)?;
        slot.last_access = clock;
        Some(slot.value.clone())
    }

    fn set(&self, namespace: &str, key: &str, value: &str, ttl: Option<Duration>) {
        let now = Instant::now();
        let effective_ttl = ttl.or(self.default_ttl);
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inner.purge_expired(now);
        let lookup = (namespace.to_string(), key.to_string());
        if effective_ttl.is_some_and(|duration| duration.is_zero()) {
            inner.entries.remove(&lookup);
            return;
        }
        inner.clock = inner.clock.wrapping_add(1);
        let clock = inner.clock;
        inner.entries.insert(
            lookup,
            CacheSlot {
                value: value.to_string(),
                expires_at: effective_ttl.map(|duration| now + duration),
                last_access: clock,
            },
        );
        while inner.entries.len() > self.capacity {
            let Some(oldest) = inner
                .entries
                .iter()
                .min_by_key(|(_, slot)| slot.last_access)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            inner.entries.remove(&oldest);
        }
    }

    fn remove(&self, namespace: &str, key: &str) -> bool {
        self.inner
            .lock()
            .ok()
            .and_then(|mut inner| {
                inner
                    .entries
                    .remove(&(namespace.to_string(), key.to_string()))
            })
            .is_some()
    }

    fn clear(&self, namespace: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.entries.retain(|(ns, _), _| ns != namespace);
        }
    }
}

/// Cookie/session storage shared by the engine HTTP and browser paths.
pub trait CookieStore: Send + Sync {
    /// Cookie header value for a URL (for example `sid=abc; theme=dark`).
    fn cookie_header(&self, url: &str) -> String;

    /// Store one `Set-Cookie`-style value for a URL. An empty value clears
    /// cookies for that URL's host.
    fn set_cookie(&self, url: &str, cookie: &str);

    fn clear_cookies(&self, url: &str);
}

/// Cookie matching uses explicit host/domain, path and Secure attributes.
#[derive(Clone, Debug)]
struct StoredCookie {
    name: String,
    value: String,
    domain: String,
    host_only: bool,
    path: String,
    secure: bool,
}

/// Simple host-agnostic in-memory cookie store following RFC 6265 domain and
/// path matching basics (bounded by the caller's cookie source).
#[derive(Default)]
pub struct MemoryCookieStore {
    cookies: Mutex<Vec<StoredCookie>>,
}

impl MemoryCookieStore {
    pub fn new() -> Self {
        Self::default()
    }
}

struct RequestLocation {
    host: String,
    path: String,
    secure: bool,
}

fn request_location(url: &str) -> RequestLocation {
    match url::Url::parse(url) {
        Ok(parsed) => RequestLocation {
            host: parsed.host_str().unwrap_or("").to_ascii_lowercase(),
            path: if parsed.path().is_empty() {
                "/".to_string()
            } else {
                parsed.path().to_string()
            },
            secure: parsed.scheme().eq_ignore_ascii_case("https"),
        },
        Err(_) => RequestLocation {
            host: url.trim().to_ascii_lowercase(),
            path: "/".to_string(),
            secure: false,
        },
    }
}

fn cookie_attribute<'a>(parts: &'a [&'a str], name: &str) -> Option<&'a str> {
    parts.iter().find_map(|part| {
        let (key, value) = part.split_once('=')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

fn is_cookie_attribute(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "path" | "domain" | "expires" | "max-age" | "secure" | "httponly" | "samesite"
    )
}

impl CookieStore for MemoryCookieStore {
    fn cookie_header(&self, url: &str) -> String {
        let location = request_location(url);
        let mut cookies = self
            .cookies
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cookies.retain(|cookie| !cookie.name.is_empty());
        let mut matched: Vec<&StoredCookie> = cookies
            .iter()
            .filter(|cookie| {
                (!cookie.secure || location.secure)
                    && cookie_domain_matches(&location.host, &cookie.domain, cookie.host_only)
                    && cookie_path_matches(&location.path, &cookie.path)
            })
            .collect();
        matched.sort_by(|left, right| {
            right
                .path
                .len()
                .cmp(&left.path.len())
                .then_with(|| left.name.cmp(&right.name))
                .then_with(|| left.domain.cmp(&right.domain))
        });
        matched
            .into_iter()
            .map(|cookie| format!("{}={}", cookie.name, cookie.value))
            .collect::<Vec<_>>()
            .join("; ")
    }

    fn set_cookie(&self, url: &str, cookie: &str) {
        let location = request_location(url);
        let trimmed = cookie.trim();
        if trimmed.is_empty() {
            self.clear_cookies(url);
            return;
        }
        let mut parts = trimmed.split(';');
        let Some(pair) = parts.next() else {
            return;
        };
        let Some((name, value)) = pair.split_once('=') else {
            return;
        };
        let name = name.trim();
        if name.is_empty() || is_cookie_attribute(name) {
            return;
        }
        let rest: Vec<&str> = parts.collect();
        let domain_attr = cookie_attribute(&rest, "domain").map(|domain| {
            domain
                .trim_start_matches('.')
                .trim_end_matches('.')
                .to_string()
        });
        let (domain, host_only) = match domain_attr {
            Some(domain) if !domain.is_empty() => {
                if !cookie_domain_matches(&location.host, &domain, false) {
                    return;
                }
                (domain.to_ascii_lowercase(), false)
            }
            _ => (location.host.clone(), true),
        };
        let path = cookie_attribute(&rest, "path")
            .filter(|path| path.starts_with('/'))
            .map(str::to_string)
            .unwrap_or_else(|| default_cookie_path(&location.path));
        let secure = cookie_attribute(&rest, "secure").is_some()
            || rest
                .iter()
                .any(|part| part.trim().eq_ignore_ascii_case("secure"));
        let expired = cookie_attribute(&rest, "max-age") == Some("0");
        let value = value.trim();
        let mut cookies = self
            .cookies
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cookies.retain(|cookie| {
            !(cookie.name == name && cookie.domain == domain && cookie.path == path)
        });
        if value.is_empty() || expired {
            return;
        }
        cookies.push(StoredCookie {
            name: name.to_string(),
            value: value.to_string(),
            domain,
            host_only,
            path,
            secure,
        });
    }

    fn clear_cookies(&self, url: &str) {
        let location = request_location(url);
        let mut cookies = self
            .cookies
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cookies.retain(|cookie| {
            !cookie_domain_matches(&location.host, &cookie.domain, cookie.host_only)
        });
    }
}

pub(crate) fn source_namespace(source_url: &str) -> String {
    format!("source:{}", source_url.trim())
}

pub(crate) fn book_namespace(source_url: &str, book_url: &str) -> String {
    format!("book:{}:{}", source_url.trim(), book_url.trim())
}

pub(crate) fn chapter_namespace(source_url: &str, chapter_url: &str) -> String {
    format!("chapter:{}:{}", source_url.trim(), chapter_url.trim())
}

pub(crate) type SharedVariableStore = Arc<dyn VariableStore>;
pub(crate) type SharedCacheStore = Arc<dyn CacheStore>;
pub(crate) type SharedCookieStore = Arc<dyn CookieStore>;
