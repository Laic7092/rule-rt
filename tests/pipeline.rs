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
