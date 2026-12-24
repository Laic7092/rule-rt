//! Regression tests ported from upstream Legado's JVM test suite.
//!
//! Each test names the upstream file/case it mirrors and keeps the original
//! fixture/assertion semantics, adapted only at the entry point (local HTTP
//! fixture instead of direct Kotlin API calls).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use base64::Engine as _;
use serde_json::{json, Value};

use rule_rt::{Book, Chapter, CompiledSource, Config, Engine, ReviewPageLocals, SearchBook};

#[derive(Clone, Debug)]
#[allow(dead_code)]
struct Captured {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

#[derive(Clone)]
struct ResponseSpec {
    status: u16,
    content_type: String,
    body: Vec<u8>,
    headers: Vec<(String, String)>,
}

impl ResponseSpec {
    fn html(body: impl Into<String>) -> Self {
        Self {
            status: 200,
            content_type: "text/html; charset=utf-8".to_string(),
            body: body.into().into_bytes(),
            headers: Vec::new(),
        }
    }

    fn json(body: impl Into<String>) -> Self {
        Self {
            status: 200,
            content_type: "application/json; charset=utf-8".to_string(),
            body: body.into().into_bytes(),
            headers: Vec::new(),
        }
    }

    fn bytes(content_type: &str, body: Vec<u8>, headers: Vec<(&str, &str)>) -> Self {
        Self {
            status: 200,
            content_type: content_type.to_string(),
            body,
            headers: headers
                .into_iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect(),
        }
    }
}

fn serve(
    handler: impl Fn(&Captured) -> ResponseSpec + Send + Sync + 'static,
) -> (u16, Arc<Mutex<Vec<Captured>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let captured_thread = captured.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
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
            let request = Captured {
                method,
                path,
                headers,
                body,
            };
            captured_thread.lock().unwrap().push(request.clone());
            let response = handler(&request);
            let mut head = format!(
                "HTTP/1.1 {} X\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n",
                response.status,
                response.content_type,
                response.body.len()
            );
            for (name, value) in &response.headers {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
            head.push_str("\r\n");
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&response.body);
        }
    });
    (port, captured)
}

fn compile_for_port(port: u16, mut source: Value) -> CompiledSource {
    let base = format!("http://127.0.0.1:{port}");
    source["bookSourceName"] = json!("ported-fixture");
    source["bookSourceUrl"] = json!(base);
    let raw = source.to_string();
    Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap()
}

fn search_full(
    handler: impl Fn(&Captured) -> ResponseSpec + Send + Sync + 'static,
    mut source: Value,
) -> (Vec<SearchBook>, Arc<Mutex<Vec<Captured>>>) {
    let (port, captured) = serve(handler);
    if source.get("searchUrl").is_none() {
        source["searchUrl"] = json!("/fixture");
    }
    let compiled = compile_for_port(port, source);
    let books = compiled.search("x", 1).unwrap();
    (books, captured)
}

fn search_with(
    handler: impl Fn(&Captured) -> ResponseSpec + Send + Sync + 'static,
    rule_search: Value,
) -> Vec<SearchBook> {
    search_full(handler, json!({ "ruleSearch": rule_search })).0
}

fn search_html(html: &'static str, rule_search: Value) -> Vec<SearchBook> {
    search_with(move |_| ResponseSpec::html(html), rule_search)
}

fn ids_for_selector(html: &'static str, selector: &str) -> Vec<String> {
    search_html(
        html,
        json!({
            "bookList": selector,
            "name": "@js:result.attr('id')",
            "bookUrl": "@js:'/book/' + result.attr('id')"
        }),
    )
    .into_iter()
    .map(|book| book.name)
    .collect()
}

// ---------------------------------------------------------------------------
// app/src/test/java/io/legado/app/model/analyzeRule/AnalyzeByJSoupDomTest.kt
// The remaining DOM cases live in tests/upstream_dom.rs; these two cover the
// chained-selection and exact ordering/identity cases beyond that file.
// ---------------------------------------------------------------------------

#[test]
fn ported_chained_element_selection_preserves_the_original_document() {
    let html = r#"<div class=list><p><a href='/book'>Book</a></p></div>"#;
    let rules = json!({
        "bookList": "class.list@tag.p@tag.a",
        "name": "text",
        "bookUrl": "href"
    });
    for _ in 0..2 {
        let books = search_html(html, rules.clone());
        assert_eq!(books.len(), 1);
        assert_eq!(books[0].name, "Book");
    }
}

#[test]
fn ported_positive_and_negative_indexes_keep_selection_order() {
    let html = r#"<p><a id=a>A</a><a id=b>B</a><a id=c>C</a></p>"#;
    assert_eq!(ids_for_selector(html, "tag.a[-1,0]"), vec!["c", "a"]);
    assert_eq!(ids_for_selector(html, "tag.a.0"), vec!["a"]);
}

// ---------------------------------------------------------------------------
// app/src/test/java/io/legado/app/model/analyzeRule/AnalyzeRuleElementsNormalizationTest.kt
// ---------------------------------------------------------------------------

#[test]
fn ported_javascript_array_results_become_usable_element_lists() {
    let books = search_html(
        "<html><body>ignored</body></html>",
        json!({
            "bookList": "@js:[1, null, 2]",
            "name": "@js:String(result)",
            "bookUrl": "@js:'/book/' + String(result)"
        }),
    );
    let names = books.into_iter().map(|book| book.name).collect::<Vec<_>>();
    assert_eq!(names, vec!["1", "2"]);
}

