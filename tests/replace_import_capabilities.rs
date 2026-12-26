use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use rule_rt::{
    Book, Chapter, Config, Engine, Error, HostBridge, HttpRequest, HttpResponse, HttpTransport,
    ImportKind, ReplaceContext, ReplaceRule, ReplaceTarget, RunMode,
};

#[derive(Clone)]
struct StaticTransport {
    requests: Arc<Mutex<Vec<HttpRequest>>>,
    status: u16,
    body: String,
    content_type: &'static str,
}

impl StaticTransport {
    fn new(status: u16, content_type: &'static str, body: &str) -> Self {
        Self {
            requests: Arc::new(Mutex::new(Vec::new())),
            status,
            body: body.to_string(),
            content_type,
        }
    }
}

impl HttpTransport for StaticTransport {
    #[allow(clippy::redundant_closure_call)]
    fn send(&self, request: HttpRequest, done: rule_rt::HttpCompletion) {
        done((|| -> rule_rt::Result<HttpResponse> {
            self.requests.lock().unwrap().push(request.clone());
            Ok(HttpResponse {
                status: self.status,
                final_url: request.url,
                headers: HashMap::from([(
                    "content-type".to_string(),
                    self.content_type.to_string(),
                )]),
                body: self.body.as_bytes().to_vec(),
            })
        })());
    }
}

fn engine_with(transport: StaticTransport) -> Engine {
    let host = HostBridge::new().with_transport(Arc::new(transport));
    Engine::new(Config::default().with_host(host)).unwrap()
}

fn chapter(url: &str) -> Chapter {
    Chapter {
        url: url.to_string(),
        ..Default::default()
    }
}

#[test]
fn import_parses_share_links_base64_gzip_and_classifies_rules() {
    use base64::Engine as _;
    use std::io::Write;

    let engine = Engine::new(Config::default()).unwrap();
    let body = r#"[
        {"bookSourceUrl":"https://a.test","bookSourceName":"A"},
        {"sourceUrl":"https://b.test","sourceName":"Feed","ruleArticles":".item"},
        {"name":"删广告","pattern":"广告","replacement":""}
    ]"#;
    let encoded = base64::engine::general_purpose::STANDARD.encode(body);
    let imported = engine
        .import_text(&format!(
            "更新啦 legado://import/bookSource?src=base64:{encoded}"
        ))
        .unwrap();
    assert_eq!(imported.declared_kind.as_deref(), Some("bookSource"));
    assert_eq!(imported.book_sources.len(), 1);
    assert_eq!(imported.rss_sources.len(), 1);
    assert_eq!(imported.replace_rules.len(), 1);
    assert_eq!(imported.unknown, 0);

    // gzip-wrapped bare payload
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(body.as_bytes()).unwrap();
    let gz = encoder.finish().unwrap();
    let decoded = rule_rt::decode_bytes(&gz, None).unwrap();
    assert_eq!(decoded, body);
    let split = rule_rt::split_sources(&decoded).unwrap();
    assert_eq!(split.book_sources.len(), 1);

    let error = engine
        .import_text("https://example.test/sources.json")
        .unwrap_err();
    assert!(matches!(error, Error::Import(_)), "{error:?}");

    // Imported classification enum is public for hosts that want raw routing.
    let kind: ImportKind = ImportKind::BookSource;
    assert_eq!(serde_json::to_string(&kind).unwrap(), "\"bookSource\"");
}

