use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use rule_rt::{Config, Engine, RunMode};

fn serve() -> (u16, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        for stream in listener.incoming().take(200) {
            let Ok(mut stream) = stream else { continue };
            let mut buffer = [0u8; 8192];
            let read = stream.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]);
            let path = request
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
            let (content_type, body) = route(path);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (port, handle)
}

fn route(path: &str) -> (&'static str, String) {
    if path.starts_with("/search") {
        let body = r#"<html><body>
            <div class="book"><a class="name" href="/book/1">Book One</a><span class="author">Author One</span><p class="intro">Intro one</p></div>
            <div class="book"><a class="name" href="/book/2">Book Two</a><span class="author">Author Two</span><p class="intro">Intro two</p></div>
        </body></html>"#;
        return ("text/html; charset=utf-8", body.to_string());
    }
    if path == "/book/1" {
        let body = r#"<html><body>
            <h1 id="name">Book One</h1>
            <div class="author">Author One</div>
            <div id="intro">Intro one</div>
            <img class="cover" src="/cover.jpg">
            <a id="toc" href="/toc/1">toc</a>
        </body></html>"#;
        return ("text/html; charset=utf-8", body.to_string());
    }
    if path == "/toc/1" {
        let body = r#"<html><body>
            <ul id="list">
                <li><a href="/content/1">Chapter 1</a></li>
                <li><a href="/content/2">Chapter 2</a></li>
            </ul>
            <a id="next" href="/toc/2">next</a>
        </body></html>"#;
        return ("text/html; charset=utf-8", body.to_string());
    }
    if path == "/toc/2" {
        let body = r#"<html><body>
            <ul id="list"><li><a href="/content/3">Chapter 3</a></li></ul>
            <a id="next" href="/toc/3">next</a>
        </body></html>"#;
        return ("text/html; charset=utf-8", body.to_string());
    }
    if path == "/toc/3" {
        let body = r#"<html><body>
            <ul id="list"><li><a href="/content/4">Chapter 4</a></li></ul>
        </body></html>"#;
        return ("text/html; charset=utf-8", body.to_string());
    }
    if path == "/content/1" {
        let body = r#"<html><body><div id="content">Hello chapter one.</div><a id="next" href="/content/2">next</a></body></html>"#;
        return ("text/html; charset=utf-8", body.to_string());
    }
    if path == "/content/2" {
        let body = r#"<html><body><div id="content">Hello chapter two.</div></body></html>"#;
        return ("text/html; charset=utf-8", body.to_string());
    }
    if path == "/content/multi1" {
        let body = r#"<html><body><div id="content">one</div></body></html>"#;
        return ("text/html; charset=utf-8", body.to_string());
    }
    if path == "/content/multi2" {
        let body = r#"<html><body><div id="content">two</div><a class="next" href="/content/ignored">ignored</a></body></html>"#;
        return ("text/html; charset=utf-8", body.to_string());
    }
    if path == "/content/multi3" {
        let body = r#"<html><body><div id="content">three</div><a class="next" href="/content/ignored">ignored</a></body></html>"#;
        return ("text/html; charset=utf-8", body.to_string());
    }
    if path.starts_with("/api/search") {
        let body =
            r#"{"data":{"list":[{"name":"Json Book","author":"Json Author","url":"/book/1"}]}}"#;
        return ("application/json; charset=utf-8", body.to_string());
    }
    ("text/plain; charset=utf-8", format!("missing: {path}"))
}

fn html_source(port: u16) -> String {
    format!(
        r##"{{
        "bookSourceName": "local-html",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/search?q={{{{key}}}}&page={{{{page}}}}",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": "a.name@text",
            "author": "span.author@text",
            "intro": "p.intro@text",
            "bookUrl": "a.name@href",
            "coverUrl": "img.cover@src"
        }},
        "ruleBookInfo": {{
            "name": "#name@text",
            "author": ".author@text",
            "intro": "#intro@text",
            "coverUrl": "img.cover@src",
            "tocUrl": "#toc@href"
        }},
        "ruleToc": {{
            "chapterList": "#list li",
            "chapterName": "a@text",
            "chapterUrl": "a@href",
            "nextTocUrl": "#next@href"
        }},
        "ruleContent": {{
            "content": "#content@html",
            "nextContentUrl": "#next@href",
            "replaceRegex": "<[^>]+>"
        }}
    }}"##
    )
}

