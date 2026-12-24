use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use rule_rt::{Config, Engine, RunMode};

#[derive(Debug, Clone)]
struct Captured {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

fn serve(captured: Arc<Mutex<Vec<Captured>>>) -> (u16, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        for stream in listener.incoming().take(100) {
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
            captured.lock().unwrap().push(Captured {
                method,
                path: path.clone(),
                headers,
                body,
            });

            if path.starts_with("/redirect") {
                let header = "HTTP/1.1 302 Found\r\nLocation: /okhttp\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(header.as_bytes());
                continue;
            }
            if path.starts_with("/fail") {
                let body = b"fail-body";
                let header = format!(
                    "HTTP/1.1 500 Internal Server Error\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(body);
                continue;
            }
            let (content_type, response_body): (&str, Vec<u8>) = if path.starts_with("/post-search")
                || path.starts_with("/query")
            {
                (
                    "text/html; charset=utf-8",
                    br#"<html><body><div class="book"><a class="name" href="/book/1">Post Book</a></div></body></html>"#.to_vec(),
                )
            } else if path.starts_with("/gbk") {
                let (bytes, _, _) = encoding_rs::GBK.encode(
                    r#"<html><body><div class="book"><a class="name" href="/book/1">中文书</a></div></body></html>"#,
                );
                ("text/html", bytes.into_owned())
            } else if path.starts_with("/ex") {
                (
                    "text/html; charset=utf-8",
                    br#"<html><body><div class="book"><div id="x"><p class="a">A</p><p class="a">B</p><a id="book" href="/book/1">link</a><script>var secret = 1;</script></div></div></body></html>"#.to_vec(),
                )
            } else if path.starts_with("/multi-cookie") {
                let header = "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nSet-Cookie: _a=1; Path=/\r\nSet-Cookie: _b=2; Path=/\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
                let _ = stream.write_all(header.as_bytes());
                continue;
            } else if path.starts_with("/okhttp") {
                ("text/plain; charset=utf-8", b"okhttp-ok".to_vec())
            } else if path.starts_with("/info-var") {
                (
                    "text/html; charset=utf-8",
                    br#"<html><body data-toc="/toc-var"><h1>Info Book</h1></body></html>"#.to_vec(),
                )
            } else if path.starts_with("/toc-var") {
                (
                    "text/html; charset=utf-8",
                    br#"<html><body><a href="/chap-var">Ch1</a></body></html>"#.to_vec(),
                )
            } else if path.starts_with("/chap-var") {
                (
                    "text/html; charset=utf-8",
                    br#"<html><body><div id="content">Hello</div></body></html>"#.to_vec(),
                )
            } else if path.starts_with("/chain") {
                (
                    "text/html; charset=utf-8",
                    br#"<html><body><div id="sitebox"><dl><dt><a href="/book/1">Book One</a><a href="/book/2">Book Two</a></dt><dd class="ch"><a href="/ch/1">Chapter 1</a></dd></dl></div></body></html>"#.to_vec(),
                )
            } else if path.starts_with("/selector") {
                (
                    "text/html; charset=utf-8",
                    br#"<html><body><div class="book"><p class="a">A</p><p class="a">B</p><div id="list"><p>A</p><p>B</p><p>C</p><p>D</p><p>E</p></div><a id="book" href="/book/1">link</a></div></body></html>"#.to_vec(),
                )
            } else if path.starts_with("/cdn/book/info") {
                (
                    "text/html; charset=utf-8",
                    br#"<html><head><meta property="og:title" content="Meta Title"><meta property="og:novel:author" content="Meta Author"></head><body></body></html>"#.to_vec(),
                )
            } else if path.starts_with("/rules-json") {
                (
                    "application/json; charset=utf-8",
                    br#"{"items":[{"id":1,"name":"one","tags":["a","b"]},{"id":2,"name":"two","tags":["c"]}]}"#.to_vec(),
                )
            } else if path.starts_with("/rules-html") {
                (
                    "text/html; charset=utf-8",
                    br#"<html><body><div class="x" id="root"><p class="item" data-id="1">A <b>bold</b></p><p class="item" data-id="2">B</p><a href="/x?y=1">link</a></div></body></html>"#.to_vec(),
                )
            } else if path.starts_with("/api-search") {
                (
                    "application/json; charset=utf-8",
                    br#"[{"ID":"abc","title":"JSON Book"}]"#.to_vec(),
                )
            } else if path.starts_with("/book/1") {
                (
                    "text/html; charset=utf-8",
                    br#"<html><body><h1>Post Book</h1></body></html>"#.to_vec(),
                )
            } else {
                ("text/plain; charset=utf-8", b"missing".to_vec())
            };
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                response_body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&response_body);
        }
    });
    (port, handle)
}

