use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rule_rt::{
    Book, BrowserCapability, BrowserRequest, BrowserResponse, CacheStore, Chapter, Config,
    CookieStore, Engine, EngineEvent, EventSink, HostBridge, HttpRequest, HttpResponse,
    HttpTransport, MemoryCacheStore, MemoryCookieStore, MemoryVariableStore, Result,
};
use serde_json::json;

#[derive(Clone)]
struct StaticTransport {
    requests: Arc<Mutex<Vec<HttpRequest>>>,
    headers: HashMap<String, String>,
}

impl StaticTransport {
    fn new(set_cookie: bool) -> Self {
        let mut headers = HashMap::new();
        headers.insert(
            "content-type".to_string(),
            "text/html; charset=utf-8".to_string(),
        );
        if set_cookie {
            headers.insert("set-cookie".to_string(), "sid=abc; Path=/".to_string());
        }
        Self {
            requests: Arc::new(Mutex::new(Vec::new())),
            headers,
        }
    }

    fn requests(&self) -> Vec<HttpRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl HttpTransport for StaticTransport {
    #[allow(clippy::redundant_closure_call)]
    fn send(&self, request: HttpRequest, done: rule_rt::HttpCompletion) {
        done((|| -> Result<HttpResponse> {
            self.requests.lock().unwrap().push(request.clone());
            Ok(HttpResponse {
            status: 200,
            final_url: request.url,
            headers: self.headers.clone(),
            body: br#"<html><body><div class="book"><a class="name" href="/book/1">Book</a></div></body></html>"#.to_vec(),
        })
        })());
    }
}

fn search_source(url: &str, name_rule: &str) -> String {
    json!({
        "bookSourceName": "persist-test",
        "bookSourceUrl": url,
        "searchUrl": "/search?q={{key}}",
        "ruleSearch": {
            "bookList": "div.book",
            "name": name_rule,
            "bookUrl": "a.name@href"
        }
    })
    .to_string()
}

#[test]
fn injected_variable_and_cache_stores_persist_across_compiled_sources() {
    let variables = Arc::new(MemoryVariableStore::new());
    let cache = Arc::new(MemoryCacheStore::new(64));
    let transport = Arc::new(StaticTransport::new(false));
    let host = HostBridge::new()
        .with_transport(transport)
        .with_variable_store(variables.clone())
        .with_cache_store(cache.clone());
    let engine = Engine::new(Config::default().with_host(host)).unwrap();

    let first = engine
        .compile_json(&search_source(
            "http://persist.example",
            "@js:source.setVariable('persist'); source.put('pk','pv'); cache.put('ck','cv'); 'First'",
        ))
        .unwrap();
    assert_eq!(first.search("query", 1).unwrap()[0].name, "First");

    let snapshot = variables.snapshot();
    let ns = "source:http://persist.example".to_string();
    assert_eq!(
        snapshot.get(&(ns.clone(), "__source_variable".to_string())),
        Some(&"persist".to_string())
    );
    assert_eq!(
        snapshot.get(&(ns.clone(), "__source_kv:pk".to_string())),
        Some(&"pv".to_string())
    );
    assert_eq!(cache.get(&ns, "ck").as_deref(), Some("cv"));

    let second = engine
        .compile_json(&search_source(
            "http://persist.example",
            "@js:source.getVariable() + '|' + source.get('pk') + '|' + cache.get('ck')",
        ))
        .unwrap();
    assert_eq!(second.search("query", 1).unwrap()[0].name, "persist|pv|cv");

    second.cache_set("host-ttl", "expiring", Some(Duration::from_millis(25)));
    assert_eq!(second.cache_get("host-ttl").as_deref(), Some("expiring"));
    std::thread::sleep(Duration::from_millis(40));
    assert_eq!(second.cache_get("host-ttl"), None);
    second.cache_set("removable", "v", None);
    assert!(second.cache_remove("removable"));
    assert!(!second.cache_remove("removable"));
}

#[test]
fn memory_cache_supports_ttl_lru_eviction_and_clear() {
    let ttl_cache = MemoryCacheStore::new(16).with_default_ttl(Duration::from_millis(25));
    ttl_cache.set("ns", "default-ttl", "v", None);
    ttl_cache.set("ns", "explicit-ttl", "v", Some(Duration::from_millis(25)));
    assert_eq!(ttl_cache.get("ns", "default-ttl").as_deref(), Some("v"));
    assert_eq!(ttl_cache.get("ns", "explicit-ttl").as_deref(), Some("v"));
    std::thread::sleep(Duration::from_millis(45));
    assert_eq!(ttl_cache.get("ns", "default-ttl"), None);
    assert_eq!(ttl_cache.get("ns", "explicit-ttl"), None);

    let lru = MemoryCacheStore::new(2);
    lru.set("ns", "a", "1", None);
    lru.set("ns", "b", "2", None);
    assert_eq!(lru.get("ns", "a").as_deref(), Some("1"));
    lru.set("ns", "c", "3", None);
    assert_eq!(lru.get("ns", "b"), None);
    assert_eq!(lru.get("ns", "a").as_deref(), Some("1"));
    assert_eq!(lru.get("ns", "c").as_deref(), Some("3"));
    assert_eq!(lru.len(), 2);
    lru.clear("ns");
    assert!(lru.is_empty());
}

#[test]
fn cookie_store_persists_response_cookies_and_injects_them_next_request() {
    let cookies = Arc::new(MemoryCookieStore::new());
    let transport = Arc::new(StaticTransport::new(true));
    let host = HostBridge::new()
        .with_transport(transport.clone())
        .with_cookie_store(cookies.clone());
    let engine = Engine::new(Config::default().with_host(host)).unwrap();

    let source = engine
        .compile_json(&search_source(
            "http://cookie.example",
            "@js:cookie.setCookie('http://cookie.example/', 'theme=dark'); cookie.getCookie('http://cookie.example/')",
        ))
        .unwrap();
    let books = source.search("query", 1).unwrap();
    assert_eq!(books[0].name, "sid=abc; theme=dark");
    assert_eq!(
        cookies.cookie_header("http://cookie.example/"),
        "sid=abc; theme=dark"
    );

    let requests = transport.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].headers.get("Cookie").map(String::as_str), None);

    source.search("second", 2).unwrap();
    let requests = transport.requests();
    assert_eq!(requests.len(), 2);
    let cookie_header = requests[1]
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("cookie"))
        .map(|(_, value)| value.as_str());
    assert_eq!(cookie_header, Some("sid=abc; theme=dark"));

    // Another compiled source sharing the same cookie store sees the session.
    let second_source = engine
        .compile_json(&search_source(
            "http://cookie.example",
            "@js:cookie.getCookie('http://cookie.example/')",
        ))
        .unwrap();
    assert_eq!(
        second_source.search("third", 3).unwrap()[0].name,
        "sid=abc; theme=dark"
    );
}