#[test]
fn pure_rule_html_source_runs_end_to_end() {
    let (port, _handle) = serve();
    let engine = Engine::new(Config::default()).unwrap();
    let source = engine.compile_json(&html_source(port)).unwrap();
    assert_eq!(source.report().mode, RunMode::Native);
    assert!(
        source.report().issues.is_empty(),
        "{:?}",
        source.report().issues
    );

    let books = source.search("测试", 1).unwrap();
    assert_eq!(books.len(), 2);
    assert_eq!(books[0].name, "Book One");
    assert_eq!(books[0].book_url, format!("http://127.0.0.1:{port}/book/1"));

    let book = source.info(&books[0].book_url).unwrap();
    assert_eq!(book.name, "Book One");
    assert_eq!(book.toc_url, format!("http://127.0.0.1:{port}/toc/1"));

    let toc = source.toc_outcome(&book).unwrap();
    assert_eq!(
        toc.chapters.len(),
        4,
        "two toc pages of two/one chapters plus page 3"
    );
    assert_eq!(toc.chapters[0].title, "Chapter 1");

    let first = source.content_outcome(&book, &toc.chapters[0]).unwrap();
    assert_eq!(first.text, "Hello chapter one.\nHello chapter two.");
    assert_eq!(first.next_url, "");
    assert!(!first.truncated);
}

#[test]
fn json_source_runs_with_inline_paths() {
    let (port, _handle) = serve();
    let json = format!(
        r##"{{
        "bookSourceName": "local-json",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/api/search?q={{{{key}}}}",
        "ruleSearch": {{
            "bookList": "$.data.list",
            "name": "name",
            "author": "author",
            "bookUrl": "url"
        }}
    }}"##
    );
    let engine = Engine::new(Config::default()).unwrap();
    let source = engine.compile_json(&json).unwrap();
    assert_eq!(source.report().mode, RunMode::Native);
    let books = source.search("x", 1).unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, "Json Book");
    assert_eq!(books[0].author, "Json Author");
}

#[test]
fn js_source_is_reported_not_silently_ignored() {
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(
            r#"{
                "bookSourceName": "js-source",
                "bookSourceUrl": "http://127.0.0.1:1",
                "searchUrl": "/s?q={{key}}",
                "ruleSearch": {
                    "bookList": "@js:JSON.parse(result).data",
                    "name": "name",
                    "bookUrl": "url"
                }
            }"#,
        )
        .unwrap();
    assert_eq!(source.report().mode, RunMode::NeedsJs);
    assert!(
        source.report().issues.is_empty(),
        "{:?}",
        source.report().issues
    );
}