// ---------------------------------------------------------------------------
// app/src/test/java/io/legado/app/SourceCompatibilityTest.kt
// ---------------------------------------------------------------------------

#[test]
fn ported_native_object_uses_json_path_rules() {
    fn handler(_: &Captured) -> ResponseSpec {
        ResponseSpec::json(
            r#"{"book":{"title":"Nested"},"items":[{"name":"First"},{"name":"Second"}]}"#,
        )
    }

    let books = search_with(
        handler,
        json!({
            "bookList": "$.items[*]",
            "name": "$.name",
            "bookUrl": "@js:'/book/' + result.name"
        }),
    );
    assert_eq!(
        books
            .iter()
            .map(|book| book.name.as_str())
            .collect::<Vec<_>>(),
        vec!["First", "Second"]
    );

    let books = search_with(
        handler,
        json!({
            "bookList": "$",
            "name": "$.book.title",
            "bookUrl": "@js:'/book/nested'"
        }),
    );
    assert_eq!(books.first().map(|book| book.name.as_str()), Some("Nested"));

    let books = search_with(
        handler,
        json!({
            "bookList": "$.missing[*]",
            "name": "$.name",
            "bookUrl": "$.url"
        }),
    );
    assert!(books.is_empty(), "missing JSONPath list must be empty");
}

#[test]
fn ported_escaped_json_path_like_key_keeps_direct_access() {
    let books = search_with(
        |_| ResponseSpec::json(r#"{"$.literal":"plain"}"#),
        json!({
            "bookList": "$",
            "name": "@@$.literal",
            "bookUrl": "@js:'/book/1'"
        }),
    );
    assert_eq!(books.first().map(|book| book.name.as_str()), Some("plain"));
}

#[test]
fn ported_jsoup_elements_keep_legacy_attribute_access_from_java_bindings() {
    let html = r#"<a id="video-artist-name" href="/artist/1">Artist</a>"#;
    let books = search_html(
        html,
        json!({
            "bookList": "body",
            "name": r#"@js:(function () {
                const elements = java.getElements('#video-artist-name');
                const summary = [
                    elements.attr('href'),
                    elements.text(),
                    elements.html(),
                    elements.length,
                    elements[0].tagName()
                ];
                elements[0] = 'replacement';
                summary.push(String(elements[0]));
                return summary.join('|');
            })()"#,
            "bookUrl": "@js:'/book/1'"
        }),
    );
    assert_eq!(
        books.first().map(|book| book.name.as_str()),
        Some("/artist/1|Artist|Artist|1|a|replacement")
    );
}

// ---------------------------------------------------------------------------
// app/src/test/java/io/legado/app/data/entities/BaseSourceHeaderTest.kt
// ---------------------------------------------------------------------------