#[test]
fn url_options_post_charset_headers_and_form_encoding() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured.clone());
    let raw = format!(
        r##"{{
        "bookSourceName": "url-options",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/post-search,{{\"method\":\"POST\",\"charset\":\"gbk\",\"headers\":{{\"X-Test\":\"yes\"}},\"body\":\"s={{{{key}}}}\"}}",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": "a.name@text",
            "bookUrl": "a.name@href"
        }}
    }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    assert_eq!(source.report().mode, RunMode::Native);
    let books = source.search("中文", 1).unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, "Post Book");
    let requests = captured.lock().unwrap();
    let request = requests.last().unwrap();
    assert_eq!(request.method, "POST");
    assert_eq!(
        request.headers.get("x-test").map(String::as_str),
        Some("yes")
    );
    assert_eq!(
        request.headers.get("content-type").map(String::as_str),
        Some("application/x-www-form-urlencoded")
    );
    assert_eq!(request.body, "s=%D6%D0%CE%C4", "GBK form body");
}

#[test]
fn query_template_encodes_utf8_and_forced_response_charset() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured.clone());
    let engine = Engine::new(Config::default()).unwrap();

    let raw = format!(
        r##"{{
        "bookSourceName": "query-utf8",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/query?q={{{{key}}}}",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": "a.name@text",
            "bookUrl": "a.name@href"
        }}
    }}"##
    );
    let source = engine.compile_json(&raw).unwrap();
    assert_eq!(source.search("中文", 1).unwrap().len(), 1);
    {
        let requests = captured.lock().unwrap();
        assert_eq!(requests.last().unwrap().path, "/query?q=%E4%B8%AD%E6%96%87");
    }

    let raw = format!(
        r##"{{
        "bookSourceName": "gbk-response",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/gbk,{{\"charset\":\"gbk\"}}",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": "a.name@text",
            "bookUrl": "a.name@href"
        }}
    }}"##
    );
    let source = engine.compile_json(&raw).unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books[0].name, "中文书");
}

#[test]
fn css_extractors_match_kotlin_semantics() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured);
    let raw = format!(
        r##"{{
        "bookSourceName": "extractors",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/ex",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": "p.a@text",
            "author": "#x@html",
            "intro": "#x@all",
            "bookUrl": "#book@href"
        }}
    }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, "A\nB");
    assert!(books[0].author.starts_with(r#"<div id="x">"#));
    assert!(books[0]
        .author
        .contains(r#"<p class="a">A</p><p class="a">B</p>"#));
    assert!(books[0].author.contains(r#"href="/book/1""#));
    assert!(books[0].author.ends_with("link</a></div>"));
    assert!(!books[0].author.contains("<script"));
    assert!(books[0].intro.contains("<script>var secret = 1;</script>"));
}

#[test]
fn source_header_js_and_cache_source_helpers() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured.clone());
    let raw = format!(
        r##"{{
        "bookSourceName": "js-helpers",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "header": "<js>JSON.stringify({{'X-Source':'hdr','X-UA': java.getWebViewUA()}})</js>",
        "searchUrl": "/ex",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": "p.a@text",
            "bookUrl": "#book@href",
            "intro": "@js:cache.put('k','v'); source.put('sk','sv'); var roundtrip = java.bytesToStr(java.strToBytes('中文','GBK'),'GBK'); roundtrip + '|' + cache.get('k') + '|' + source.get('sk') + '|' + java.getWebViewUA().indexOf('Mozilla') + '|' + java.base64DecodeToByteArray('aGVsbG8=').length"
        }}
    }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books[0].intro, "中文|v|sv|0|5");
    let requests = captured.lock().unwrap();
    let request = requests.last().unwrap();
    assert_eq!(
        request.headers.get("x-source").map(String::as_str),
        Some("hdr")
    );
    assert!(request
        .headers
        .get("x-ua")
        .is_some_and(|value| value.starts_with("Mozilla/5.0")));
    assert!(!request.headers.contains_key("content-type"));
}

