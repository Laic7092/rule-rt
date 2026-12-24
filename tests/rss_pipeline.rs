use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use rule_rt::{Config, Engine, RssArticle, RunMode};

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
    if path == "/feed.xml" {
        let body = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:media="http://search.yahoo.com/mrss/" xmlns:content="http://purl.org/rss/1.0/modules/content/">
<channel>
  <title>Test Feed</title>
  <item>
    <title>First Item</title>
    <link>https://example.com/first</link>
    <pubDate>Mon, 01 Jan 2024 00:00:00 GMT</pubDate>
    <description><![CDATA[<p>First desc</p><img src="/inline.jpg">]]></description>
    <content:encoded><![CDATA[<p>Full content</p>]]></content:encoded>
    <media:thumbnail url="https://example.com/thumb.jpg" />
  </item>
  <item>
    <title>Second Item</title>
    <link>/second</link>
    <pubDate>Tue, 02 Jan 2024 00:00:00 GMT</pubDate>
    <description><![CDATA[<p>Second desc</p><img src="https://example.com/second.jpg">]]></description>
  </item>
</channel>
</rss>"#;
        return ("application/rss+xml; charset=utf-8", body.to_string());
    }
    if path == "/atom.xml" {
        let body = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Atom Feed</title>
  <entry>
    <title>Atom One</title>
    <link rel="alternate" href="https://example.com/atom/1" />
    <updated>2024-02-01T10:00:00Z</updated>
    <summary>Atom summary</summary>
    <content type="html">&lt;p&gt;Atom body&lt;/p&gt;</content>
  </entry>
  <entry>
    <title>Atom Two</title>
    <link href="/atom/2" />
    <published>2024-02-02T10:00:00Z</published>
    <content type="html">&lt;p&gt;Second &lt;img src="/atom.jpg"&gt;&lt;/p&gt;</content>
  </entry>
</feed>"#;
        return ("application/atom+xml; charset=utf-8", body.to_string());
    }
    if path.starts_with("/json-feed") {
        let body = r#"{
            "items": [
                {"title": "Json One", "date": "2024-01-01", "desc": "D1", "img": "/cover1.jpg", "url": "/article/1"},
                {"title": "Json Two", "date": "2024-01-02", "desc": "D2", "img": "/cover2.jpg", "url": "/article/2"}
            ],
            "next": "/json-feed?page=2"
        }"#;
        return ("application/json; charset=utf-8", body.to_string());
    }
    if path == "/article/1" {
        let body = r#"<html><body><article>one</article><a class="next" href="/article/2">next</a></body></html>"#;
        return ("text/html; charset=utf-8", body.to_string());
    }
    if path == "/article/2" {
        let body = r#"<html><body><article>two</article><a class="next" href="/article/1">loop</a></body></html>"#;
        return ("text/html; charset=utf-8", body.to_string());
    }
    if path == "/article/audio" {
        let body = r#"<html><body><article>https://media.example/item</article><a class="next" href="/article/2">next</a></body></html>"#;
        return ("text/html; charset=utf-8", body.to_string());
    }
    if path == "/article/multi" || path == "/article/js-multi" {
        let body = r#"<html><body><article>one</article><a class="next" href="/article/2">two</a><a class="next" href="/article/3">three</a></body></html>"#;
        return ("text/html; charset=utf-8", body.to_string());
    }
    if path == "/article/3" {
        let body = r#"<html><body><article>three</article><a class="next" href="/ignored">ignored</a></body></html>"#;
        return ("text/html; charset=utf-8", body.to_string());
    }
    ("text/plain; charset=utf-8", format!("missing: {path}"))
}

