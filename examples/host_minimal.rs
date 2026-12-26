//! Minimal host integration example.
//!
//! Run with `cargo run --example host_minimal`. The host supplies its own HTTP
//! transport, persistence stores, and event sink through `HostBridge`; the
//! engine only compiles rules and executes the pipeline.

use std::collections::HashMap;
use std::sync::Arc;

use rule_rt::{
    Config, Engine, EngineEvent, EventSink, HostBridge, HttpRequest, HttpResponse, HttpTransport,
    MemoryCacheStore, MemoryCookieStore, MemoryVariableStore, Result,
};

struct MockTransport;

impl HttpTransport for MockTransport {
    #[allow(clippy::redundant_closure_call)]
    fn send(&self, request: HttpRequest, done: rule_rt::HttpCompletion) {
        done((|| -> Result<HttpResponse> {
            assert!(request.url.starts_with("https://minimal.test/search"));
            let body = r#"<html><body>
            <div class="book"><a class="name" href="/book/1">Mock Book</a></div>
        </body></html>"#;
            Ok(HttpResponse {
                status: 200,
                final_url: request.url,
                headers: HashMap::from([("content-type".to_string(), "text/html".to_string())]),
                body: body.as_bytes().to_vec(),
            })
        })());
    }

    fn cookie_header(&self, _url: &str) -> String {
        "session=mock".to_string()
    }
}

struct PrintEvents;

impl EventSink for PrintEvents {
    fn emit(&self, event: EngineEvent) {
        println!(
            "event: {}",
            serde_json::to_string(&event).unwrap_or_default()
        );
    }
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let host = HostBridge::new()
        .with_transport(Arc::new(MockTransport))
        .with_variable_store(Arc::new(MemoryVariableStore::new()))
        .with_cache_store(Arc::new(MemoryCacheStore::default()))
        .with_cookie_store(Arc::new(MemoryCookieStore::new()))
        .with_event_sink(Arc::new(PrintEvents));
    let engine = Engine::new(Config::default().with_host(host))?;

    let source = engine.compile_json(
        r#"{
            "bookSourceName": "minimal-host",
            "bookSourceUrl": "https://minimal.test",
            "searchUrl": "/search?q={{key}}",
            "ruleSearch": {
                "bookList": "div.book",
                "name": "a.name@text",
                "bookUrl": "a.name@href"
            }
        }"#,
    )?;

    source.set_source_variable("host-provided");
    println!("mode: {:?}", source.report().mode);
    println!("source variable: {:?}", source.source_variable());

    let books = source.search("rust", 1)?;
    println!("found {} book(s)", books.len());
    for book in books {
        println!("- {} ({})", book.name, book.book_url);
    }
    Ok(())
}
