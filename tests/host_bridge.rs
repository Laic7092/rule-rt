use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use rule_rt::{
    Book, BrowserCapability, BrowserRequest, BrowserResponse, Config, Engine, Error, HostBridge,
    HttpRequest, HttpResponse, HttpTransport, MediaKind, MediaResource,
};
use serde_json::json;

#[derive(Clone)]
struct MockTransport {
    requests: Arc<Mutex<Vec<HttpRequest>>>,
    cookies: Arc<Mutex<HashMap<String, String>>>,
    raw_bytes: Vec<u8>,
}

impl MockTransport {
    fn new() -> Self {
        Self {
            requests: Arc::new(Mutex::new(Vec::new())),
            cookies: Arc::new(Mutex::new(HashMap::new())),
            raw_bytes: vec![0, 1, 2, 255],
        }
    }

    fn requests(&self) -> Vec<HttpRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl HttpTransport for MockTransport {
    #[allow(clippy::redundant_closure_call)]
    fn send(&self, request: HttpRequest, done: rule_rt::HttpCompletion) {
        done((|| -> rule_rt::Result<HttpResponse> {
            self.requests.lock().unwrap().push(request.clone());
            let url = request.url.clone();
            let path = url
                .split("://")
                .nth(1)
                .and_then(|rest| rest.find('/').map(|idx| &rest[idx..]))
                .unwrap_or("/");
            let (status, content_type, body): (u16, &str, Vec<u8>) = if path.starts_with("/search")
            {
                (
                200,
                "text/html; charset=utf-8",
                br#"<html><body><div class="book"><a class="name" href="/book/1">Mock Book</a><span class="author">Mock Author</span></div></body></html>"#.to_vec(),
            )
            } else if path.starts_with("/book/1") {
                (
                    200,
                    "text/html; charset=utf-8",
                    br#"<html><body><a class="toc" href="/toc/1">Toc</a></body></html>"#.to_vec(),
                )
            } else if path.starts_with("/toc/1") {
                (
                    200,
                    "text/html; charset=utf-8",
                    br#"<html><body><a class="ch" href="/chap/1">Chapter 1</a></body></html>"#
                        .to_vec(),
                )
            } else if path.starts_with("/chap/1") {
                (
                    200,
                    "text/html; charset=utf-8",
                    br#"<html><body><audio src="/a.mp3"></audio></body></html>"#.to_vec(),
                )
            } else if path.starts_with("/comic/1") {
                (
                    200,
                    "text/html; charset=utf-8",
                    br#"<html><body><img src="/img/1.jpg" data-src="/img/2.jpg"></body></html>"#
                        .to_vec(),
                )
            } else if path.starts_with("/video/1") {
                (
                200,
                "text/html; charset=utf-8",
                br#"<html><body><div id="video">https://cdn.example.test/v.m3u8</div></body></html>"#.to_vec(),
            )
            } else if path.starts_with("/explore/") {
                (
                200,
                "text/html; charset=utf-8",
                br#"<html><body><div class="book"><a class="name" href="/book/2">Explore Book</a></div></body></html>"#.to_vec(),
            )
            } else if path.starts_with("/bytes") {
                (200, "application/octet-stream", self.raw_bytes.clone())
            } else {
                (404, "text/plain", b"not found".to_vec())
            };
            let mut headers = HashMap::new();
            headers.insert("content-type".to_string(), content_type.to_string());
            Ok(HttpResponse {
                status,
                final_url: url,
                headers,
                body,
            })
        })());
    }

    fn cookie_header(&self, _url: &str) -> String {
        let mut parts: Vec<String> = self
            .cookies
            .lock()
            .unwrap()
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect();
        parts.sort();
        parts.join("; ")
    }

    fn set_cookie(&self, _url: &str, cookie: &str) -> bool {
        for part in cookie.split(';') {
            if let Some((key, value)) = part.trim().split_once('=') {
                self.cookies
                    .lock()
                    .unwrap()
                    .insert(key.trim().to_string(), value.trim().to_string());
            }
        }
        true
    }
}

#[derive(Clone)]
struct MockBrowser {
    requests: Arc<Mutex<Vec<BrowserRequest>>>,
}

impl MockBrowser {
    fn new() -> Self {
        Self {
            requests: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl BrowserCapability for MockBrowser {
    #[allow(clippy::redundant_closure_call)]
    fn render(&self, request: BrowserRequest, done: rule_rt::BrowserCompletion) {
        done((|| -> rule_rt::Result<BrowserResponse> {
            self.requests.lock().unwrap().push(request.clone());
            Ok(BrowserResponse {
            final_url: request.url.clone(),
            html: r#"<html><body><div class="book"><a class="name" href="/web/1">Web Book</a></div></body></html>"#.to_string(),
            status: 200,
            headers: HashMap::from([("content-type".to_string(), "text/html".to_string())]),
            cookies: vec!["sid=abc".to_string()],
        })
        })());
    }
    #[allow(clippy::redundant_closure_call)]
    fn verification_code(&self, image_url: &str, done: rule_rt::VerificationCompletion) {
        done((|| -> rule_rt::Result<String> {
            Ok(if image_url.is_empty() {
                String::new()
            } else {
                "1234".to_string()
            })
        })());
    }
}

fn media_source(source_type: i32, content_rule: &str) -> String {
    json!({
        "bookSourceName": "media-test",
        "bookSourceUrl": "http://example.test",
        "bookSourceType": source_type,
        "searchUrl": "/search",
        "ruleSearch": {
            "bookList": "div.book",
            "name": "a.name@text",
            "author": "span.author@text",
            "bookUrl": "a.name@href"
        },
        "ruleBookInfo": {
            "name": "a.toc@text",
            "tocUrl": "a.toc@href"
        },
        "ruleToc": {
            "chapterList": "a.ch",
            "chapterName": "text",
            "chapterUrl": "href"
        },
        "ruleContent": {
            "content": content_rule,
            "imageStyle": "FULL",
            "imageDecode": "return result;",
            "payAction": "pay()"
        }
    })
    .to_string()
}

#[test]
fn custom_http_transport_is_used_for_requests_and_js_cookies() {
    let transport = MockTransport::new();
    let host = HostBridge::new().with_transport(Arc::new(transport.clone()));
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let raw = json!({
        "bookSourceName": "transport-test",
        "bookSourceUrl": "http://example.test",
        "header": "{\"X-Source\":\"yes\"}",
        "searchUrl": "/search?q={{key}}&page={{page}}",
        "ruleSearch": {
            "bookList": "div.book",
            "name": "a.name@text",
            "author": "@js:cookie.setCookie('http://example.test/', 'sid=7'); (java.getCookie('http://example.test/') || 'none')",
            "bookUrl": "a.name@href"
        }
    })
    .to_string();
    let source = engine.compile_json(&raw).unwrap();
    let books = source.search("hello", 2).unwrap();
    assert_eq!(books[0].name, "Mock Book");
    assert_eq!(books[0].author, "sid=7");
    assert_eq!(books[0].book_url, "http://example.test/book/1");

    let requests = transport.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].url, "http://example.test/search?q=hello&page=2");
    assert_eq!(requests[0].method, "GET");
    assert_eq!(
        requests[0].headers.get("X-Source").map(String::as_str),
        Some("yes")
    );
    assert!(requests[0].headers.contains_key("User-Agent"));

    let bytes = source.fetch_bytes("/bytes").unwrap();
    assert_eq!(bytes.status, 200);
    assert_eq!(bytes.body, vec![0, 1, 2, 255]);
    assert_eq!(bytes.final_url, "http://example.test/bytes");
}

#[test]
fn custom_http_transport_respects_response_byte_limit() {
    let mut transport = MockTransport::new();
    transport.raw_bytes = vec![7; 64];
    let raw = json!({
        "bookSourceName": "limit-test",
        "bookSourceUrl": "http://example.test",
        "searchUrl": "/search",
        "ruleSearch": { "bookList": "body" }
    })
    .to_string();

    let limited_host = HostBridge::new().with_transport(Arc::new(transport.clone()));
    let limited = Engine::new(
        Config::default()
            .with_host(limited_host)
            .with_max_response_bytes(16),
    )
    .unwrap()
    .compile_json(&raw)
    .unwrap();
    let error = limited.fetch_bytes("/bytes").unwrap_err();
    assert!(matches!(error, Error::Http(_)), "{error:?}");
    assert!(error.to_string().contains("exceeds limit"), "{error}");

    let unlimited_host = HostBridge::new().with_transport(Arc::new(transport));
    let unlimited = Engine::new(
        Config::default()
            .with_host(unlimited_host)
            .without_max_response_bytes(),
    )
    .unwrap()
    .compile_json(&raw)
    .unwrap();
    assert_eq!(unlimited.fetch_bytes("/bytes").unwrap().body.len(), 64);
}

#[test]
fn browser_capability_powers_webview_urls_and_js_helpers() {
    let transport = MockTransport::new();
    let browser = MockBrowser::new();
    let host = HostBridge::new()
        .with_transport(Arc::new(transport.clone()))
        .with_browser(Arc::new(browser.clone()));
    let engine = Engine::new(Config::default().with_host(host)).unwrap();

    let raw = json!({
        "bookSourceName": "webview-test",
        "bookSourceUrl": "http://example.test",
        "searchUrl": "/webpage,{\"webView\":true,\"webJs\":\"document.title\"}",
        "ruleSearch": {
            "bookList": "div.book",
            "name": "a.name@text",
            "bookUrl": "a.name@href"
        }
    })
    .to_string();
    let source = engine.compile_json(&raw).unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books[0].name, "Web Book");
    let browser_requests = browser.requests.lock().unwrap().clone();
    assert_eq!(browser_requests.len(), 1);
    assert_eq!(browser_requests[0].url, "http://example.test/webpage");
    assert_eq!(
        browser_requests[0].script.as_deref(),
        Some("document.title")
    );
    assert!(transport.requests().is_empty());