#[test]
fn default_rss_xml_pipeline_parses_feed_items() {
    let (port, _handle) = serve();
    let raw = format!(
        r#"{{
            "sourceUrl": "http://127.0.0.1:{port}/feed.xml",
            "sourceName": "Default RSS"
        }}"#
    );
    let engine = Engine::new(Config::default()).unwrap();
    let source = engine.compile_rss_json(&raw).unwrap();
    assert_eq!(source.report().mode, RunMode::Native);
    let feed = source
        .articles(
            "全部",
            &format!("http://127.0.0.1:{port}/feed.xml"),
            1,
            None,
        )
        .unwrap();
    assert_eq!(feed.articles.len(), 2);
    let first = &feed.articles[0];
    assert_eq!(first.origin, format!("http://127.0.0.1:{port}/feed.xml"));
    assert_eq!(first.sort, "全部");
    assert_eq!(first.title, "First Item");
    assert_eq!(first.link, "https://example.com/first");
    assert_eq!(
        first.pub_date.as_deref(),
        Some("Mon, 01 Jan 2024 00:00:00 GMT")
    );
    assert_eq!(
        first.image.as_deref(),
        Some("https://example.com/thumb.jpg")
    );
    assert!(first.description.as_deref().unwrap().contains("First desc"));
    assert!(first.content.as_deref().unwrap().contains("Full content"));
    let second = &feed.articles[1];
    assert_eq!(second.title, "Second Item");
    assert_eq!(
        second.image.as_deref(),
        Some("https://example.com/second.jpg")
    );
}

#[test]
fn rule_based_rss_pipeline_resolves_links_and_handles_reverse() {
    let (port, _handle) = serve();
    let raw = format!(
        r#"{{
            "sourceUrl": "http://127.0.0.1:{port}/feed.xml",
            "sourceName": "JSON RSS",
            "sortUrl": "全部::/json-feed",
            "ruleArticles": "-$.items",
            "ruleNextPage": "$.next",
            "ruleTitle": "$.title",
            "rulePubDate": "$.date",
            "ruleDescription": "$.desc",
            "ruleImage": "$.img",
            "ruleLink": "$.url",
            "ruleContent": "article@text",
            "nextContentUrl": ".next@href"
        }}"#
    );
    let engine = Engine::new(Config::default()).unwrap();
    let source = engine.compile_rss_json(&raw).unwrap();
    assert_eq!(source.report().mode, RunMode::Native);
    let entries = source.sort_entries().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].title, "全部");
    assert_eq!(entries[0].url.as_deref(), Some("/json-feed"));
    let feed = source.articles_for_entry(&entries[0], 1, None).unwrap();
    assert_eq!(feed.articles.len(), 2);
    assert_eq!(feed.articles[0].title, "Json Two");
    assert_eq!(feed.articles[1].title, "Json One");
    assert_eq!(
        feed.articles[0].link,
        format!("http://127.0.0.1:{port}/article/2")
    );
    assert_eq!(
        feed.articles[0].image.as_deref(),
        Some(format!("http://127.0.0.1:{port}/cover2.jpg").as_str())
    );
    assert_eq!(
        feed.next_url,
        Some(format!("http://127.0.0.1:{port}/json-feed?page=2"))
    );
}

#[test]
fn rss_content_follows_pagination_and_media_sources_stay_single_page() {
    let (port, _handle) = serve();
    let engine = Engine::new(Config::default()).unwrap();
    let raw = format!(
        r#"{{
            "sourceUrl": "http://127.0.0.1:{port}/feed.xml",
            "sourceName": "RSS Content",
            "ruleContent": "article@text",
            "nextContentUrl": ".next@href"
        }}"#
    );
    let source = engine.compile_rss_json(&raw).unwrap();
    let article = RssArticle {
        origin: format!("http://127.0.0.1:{port}/feed.xml"),
        title: "One".to_string(),
        link: format!("http://127.0.0.1:{port}/article/1"),
        ..Default::default()
    };
    assert_eq!(source.content(&article).unwrap(), "one\ntwo");

    let media_raw = format!(
        r#"{{
            "sourceUrl": "http://127.0.0.1:{port}/feed.xml",
            "sourceName": "Media RSS",
            "type": 2,
            "ruleContent": "article@text",
            "nextContentUrl": ".next@href"
        }}"#
    );
    let media = engine.compile_rss_json(&media_raw).unwrap();
    let media_article = RssArticle {
        origin: format!("http://127.0.0.1:{port}/feed.xml"),
        title: "Media".to_string(),
        link: format!("http://127.0.0.1:{port}/article/audio"),
        ..Default::default()
    };
    assert_eq!(
        media.content(&media_article).unwrap(),
        "https://media.example/item"
    );
}

