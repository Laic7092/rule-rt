use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use rule_rt::{Config, Engine, RunMode};

fn serve() -> (u16, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        for stream in listener.incoming().take(50) {
            let Ok(mut stream) = stream else { continue };
            let mut buffer = [0u8; 8192];
            let read = stream.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]);
            let path = request
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
            let body = if path.starts_with("/search") {
                r#"<html><body>
                    <div id="sitebox">
                        <dl class="item">
                            <dt><a href="/book/1">Full Book</a><a href="/book/alt">Alt Book</a></dt>
                            <dd class="author">Full Author</dd>
                        </dl>
                    </div>
                </body></html>"#
            } else if path == "/book/1" {
                r#"<html><body>
                    <h1 id="title">Full Book</h1>
                    <span class="author">Full Author</span>
                    <a class="toc" href="/toc/1">TOC</a>
                    <a class="toc" href="/toc/1">TOC duplicate</a>
                </body></html>"#
            } else if path == "/toc/1" {
                r#"<html><body>
                    <ul id="chapters">
                        <li class="chapter"><a href="/chap/1">第1章 开始</a></li>
                        <li class="chapter"><a href="/chap/2">第2章 继续</a></li>
                    </ul>
                </body></html>"#
            } else if path == "/chap/1" {
                r#"<html><body><div id="content">正文内容第一章</div></body></html>"#
            } else {
                r#"<html><body>missing</body></html>"#
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (port, handle)
}

#[test]
fn realistic_source_runs_complete_search_info_toc_content_pipeline() {
    let (port, _handle) = serve();
    let raw = format!(
        r##"{{
        "bookSourceName": "complete-live-pipeline",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/search?q={{{{key}}}}",
        "ruleSearch": {{
            "bookList": "id.sitebox@dl",
            "name": "dt a.0@text",
            "author": "dd.author@text",
            "kind": "@js:java.getElements('dt a').filter(function(e){{ return e.attr('href') === '/book/1'; }}).text()",
            "lastChapter": "@js:'Chapter 7'.replace(/\\(/g, '')\n##\\d+##N",
            "intro": "dt a.0@href##(?<=/)book##BOOK",
            "bookUrl": "dt a@href"
        }},
        "ruleBookInfo": {{
            "name": "#title@text",
            "author": ".author@text",
            "tocUrl": "a.toc@href"
        }},
        "ruleToc": {{
            "chapterList": "li.chapter@a",
            "chapterName": "text##(?<=第)\\d+##N",
            "chapterUrl": "href"
        }},
        "ruleContent": {{
            "content": "@js:java.getElements('#content').first().text()",
            "sourceRegex": "<div\\s+id=[\"']content[\"']"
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

    let books = source.search("测试", 1).unwrap();
    assert_eq!(books.len(), 1, "{books:?}");
    let book = &books[0];
    assert_eq!(book.name, "Full Book");
    assert_eq!(book.author, "Full Author");
    assert_eq!(book.kind, "Full Book");
    assert_eq!(book.last_chapter, "Chapter N");
    assert_eq!(book.intro, "/BOOK/1");
    assert_eq!(book.book_url, format!("http://127.0.0.1:{port}/book/1"));

    let info = source.info(&book.book_url).unwrap();
    assert_eq!(info.name, "Full Book");
    assert_eq!(info.author, "Full Author");
    assert_eq!(info.toc_url, format!("http://127.0.0.1:{port}/toc/1"));

    let toc = source.toc_outcome(&info).unwrap();
    assert_eq!(toc.chapters.len(), 2, "{:?}", toc.chapters);
    assert_eq!(toc.chapters[0].title, "第N章 开始");
    assert_eq!(
        toc.chapters[0].url,
        format!("http://127.0.0.1:{port}/chap/1")
    );
    assert_eq!(toc.chapters[1].title, "第N章 继续");

    let content = source.content_outcome(&info, &toc.chapters[0]).unwrap();
    assert_eq!(content.text, "正文内容第一章");
    assert!(!content.truncated);
}