    // Browser cookies were applied into the session transport.
    assert_eq!(transport.cookie_header("http://example.test/"), "sid=abc");

    let raw_js = json!({
        "bookSourceName": "webview-js-test",
        "bookSourceUrl": "http://example.test",
        "searchUrl": "/search",
        "ruleSearch": {
            "bookList": "div.book",
            "name": "a.name@text",
            "author": "@js:(function(){ var html = java.webView(null, 'http://example.test/page', 'return 1'); return (html.indexOf('Web Book') >= 0) + '|' + java.getVerificationCode('http://example.test/code.png'); })()",
            "bookUrl": "a.name@href"
        }
    })
    .to_string();
    let source_js = engine.compile_json(&raw_js).unwrap();
    let books = source_js.search("x", 1).unwrap();
    assert_eq!(books[0].author, "true|1234");

    // Without a browser capability, webView fails explicitly.
    let plain_engine = Engine::new(Config::default()).unwrap();
    let plain = plain_engine
        .compile_json(
            &json!({
                "bookSourceName": "no-browser",
                "bookSourceUrl": "http://example.test",
                "searchUrl": "/webpage,{\"webView\":true}",
                "ruleSearch": {
                    "bookList": "div.book",
                    "name": "a.name@text"
                }
            })
            .to_string(),
        )
        .unwrap();
    let error = plain.search("x", 1).unwrap_err();
    assert!(matches!(error, Error::UnsupportedRule { .. }));
    assert!(error.to_string().contains("BrowserCapability"));
}

#[test]
fn explore_entries_and_explore_pipeline() {
    let transport = MockTransport::new();
    let host = HostBridge::new().with_transport(Arc::new(transport.clone()));
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let raw = json!({
        "bookSourceName": "explore-test",
        "bookSourceUrl": "http://example.test",
        "exploreUrl": r#"[{"title":"分类A","url":"/explore/a?page={{page}}"},{"title":"分类B","url":"/explore/b?page={{page}}"}]"#,
        "ruleExplore": {
            "bookList": "div.book",
            "name": "a.name@text",
            "bookUrl": "a.name@href"
        }
    })
    .to_string();
    let source = engine.compile_json(&raw).unwrap();
    let entries = source.explore_entries().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].title, "分类A");
    let books = source.explore(&entries[1], 2).unwrap();
    assert_eq!(books[0].name, "Explore Book");
    assert_eq!(books[0].book_url, "http://example.test/book/2");
    let requests = transport.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].url, "http://example.test/explore/b?page=2");

    let text_raw = json!({
        "bookSourceName": "explore-text-test",
        "bookSourceUrl": "http://example.test",
        "exploreUrl": "走势::/explore/a?page={{page}}&&新书::/explore/b?page={{page}}",
        "ruleExplore": {
            "bookList": "div.book",
            "name": "a.name@text",
            "bookUrl": "a.name@href"
        }
    })
    .to_string();
    let text_source = engine.compile_json(&text_raw).unwrap();
    let text_entries = text_source.explore_entries().unwrap();
    assert_eq!(text_entries.len(), 2);
    assert_eq!(text_entries[0].title, "走势");
    assert_eq!(
        text_entries[0].url.as_deref(),
        Some("/explore/a?page={{page}}")
    );
}

