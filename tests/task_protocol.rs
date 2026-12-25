use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rule_rt::{
    BrowserResponse, Config, Engine, Error, HostBridge, HttpRequest, HttpResponse, HttpTransport,
    Result, TaskBroker, TaskHandle, TaskRequest, TaskResponse,
};
use serde_json::json;

#[derive(Clone)]
struct StaticTransport;

impl HttpTransport for StaticTransport {
    fn send(&self, request: HttpRequest) -> Result<HttpResponse> {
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

fn webview_source() -> String {
    json!({
        "bookSourceName": "task-browser",
        "bookSourceUrl": "http://task.example",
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
fn task_protocol_suspends_and_resumes_browser_request_without_replay() {
    let broker = Arc::new(TaskBroker::new());
    let host = HostBridge::new().with_browser_broker(broker.clone());
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let source = engine.compile_json(&webview_source()).unwrap();

    let task = TaskHandle::spawn(broker, move || source.search("query", 1)).unwrap();
    let request = task
        .next_request_timeout(Duration::from_secs(1))
        .expect("task should yield a browser request");

    let TaskRequest::Browser {
        task_id,
        request_id,
        request: browser_request,
    } = &request
    else {
        panic!("expected browser request, got {request:?}");
    };
    assert_eq!(request_id, request.request_id());
    assert_eq!(task_id, request.task_id());
    assert_eq!(task_id, task.task_id());
    assert_eq!(browser_request.url, "http://task.example/webpage");
    assert_eq!(browser_request.script.as_deref(), Some("document.title"));

    let encoded = serde_json::to_value(&request).unwrap();
    assert_eq!(encoded["type"], "browser");
    assert_eq!(encoded["requestId"], request_id.as_str());
    assert_eq!(encoded["request"]["url"], "http://task.example/webpage");
    let decoded: TaskRequest = serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded.request_id(), request_id);

    let response = BrowserResponse {
        final_url: "http://task.example/webpage?done=1".to_string(),
        html: r#"<html><body><div class="book"><a class="name" href="/book/1">Task Book</a></div></body></html>"#.to_string(),
        status: 200,
        headers: HashMap::from([("content-type".to_string(), "text/html".to_string())]),
        cookies: Vec::new(),
    };
    assert!(task.complete(request_id, TaskResponse::Browser { response }));
    assert!(!task.complete(
        request_id,
        TaskResponse::BrowserError {
            message: "late".to_string()
        }
    ));

    let books = task.wait().unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, "Task Book");
}

#[test]
fn task_protocol_answers_verification_code_requests() {
    let broker = Arc::new(TaskBroker::new());
    let host = HostBridge::new()
        .with_transport(Arc::new(StaticTransport))
        .with_browser_broker(broker.clone());
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let source = engine
        .compile_json(
            &json!({
                "bookSourceName": "task-verify",
                "bookSourceUrl": "http://verify.example",
                "searchUrl": "/search?q={{key}}",
                "ruleSearch": {
                    "bookList": "div.book",
                    "name": "@js:java.getVerificationCode('http://verify.example/code.png')",
                    "bookUrl": "a.name@href"
                }
            })
            .to_string(),
        )
        .unwrap();

    let task = TaskHandle::spawn(broker, move || source.search("query", 1)).unwrap();
    let request = task
        .next_request_timeout(Duration::from_secs(1))
        .expect("task should yield a verification request");
    let TaskRequest::VerificationCode {
        request_id,
        image_url,
        ..
    } = &request
    else {
        panic!("expected verification request, got {request:?}");
    };
    assert_eq!(image_url, "http://verify.example/code.png");

    let encoded = serde_json::to_value(&request).unwrap();
    assert_eq!(encoded["type"], "verification_code");
    assert_eq!(encoded["imageUrl"], "http://verify.example/code.png");
    let decoded: TaskRequest = serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded.request_id(), request_id);

    assert!(task.complete(
        request_id,
        TaskResponse::VerificationCode {
            code: "9876".to_string()
        }
    ));
    let books = task.wait().unwrap();
    assert_eq!(books[0].name, "9876");
}

#[test]
fn task_cancel_unblocks_pending_browser_request() {
    let broker = Arc::new(TaskBroker::new());
    let host = HostBridge::new().with_browser_broker(broker.clone());
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let source = engine.compile_json(&webview_source()).unwrap();

    let task = TaskHandle::spawn(broker.clone(), move || source.search("query", 1)).unwrap();
    let request = task
        .next_request_timeout(Duration::from_secs(1))
        .expect("task should yield a browser request");
    let request_id = request.request_id().to_string();
    let started = Instant::now();
    task.cancel();
    let error = task.wait().unwrap_err();
    assert!(matches!(error, Error::Cancelled), "{error:?}");
    assert_eq!(error.code(), "cancelled");
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(!broker.is_active(&request_id));
}

#[test]
fn task_browser_error_becomes_structured_host_error() {
    let broker = Arc::new(TaskBroker::new());
    let host = HostBridge::new().with_browser_broker(broker.clone());
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let source = engine.compile_json(&webview_source()).unwrap();

    let task = TaskHandle::spawn(broker, move || source.search("query", 1)).unwrap();
    let request = task
        .next_request_timeout(Duration::from_secs(1))
        .expect("task should yield a browser request");
    assert!(task.complete(
        request.request_id(),
        TaskResponse::BrowserError {
            message: "user closed browser".to_string()
        }
    ));
    let error = task.wait().unwrap_err();
    assert!(matches!(error, Error::Host(_)), "{error:?}");
    assert_eq!(error.code(), "host");
}

#[test]
fn task_protocol_defers_http_transport_to_host_loop() {
    let broker = Arc::new(TaskBroker::new());
    let host = HostBridge::new().with_transport(broker.clone());
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let source = engine
        .compile_json(
            &json!({
                "bookSourceName": "task-http",
                "bookSourceUrl": "http://http-task.example",
                "searchUrl": "/search?q={{key}}",
                "ruleSearch": {
                    "bookList": "div.book",
                    "name": "a.name@text",
                    "bookUrl": "a.name@href"
                }
            })
            .to_string(),
        )
        .unwrap();
    let task = TaskHandle::spawn(broker, move || source.search("query", 1)).unwrap();

    let request = task
        .next_request_timeout(Duration::from_secs(1))
        .expect("task should yield an http request");
    let TaskRequest::Http {
        task_id,
        request_id,
        request: http_request,
    } = &request
    else {
        panic!("expected http request, got {request:?}");
    };
    assert_eq!(task_id, task.task_id());
    assert_eq!(http_request.method, "GET");
    assert_eq!(http_request.url, "http://http-task.example/search?q=query");

    let encoded = serde_json::to_value(&request).unwrap();
    assert_eq!(encoded["type"], "http");
    assert_eq!(encoded["requestId"], request_id.as_str());
    assert_eq!(encoded["request"]["url"], http_request.url);
    assert!(encoded["request"].get("timeoutMs").is_some());
    let decoded: TaskRequest = serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded.request_id(), request_id);

    let response = HttpResponse {
        status: 200,
        final_url: http_request.url.clone(),
        headers: HashMap::from([(
            "content-type".to_string(),
            "text/html; charset=utf-8".to_string(),
        )]),
        body: br#"<html><body><div class="book"><a class="name" href="/book/1">Deferred Book</a></div></body></html>"#.to_vec(),
    };
    assert!(task.complete(request_id, TaskResponse::Http { response }));
    let books = task.wait().unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, "Deferred Book");
}

