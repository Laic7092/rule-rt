use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use rule_rt::{
    Book, BrowserCapability, BrowserRequest, BrowserResponse, Chapter, Config, Engine, HostBridge,
    HttpRequest, HttpResponse, HttpTransport, Result, RunMode,
};

struct PathTransport {
    routes: HashMap<String, String>,
}

impl PathTransport {
    fn new() -> Self {
        Self {
            routes: HashMap::new(),
        }
    }

    fn route(mut self, path: &str, body: &str) -> Self {
        self.routes.insert(path.to_string(), body.to_string());
        self
    }
}

impl HttpTransport for PathTransport {
    #[allow(clippy::redundant_closure_call)]
    fn send(&self, request: HttpRequest, done: rule_rt::HttpCompletion) {
        done((|| -> Result<HttpResponse> {
            let path = url::Url::parse(&request.url)
                .map(|url| url.path().to_string())
                .unwrap_or_else(|_| request.url.clone());
            let body = self
                .routes
                .get(&path)
                .or_else(|| self.routes.get("*"))
                .cloned()
                .unwrap_or_else(|| "missing".to_string());
            Ok(HttpResponse {
                status: 200,
                final_url: request.url,
                headers: HashMap::from([(
                    "Content-Type".to_string(),
                    "text/html; charset=utf-8".to_string(),
                )]),
                body: body.into_bytes(),
            })
        })());
    }
}

fn engine_with(transport: PathTransport) -> Engine {
    let host = HostBridge::new().with_transport(Arc::new(transport));
    Engine::new(Config::default().with_host(host)).unwrap()
}

#[test]
fn leading_minus_reverses_search_and_toc_lists() {
    let html = r##"<html><body>
        <div class="book"><a class="name" href="/b/1">First</a></div>
        <div class="book"><a class="name" href="/b/2">Second</a></div>
    </body></html>"##;
    let engine = engine_with(
        PathTransport::new()
            .route("/search", html)
            .route("/toc", html),
    );
    let search = engine
        .compile_json(
            r#"{
            "bookSourceName": "reverse-search",
            "bookSourceUrl": "http://example.test",
            "searchUrl": "/search?q={{key}}",
            "ruleSearch": {
                "bookList": "-div.book",
                "name": "a.name@text",
                "bookUrl": "a.name@href"
            }
        }"#,
        )
        .unwrap();
    let books = search.search("q", 1).unwrap();
    assert_eq!(
        books
            .iter()
            .map(|book| book.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Second", "First"]
    );

    let toc = engine
        .compile_json(
            r#"{
            "bookSourceName": "reverse-toc",
            "bookSourceUrl": "http://example.test",
            "ruleToc": {
                "chapterList": "-a.name",
                "chapterName": "text",
                "chapterUrl": "href"
            }
        }"#,
        )
        .unwrap();
    let book = Book {
        book_url: "http://example.test/book".to_string(),
        toc_url: "http://example.test/toc".to_string(),
        ..Default::default()
    };
    let outcome = toc.toc_outcome(&book).unwrap();
    assert_eq!(
        outcome
            .chapters
            .iter()
            .map(|chapter| chapter.title.as_str())
            .collect::<Vec<_>>(),
        vec!["Second", "First"]
    );
    assert_eq!(outcome.chapters[0].index, 0);
    assert_eq!(outcome.chapters[1].index, 1);
}

#[test]
fn only_one_regex_returns_first_match_and_empty_when_missing() {
    let html = r##"<html><body>
        <a class="b" href="/b/1">x</a>
        <div>:author"Agatha" extra :author"Second"</div>
    </body></html>"##;
    let engine = engine_with(PathTransport::new().route("/search", html));
    let source = engine
        .compile_json(
            r###"{
            "bookSourceName": "only-one",
            "bookSourceUrl": "http://example.test",
            "searchUrl": "/search",
            "ruleSearch": {
                "bookList": "body",
                "name": "##:author\"([^\"]+)\"##$1###",
                "author": "##:missing\"([^\"]*)\"##$1###",
                "bookUrl": "a.b@href"
            }
        }"###,
        )
        .unwrap();
    let books = source.search("q", 1).unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, "Agatha");
    assert_eq!(books[0].author, "");
    assert_eq!(books[0].book_url, "http://example.test/b/1");
}