#[test]
fn rss_rules_can_use_javascript_and_article_context() {
    let (port, _handle) = serve();
    let raw = format!(
        r#"{{
            "sourceUrl": "http://127.0.0.1:{port}/feed.xml",
            "sourceName": "JS RSS",
            "ruleArticles": "$.items",
            "ruleTitle": "@js:result.title.toUpperCase()",
            "ruleLink": "@js:result.url",
            "ruleDescription": "@js:rssArticle.title ? rssArticle.title : 'empty'",
            "ruleContent": "@js:'read:' + rssArticle.title + ':' + result"
        }}"#
    );
    let engine = Engine::new(Config::default()).unwrap();
    let source = engine.compile_rss_json(&raw).unwrap();
    let feed = source
        .articles(
            "全部",
            &format!("http://127.0.0.1:{port}/json-feed"),
            1,
            None,
        )
        .unwrap();
    assert_eq!(feed.articles[0].title, "JSON ONE");
    assert_eq!(feed.articles[1].title, "JSON TWO");
    let article = RssArticle {
        title: feed.articles[0].title.clone(),
        link: format!("http://127.0.0.1:{port}/article/1"),
        ..feed.articles[0].clone()
    };
    let content = source.content(&article).unwrap();
    assert!(content.starts_with("read:JSON ONE"), "got {content}");
}

// ---------------------------------------------------------------------------
// Ported from app/src/test/java/io/legado/app/model/rss/RssContentPaginationTest.kt
// ---------------------------------------------------------------------------

#[test]
fn ported_rss_historical_media_article_does_not_paginate_after_source_type_changes() {
    let (port, _handle) = serve();
    let engine = Engine::new(Config::default()).unwrap();
    let raw = format!(
        r#"{{
            "sourceUrl": "http://127.0.0.1:{port}/feed.xml",
            "sourceName": "Text RSS",
            "ruleContent": "article@text",
            "nextContentUrl": ".next@href"
        }}"#
    );
    let source = engine.compile_rss_json(&raw).unwrap();
    let article = RssArticle {
        origin: format!("http://127.0.0.1:{port}/feed.xml"),
        title: "Historical Media".to_string(),
        link: format!("http://127.0.0.1:{port}/article/audio"),
        article_type: 1,
        ..Default::default()
    };
    assert_eq!(
        source.content(&article).unwrap(),
        "https://media.example/item"
    );
}

#[test]
fn ported_rss_multiple_first_page_links_are_fetched_once_in_rule_order() {
    let (port, _handle) = serve();
    let engine = Engine::new(Config::default()).unwrap();
    let raw = format!(
        r#"{{
            "sourceUrl": "http://127.0.0.1:{port}/feed.xml",
            "sourceName": "Multi Next RSS",
            "ruleContent": "article@text",
            "nextContentUrl": ".next@href"
        }}"#
    );
    let source = engine.compile_rss_json(&raw).unwrap();
    let article = RssArticle {
        origin: format!("http://127.0.0.1:{port}/feed.xml"),
        title: "Multi".to_string(),
        link: format!("http://127.0.0.1:{port}/article/multi"),
        ..Default::default()
    };
    assert_eq!(source.content(&article).unwrap(), "one\ntwo\nthree");
}

// ---------------------------------------------------------------------------
// Ported from app/src/test/java/io/legado/app/help/source/RssSortUrlsTest.kt
// ---------------------------------------------------------------------------

fn rss_sort_entries(sort_url: &str) -> Vec<(String, String)> {
    let raw = format!(
        r#"{{
            "sourceUrl": "https://example.com/feed",
            "sourceName": "RSS Sort",
            "sortUrl": {}
        }}"#,
        serde_json::to_string(sort_url).unwrap()
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_rss_json(&raw)
        .unwrap();
    source
        .sort_entries()
        .unwrap()
        .into_iter()
        .map(|entry| (entry.title, entry.url.unwrap_or_default()))
        .collect()
}

