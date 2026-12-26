use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use rule_rt::{Config, Engine, HostBridge, HttpRequest, HttpResponse, HttpTransport, RunMode};

#[derive(Clone)]
struct DemoTransport {
    requests: Arc<Mutex<Vec<HttpRequest>>>,
    routes: HashMap<String, String>,
}

impl DemoTransport {
    fn new(routes: &[(&str, &str)]) -> Self {
        Self {
            requests: Arc::new(Mutex::new(Vec::new())),
            routes: routes
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect(),
        }
    }
}

impl HttpTransport for DemoTransport {
    #[allow(clippy::redundant_closure_call)]
    fn send(&self, request: HttpRequest, done: rule_rt::HttpCompletion) {
        done((|| -> rule_rt::Result<HttpResponse> {
            self.requests.lock().unwrap().push(request.clone());
            let path = request
                .url
                .split("://")
                .nth(1)
                .and_then(|rest| rest.find('/').map(|at| &rest[at..]))
                .unwrap_or("/");
            let body = self
                .routes
                .iter()
                .find(|(key, _)| path.contains(key.as_str()))
                .map(|(_, value)| value.clone())
                .unwrap_or_default();
            Ok(HttpResponse {
                status: 200,
                final_url: request.url,
                headers: HashMap::from([(
                    "content-type".to_string(),
                    "text/html; charset=utf-8".to_string(),
                )]),
                body: body.into_bytes(),
            })
        })());
    }
}

fn engine_with(transport: DemoTransport) -> Engine {
    let host = HostBridge::new().with_transport(Arc::new(transport));
    Engine::new(Config::default().with_host(host)).unwrap()
}

const DEMO_JS: &str = r##"
defineSource({
  meta: {
    name: "Native Demo",
    url: "http://demo.test",
    type: "text",
    group: "test",
    header: { "X-Test": "1" },
    explore: [{ title: "热门", url: "/list?page={{page}}" }]
  },
  variables: [
    { name: "token", label: "令牌", required: true, secret: true }
  ],
  capabilities: ["search", "explore", "info", "toc", "content", "login"],
  async login() { return true; },
  async search(keyword, page) {
    const res = await legado.fetch("/search?q={{key}}&page={{page}}", "");
    const items = legado.elements(res.body, ".item", res.url);
    return Promise.resolve(items.toArray().map(function (el) {
      const html = String(el);
      return {
        name: legado.rule(html, "h3@text", res.url),
        author: legado.rule(html, ".author@text", res.url),
        bookUrl: legado.resolve(legado.rule(html, "a@href", res.url), res.url)
      };
    }));
  },
  async explore(page, category) {
    const res = await legado.fetch(category, "");
    const doc = legado.dom(res.body);
    const out = [];
    const nodes = doc.select(".item h3");
    for (let i = 0; i < nodes.length; i++) out.push({ name: nodes[i].text(), bookUrl: res.url });
    return out;
  },
  async bookInfo(bookUrl) {
    const res = await legado.fetch(bookUrl, "");
    return {
      name: legado.rule(res.body, "h1@text", res.url),
      tocUrl: legado.resolve(legado.rule(res.body, "a.toc@href", res.url), res.url),
      downloadUrls: "TXT::" + legado.resolve("/book.txt", res.url)
    };
  },
  async chapterList(tocUrl) {
    const res = await legado.fetch(tocUrl, "");
    const nodes = legado.dom(res.body).select("#list a");
    const out = [];
    for (let i = 0; i < nodes.length; i++) {
      out.push({
        title: nodes[i].text(),
        url: legado.resolve(nodes[i].attr("href"), res.url)
      });
    }
    return out;
  },
  async chapterContent(chapterUrl) {
    const res = await legado.fetch(chapterUrl, "");
    return legado.rule(res.body, "#content@text", res.url);
  }
});
"##;

fn demo_transport() -> DemoTransport {
    DemoTransport::new(&[
        (
            "/search",
            r#"<div class="item"><h3>Book A</h3><span class="author">Author A</span><a href="/book/1">go</a></div>"#,
        ),
        ("/list", r#"<div class="item"><h3>Explore B</h3></div>"#),
        (
            "/book/1",
            r#"<h1>Book A</h1><a class="toc" href="/toc/1">目录</a>"#,
        ),
        (
            "/toc/1",
            r#"<div id="list"><a href="/c/1">第一章</a></div>"#,
        ),
        ("/c/1", r#"<div id="content">Hello <b>world</b></div>"#),
    ])
}

#[test]
fn native_source_compiles_async_actions_and_machine_readable_schema() {
    let transport = demo_transport();
    let engine = engine_with(transport.clone());
    let source = engine.compile_source(DEMO_JS).unwrap();
    let report = source.report();
    assert_eq!(report.source_name, "Native Demo");
    assert_eq!(report.source_url, "http://demo.test");
    assert_eq!(report.mode, RunMode::NeedsJs);
    assert_eq!(
        report.functions,
        ["search", "explore", "info", "toc", "content", "login"]
    );
    assert_eq!(report.variables.len(), 1);
    assert_eq!(report.variables[0].name, "token");
    assert!(report.variables[0].required);
    assert!(report.variables[0].secret);
    assert!(report.issues.is_empty(), "{:?}", report.issues);

    let entries = source.explore_entries().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].title, "热门");

    source.source_put("token", "abc");
    let books = source.search("hello", 1).unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, "Book A");
    assert_eq!(books[0].author, "Author A");
    assert_eq!(books[0].book_url, "http://demo.test/book/1");

    let explore = source.explore(&entries[0], 2).unwrap();
    assert_eq!(explore.len(), 1);
    assert_eq!(explore[0].name, "Explore B");
    assert!(transport
        .requests
        .lock()
        .unwrap()
        .iter()
        .any(|request| request.url.contains("/list?page=2")));

    let book = source.info("http://demo.test/book/1").unwrap();
    assert_eq!(book.name, "Book A");
    assert_eq!(book.toc_url, "http://demo.test/toc/1");
    assert_eq!(book.download_urls, "TXT::http://demo.test/book.txt");

    let toc = source.toc(&book).unwrap();
    assert_eq!(toc.len(), 1);
    assert_eq!(toc[0].title, "第一章");
    assert_eq!(toc[0].url, "http://demo.test/c/1");

    let content = source.content(&book, &toc[0]).unwrap();
    assert_eq!(content, "Hello world");
}