#[test]
fn media_semantics_for_audio_image_video_and_file_sources() {
    let transport = MockTransport::new();
    let host = HostBridge::new().with_transport(Arc::new(transport));
    let engine = Engine::new(Config::default().with_host(host)).unwrap();

    // Audio (type 1) is now compiled and executed.
    let audio = engine.compile_json(&media_source(1, "audio@src")).unwrap();
    assert_eq!(audio.source_type(), 1);
    let books = audio.search("x", 1).unwrap();
    let book = audio.info(&books[0].book_url).unwrap();
    let chapters = audio.toc(&book).unwrap();
    assert_eq!(chapters.len(), 1);
    let content = audio.content_outcome(&book, &chapters[0]).unwrap();
    assert_eq!(content.media.len(), 1);
    assert_eq!(content.media[0].kind, MediaKind::Audio);
    assert_eq!(content.media[0].url, "http://example.test/a.mp3");
    assert_eq!(
        content.media[0].referer.as_deref(),
        Some("http://example.test/chap/1")
    );
    assert_eq!(content.media[0].title.as_deref(), Some("Chapter 1"));
    assert!(content.media[0].headers.contains_key("User-Agent"));

    // Image/comic (type 2): HTML content yields image resources + style/decode hints.
    let comic = engine.compile_json(&media_source(2, "body@html")).unwrap();
    let books = comic.search("x", 1).unwrap();
    let book = comic.info(&books[0].book_url).unwrap();
    let chapters = comic.toc(&book).unwrap();
    let mut comic_chapter = chapters[0].clone();
    comic_chapter.url = "http://example.test/comic/1".to_string();
    let content = comic.content_outcome(&book, &comic_chapter).unwrap();
    let image_urls: Vec<&str> = content
        .media
        .iter()
        .filter(|item| item.kind == MediaKind::Image)
        .map(|item| item.url.as_str())
        .collect();
    assert_eq!(
        image_urls,
        vec![
            "http://example.test/img/1.jpg",
            "http://example.test/img/2.jpg"
        ]
    );
    assert_eq!(content.image_style.as_deref(), Some("FULL"));
    assert_eq!(content.image_decode_js.as_deref(), Some("return result;"));
    assert_eq!(content.pay_action.as_deref(), Some("pay()"));
    let config = comic.media_config();
    assert_eq!(config.source_type, 2);
    assert_eq!(config.image_style.as_deref(), Some("FULL"));

    // Video (type 4): direct stream URL in text.
    let video_source = media_source(4, "#video@text");
    let video = engine.compile_json(&video_source).unwrap();
    let books = video.search("x", 1).unwrap();
    let book = video.info(&books[0].book_url).unwrap();
    let chapters = video.toc(&book).unwrap();
    // Use the video fixture page by overriding chapter URL to /video/1.
    let mut chapter = chapters[0].clone();
    chapter.url = "http://example.test/video/1".to_string();
    let content = video.content_outcome(&book, &chapter).unwrap();
    assert_eq!(content.media.len(), 1);
    assert_eq!(content.media[0].kind, MediaKind::Video);
    assert_eq!(content.media[0].url, "https://cdn.example.test/v.m3u8");

    // File source (type 3): download descriptors from downloadUrls.
    let file_source = engine
        .compile_json(&media_source(3, "#video@text"))
        .unwrap();
    let book = Book {
        name: "File Book".to_string(),
        book_url: "http://example.test/book/1".to_string(),
        download_urls: "EPUB::http://example.test/file.epub\nTXT::/file.txt".to_string(),
        ..Default::default()
    };
    let resources: Vec<MediaResource> = file_source.download_resources(&book).unwrap();
    assert_eq!(resources.len(), 2);
    assert_eq!(resources[0].kind, MediaKind::File);
    assert_eq!(resources[0].title.as_deref(), Some("EPUB"));
    assert_eq!(resources[0].url, "http://example.test/file.epub");
    assert_eq!(resources[1].url, "http://example.test/file.txt");
}

