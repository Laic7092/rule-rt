use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rule_rt::{
    CancelToken, Config, Engine, Error, HostBridge, HttpRequest, HttpResponse, HttpTransport,
    Result, TaskScope,
};

struct MockTransport {
    calls: AtomicUsize,
    requests: Mutex<Vec<HttpRequest>>,
}

impl MockTransport {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            requests: Mutex::new(Vec::new()),
        })
    }
}

impl HttpTransport for MockTransport {
    #[allow(clippy::redundant_closure_call)]
    fn send(&self, request: HttpRequest, done: rule_rt::HttpCompletion) {
        done((|| -> Result<HttpResponse> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.requests.lock().unwrap().push(request.clone());
            if let Some(cancel) = &request.cancel {
                cancel.check()?;
            }
            let body = r#"<a href="/b/1">Book One</a>"#;
            Ok(HttpResponse {
                status: 200,
                final_url: request.url.clone(),
                headers: [("content-type".to_string(), "text/html".to_string())]
                    .into_iter()
                    .collect(),
                body: body.as_bytes().to_vec(),
            })
        })());
    }
}

struct BlockingTransport {
    seen_cancel: Arc<AtomicUsize>,
    max_wait: Duration,
}

impl HttpTransport for BlockingTransport {
    #[allow(clippy::redundant_closure_call)]
    fn send(&self, request: HttpRequest, done: rule_rt::HttpCompletion) {
        done((|| -> Result<HttpResponse> {
            let Some(cancel) = request.cancel.clone() else {
                return Err(Error::Http("missing cancel token".to_string()));
            };
            self.seen_cancel.fetch_add(1, Ordering::SeqCst);
            let deadline = Instant::now() + self.max_wait;
            while Instant::now() < deadline {
                cancel.check()?;
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(HttpResponse {
                status: 200,
                final_url: request.url,
                headers: Default::default(),
                body: b"<html></html>".to_vec(),
            })
        })());
    }
}

fn source_json(url: &str, concurrent_rate: Option<&str>, explore_js: Option<&str>) -> String {
    let rate = concurrent_rate
        .map(|rate| format!(r#","concurrentRate":"{rate}""#))
        .unwrap_or_default();
    let explore = explore_js
        .map(|script| format!(r#","exploreUrl":"@js:{script}""#))
        .unwrap_or_default();
    format!(
        r#"{{
            "bookSourceName": "cancel-test",
            "bookSourceUrl": "{url}"{rate},
            "searchUrl": "/search?q={{{{key}}}}",
            "ruleSearch": {{
                "bookList": "@css:a",
                "name": "text",
                "bookUrl": "href"
            }}{explore}
        }}"#
    )
}

fn search_source(
    url: &str,
    concurrent_rate: Option<&str>,
    transport: Arc<dyn HttpTransport>,
) -> rule_rt::CompiledSource {
    let engine =
        Engine::new(Config::default().with_host(HostBridge::new().with_transport(transport)))
            .unwrap();
    engine
        .compile_json(&source_json(url, concurrent_rate, None))
        .unwrap()
}

#[test]
fn cancel_tokens_propagate_to_children_and_sleep_wakes_promptly() {
    let root = CancelToken::new();
    let child = root.child();
    let grandchild = child.child();
    let sibling = root.child();
    assert!(!grandchild.is_cancelled());

    child.cancel();
    assert!(child.is_cancelled());
    assert!(grandchild.is_cancelled());
    assert!(!root.is_cancelled());
    assert!(!sibling.is_cancelled());

    let root2 = CancelToken::new();
    let child2 = root2.child();
    root2.cancel();
    assert!(child2.is_cancelled());
    assert!(matches!(child2.check(), Err(Error::Cancelled)));

    let started = Instant::now();
    let sleeper_token = CancelToken::new();
    let sleeper = sleeper_token.clone();
    let handle = std::thread::spawn(move || sleeper.sleep(Duration::from_secs(5)));
    std::thread::sleep(Duration::from_millis(30));
    sleeper_token.cancel();
    assert!(matches!(handle.join().unwrap(), Err(Error::Cancelled)));
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn source_cancellation_interrupts_infinite_js_and_aborts_followup_operations() {
    let transport = MockTransport::new();
    let engine = Engine::new(
        Config::default().with_host(HostBridge::new().with_transport(transport.clone())),
    )
    .unwrap();
    let source = engine
        .compile_json(&source_json(
            "https://cancel-js.example",
            None,
            Some("while (true) {}"),
        ))
        .unwrap();
    let token = source.cancellation();
    let started = Instant::now();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        token.cancel();
    });
    let error = source.explore_entries().unwrap_err();
    canceller.join().unwrap();
    assert!(matches!(error, Error::Cancelled), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(2));

    // Cancelled source operations do not issue new HTTP requests.
    let error = source.search("after-cancel", 1).unwrap_err();
    assert!(matches!(error, Error::Cancelled));
    assert_eq!(transport.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn with_cancel_token_interrupts_host_transport_and_reports_cancelled() {
    let seen_cancel = Arc::new(AtomicUsize::new(0));
    let transport = Arc::new(BlockingTransport {
        seen_cancel: seen_cancel.clone(),
        max_wait: Duration::from_secs(5),
    });
    let source = search_source("https://cancel-transport.example", None, transport);
    let token = CancelToken::new();
    let cancel = token.clone();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(40));
        cancel.cancel();
    });
    let started = Instant::now();
    let error = source
        .with_cancel(&token, |source| source.search("rust", 1))
        .unwrap_err();
    canceller.join().unwrap();
    assert!(matches!(error, Error::Cancelled), "{error:?}");
    assert_eq!(seen_cancel.load(Ordering::SeqCst), 1);
    assert!(started.elapsed() < Duration::from_secs(1));

    // A pre-cancelled token fails before calling the transport.
    let pre_cancelled = CancelToken::new();
    pre_cancelled.cancel();
    let error = source
        .with_cancel(&pre_cancelled, |source| source.search("rust", 1))
        .unwrap_err();
    assert!(matches!(error, Error::Cancelled));
    assert_eq!(seen_cancel.load(Ordering::SeqCst), 1);
}

#[test]
fn concurrent_rate_limits_requests_per_source_window() {
    let transport = MockTransport::new();
    let source = search_source(
        "https://rate-limit.example",
        Some("2/140"),
        transport.clone(),
    );
    // Two requests fit in the window; the third waits for the next window.
    source.search("a", 1).unwrap();
    source.search("b", 1).unwrap();
    let started = Instant::now();
    source.search("c", 1).unwrap();
    assert!(started.elapsed() >= Duration::from_millis(100));
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(transport.calls.load(Ordering::SeqCst), 3);
}

#[test]
fn concurrent_rate_wait_is_cancellable() {
    let transport = MockTransport::new();
    let source = search_source(
        "https://rate-cancel.example",
        Some("1/5000"),
        transport.clone(),
    );
    source.search("first", 1).unwrap();
    let token = CancelToken::new();
    let cancel = token.clone();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(40));
        cancel.cancel();
    });
    let started = Instant::now();
    let error = source
        .with_cancel(&token, |source| source.search("second", 1))
        .unwrap_err();
    canceller.join().unwrap();
    assert!(matches!(error, Error::Cancelled), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(transport.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn task_scope_bounds_concurrency_preserves_order_and_cancels() {
    let scope = TaskScope::new(3);
    let active = Arc::new(AtomicUsize::new(0));
    let max_active = Arc::new(AtomicUsize::new(0));
    let results = scope
        .map((0..8).collect::<Vec<_>>(), {
            let active = active.clone();
            let max_active = max_active.clone();
            move |item, token| {
                token.check()?;
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                max_active.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(20));
                active.fetch_sub(1, Ordering::SeqCst);
                Ok(item * 2)
            }
        })
        .unwrap();
    assert_eq!(results, (0..8).map(|value| value * 2).collect::<Vec<_>>());
    assert!(max_active.load(Ordering::SeqCst) <= 3);

    let scope = TaskScope::new(2);
    let token = scope.token();
    let cancel = token.clone();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        cancel.cancel();
    });
    let started = Instant::now();
    let error = scope
        .map((0..20).collect::<Vec<_>>(), |item, _| {
            std::thread::sleep(Duration::from_millis(30));
            Ok(item)
        })
        .unwrap_err();
    canceller.join().unwrap();
    assert!(matches!(error, Error::Cancelled), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(1));

    let error = scope.map(vec![1, 2, 3], |item, _| Ok(item)).unwrap_err();
    assert!(matches!(error, Error::Cancelled));
}