#[test]
fn native_source_reports_missing_declared_action() {
    let engine = engine_with(demo_transport());
    let source = engine
        .compile_source(
            r#"defineSource({
              meta: { name: "Broken", url: "http://demo.test" },
              capabilities: ["search", "toc"],
              search(keyword, page) { return []; }
            });"#,
        )
        .unwrap();
    assert_eq!(source.report().mode, RunMode::Unsupported);
    assert!(source
        .report()
        .issues
        .iter()
        .any(|issue| issue.field == "capabilities.toc"));
}

#[test]
fn legacy_import_auto_converts_to_native_js_and_runs_end_to_end() {
    let legacy = r##"{
      "bookSourceName": "Legacy Demo",
      "bookSourceUrl": "http://demo.test",
      "bookSourceType": 0,
      "header": "{\"X-Test\":\"1\"}",
      "variableComment": "{\"token\":\"令牌\"}",
      "exploreUrl": "[{\"title\":\"热门\",\"url\":\"/list?page={{page}}\"}]",
      "searchUrl": "/search?q={{key}}&page={{page}}",
      "ruleSearch": {
        "bookList": ".item",
        "name": "h3@text",
        "author": ".author@text",
        "bookUrl": "a@href"
      },
      "ruleBookInfo": {
        "name": "h1@text",
        "tocUrl": "a.toc@href",
        "downloadUrls": "@js:'TXT::/book.txt'"
      },
      "ruleToc": {
        "chapterList": "#list a",
        "chapterName": "text",
        "chapterUrl": "@href"
      },
      "ruleContent": {
        "content": "#content@text"
      }
    }"##;
    let transport = demo_transport();
    let engine = engine_with(transport);
    let imported = engine.import_text(legacy).unwrap();
    assert_eq!(imported.book_sources.len(), 1);
    assert_eq!(imported.book_scripts.len(), 1);
    let script = &imported.book_scripts[0];
    assert!(script.contains("defineSource({"), "{script}");

    let source = engine.compile_source(script).unwrap();
    let report = source.report();
    assert_eq!(report.source_name, "Legacy Demo");
    assert_eq!(
        report.functions,
        ["search", "explore", "info", "toc", "content"]
    );
    assert_eq!(report.variables.len(), 1);
    assert_eq!(report.variables[0].name, "token");
    assert!(report.issues.is_empty(), "{:?}", report.issues);

    let entries = source.explore_entries().unwrap();
    assert_eq!(entries.len(), 1);

    let books = source.search("hello", 1).unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, "Book A");
    assert_eq!(books[0].author, "Author A");
    assert_eq!(books[0].book_url, "http://demo.test/book/1");

    let explore = source.explore(&entries[0], 2).unwrap();
    assert_eq!(explore.len(), 1);
    assert_eq!(explore[0].name, "Explore B");

    let book = source.info("http://demo.test/book/1").unwrap();
    assert_eq!(book.name, "Book A");
    assert_eq!(book.toc_url, "http://demo.test/toc/1");

    let toc = source.toc(&book).unwrap();
    assert_eq!(toc.len(), 1);
    assert_eq!(toc[0].title, "第一章");
    assert_eq!(toc[0].url, "http://demo.test/c/1");

    let content = source.content(&book, &toc[0]).unwrap();
    assert_eq!(content, "Hello world");
}

#[test]
fn import_accepts_native_js_directly_and_roundtrips_conversion() {
    let engine = engine_with(demo_transport());
    let imported = engine.import_text(DEMO_JS).unwrap();
    assert_eq!(imported.book_scripts.len(), 1);
    assert_eq!(imported.book_scripts[0], DEMO_JS.trim());

    let converted = engine.convert_book_source(DEMO_JS).unwrap();
    assert_eq!(converted, DEMO_JS);
}

#[test]
fn legacy_conversion_tolerates_lenient_explore_json() {
    let engine = engine_with(demo_transport());
    let legacy = r#"{
        "bookSourceName": "Lenient Explore",
        "bookSourceUrl": "http://demo.test",
        "bookSourceType": 0,
        "exploreUrl": "[{\"title\":\"玄幻\",\"url\":\"/sort/{{page}}\"},\n]",
        "ruleExplore": { "bookList": ".item" },
        "ruleSearch": { "bookList": ".item", "name": "h3@text", "bookUrl": "a@href" }
    }"#;
    let converted = engine.convert_book_source(legacy).unwrap();
    let source = engine.compile_source(&converted).unwrap();
    let entries = source.explore_entries().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].title, "玄幻");
    assert_eq!(entries[0].url.as_deref(), Some("/sort/{{page}}"));
}