#[test]
fn explore_lenient_json_fields_and_info_map_binding() {
    let transport = MockTransport::new();
    let host = HostBridge::new().with_transport(Arc::new(transport.clone()));
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let raw = json!({
        "bookSourceName": "explore-lenient",
        "bookSourceUrl": "http://example.test",
        "searchUrl": "/search?q={{key}}",
        "ruleSearch": {
            "bookList": "div.book",
            "name": "a.name@text",
            "bookUrl": "a.name@href"
        },
        "exploreUrl": "[{'title':'分类A','url':'/explore/a','type':'url','action':'act','chars':['x','y'],'viewName':'book?.name','style':{layout_flexGrow:1}}]",
        "ruleExplore": { "bookList": "" }
    })
    .to_string();
    let source = engine.compile_json(&raw).unwrap();
    let entries = source.explore_entries().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].title, "分类A");
    assert_eq!(entries[0].url.as_deref(), Some("/explore/a"));
    assert_eq!(entries[0].action.as_deref(), Some("act"));
    assert_eq!(
        entries[0].chars,
        Some(vec![Some("x".to_string()), Some("y".to_string())])
    );
    assert_eq!(entries[0].view_name.as_deref(), Some("book?.name"));
    assert_eq!(entries[0].style.as_ref().unwrap()["layout_flexGrow"], 1);

    // Empty ruleExplore.bookList falls back to ruleSearch like upstream.
    let books = source.explore(&entries[0], 3).unwrap();
    assert_eq!(books[0].name, "Explore Book");
    assert_eq!(books[0].book_url, "http://example.test/book/2");

    let js_raw = json!({
        "bookSourceName": "explore-infomap",
        "bookSourceUrl": "http://example.test",
        "searchUrl": "/search?q={{key}}",
        "ruleSearch": { "bookList": "div.book", "name": "a.name@text", "bookUrl": "a.name@href" },
        "exploreUrl": "@js:var n=Number(infoMap['count']||0)+1;infoMap['count']=n;infoMap.save();return JSON.stringify([{title:'第'+n+'次',url:'/explore/a'}]);",
        "ruleExplore": {
            "bookList": "div.book",
            "name": "@js:infoMap['count'] + ':' + result.select('a.name').first().text()",
            "bookUrl": "a.name@href"
        }
    })
    .to_string();
    let js_source = engine.compile_json(&js_raw).unwrap();
    let first = js_source.explore_entries().unwrap();
    assert_eq!(first[0].title, "第1次");
    let second = js_source.explore_entries().unwrap();
    assert_eq!(second[0].title, "第2次");
    let books = js_source.explore(&second[0], 1).unwrap();
    assert_eq!(books[0].name, "2:Explore Book");
}