#[test]
fn cancellation_propagates_from_toc_format_and_review_scripts() {
    let transport = MockTransport::new();
    let engine = Engine::new(
        Config::default().with_host(HostBridge::new().with_transport(transport.clone())),
    )
    .unwrap();
    let toc_source = engine
        .compile_json(
            r#"{
                "bookSourceName": "cancel-toc-format",
                "bookSourceUrl": "https://cancel-toc.example",
                "ruleToc": {
                    "chapterList": "a",
                    "chapterName": "text",
                    "chapterUrl": "href",
                    "formatJs": "while (true) {}"
                }
            }"#,
        )
        .unwrap();
    let book = rule_rt::Book {
        toc_url: "https://cancel-toc.example/toc".to_string(),
        ..Default::default()
    };
    let token = toc_source.cancellation();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(40));
        token.cancel();
    });
    let started = Instant::now();
    let error = toc_source.toc_outcome(&book).unwrap_err();
    canceller.join().unwrap();
    assert!(matches!(error, Error::Cancelled), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(2));

    let review_source = engine
        .compile_json(
            r#"{
                "bookSourceName": "cancel-review",
                "bookSourceUrl": "https://cancel-review.example",
                "ruleReview": {
                    "enabled": true,
                    "reviewSummaryUrl": "/reviews",
                    "summaryListRule": "@js:while (true) {}",
                    "summaryParagraphIndexRule": "1",
                    "summaryCountRule": "1"
                }
            }"#,
        )
        .unwrap();
    let token = review_source.cancellation();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(40));
        token.cancel();
    });
    let started = Instant::now();
    let error = review_source
        .review_summary_from_body(
            "x",
            "https://cancel-review.example/c/1",
            &rule_rt::Book::default(),
            &rule_rt::Chapter::default(),
        )
        .unwrap_err();
    canceller.join().unwrap();
    assert!(matches!(error, Error::Cancelled), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn task_scope_converts_worker_panics_to_host_errors_and_cancels_scope() {
    let scope = TaskScope::new(2);
    let token = scope.token();
    let error = scope
        .map((0..8).collect::<Vec<_>>(), |item, _| {
            if item == 2 {
                panic!("boom");
            }
            Ok(item)
        })
        .unwrap_err();
    assert!(matches!(error, Error::Host(_)), "{error:?}");
    assert!(token.is_cancelled());
    assert!(matches!(
        scope.map(vec![1], |item, _| Ok(item)),
        Err(Error::Cancelled)
    ));
}
