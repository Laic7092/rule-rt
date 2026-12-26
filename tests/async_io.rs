use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rule_rt::{
    Config, Engine, Error, HostBridge, HttpCompletion, HttpRequest, HttpResponse, HttpTransport,
    SourceSession,
};

#[derive(Clone)]
struct DelayedTransport {
    active: Arc<AtomicUsize>,
    max_active: Arc<AtomicUsize>,
    calls: Arc<AtomicUsize>,
    delay: Duration,
}

impl HttpTransport for DelayedTransport {
    #[allow(clippy::redundant_closure_call)]
    fn send(&self, request: HttpRequest, done: HttpCompletion) {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let active = self.active.clone();
        let max_active = self.max_active.clone();
        let body = if request.url.contains("/a") {
            "A"
        } else if request.url.contains("/b") {
            "B"
        } else if request.url.contains("/c") {
            "C"
        } else {
            "D"
        };
        let current = active.fetch_add(1, Ordering::SeqCst) + 1;
        max_active.fetch_max(current, Ordering::SeqCst);
        let delay = self.delay;
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            active.fetch_sub(1, Ordering::SeqCst);
            done(Ok(HttpResponse {
                status: 200,
                final_url: request.url,
                headers: HashMap::from([(
                    "content-type".to_string(),
                    "text/plain; charset=utf-8".to_string(),
                )]),
                body: body.as_bytes().to_vec(),
            }));
        });
    }
}

fn delayed_engine(
    delay: Duration,
) -> (Engine, Arc<AtomicUsize>, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let active = Arc::new(AtomicUsize::new(0));
    let max_active = Arc::new(AtomicUsize::new(0));
    let calls = Arc::new(AtomicUsize::new(0));
    let transport = Arc::new(DelayedTransport {
        active: active.clone(),
        max_active: max_active.clone(),
        calls: calls.clone(),
        delay,
    });
    let host = HostBridge::new().with_transport(transport);
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    (engine, active, max_active, calls)
}

#[test]
fn native_js_promise_all_runs_http_requests_concurrently() {
    let (engine, active, max_active, calls) = delayed_engine(Duration::from_millis(200));
    let raw = r#"
defineSource({
  meta: { name: "Promise All", url: "http://parallel.test", type: "text" },
  capabilities: ["search"],
  async search(keyword, page) {
    const [a, b, c] = await Promise.all([
      legado.fetch("/a", ""),
      legado.fetch("/b", ""),
      legado.fetch("/c", ""),
    ]);
    return [{ name: a.body + b.body + c.body, author: "", bookUrl: "/book/1" }];
  }
});
"#;
    let source = engine.compile_source(raw).unwrap();
    let started = Instant::now();
    let books = source.search("x", 1).unwrap();
    let elapsed = started.elapsed();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, "ABC");
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert_eq!(
        max_active.load(Ordering::SeqCst),
        3,
        "requests must overlap"
    );
    assert_eq!(active.load(Ordering::SeqCst), 0);
    assert!(
        elapsed < Duration::from_millis(500),
        "sequential requests would take ~600ms, took {elapsed:?}"
    );
}

#[test]
fn native_js_http_get_and_post_helpers_are_async_promises() {
    let (engine, _, _, calls) = delayed_engine(Duration::from_millis(10));
    let raw = r#"
defineSource({
  meta: { name: "HTTP Helpers", url: "http://helpers.test", type: "text" },
  capabilities: ["search"],
  async search(keyword, page) {
    const getRes = await legado.http.get("/a");
    const postRes = await legado.http.post("/b", "payload", { "X-Test": "1" });
    return [{ name: getRes.body + postRes.body, author: "", bookUrl: "/book/1" }];
  }
});
"#;
    let source = engine.compile_source(raw).unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books[0].name, "AB");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn source_session_returns_immediately_and_completes_through_callback() {
    let (engine, _, _, _) = delayed_engine(Duration::from_millis(80));
    let raw = r#"
defineSource({
  meta: { name: "Callback Session", url: "http://session.test", type: "text" },
  capabilities: ["search"],
  async search(keyword, page) {
    const res = await legado.fetch("/a", "");
    return [{ name: res.body, author: "", bookUrl: "/book/1" }];
  }
});
"#;
    let source = engine.compile_source(raw).unwrap();
    let session = SourceSession::new(source);
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let started = Instant::now();
    let _handle = session
        .search("x", 1, move |result| {
            let _ = tx.send(result);
        })
        .unwrap();
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "session.search must not block the host"
    );
    let books = rx.recv_timeout(Duration::from_secs(2)).unwrap().unwrap();
    assert_eq!(books[0].name, "A");
}

#[test]
fn source_session_cancel_handle_aborts_in_flight_operation() {
    struct PendingTransport {
        pending: Arc<Mutex<Option<HttpCompletion>>>,
    }
    impl HttpTransport for PendingTransport {
        #[allow(clippy::redundant_closure_call)]
        fn send(&self, _request: HttpRequest, done: HttpCompletion) {
            *self.pending.lock().unwrap() = Some(done);
        }
    }
    let pending = Arc::new(Mutex::new(None));
    let host = HostBridge::new().with_transport(Arc::new(PendingTransport {
        pending: pending.clone(),
    }));
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let raw = r#"
defineSource({
  meta: { name: "Cancel Session", url: "http://cancel.test", type: "text" },
  capabilities: ["search"],
  async search() { await legado.fetch("/a", ""); return []; }
});
"#;
    let source = engine.compile_source(raw).unwrap();
    let session = SourceSession::new(source);
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let handle = session
        .search("x", 1, move |result| {
            let _ = tx.send(result);
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while pending.lock().unwrap().is_none() {
        assert!(Instant::now() < deadline, "request never reached transport");
        std::thread::sleep(Duration::from_millis(5));
    }
    let started = Instant::now();
    handle.cancel();
    let result = rx.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
    assert!(started.elapsed() < Duration::from_millis(500));
}