#[test]
fn js_source_executes_in_sandbox_with_dom_and_helpers() {
    let (port, _handle) = serve();
    let raw = format!(
        r##"{{
        "bookSourceName": "local-js",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "@js:'/search?q=' + encodeURIComponent(key) + '&page=' + page",
        "ruleSearch": {{
            "bookList": "@js:org.jsoup.Jsoup.parse(String(result)).select('div.book').outerHtml()",
            "name": "@js:java.getString('a.name@text')",
            "author": "@js:result.select('span.author').first().text()",
            "bookUrl": "a.name@href@js:'http://127.0.0.1:{port}' + result",
            "coverUrl": "img.cover@src"
        }},
        "ruleBookInfo": {{
            "init": "@js:JSON.stringify({{name: java.getString('h1#name@text'), author: java.getString('.author@text'), tocUrl: java.getString('#toc@href')}})",
            "name": "$.name",
            "author": "$.author",
            "tocUrl": "$.tocUrl"
        }},
        "ruleToc": {{
            "chapterList": "#list li",
            "chapterName": "@js:result.select('a').first().text() + ' / ' + java.md5Encode('x')",
            "chapterUrl": "a@href",
            "nextTocUrl": "#next@href"
        }},
        "ruleContent": {{
            "content": "#content@text@js:result + '|' + java.base64Encode('ok')"
        }}
    }}"##
    );
    let engine = Engine::new(Config::default()).unwrap();
    let source = engine.compile_json(&raw).unwrap();
    assert_eq!(source.report().mode, RunMode::NeedsJs);
    assert!(
        source.report().issues.is_empty(),
        "{:?}",
        source.report().issues
    );

    let books = source.search("测试 书", 1).unwrap();
    assert_eq!(books.len(), 2, "{books:?}");
    assert_eq!(books[0].name, "Book One");
    assert_eq!(books[0].author, "Author One");
    assert_eq!(books[0].book_url, format!("http://127.0.0.1:{port}/book/1"));

    let book = source.info(&books[0].book_url).unwrap();
    assert_eq!(book.name, "Book One");
    assert_eq!(book.author, "Author One");
    assert_eq!(book.toc_url, format!("http://127.0.0.1:{port}/toc/1"));

    let toc = source.toc_outcome(&book).unwrap();
    assert_eq!(toc.chapters.len(), 4);
    assert_eq!(
        toc.chapters[0].title,
        "Chapter 1 / 9dd4e461268c8034f5c8564e155c67a6"
    );
    assert_eq!(
        toc.chapters[0].url,
        format!("http://127.0.0.1:{port}/content/1")
    );

    let content = source.content_outcome(&book, &toc.chapters[0]).unwrap();
    assert_eq!(content.text, "Hello chapter one.|b2s=");
}

#[test]
fn js_json_array_and_json_parse_fields() {
    let (port, _handle) = serve();
    let raw = format!(
        r##"{{
        "bookSourceName": "local-js-json",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/api/search?q={{{{key}}}}",
        "ruleSearch": {{
            "bookList": "@js:var o = JSON.parse(String(result)); return o.data.list;",
            "name": "@js:var o = JSON.parse(result); return o.name;",
            "author": "$.author",
            "bookUrl": "$.url"
        }}
    }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    assert_eq!(source.report().mode, RunMode::NeedsJs);
    let books = source.search("x", 1).unwrap();
    assert_eq!(books.len(), 1, "{books:?}");
    assert_eq!(books[0].name, "Json Book");
    assert_eq!(books[0].author, "Json Author");
    assert_eq!(books[0].book_url, format!("http://127.0.0.1:{port}/book/1"));
}

#[test]
fn js_lib_java_network_and_url_connection_helpers() {
    let (port, _handle) = serve();
    let raw = format!(
        r##"{{
        "bookSourceName": "local-js-net",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/search?q={{{{key}}}}",
        "jsLib": "function bookTitle() {{ var doc = org.jsoup.Jsoup.parse(result); return doc.select('a.name').first().text(); }} function mget(url) {{ return String(java.get(url, {{'User-Agent':'x'}}).body() || ''); }}",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": "@js:bookTitle()",
            "author": "@js:JSON.parse(mget(String(source.getKey()) + '/api/search')).data.list[0].author",
            "intro": "@js:var c = new java.net.URL(String(source.getKey()) + '/api/search').openConnection(); c.setRequestProperty('X-Test', '1'); var br = new java.io.BufferedReader(new java.io.InputStreamReader(c.getInputStream(), 'UTF-8')); var s = '', line; while ((line = br.readLine()) !== null) {{ s += line; }} JSON.parse(s).data.list[0].name;",
            "bookUrl": "a.name@href"
        }}
    }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    assert_eq!(source.report().mode, RunMode::NeedsJs);
    let books = source.search("x", 1).unwrap();
    assert_eq!(books.len(), 2, "{books:?}");
    assert_eq!(books[0].name, "Book One");
    assert_eq!(books[0].author, "Json Author");
    assert_eq!(books[0].intro, "Json Book");
    assert_eq!(books[0].book_url, format!("http://127.0.0.1:{port}/book/1"));
}

