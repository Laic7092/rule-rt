//! Local web UI for manually exercising the engine pipeline.
//!
//! Usage:
//!   cargo run --bin rule-rt-web
//!   cargo run --bin rule-rt-web -- 8787
//!
//! Then open http://127.0.0.1:8787/

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use rule_rt::{
    Book, Chapter, Config, Engine, ExploreEntry, ReplaceContext, ReplaceRule, ReplaceTarget,
    RssArticle,
};
use serde::Serialize;
use serde_json::{json, Value};

const INDEX_HTML: &str = include_str!("web_ui.html");

enum Active {
    Book(rule_rt::CompiledSource),
    Rss(rule_rt::CompiledRssSource),
}

struct State {
    active: Option<Active>,
}

type Shared = Arc<Mutex<State>>;

fn main() -> ExitCode {
    let port: u16 = std::env::args()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(8787);
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("failed to bind 127.0.0.1:{port}: {error}");
            return ExitCode::FAILURE;
        }
    };
    println!("rule-rt web UI: http://127.0.0.1:{port}/");
    let state: Shared = Arc::new(Mutex::new(State { active: None }));
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let state = Arc::clone(&state);
                std::thread::spawn(move || {
                    if let Err(error) = handle(stream, &state) {
                        eprintln!("request error: {error}");
                    }
                });
            }
            Err(error) => eprintln!("accept error: {error}"),
        }
    }
    ExitCode::SUCCESS
}

struct Request {
    method: String,
    path: String,
    body: Vec<u8>,
}

fn read_request(mut stream: TcpStream) -> std::io::Result<Request> {
    stream.set_read_timeout(Some(std::time::Duration::from_secs(30)))?;
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        if let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "incomplete request",
            ));
        }
        buffer.extend_from_slice(&chunk[..n]);
        if buffer.len() > 64 * 1024 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "request too large",
            ));
        }
    };
    let head = String::from_utf8_lossy(&buffer[..header_end]);
    let mut lines = head.lines();
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("/").to_string();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse().unwrap_or(0);
            }
        }
    }
    let mut body = buffer[header_end..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_length);
    Ok(Request { method, path, body })
}

fn respond(stream: &mut TcpStream, status: &str, content_type: &str, body: &[u8]) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn json_response(stream: &mut TcpStream, value: Value) {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{\"ok\":false,\"error\":\"serialize\"}".to_vec());
    let _ = respond(stream, "200 OK", "application/json; charset=utf-8", &body);
}

fn handle(mut stream: TcpStream, state: &Shared) -> std::io::Result<()> {
    let request = read_request(stream.try_clone()?)?;
    if request.method == "GET" && (request.path == "/" || request.path == "/index.html") {
        return respond(&mut stream, "200 OK", "text/html; charset=utf-8", INDEX_HTML.as_bytes());
    }
    if request.method != "POST" {
        return respond(&mut stream, "404 Not Found", "text/plain", b"not found");
    }
    let payload: Value = match serde_json::from_slice(&request.body) {
        Ok(value) => value,
        Err(error) => {
            json_response(&mut stream, json!({"ok": false, "error": format!("invalid JSON: {error}")}));
            return Ok(());
        }
    };
    let result = dispatch(&request.path, &payload, state);
    match result {
        Ok(data) => json_response(&mut stream, json!({"ok": true, "data": data})),
        Err(error) => json_response(&mut stream, json!({"ok": false, "error": error})),
    }
    Ok(())
}

fn engine() -> Result<Engine, String> {
    Engine::new(Config::default()).map_err(|error| error.to_string())
}

#[cfg(feature = "http")]
fn fetch_remote_text(url: &str) -> Result<String, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(25))
        .user_agent("rule-rt-web")
        .build()
        .map_err(|error| format!("HTTP client: {error}"))?;
    let response = client
        .get(url)
        .send()
        .map_err(|error| format!("fetch {url}: {error}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("fetch {url}: HTTP {status}"));
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let bytes = response
        .bytes()
        .map_err(|error| format!("read {url}: {error}"))?;
    rule_rt::decode_bytes(&bytes, content_type.as_deref()).map_err(|error| error.to_string())
}

#[cfg(not(feature = "http"))]
fn fetch_remote_text(_url: &str) -> Result<String, String> {
    Err("remote import requires the `http` feature".to_string())
}

fn field_str<'a>(payload: &'a Value, key: &str) -> Result<&'a str, String> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string field `{key}`"))
}