#[test]
fn template_rules_put_get_and_double_at_prefix() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured);
    let engine = Engine::new(Config::default()).unwrap();

    let raw = format!(
        r##"{{
        "bookSourceName": "json-template",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/api-search",
        "ruleSearch": {{
            "bookList": "$[*]",
            "name": "{{{{$.title}}}}",
            "bookUrl": "http://example.test/books/{{{{$.ID}}}}.html",
            "intro": "{{{{$.ID}}}}-{{{{1+1}}}}-{{{{ result.ID.split('-')[0] }}}}"
        }}
    }}"##
    );
    let source = engine.compile_json(&raw).unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, "JSON Book");
    assert_eq!(books[0].book_url, "http://example.test/books/abc.html");
    assert_eq!(books[0].intro, "abc-2-abc");

    let raw = format!(
        r##"{{
        "bookSourceName": "put-get",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/ex",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": "@@p.a@text",
            "author": "@put:{{\"nm\":\"p.a@text\"}}@get:{{nm}}",
            "wordCount": "@put:{{'wc':'p.a@text',}}@get:{{wc}}",
            "intro": "@get:{{nm}}-{{{{nm + '!'}}}}",
            "bookUrl": "#book@href"
        }}
    }}"##
    );
    let source = engine.compile_json(&raw).unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books[0].name, "A\nB");
    assert_eq!(books[0].author, "A\nB");
    assert_eq!(books[0].word_count, "A\nB");
    assert_eq!(books[0].intro, "A\nB-A\nB!");
}

#[test]
fn selector_indexing_modes_and_chain_combining() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured);
    let raw = format!(
        r##"{{
        "bookSourceName": "selector-index",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/selector",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": "p.a@text",
            "author": "#list p[0,2]@text",
            "kind": "#list p![1]@text",
            "intro": "tag.p.-1@text",
            "lastChapter": "#list p[1:3]@text",
            "updateTime": "tag.p.1@text",
            "bookUrl": "#book@href"
        }}
    }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].author, "A\nC");
    assert_eq!(books[0].kind, "A\nC\nD\nE");
    assert_eq!(books[0].intro, "E");
    assert_eq!(books[0].last_chapter, "B\nC\nD");
    assert_eq!(books[0].update_time, "B");
}

#[test]
fn search_url_evaluates_js_segments_and_mustache_expressions() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured.clone());
    let engine = Engine::new(Config::default()).unwrap();

    let raw = format!(
        r##"{{
        "bookSourceName": "url-mustache-js",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/query?q={{{{java.encodeURI(key)}}}}",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": "a.name@text",
            "bookUrl": "a.name@href"
        }}
    }}"##
    );
    let source = engine.compile_json(&raw).unwrap();
    assert_eq!(source.report().mode, RunMode::NeedsJs);
    assert_eq!(source.search("中文", 1).unwrap().len(), 1);
    {
        let requests = captured.lock().unwrap();
        assert_eq!(requests.last().unwrap().path, "/query?q=%E4%B8%AD%E6%96%87");
    }

    let raw = format!(
        r##"{{
        "bookSourceName": "url-js-segment",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "<js>\"/query?q=\" + encodeURIComponent(key)</js>",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": "a.name@text",
            "bookUrl": "a.name@href"
        }}
    }}"##
    );
    let source = engine.compile_json(&raw).unwrap();
    assert_eq!(source.report().mode, RunMode::NeedsJs);
    assert_eq!(source.search("中文", 1).unwrap().len(), 1);
    {
        let requests = captured.lock().unwrap();
        assert_eq!(requests.last().unwrap().path, "/query?q=%E4%B8%AD%E6%96%87");
    }
}

#[test]
fn source_login_helpers_and_book_chapter_variables() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured);
    let engine = Engine::new(Config::default()).unwrap();
    let raw = format!(
        r##"{{
        "bookSourceName": "login-helpers",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/ex",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": "@js:source.putLoginHeader('{{\"Cookie\":\"a=b\",\"X-Login\":\"1\"}}'); source.putLoginInfo('{{\"user\":\"u\"}}'); var m=source.getLoginHeaderMap(); source.getLoginInfoMap().get('user') + '|' + m.get('X-Login') + '|' + java.getCookie()",
            "bookUrl": "#book@href"
        }}
    }}"##
    );
    let source = engine.compile_json(&raw).unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books[0].name, "u|1|a=b");

    let raw = format!(
        r##"{{
        "bookSourceName": "book-vars",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/ex",
        "ruleBookInfo": {{
            "name": "h1@text",
            "tocUrl": "@css:body@data-toc"
        }},
        "ruleToc": {{
            "chapterList": "a",
            "chapterName": "a@text",
            "chapterUrl": "a@href"
        }},
        "ruleContent": {{
            "content": "@js:book.putVariable('bk','bv'); chapter.putVariable('ck','cv'); String(java.getString('#content@text'))",
            "title": "@js:book.getVariable('bk') + '|' + chapter.getVariable('ck')"
        }}
    }}"##
    );
    let source = engine.compile_json(&raw).unwrap();
    let book = source
        .info(&format!("http://127.0.0.1:{port}/info-var"))
        .unwrap();
    assert_eq!(book.name, "Info Book");
    let chapters = source.toc(&book).unwrap();
    assert_eq!(chapters.len(), 1);
    assert_eq!(chapters[0].title, "Ch1");
    let outcome = source.content_outcome(&book, &chapters[0]).unwrap();
    assert_eq!(outcome.text, "Hello");
    assert_eq!(outcome.title.as_deref(), Some("bv|cv"));
}

