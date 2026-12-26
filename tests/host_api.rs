use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rule_rt::{
    BrowserCapability, BrowserCompletion, BrowserRequest, BrowserResponse, Config, CookieStore,
    Engine, EngineEvent, Error, EventSink, HostBridge, HttpCompletion, HttpRequest, HttpResponse,
    HttpTransport, MemoryCookieStore, MemoryVariableStore, VerificationCompletion,
};
use serde_json::json;

#[derive(Clone)]
struct HtmlTransport {
    requests: Arc<Mutex<Vec<HttpRequest>>>,
}

impl HtmlTransport {
    fn new() -> Self {
        Self {
            requests: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl HttpTransport for HtmlTransport {
    #[allow(clippy::redundant_closure_call)]
    fn send(&self, request: HttpRequest, done: HttpCompletion) {
        self.requests.lock().unwrap().push(request.clone());
        done(Ok(HttpResponse {
            status: 200,
            final_url: request.url,
            headers: HashMap::from([(
                "content-type".to_string(),
                "text/html; charset=utf-8".to_string(),
            )]),
            body: br#"<html><body><div class="book"><a class="name" href="/book/1">Book</a></div></body></html>"#.to_vec(),
        }));
    }
}

#[derive(Clone, Default)]
struct RecordingSink {
    events: Arc<Mutex<Vec<EngineEvent>>>,
}

impl EventSink for RecordingSink {
    fn emit(&self, event: EngineEvent) {
        self.events.lock().unwrap().push(event);
    }
}

fn webview_source() -> String {
    json!({
        "bookSourceName": "async-browser",
        "bookSourceUrl": "http://async.example",
        "searchUrl": "/webpage,{\"webView\":true,\"webJs\":\"document.title\"}",
        "ruleSearch": {
            "bookList": "div.book",
            "name": "a.name@text",
            "bookUrl": "a.name@href"
        }
    })
    .to_string()
}

type PendingBrowser = Arc<Mutex<Option<(BrowserRequest, BrowserCompletion)>>>;

struct AsyncBrowser {
    pending: PendingBrowser,
    verify_calls: Arc<Mutex<Vec<String>>>,
}

impl AsyncBrowser {
    fn new() -> (Self, PendingBrowser) {
        let pending = Arc::new(Mutex::new(None));
        (
            Self {
                pending: pending.clone(),
                verify_calls: Arc::new(Mutex::new(Vec::new())),
            },
            pending,
        )
    }
}

impl BrowserCapability for AsyncBrowser {
    #[allow(clippy::redundant_closure_call)]
    fn render(&self, request: BrowserRequest, done: BrowserCompletion) {
        *self.pending.lock().unwrap() = Some((request, done));
    }
    fn verification_code(&self, image_url: &str, done: VerificationCompletion) {
        self.verify_calls
            .lock()
            .unwrap()
            .push(image_url.to_string());
        done(Ok("1234".to_string()));
    }
}

fn wait_for_pending(pending: &PendingBrowser) -> (BrowserRequest, BrowserCompletion) {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(entry) = pending.lock().unwrap().take() {
            return entry;
        }
        assert!(Instant::now() < deadline, "browser request did not arrive");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn async_browser_capability_completes_webview_with_cookies_and_events() {
    let (browser, pending) = AsyncBrowser::new();
    let cookies = Arc::new(MemoryCookieStore::new());
    let sink = RecordingSink::default();
    let host = HostBridge::new()
        .with_browser(Arc::new(browser))
        .with_cookie_store(cookies.clone())
        .with_event_sink(Arc::new(sink.clone()));
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let source = engine.compile_json(&webview_source()).unwrap();

    let search = std::thread::spawn(move || source.search("query", 1));
    let (request, done) = wait_for_pending(&pending);
    assert_eq!(request.url, "http://async.example/webpage");
    assert_eq!(request.script.as_deref(), Some("document.title"));
    assert!(!request.wait_for_user);
    done(Ok(BrowserResponse {
        final_url: "http://async.example/webpage?done=1".to_string(),
        html: r#"<html><body><div class="book"><a class="name" href="/book/1">Async Book</a></div></body></html>"#.to_string(),
        status: 200,
        headers: HashMap::from([("content-type".to_string(), "text/html".to_string())]),
        cookies: vec!["sid=async-cookie".to_string()],
    }));

    let books = search.join().unwrap().unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, "Async Book");
    assert_eq!(
        cookies.cookie_header("http://async.example/"),
        "sid=async-cookie"
    );

    let events = sink.events.lock().unwrap().clone();
    assert!(events
        .iter()
        .any(|event| matches!(event, EngineEvent::BrowserStarted { url, .. } if url == "http://async.example/webpage")));
    assert!(events
        .iter()
        .any(|event| matches!(event, EngineEvent::BrowserFinished { url, .. } if url == "http://async.example/webpage")));
}

#[test]
fn async_browser_cancellation_returns_promptly_without_host_completion() {
    let (browser, pending) = AsyncBrowser::new();
    let engine =
        Engine::new(Config::default().with_host(HostBridge::new().with_browser(Arc::new(browser))))
            .unwrap();
    let source = engine.compile_json(&webview_source()).unwrap();
    let token = source.cancellation();
    let search = std::thread::spawn(move || source.search("query", 1));
    let _pending_request = wait_for_pending(&pending);
    let started = Instant::now();
    token.cancel();
    let error = search.join().unwrap().unwrap_err();
    assert!(matches!(error, Error::Cancelled), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn public_source_variable_book_chapter_and_cookie_apis_share_store_with_js_rules() {
    let variables = Arc::new(MemoryVariableStore::new());
    let cookies = Arc::new(MemoryCookieStore::new());
    let transport = Arc::new(HtmlTransport::new());
    let host = HostBridge::new()
        .with_transport(transport)
        .with_variable_store(variables)
        .with_cookie_store(cookies);
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let source = engine
        .compile_json(
            &json!({
                "bookSourceName": "public-api",
                "bookSourceUrl": "http://api.example",
                "searchUrl": "/search?q={{key}}",
                "ruleSearch": {
                    "bookList": "div.book",
                    "name": "@js:source.getVariable() + '|' + source.get('sk') + '|' + cookie.getCookie('http://api.example/')",
                    "bookUrl": "a.name@href"
                }
            })
            .to_string(),
        )
        .unwrap();

    source.set_source_variable("source-value");
    assert_eq!(source.source_variable().as_deref(), Some("source-value"));
    source.source_put("sk", "source-kv");
    assert_eq!(source.source_get("sk").as_deref(), Some("source-kv"));

    source.set_book_variable("http://api.example/book/1", "bk", "book-value");
    assert_eq!(
        source
            .book_variable("http://api.example/book/1", "bk")
            .as_deref(),
        Some("book-value")
    );
    source.set_chapter_variable("http://api.example/ch/1", "ck", "chapter-value");
    assert_eq!(
        source
            .chapter_variable("http://api.example/ch/1", "ck")
            .as_deref(),
        Some("chapter-value")
    );
    assert!(source.remove_book_variable("http://api.example/book/1", "bk"));
    assert!(!source.remove_book_variable("http://api.example/book/1", "bk"));
    assert!(source.remove_chapter_variable("http://api.example/ch/1", "ck"));

    assert!(source.set_cookie("http://api.example/", "sid=api-cookie"));
    assert_eq!(
        source.cookie_header("http://api.example/"),
        "sid=api-cookie"
    );
    let books = source.search("query", 1).unwrap();
    assert_eq!(books[0].name, "source-value|source-kv|sid=api-cookie");

    assert!(source.clear_cookies("http://api.example/"));
    assert_eq!(source.cookie_header("http://api.example/"), "");

    source.source_put("sk", "next");
    assert!(source.source_remove("sk"));
    assert_eq!(source.source_get("sk"), None);
}

#[test]
fn rss_source_exposes_variables_and_cookies_publicly() {
    let variables = Arc::new(MemoryVariableStore::new());
    let cookies = Arc::new(MemoryCookieStore::new());
    let host = HostBridge::new()
        .with_variable_store(variables)
        .with_cookie_store(cookies);
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let source = engine
        .compile_rss_json(
            r#"{"sourceName":"rss","sourceUrl":"http://rss.example","ruleArticles":"item"}"#,
        )
        .unwrap();
    source.set_source_variable("rss-variable");
    assert_eq!(source.source_variable().as_deref(), Some("rss-variable"));
    source.source_put("k", "v");
    assert_eq!(source.source_get("k").as_deref(), Some("v"));
    assert!(source.set_cookie("http://rss.example/", "rss=1"));
    assert_eq!(source.cookie_header("http://rss.example/"), "rss=1");
    assert!(source.clear_cookies("http://rss.example/"));
    assert_eq!(source.cookie_header("http://rss.example/"), "");
}

#[test]
fn default_transport_browser_open_without_capability_still_fails_explicitly() {
    let engine = Engine::new(Config::default()).unwrap();
    let source = engine.compile_json(&webview_source()).unwrap();
    let error = source.search("query", 1).unwrap_err();
    assert!(matches!(error, Error::UnsupportedRule { .. }));
}
