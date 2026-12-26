//! Lightweight standalone benchmark baseline for core public paths.
//!
//! Run with:
//!   cargo run --release --example bench_core
//!   cargo run --release --example bench_core -- 2000
//!
//! The output is JSON lines so snapshots can be compared over time or captured
//! by CI. No criterion dependency is required.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use rule_rt::{Config, Engine, HostBridge, HttpRequest, HttpResponse, HttpTransport, ParsedBody};

struct FixtureTransport {
    body: String,
}

impl HttpTransport for FixtureTransport {
    #[allow(clippy::redundant_closure_call)]
    fn send(&self, _request: HttpRequest, done: rule_rt::HttpCompletion) {
        let mut headers = HashMap::new();
        headers.insert(
            "content-type".to_string(),
            "text/html; charset=utf-8".to_string(),
        );
        done(Ok(HttpResponse {
            status: 200,
            final_url: "http://bench.test/search".to_string(),
            headers,
            body: self.body.as_bytes().to_vec(),
        }));
    }
}

fn source_json() -> &'static str {
    r#"{
        "bookSourceName": "bench",
        "bookSourceUrl": "http://bench.test",
        "searchUrl": "/search?q={{key}}&page={{page}}",
        "ruleSearch": {
            "bookList": "div.book",
            "name": "a.name@text",
            "author": "span.author@text",
            "intro": "p.intro@text",
            "bookUrl": "a.name@href",
            "coverUrl": "img.cover@src",
            "lastChapter": "span.latest@text",
            "kind": "span.kind@text",
            "wordCount": "span.words@text",
            "updateTime": "span.updated@text"
        }
    }"#
}

fn fixture_html() -> String {
    let mut html = String::from("<html><body>");
    for index in 0..80 {
        html.push_str(&format!(
            r#"<div class="book"><a class="name" href="/book/{index}">Book {index}</a><span class="author">Author {index}</span><p class="intro">This is intro text for book {index} with some extra words.</p><img class="cover" src="/cover/{index}.jpg"><span class="latest">Chapter {index}</span><span class="kind">Fantasy</span><span class="words">120000</span><span class="updated">2026-01-01</span></div>"#
        ));
    }
    html.push_str("</body></html>");
    html
}

fn measure<F: FnMut()>(name: &str, iterations: usize, mut action: F) {
    let started = Instant::now();
    for _ in 0..iterations {
        action();
    }
    let elapsed = started.elapsed();
    let nanos_per_op = elapsed.as_nanos() as f64 / iterations as f64;
    let ops_per_sec = if elapsed.is_zero() {
        0.0
    } else {
        iterations as f64 / elapsed.as_secs_f64()
    };
    println!(
        r#"{{"name":"{name}","iterations":{iterations},"elapsed_ms":{:.3},"ns_per_op":{:.1},"ops_per_sec":{:.1}}}"#,
        elapsed.as_secs_f64() * 1000.0,
        nanos_per_op,
        ops_per_sec
    );
}

fn main() {
    let iterations = std::env::args()
        .nth(1)
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(500)
        .max(1);

    let html = fixture_html();
    let transport = Arc::new(FixtureTransport { body: html.clone() });
    let host = HostBridge::new().with_transport(transport);
    let config = Config::default().with_host(host);
    let engine = Engine::new(config).unwrap();

    let compiled = Arc::new(engine.compile_json(source_json()).unwrap());
    let actual_books = compiled.search("bench", 1).unwrap().len();
    assert_eq!(actual_books, 80, "benchmark fixture must stay parseable");

    measure("compile_search_source", iterations / 2 + 1, || {
        let source = engine.compile_json(source_json()).unwrap();
        assert!(source.report().issues.is_empty());
    });

    measure("parse_html_8kb", iterations * 4, || {
        let body = ParsedBody::parse(&html);
        assert!(body.as_html().is_some());
    });

    measure("search_pipeline_80_books", iterations, || {
        let books = compiled.search("bench", 1).unwrap();
        assert_eq!(books.len(), 80);
    });

    let source_for_bytes = Arc::new(
        Engine::new(
            Config::default().with_host(HostBridge::new().with_transport(Arc::new(
                FixtureTransport {
                    body: "x".repeat(4096),
                },
            ))),
        )
        .unwrap()
        .compile_json(source_json())
        .unwrap(),
    );
    measure(
        "http_host_transport_4kb",
        iterations * 4,
        || match source_for_bytes.fetch_bytes("/bytes") {
            Ok(bytes) => assert_eq!(bytes.body.len(), 4096),
            Err(error) => panic!("unexpected fixture error: {error}"),
        },
    );

    let js_engine = Engine::new(
        Config::default().with_host(HostBridge::new().with_transport(Arc::new(FixtureTransport {
            body: r#"<html><body><div class="book"><a class="name" href="/book/1">Book 1</a></div></body></html>"#.to_string(),
        }))),
    )
    .unwrap();
    let js_source = Arc::new(
        js_engine
            .compile_json(
                r#"{
                    "bookSourceName": "bench-js",
                    "bookSourceUrl": "http://bench.test",
                    "searchUrl": "/search?q={{key}}&page={{page}}",
                    "ruleSearch": {
                        "bookList": "div.book",
                        "name": "@js:'Book ' + page",
                        "bookUrl": "a.name@href"
                    }
                }"#,
            )
            .unwrap(),
    );
    assert_eq!(js_source.search("bench", 1).unwrap().len(), 1);
    measure("search_js_rule", iterations / 5 + 1, || {
        let books = js_source.search("bench", 1).unwrap();
        assert_eq!(books.len(), 1);
    });

    let dom_js_engine = Engine::new(Config::default().with_host(
        HostBridge::new().with_transport(Arc::new(FixtureTransport { body: html.clone() })),
    ))
    .unwrap();
    let dom_js_source = Arc::new(
        dom_js_engine
            .compile_json(
                r#"{
                    "bookSourceName": "bench-js-dom",
                    "bookSourceUrl": "http://bench.test",
                    "searchUrl": "/search?q={{key}}&page={{page}}",
                    "ruleSearch": {
                        "bookList": "body",
                        "name": "@js:String(result.select('div.book').size())",
                        "bookUrl": "a.name@href"
                    }
                }"#,
            )
            .unwrap(),
    );
    assert_eq!(dom_js_source.search("bench", 1).unwrap()[0].name, "80");
    measure("search_js_dom_query_80_books", iterations / 5 + 1, || {
        let books = dom_js_source.search("bench", 1).unwrap();
        assert_eq!(books.len(), 1);
    });
}