#[test]
fn ported_legacy_single_quoted_header_json_is_accepted() {
    let (books, captured) = search_full(
        |_| ResponseSpec::html(r#"<div class="book"><a href="/book/1">Book</a></div>"#),
        json!({
            "header": "{Referer:'https://example.com/', 'User-Agent':'test'}",
            "ruleSearch": {
                "bookList": "div.book",
                "name": "a@text",
                "bookUrl": "a@href"
            }
        }),
    );
    assert_eq!(books.len(), 1);
    let captured = captured.lock().unwrap();
    let request = captured.last().expect("request captured");
    assert_eq!(
        request.headers.get("referer").map(String::as_str),
        Some("https://example.com/")
    );
    assert_eq!(
        request.headers.get("user-agent").map(String::as_str),
        Some("test")
    );
}

#[test]
fn ported_wrapped_header_scripts_allow_surrounding_whitespace_and_mixed_case() {
    for (header, expected) in [
        ("\n <JS>({ 'X-Test': 'tag' })</JS>\t", "tag"),
        (" \t@JS:({ 'X-Test': 'prefix' })\n", "prefix"),
    ] {
        let (books, captured) = search_full(
            |_| ResponseSpec::html(r#"<div class="book"><a href="/book/1">Book</a></div>"#),
            json!({
                "header": header,
                "ruleSearch": {
                    "bookList": "div.book",
                    "name": "a@text",
                    "bookUrl": "a@href"
                }
            }),
        );
        assert_eq!(books.len(), 1);
        let captured = captured.lock().unwrap();
        let request = captured.last().expect("request captured");
        assert_eq!(
            request.headers.get("x-test").map(String::as_str),
            Some(expected),
            "header={header:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// app/src/androidTest/java/io/legado/app/model/webBook/SourceContentCompatibilityTest.kt
// and app/src/androidTest/assets/issue1180-content-rules.json
// ---------------------------------------------------------------------------

fn run_content_pipeline(
    chapter_html: &'static str,
    content_rule: Value,
    expected_book_name: &str,
) -> (CompiledSource, Book, String) {
    let (port, _captured) = serve(move |request| match request.path.as_str() {
        "/search" => {
            ResponseSpec::html(r#"<div class="book"><a href="/book/1">测试书籍</a></div>"#)
        }
        "/book/1" => ResponseSpec::html(
            r#"<html><body><h1>测试书籍</h1><a id="toc" href="/toc">目录</a></body></html>"#,
        ),
        "/toc" => ResponseSpec::html(
            r#"<html><body><div id="list"><a href="/chapter">第一章</a></div></body></html>"#,
        ),
        "/chapter" => ResponseSpec::html(chapter_html),
        _ => ResponseSpec::html("missing"),
    });
    let source = json!({
        "bookSourceName": "ported-content",
        "bookSourceUrl": format!("http://127.0.0.1:{port}"),
        "searchUrl": "/search",
        "ruleSearch": {
            "bookList": "div.book",
            "name": "a@text",
            "bookUrl": "a@href"
        },
        "ruleBookInfo": {
            "name": "h1@text",
            "tocUrl": "#toc@href"
        },
        "ruleToc": {
            "chapterList": "#list a",
            "chapterName": "text",
            "chapterUrl": "href"
        },
        "ruleContent": content_rule
    });
    let compiled = compile_for_port(port, source);
    let books = compiled.search("x", 1).unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, expected_book_name);
    let book = compiled.info(&books[0].book_url).unwrap();
    let toc = compiled.toc(&book).unwrap();
    assert_eq!(toc.len(), 1);
    let content = compiled.content(&book, &toc[0]).unwrap();
    (compiled, book, content)
}

#[test]
fn ported_original_text_node_and_replacement_rules_retain_chapter_content() {
    let html = r#"<div class="chapter_content">您现在阅读的是<a href="https://www.303wx.com">303文学<a/>www.303wx.com提供的《示例》<br>正文第一段<br>正文第二段<br>【请收藏 303文学 303wx.com】</div>"#;
    let (_, _, content) = run_content_pipeline(
        html,
        json!({
            "content": ".chapter_content@textNodes##",
            "nextContentUrl": "text.下一页@href",
            "replaceRegex": "##【请收藏 303文学 303wx.com】|.*www.303wx.com.*|您现在阅读的是##"
        }),
        "测试书籍",
    );
    let lines = content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>();
    assert_eq!(lines, vec!["正文第一段", "正文第二段"]);
}

#[test]
fn ported_legacy_text_next_content_url_fetches_the_following_page() {
    let (port, captured) = serve(|request| match request.path.as_str() {
        "/search" => {
            ResponseSpec::html(r#"<div class="book"><a href="/book/1">测试书籍</a></div>"#)
        }
        "/book/1" => ResponseSpec::html(
            r#"<html><body><h1>测试书籍</h1><a id="toc" href="/toc">目录</a></body></html>"#,
        ),
        "/toc" => ResponseSpec::html(
            r#"<html><body><div id="list"><a href="/chapter">第一章</a></div></body></html>"#,
        ),
        "/chapter" => ResponseSpec::html(
            r#"<html><body><div class="chapter_content">第一页内容<a href="/chapter2">下一页</a></div></body></html>"#,
        ),
        "/chapter2" => ResponseSpec::html(
            r#"<html><body><div class="chapter_content">第二页内容</div></body></html>"#,
        ),
        _ => ResponseSpec::html("missing"),
    });
    let compiled = compile_for_port(
        port,
        json!({
            "searchUrl": "/search",
            "ruleSearch": {
                "bookList": "div.book",
                "name": "a@text",
                "bookUrl": "a@href"
            },
            "ruleBookInfo": {
                "name": "h1@text",
                "tocUrl": "#toc@href"
            },
            "ruleToc": {
                "chapterList": "#list a",
                "chapterName": "text",
                "chapterUrl": "href"
            },
            "ruleContent": {
                "content": ".chapter_content@textNodes",
                "nextContentUrl": "text.下一页@href"
            }
        }),
    );
    let books = compiled.search("x", 1).unwrap();
    assert_eq!(books.len(), 1);
    let book = &books[0];
    let info = compiled.info(&book.book_url).unwrap();
    let toc = compiled.toc(&info).unwrap();
    assert_eq!(toc.len(), 1);
    let content = compiled.content(&info, &toc[0]).unwrap();
    assert!(content.contains("第一页内容"), "{content}");
    assert!(content.contains("第二页内容"), "{content}");
    let paths: Vec<String> = captured
        .lock()
        .unwrap()
        .iter()
        .map(|request| request.path.clone())
        .collect();
    assert_eq!(
        paths
            .iter()
            .filter(|path| path.as_str() == "/chapter2")
            .count(),
        1,
        "{paths:?}"
    );
}

#[test]
fn ported_xpath_text_selects_direct_text_nodes_only() {
    let html = r#"<div class="chapter_content">您现在阅读的是<a href="https://www.303wx.com">303文学<a/>www.303wx.com提供的《示例》<br>正文第一段<br>正文第二段<br>【请收藏 303文学 303wx.com】</div>"#;
    let (_, _, content) = run_content_pipeline(
        html,
        json!({
            "content": "@xpath://div[@class='chapter_content']/text()"
        }),
        "测试书籍",
    );
    assert!(content.contains("正文第一段"), "{content}");
    assert!(content.contains("正文第二段"), "{content}");
    assert!(!content.contains("303文学\n"), "{content}");
}

#[test]
fn ported_javascript_base64_and_book_name_replacement_rules_retain_content() {
    let book_name = "测试书籍";
    let encoded = base64::engine::general_purpose::STANDARD.encode(format!(
        "<p>正文第一段</p><p>正文第二段</p><p>喜欢{book_name}</p>"
    ));
    let html = Box::leak(format!("<script>var content='{encoded}';</script>").into_boxed_str());
    let (_, _, content) = run_content_pipeline(
        html,
        json!({
            "content": r##"<js>
var bes = result.match(/PHA\+[A-Za-z0-9+\/]+={0,2}/g);
if (!bes) {
    var ml = java.webView(null, baseUrl, null);
    var txt = java.getString("#txt@html");
    java.longToast("正文解密失败，转为webView动态加载。");
} else {
    var result = [];
    for (var i = 0; i < bes.length; i++) {
        var bsej = java.base64Decode(bes[i]);
        var txtt = String(bsej);
        result.push(txtt);
    }
    var txt = result.join('\n');
}
txt;
</js>"##,
            "nextContentUrl": r##"<js>
var u = result.match(/var hhekgsv='(\/\d+\/\d+\/\d+_\d+\.html)';/);
u ? u[1] : "";
</js>"##,
            "replaceRegex": "##本小章还未完.*精彩内容！|(喜欢|请大家收藏.*){{book.name}}|小主.*后面更精彩！|这章没有.*继续阅读！"
        }),
        book_name,
    );
    assert!(content.contains("正文第一段"), "{content}");
    assert!(content.contains("正文第二段"), "{content}");
    assert!(!content.contains(book_name), "{content}");
}

// ---------------------------------------------------------------------------
// app/src/test/java/io/legado/app/SourceCompatibilityTest.kt (compression)
// ---------------------------------------------------------------------------

#[test]
fn ported_brotli_response_is_transparently_decompressed() {
    let compressed = hex::decode(
        "1bce00009c05ceb9f028d14e416230f718960a537b0922d2f7b6adef56532c08dff44551516690131494db\
         6021c7e3616c82c1bc2416abb919aaa06e8d30d82cc2981c2f5c900bfb8ee29d5c03deb1c0dacff80e\
         abe82ba64ed250a497162006824684db917963ecebe041b352a3e62d629cc97b95cac24265b175171e\
         5cb384cd0912aeb5b5dd9555f2dd1a9b20688201"
            .replace(char::is_whitespace, ""),
    )
    .unwrap();
    let books = search_with(
        move |_| {
            ResponseSpec::bytes(
                "application/json; charset=utf-8",
                compressed.clone(),
                vec![("Content-Encoding", "br")],
            )
        },
        json!({
            "bookList": "$",
            "name": "$.brotli",
            "bookUrl": "@js:'/book/1'"
        }),
    );
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, "true");
}

// ---------------------------------------------------------------------------
// app/src/test/java/io/legado/app/SourceCompatibilityTest.kt (JS helpers)
// ---------------------------------------------------------------------------

#[test]
fn ported_js_crypto_methods_remain_callable_through_eval_and_dynamic_call() {
    let books = search_html(
        "<html><body>fixture</body></html>",
        json!({
            "bookList": "body",
            "name": r#"@js:(function () {
                const directType = typeof java.createSymmetricCrypto;
                const directCall = java.createSymmetricCrypto(
                    'AES/CBC/PKCS5Padding',
                    '0123456789abcdef',
                    'abcdef0123456789'
                ) != null;
                const nested = (function() {
                    return eval("eval(\"var crypto = java.createSymmetricCrypto; " +
                        "[typeof java.createSymmetricCrypto, typeof crypto, " +
                        "crypto('AES/CBC/PKCS5Padding', '0123456789abcdef', " +
                        "'abcdef0123456789') != null].join(':')\")");
                })();
                const method = java['create' + 'SymmetricCrypto'];
                const dynamic = [typeof method, method.call(
                    java,
                    'AES/CBC/PKCS5Padding',
                    '0123456789abcdef',
                    'abcdef0123456789'
                ) != null].join(':');
                return [directType, directCall].join(':') + '|' + nested + '|' + dynamic;
            })()"#,
            "bookUrl": "@js:'/book/1'"
        }),
    );
    assert_eq!(
        books.first().map(|book| book.name.as_str()),
        Some("function:true|function:function:true|function:true")
    );
}

// ---------------------------------------------------------------------------
// app/src/test/java/io/legado/app/SourceCompatibilityTest.kt (compression)
// ---------------------------------------------------------------------------

#[test]
fn ported_gzip_and_deflate_responses_are_transparently_decompressed() {
    use flate2::write::{DeflateEncoder, GzEncoder};
    use flate2::Compression;
    use std::io::Write;

    let text = "existing compression remains supported";
    let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
    gzip.write_all(text.as_bytes()).unwrap();
    let gzip = gzip.finish().unwrap();
    let mut deflate = DeflateEncoder::new(Vec::new(), Compression::default());
    deflate.write_all(text.as_bytes()).unwrap();
    let deflate = deflate.finish().unwrap();

    for (encoding, body) in [("gzip", gzip), ("deflate", deflate)] {
        let books = search_with(
            move |_| {
                ResponseSpec::bytes(
                    "text/plain; charset=utf-8",
                    body.clone(),
                    vec![("Content-Encoding", encoding)],
                )
            },
            json!({
                "bookList": "body",
                "name": "text",
                "bookUrl": "@js:'/book/1'"
            }),
        );
        assert_eq!(books.len(), 1);
        assert_eq!(books[0].name, text, "{encoding}");
    }
}

#[test]
fn ported_supported_and_ignored_url_timeout_values_are_accepted() {
    for option in [
        r#"{"timeout":5000}"#,
        r#"{"timeout":"5000"}"#,
        r#"{"timeout":5000.0}"#,
        r#"{"timeout":0}"#,
        r#"{"timeout":-1}"#,
        r#"{"timeout":1.5}"#,
        r#"{"followRedirects":true}"#,
        r#"{"followRedirects":"1"}"#,
        r#"{"followRedirects":0}"#,
        r#"{"followRedirects":"false"}"#,
        r#"{"followRedirects":2}"#,
        r#"{"followRedirects":"yes"}"#,
    ] {
        let source = json!({
            "searchUrl": format!("/fixture,{option}"),
            "ruleSearch": {
                "bookList": "div.book",
                "name": "a@text",
                "bookUrl": "a@href"
            }
        });
        let (books, _captured) = search_full(
            |_| ResponseSpec::html(r#"<div class="book"><a href="/book/1">Book</a></div>"#),
            source,
        );
        assert_eq!(books.len(), 1, "URL option should remain usable: {option}");
    }
}

// ---------------------------------------------------------------------------
// app/src/test/java/io/legado/app/model/analyzeRule/ReviewRuleParserFallbackTest.kt
// and ReviewRuleParserTest.kt
// ---------------------------------------------------------------------------

fn compile_review(rule_review: Value) -> CompiledSource {
    let source = json!({
        "bookSourceName": "ported-review",
        "bookSourceUrl": "https://example.com",
        "ruleReview": rule_review
    });
    Engine::new(Config::default())
        .unwrap()
        .compile_json(&source.to_string())
        .unwrap()
}

fn review_book() -> Book {
    Book {
        name: "Book".to_string(),
        book_url: "https://example.com/book".to_string(),
        ..Default::default()
    }
}

fn review_chapter() -> Chapter {
    Chapter {
        title: "Chapter 1".to_string(),
        url: "https://example.com/chapter/1".to_string(),
        ..Default::default()
    }
}

#[test]
fn ported_missing_optional_review_jsonpath_fields_stay_empty_without_warnings() {
    let source = compile_review(json!({
        "detailListRule": "$.items",
        "detailAvatarRule": "$.UserHeadIcon",
        "detailNameRule": "$.UserName",
        "detailBadgeRule": "$.TitleInfoList[*].TitleImage",
        "detailContentRule": "$.Content",
        "replyListRule": "$.replies",
        "replyAvatarRule": "$.UserHeadIcon",
        "replyNameRule": "$.UserName",
        "replyBadgeRule": "$.TitleInfoList[*].TitleImage",
        "replyContentRule": "$.Content"
    }));
    let page = source
        .review_detail_from_body(
            r#"{
                "items": [{
                    "UserName": "Alice",
                    "Content": "Hello",
                    "replies": [{"UserName": "Bob", "Content": "Reply"}]
                }]
            }"#,
            "https://example.com/chapter/1",
            &review_book(),
            &review_chapter(),
            &ReviewPageLocals::new("1", "key", "1"),
        )
        .unwrap();
    assert!(page.warnings.is_empty(), "{:?}", page.warnings);
    assert_eq!(page.items.len(), 1);
    let item = &page.items[0];
    assert_eq!(item.name.as_deref(), Some("Alice"));
    assert_eq!(item.avatar, None);
    assert!(item.badges.is_empty());
    assert_eq!(item.replies.len(), 1);
    let reply = &item.replies[0];
    assert_eq!(reply.name.as_deref(), Some("Bob"));
    assert_eq!(reply.avatar, None);
    assert!(reply.badges.is_empty());
}

#[test]
fn ported_summary_falls_back_to_list_order_and_ignores_unusable_counts() {
    let source = compile_review(json!({
        "summaryListRule": "$.items",
        "summaryParagraphIndexRule": "$.index",
        "summaryParagraphDataRule": "$.data",
        "summaryCountRule": "$.count"
    }));
    let result = source
        .review_summary_from_body(
            r#"{
                "items": [
                    {"data": "first", "count": "2"},
                    {"count": 3},
                    {"index": 0, "count": 9},
                    {"count": 0}
                ]
            }"#,
            "https://example.com/chapter/1",
            &review_book(),
            &review_chapter(),
        )
        .unwrap();
    assert_eq!(result.counts, [(1, 2), (2, 3)].into_iter().collect());
    assert_eq!(
        result.keys,
        [(1, "first".to_string()), (2, "2".to_string())]
            .into_iter()
            .collect()
    );
    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
}

#[test]
fn ported_summary_accepts_a_json_array_string_returned_by_javascript() {
    let source = compile_review(json!({
        "summaryListRule": "@js:JSON.stringify([{index: 3, count: 4}])",
        "summaryParagraphIndexRule": "index",
        "summaryCountRule": "count"
    }));
    let result = source
        .review_summary_from_body(
            "{}",
            "https://example.com/chapter/1",
            &review_book(),
            &review_chapter(),
        )
        .unwrap();
    assert_eq!(result.counts, [(3, 4)].into_iter().collect());
    assert_eq!(result.keys, [(3, "3".to_string())].into_iter().collect());
}

#[test]
fn ported_summary_keeps_every_regex_list_match() {
    let source = compile_review(json!({
        "summaryListRule": r#":item:(\d+):(\d+)"#,
        "summaryParagraphIndexRule": "@js:result[1]",
        "summaryCountRule": "@js:result[2]"
    }));
    let result = source
        .review_summary_from_body(
            "item:1:2 item:3:4",
            "https://example.com/chapter/1",
            &review_book(),
            &review_chapter(),
        )
        .unwrap();
    assert_eq!(result.counts, [(1, 2), (3, 4)].into_iter().collect());
}

// ---------------------------------------------------------------------------
// app/src/test/java/io/legado/app/model/webBook/WebBookTest.kt
// ---------------------------------------------------------------------------

#[test]
fn ported_volume_placeholder_stays_empty_when_content_rule_is_absent() {
    let source = compile_for_port(1, json!({ "bookSourceName": "Test source" }));
    let book = Book {
        book_url: "https://source.example/book/1".to_string(),
        name: "Book".to_string(),
        ..Default::default()
    };
    let chapter = Chapter {
        url: "Volume 1#0".to_string(),
        title: "Volume 1".to_string(),
        is_volume: true,
        ..Default::default()
    };
    let outcome = source.content_outcome(&book, &chapter).unwrap();
    assert_eq!(outcome.text, "");
}

#[test]
fn ported_ordinary_chapter_returns_its_url_when_content_rule_is_absent() {
    let source = compile_for_port(1, json!({ "bookSourceName": "Test source" }));
    let book = Book {
        book_url: "https://source.example/book/1".to_string(),
        name: "Book".to_string(),
        ..Default::default()
    };
    let chapter = Chapter {
        url: "https://source.example/chapter/1".to_string(),
        title: "Chapter 1".to_string(),
        ..Default::default()
    };
    let outcome = source.content_outcome(&book, &chapter).unwrap();
    assert_eq!(outcome.text, "https://source.example/chapter/1");
}

#[test]
fn ported_volume_chapters_without_url_get_title_placeholder_and_skip_content() {
    let (port, _captured) = serve(|request| match request.path.as_str() {
        "/toc" => ResponseSpec::html(
            r#"<html><body><ul>
                <li class="volume"><span class="vol">true</span><a>Volume 1</a></li>
                <li><span class="vol"></span><a href="/chapter/1">Chapter 1</a></li>
            </ul></body></html>"#,
        ),
        _ => ResponseSpec::html("<html><body>missing</body></html>"),
    });
    let source = compile_for_port(
        port,
        json!({
            "bookSourceName": "Volume source",
            "ruleToc": {
                "chapterList": "li",
                "chapterName": "a@text",
                "chapterUrl": "a@href",
                "isVolume": "span.vol@text"
            }
        }),
    );
    let book = Book {
        book_url: format!("http://127.0.0.1:{port}/book/1"),
        toc_url: format!("http://127.0.0.1:{port}/toc"),
        name: "Book".to_string(),
        ..Default::default()
    };
    let chapters = source.toc(&book).unwrap();
    assert_eq!(chapters.len(), 2);
    assert!(chapters[0].is_volume);
    assert!(
        chapters[0].url.starts_with("Volume 1"),
        "url={}",
        chapters[0].url
    );
    assert!(!chapters[1].is_volume);
    assert_eq!(
        chapters[1].url,
        format!("http://127.0.0.1:{port}/chapter/1")
    );
    assert_eq!(
        source.content_outcome(&book, &chapters[0]).unwrap().text,
        ""
    );
}

// ---------------------------------------------------------------------------
// app/src/test/java/io/legado/app/JsTest.kt
// ---------------------------------------------------------------------------

#[test]
fn ported_js_regex_replacement_example() {
    let books = search_html(
        "<html><body><span class=\"title\">筳彩涫第七百一十四章 人头树鮺舦綸</span></body></html>",
        json!({
            "bookList": "body",
            "name": r#"span.title@text@js:s=result.match(/(.{1,6}?)(第.*)/); n=s[2].length-parseInt(6-s[1].length); s[2].substr(0,n);"#,
            "bookUrl": "@js:'/book/1'"
        }),
    );
    assert_eq!(
        books.first().map(|book| book.name.as_str()),
        Some("第七百一十四章 人头树")
    );
}

#[test]
fn ported_chapter_title_is_visible_to_content_javascript() {
    let (_, _, content) = run_content_pipeline(
        "<html><body><div id=\"content\">正文</div></body></html>",
        json!({
            "content": "@js:String(java.getString('#content@text')) + '|' + chapter.title + '|' + book.name"
        }),
        "测试书籍",
    );
    assert_eq!(content, "正文|第一章|测试书籍");
}

#[test]
fn ported_js_crypto_methods_are_callable_inside_with_and_nested_eval_scopes() {
    let books = search_html(
        "<html><body>fixture</body></html>",
        json!({
            "bookList": "body",
            "name": r#"@js:(function () {
                const directType = typeof java.createSymmetricCrypto;
                const directCall = java.createSymmetricCrypto(
                    'AES/CBC/PKCS5Padding',
                    '0123456789abcdef',
                    'abcdef0123456789'
                ) != null;
                const evalType = (function() {
                    with (java) {
                        return eval('typeof createSymmetricCrypto');
                    }
                })();
                const evalCall = (function() {
                    with (java) {
                        return eval("createSymmetricCrypto('AES/CBC/PKCS5Padding', " +
                            "'0123456789abcdef', 'abcdef0123456789') != null");
                    }
                })();
                const nested = (function() {
                    with (java) {
                        return eval("eval(\"var crypto = createSymmetricCrypto; " +
                            "[typeof createSymmetricCrypto, typeof crypto, " +
                            "crypto('AES/CBC/PKCS5Padding', '0123456789abcdef', " +
                            "'abcdef0123456789') != null].join(':')\")");
                    }
                })();
                const method = java['create' + 'SymmetricCrypto'];
                const dynamic = [typeof method, method.call(
                    java,
                    'AES/CBC/PKCS5Padding',
                    '0123456789abcdef',
                    'abcdef0123456789'
                ) != null].join(':');
                return [directType, directCall, evalType, evalCall].join(':')
                    + '|' + nested + '|' + dynamic;
            })()"#,
            "bookUrl": "@js:'/book/1'"
        }),
    );
    assert_eq!(
        books.first().map(|book| book.name.as_str()),
        Some("function:true:function:true|function:function:true|function:true")
    );
}

