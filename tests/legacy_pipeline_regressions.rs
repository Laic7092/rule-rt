use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use rule_rt::{Config, Engine};

fn serve() -> (u16, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        for stream in listener.incoming().take(80) {
            let Ok(mut stream) = stream else { continue };
            let mut buffer = [0u8; 16384];
            let read = stream.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]);
            let path = request
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
            let body = if path.starts_with("/search") {
                r#"<html><body>
                    <div id="items">
                        <div class="book"><a href="/book/1" data-id="42">Book One</a></div>
                        <div class="book"><a href="/book/2" data-id="43">Book Two</a></div>
                    </div>
                </body></html>"#
            } else if path.starts_with("/detail") {
                r#"{"data":{"book_id":"42","title":"Book One"}}"#
            } else if path == "/toc/42" {
                r#"<html><body>
                    <ul>
                        <li class="chapter"><a href="/chapter/1">Chapter 1</a></li>
                    </ul>
                </body></html>"#
            } else if path == "/chapter/1" {
                r#"<html><body><div id="content">Interactive content body</div></body></html>"#
            } else if path.starts_with("/empty") {
                r#"<html><body><p>no matches here</p></body></html>"#
            } else {
                r#"<html><body>missing</body></html>"#
            };
            let content_type = if path.starts_with("/detail") {
                "application/json; charset=utf-8"
            } else {
                "text/html; charset=utf-8"
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (port, handle)
}

#[test]
fn js_list_uses_elements_for_in_get_string_context_and_js_template_urls() {
    let (port, _handle) = serve();
    let raw = format!(
        r##"{{
        "bookSourceName": "legacy-js-template-pipeline",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/search?q={{{{key}}}}",
        "ruleSearch": {{
            "bookList": "#items .book<js>\nvar seen = result.toArray().length;\nvar out = [];\nfor (var i in result) {{\n  var el = result[i];\n  var a = el.select('a:eq(0)');\n  out.push({{ name: String(a.text()), id: java.getString('a@data-id', el.outerHtml()) }});\n}}\nout.slice(0, 1);\n</js>",
            "name": "name",
            "bookUrl": "/detail,{{\n  \"method\": \"POST\",\n  \"body\": \"id={{{{$.id}}}}\"\n}}\n##(never)##"
        }},
        "ruleBookInfo": {{
            "init": "$.data",
            "name": "$.title",
            "tocUrl": "@js:\n\"/toc/{{{{$.book_id}}}}\""
        }},
        "ruleToc": {{
            "chapterList": "li.chapter@a",
            "chapterName": "text",
            "chapterUrl": "href"
        }},
        "ruleContent": {{
            "content": "#content@text"
        }}
    }}"##
    );
    let engine = Engine::new(Config::default()).unwrap();
    let source = engine.compile_json(&raw).unwrap();
    let books = source.search("测试", 1).unwrap();
    assert_eq!(books.len(), 1, "{books:?}");
    assert_eq!(books[0].name, "Book One");
    assert!(
        books[0].book_url.contains("/detail,{"),
        "{}",
        books[0].book_url
    );

    let info = source.info(&books[0].book_url).unwrap();
    assert_eq!(info.name, "Book One");
    assert_eq!(info.toc_url, format!("http://127.0.0.1:{port}/toc/42"));

    let toc = source.toc_outcome(&info).unwrap();
    assert_eq!(toc.chapters.len(), 1);
    assert_eq!(toc.chapters[0].title, "Chapter 1");

    let content = source.content_outcome(&info, &toc.chapters[0]).unwrap();
    assert_eq!(content.text, "Interactive content body");
}

#[test]
fn js_list_empty_prefix_is_an_empty_elements_collection_not_a_string() {
    let (port, _handle) = serve();
    let raw = format!(
        r##"{{
        "bookSourceName": "empty-js-list",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/empty?q={{{{key}}}}",
        "ruleSearch": {{
            "bookList": "#missing<js>\nresult.toArray().slice(0, 1).map(function () {{ return {{ name: 'x' }}; }});\n</js>",
            "name": "name",
            "bookUrl": "url"
        }}
    }}"##
    );
    let engine = Engine::new(Config::default()).unwrap();
    let source = engine.compile_json(&raw).unwrap();
    let books = source.search("测试", 1).unwrap();
    assert!(books.is_empty(), "{books:?}");
}
