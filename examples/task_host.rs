//! Host integration example: asynchronous callback transport and session.
//!
//! Run with `cargo run --example task_host`.

use std::collections::HashMap;
use std::sync::Arc;

use rule_rt::{
    Config, Engine, HostBridge, HttpCompletion, HttpRequest, HttpResponse, HttpTransport,
    SourceSession,
};

struct MockAsyncTransport;

impl HttpTransport for MockAsyncTransport {
    #[allow(clippy::redundant_closure_call)]
    fn send(&self, request: HttpRequest, done: HttpCompletion) {
        // A real host would hand this off to its async HTTP client and call
        // `done` later from its event loop/runtime. Here we complete from a
        // background thread to show the callback contract.
        std::thread::spawn(move || {
            done(Ok(HttpResponse {
                status: 200,
                final_url: request.url,
                headers: HashMap::from([(
                    "content-type".to_string(),
                    "text/html; charset=utf-8".to_string(),
                )]),
                body: br#"<html><body><div class="book"><a class="name" href="/book/1">Host Book</a></div></body></html>"#.to_vec(),
            }));
        });
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let host = HostBridge::new().with_transport(Arc::new(MockAsyncTransport));
    let engine = Engine::new(Config::default().with_host(host))?;
    let source = engine.compile_json(
        r#"{
            "bookSourceName": "task-host",
            "bookSourceUrl": "https://task-host.test",
            "searchUrl": "/search?q={{key}}",
            "ruleSearch": {
                "bookList": "div.book",
                "name": "a.name@text",
                "bookUrl": "a.name@href"
            }
        }"#,
    )?;
    let session = SourceSession::new(source);
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    session.search("rust", 1, move |result| {
        let _ = tx.send(result);
    })?;
    let books = rx.recv()??;
    println!("found {} book(s)", books.len());
    for book in books {
        println!("- {} ({})", book.name, book.book_url);
    }
    Ok(())
}