// ---------------------------------------------------------------------------
// app/src/test/java/io/legado/app/SourceCompatibilityTest.kt
// (remaining request-header, compression guard/error cases)
// ---------------------------------------------------------------------------

#[test]
fn ported_js_request_headers_accept_maps_and_json_strings_and_reject_invalid() {
    let (books, captured) = search_full(
        |request| match request.path.as_str() {
            "/headers-hit" => ResponseSpec::html("hit"),
            _ => ResponseSpec::html(r#"<div class="book"><a href="/book/1">Book</a></div>"#),
        },
        json!({
            "ruleSearch": {
                "bookList": "div.book",
                "name": r#"@js:(function () {
                    var base = String(source.getKey());
                    var values = [];
                    function attempt(headers) {
                        try {
                            java.get(base + '/headers-hit', headers);
                            return 'ok';
                        } catch (error) {
                            return 'threw';
                        }
                    }
                    values.push(attempt('{"X-Source":"string","X-Mode":"test"}'));
                    values.push(attempt({'X-Source':'map'}));
                    values.push(attempt(null));
                    values.push(attempt('{invalid'));
                    values.push(attempt(42));
                    return values.join('|');
                })()"#,
                "bookUrl": "a@href"
            }
        }),
    );
    assert_eq!(
        books.first().map(|book| book.name.as_str()),
        Some("ok|ok|ok|threw|threw")
    );
    let captured = captured.lock().unwrap();
    let hits: Vec<_> = captured
        .iter()
        .filter(|request| request.path == "/headers-hit")
        .collect();
    assert_eq!(
        hits.len(),
        3,
        "invalid header arguments must not send requests"
    );
    assert_eq!(
        hits[0].headers.get("x-source").map(String::as_str),
        Some("string")
    );
    assert_eq!(
        hits[0].headers.get("x-mode").map(String::as_str),
        Some("test")
    );
    assert_eq!(
        hits[1].headers.get("x-source").map(String::as_str),
        Some("map")
    );
    assert!(!hits[2].headers.contains_key("x-source"));
}