#[test]
fn task_protocol_http_error_and_timeout_serialization() {
    use std::time::Duration;

    let encoded = serde_json::to_value(HttpRequest {
        method: "POST".to_string(),
        url: "http://http-task.example/submit".to_string(),
        timeout: Some(Duration::from_millis(1500)),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(encoded["timeoutMs"], 1500);
    let decoded: HttpRequest = serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded.timeout, Some(Duration::from_millis(1500)));

    let broker = Arc::new(TaskBroker::new());
    let host = HostBridge::new().with_transport(broker.clone());
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let source = engine
        .compile_json(
            &json!({
                "bookSourceName": "task-http-error",
                "bookSourceUrl": "http://http-task.example",
                "searchUrl": "/search?q={{key}}",
                "ruleSearch": {
                    "bookList": "div.book",
                    "name": "a.name@text",
                    "bookUrl": "a.name@href"
                }
            })
            .to_string(),
        )
        .unwrap();
    let task = TaskHandle::spawn(broker, move || source.search("query", 1)).unwrap();
    let mut attempts = 0;
    while let Some(request) = task.next_request_timeout(Duration::from_millis(500)) {
        attempts += 1;
        assert!(
            task.complete(
                request.request_id(),
                TaskResponse::HttpError {
                    message: "offline".to_string()
                }
            ),
            "attempt {attempts}"
        );
        if attempts > 16 {
            panic!("engine should stop retrying transport errors");
        }
    }
    assert!(attempts >= 1);
    let error = task.wait().unwrap_err();
    assert!(matches!(error, Error::Http(_)), "{error:?}");
    assert_eq!(error.code(), "http");
}

#[test]
fn task_cancel_unblocks_pending_http_request() {
    let broker = Arc::new(TaskBroker::new());
    let host = HostBridge::new().with_transport(broker.clone());
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let source = engine
        .compile_json(
            &json!({
                "bookSourceName": "task-http-cancel",
                "bookSourceUrl": "http://http-task.example",
                "searchUrl": "/search?q={{key}}",
                "ruleSearch": {
                    "bookList": "div.book",
                    "name": "a.name@text",
                    "bookUrl": "a.name@href"
                }
            })
            .to_string(),
        )
        .unwrap();
    let task = TaskHandle::spawn(broker.clone(), move || source.search("query", 1)).unwrap();
    let request = task
        .next_request_timeout(Duration::from_secs(1))
        .expect("task should yield an http request");
    let request_id = request.request_id().to_string();
    let started = Instant::now();
    task.cancel();
    let error = task.wait().unwrap_err();
    assert!(matches!(error, Error::Cancelled), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(!broker.is_active(&request_id));
}

#[test]
fn tasks_sharing_broker_keep_requests_and_cancellation_isolated() {
    let broker = Arc::new(TaskBroker::new());
    let host = HostBridge::new().with_transport(broker.clone());
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let raw = |name: &str| {
        json!({
            "bookSourceName": name,
            "bookSourceUrl": "http://shared-broker.example",
            "searchUrl": "/search?q={{key}}",
            "ruleSearch": {
                "bookList": "div.book",
                "name": "a.name@text",
                "bookUrl": "a.name@href"
            }
        })
        .to_string()
    };
    let source_a = engine.compile_json(&raw("shared-a")).unwrap();
    let source_b = engine.compile_json(&raw("shared-b")).unwrap();

    let task_a = TaskHandle::spawn(broker.clone(), move || source_a.search("alpha", 1)).unwrap();
    let task_b = TaskHandle::spawn(broker.clone(), move || source_b.search("beta", 1)).unwrap();

    let request_a = task_a
        .next_request_timeout(Duration::from_secs(1))
        .expect("task a should yield its own request");
    assert_eq!(request_a.task_id(), task_a.task_id());
    assert!(request_a.request_id().starts_with("http-"));
    let TaskRequest::Http {
        request: http_a, ..
    } = &request_a
    else {
        panic!("expected http request, got {request_a:?}");
    };
    assert!(http_a.url.contains("alpha"));

    let request_b = task_b
        .next_request_timeout(Duration::from_secs(1))
        .expect("task b should yield its own request");
    assert_eq!(request_b.task_id(), task_b.task_id());
    let TaskRequest::Http {
        request: http_b, ..
    } = &request_b
    else {
        panic!("expected http request, got {request_b:?}");
    };
    assert!(http_b.url.contains("beta"));

    task_b.cancel();
    assert!(!broker.is_active(request_b.request_id()));
    assert!(broker.is_active(request_a.request_id()));

    let response = HttpResponse {
        status: 200,
        final_url: http_a.url.clone(),
        headers: HashMap::from([(
            "content-type".to_string(),
            "text/html; charset=utf-8".to_string(),
        )]),
        body: br#"<html><body><div class="book"><a class="name" href="/book/1">Alpha Book</a></div></body></html>"#.to_vec(),
    };
    assert!(task_a.complete(request_a.request_id(), TaskResponse::Http { response }));
    assert_eq!(task_a.wait().unwrap()[0].name, "Alpha Book");
    assert!(matches!(task_b.wait().unwrap_err(), Error::Cancelled));
}

#[test]
fn source_session_pumps_http_events_and_serializes_task_events() {
    use rule_rt::{EngineEvent, SourceSession, TaskEvent};

    let broker = Arc::new(TaskBroker::new());
    let engine = Engine::new(Config::default().with_host(broker.host_bridge())).unwrap();
    let source = engine
        .compile_json(
            &json!({
                "bookSourceName": "session-http",
                "bookSourceUrl": "http://session.example",
                "searchUrl": "/search?q={{key}}",
                "ruleSearch": {
                    "bookList": "div.book",
                    "name": "a.name@text",
                    "bookUrl": "a.name@href"
                }
            })
            .to_string(),
        )
        .unwrap();
    let session = SourceSession::new(source, broker.clone());
    let task = session.search("query", 1).unwrap();
    let task_id = task.task_id().to_string();

    let request = task
        .next_request_timeout(Duration::from_secs(1))
        .expect("session task should yield an http request");
    let TaskRequest::Http {
        request: http_request,
        ..
    } = &request
    else {
        panic!("expected http request, got {request:?}");
    };
    let response = HttpResponse {
        status: 200,
        final_url: http_request.url.clone(),
        headers: HashMap::from([(
            "content-type".to_string(),
            "text/html; charset=utf-8".to_string(),
        )]),
        body: br#"<html><body><div class="book"><a class="name" href="/book/1">Session Book</a></div></body></html>"#.to_vec(),
    };
    assert!(task.complete(request.request_id(), TaskResponse::Http { response }));
    let books = task.wait().unwrap();
    assert_eq!(books[0].name, "Session Book");

    let mut events = Vec::new();
    while let Some(event) = broker.next_event_for(&task_id) {
        events.push(event);
    }
    assert!(events
        .iter()
        .any(|event| matches!(event.event, EngineEvent::HttpStarted { .. })));
    assert!(events
        .iter()
        .any(|event| matches!(event.event, EngineEvent::HttpFinished { .. })));
    assert!(events.iter().all(|event| event.task_id == task_id));

    let encoded = serde_json::to_value(&events[0]).unwrap();
    assert_eq!(encoded["taskId"], task_id);
    let decoded: TaskEvent = serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded.task_id, task_id);
    assert_eq!(
        serde_json::to_value(&decoded.event).unwrap(),
        serde_json::to_value(&events[0].event).unwrap()
    );
}

#[test]
fn rss_session_spawns_typed_operations() {
    use rule_rt::RssSession;

    let broker = Arc::new(TaskBroker::new());
    let engine = Engine::new(Config::default().with_host(broker.host_bridge())).unwrap();
    let source = engine
        .compile_rss_json(
            &json!({
                "sourceName": "rss-session",
                "sourceUrl": "http://rss-session.example",
                "sortUrl": "feed::http://rss-session.example/feed.xml"
            })
            .to_string(),
        )
        .unwrap();
    let session = RssSession::new(source, broker.clone());
    let entries_task = session.sort_entries().unwrap();
    let entries = entries_task.wait().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].title, "feed");

    let feed_task = session
        .articles("feed", "http://rss-session.example/feed.xml", 1, None)
        .unwrap();
    let request = feed_task
        .next_request_timeout(Duration::from_secs(1))
        .expect("rss task should yield an http request");
    let TaskRequest::Http {
        request: http_request,
        ..
    } = &request
    else {
        panic!("expected http request, got {request:?}");
    };
    let response = HttpResponse {
        status: 200,
        final_url: http_request.url.clone(),
        headers: HashMap::from([(
            "content-type".to_string(),
            "application/rss+xml; charset=utf-8".to_string(),
        )]),
        body: br#"<?xml version="1.0"?><rss version="2.0"><channel><title>T</title><item><title>Article</title><link>http://rss-session.example/a1</link><description>Body</description></item></channel></rss>"#.to_vec(),
    };
    assert!(feed_task.complete(request.request_id(), TaskResponse::Http { response }));
    let feed = feed_task.wait().unwrap();
    assert_eq!(feed.articles.len(), 1);
    assert_eq!(feed.articles[0].title, "Article");
}