fn toc_format_source(port: u16, format_js: &str) -> String {
    let format_js = serde_json::to_string(format_js).unwrap();
    format!(
        r##"{{
        "bookSourceName": "local-format",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/search?q={{{{key}}}}&page={{{{page}}}}",
        "ruleToc": {{
            "chapterList": "#list li",
            "chapterName": "a@text",
            "chapterUrl": "a@href",
            "nextTocUrl": "#next@href",
            "formatJs": {format_js}
        }}
    }}"##
    )
}

#[test]
fn toc_format_js_renames_titles_with_upstream_bindings() {
    let (port, _handle) = serve();
    let engine = Engine::new(Config::default()).unwrap();
    let script = "if (index === 2) return (index + 1) + ':' + title + ':' + chapter.url.split('/').pop() + ':' + gInt;";
    let source = engine
        .compile_json(&toc_format_source(port, script))
        .unwrap();
    assert_eq!(source.report().mode, RunMode::NeedsJs);
    let book = rule_rt::Book {
        book_url: format!("http://127.0.0.1:{port}/book/1"),
        toc_url: format!("http://127.0.0.1:{port}/toc/1"),
        ..Default::default()
    };
    let toc = source.toc_outcome(&book).unwrap();
    assert_eq!(toc.chapters.len(), 4);
    assert_eq!(toc.chapters[0].title, "Chapter 1");
    assert_eq!(toc.chapters[1].title, "3:Chapter 2:2:0");
    assert_eq!(toc.chapters[2].title, "Chapter 3");
    assert_eq!(toc.chapters[3].title, "Chapter 4");

    let broken = engine
        .compile_json(&toc_format_source(port, "throw new Error('boom')"))
        .unwrap();
    let toc = broken.toc_outcome(&book).unwrap();
    assert_eq!(toc.chapters.len(), 4);
    assert!(toc.warnings.iter().any(|w| w.contains("formatJs")));
}

#[test]
fn page_caps_are_configurable() {
    let (port, _handle) = serve();
    let config = Config::default().with_page_caps(1, 1);
    let source = Engine::new(config)
        .unwrap()
        .compile_json(&html_source(port))
        .unwrap();
    let book = source
        .info(&format!("http://127.0.0.1:{port}/book/1"))
        .unwrap();
    let toc = source.toc_outcome(&book).unwrap();
    assert_eq!(toc.chapters.len(), 2);
    assert!(toc.truncated);
    assert!(toc.warnings.iter().any(|w| w.contains("after 1 pages")));
    let content = source.content_outcome(&book, &toc.chapters[0]).unwrap();
    assert_eq!(content.text, "Hello chapter one.");
    assert!(content.truncated);
    assert_eq!(
        content.next_url,
        format!("http://127.0.0.1:{port}/content/2")
    );
}

#[test]
fn js_timeout_is_configurable() {
    let (port, _handle) = serve();
    let raw = format!(
        r##"{{
        "bookSourceName": "local-js-timeout",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/search?q={{{{key}}}}",
        "ruleSearch": {{
            "bookList": "@js:while (true) {{}}",
            "name": "a.name@text"
        }}
    }}"##
    );
    let js = rule_rt::JsConfig {
        timeout: std::time::Duration::from_millis(50),
        ..Default::default()
    };
    let source = Engine::new(Config::default().with_js_config(js))
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let started = std::time::Instant::now();
    let result = source.search("x", 1);
    assert!(result.is_err(), "{result:?}");
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
}