#[test]
fn okhttp3_builder_shim_routes_through_host_http() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured.clone());
    let raw = format!(
        r##"{{
        "bookSourceName": "okhttp-shim",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/ex",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": "@js:(function(){{ var TU=Packages.java.util.concurrent.TimeUnit.SECONDS; var b=new Packages.okhttp3.OkHttpClient.Builder(); b.connectTimeout(5,TU); var client=b.build(); var rb=new Packages.okhttp3.Request.Builder(); rb.url(String(source.getKey())+'/okhttp'); rb.addHeader('X-Ok','1'); var resp=client.newCall(rb.build()).execute(); var s=resp.body().string(); var code=resp.code(); resp.close(); return s+'|'+code; }})()",
            "bookUrl": "#book@href"
        }}
    }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books[0].name, "okhttp-ok|200");
    let requests = captured.lock().unwrap();
    assert!(requests.iter().any(|request| request.path == "/okhttp"
        && request.headers.get("x-ok").map(String::as_str) == Some("1")));
}

#[test]
fn java_connect_headers_hashmap_and_base64_helpers() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured.clone());
    let raw = format!(
        r##"{{
        "bookSourceName": "connect-helpers",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/ex",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": "@js:(function(){{ var m=new Packages.java.util.HashMap(); m.put('X-H','v'); var url=String(source.getKey())+'/okhttp'; var r=java.connect(url,m); var g=java.get(url,m); return r.body()+'|'+g.code()+'|'+java.base64Encode('hi')+'|'+new java.lang.String(Packages.android.util.Base64.decode('aGk=')); }})()",
            "bookUrl": "#book@href"
        }}
    }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books[0].name, "okhttp-ok|200|aGk=|hi");
    let requests = captured.lock().unwrap();
    assert!(requests.iter().filter(|r| r.path == "/okhttp").all(|r| r
        .headers
        .get("x-h")
        .map(String::as_str)
        == Some("v")));
}

#[test]
fn p0_case_insensitive_js_inner_jsonpath_and_http_errors() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured.clone());
    let raw = format!(
        r##"{{
        "bookSourceName": "p0-rule",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/api-search",
        "ruleSearch": {{
            "bookList": "$",
            "name": "{{$.title}}-{{$.ID}}",
            "author": "@JS:result.ID.toUpperCase() + '|A &amp; B &lt;C&gt; &#20013;&#x6587;'",
            "bookUrl": "@JS:'/book/' + result.ID",
            "intro": "@JS:(function(){{ var r=java.connect(String(source.getKey())+'/redirect,{{\"followRedirects\":false}}'); var d=java.connect(String(source.getKey())+'/redirect'); var f=java.connect(String(source.getKey())+'/fail'); var a=java.ajax('://bad,{{\"retry\":0}}'); return r.code()+'|'+r.header('Location')+'|'+d.body()+'|'+f.code()+'|'+f.body()+'|'+(a.length>0); }})()"
        }}
    }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books[0].name, "JSON Book-abc");
    assert_eq!(books[0].author, "ABC|A & B <C> 中文");
    assert_eq!(books[0].intro, "302|/okhttp|okhttp-ok|500|fail-body|true");
}

#[test]
fn p0_url_option_js_and_type_hex_response() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured.clone());
    let raw = format!(
        r##"{{
        "bookSourceName": "p0-url-option",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/anything,{{\"js\":\"result.replace('/anything','/api-search')\"}}",
        "ruleSearch": {{
            "bookList": "$",
            "name": "{{$.title}}",
            "author": "@JS:java.ajax(String(source.getKey())+'/okhttp,{{\"type\":\"txt\"}}').substring(0,6)",
            "bookUrl": "@JS:'/book/' + result.ID"
        }}
    }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books[0].name, "JSON Book");
    assert_eq!(books[0].author, "6f6b68");
    let requests = captured.lock().unwrap();
    assert!(requests.iter().any(|r| r.path == "/api-search"));
}

#[test]
fn legacy_selectors_dynamic_regex_and_tolerant_headers() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured);
    let raw = format!(
        r##"{{
        "bookSourceName": "legacy-compat",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "header": "{{\"User-Agent\":\"bad\\nvalue\"}}",
        "searchUrl": "/selector",
        "ruleSearch": {{
            "bookList": "+div.book",
            "name": ".book.p.0@text&a#book@text##{{{{key}}}}",
            "author": "p.a@text##\\（.*",
            "bookUrl": "a#book!@href",
            "intro": "a#book@href##(\\/)(?!.*\\1)##_1"
        }}
    }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    assert_eq!(source.report().mode, RunMode::Native);
    let books = source.search("A", 1).unwrap();
    assert_eq!(books[0].name, "link");
    assert_eq!(books[0].author, "A\nB");
    assert_eq!(books[0].book_url, format!("http://127.0.0.1:{port}/book/1"));
    assert_eq!(books[0].intro, "/book_11");
}