#[test]
fn all_in_one_regex_list_and_info_init_support_capture_placeholders() {
    let toc_html = r##"<html><body><ul class="chapters">
        <li><a href="/c1">One</a></li>
        <li><a href="/c2">Two</a></li>
    </ul></body></html>"##;
    let engine = engine_with(PathTransport::new().route("/toc", toc_html).route(
        "/book",
        r#"<html><body><span>Book Name</span><b>Author Name</b></body></html>"#,
    ));
    let toc = engine
        .compile_json(
            r#"{
            "bookSourceName": "regex-toc",
            "bookSourceUrl": "http://example.test",
            "ruleToc": {
                "chapterList": ":<ul class=\"chapters\">([\\s\\S]*?)</ul>&&<li><a href=\"([^\"]+)\">([^<]*)</a>",
                "chapterName": "$2",
                "chapterUrl": "$1"
            }
        }"#,
        )
        .unwrap();
    let book = Book {
        book_url: "http://example.test/book".to_string(),
        toc_url: "http://example.test/toc".to_string(),
        ..Default::default()
    };
    let outcome = toc.toc_outcome(&book).unwrap();
    assert_eq!(
        outcome
            .chapters
            .iter()
            .map(|chapter| chapter.title.as_str())
            .collect::<Vec<_>>(),
        vec!["One", "Two"]
    );
    assert_eq!(outcome.chapters[0].url, "http://example.test/c1");

    let info = engine
        .compile_json(
            r#"{
            "bookSourceName": "regex-info",
            "bookSourceUrl": "http://example.test",
            "ruleBookInfo": {
                "init": ":<span>([^<]*)</span><b>([^<]*)</b>",
                "name": "$1",
                "author": "$2"
            }
        }"#,
        )
        .unwrap();
    let book = info.info("http://example.test/book").unwrap();
    assert_eq!(book.name, "Book Name");
    assert_eq!(book.author, "Author Name");
}

#[test]
fn legacy_single_brace_jsonpath_rule_after_slash_is_not_xpath() {
    let engine =
        engine_with(PathTransport::new().route("/api", r#"{"items":[{"_id":42,"title":"T"}]}"#));
    let source = engine
        .compile_json(
            r#"{
            "bookSourceName": "legacy-braces",
            "bookSourceUrl": "http://example.test",
            "searchUrl": "/api",
            "ruleSearch": {
                "bookList": "$.items",
                "name": "$.title",
                "bookUrl": "/Book/getChapterListByBookId?bookId={$._id}"
            }
        }"#,
        )
        .unwrap();
    let books = source.search("q", 1).unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, "T");
    assert_eq!(
        books[0].book_url,
        "http://example.test/Book/getChapterListByBookId?bookId=42"
    );
}

#[test]
fn js_sequence_and_article_compat_helpers_work() {
    let html = r##"<html><body>
        <div class="book">
            <h1>Book</h1>
            <a href="/b/1">link</a>
        </div>
    </body></html>"##;
    let engine = engine_with(PathTransport::new().route("/search", html));
    let source = engine
        .compile_json(
            r#"{
            "bookSourceName": "js-compat",
            "bookSourceUrl": "http://example.test",
            "searchUrl": "/search",
            "ruleSearch": {
                "bookList": "div.book",
                "name": "h1@text<js>result.toUpperCase()</js><js>result + '!'</js>",
                "author": "@js:java.setContent('<p id=\"x\">hello</p>'); java.getString('#x@text')",
                "kind": "@js:java.base64Encode('hi', 1)",
                "wordCount": "@js:java.base64Decode('aGk', 1)",
                "lastChapter": "@js:java.timeFormat(0).indexOf('/') > 0 ? 'y' : 'n'",
                "intro": "@js:java.htmlFormat('<div>A</div><p>B</p>')",
                "updateTime": "@js:java.encodeURI('a b!')",
                "bookUrl": "a@href"
            }
        }"#,
        )
        .unwrap();
    let books = source.search("q", 1).unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, "BOOK!");
    assert_eq!(books[0].author, "hello");
    assert_eq!(books[0].kind, "aGk");
    assert_eq!(books[0].word_count, "hi");
    assert_eq!(books[0].last_chapter, "y");
    assert!(books[0].intro.contains('A') && books[0].intro.contains('B'));
    assert!(!books[0].intro.contains("<div"));
    assert_eq!(books[0].update_time, "a+b%21");

    let alias_source = engine
        .compile_json(
            r#"{
            "bookSourceName": "alias-source",
            "bookSourceUrl": "http://example.test",
            "ruleContent": {
                "content": "@js:chapter.index + '|' + chapter.tag + '|' + book.originName + '|' + book.latestChapterTitle + '|' + book.origin"
            }
        }"#,
        )
        .unwrap();
    let book = Book {
        book_url: "http://example.test/book".to_string(),
        toc_url: "http://example.test/toc".to_string(),
        last_chapter: "Last".to_string(),
        ..Default::default()
    };
    let mut chapter = Chapter {
        title: "C".to_string(),
        url: "http://example.test/ch/1".to_string(),
        update_time: "tag".to_string(),
        index: 2,
        ..Default::default()
    };
    chapter.index = 2;
    let content = alias_source.content_outcome(&book, &chapter).unwrap();
    assert_eq!(content.text, "2|tag|alias-source|Last|http://example.test");
}