#[test]
fn compile_json_accepts_single_source_array() {
    let (port, _handle) = serve();
    let raw = format!("[{}]", html_source(port));
    let engine = Engine::new(Config::default()).unwrap();
    let source = engine.compile_json(&raw).unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books.len(), 2);
    assert!(engine.compile_json("[]").is_err());
}

#[test]
fn js_timeout_does_not_count_blocking_host_http() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let _handle = thread::spawn(move || {
        for stream in listener.incoming().take(8) {
            let Ok(mut stream) = stream else { continue };
            let mut buffer = [0u8; 4096];
            let _ = stream.read(&mut buffer);
            thread::sleep(std::time::Duration::from_millis(120));
            let body = b"slow";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.write_all(body);
        }
    });
    let raw = format!(
        r##"{{
        "bookSourceName": "slow-js-http",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/search?q={{{{key}}}}",
        "ruleSearch": {{
            "bookList": "@js:(function(){{ var a=java.ajax('http://127.0.0.1:{port}/a'); var b=java.ajax('http://127.0.0.1:{port}/b'); return [JSON.stringify({{name:String(a)+String(b), bookUrl:'/book/1'}})]; }})()",
            "name": "$.name",
            "bookUrl": "$.bookUrl"
        }}
    }}"##
    );
    let js = rule_rt::JsConfig {
        timeout: std::time::Duration::from_millis(100),
        ..Default::default()
    };
    let source = Engine::new(Config::default().with_js_config(js))
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books.len(), 1, "{books:?}");
    assert_eq!(books[0].name, "slowslow");
}

#[test]
fn http_429_is_not_blindly_retried() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let attempts = Arc::new(AtomicUsize::new(0));
    let counter = attempts.clone();
    let _handle = thread::spawn(move || {
        for stream in listener.incoming().take(8) {
            let Ok(mut stream) = stream else { continue };
            let mut buffer = [0u8; 4096];
            let _ = stream.read(&mut buffer);
            counter.fetch_add(1, Ordering::SeqCst);
            let body = b"<html><body>search too fast</body></html>";
            let response = format!(
                "HTTP/1.1 429 Too Many Requests\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.write_all(body);
        }
    });
    let raw = format!(
        r##"{{
        "bookSourceName": "retry-429",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/search?q={{{{key}}}}",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": "a@text"
        }}
    }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let books = source.search("x", 1).unwrap();
    assert!(books.is_empty());
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