// ---------------------------------------------------------------------------
// Ported behavior from AnalyzeUrlLoginHeaderContractTest.kt and
// BaseSource.getHeaderMap / putLoginHeader: login headers are cached per
// source, override source headers, are overridden by URL option headers, and
// are only sent to the source's own effective domain.
// ---------------------------------------------------------------------------

#[test]
fn login_header_is_scoped_to_the_source_site_and_respects_header_precedence() {
    let transport = MockTransport::new();
    let host = HostBridge::new().with_transport(Arc::new(transport.clone()));
    let engine = Engine::new(Config::default().with_host(host)).unwrap();

    let raw = json!({
        "bookSourceName": "login-header",
        "bookSourceUrl": "http://source.example.com",
        "header": r#"@js:(function(){ source.putLoginHeader('{"Authorization":"Bearer token","X-Login":"login"}'); return '{"X-Source":"source"}'; })()"#,
        "searchUrl": r#"/search,{"headers":{"X-Login":"option"}}"#,
        "ruleSearch": {
            "bookList": "div.book",
            "name": "a.name@text",
            "bookUrl": "a.name@href"
        }
    });
    let source = engine.compile_json(&raw.to_string()).unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books[0].name, "Mock Book");
    let requests = transport.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].headers.get("Authorization").map(String::as_str),
        Some("Bearer token")
    );
    assert_eq!(
        requests[0].headers.get("X-Login").map(String::as_str),
        Some("option")
    );
    assert_eq!(
        requests[0].headers.get("X-Source").map(String::as_str),
        Some("source")
    );

    // Cross-site requests keep source headers but never carry the login header.
    let cross = engine
        .compile_json(
            &json!({
                "bookSourceName": "login-header-cross",
                "bookSourceUrl": "http://source.example.com",
                "header": r#"@js:(function(){ source.putLoginHeader('{"Authorization":"Bearer token","X-Login":"login"}'); return '{"X-Source":"source"}'; })()"#,
                "searchUrl": "http://cdn.other.net/search",
                "ruleSearch": {
                    "bookList": "div.book",
                    "name": "a.name@text",
                    "bookUrl": "a.name@href"
                }
            })
            .to_string(),
        )
        .unwrap();
    cross.search("x", 1).unwrap();
    let requests = transport.requests();
    let cross_request = requests.last().unwrap();
    assert_eq!(cross_request.url, "http://cdn.other.net/search");
    assert!(!cross_request.headers.contains_key("Authorization"));
    assert!(!cross_request.headers.contains_key("X-Login"));
    assert_eq!(
        cross_request.headers.get("X-Source").map(String::as_str),
        Some("source")
    );
}

