use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use rule_rt::{Config, Engine};
use serde_json::json;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let key = args.first().map(String::as_str).unwrap_or("剑来");
    let files: Vec<String> = if args.len() > 1 {
        args[1..].to_vec()
    } else {
        let mut list: Vec<_> = fs::read_dir("corpus/shuyuan")
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .filter(|path| path.file_name().is_some_and(|name| name != "index.json"))
            .collect();
        list.sort();
        list.into_iter()
            .take(20)
            .map(|path| path.to_string_lossy().into_owned())
            .collect()
    };

    let engine = match Engine::new(Config {
        timeout: Duration::from_secs(8),
        ..Config::default()
    }) {
        Ok(engine) => engine,
        Err(error) => {
            eprintln!("engine error: {error}");
            return;
        }
    };

    let mut results = Vec::new();
    for file in files {
        let raw = match fs::read_to_string(&file) {
            Ok(raw) => raw,
            Err(error) => {
                results.push(json!({"file": file, "error": error.to_string()}));
                continue;
            }
        };
        let value: serde_json::Value = match serde_json::from_str(&raw) {
            Ok(value) => value,
            Err(error) => {
                results.push(json!({"file": file, "error": error.to_string()}));
                continue;
            }
        };
        let sources = match value {
            serde_json::Value::Array(items) => items,
            other => vec![other],
        };
        for source in sources {
            let name = source
                .get("bookSourceName")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("?")
                .to_string();
            let serialized = source.to_string();
            let started = Instant::now();
            let mut entry = json!({
                "name": name,
                "file": Path::new(&file).file_name().and_then(|v| v.to_str()).unwrap_or(""),
            });
            match engine.compile_json(&serialized) {
                Ok(compiled) => {
                    let report = compiled.report();
                    entry["mode"] = serde_json::to_value(report.mode).unwrap_or_default();
                    entry["issues"] = serde_json::to_value(&report.issues).unwrap_or_default();
                    if report.mode == rule_rt::RunMode::Unsupported {
                        entry["stage"] = json!("unsupported_compile");
                    } else if report.mode == rule_rt::RunMode::NeedsJs
                        && !compiled
                            .source()
                            .search_url
                            .as_deref()
                            .unwrap_or("")
                            .trim()
                            .is_empty()
                    {
                        match compiled.search(key, 1) {
                            Ok(books) => {
                                entry["books"] = json!(books.len());
                                if let Some(first) = books.first() {
                                    entry["firstBook"] = json!({
                                        "name": first.name,
                                        "author": first.author,
                                        "bookUrl": first.book_url,
                                    });
                                    match compiled.info(&first.book_url) {
                                        Ok(book) => {
                                            entry["info"] = json!({
                                                "name": book.name,
                                                "author": book.author,
                                                "tocUrl": book.toc_url,
                                            });
                                            match compiled.toc_outcome(&book) {
                                                Ok(toc) => {
                                                    entry["chapters"] = json!(toc.chapters.len());
                                                    if let Some(chapter) = toc.chapters.first() {
                                                        entry["firstChapter"] = json!({"title": chapter.title, "url": chapter.url});
                                                        match compiled
                                                            .content_outcome(&book, chapter)
                                                        {
                                                            Ok(content) => {
                                                                entry["contentChars"] =
                                                                    json!(content
                                                                        .text
                                                                        .chars()
                                                                        .count());
                                                                entry["contentPreview"] =
                                                                    json!(content
                                                                        .text
                                                                        .chars()
                                                                        .take(80)
                                                                        .collect::<String>());
                                                            }
                                                            Err(error) => {
                                                                entry["contentError"] =
                                                                    json!(error.to_string())
                                                            }
                                                        }
                                                    }
                                                }
                                                Err(error) => {
                                                    entry["tocError"] = json!(error.to_string())
                                                }
                                            }
                                        }
                                        Err(error) => entry["infoError"] = json!(error.to_string()),
                                    }
                                }
                            }
                            Err(error) => entry["searchError"] = json!(error.to_string()),
                        }
                    } else if report.mode == rule_rt::RunMode::Native
                        && !compiled
                            .source()
                            .search_url
                            .as_deref()
                            .unwrap_or("")
                            .trim()
                            .is_empty()
                    {
                        match compiled.search(key, 1) {
                            Ok(books) => entry["books"] = json!(books.len()),
                            Err(error) => entry["searchError"] = json!(error.to_string()),
                        }
                    } else {
                        entry["stage"] = json!("no_search");
                    }
                }
                Err(error) => entry["compileError"] = json!(error.to_string()),
            }
            entry["elapsedMs"] = json!(started.elapsed().as_secs_f64() * 1000.0);
            results.push(entry);
        }
    }
    println!("{}", serde_json::to_string_pretty(&results).unwrap());
}