#[test]
fn xpath_content_call_slash_template_and_invalid_base_url() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured);
    let raw = format!(
        r##"{{
        "bookSourceName": "xpath-meta",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/api-search",
        "ruleSearch": {{
            "bookList": "$",
            "name": "{{{{$.title}}}}",
            "bookUrl": "/cdn/book/info/{{{{$.ID}}}}.html"
        }},
        "ruleBookInfo": {{
            "name": "//meta[@property=\"og:title\"]/@content()",
            "author": "//meta[@property=\"og:novel:author\"]/@content()"
        }}
    }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    assert_eq!(source.report().mode, RunMode::Native);
    assert!(
        source
            .report()
            .issues
            .iter()
            .all(|issue| issue.kind != rule_rt::IssueKind::InvalidRule),
        "unexpected rule issues: {:?}",
        source.report().issues
    );
    let books = source.search("x", 1).unwrap();
    assert_eq!(
        books[0].book_url,
        format!("http://127.0.0.1:{port}/cdn/book/info/abc.html")
    );
    let info = source.info(&books[0].book_url).unwrap();
    assert_eq!(info.name, "Meta Title");
    assert_eq!(info.author, "Meta Author");

    let invalid = r##"{
        "bookSourceName": "bad-base",
        "bookSourceUrl": "❀.yawen365",
        "searchUrl": "/nosuch"
    }"##;
    let compiled = Engine::new(Config::default())
        .unwrap()
        .compile_json(invalid)
        .unwrap();
    assert_eq!(compiled.report().mode, RunMode::Native);
    assert!(compiled
        .report()
        .issues
        .iter()
        .any(|issue| issue.field == "bookSourceUrl"));
}

#[test]
fn js_time_chapter_and_symmetric_crypto_helpers() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured);
    let raw = format!(
        r##"{{
        "bookSourceName": "js-ext",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/selector",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": "@js:java.toNumChapter('第十二章')",
            "author": "@js:java.toNumChapter('第12章')",
            "intro": "@js:String(java.createSymmetricCrypto('AES/ECB/PKCS5Padding','1234567890abcdef','').encryptHex('abc'))",
            "lastChapter": "@js:String(java.createSymmetricCrypto('DESede/CBC/PKCS5Padding','0821CAAD409B84020821CAAD','').decryptStr('tJzEHmM1hTDNyM9hQ+3rdQ=='))",
            "updateTime": "@js:java.timeFormatUTC(0, 'yyyy-MM-dd HH:mm:ss', 8)",
            "bookUrl": "a#book@href"
        }}
    }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    assert_eq!(source.report().mode, RunMode::NeedsJs);
    let books = source.search("x", 1).unwrap();
    assert_eq!(books[0].name, "第12章");
    assert_eq!(books[0].author, "第12章");
    assert_eq!(books[0].intro, "008a30f11b63572c2da1fad67b18eb66");
    assert_eq!(books[0].last_chapter, "测试文本");
    assert_eq!(books[0].update_time, "1970-01-01 08:00:00");
}