#[test]
fn ported_invalid_compressed_responses_fail_instead_of_returning_garbage() {
    for (encoding, bytes) in [("br", vec![0x11u8]), ("gzip", vec![0x00u8])] {
        let (port, _captured) = serve(move |_| {
            ResponseSpec::bytes(
                "application/octet-stream",
                bytes.clone(),
                vec![("Content-Encoding", encoding)],
            )
        });
        let source = compile_for_port(
            port,
            json!({
                "searchUrl": "/fixture,{'retry':0}",
                "ruleSearch": {
                    "bookList": "body",
                    "name": "text",
                    "bookUrl": "@js:'/book/1'"
                }
            }),
        );
        let result = source.search("x", 1);
        assert!(
            result.is_err(),
            "invalid {encoding} response should fail, got {result:?}"
        );
    }
}

#[test]
fn ported_compression_request_guards_keep_range_and_explicit_encoding_opaque() {
    let (port, captured) =
        serve(|_| ResponseSpec::html(r#"<div class="book"><a href="/book/1">Book</a></div>"#));
    let source = compile_for_port(
        port,
        json!({
            "searchUrl": "/fixture",
            "ruleSearch": {
                "bookList": "div.book",
                "name": "a@text",
                "bookUrl": "a@href"
            }
        }),
    );
    assert_eq!(source.search("x", 1).unwrap().len(), 1);
    {
        let captured = captured.lock().unwrap();
        let headers = &captured.last().unwrap().headers;
        let accept = headers.get("accept-encoding").cloned().unwrap_or_default();
        for coding in ["gzip", "deflate", "br"] {
            assert!(
                accept.split(',').any(|part| part.trim() == coding),
                "default Accept-Encoding should advertise {coding}, got {accept:?}"
            );
        }
    }

    for (name, value, expected) in [
        ("Range", "bytes=0-10", None),
        ("Accept-Encoding", "identity", Some("identity")),
    ] {
        let source = compile_for_port(
            port,
            json!({
                "searchUrl": "/fixture",
                "header": format!(r#"{{"{name}":"{value}"}}"#),
                "ruleSearch": {
                    "bookList": "div.book",
                    "name": "a@text",
                    "bookUrl": "a@href"
                }
            }),
        );
        assert_eq!(source.search("x", 1).unwrap().len(), 1);
        let captured = captured.lock().unwrap();
        let actual = captured
            .last()
            .unwrap()
            .headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str);
        assert_eq!(actual, Some(value));
        if name == "Range" {
            assert!(
                !captured
                    .last()
                    .unwrap()
                    .headers
                    .contains_key("accept-encoding"),
                "Range request must not get transparent Accept-Encoding"
            );
        } else {
            assert_eq!(
                captured
                    .last()
                    .unwrap()
                    .headers
                    .get("accept-encoding")
                    .map(String::as_str),
                expected
            );
        }
    }
}

#[test]
fn ported_cryptojs_supports_hashes_hmac_and_base64() {
    let books = search_html(
        "<html><body>fixture</body></html>",
        json!({
            "bookList": "body",
            "name": r#"@js:[
                CryptoJS.MD5('abc').toString(),
                CryptoJS.SHA1('abc').toString(),
                CryptoJS.SHA256('abc').toString(),
                CryptoJS.HmacSHA256(
                    'The quick brown fox jumps over the lazy dog',
                    'key'
                ).toString(),
                CryptoJS.enc.Base64.stringify(CryptoJS.enc.Utf8.parse('hello'))
            ].join('|')"#,
            "bookUrl": "@js:'/book/1'"
        }),
    );
    assert_eq!(
        books.first().map(|book| book.name.as_str()),
        Some(
            "900150983cd24fb0d6963f7d28e17f72|\
             a9993e364706816aba3e25717850c26c9cd0d89d|\
             ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad|\
             f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8|\
             aGVsbG8="
        )
    );
}

#[test]
fn ported_cryptojs_supports_aes_with_explicit_key_and_iv() {
    let books = search_html(
        "<html><body>fixture</body></html>",
        json!({
            "bookList": "body",
            "name": r#"@js:var plaintext = CryptoJS.enc.Hex.parse('00112233445566778899aabbccddeeff');
                var key = CryptoJS.enc.Hex.parse('000102030405060708090a0b0c0d0e0f');
                var iv = CryptoJS.enc.Hex.parse('00000000000000000000000000000000');
                CryptoJS.AES.encrypt(plaintext, key, {
                    iv: iv,
                    mode: CryptoJS.mode.CBC,
                    padding: CryptoJS.pad.NoPadding
                }).ciphertext.toString();"#,
            "bookUrl": "@js:'/book/1'"
        }),
    );
    assert_eq!(
        books.first().map(|book| book.name.as_str()),
        Some("69c4e0d86a7b0430d8cdb78070b4c55a")
    );
}

#[test]
fn ported_cryptojs_uses_secure_random_for_word_arrays_and_passphrase_salts() {
    let books = search_html(
        "<html><body>fixture</body></html>",
        json!({
            "bookList": "body",
            "name": r#"@js:(function () {
                Math.random = function () {
                    throw new Error('Math.random must not be used');
                };
                var firstRandom = CryptoJS.lib.WordArray.random(32).toString();
                var secondRandom = CryptoJS.lib.WordArray.random(32).toString();
                var firstCipher = CryptoJS.AES.encrypt('正文', 'password').toString();
                var secondCipher = CryptoJS.AES.encrypt('正文', 'password').toString();
                return [
                    firstRandom.length === 64,
                    firstRandom !== secondRandom,
                    firstCipher !== secondCipher,
                    firstCipher.indexOf('U2FsdGVkX1') === 0,
                    CryptoJS.AES.decrypt(firstCipher, 'password')
                        .toString(CryptoJS.enc.Utf8) === '正文',
                    CryptoJS.AES.decrypt(secondCipher, 'password')
                        .toString(CryptoJS.enc.Utf8) === '正文'
                ].every(function (value) { return value; });
            })()"#,
            "bookUrl": "@js:'/book/1'"
        }),
    );
    assert_eq!(books.first().map(|book| book.name.as_str()), Some("true"));
}