#[test]
fn login_header_put_during_rule_evaluation_applies_to_later_requests() {
    let transport = MockTransport::new();
    let host = HostBridge::new().with_transport(Arc::new(transport.clone()));
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let raw = json!({
        "bookSourceName": "login-header-persist",
        "bookSourceUrl": "http://example.test",
        "searchUrl": "/search",
        "ruleSearch": {
            "bookList": "div.book",
            "name": "@js:source.putLoginHeader('{\"Authorization\":\"Bearer later\"}'); result.text()",
            "bookUrl": "a.name@href"
        }
    });
    let source = engine.compile_json(&raw.to_string()).unwrap();
    source.search("x", 1).unwrap();
    let requests = transport.requests();
    assert_eq!(requests.len(), 1);
    assert!(!requests[0].headers.contains_key("Authorization"));
    source.search("x", 2).unwrap();
    let requests = transport.requests();
    assert_eq!(
        requests[1].headers.get("Authorization").map(String::as_str),
        Some("Bearer later")
    );
}

#[test]
fn oversized_browser_response_respects_response_byte_limit() {
    #[derive(Clone)]
    struct HugeBrowser;

    impl BrowserCapability for HugeBrowser {
        #[allow(clippy::redundant_closure_call)]
        fn render(&self, request: BrowserRequest, done: rule_rt::BrowserCompletion) {
            done((|| -> rule_rt::Result<BrowserResponse> {
                Ok(BrowserResponse {
                    final_url: request.url,
                    html: format!("<html><body>{}</body></html>", "x".repeat(2048)),
                    status: 200,
                    headers: HashMap::new(),
                    cookies: Vec::new(),
                })
            })());
        }
    }

    let engine = Engine::new(
        Config::default()
            .with_max_response_bytes(256)
            .with_browser(Arc::new(HugeBrowser)),
    )
    .unwrap();
    let raw = json!({
        "bookSourceName": "huge-browser",
        "bookSourceUrl": "http://browser.example",
        "searchUrl": "/page,{\"webView\":true}",
        "ruleSearch": { "bookList": "div.book", "name": "a@text" }
    })
    .to_string();
    let source = engine.compile_json(&raw).unwrap();
    let error = source.search("x", 1).unwrap_err();
    assert!(matches!(error, Error::Http(_)), "{error:?}");
    assert!(error.to_string().contains("exceeds limit"), "{error}");
}