#[derive(Clone)]
struct RecordingSink {
    events: Arc<Mutex<Vec<EngineEvent>>>,
}

impl RecordingSink {
    fn new() -> Self {
        Self {
            events: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn take(&self) -> Vec<EngineEvent> {
        self.events.lock().unwrap().clone()
    }
}

impl EventSink for RecordingSink {
    fn emit(&self, event: EngineEvent) {
        self.events.lock().unwrap().push(event);
    }
}

#[derive(Clone)]
struct EventBrowser;

impl BrowserCapability for EventBrowser {
    #[allow(clippy::redundant_closure_call)]
    fn render(&self, request: BrowserRequest, done: rule_rt::BrowserCompletion) {
        done((|| -> Result<BrowserResponse> {
            Ok(BrowserResponse {
            final_url: request.url,
            html: r#"<html><body><div class="book"><a class="name" href="/book/1">Web Book</a></div></body></html>"#.to_string(),
            status: 200,
            headers: HashMap::from([("content-type".to_string(), "text/html".to_string())]),
            cookies: Vec::new(),
        })
        })());
    }
    #[allow(clippy::redundant_closure_call)]
    fn verification_code(&self, _image_url: &str, done: rule_rt::VerificationCompletion) {
        done((|| -> Result<String> { Ok("1234".to_string()) })());
    }
}

#[test]
fn event_sink_receives_http_browser_js_verification_progress_and_warning_events() {
    let sink = RecordingSink::new();
    let transport = Arc::new(StaticTransport::new(false));
    let host = HostBridge::new()
        .with_transport(transport)
        .with_browser(Arc::new(EventBrowser))
        .with_event_sink(Arc::new(sink.clone()));
    let engine = Engine::new(Config::default().with_host(host)).unwrap();

    let raw = json!({
        "bookSourceName": "events-test",
        "bookSourceUrl": "http://event.example",
        "searchUrl": "/webpage,{\"webView\":true,\"webJs\":\"document.title\"}",
        "ruleSearch": {
            "bookList": "div.book",
            "name": "@js:java.log('hello-event'); 'Web Book'",
            "author": "@js:java.getVerificationCode('http://event.example/code.png')",
            "bookUrl": "a.name@href"
        }
    })
    .to_string();
    let source = engine.compile_json(&raw).unwrap();
    let books = source.search("query", 1).unwrap();
    assert_eq!(books[0].name, "Web Book");
    assert_eq!(books[0].author, "1234");

    // A normal HTTP source emits request start/finish events.
    let http_source = engine
        .compile_json(&search_source(
            "http://event.example",
            "@js:java.log('http-event'); 'HTTP Book'",
        ))
        .unwrap();
    assert_eq!(http_source.search("query", 1).unwrap()[0].name, "HTTP Book");

    // Review parse warnings are emitted structurally.
    let review_source = engine
        .compile_json(
            &json!({
                "bookSourceName": "event-review",
                "bookSourceUrl": "http://event.example",
                "ruleReview": {
                    "summaryListRule": "@js:missingReviewFunction()",
                    "summaryParagraphIndexRule": "index"
                }
            })
            .to_string(),
        )
        .unwrap();
    let summary = review_source
        .review_summary_from_body(
            "{}",
            "http://event.example/chapter/1",
            &Book {
                name: "Book".to_string(),
                book_url: "http://event.example/book".to_string(),
                ..Default::default()
            },
            &Chapter {
                title: "Chapter".to_string(),
                url: "http://event.example/chapter/1".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(!summary.warnings.is_empty());

    let events = sink.take();
    assert!(events.iter().any(|event| matches!(
        event,
        EngineEvent::BrowserStarted {
            url,
            wait_for_user: false,
            has_script: true,
            ..
        } if url == "http://event.example/webpage"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        EngineEvent::BrowserFinished {
            url,
            status: Some(200),
            error: None,
            ..
        } if url == "http://event.example/webpage"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        EngineEvent::VerificationCodeRequested { image_url, .. }
            if image_url == "http://event.example/code.png"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        EngineEvent::JsLog { message, .. } if message == "hello-event"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        EngineEvent::JsLog { message, .. } if message == "http-event"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        EngineEvent::Progress {
            operation,
            page: Some(1),
            ..
        } if operation == "search"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        EngineEvent::HttpStarted { method, url, .. }
            if method == "GET" && url.starts_with("http://event.example/search?q=query")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        EngineEvent::HttpFinished {
            status: Some(200),
            error: None,
            ..
        }
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        EngineEvent::Warning {
            operation,
            message,
            ..
        } if operation == "review_summary" && message.contains("missingReviewFunction")
    )));

    // Events are serializable structured data.
    let json = serde_json::to_value(&events[0]).unwrap();
    assert!(json.get("type").is_some());
}

#[test]
fn source_header_proxy_is_internal_and_conflicting_proxy_options_fail() {
    let transport = Arc::new(StaticTransport::new(false));
    let host = HostBridge::new().with_transport(transport.clone());
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let mut raw: serde_json::Value =
        serde_json::from_str(&search_source("http://proxy-header.example", "a@text")).unwrap();
    raw["header"] = json!(serde_json::to_string(&json!({
        " Proxy\t": " http://127.0.0.1:8080 ",
        "PROXY": "http://127.0.0.1:8080",
        "X-Keep": "yes"
    }))
    .unwrap());
    let source = engine.compile_json(&raw.to_string()).unwrap();
    assert_eq!(source.search("q", 1).unwrap().len(), 1);
    let requests = transport.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0]
        .headers
        .keys()
        .all(|name| !name.trim().eq_ignore_ascii_case("proxy")));
    assert_eq!(
        requests[0].headers.get("X-Keep").map(String::as_str),
        Some("yes")
    );

    raw["header"] = json!(serde_json::to_string(&json!({
        " Proxy\t": "http://127.0.0.1:8080",
        "PROXY": "http://127.0.0.1:8081"
    }))
    .unwrap());
    let error = engine
        .compile_json(&raw.to_string())
        .err()
        .expect("conflicting proxy options should fail");
    assert!(
        error.to_string().contains("Conflicting proxy options"),
        "{error}"
    );
}

#[test]
fn cookie_store_enforces_domain_path_and_secure_scope() {
    let store = MemoryCookieStore::new();
    store.set_cookie("https://example.com/app/page", "sid=1; Path=/; Secure");
    store.set_cookie("https://example.com/app/page", "theme=dark; Path=/app");
    store.set_cookie(
        "https://sub.example.com/",
        "shared=yes; Domain=.example.com; Path=/",
    );
    // A cookie whose domain does not cover the request URL is rejected.
    store.set_cookie("https://evil.com/", "forged=1; Domain=.example.com; Path=/");

    assert_eq!(
        store.cookie_header("https://example.com/app/page"),
        "theme=dark; shared=yes; sid=1"
    );
    assert_eq!(
        store.cookie_header("https://sub.example.com/app/other"),
        "shared=yes"
    );
    assert_eq!(
        store.cookie_header("https://example.com/other"),
        "shared=yes; sid=1"
    );
    assert_eq!(
        store.cookie_header("http://example.com/app/page"),
        "theme=dark; shared=yes"
    );
    assert_eq!(
        store.cookie_header("https://other.example.com/"),
        "shared=yes"
    );
    assert!(!store.cookie_header("https://evil.com/").contains("forged="));

    // Replacing the same name/domain/path updates the value.
    store.set_cookie("https://example.com/app/page", "theme=light; Path=/app");
    assert!(store
        .cookie_header("https://example.com/app/page")
        .starts_with("theme=light;"));
    // Max-Age=0 removes it.
    store.set_cookie(
        "https://example.com/app/page",
        "theme=; Max-Age=0; Path=/app",
    );
    assert!(!store
        .cookie_header("https://example.com/app/page")
        .contains("theme="));
    // Clearing removes cookies matching the URL host.
    store.clear_cookies("https://example.com/");
    assert_eq!(store.cookie_header("https://example.com/app/page"), "");
}
