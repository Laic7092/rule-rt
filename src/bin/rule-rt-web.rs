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
    Book(Box<rule_rt::CompiledSource>),
    Rss(Box<rule_rt::CompiledRssSource>),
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
    headers: Vec<(String, String)>,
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
    let mut headers = Vec::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim().to_string();
            let value = value.trim().to_string();
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.parse().unwrap_or(0);
            }
            headers.push((name, value));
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
    Ok(Request {
        method,
        path,
        headers,
        body,
    })
}

fn respond(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn respond_with_headers(
    stream: &mut TcpStream,
    status: &str,
    extra_headers: &[(String, String)],
    body: &[u8],
) -> std::io::Result<()> {
    let mut header = format!("HTTP/1.1 {status}\r\n");
    for (name, value) in extra_headers {
        header.push_str(name);
        header.push_str(": ");
        header.push_str(value);
        header.push_str("\r\n");
    }
    header.push_str(&format!(
        "Content-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    ));
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn parse_query(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decode(key), percent_decode(value))
        })
        .collect()
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        match bytes[idx] {
            b'%' if idx + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[idx + 1..idx + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(value) => {
                        out.push(value);
                        idx += 3;
                    }
                    Err(_) => {
                        out.push(bytes[idx]);
                        idx += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                idx += 1;
            }
            value => {
                out.push(value);
                idx += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query_param<'a>(params: &'a [(String, String)], key: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
}

fn header_value<'a>(headers: &'a [(String, String)], key: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, value)| value.as_str())
}

fn json_response(stream: &mut TcpStream, value: Value) {
    let body = serde_json::to_vec(&value)
        .unwrap_or_else(|_| b"{\"ok\":false,\"error\":\"serialize\"}".to_vec());
    let _ = respond(stream, "200 OK", "application/json; charset=utf-8", &body);
}

fn handle(mut stream: TcpStream, state: &Shared) -> std::io::Result<()> {
    let request = read_request(stream.try_clone()?)?;
    if request.method == "GET" && (request.path == "/" || request.path == "/index.html") {
        return respond(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            INDEX_HTML.as_bytes(),
        );
    }
    if request.method == "GET" && (request.path == "/media" || request.path.starts_with("/media?"))
    {
        let (_, query) = request
            .path
            .split_once('?')
            .unwrap_or((request.path.as_str(), ""));
        let params = parse_query(query);
        let result = media_proxy(&params, &request.headers, state);
        return match result {
            Ok((status, headers, body)) => {
                respond_with_headers(&mut stream, &status, &headers, &body)
            }
            Err(error) => {
                let body = format!("media proxy error: {error}");
                respond_with_headers(
                    &mut stream,
                    "502 Bad Gateway",
                    &[(
                        "Content-Type".to_string(),
                        "text/plain; charset=utf-8".to_string(),
                    )],
                    body.as_bytes(),
                )
            }
        };
    }
    if request.method != "POST" {
        return respond(&mut stream, "404 Not Found", "text/plain", b"not found");
    }
    let payload: Value = match serde_json::from_slice(&request.body) {
        Ok(value) => value,
        Err(error) => {
            json_response(
                &mut stream,
                json!({"ok": false, "error": format!("invalid JSON: {error}")}),
            );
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

type MediaProxyResult = Result<(String, Vec<(String, String)>, Vec<u8>), String>;

fn media_proxy(
    params: &[(String, String)],
    request_headers: &[(String, String)],
    state: &Shared,
) -> MediaProxyResult {
    let url = query_param(params, "url")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "missing media url".to_string())?;
    let referer = query_param(params, "referer").unwrap_or("");
    let mut extra = serde_json::Map::new();
    if let Some(raw) = query_param(params, "headers").filter(|value| !value.is_empty()) {
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw) {
            for (key, value) in map {
                if let Some(text) = value.as_str() {
                    extra.insert(key, Value::String(text.to_string()));
                }
            }
        }
    }
    if !referer.is_empty() {
        extra.insert("Referer".to_string(), Value::String(referer.to_string()));
    }
    if let Some(range) = header_value(request_headers, "range") {
        extra.insert("Range".to_string(), Value::String(range.to_string()));
    }
    let combined = if extra.is_empty() {
        url.to_string()
    } else {
        let options = serde_json::json!({"headers": Value::Object(extra)});
        format!("{url},{}", options)
    };
    let guard = state
        .lock()
        .map_err(|_| "state lock poisoned".to_string())?;
    let Active::Book(source) = guard.active.as_ref().ok_or("load a book source first")? else {
        return Err("active source is not a book source".to_string());
    };
    let fetched = source
        .fetch_bytes(&combined)
        .map_err(|error| error.to_string())?;
    let status = match fetched.status {
        200 => "200 OK".to_string(),
        206 => "206 Partial Content".to_string(),
        301 => "301 Moved Permanently".to_string(),
        302 => "302 Found".to_string(),
        304 => "304 Not Modified".to_string(),
        400 => "400 Bad Request".to_string(),
        403 => "403 Forbidden".to_string(),
        404 => "404 Not Found".to_string(),
        416 => "416 Range Not Satisfiable".to_string(),
        code if code >= 400 => format!("{code} Error"),
        _ => "200 OK".to_string(),
    };
    let mut headers = Vec::new();
    for name in ["content-type", "content-range", "accept-ranges"] {
        if let Some((_, value)) = fetched
            .headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
        {
            if name == "content-type" {
                headers.push(("Content-Type".to_string(), value.clone()));
            } else if name == "content-range" {
                headers.push(("Content-Range".to_string(), value.clone()));
            } else if name == "accept-ranges" {
                headers.push(("Accept-Ranges".to_string(), value.clone()));
            }
        }
    }
    if !headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("content-type"))
    {
        headers.push((
            "Content-Type".to_string(),
            "application/octet-stream".to_string(),
        ));
    }
    if !headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("accept-ranges"))
    {
        headers.push(("Accept-Ranges".to_string(), "bytes".to_string()));
    }
    if let Some(filename) = query_param(params, "filename")
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let safe: String = filename
            .chars()
            .filter(|ch| !matches!(ch, '\r' | '\n' | '"' | '\\'))
            .collect();
        headers.push((
            "Content-Disposition".to_string(),
            format!("attachment; filename=\"{safe}\""),
        ));
    }
    Ok((status, headers, fetched.body))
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
            let source = engine()?
                .compile_json(raw)
                .map_err(|error| error.to_string())?;
            let report =
                serde_json::to_value(source.report()).map_err(|error| error.to_string())?;
            let name = source.source().book_source_name.clone();
            let url = source.source().book_source_url.clone();
            let kind = source.source_type();
            let media_config = source.media_config();
            let mut guard = state
                .lock()
                .map_err(|_| "state lock poisoned".to_string())?;
            guard.active = Some(Active::Book(Box::new(source)));
            Ok(json!({
                "name": name,
                "url": url,
                "kind": kind,
                "mediaConfig": media_config,
                "report": report,
            }))
        }
        "/api/rss/load" => {
            let raw = field_str(payload, "raw")?;
            let source = engine()?
                .compile_rss_json(raw)
                .map_err(|error| error.to_string())?;
            let report =
                serde_json::to_value(source.report()).map_err(|error| error.to_string())?;
            let name = source.source().source_name.clone();
            let url = source.source().source_url.clone();
            let mut guard = state
                .lock()
                .map_err(|_| "state lock poisoned".to_string())?;
            guard.active = Some(Active::Rss(Box::new(source)));
            Ok(json!({"name": name, "url": url, "report": report}))
        }
        "/api/book/media_config" => {
            let guard = state
                .lock()
                .map_err(|_| "state lock poisoned".to_string())?;
            let Active::Book(source) = guard.active.as_ref().ok_or("load a book source first")?
            else {
                return Err("active source is not a book source".to_string());
            };
            to_value(source.media_config())
        }
        "/api/book/download" => {
            let book: Book =
                parse_json(payload.get("book").cloned().unwrap_or(Value::Null), "book")?;
            let guard = state
                .lock()
                .map_err(|_| "state lock poisoned".to_string())?;
            let Active::Book(source) = guard.active.as_ref().ok_or("load a book source first")?
            else {
                return Err("active source is not a book source".to_string());
            };
            source
                .download_resources(&book)
                .map_err(|error| error.to_string())
                .and_then(to_value)
        }
        "/api/book/search" => {
            let key = payload.get("key").and_then(Value::as_str).unwrap_or("");
            let page = field_i32(payload, "page", 1);
            let guard = state
                .lock()
                .map_err(|_| "state lock poisoned".to_string())?;
            let Active::Book(source) = guard.active.as_ref().ok_or("load a book source first")?
            else {
                return Err("active source is not a book source".to_string());
            };
            source
                .search(key, page)
                .map_err(|error| error.to_string())
                .and_then(to_value)
        }
        "/api/book/explore_entries" => {
            let guard = state
                .lock()
                .map_err(|_| "state lock poisoned".to_string())?;
            let Active::Book(source) = guard.active.as_ref().ok_or("load a book source first")?
            else {
                return Err("active source is not a book source".to_string());
            };
            source
                .explore_entries()
                .map_err(|error| error.to_string())
                .and_then(to_value)
        }
        "/api/book/explore" => {
            let entry: ExploreEntry = parse_json(
                payload.get("entry").cloned().unwrap_or(Value::Null),
                "entry",
            )?;
            let page = field_i32(payload, "page", 1);
            let guard = state
                .lock()
                .map_err(|_| "state lock poisoned".to_string())?;
            let Active::Book(source) = guard.active.as_ref().ok_or("load a book source first")?
            else {
                return Err("active source is not a book source".to_string());
            };
            source
                .explore(&entry, page)
                .map_err(|error| error.to_string())
                .and_then(to_value)
        }
        "/api/book/info" => {
            let book_url = field_str(payload, "bookUrl")?;
            let guard = state
                .lock()
                .map_err(|_| "state lock poisoned".to_string())?;
            let Active::Book(source) = guard.active.as_ref().ok_or("load a book source first")?
            else {
                return Err("active source is not a book source".to_string());
            };
            source
                .info(book_url)
                .map_err(|error| error.to_string())
                .and_then(to_value)
        }
        "/api/book/toc" => {
            let book: Book =
                parse_json(payload.get("book").cloned().unwrap_or(Value::Null), "book")?;
            let guard = state
                .lock()
                .map_err(|_| "state lock poisoned".to_string())?;
            let Active::Book(source) = guard.active.as_ref().ok_or("load a book source first")?
            else {
                return Err("active source is not a book source".to_string());
            };
            source
                .toc_outcome(&book)
                .map_err(|error| error.to_string())
                .and_then(to_value)
        }
        "/api/book/content" => {
            let book: Book =
                parse_json(payload.get("book").cloned().unwrap_or(Value::Null), "book")?;
            let chapter: Chapter = parse_json(
                payload.get("chapter").cloned().unwrap_or(Value::Null),
                "chapter",
            )?;
            let guard = state
                .lock()
                .map_err(|_| "state lock poisoned".to_string())?;
            let Active::Book(source) = guard.active.as_ref().ok_or("load a book source first")?
            else {
                return Err("active source is not a book source".to_string());
            };
            source
                .content_outcome(&book, &chapter)
                .map_err(|error| error.to_string())
                .and_then(to_value)
        }
        "/api/book/review_summary" => {
            let book: Book =
                parse_json(payload.get("book").cloned().unwrap_or(Value::Null), "book")?;
            let chapter: Chapter = parse_json(
                payload.get("chapter").cloned().unwrap_or(Value::Null),
                "chapter",
            )?;
            let guard = state
                .lock()
                .map_err(|_| "state lock poisoned".to_string())?;
            let Active::Book(source) = guard.active.as_ref().ok_or("load a book source first")?
            else {
                return Err("active source is not a book source".to_string());
            };
            source
                .review_summary(&book, &chapter)
                .map_err(|error| error.to_string())
                .and_then(to_value)
        }
        "/api/book/review_detail" => {
            let book: Book =
                parse_json(payload.get("book").cloned().unwrap_or(Value::Null), "book")?;
            let chapter: Chapter = parse_json(
                payload.get("chapter").cloned().unwrap_or(Value::Null),
                "chapter",
            )?;
            let para_index = payload
                .get("paraIndex")
                .and_then(Value::as_str)
                .unwrap_or("1");
            let para_data = payload
                .get("paraData")
                .and_then(Value::as_str)
                .unwrap_or("");
            let page = payload.get("page").and_then(Value::as_str).unwrap_or("1");
            let guard = state
                .lock()
                .map_err(|_| "state lock poisoned".to_string())?;
            let Active::Book(source) = guard.active.as_ref().ok_or("load a book source first")?
            else {
                return Err("active source is not a book source".to_string());
            };
            source
                .review_detail(&book, &chapter, para_index, para_data, page)
                .map_err(|error| error.to_string())
                .and_then(to_value)
        }
        "/api/rss/entries" => {
            let guard = state
                .lock()
                .map_err(|_| "state lock poisoned".to_string())?;
            let Active::Rss(source) = guard.active.as_ref().ok_or("load an RSS source first")?
            else {
                return Err("active source is not an RSS source".to_string());
            };
            source
                .sort_entries()
                .map_err(|error| error.to_string())
                .and_then(to_value)
        }
        "/api/rss/articles" => {
            let page = field_i32(payload, "page", 1);
            let key = payload
                .get("key")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty());
            let guard = state
                .lock()
                .map_err(|_| "state lock poisoned".to_string())?;
            let Active::Rss(source) = guard.active.as_ref().ok_or("load an RSS source first")?
            else {
                return Err("active source is not an RSS source".to_string());
            };
            let feed = if let Some(entry) = payload.get("entry").filter(|value| value.is_object()) {
                let entry: ExploreEntry = parse_json(entry.clone(), "entry")?;
                source.articles_for_entry(&entry, page, key)
            } else {
                let sort_name = payload
                    .get("sortName")
                    .and_then(Value::as_str)
                    .unwrap_or("默认");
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
            let article: RssArticle = parse_json(
                payload.get("article").cloned().unwrap_or(Value::Null),
                "article",
            )?;
            let guard = state
                .lock()
                .map_err(|_| "state lock poisoned".to_string())?;
            let Active::Rss(source) = guard.active.as_ref().ok_or("load an RSS source first")?
            else {
                return Err("active source is not an RSS source".to_string());
            };
            source
                .content(&article)
                .map_err(|error| error.to_string())
                .map(Value::String)
        }
        "/api/import" => {
            let text = field_str(payload, "text")?;
            let source = if rule_rt::is_remote(text) {
                fetch_remote_text(text)?
            } else {
                text.to_string()
            };
            let imported = engine()?
                .import_text(&source)
                .map_err(|error| error.to_string())?;
            to_value(imported)
        }
        "/api/replace" => {
            let text = field_str(payload, "text")?;
            let rules_value = payload.get("rules").cloned().unwrap_or(Value::Null);
            let rules: Vec<ReplaceRule> = if let Some(raw) = rules_value.as_str() {
                serde_json::from_str(raw)
                    .map_err(|error| format!("invalid replace rules: {error}"))?
            } else {
                parse_json(rules_value, "replace rules")?
            };
            let context: ReplaceContext = parse_json(
                payload.get("context").cloned().unwrap_or_else(|| json!({})),
                "replace context",
            )?;
            let target = match payload
                .get("target")
                .and_then(Value::as_str)
                .unwrap_or("content")
            {
                "title" => ReplaceTarget::Title,
                _ => ReplaceTarget::Content,
            };
            let outcome = engine()?.replace_text(text, &rules, &context, target);
            to_value(outcome)
        }
        other => Err(format!("unknown endpoint: {other}")),
    }
}