fn field_i32(payload: &Value, key: &str, default: i32) -> i32 {
    payload
        .get(key)
        .and_then(Value::as_i64)
        .map(|value| value as i32)
        .unwrap_or(default)
}

fn parse_json<T: serde::de::DeserializeOwned>(value: Value, what: &str) -> Result<T, String> {
    serde_json::from_value(value).map_err(|error| format!("invalid {what}: {error}"))
}

fn to_value<T: Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

fn dispatch(path: &str, payload: &Value, state: &Shared) -> Result<Value, String> {
    match path {
        "/api/book/load" => {
            let raw = field_str(payload, "raw")?;
            let source = engine()?.compile_json(raw).map_err(|error| error.to_string())?;
            let report = serde_json::to_value(source.report()).map_err(|error| error.to_string())?;
            let name = source.source().book_source_name.clone();
            let url = source.source().book_source_url.clone();
            let kind = source.source_type();
            let mut guard = state.lock().map_err(|_| "state lock poisoned".to_string())?;
            guard.active = Some(Active::Book(source));
            Ok(json!({"name": name, "url": url, "kind": kind, "report": report}))
        }
        "/api/rss/load" => {
            let raw = field_str(payload, "raw")?;
            let source = engine()?.compile_rss_json(raw).map_err(|error| error.to_string())?;
            let report = serde_json::to_value(source.report()).map_err(|error| error.to_string())?;
            let name = source.source().source_name.clone();
            let url = source.source().source_url.clone();
            let mut guard = state.lock().map_err(|_| "state lock poisoned".to_string())?;
            guard.active = Some(Active::Rss(source));
            Ok(json!({"name": name, "url": url, "report": report}))
        }
        "/api/book/search" => {
            let key = payload.get("key").and_then(Value::as_str).unwrap_or("");
            let page = field_i32(payload, "page", 1);
            let guard = state.lock().map_err(|_| "state lock poisoned".to_string())?;
            let Active::Book(source) = guard.active.as_ref().ok_or("load a book source first")? else {
                return Err("active source is not a book source".to_string());
            };
            source.search(key, page).map_err(|error| error.to_string()).and_then(to_value)
        }
        "/api/book/explore_entries" => {
            let guard = state.lock().map_err(|_| "state lock poisoned".to_string())?;
            let Active::Book(source) = guard.active.as_ref().ok_or("load a book source first")? else {
                return Err("active source is not a book source".to_string());
            };
            source.explore_entries().map_err(|error| error.to_string()).and_then(to_value)
        }
        "/api/book/explore" => {
            let entry: ExploreEntry = parse_json(payload.get("entry").cloned().unwrap_or(Value::Null), "entry")?;
            let page = field_i32(payload, "page", 1);
            let guard = state.lock().map_err(|_| "state lock poisoned".to_string())?;
            let Active::Book(source) = guard.active.as_ref().ok_or("load a book source first")? else {
                return Err("active source is not a book source".to_string());
            };
            source.explore(&entry, page).map_err(|error| error.to_string()).and_then(to_value)
        }
        "/api/book/info" => {
            let book_url = field_str(payload, "bookUrl")?;
            let guard = state.lock().map_err(|_| "state lock poisoned".to_string())?;
            let Active::Book(source) = guard.active.as_ref().ok_or("load a book source first")? else {
                return Err("active source is not a book source".to_string());
            };
            source.info(book_url).map_err(|error| error.to_string()).and_then(to_value)
        }
        "/api/book/toc" => {
            let book: Book = parse_json(payload.get("book").cloned().unwrap_or(Value::Null), "book")?;
            let guard = state.lock().map_err(|_| "state lock poisoned".to_string())?;
            let Active::Book(source) = guard.active.as_ref().ok_or("load a book source first")? else {
                return Err("active source is not a book source".to_string());
            };
            source.toc_outcome(&book).map_err(|error| error.to_string()).and_then(to_value)
        }
        "/api/book/content" => {
            let book: Book = parse_json(payload.get("book").cloned().unwrap_or(Value::Null), "book")?;
            let chapter: Chapter = parse_json(payload.get("chapter").cloned().unwrap_or(Value::Null), "chapter")?;
            let guard = state.lock().map_err(|_| "state lock poisoned".to_string())?;
            let Active::Book(source) = guard.active.as_ref().ok_or("load a book source first")? else {
                return Err("active source is not a book source".to_string());
            };
            source.content_outcome(&book, &chapter).map_err(|error| error.to_string()).and_then(to_value)
        }
        "/api/book/review_summary" => {
            let book: Book = parse_json(payload.get("book").cloned().unwrap_or(Value::Null), "book")?;
            let chapter: Chapter = parse_json(payload.get("chapter").cloned().unwrap_or(Value::Null), "chapter")?;
            let guard = state.lock().map_err(|_| "state lock poisoned".to_string())?;
            let Active::Book(source) = guard.active.as_ref().ok_or("load a book source first")? else {
                return Err("active source is not a book source".to_string());
            };
            source.review_summary(&book, &chapter).map_err(|error| error.to_string()).and_then(to_value)
        }
        "/api/book/review_detail" => {
            let book: Book = parse_json(payload.get("book").cloned().unwrap_or(Value::Null), "book")?;
            let chapter: Chapter = parse_json(payload.get("chapter").cloned().unwrap_or(Value::Null), "chapter")?;
            let para_index = payload.get("paraIndex").and_then(Value::as_str).unwrap_or("1");
            let para_data = payload.get("paraData").and_then(Value::as_str).unwrap_or("");
            let page = payload.get("page").and_then(Value::as_str).unwrap_or("1");
            let guard = state.lock().map_err(|_| "state lock poisoned".to_string())?;
            let Active::Book(source) = guard.active.as_ref().ok_or("load a book source first")? else {
                return Err("active source is not a book source".to_string());
            };
            source
                .review_detail(&book, &chapter, para_index, para_data, page)
                .map_err(|error| error.to_string())
                .and_then(to_value)
        }
        "/api/rss/entries" => {
            let guard = state.lock().map_err(|_| "state lock poisoned".to_string())?;
            let Active::Rss(source) = guard.active.as_ref().ok_or("load an RSS source first")? else {
                return Err("active source is not an RSS source".to_string());
            };
            source.sort_entries().map_err(|error| error.to_string()).and_then(to_value)
        }
        "/api/rss/articles" => {
            let page = field_i32(payload, "page", 1);
            let key = payload.get("key").and_then(Value::as_str).filter(|value| !value.is_empty());
            let guard = state.lock().map_err(|_| "state lock poisoned".to_string())?;
            let Active::Rss(source) = guard.active.as_ref().ok_or("load an RSS source first")? else {
                return Err("active source is not an RSS source".to_string());
            };
            let feed = if let Some(entry) = payload.get("entry").filter(|value| value.is_object()) {
                let entry: ExploreEntry = parse_json(entry.clone(), "entry")?;
                source.articles_for_entry(&entry, page, key)
            } else {
                let sort_name = payload.get("sortName").and_then(Value::as_str).unwrap_or("默认");
                let sort_url = payload
                    .get("sortUrl")
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty())
                    .or_else(|| source.source().sort_url.as_deref())
                    .unwrap_or("");
                source.articles(sort_name, sort_url, page, key)
            };
            feed.map_err(|error| error.to_string()).and_then(to_value)
        }
        "/api/rss/content" => {
            let article: RssArticle = parse_json(payload.get("article").cloned().unwrap_or(Value::Null), "article")?;
            let guard = state.lock().map_err(|_| "state lock poisoned".to_string())?;
            let Active::Rss(source) = guard.active.as_ref().ok_or("load an RSS source first")? else {
                return Err("active source is not an RSS source".to_string());
            };
            source.content(&article).map_err(|error| error.to_string()).map(Value::String)
        }
        "/api/import" => {
            let text = field_str(payload, "text")?;
            let source = if rule_rt::is_remote(text) {
                fetch_remote_text(text)?
            } else {
                text.to_string()
            };
            let imported = engine()?.import_text(&source).map_err(|error| error.to_string())?;
            to_value(imported)
        }
        "/api/replace" => {
            let text = field_str(payload, "text")?;
            let rules_value = payload.get("rules").cloned().unwrap_or(Value::Null);
            let rules: Vec<ReplaceRule> = if let Some(raw) = rules_value.as_str() {
                serde_json::from_str(raw).map_err(|error| format!("invalid replace rules: {error}"))?
            } else {
                parse_json(rules_value, "replace rules")?
            };
            let context: ReplaceContext = parse_json(
                payload.get("context").cloned().unwrap_or_else(|| json!({})),
                "replace context",
            )?;
            let target = match payload.get("target").and_then(Value::as_str).unwrap_or("content") {
                "title" => ReplaceTarget::Title,
                _ => ReplaceTarget::Content,
            };
            let outcome = engine()?
                .replace_text(text, &rules, &context, target);
            to_value(outcome)
        }
        other => Err(format!("unknown endpoint: {other}")),
    }
}