#[test]
fn replace_rules_evaluate_plain_regex_js_scope_and_preserve_images() {
    let engine = Engine::new(Config::default()).unwrap();
    let rules: Vec<ReplaceRule> = serde_json::from_str(
        r#"[
            {"id":1,"name":"plain","pattern":"（本章完）","replacement":"","order":1},
            {"id":2,"name":"regex","pattern":"第(\\d+)章","replacement":"Chapter $1","isRegex":true,"order":2},
            {"id":3,"name":"script","pattern":"[０-９]","replacement":"@js:String.fromCharCode(result.charCodeAt(0) - 0xFEE0)","isRegex":true,"order":3}
        ]"#,
    )
    .unwrap();
    let outcome = engine.replace_text(
        "第１２章 正文（本章完）<img src=\"a.png\">",
        &rules,
        &ReplaceContext::default(),
        ReplaceTarget::Content,
    );
    assert_eq!(outcome.text, "Chapter 12 正文<img src=\"a.png\">");
    assert_eq!(outcome.applied.len(), 3);
    assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);

    let mut scoped = ReplaceRule {
        id: 9,
        name: "scoped".to_string(),
        pattern: "广告".to_string(),
        replacement: String::new(),
        scope: Some("book:某本".to_string()),
        ..Default::default()
    };
    scoped.is_enabled = true;
    let context = ReplaceContext {
        book_name: "另一本".to_string(),
        ..Default::default()
    };
    let outcome = rule_rt::apply_replace_rules(
        "广告正文",
        &[scoped.clone()],
        &context,
        ReplaceTarget::Content,
    );
    assert_eq!(outcome.text, "广告正文");
    assert_eq!(outcome.skipped[0].reason, "scope");
    let context = ReplaceContext {
        book_name: "某本书".to_string(),
        ..Default::default()
    };
    let outcome =
        rule_rt::apply_replace_rules("广告正文", &[scoped], &context, ReplaceTarget::Content);
    assert_eq!(outcome.text, "正文");
}

#[test]
fn login_check_js_runs_before_content_and_can_rewrite_the_response() {
    let transport = StaticTransport::new(
        403,
        "application/json; charset=utf-8",
        r#"{"code":401,"message":"login required"}"#,
    );
    let engine = engine_with(transport);
    let raw = r##"{
        "bookSourceName": "login",
        "bookSourceUrl": "http://example.test",
        "loginCheckJs": "var d=JSON.parse(result.body()); if(d.code===401){ result = new Packages.io.legado.app.help.http.StrResponse(result.url(), JSON.stringify({content:'<p>Logged in</p>'})); } result",
        "ruleContent": { "content": "$.content" }
    }"##;
    let source = engine.compile_json(raw).unwrap();
    assert_eq!(source.report().mode, RunMode::NeedsJs);
    assert!(
        !source
            .report()
            .issues
            .iter()
            .any(|issue| issue.field == "loginCheckJs"),
        "{:?}",
        source.report().issues
    );
    let book = Book::default();
    let outcome = source
        .content_outcome(&book, &chapter("http://example.test/ch/1"))
        .unwrap();
    assert!(outcome.text.contains("Logged in"), "{}", outcome.text);
    assert!(
        outcome
            .warnings
            .iter()
            .any(|warning| warning.contains("loginCheckJs replaced")),
        "{:?}",
        outcome.warnings
    );
    assert!(outcome.text != "login required");
}

#[test]
fn broken_login_check_js_keeps_the_original_response_with_a_warning() {
    let transport = StaticTransport::new(200, "application/json", r#"{"content":"raw body"}"#);
    let engine = engine_with(transport);
    let raw = r##"{
        "bookSourceName": "login-broken",
        "bookSourceUrl": "http://example.test",
        "loginCheckJs": "throw new Error('boom')",
        "ruleContent": { "content": "$.content" }
    }"##;
    let source = engine.compile_json(raw).unwrap();
    let outcome = source
        .content_outcome(&Book::default(), &chapter("http://example.test/ch/1"))
        .unwrap();
    assert_eq!(outcome.text, "raw body");
    assert!(
        outcome
            .warnings
            .iter()
            .any(|warning| warning.contains("loginCheckJs failed")),
        "{:?}",
        outcome.warnings
    );
}

