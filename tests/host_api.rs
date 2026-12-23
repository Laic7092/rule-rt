use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rule_rt::{
    BrowserBroker, BrowserHandshakeQueue, BrowserRequest, BrowserResponse, Config, CookieStore,
    Engine, EngineEvent, Error, EventSink, HostBridge, HttpRequest, HttpResponse, HttpTransport,
    MemoryCookieStore, MemoryVariableStore, Result,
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
    fn send(&self, request: HttpRequest) -> Result<HttpResponse> {
        self.requests.lock().unwrap().push(request.clone());
        Ok(HttpResponse {
            status: 200,
            final_url: request.url,
            headers: HashMap::from([(
                "content-type".to_string(),
                "text/html; charset=utf-8".to_string(),
            )]),
            body: br#"<html><body><div class="book"><a class="name" href="/book/1">Book</a></div></body></html>"#.to_vec(),
        })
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

#[test]
fn queue_broker_completes_webview_asynchronously_with_request_id_and_cookies() {
    let queue = Arc::new(BrowserHandshakeQueue::new());
    let cookies = Arc::new(MemoryCookieStore::new());
    let sink = RecordingSink::default();
    let host = HostBridge::new()
        .with_browser_queue(queue.clone())
        .with_cookie_store(cookies.clone())
        .with_event_sink(Arc::new(sink.clone()));
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let source = engine.compile_json(&webview_source()).unwrap();

    let search = std::thread::spawn(move || source.search("query", 1));
    let pending = queue
        .next_request_timeout(Duration::from_secs(1))
        .expect("browser request should reach the host queue");
    assert!(pending.request_id.starts_with("browser-"));
    assert_eq!(pending.request.url, "http://async.example/webpage");
    assert_eq!(pending.request.script.as_deref(), Some("document.title"));
    assert!(!pending.request.wait_for_user);

    let response = BrowserResponse {
        final_url: "http://async.example/webpage?done=1".to_string(),
        html: r#"<html><body><div class="book"><a class="name" href="/book/1">Async Book</a></div></body></html>"#.to_string(),
        status: 200,
        headers: HashMap::from([("content-type".to_string(), "text/html".to_string())]),
        cookies: vec!["sid=async-cookie".to_string()],
    };
    assert!(queue.complete(&pending.request_id, Ok(response)));

    let books = search.join().unwrap().unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, "Async Book");
    assert_eq!(
        cookies.cookie_header("http://async.example/"),
        "sid=async-cookie"
    );
    assert!(!queue.is_active(&pending.request_id));

    let events = sink.events.lock().unwrap().clone();
    let started_id = events.iter().find_map(|event| match event {
        EngineEvent::BrowserStarted { request_id, .. } => request_id.clone(),
        _ => None,
    });
    let finished_id = events.iter().find_map(|event| match event {
        EngineEvent::BrowserFinished { request_id, .. } => request_id.clone(),
        _ => None,
    });
    assert_eq!(started_id.as_deref(), Some(pending.request_id.as_str()));
    assert_eq!(finished_id.as_deref(), Some(pending.request_id.as_str()));
}

#[test]
fn queue_broker_cancellation_cancels_pending_request_promptly() {
    let queue = Arc::new(BrowserHandshakeQueue::new());
    let engine = Engine::new(
        Config::default().with_host(HostBridge::new().with_browser_queue(queue.clone())),
    )
    .unwrap();
    let source = engine.compile_json(&webview_source()).unwrap();
    let token = source.cancellation();
    let search = std::thread::spawn(move || source.search("query", 1));
    let pending = queue
        .next_request_timeout(Duration::from_secs(1))
        .expect("browser request should reach queue");
    let started = Instant::now();
    token.cancel();
    let error = search.join().unwrap().unwrap_err();
    assert!(matches!(error, Error::Cancelled), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(!queue.is_active(&pending.request_id));
}

#[test]
fn queue_broker_is_a_browser_broker_and_supports_verification_hook() {
    fn assert_broker<T: BrowserBroker>() {}
    assert_broker::<BrowserHandshakeQueue>();
    let queue = BrowserHandshakeQueue::new();
    let request = rule_rt::BrowserHandshakeRequest {
        request_id: "custom-1".to_string(),
        request: BrowserRequest {
            url: "http://example.test".to_string(),
            ..Default::default()
        },
    };
    queue.submit(request).unwrap();
    let popped = queue.next_request().unwrap();
    assert_eq!(popped.request_id, "custom-1");
    queue.complete("custom-1", Err(Error::Cancelled));
    assert!(matches!(queue.poll("custom-1"), Err(Error::Cancelled)));
    assert!(!queue.complete("custom-1", Ok(BrowserResponse::default())));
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
    // Regression guard: a configured broker must be required just like a sync browser.
    let engine = Engine::new(Config::default()).unwrap();
    let source = engine.compile_json(&webview_source()).unwrap();
    let error = source.search("query", 1).unwrap_err();
    assert!(matches!(error, Error::UnsupportedRule { .. }));
}

#[test]
fn queue_reports_pending_and_cancel_cleans_pending_requests() {
    let queue = BrowserHandshakeQueue::new();
    queue
        .submit(rule_rt::BrowserHandshakeRequest {
            request_id: "cancel-me".to_string(),
            request: BrowserRequest::default(),
        })
        .unwrap();
    assert!(queue.is_active("cancel-me"));
    assert!(queue.cancel("cancel-me"));
    assert!(!queue.is_active("cancel-me"));
    assert!(queue.next_request().is_none());
}