#[derive(Clone)]
struct TocConcurrencyTransport {
    base: String,
    active: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    max_active: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    requests: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl rule_rt::HttpTransport for TocConcurrencyTransport {
    fn send(&self, request: rule_rt::HttpRequest) -> rule_rt::Result<rule_rt::HttpResponse> {
        use std::sync::atomic::Ordering;
        self.requests.lock().unwrap().push(request.url.clone());
        let path = request
            .url
            .strip_prefix(&self.base)
            .unwrap_or(&request.url)
            .to_string();
        let now = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_active.fetch_max(now, Ordering::SeqCst);
        thread::sleep(std::time::Duration::from_millis(60));
        self.active.fetch_sub(1, Ordering::SeqCst);
        let body = match path.as_str() {
            "/toc/1" => {
                r#"<html><body>
                <ul id="list"><li><a href="/content/1">Chapter 1</a></li></ul>
                <a class="next" href="/toc/2">2</a>
                <a class="next" href="/toc/3">3</a>
                <a class="next" href="/toc/4">4</a>
                <a class="next" href="/toc/1">self</a>
                <a class="next" href="/toc/2">dup</a>
            </body></html>"#
            }
            "/toc/2" => {
                r#"<html><body>
                <ul id="list"><li><a href="/content/2">Chapter 2</a></li></ul>
                <a class="next" href="/toc/99">ignored</a>
            </body></html>"#
            }
            "/toc/3" => {
                r#"<html><body>
                <ul id="list"><li><a href="/content/3">Chapter 3</a></li></ul>
            </body></html>"#
            }
            "/toc/4" => {
                r#"<html><body>
                <ul id="list"><li><a href="/content/4">Chapter 4</a></li></ul>
            </body></html>"#
            }
            _ => "<html><body>missing</body></html>",
        };
        Ok(rule_rt::HttpResponse {
            status: 200,
            final_url: request.url,
            headers: std::collections::HashMap::from([(
                "content-type".to_string(),
                "text/html; charset=utf-8".to_string(),
            )]),
            body: body.as_bytes().to_vec(),
        })
    }
}

#[test]
fn multi_url_next_toc_fetches_concurrently_and_preserves_order() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    let transport = Arc::new(TocConcurrencyTransport {
        base: "http://toc.test".to_string(),
        active: Arc::new(AtomicUsize::new(0)),
        max_active: Arc::new(AtomicUsize::new(0)),
        requests: Arc::new(Mutex::new(Vec::new())),
    });
    let raw = r##"{
        "bookSourceName": "concurrent-toc",
        "bookSourceUrl": "http://toc.test",
        "ruleToc": {
            "chapterList": "#list li",
            "chapterName": "a@text",
            "chapterUrl": "a@href",
            "nextTocUrl": "a.next@href"
        }
    }"##;
    let engine = Engine::new(
        Config::default()
            .with_thread_count(2)
            .with_host(rule_rt::HostBridge::new().with_transport(transport.clone())),
    )
    .unwrap();
    let source = engine.compile_json(raw).unwrap();
    let book = rule_rt::Book {
        book_url: "http://toc.test/book/1".to_string(),
        toc_url: "http://toc.test/toc/1".to_string(),
        ..Default::default()
    };
    let toc = source.toc_outcome(&book).unwrap();
    assert_eq!(
        toc.chapters
            .iter()
            .map(|chapter| chapter.title.as_str())
            .collect::<Vec<_>>(),
        vec!["Chapter 1", "Chapter 2", "Chapter 3", "Chapter 4"]
    );
    assert!(!toc.truncated);
    assert!(toc.warnings.is_empty(), "{:?}", toc.warnings);
    let requests = transport.requests.lock().unwrap().clone();
    assert_eq!(
        requests,
        vec![
            "http://toc.test/toc/1",
            "http://toc.test/toc/2",
            "http://toc.test/toc/3",
            "http://toc.test/toc/4"
        ]
    );
    let max_active = transport.max_active.load(Ordering::SeqCst);
    assert_eq!(max_active, 2, "thread_count should bound concurrency");
}

#[test]
fn multi_url_next_toc_respects_page_cap_and_js_arrays() {
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Arc, Mutex};

    let transport = Arc::new(TocConcurrencyTransport {
        base: "http://toc.test".to_string(),
        active: Arc::new(AtomicUsize::new(0)),
        max_active: Arc::new(AtomicUsize::new(0)),
        requests: Arc::new(Mutex::new(Vec::new())),
    });
    let raw = r##"{
        "bookSourceName": "concurrent-toc-cap",
        "bookSourceUrl": "http://toc.test",
        "ruleToc": {
            "chapterList": "#list li",
            "chapterName": "a@text",
            "chapterUrl": "a@href",
            "nextTocUrl": "@js:['/toc/2','/toc/3','/toc/4']"
        }
    }"##;
    let engine = Engine::new(
        Config::default()
            .with_page_caps(2, 1)
            .with_thread_count(2)
            .with_host(rule_rt::HostBridge::new().with_transport(transport.clone())),
    )
    .unwrap();
    let source = engine.compile_json(raw).unwrap();
    let book = rule_rt::Book {
        book_url: "http://toc.test/book/1".to_string(),
        toc_url: "http://toc.test/toc/1".to_string(),
        ..Default::default()
    };
    let toc = source.toc_outcome(&book).unwrap();
    assert_eq!(
        toc.chapters
            .iter()
            .map(|chapter| chapter.title.as_str())
            .collect::<Vec<_>>(),
        vec!["Chapter 1", "Chapter 2"]
    );
    assert!(toc.truncated);
    assert!(
        toc.warnings
            .iter()
            .any(|warning| warning.contains("after 2 pages")),
        "{:?}",
        toc.warnings
    );
    let requests = transport.requests.lock().unwrap().clone();
    assert_eq!(
        requests,
        vec!["http://toc.test/toc/1", "http://toc.test/toc/2"]
    );
}

