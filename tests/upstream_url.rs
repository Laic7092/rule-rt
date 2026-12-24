use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use rule_rt::{Config, Engine};

#[derive(Debug, Clone)]
struct CapturedRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

fn serve(captured: Arc<Mutex<Vec<CapturedRequest>>>) -> (u16, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        for stream in listener.incoming().take(64) {
            let Ok(mut stream) = stream else { continue };
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let header_end = loop {
                let read = stream.read(&mut chunk).unwrap_or(0);
                if read == 0 {
                    break None;
                }
                buf.extend_from_slice(&chunk[..read]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break Some(pos + 4);
                }
            };
            let Some(header_end) = header_end else {
                continue;
            };
            let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
            let mut lines = head.lines();
            let first = lines.next().unwrap_or("");
            let mut parts = first.split_whitespace();
            let method = parts.next().unwrap_or("GET").to_string();
            let path = parts.next().unwrap_or("/").to_string();
            let mut headers = HashMap::new();
            for line in lines {
                if let Some((name, value)) = line.split_once(':') {
                    headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
                }
            }
            let content_length = headers
                .get("content-length")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0);
            while buf.len() < header_end + content_length {
                let read = stream.read(&mut chunk).unwrap_or(0);
                if read == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..read]);
            }
            let body = String::from_utf8_lossy(
                &buf[header_end..(header_end + content_length).min(buf.len())],
            )
            .to_string();
            captured.lock().unwrap().push(CapturedRequest {
                method: method.clone(),
                path: path.clone(),
                headers: headers.clone(),
                body,
            });

            if path.starts_with("/redirect") {
                let header = "HTTP/1.1 302 Found\r\nLocation: /final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(header.as_bytes());
                continue;
            }
            let (content_type, response_body) = if path.starts_with("/js-href") {
                (
                    "text/html; charset=utf-8",
                    r#"<html><body><div class="book"><a href="javascript:void(0)">Book</a></div></body></html>"#
                        .to_string(),
                )
            } else if path.starts_with("/bodyjs") {
                (
                    "text/html; charset=utf-8",
                    r#"<html><body><div class="book"><a href="/b">ORIGIN</a></div></body></html>"#
                        .to_string(),
                )
            } else if path.starts_with("/xml-prefixed") {
                (
                    "application/xml; charset=utf-8",
                    r#"<?xml version="1.0"?><books><book><name>X</name></book></books>"#
                        .to_string(),
                )
            } else if path.starts_with("/xml") {
                (
                    "application/xml; charset=utf-8",
                    r#"<books><book><name>X</name></book></books>"#.to_string(),
                )
            } else {
                (
                    "text/html; charset=utf-8",
                    r#"<html><body><div class="book"><a href="/book/1">Book</a></div></body></html>"#
                        .to_string(),
                )
            };
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                response_body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(response_body.as_bytes());
        }
    });
    (port, handle)
}

fn source_json(port: u16, search_url: &str, rule_search: serde_json::Value) -> String {
    serde_json::json!({
        "bookSourceName": "url-option-test",
        "bookSourceUrl": format!("http://127.0.0.1:{port}"),
        "searchUrl": search_url,
        "ruleSearch": rule_search,
    })
    .to_string()
}

fn default_search_rule() -> serde_json::Value {
    serde_json::json!({
        "bookList": "div.book",
        "name": "a@text",
        "bookUrl": "a@href"
    })
}

fn compile(port: u16, search_url: &str, rule_search: serde_json::Value) -> rule_rt::CompiledSource {
    Engine::new(Config::default())
        .unwrap()
        .compile_json(&source_json(port, search_url, rule_search))
        .unwrap()
}