#[test]
fn js_java_helpers_okhttp_and_packages_compat() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured);
    let script = r##"(function(){
      var out = [];
      out.push(java.digestHex('abc','MD5') === java.md5Encode('abc'));
      out.push(java.digestBase64Str('abc','SHA-256') === 'ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=');
      out.push(java.HMacHex('data','HmacSHA256','key').length === 64);
      out.push(java.HMacBase64('data','HmacSHA256','key').length === 44);
      var key64 = 'MTIzNDU2Nzg5MDEyMzQ1Ng==';
      var rawKey = Packages.android.util.Base64.decode(key64);
      var enc = java.createSymmetricCrypto('AES/ECB/PKCS5Padding', rawKey, '').encryptBase64('hello');
      out.push(java.aesDecodeArgsBase64Str(enc, key64, 'ECB', 'PKCS5Padding', '') === 'hello');
      var cipher = Packages.javax.crypto.Cipher.getInstance('AES/ECB/PKCS5Padding');
      cipher.init(Packages.javax.crypto.Cipher.ENCRYPT_MODE, new Packages.javax.crypto.spec.SecretKeySpec(rawKey, 'AES'));
      var cipherText = cipher.doFinal('secret');
      var dec = Packages.javax.crypto.Cipher.getInstance('AES/ECB/PKCS5Padding');
      dec.init(Packages.javax.crypto.Cipher.DECRYPT_MODE, new Packages.javax.crypto.spec.SecretKeySpec(rawKey, 'AES'));
      out.push(java.bytesToStr(dec.doFinal(cipherText), 'UTF-8') === 'secret');
      out.push(new Packages.java.lang.StringBuilder('a').append('b').insert(1, 'x').reverse().toString() === 'bxa');
      var dc = Packages.javax.xml.bind.DatatypeConverter;
      out.push(dc.printBase64Binary(dc.parseHexBinary('6869')) === 'aGk=');
      out.push(dc.printHexBinary(dc.parseBase64Binary('aGk=')) === '6869');
      out.push(Packages.com.jayway.jsonpath.JsonPath.read('{"a":{"b":[1,2]}}', '$.a.b[1]') === 2);
      out.push(Packages.java.util.Arrays.asList('a', 'b').size() === 2);
      out.push(Packages.java.nio.charset.Charset.forName('UTF-8') === 'UTF-8');
      out.push(Packages.java.net.URLDecoder.decode('a%20b+c') === 'a b c');
      var imp = new JavaImporter(Packages.java.net.URLEncoder, Packages.java.lang.String);
      out.push(imp.URLEncoder.encode('a b') === 'a+b');
      out.push(imp.String(123) === '123');
      var client = new Packages.okhttp3.OkHttpClient.Builder().connectTimeout(5, Packages.java.util.concurrent.TimeUnit.SECONDS).build();
      var req = new Packages.okhttp3.Request.Builder()
        .url(String(source.getKey()) + '/okhttp')
        .header('X-Test', 'yes')
        .post(Packages.okhttp3.RequestBody.create(Packages.okhttp3.MediaType.parse('text/plain; charset=utf-8'), 'payload'))
        .build();
      var resp = client.newCall(req).execute();
      out.push(resp.body().string() === 'okhttp-ok');
      out.push(resp.header('content-type') === 'text/plain; charset=utf-8');
      out.push(resp.request().method() === 'POST');
      out.push(resp.headers().get('content-type') === 'text/plain; charset=utf-8');
      return out.join('|');
    })()"##;
    let raw = format!(
        r##"{{
        "bookSourceName": "js-compat",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/ex",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": {json_str},
            "bookUrl": "#book@href"
        }}
    }}"##,
        json_str = serde_json::to_string(&format!("@js:{script}")).unwrap()
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(
        books[0].name,
        "true|true|true|true|true|true|true|true|true|true|true|true|true|true|true|true|true|true|true"
    );
}

#[test]
fn legacy_chain_list_js_replace_url_first_and_lookbehind_regex() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured);
    let raw = format!(
        r##"{{
        "bookSourceName": "chain-compat",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/chain",
        "ruleSearch": {{
            "bookList": "id.sitebox@dl",
            "name": "dt a.0@text",
            "author": "@js:java.getElements('dt a').filter(function(e){{ return e.attr('href') === '/book/1'; }}).text()",
            "kind": "@js:java.getElements('a').filter(function(e){{ return e.attr('href') === '/book/1'; }}).first().text()",
            "lastChapter": "@js:'Book 1'.replace(/\\(/g, '')\n##1##N",
            "bookUrl": "dt a@href",
            "intro": "dt a.0@href##(?<=/)book##BOOK"
        }},
        "ruleBookInfo": {{
            "name": "dt a.0@text",
            "tocUrl": "a@href"
        }}
    }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    assert_eq!(source.report().mode, RunMode::NeedsJs);
    assert!(
        source.report().issues.is_empty(),
        "{:?}",
        source.report().issues
    );
    let books = source.search("x", 1).unwrap();
    assert_eq!(books.len(), 1, "{books:?}");
    assert_eq!(books[0].name, "Book One");
    assert_eq!(books[0].author, "Book One");
    assert_eq!(books[0].kind, "Book One");
    assert_eq!(books[0].last_chapter, "Book N");
    assert_eq!(books[0].intro, "/BOOK/1");
    assert_eq!(books[0].book_url, format!("http://127.0.0.1:{port}/book/1"));

    let info = source
        .info(&format!("http://127.0.0.1:{port}/chain"))
        .unwrap();
    assert_eq!(info.name, "Book One");
    assert_eq!(info.toc_url, format!("http://127.0.0.1:{port}/book/1"));
}

#[test]
fn single_quoted_source_headers_are_parsed_leniently() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured.clone());
    let raw = format!(
        r##"{{
        "bookSourceName": "single-quoted-header",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "header": "{{'X-Lenient': 'yes', 'User-Agent': 'single-quote-agent'}}",
        "searchUrl": "/selector",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": "p.a.0@text",
            "bookUrl": "a#book@href"
        }}
    }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books[0].name, "A");
    let requests = captured.lock().unwrap();
    let request = requests.first().expect("request captured");
    assert_eq!(
        request.headers.get("x-lenient").map(String::as_str),
        Some("yes")
    );
    assert_eq!(
        request.headers.get("user-agent").map(String::as_str),
        Some("single-quote-agent")
    );
}

