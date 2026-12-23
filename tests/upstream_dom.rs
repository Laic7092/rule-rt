use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;

use rule_rt::{Config, Engine, SearchBook};

fn serve_html(body: &'static str) -> (u16, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let body = Arc::new(body.to_string());
    let handle = thread::spawn(move || {
        for stream in listener.incoming().take(64) {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (port, handle)
}

fn compile_rules(
    html: &'static str,
    rules: &str,
) -> (rule_rt::CompiledSource, thread::JoinHandle<()>) {
    let (port, handle) = serve_html(html);
    let raw = format!(
        r##"{{
            "bookSourceName": "dom-fixture",
            "bookSourceUrl": "http://127.0.0.1:{port}",
            "searchUrl": "/page",
            "ruleSearch": {{
                "bookList": "body",
                {rules}
            }}
        }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    (source, handle)
}

fn search(html: &'static str, rules: &str) -> SearchBook {
    let (source, _handle) = compile_rules(html, rules);
    source
        .search("x", 1)
        .unwrap()
        .into_iter()
        .next()
        .unwrap_or_default()
}

#[test]
fn self_closing_links_preserve_legacy_direct_text_nodes() {
    let html = r#"<html><body><div class="chapter_content">您现在阅读的是<a href="https://www.303wx.com">303文学<a/>www.303wx.com提供的《示例》<br>正文第一段<br>正文第二段<br>【请收藏 303文学 303wx.com】</div></body></html>"#;
    let book = search(html, r#""name": ".chapter_content@textNodes""#);
    let lines: Vec<&str> = book
        .name
        .lines()
        .filter(|line| {
            let line = line.trim();
            !line.is_empty()
                && !line.contains("【请收藏 303文学 303wx.com】")
                && !line.contains("www.303wx.com")
                && !line.contains("您现在阅读的是")
        })
        .collect();
    assert_eq!(
        lines,
        vec!["正文第一段", "正文第二段"],
        "got {:?}",
        book.name
    );
}

#[test]
fn ordinary_nested_tags_exclude_descendant_text_from_text_nodes() {
    let html = "<html><body><div>before<a>link</a><span>nested</span>after</div></body></html>";
    let book = search(
        html,
        r#""name": "div@textNodes", "author": "a@text", "intro": "span@text""#,
    );
    assert_eq!(book.name, "before\nafter");
    assert_eq!(book.author, "link");
    assert_eq!(book.intro, "nested");

    let custom = search(
        "<html><body><div><custom/>after</div></body></html>",
        r#""name": "div@textNodes""#,
    );
    assert_eq!(custom.name, "after");
}

#[test]
fn reading_book_name_does_not_replace_link_with_author_link() {
    let html = r#"<html><body>
        <div class="row">
            <span><a href="/posts/11946">Book title</a></span>
            <span class="pull-right smaller-5"><a href="/users/456925">Author</a></span>
        </div>
    </body></html>"#;
    let rules = r#"
        "bookList": "div.row",
        "name": "tag.span.0@tag.a.0@text",
        "author": "class.pull-right smaller-5@text",
        "intro": "class.row@tag.span.0@tag.a.-1@href"
    "#;
    let (port, handle) = serve_html(html);
    let raw = format!(
        r##"{{
            "bookSourceName": "dom-fixture",
            "bookSourceUrl": "http://127.0.0.1:{port}",
            "searchUrl": "/page",
            "ruleSearch": {{
                {rules}
            }}
        }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    for _ in 0..2 {
        let books = source.search("x", 1).unwrap();
        assert_eq!(books.len(), 1);
        assert_eq!(books[0].name, "Book title");
        assert_eq!(books[0].author, "Author");
        assert_eq!(books[0].intro, "/posts/11946");
    }
    drop(handle);
}

#[test]
fn forum_title_leaves_thread_link_available() {
    let html = r#"<html><body><table><tr>
        <th><a href="/forum.php?mod=forumdisplay&amp;fid=19">Category</a>
            <a class="bui_thlist_title" href="/forum.php?mod=viewthread&amp;tid=5276">Thread title</a>
        </th>
        <td class="by"><a href="/home.php?mod=space&amp;uid=2411">Author</a></td>
    </tr></table></body></html>"#;
    let rules = r#"
        "bookList": "tr",
        "name": "th@.bui_thlist_title@text||th@a.0@text",
        "author": ".by.0@a.0@text||a.2@text",
        "intro": "th@a.1@href"
    "#;
    let (port, handle) = serve_html(html);
    let raw = format!(
        r##"{{
            "bookSourceName": "dom-fixture",
            "bookSourceUrl": "http://127.0.0.1:{port}",
            "searchUrl": "/page",
            "ruleSearch": {{
                {rules}
            }}
        }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books[0].name, "Thread title");
    assert_eq!(books[0].author, "Author");
    assert_eq!(books[0].intro, "/forum.php?mod=viewthread&tid=5276");
    drop(handle);
}

#[test]
fn excluding_and_ordering_indexes_keep_selection_semantics() {
    let html = r#"<html><body><p><a id="a">A</a><a id="b">B</a><a id="c">C</a></p></body></html>"#;
    let cases = [
        ("tag.a!0:2@id", "b"),
        ("tag.a[!0,-1]@id", "b"),
        ("tag.a!1@id", "a\nc"),
        ("tag.a[-1,0]@id", "c\na"),
    ];
    for (rule, expected) in cases {
        let book = search(html, &format!("\"name\": \"{rule}\""));
        assert_eq!(book.name, expected, "rule {rule}");
        let plain = search(html, "\"name\": \"tag.a@id\"");
        assert_eq!(plain.name, "a\nb\nc");
    }
}