#[test]
fn ported_cryptojs_is_available_with_blank_js_lib_and_hides_random_binding() {
    let (books, captured) = search_full(
        |_| ResponseSpec::html(r#"<div class="book"><a href="/book/1">Book</a></div>"#),
        json!({
            "jsLib": " ",
            "header": r#"@js:JSON.stringify({
                'X-Digest': CryptoJS.MD5('abc').toString(),
                'X-Random-Helper': typeof __legadoSecureRandomInt
            })"#,
            "ruleSearch": {
                "bookList": "div.book",
                "name": "@js:CryptoJS.SHA256('abc').toString()",
                "bookUrl": "a@href"
            }
        }),
    );
    assert_eq!(
        books.first().map(|book| book.name.as_str()),
        Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    );
    let captured = captured.lock().unwrap();
    let request = captured.last().expect("request captured");
    assert_eq!(
        request.headers.get("x-digest").map(String::as_str),
        Some("900150983cd24fb0d6963f7d28e17f72")
    );
    assert_eq!(
        request.headers.get("x-random-helper").map(String::as_str),
        Some("undefined")
    );
}

#[test]
fn ported_js_lib_receives_runtime_bindings_through_explicit_top_level_this() {
    let (books, _captured) = search_full(
        |_| ResponseSpec::html("<html><body>fixture</body></html>"),
        json!({
            "jsLib": r#"function requestApiUrl(path, data, runtime) {
                try {
                    throw new Error('network');
                } catch (error) {
                    return [
                        typeof runtime.java,
                        typeof runtime.java.log,
                        typeof runtime.source,
                        typeof runtime.cache
                    ].join('|');
                }
            }"#,
            "ruleSearch": {
                "bookList": "body",
                "name": "@js:requestApiUrl('/console/info', {}, this)",
                "bookUrl": "@js:'/book/1'"
            }
        }),
    );
    assert_eq!(
        books.first().map(|book| book.name.as_str()),
        Some("object|function|object|object")
    );
}

#[test]
fn ported_cryptojs_is_available_in_url_scripts() {
    let (books, captured) = search_full(
        |_| ResponseSpec::html(r#"<div class="book"><a href="/book/1">Book</a></div>"#),
        json!({
            "jsLib": " ",
            "searchUrl": "@js:'/search?q=' + encodeURIComponent(key) + '&h=' + CryptoJS.MD5(key)",
            "ruleSearch": {
                "bookList": "div.book",
                "name": "a@text",
                "bookUrl": "a@href"
            }
        }),
    );
    assert_eq!(books.len(), 1);
    let captured = captured.lock().unwrap();
    let request = captured.last().expect("request captured");
    assert_eq!(
        request.path,
        "/search?q=x&h=9dd4e461268c8034f5c8564e155c67a6"
    );
}