#[test]
fn str_response_headers_supports_named_multi_cookie_and_map_access() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured);
    let script = r#"@js:(function () {
        var r = java.get(String(source.getKey()) + '/multi-cookie', new java.util.HashMap());
        var lst = r.headers('Set-Cookie');
        var named = lst && lst.size() === 2
            && String(lst.get(0)).indexOf('_a=1') === 0
            && String(lst.get(1)).indexOf('_b=2') === 0;
        var mp = r.headers();
        var mapAccess = !!mp && String(mp.get('content-type')).indexOf('text/plain') >= 0;
        return named + '|' + mapAccess;
    })()"#;
    let raw = format!(
        r##"{{
        "bookSourceName": "str-response-headers",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/ex",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": {json_str},
            "bookUrl": "#book@href"
        }}
    }}"##,
        json_str = serde_json::to_string(script).unwrap()
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books[0].name, "true|true");
}

#[test]
fn js_script_inputs_outputs_coercion_and_result_rebinding_match_legacy_rules() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured);
    let engine = Engine::new(Config::default()).unwrap();

    let html_source = format!(
        r##"{{
        "bookSourceName": "js-scalar",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/post-search",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": "@js:result.select('a.name').first().text() + '|' + result.tagName()",
            "author": "@js:['a','b']",
            "intro": "@js:result = ['x', null, 'y']",
            "kind": "@js:'array coercion'",
            "lastChapter": "{{{{['u','v']}}}}",
            "wordCount": "@js:result = 0",
            "updateTime": "@js:result = 'only-rebound'",
            "bookUrl": "@js:'/book/1'"
        }}
    }}"##
    );
    let source = engine.compile_json(&html_source).unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books.len(), 1, "{books:?}");
    let book = &books[0];
    assert_eq!(book.name, "Post Book|div");
    assert_eq!(book.author, "a,b");
    assert_eq!(book.intro, "x,,y");
    assert_eq!(book.last_chapter, "u,v");
    assert_eq!(book.word_count, "0");
    assert_eq!(book.update_time, "only-rebound");

    let element_source = format!(
        r##"{{
        "bookSourceName": "js-single-element",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/post-search",
        "ruleSearch": {{
            "bookList": "a.name",
            "name": "@js:result.tagName() + ':' + result.text() + '|' + result.attr('href')",
            "author": "@js:'ok'",
            "bookUrl": "@js:'/book/1'"
        }}
    }}"##
    );
    let books = engine
        .compile_json(&element_source)
        .unwrap()
        .search("x", 1)
        .unwrap();
    assert_eq!(
        books.first().map(|book| book.name.as_str()),
        Some("a:Post Book|/book/1")
    );

    let list_source = format!(
        r##"{{
        "bookSourceName": "js-list",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/selector",
        "ruleSearch": {{
            "bookList": "#list p, a#book<js>[{{name: result.length + '|' + result.first().tagName() + '|' + result.select('a').size() + '|' + result.attr('id'), url: '/book/1'}}]</js>",
            "name": "name",
            "author": "@js:'ok'",
            "bookUrl": "url"
        }}
    }}"##
    );
    let books = engine
        .compile_json(&list_source)
        .unwrap()
        .search("x", 1)
        .unwrap();
    assert_eq!(
        books.first().map(|book| book.name.as_str()),
        Some("6|p|1|book")
    );

    let json_source = format!(
        r##"{{
        "bookSourceName": "js-json-input",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/api-search",
        "ruleSearch": {{
            "bookList": "$[*]",
            "name": "@js:result.title + '|' + typeof result + '|' + (String(result).indexOf('JSON Book') > 0)",
            "author": "@js:result = 'json-rebind'",
            "bookUrl": "@js:'/book/' + result.ID"
        }}
    }}"##
    );
    let books = engine
        .compile_json(&json_source)
        .unwrap()
        .search("x", 1)
        .unwrap();
    assert_eq!(
        books.first().map(|book| book.name.as_str()),
        Some("JSON Book|object|true")
    );
    assert_eq!(
        books.first().map(|book| book.author.as_str()),
        Some("json-rebind")
    );

    let text_list_source = format!(
        r##"{{
        "bookSourceName": "js-list-from-text",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/post-search",
        "ruleSearch": {{
            "bookList": "@js:[typeof result + '|' + (result.indexOf('class=\"book\"') >= 0)]",
            "name": "@js:result",
            "author": "@js:'ok'",
            "bookUrl": "@js:'/book/1'"
        }}
    }}"##
    );
    let books = engine
        .compile_json(&text_list_source)
        .unwrap()
        .search("x", 1)
        .unwrap();
    assert_eq!(
        books.first().map(|book| book.name.as_str()),
        Some("string|true")
    );
}

