mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::thread;

use common::Request as Captured;
use rule_rt::{
    BookSource, BrowserCapability, BrowserRequest, BrowserResponse, Config, Engine, HostBridge,
    HttpRequest, HttpResponse, HttpTransport, MemoryCookieStore, MemoryVariableStore, Result,
    VariableStore,
};
use serde_json::json;

fn serve(
    captured: Arc<Mutex<Vec<Captured>>>,
    response_body: &'static str,
) -> (u16, thread::JoinHandle<()>) {
    common::serve(move |request| {
        captured.lock().unwrap().push(request.clone());
        if request.path.starts_with("/redirect-cookie") {
            return common::Response::redirect("/after-cookie")
                .header("Set-Cookie", "sid=from-redirect; Path=/");
        }
        common::Response::text(response_body.replace("{path}", &request.path))
    })
}

#[test]
fn redirect_set_cookie_is_captured_into_host_cookie_store() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured.clone(), "final:{path}");
    let cookies = Arc::new(MemoryCookieStore::new());
    let host = HostBridge::new()
        .with_cookie_store(cookies.clone())
        .with_variable_store(Arc::new(MemoryVariableStore::new()));
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let source = engine
        .compile_json(&format!(
            r#"{{"bookSourceName":"redirect-cookie","bookSourceUrl":"http://127.0.0.1:{port}","searchUrl":"/redirect-cookie","ruleSearch":{{"bookList":"div.book","name":"@js:'ok'","bookUrl":"@js:'/b'"}}}}"#
        ))
        .unwrap();
    let bytes = source.fetch_bytes("/redirect-cookie").unwrap();
    assert_eq!(
        String::from_utf8(bytes.body).unwrap(),
        "final:/after-cookie"
    );
    let requests = captured.lock().unwrap();
    let second = requests
        .iter()
        .find(|request| request.path == "/after-cookie")
        .expect("redirect target requested");
    assert_eq!(
        second.headers.get("cookie").map(String::as_str),
        Some("sid=from-redirect")
    );
}

struct RecordingTransport {
    requests: Arc<Mutex<Vec<HttpRequest>>>,
    response: String,
}

impl HttpTransport for RecordingTransport {
    #[allow(clippy::redundant_closure_call)]
    fn send(&self, request: HttpRequest, done: rule_rt::HttpCompletion) {
        done((|| -> Result<HttpResponse> {
            self.requests.lock().unwrap().push(request.clone());
            let body = if request.url.ends_with("/search") {
                "<html><body><div class=\"book\"><a class=\"name\">book</a></div></body></html>"
                    .to_string()
            } else {
                self.response.clone()
            };
            Ok(HttpResponse {
                status: 200,
                final_url: request.url,
                headers: HashMap::from([(
                    "content-type".to_string(),
                    "text/plain; charset=utf-8".to_string(),
                )]),
                body: body.into_bytes(),
            })
        })());
    }
}

struct RecordingBrowser {
    calls: Arc<Mutex<Vec<BrowserRequest>>>,
}

impl BrowserCapability for RecordingBrowser {
    #[allow(clippy::redundant_closure_call)]
    fn render(&self, request: BrowserRequest, done: rule_rt::BrowserCompletion) {
        done((|| -> Result<BrowserResponse> {
            self.calls.lock().unwrap().push(request.clone());
            Ok(BrowserResponse {
                final_url: request.url,
                html: "rendered".to_string(),
                status: 200,
                headers: HashMap::new(),
                cookies: Vec::new(),
            })
        })());
    }
}

#[test]
fn js_http_uses_engine_fetch_semantics_and_operation_vars() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let transport = Arc::new(RecordingTransport {
        requests: requests.clone(),
        response: "login-page".to_string(),
    });
    let browser_calls = Arc::new(Mutex::new(Vec::new()));
    let host = HostBridge::new()
        .with_transport(transport)
        .with_browser(Arc::new(RecordingBrowser {
            calls: browser_calls.clone(),
        }));
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let raw = json!({
        "bookSourceName": "js-http-parity",
        "bookSourceUrl": "http://example.test",
        "loginCheckJs": "if (result.body() === 'login-page') { result = new StrResponse('rewritten', result.url(), 200, {}); }",
        "searchUrl": "/search",
        "ruleSearch": {
            "bookList": "div.book",
            "name": "@js: java.ajax('/api,{\"js\":\"`/api?k=${key}&p=${page}`\"}').replace('login-page','rewritten')",
            "bookUrl": "@js: java.ajax('/api,{\"bodyJs\":\"`${result}:${key}:${page}`\"}')",
            "author": "@js: java.ajax('/render,{\"webView\":true}')"
        }
    })
    .to_string();
    let source = engine.compile_json(&raw).unwrap();
    let books = source.search("abc", 1).unwrap();
    assert_eq!(books[0].name, "rewritten");
    assert_eq!(books[0].book_url, "login-page:abc:1");
    assert_eq!(books[0].author, "rendered");
    let requests = requests.lock().unwrap();
    assert!(requests
        .iter()
        .any(|request| request.url == "http://example.test/api?k=abc&p=1"));
    assert_eq!(browser_calls.lock().unwrap().len(), 1);
}

#[test]
fn js_session_does_not_leak_user_globals_or_override_reserved_names() {
    let transport = Arc::new(RecordingTransport {
        requests: Arc::new(Mutex::new(Vec::new())),
        response: "<html><body><div class=\"book\"><a class=\"name\">book</a></div></body></html>"
            .to_string(),
    });
    let variables = Arc::new(MemoryVariableStore::new());
    variables.set("source:http://example.test", "url", "clobbered");
    let host = HostBridge::new()
        .with_transport(transport)
        .with_variable_store(variables);
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let raw = json!({
        "bookSourceName": "session-isolation",
        "bookSourceUrl": "http://example.test",
        "searchUrl": "/search",
        "ruleSearch": {
            "bookList": "div.book",
            "name": "@js: globalThis.__leak = (globalThis.__leak || 0) + 1; String(globalThis.__leak)",
            "author": "@js: globalThis.__leak = (globalThis.__leak || 0) + 1; String(globalThis.__leak)",
            "bookUrl": "@js: String(url) === 'clobbered' ? 'bad' : '/b/1'"
        }
    })
    .to_string();
    let source = engine.compile_json(&raw).unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books[0].name, "1");
    assert_eq!(books[0].author, "1");
    assert_eq!(books[0].book_url, "http://example.test/b/1");
}

#[test]
fn zero_page_caps_are_clamped_to_one_page() {
    let transport = Arc::new(RecordingTransport {
        requests: Arc::new(Mutex::new(Vec::new())),
        response: "<html><body><a href=\"/c1\">One</a><a href=\"/c2\">Two</a></body></html>"
            .to_string(),
    });
    let host = HostBridge::new().with_transport(transport);
    let engine = Engine::new(Config::default().with_host(host).with_page_caps(0, 0)).unwrap();
    let raw = json!({
        "bookSourceName": "zero-caps",
        "bookSourceUrl": "http://example.test",
        "ruleToc": {"chapterList": "a", "chapterName": "text", "chapterUrl": "@href"},
        "ruleContent": {"content": "body@text"}
    })
    .to_string();
    let source = engine.compile_json(&raw).unwrap();
    let book: BookSource = serde_json::from_str(&raw).unwrap();
    let toc = source
        .toc(&rule_rt::Book {
            book_url: book.book_source_url,
            toc_url: "/toc".to_string(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(toc.len(), 2);
}