#[derive(Clone, Default)]
struct CaptureBrowser {
    seen: Arc<Mutex<Vec<BrowserRequest>>>,
}

impl BrowserCapability for CaptureBrowser {
    #[allow(clippy::redundant_closure_call)]
    fn render(&self, request: BrowserRequest, done: rule_rt::BrowserCompletion) {
        done((|| -> Result<BrowserResponse> {
            self.seen.lock().unwrap().push(request.clone());
            Ok(BrowserResponse {
                final_url: request.url,
                html: "<div id='c'>hello</div>".to_string(),
                status: 200,
                ..Default::default()
            })
        })());
    }
}

#[test]
fn source_regex_is_forwarded_to_browser_requests() {
    let browser = CaptureBrowser::default();
    let seen = browser.seen.clone();
    let host = HostBridge::new().with_browser(Arc::new(browser));
    let engine = Engine::new(Config::default().with_host(host)).unwrap();
    let source = engine
        .compile_json(
            r##"{
            "bookSourceName": "sniff",
            "bookSourceUrl": "http://example.test",
            "ruleContent": {
                "content": "#c@text",
                "sourceRegex": "sniff\\.mp3"
            }
        }"##,
        )
        .unwrap();
    let book = Book {
        book_url: "http://example.test/book".to_string(),
        ..Default::default()
    };
    let chapter = Chapter {
        title: "C".to_string(),
        url: "http://example.test/ch/1,{\"webView\":true}".to_string(),
        ..Default::default()
    };
    let content = source.content_outcome(&book, &chapter).unwrap();
    assert_eq!(content.text, "hello");
    let requests = seen.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].source_regex.as_deref(), Some("sniff\\.mp3"));
}

#[test]
fn book_url_pattern_and_can_rename_are_applied() {
    let html = r##"<html><body>
        <h1 class="name">Detail</h1>
        <span class="author">Detail Author</span>
    </body></html>"##;
    let engine = engine_with(PathTransport::new().route("*", html));
    let source = engine
        .compile_json(
            r#"{
            "bookSourceName": "info-merge",
            "bookSourceUrl": "http://example.test",
            "bookUrlPattern": "https://good\\.test/book/\\d+",
            "ruleBookInfo": {
                "name": ".name@text",
                "author": ".author@text",
                "canReName": "1"
            }
        }"#,
        )
        .unwrap();
    assert!(source.matches_book_url("https://good.test/book/123"));
    assert!(!source.matches_book_url("https://other.test/book/123"));

    let existing = Book {
        name: "Search".to_string(),
        author: "Search Author".to_string(),
        book_url: "http://example.test/book".to_string(),
        ..Default::default()
    };
    let merged = source
        .info_with_existing("http://example.test/book", &existing, true)
        .unwrap();
    assert_eq!(merged.name, "Detail");
    assert_eq!(merged.author, "Detail Author");

    let kept = source
        .info_with_existing("http://example.test/book", &existing, false)
        .unwrap();
    assert_eq!(kept.name, "Search");
    assert_eq!(kept.author, "Search Author");

    let invalid = engine
        .compile_json(
            r#"{
            "bookSourceName": "bad-pattern",
            "bookSourceUrl": "http://example.test",
            "bookUrlPattern": "[("
        }"#,
        )
        .unwrap();
    assert_eq!(invalid.report().mode, RunMode::Unsupported);
    assert!(invalid
        .report()
        .issues
        .iter()
        .any(|issue| issue.field == "bookUrlPattern"));
}
