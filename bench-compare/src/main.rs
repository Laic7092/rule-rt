use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;

const BOOK_COUNT: usize = 400;
const SEARCH_ITERS: usize = 12;
const PIPELINE_ITERS: usize = 12;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port = serve()?;
    let raw = source_json(port);

    let new_engine = rule_rt::Engine::new(rule_rt::Config::default())?;
    let new_source = new_engine.compile_json(&raw)?;
    let old_engine =
        legado_engine::pipeline::Engine::new(legado_engine::pipeline::Config::default())?;
    let old_source: legado_engine::model::book_source::BookSource =
        serde_json::from_str(&raw)?;

    // Warm up HTTP clients, DNS/localhost paths, and allocators.
    for _ in 0..2 {
        let books = new_source.search("测试", 1)?;
        assert_eq!(books.len(), BOOK_COUNT);
        old_engine.search(&old_source, "测试", 1)?;
    }

    let new_search = time_it(SEARCH_ITERS, || {
        let books = new_source.search("测试", 1)?;
        if books.len() != BOOK_COUNT {
            return Err("new search returned wrong count".into());
        }
        Ok(())
    })?;
    let old_search = time_it(SEARCH_ITERS, || {
        let books = old_engine.search(&old_source, "测试", 1)?;
        if books.len() != BOOK_COUNT {
            return Err(format!("old search returned {}", books.len()).into());
        }
        Ok(())
    })?;

    let new_pipeline = time_it(PIPELINE_ITERS, || {
        let books = new_source.search("测试", 1)?;
        let book = new_source.info(&books[0].book_url)?;
        let toc = new_source.toc_outcome(&book)?;
        let _ = new_source.content_outcome(&book, &toc.chapters[0])?;
        Ok(())
    })?;
    let old_pipeline = time_it(PIPELINE_ITERS, || {
        let books = old_engine.search(&old_source, "测试", 1)?;
        let book = old_engine.info(&old_source, &books[0].book_url)?;
        let toc = old_engine.toc_outcome(&old_source, &book)?;
        let _ = old_engine.content_outcome(&old_source, &book, &toc.chapters[0])?;
        Ok(())
    })?;

    let report = json!({
        "bookCount": BOOK_COUNT,
        "iterations": { "search": SEARCH_ITERS, "pipeline": PIPELINE_ITERS },
        "old": {
            "searchMs": new_ms(old_search),
            "pipelineMs": new_ms(old_pipeline),
            "report": serde_json::to_value(old_source.check_support())?,
        },
        "new": {
            "searchMs": new_ms(new_search),
            "pipelineMs": new_ms(new_pipeline),
            "report": new_source.report(),
        },
        "speedup": {
            "search": old_search.as_secs_f64() / new_search.as_secs_f64(),
            "pipeline": old_pipeline.as_secs_f64() / new_pipeline.as_secs_f64(),
        }
    });
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

fn new_ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn time_it(
    iterations: usize,
    mut f: impl FnMut() -> Result<(), Box<dyn std::error::Error>>,
) -> Result<Duration, Box<dyn std::error::Error>> {
    let start = Instant::now();
    for _ in 0..iterations {
        f()?;
    }
    Ok(start.elapsed())
}

fn source_json(port: u16) -> String {
    format!(
        r##"{{
        "bookSourceName": "bench-html",
        "bookSourceUrl": "http://127.0.0.1:{port}",
        "searchUrl": "/search?q={{{{key}}}}&page={{{{page}}}}",
        "ruleSearch": {{
            "bookList": "div.book",
            "name": "a.name@text",
            "author": "span.author@text",
            "intro": "p.intro@text",
            "bookUrl": "a.name@href",
            "coverUrl": "img.cover@src"
        }},
        "ruleBookInfo": {{
            "name": "#name@text",
            "author": ".author@text",
            "intro": "#intro@text",
            "coverUrl": "img.cover@src",
            "tocUrl": "#toc@href"
        }},
        "ruleToc": {{
            "chapterList": "#list li",
            "chapterName": "a@text",
            "chapterUrl": "a@href"
        }},
        "ruleContent": {{
            "content": "#content@html",
            "replaceRegex": "<[^>]+>"
        }}
    }}"##
    )
}

fn serve() -> std::io::Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let pages = Arc::new(Pages::new());
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let pages = pages.clone();
            thread::spawn(move || handle_connection(stream, pages));
        }
    });
    Ok(port)
}

struct Pages {
    search: String,
    info: String,
    toc: String,
    content: String,
}

impl Pages {
    fn new() -> Self {
        let mut search = String::from("<html><body>");
        for idx in 1..=BOOK_COUNT {
            search.push_str(&format!(
                r#"<div class="book"><a class="name" href="/book/{idx}">Book {idx}</a><span class="author">Author {idx}</span><p class="intro">Intro {idx}</p><img class="cover" src="/cover/{idx}.jpg"></div>"#
            ));
        }
        search.push_str("</body></html>");

        let info = r#"<html><body><h1 id="name">Book One</h1><div class="author">Author One</div><div id="intro">Intro</div><img class="cover" src="/cover.jpg"><a id="toc" href="/toc/1">toc</a></body></html>"#.to_string();

        let mut toc = String::from("<html><body><ul id=\"list\">");
        for idx in 1..=50 {
            toc.push_str(&format!(
                r#"<li><a href="/content/{idx}">Chapter {idx}</a></li>"#
            ));
        }
        toc.push_str("</ul></body></html>");

        let content = format!(
            r#"<html><body><div id="content">{}</div></body></html>"#,
            "Hello chapter text. ".repeat(80)
        );

        Self {
            search,
            info,
            toc,
            content,
        }
    }
}

fn handle_connection(mut stream: TcpStream, pages: Arc<Pages>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut pending = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let body = loop {
            if let Some(pos) = pending.windows(4).position(|window| window == b"\r\n\r\n") {
                let header = String::from_utf8_lossy(&pending[..pos]).to_string();
                pending.drain(..pos + 4);
                let path = header
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                break route(path, &pages);
            }
            match stream.read(&mut buffer) {
                Ok(0) => return,
                Ok(read) => pending.extend_from_slice(&buffer[..read]),
                Err(_) => return,
            }
        };
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
            body.len(),
            body
        );
        if stream.write_all(response.as_bytes()).is_err() {
            return;
        }
    }
}

fn route<'a>(path: &str, pages: &'a Pages) -> &'a str {
    if path.starts_with("/search") {
        &pages.search
    } else if path == "/book/1" {
        &pages.info
    } else if path == "/toc/1" {
        &pages.toc
    } else if path.starts_with("/content/") {
        &pages.content
    } else {
        "<html><body>not found</body></html>"
    }
}