#[test]
fn ported_rss_sort_urls_parse_multi_category_values() {
    let entries = rss_sort_entries(
        "News::https://example.com/news&&Books::https://example.com/books\r\nAudio::https://example.com/audio",
    );
    assert_eq!(
        entries,
        vec![
            ("News".to_string(), "https://example.com/news".to_string()),
            ("Books".to_string(), "https://example.com/books".to_string()),
            ("Audio".to_string(), "https://example.com/audio".to_string()),
        ]
    );
}

#[test]
fn ported_rss_sort_urls_script_result_and_fallbacks() {
    assert_eq!(
        rss_sort_entries("@js:'One::https://example.com/one&&Two::https://example.com/two'",),
        vec![
            ("One".to_string(), "https://example.com/one".to_string()),
            ("Two".to_string(), "https://example.com/two".to_string()),
        ]
    );
    assert_eq!(
        rss_sort_entries("<js>return 'One::https://example.com/one'</js>"),
        vec![("One".to_string(), "https://example.com/one".to_string())]
    );
    assert_eq!(
        rss_sort_entries("@js:throw new Error('script failed')"),
        vec![("".to_string(), "https://example.com/feed".to_string())]
    );
    assert_eq!(
        rss_sort_entries("<js>return 'Ignored::https://example.com/ignored'"),
        vec![("".to_string(), "https://example.com/feed".to_string())]
    );
    for invalid in ["", "missing separator"] {
        assert_eq!(
            rss_sort_entries(invalid),
            vec![("".to_string(), "https://example.com/feed".to_string())]
        );
    }
    assert_eq!(
        rss_sort_entries("@js:return ''"),
        vec![("".to_string(), "https://example.com/feed".to_string())]
    );
}

#[test]
fn rss_next_content_url_accepts_javascript_arrays_and_keeps_order() {
    let (port, _handle) = serve();
    let raw = format!(
        r#"{{
            "sourceUrl": "http://127.0.0.1:{port}/feed.xml",
            "sourceName": "RSS JS Next",
            "ruleContent": "article@text",
            "nextContentUrl": "@js:['/article/2','/article/3']"
        }}"#
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_rss_json(&raw)
        .unwrap();
    let article = RssArticle {
        origin: format!("http://127.0.0.1:{port}/feed.xml"),
        title: "JS Multi".to_string(),
        link: format!("http://127.0.0.1:{port}/article/js-multi"),
        ..Default::default()
    };
    assert_eq!(source.content(&article).unwrap(), "one\ntwo\nthree");
}

#[test]
fn default_atom_feed_pipeline_parses_href_links_and_content() {
    let (port, _handle) = serve();
    let raw = format!(
        r#"{{
            "sourceUrl": "http://127.0.0.1:{port}/atom.xml",
            "sourceName": "Default Atom"
        }}"#
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_rss_json(&raw)
        .unwrap();
    let feed = source
        .articles(
            "全部",
            &format!("http://127.0.0.1:{port}/atom.xml"),
            1,
            None,
        )
        .unwrap();
    assert_eq!(feed.articles.len(), 2, "{feed:?}");
    assert_eq!(feed.articles[0].title, "Atom One");
    assert_eq!(feed.articles[0].link, "https://example.com/atom/1");
    assert_eq!(
        feed.articles[0].pub_date.as_deref(),
        Some("2024-02-01T10:00:00Z")
    );
    assert_eq!(
        feed.articles[0].description.as_deref(),
        Some("Atom summary")
    );
    assert_eq!(
        feed.articles[0].content.as_deref(),
        Some("<p>Atom body</p>")
    );
    assert_eq!(feed.articles[1].title, "Atom Two");
    assert_eq!(feed.articles[1].link, "/atom/2");
    assert_eq!(feed.articles[1].image.as_deref(), Some("/atom.jpg"));
}