#[test]
fn errors_serialize_with_stable_code_and_message_for_host_protocol() {
    use rule_rt::ErrorInfo;

    let error = Error::Timeout {
        operation: "http request".to_string(),
        after_ms: 1500,
    };
    let value = serde_json::to_value(&error).unwrap();
    assert_eq!(value["code"], "timeout");
    assert!(value["message"].as_str().unwrap().contains("1500"));
    let info: ErrorInfo = serde_json::from_value(value).unwrap();
    assert_eq!(info.code, "timeout");
    assert!(info.message.contains("http request"));
}

#[test]
fn task_browser_cancel_all_unblocks_pending_request() {
    let broker = Arc::new(TaskBroker::new());
    let host = HostBridge::new().with_browser_broker(broker.clone());
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let source = engine.compile_json(&webview_source()).unwrap();

    let task = TaskHandle::spawn(broker.clone(), move || source.search("query", 1)).unwrap();
    let request = task
        .next_request_timeout(Duration::from_secs(1))
        .expect("task should yield a browser request");
    let request_id = request.request_id().to_string();
    let started = Instant::now();
    broker.cancel_all();
    let error = task.wait().unwrap_err();
    assert!(matches!(error, Error::Cancelled), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(!broker.is_active(&request_id));
}

#[test]
fn task_verification_code_cancellation_cleans_active_request() {
    let broker = Arc::new(TaskBroker::new());
    let host = HostBridge::new()
        .with_transport(Arc::new(StaticTransport))
        .with_browser_broker(broker.clone());
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let source = engine
        .compile_json(
            &json!({
                "bookSourceName": "task-verify-cancel",
                "bookSourceUrl": "http://verify-cancel.example",
                "searchUrl": "/search?q={{key}}",
                "ruleSearch": {
                    "bookList": "div.book",
                    "name": "@js:java.getVerificationCode('http://verify-cancel.example/code.png')",
                    "bookUrl": "a.name@href"
                }
            })
            .to_string(),
        )
        .unwrap();

    let task = TaskHandle::spawn(broker.clone(), move || source.search("query", 1)).unwrap();
    let request = task
        .next_request_timeout(Duration::from_secs(1))
        .expect("task should yield a verification request");
    let request_id = request.request_id().to_string();
    task.cancel_token().cancel();
    let error = task.wait().unwrap_err();
    assert!(matches!(error, Error::Cancelled), "{error:?}");
    assert!(!broker.is_active(&request_id));
}

#[test]
fn task_complete_removes_request_from_pending_queue() {
    let broker = Arc::new(TaskBroker::new());
    let host = broker.host_bridge();
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let source = engine
        .compile_json(
            &json!({
                "bookSourceName": "task-complete-pending",
                "bookSourceUrl": "http://complete.example",
                "searchUrl": "/search?q={{key}}",
                "ruleSearch": {
                    "bookList": "div.book",
                    "name": "a.name@text",
                    "bookUrl": "a.name@href"
                }
            })
            .to_string(),
        )
        .unwrap();
    let task = TaskHandle::spawn(broker.clone(), move || source.search("query", 1)).unwrap();
    let started = Instant::now();
    while !broker.is_active("http-1") {
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "request was not queued"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    let response = HttpResponse {
        status: 200,
        final_url: "http://complete.example/search?q=query".to_string(),
        headers: HashMap::new(),
        body: br#"<html><body><div class="book"><a class="name" href="/b/1">Complete Book</a></div></body></html>"#.to_vec(),
    };
    assert!(broker.complete("http-1", TaskResponse::Http { response }));
    assert!(broker.next_request().is_none());
    let books = task.wait().unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, "Complete Book");
}

#[test]
fn concurrent_toc_requests_keep_parent_task_identity() {
    let broker = Arc::new(TaskBroker::new());
    let host = broker.host_bridge();
    let engine = Engine::new(Config::default().with_host(host).with_thread_count(2)).unwrap();
    let source = engine
        .compile_json(
            &json!({
                "bookSourceName": "task-toc-child",
                "bookSourceUrl": "http://child-task.example",
                "ruleToc": {
                    "chapterList": "#list li",
                    "chapterName": "a@text",
                    "chapterUrl": "a@href",
                    "nextTocUrl": "@js:['/toc/2','/toc/3']"
                }
            })
            .to_string(),
        )
        .unwrap();
    let book = rule_rt::Book {
        book_url: "http://child-task.example/book/1".to_string(),
        toc_url: "http://child-task.example/toc/1".to_string(),
        ..Default::default()
    };
    let task = TaskHandle::spawn(broker.clone(), move || source.toc_outcome(&book)).unwrap();
    let root = task
        .next_request_timeout(Duration::from_secs(1))
        .expect("root toc request");
    assert_eq!(root.task_id(), task.task_id());
    let root_response = HttpResponse {
        status: 200,
        final_url: "http://child-task.example/toc/1".to_string(),
        headers: HashMap::new(),
        body: br#"<html><body><ul id="list"><li><a href="/content/1">Chapter 1</a></li></ul></body></html>"#.to_vec(),
    };
    assert!(task.complete(
        root.request_id(),
        TaskResponse::Http {
            response: root_response
        }
    ));

    let mut children = Vec::new();
    while children.len() < 2 {
        let request = task
            .next_request_timeout(Duration::from_secs(1))
            .expect("child toc request");
        assert_eq!(request.task_id(), task.task_id());
        let TaskRequest::Http { task_id, .. } = &request else {
            panic!("expected http request, got {request:?}");
        };
        assert_eq!(task_id, task.task_id());
        children.push(request);
    }
    for request in children {
        let TaskRequest::Http { request: http, .. } = &request else {
            unreachable!();
        };
        let page = http.url.rsplit('/').next().unwrap_or("");
        let response = HttpResponse {
            status: 200,
            final_url: http.url.clone(),
            headers: HashMap::new(),
            body: format!(
                r#"<html><body><ul id="list"><li><a href="/content/{page}">Chapter {page}</a></li></ul></body></html>"#
            )
            .into_bytes(),
        };
        assert!(task.complete(request.request_id(), TaskResponse::Http { response }));
    }
    let toc = task.wait().unwrap();
    assert_eq!(toc.chapters.len(), 3, "{toc:?}");
}

#[test]
fn concurrent_task_handles_complete_on_shared_broker_without_context_leak() {
    const TASKS: usize = 6;
    let broker = Arc::new(TaskBroker::new());
    let source_json = json!({
        "bookSourceName": "task-stress",
        "bookSourceUrl": "http://stress.example",
        "searchUrl": "/s?q={{key}}",
        "ruleSearch": {
            "bookList": "div.book",
            "name": "a.name@text",
            "bookUrl": "a.name@href"
        }
    })
    .to_string();
    let mut tasks = Vec::new();
    for index in 0..TASKS {
        let broker_for_task = broker.clone();
        let raw = source_json.clone();
        let key = format!("q{index}");
        let task = TaskHandle::spawn(broker.clone(), move || {
            let engine = Engine::new(Config::default().with_host(broker_for_task.host_bridge()))?;
            let source = engine.compile_json(&raw)?;
            source.search(&key, 1)
        })
        .unwrap();
        tasks.push((index, task));
    }

    let mut completed = 0usize;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while completed < TASKS && std::time::Instant::now() < deadline {
        let Some(request) = broker.next_request_timeout(Duration::from_millis(100)) else {
            continue;
        };
        let TaskRequest::Http {
            request_id,
            request,
            ..
        } = request
        else {
            panic!("unexpected task request: {request:?}");
        };
        let key = request
            .url
            .split("q=")
            .nth(1)
            .unwrap_or("missing")
            .to_string();
        let body = format!(
            r#"<html><body><div class="book"><a class="name" href="/b/{key}">Book {key}</a></div></body></html>"#
        );
        let response = HttpResponse {
            status: 200,
            final_url: request.url,
            headers: HashMap::from([(
                "content-type".to_string(),
                "text/html; charset=utf-8".to_string(),
            )]),
            body: body.into_bytes(),
        };
        assert!(broker.complete(&request_id, TaskResponse::Http { response }));
        completed += 1;
    }
    assert_eq!(completed, TASKS, "all task requests should be answered");

    for (index, task) in tasks {
        let task_id = task.task_id().to_string();
        let books = task.wait().unwrap();
        assert_eq!(books.len(), 1);
        assert_eq!(books[0].name, format!("Book q{index}"));
        assert!(task_id.starts_with("task-"));
    }
    assert!(broker.next_request().is_none());
}

#[test]
fn task_wait_cleans_leftover_requests_when_worker_returns_error() {
    let broker = Arc::new(TaskBroker::new());
    let broker_for_task = broker.clone();
    let task = TaskHandle::spawn(broker.clone(), move || {
        use rule_rt::{BrowserBroker, BrowserHandshakeRequest};
        broker_for_task.submit(BrowserHandshakeRequest {
            request_id: "leftover-browser".to_string(),
            request: rule_rt::BrowserRequest::default(),
        })?;
        Err::<(), _>(rule_rt::Error::Host("expected failure".to_string()))
    })
    .unwrap();
    let request = broker.next_request_timeout(Duration::from_secs(1));
    assert!(matches!(request, Some(TaskRequest::Browser { .. })));
    assert!(
        broker.is_active("leftover-browser"),
        "request must still be tracked until the task finishes"
    );
    assert!(task.wait().is_err());
    assert!(!broker.is_active("leftover-browser"));
    assert!(broker.next_request().is_none());
}
