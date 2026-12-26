use std::process::ExitCode;

use rule_rt::{Book, Chapter, Config, Engine};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> rule_rt::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = args.first().map(String::as_str) else {
        usage();
        return Ok(());
    };
    if matches!(command, "-h" | "--help" | "help") {
        usage();
        return Ok(());
    }
    let Some(path) = args.get(1) else {
        usage();
        return Err(rule_rt::Error::InvalidRule {
            rule: String::new(),
            reason: "missing source path (.js or legacy .json)".to_string(),
        });
    };
    let raw = std::fs::read_to_string(path)?;
    let engine = Engine::new(Config::default())?;
    if command == "convert" {
        println!("{}", engine.convert_book_source(&raw)?);
        return Ok(());
    }
    let source = engine.compile_source(&raw)?;

    match command {
        "inspect" => {
            println!("{}", serde_json::to_string_pretty(source.report())?);
        }
        "search" => {
            let key = args.get(2).map(String::as_str).unwrap_or("我的");
            let page = args
                .get(3)
                .and_then(|value| value.parse().ok())
                .unwrap_or(1);
            println!(
                "{}",
                serde_json::to_string_pretty(&source.search(key, page)?)?
            );
        }
        "info" => {
            let book_url =
                args.get(2)
                    .map(String::as_str)
                    .ok_or_else(|| rule_rt::Error::InvalidRule {
                        rule: "info".to_string(),
                        reason: "usage: info <source.json> <bookUrl>".to_string(),
                    })?;
            println!("{}", serde_json::to_string_pretty(&source.info(book_url)?)?);
        }
        "toc" => {
            let book_url =
                args.get(2)
                    .map(String::as_str)
                    .ok_or_else(|| rule_rt::Error::InvalidRule {
                        rule: "toc".to_string(),
                        reason: "usage: toc <source.json> <bookUrl>".to_string(),
                    })?;
            let book = source.info(book_url)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&source.toc_outcome(&book)?)?
            );
        }
        "content" => {
            let book_url =
                args.get(2)
                    .map(String::as_str)
                    .ok_or_else(|| rule_rt::Error::InvalidRule {
                        rule: "content".to_string(),
                        reason: "usage: content <source.json> <bookUrl> <chapterUrl>".to_string(),
                    })?;
            let chapter_url =
                args.get(3)
                    .map(String::as_str)
                    .ok_or_else(|| rule_rt::Error::InvalidRule {
                        rule: "content".to_string(),
                        reason: "usage: content <source.json> <bookUrl> <chapterUrl>".to_string(),
                    })?;
            let book = Book {
                book_url: book_url.to_string(),
                ..Default::default()
            };
            let chapter = Chapter {
                url: chapter_url.to_string(),
                ..Default::default()
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&source.content_outcome(&book, &chapter)?)?
            );
        }
        other => {
            usage();
            return Err(rule_rt::Error::InvalidRule {
                rule: other.to_string(),
                reason: "unknown command".to_string(),
            });
        }
    }
    Ok(())
}

fn usage() {
    eprintln!(
        "rule-rt {}\n\n\
         usage:\n  \
         rule-rt inspect <source.js|source.json>\n  \
         rule-rt search <source.js|source.json> [key] [page]\n  \
         rule-rt info <source.js|source.json> <bookUrl>\n  \
         rule-rt toc <source.js|source.json> <bookUrl>\n  \
         rule-rt content <source.js|source.json> <bookUrl> <chapterUrl>\n  \
         rule-rt convert <legacy.json>",
        env!("CARGO_PKG_VERSION")
    );
}
