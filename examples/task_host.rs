//! Host loop example using deferred HTTP/events through an explicit task.
//!
//! Run with `cargo run --example task_host`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use rule_rt::{
    Config, Engine, HttpResponse, MemoryCacheStore, MemoryCookieStore, MemoryVariableStore,
    SourceSession, TaskBroker, TaskRequest, TaskResponse,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let broker = Arc::new(TaskBroker::new());
    let host = broker
        .host_bridge()
        .with_variable_store(Arc::new(MemoryVariableStore::new()))
        .with_cache_store(Arc::new(MemoryCacheStore::default()))
        .with_cookie_store(Arc::new(MemoryCookieStore::new()));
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
    let session = SourceSession::new(source, broker);
    let task = session.search("rust", 1)?;

    loop {
        if let Some(request) = task.next_request_timeout(Duration::from_millis(50)) {
            let request_id = request.request_id().to_string();
            let response = match request {
                TaskRequest::Http { request, .. } => TaskResponse::Http {
                    response: HttpResponse {
                        status: 200,
                        final_url: request.url,
                        headers: HashMap::from([(
                            "content-type".to_string(),
                            "text/html; charset=utf-8".to_string(),
                        )]),
                        body: br#"<html><body><div class="book"><a class="name" href="/book/1">Host Book</a></div></body></html>"#.to_vec(),
                    },
                },
                TaskRequest::Browser { .. } => TaskResponse::BrowserError {
                    message: "no browser in this example".to_string(),
                },
                TaskRequest::VerificationCode { .. } => TaskResponse::VerificationError {
                    message: "no verification UI in this example".to_string(),
                },
            };
            task.complete(&request_id, response);
        }
        while let Some(event) = task.next_event() {
            println!(
                "event [{}]: {}",
                event.task_id,
                serde_json::to_string(&event.event).unwrap_or_default()
            );
        }
        if task.is_finished() {
            break;
        }
    }

    let books = task.wait()?;
    println!("found {} book(s)", books.len());
    for book in books {
        println!("- {} ({})", book.name, book.book_url);
    }
    Ok(())
}