#[test]
fn url_options_lenient_parsing_method_body_headers_and_encoding() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured.clone());

    // Lenient URL option and headers-string parsing, invalid method falls back
    // to GET, invalid followRedirects/webView values follow upstream semantics.
    let search_url = "/redirect,{'method':'PUT','followRedirects':2,'webView':'false','timeout':1.5,'headers':\"{'X-Lenient':'yes'}\"}";
    let source = compile(port, search_url, default_search_rule());
    let books = source.search("x", 1).unwrap();
    assert_eq!(books.len(), 1);
    {
        let requests = captured.lock().unwrap();
        assert_eq!(requests.len(), 2, "{requests:?}");
        let first = requests
            .iter()
            .find(|request| request.path == "/redirect")
            .unwrap();
        assert_eq!(first.method, "GET");
        assert_eq!(
            first.headers.get("x-lenient").map(String::as_str),
            Some("yes")
        );
        assert!(requests.iter().any(|request| request.path == "/final"));
    }

    // POST body looks like fields but has no '=': upstream still form-encodes
    // it (space -> '+').
    let source = compile(
        port,
        "/final,{'method':'post','body':'a b'}",
        default_search_rule(),
    );
    assert_eq!(source.search("x", 1).unwrap().len(), 1);
    {
        let requests = captured.lock().unwrap();
        let request = requests
            .iter()
            .rev()
            .find(|request| request.method == "POST")
            .unwrap();
        assert_eq!(request.body, "a+b");
        assert_eq!(
            request.headers.get("content-type").map(String::as_str),
            Some("application/x-www-form-urlencoded")
        );
    }

    // JSON body object gets the upstream postJson media type.
    let source = compile(
        port,
        "/final,{'method':'POST','body':{'x':1},'headers':\"{'X-Test':'1'}\"}",
        default_search_rule(),
    );
    assert_eq!(source.search("x", 1).unwrap().len(), 1);
    {
        let requests = captured.lock().unwrap();
        let request = requests
            .iter()
            .rev()
            .find(|request| request.headers.get("x-test").is_some())
            .unwrap();
        assert_eq!(request.method, "POST");
        assert_eq!(request.body, "{\"x\":1}");
        assert_eq!(
            request.headers.get("content-type").map(String::as_str),
            Some("application/json; charset=UTF-8")
        );
    }

    // Default form encoding URL-encodes the whole component when any character
    // needs encoding, including existing percent signs.
    let source = compile(
        port,
        "/final,{'method':'POST','body':'q=a%20b c'}",
        default_search_rule(),
    );
    assert_eq!(source.search("x", 1).unwrap().len(), 1);
    {
        let requests = captured.lock().unwrap();
        let request = requests.last().unwrap();
        assert_eq!(request.body, "q=a%2520b+c", "{request:?}");
    }

    // charset "escape" uses JavaScript escape semantics for form fields.
    let source = compile(
        port,
        "/final,{'method':'POST','charset':'escape','body':'s=中 文'}",
        default_search_rule(),
    );
    assert_eq!(source.search("x", 1).unwrap().len(), 1);
    {
        let requests = captured.lock().unwrap();
        let request = requests.last().unwrap();
        assert_eq!(request.body, "s=%u4e2d%20%u6587", "{request:?}");
    }

    // javascript: URLs resolve to empty like NetworkUtils.getAbsoluteURL.
    let source = compile(
        port,
        "/js-href",
        serde_json::json!({
            "bookList": "div.book",
            "name": "a@text",
            "bookUrl": "a@href"
        }),
    );
    let books = source.search("x", 1).unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].book_url, "");

    // GET request options do not send a body or content-type.
    let source = compile(port, "/final,{'body':'a=1'}", default_search_rule());
    assert_eq!(source.search("x", 1).unwrap().len(), 1);
    {
        let requests = captured.lock().unwrap();
        let request = requests.last().unwrap();
        assert_eq!(request.method, "GET");
        assert!(request.body.is_empty());
        assert!(!request.headers.contains_key("content-type"));
    }
}

#[test]
fn url_option_js_and_body_js_receive_origin_base_url() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured.clone());

    let source = compile(
        port,
        "/redirect,{'js':\"baseUrl + '/rewritten'\"}",
        default_search_rule(),
    );
    assert_eq!(source.search("x", 1).unwrap().len(), 1);
    {
        let requests = captured.lock().unwrap();
        assert!(requests.iter().any(|request| request.path == "/rewritten"));
    }

    let source = compile(
        port,
        "/bodyjs,{'bodyJs':\"result.replace('ORIGIN', baseUrl)\"}",
        default_search_rule(),
    );
    let books = source.search("x", 1).unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, format!("http://127.0.0.1:{port}"));
}

#[test]
fn xml_content_type_without_declaration_gets_one_xml_prefix_only() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured.clone());
    let rule = serde_json::json!({
        "bookList": "book",
        "name": "name@text",
        "bookUrl": "name@text"
    });
    let search_url = "/xml,{'bodyJs':\"result.startsWith('<?xml') ? result.replace('>X<', '>PREFIXED<') : result.replace('>X<', '>MISSING<')\"}";
    let source = compile(port, search_url, rule.clone());
    let books = source.search("x", 1).unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, "PREFIXED");

    let search_url = "/xml-prefixed,{'bodyJs':\"result.indexOf('<?xml', 1) >= 0 ? result.replace('>X<', '>DOUBLE<') : result.replace('>X<', '>ONCE<')\"}";
    let source = compile(port, search_url, rule);
    let books = source.search("x", 1).unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, "ONCE");
}