#[test]
fn multi_next_content_urls_fetch_once_in_order_and_ignore_followup_links() {
    let (port, _handle) = serve();
    let raw = format!(
        r##"{{
        "bookSourceName": "multi-content",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "ruleContent": {{
            "content": "#content@text",
            "nextContentUrl": "@js:['/content/multi2','/content/multi3']"
        }}
    }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let outcome = source
        .content_outcome(
            &rule_rt::Book::default(),
            &rule_rt::Chapter {
                url: format!("http://127.0.0.1:{port}/content/multi1"),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(outcome.text, "one\ntwo\nthree");
    assert!(!outcome.text.contains("ignored"));
    assert!(!outcome.truncated);
}

#[test]
fn multi_next_content_urls_apply_content_web_js_to_every_page() {
    let (port, _handle) = serve();
    let raw = format!(
        r##"{{
        "bookSourceName": "multi-content-web-js",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "ruleContent": {{
            "content": "#content@text",
            "webJs": "@js:result.replace('two','TWO')",
            "nextContentUrl": "@js:['/content/multi2','/content/multi3']"
        }}
    }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let outcome = source
        .content_outcome(
            &rule_rt::Book::default(),
            &rule_rt::Chapter {
                url: format!("http://127.0.0.1:{port}/content/multi1"),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(outcome.text, "one\nTWO\nthree");
}

#[test]
fn js_timeout_interrupts_scripts_that_sleep_in_a_loop() {
    let (port, _handle) = serve();
    let raw = format!(
        r##"{{
        "bookSourceName": "js-sleep-timeout",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/search?q={{{{key}}}}",
        "ruleSearch": {{
            "bookList": "@js:(function(){{ while (true) {{ java.sleep(2); }} }})()",
            "name": "a.name@text"
        }}
    }}"##
    );
    let js = rule_rt::JsConfig {
        timeout: std::time::Duration::from_millis(80),
        ..Default::default()
    };
    let source = Engine::new(Config::default().with_js_config(js))
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let started = std::time::Instant::now();
    let result = source.search("x", 1);
    assert!(result.is_err(), "{result:?}");
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
}

fn large_response_source(port: u16) -> String {
    format!(
        r##"{{
        "bookSourceName": "large-response",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/large",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": "a.name@text",
            "bookUrl": "a.name@href"
        }}
    }}"##
    )
}