#[test]
fn toc_script_errors_surface_as_warnings_without_dropping_chapters() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured);
    let engine = Engine::new(Config::default()).unwrap();
    let raw = format!(
        r##"{{
        "bookSourceName": "toc-warnings",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "ruleToc": {{
            "preUpdateJs": "throw new Error('broken pre update')",
            "chapterList": "a.name",
            "chapterName": "text",
            "chapterUrl": "href",
            "formatJs": "throw new Error('broken format ' + title)"
        }}
    }}"##
    );
    let source = engine.compile_json(&raw).unwrap();
    let book = rule_rt::Book {
        toc_url: format!("http://127.0.0.1:{port}/post-search"),
        ..Default::default()
    };
    let outcome = source.toc_outcome(&book).unwrap();
    assert_eq!(outcome.chapters.len(), 1);
    assert_eq!(outcome.chapters[0].title, "Post Book");
    assert!(
        outcome
            .warnings
            .iter()
            .any(|warning| warning.contains("preUpdateJs") && warning.contains("broken pre update")),
        "{:?}",
        outcome.warnings
    );
    assert!(
        outcome
            .warnings
            .iter()
            .any(|warning| warning.contains("toc.formatJs index=1")
                && warning.contains("broken format")),
        "{:?}",
        outcome.warnings
    );
}

#[test]
fn jsonpath_xpath_and_regex_edge_cases_match_upstream_rules() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let (port, _handle) = serve(captured);
    let engine = Engine::new(Config::default()).unwrap();

    let json_source = format!(
        r##"{{
        "bookSourceName": "jsonpath-edges",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/rules-json",
        "ruleSearch": {{
            "bookList": "$.items[*]",
            "name": "$.name",
            "author": "{{{{$.id}}}}-{{{{$.name}}}}",
            "intro": "$.tags[*]",
            "kind": "@js:result.tags.join('+')",
            "lastChapter": "$.name||$.missing",
            "wordCount": "$.id%%$.tags[*]",
            "bookUrl": "/book/{{{{$.id}}}}"
        }}
    }}"##
    );
    let books = engine
        .compile_json(&json_source)
        .unwrap()
        .search("x", 1)
        .unwrap();
    assert_eq!(books.len(), 2, "{books:?}");
    assert_eq!(books[0].name, "one");
    assert_eq!(books[0].author, "1-one");
    assert_eq!(books[0].intro, "a\nb");
    assert_eq!(books[0].kind, "a+b");
    assert_eq!(books[0].last_chapter, "one");
    assert_eq!(books[0].word_count, "1\na\nb");
    assert_eq!(books[0].book_url, format!("http://127.0.0.1:{port}/book/1"));
    assert_eq!(books[1].intro, "c");
    assert_eq!(books[1].book_url, format!("http://127.0.0.1:{port}/book/2"));

    let html_source = format!(
        r##"{{
        "bookSourceName": "xpath-edges",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/rules-html",
        "ruleSearch": {{
            "bookList": "#root",
            "name": "@xpath://p[@data-id='2']/text()",
            "author": "@xpath://p[@data-id='1']/b::text",
            "intro": "@xpath://a/@href",
            "kind": "@xpath://p[@data-id='1']::text",
            "lastChapter": "@xpath://p[@data-id='1']/b::html",
            "bookUrl": "@js:'/book/1'"
        }}
    }}"##
    );
    let books = engine
        .compile_json(&html_source)
        .unwrap()
        .search("x", 1)
        .unwrap();
    assert_eq!(books.len(), 1, "{books:?}");
    assert_eq!(books[0].name, "B");
    assert_eq!(books[0].author, "bold");
    assert_eq!(books[0].intro, "/x?y=1");
    assert_eq!(books[0].kind, "A bold");
    assert_eq!(books[0].last_chapter, "bold");
    assert_eq!(books[0].book_url, format!("http://127.0.0.1:{port}/book/1"));

    let filter_source = format!(
        r##"{{
        "bookSourceName": "jsonpath-filter",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/rules-json",
        "ruleSearch": {{
            "bookList": "$.items[?(@.id > 1)]",
            "name": "$.name",
            "bookUrl": "@js:'/book/' + result.id"
        }}
    }}"##
    );
    let books = engine
        .compile_json(&filter_source)
        .unwrap()
        .search("x", 1)
        .unwrap();
    assert_eq!(books.len(), 1, "{books:?}");
    assert_eq!(books[0].name, "two");
}