#[test]
fn cover_decode_js_is_evaluated_by_the_library_and_failures_keep_raw_url() {
    let engine = Engine::new(Config::default()).unwrap();
    let source = engine
        .compile_json(
            r#"{
                "bookSourceName": "cover",
                "bookSourceUrl": "https://example.test",
                "coverDecodeJs": "result.replace('/small/', '/large/')"
            }"#,
        )
        .unwrap();
    assert_eq!(source.report().mode, RunMode::NeedsJs);
    assert_eq!(
        source
            .decode_cover_url("https://cdn.test/small/a.jpg")
            .unwrap(),
        "https://cdn.test/large/a.jpg"
    );
    let broken = engine
        .compile_json(
            r#"{
                "bookSourceName": "cover-broken",
                "bookSourceUrl": "https://example.test",
                "coverDecodeJs": "this is not javascript("
            }"#,
        )
        .unwrap();
    assert_eq!(
        broken.decode_cover_url("https://cdn.test/a.jpg").unwrap(),
        "https://cdn.test/a.jpg"
    );
}

#[test]
fn content_applies_image_decode_js_and_image_style() {
    let transport = StaticTransport::new(
        200,
        "text/html; charset=utf-8",
        r#"<div id="c"><img src="/img/1.png"></div>"#,
    );
    let engine = engine_with(transport);
    let raw = r##"{
        "bookSourceName": "comic",
        "bookSourceUrl": "http://example.test",
        "bookSourceType": 2,
        "ruleContent": {
            "content": "#c@html",
            "imageDecode": "@js:'https://cdn.test'+result",
            "imageStyle": "width: 100%"
        }
    }"##;
    let source = engine.compile_json(raw).unwrap();
    let outcome = source
        .content_outcome(&Book::default(), &chapter("http://example.test/page"))
        .unwrap();
    assert!(
        outcome.text.contains(r#"src="https://cdn.test/img/1.png""#),
        "{}",
        outcome.text
    );
    assert!(
        outcome.text.contains(r#"style="width: 100%""#),
        "{}",
        outcome.text
    );
    assert_eq!(outcome.media[0].url, "https://cdn.test/img/1.png");

    let regex_source = engine
        .compile_json(
            r####"{
                "bookSourceName": "comic-regex",
                "bookSourceUrl": "http://example.test",
                "bookSourceType": 2,
                "ruleContent": {
                    "content": "#c@html",
                    "imageDecode": "##/img/##/static/##"
                }
            }"####,
        )
        .unwrap();
    let outcome = regex_source
        .content_outcome(&Book::default(), &chapter("http://example.test/page"))
        .unwrap();
    assert!(
        outcome.text.contains(r#"src="/static/1.png""#),
        "{}",
        outcome.text
    );
}

#[test]
fn content_sub_content_and_replace_rules_follow_full_chapter_semantics() {
    let transport = StaticTransport::new(
        200,
        "text/html; charset=utf-8",
        r#"<html><body><div id="c">  line one  </div><span id="sub">sub &amp; text</span><a id="next" href="/page2">next</a></body></html>"#,
    );
    let engine = engine_with(transport);
    let raw = r##"{
        "bookSourceName": "content-sub-replace",
        "bookSourceUrl": "http://example.test",
        "bookSourceType": 0,
        "ruleContent": {
            "content": "#c@text",
            "subContent": "#sub@text",
            "nextContentUrl": "#next@href",
            "replaceRegex": "@js:result.split('\\n').length + ':' + result.replace(/\\n/g, '>') + '|' + baseUrl"
        }
    }"##;
    let source = engine.compile_json(raw).unwrap();
    let outcome = source
        .content_outcome(&Book::default(), &chapter("http://example.test/page"))
        .unwrap();
    assert_eq!(
        outcome.text,
        "3:line one>line one>sub & text|http://example.test/page"
    );
    assert!(outcome.sub_content.is_none(), "{:?}", outcome.sub_content);

    let audio_source = engine
        .compile_json(
            r##"{
                "bookSourceName": "audio-sub-content",
                "bookSourceUrl": "http://example.test",
                "bookSourceType": 1,
                "ruleContent": {
                    "content": "#c@text",
                    "subContent": "#sub@text"
                }
            }"##,
        )
        .unwrap();
    let outcome = audio_source
        .content_outcome(&Book::default(), &chapter("http://example.test/audio/1"))
        .unwrap();
    assert_eq!(outcome.sub_content.as_deref(), Some("sub & text"));
}