#[test]
fn oversized_content_length_response_is_rejected() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let body = format!(
        r#"<html><body><div class="book"><a class="name" href="/b">Big</a></div><!--{} --></body></html>"#,
        "x".repeat(2048)
    );
    let server_body = body.clone();
    let handle = thread::spawn(move || {
        for stream in listener.incoming().take(1) {
            let Ok(mut stream) = stream else { continue };
            let mut buffer = [0u8; 4096];
            let _ = stream.read(&mut buffer);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                server_body.len(),
                server_body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let raw = large_response_source(port);
    let source = Engine::new(Config::default().with_max_response_bytes(256))
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let error = source.search("x", 1).unwrap_err();
    assert!(matches!(error, rule_rt::Error::Http(_)), "{error:?}");
    assert!(error.to_string().contains("exceeds limit"), "{error}");
    drop(handle);
}

#[test]
fn oversized_streaming_response_is_rejected_even_without_content_length() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let body = format!(
        r#"<html><body><div class="book"><a class="name" href="/b">Big</a></div><!--{} --></body></html>"#,
        "x".repeat(4096)
    );
    let server_body = body.clone();
    let handle = thread::spawn(move || {
        for stream in listener.incoming().take(1) {
            let Ok(mut stream) = stream else { continue };
            let mut buffer = [0u8; 4096];
            let _ = stream.read(&mut buffer);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n{}",
                server_body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let raw = large_response_source(port);
    let source = Engine::new(Config::default().with_max_response_bytes(256))
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let error = source.search("x", 1).unwrap_err();
    assert!(matches!(error, rule_rt::Error::Http(_)), "{error:?}");
    assert!(error.to_string().contains("exceeds limit"), "{error}");
    drop(handle);

    // Raising the limit allows the same page to parse normally.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server_body = body.clone();
    let handle = thread::spawn(move || {
        for stream in listener.incoming().take(1) {
            let Ok(mut stream) = stream else { continue };
            let mut buffer = [0u8; 4096];
            let _ = stream.read(&mut buffer);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n{}",
                server_body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let raw = large_response_source(port);
    let source = Engine::new(Config::default().with_max_response_bytes(8192))
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books[0].name, "Big");
    drop(handle);
}

#[test]
fn streaming_read_checks_cancellation_between_chunks() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let _server = thread::spawn(move || {
        for stream in listener.incoming().take(1) {
            let Ok(mut stream) = stream else { continue };
            let mut buffer = [0u8; 4096];
            let _ = stream.read(&mut buffer);
            if stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n",
                )
                .is_err()
            {
                continue;
            }
            for _ in 0..100 {
                if stream.write_all(b"<div></div>").is_err() || stream.flush().is_err() {
                    break;
                }
                thread::sleep(std::time::Duration::from_millis(25));
            }
        }
    });
    let raw = format!(
        r##"{{
        "bookSourceName": "stream-cancel",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/stream",
        "ruleSearch": {{
            "bookList": "div",
            "name": "text"
        }}
    }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let cancellation = source.cancellation();
    let trigger = std::thread::spawn(move || {
        thread::sleep(std::time::Duration::from_millis(120));
        cancellation.cancel();
    });
    let started = std::time::Instant::now();
    let error = source.search("x", 1).unwrap_err();
    assert!(matches!(error, rule_rt::Error::Cancelled), "{error:?}");
    assert!(
        started.elapsed() < std::time::Duration::from_millis(1200),
        "cancellation took {:?}",
        started.elapsed()
    );
    trigger.join().unwrap();
}

#[test]
fn timeout_is_a_total_budget_shared_by_attempts_and_retry_waits() {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    struct AlwaysBusy {
        attempts: Arc<AtomicUsize>,
    }

    impl rule_rt::HttpTransport for AlwaysBusy {
        fn send(&self, request: rule_rt::HttpRequest) -> rule_rt::Result<rule_rt::HttpResponse> {
            self.attempts.fetch_add(1, Ordering::SeqCst);
            Ok(rule_rt::HttpResponse {
                status: 503,
                final_url: request.url,
                headers: HashMap::new(),
                body: Vec::new(),
            })
        }
    }

    let attempts = Arc::new(AtomicUsize::new(0));
    let transport = Arc::new(AlwaysBusy {
        attempts: attempts.clone(),
    });
    let mut config =
        Config::default().with_host(rule_rt::HostBridge::new().with_transport(transport));
    config.timeout = std::time::Duration::from_millis(250);
    let raw = r##"{
        "bookSourceName": "timeout-budget",
        "bookSourceUrl": "http://budget.test",
        "searchUrl": "/search",
        "ruleSearch": { "bookList": "div.book", "name": "a@text" }
    }"##;
    let source = Engine::new(config).unwrap().compile_json(raw).unwrap();
    let started = std::time::Instant::now();
    let error = source.search("x", 1).unwrap_err();
    assert!(matches!(error, rule_rt::Error::Timeout { .. }), "{error:?}");
    assert_eq!(error.code(), "timeout");
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    assert!(started.elapsed() < std::time::Duration::from_millis(450));
}
