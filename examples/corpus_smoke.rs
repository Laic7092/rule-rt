use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use rule_rt::{Config, Engine};
use serde_json::{json, Value};

struct Options {
    key: String,
    timeout: Duration,
    allow: Vec<String>,
    inputs: Vec<PathBuf>,
}

fn parse_args() -> Result<Options, String> {
    let mut key: Option<String> = None;
    let mut timeout = Duration::from_secs(12);
    let mut allow = Vec::new();
    let mut inputs = Vec::new();
    let mut args = std::env::args().skip(1).peekable();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--key" => {
                let Some(value) = args.next() else {
                    return Err("--key requires a value".to_string());
                };
                key = Some(value);
            }
            "--timeout" => {
                let Some(value) = args.next() else {
                    return Err("--timeout requires seconds".to_string());
                };
                let secs = value
                    .parse::<u64>()
                    .map_err(|_| format!("invalid timeout: {value}"))?;
                timeout = Duration::from_secs(secs.max(1));
            }
            "--allow" => {
                let Some(value) = args.next() else {
                    return Err("--allow requires a name substring".to_string());
                };
                allow.push(value);
            }
            "-h" | "--help" => {
                return Err("usage: corpus_smoke [--key <keyword>] [--timeout <secs>] [--allow <name>]... [dir-or-file]...".to_string());
            }
            _ => inputs.push(PathBuf::from(arg)),
        }
    }
    if key.is_none() && !inputs.is_empty() && !inputs[0].exists() {
        key = Some(inputs.remove(0).to_string_lossy().into_owned());
    }
    if inputs.is_empty() {
        let default_dir = PathBuf::from("corpus/shuyuan");
        if default_dir.exists() {
            inputs.push(default_dir);
        } else {
            return Err("no source files given and corpus/shuyuan does not exist".to_string());
        }
    }
    Ok(Options {
        key: key.unwrap_or_else(|| "剑来".to_string()),
        timeout,
        allow,
        inputs,
    })
}

fn collect_files(inputs: &[PathBuf]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for input in inputs {
        if input.is_dir() {
            let mut dir_files: Vec<_> = fs::read_dir(input)
                .into_iter()
                .flatten()
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
                .filter(|path| path.file_name().is_some_and(|name| name != "index.json"))
                .collect();
            dir_files.sort();
            files.extend(dir_files);
        } else {
            files.push(input.clone());
        }
    }
    files
}

fn looks_like_error_page(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower.is_empty()
        || lower.contains("404")
        || lower.contains("not found")
        || name.contains("找不到")
        || name.contains("页面不存在")
        || name.contains("访问出错")
        || name.contains("出错了")
}

fn source_allowed(name: &str, file: &str, allow: &[String]) -> bool {
    allow.iter().any(|pattern| {
        let pattern = pattern.to_ascii_lowercase();
        name.to_ascii_lowercase().contains(&pattern) || file.to_ascii_lowercase().contains(&pattern)
    })
}

fn fail(entry: &mut Value, stage: &str, error: impl Into<String>) {
    entry["status"] = json!("fail");
    entry["stage"] = json!(stage);
    entry["error"] = json!(error.into());
}

fn run_source(engine: &Engine, key: &str, source: &Value) -> Value {
    let name = source
        .get("bookSourceName")
        .and_then(Value::as_str)
        .unwrap_or("?")
        .to_string();
    let started = Instant::now();
    let mut entry = json!({
        "name": name,
        "status": "pass",
    });
    let serialized = source.to_string();
    let compiled = match engine.compile_json(&serialized) {
        Ok(compiled) => compiled,
        Err(error) => {
            fail(&mut entry, "compile", error.to_string());
            entry["elapsedMs"] = json!(started.elapsed().as_secs_f64() * 1000.0);
            return entry;
        }
    };
    let report = compiled.report();
    entry["mode"] = serde_json::to_value(report.mode).unwrap_or_default();
    entry["issues"] = serde_json::to_value(&report.issues).unwrap_or_default();
    if report.mode == rule_rt::RunMode::Unsupported {
        fail(
            &mut entry,
            "compile",
            format!("source compiled as unsupported: {:?}", report.issues),
        );
        entry["elapsedMs"] = json!(started.elapsed().as_secs_f64() * 1000.0);
        return entry;
    }
    let has_search = compiled
        .source()
        .search_url
        .as_deref()
        .map(str::trim)
        .is_some_and(|value| !value.is_empty());
    if !has_search {
        fail(&mut entry, "search", "searchUrl is empty");
        entry["elapsedMs"] = json!(started.elapsed().as_secs_f64() * 1000.0);
        return entry;
    }

    let books = match compiled.search(key, 1) {
        Ok(books) => books,
        Err(error) => {
            fail(&mut entry, "search", error.to_string());
            entry["elapsedMs"] = json!(started.elapsed().as_secs_f64() * 1000.0);
            return entry;
        }
    };
    entry["books"] = json!(books.len());
    if books.is_empty() {
        fail(
            &mut entry,
            "search",
            format!("search returned 0 books for {key:?}"),
        );
        entry["elapsedMs"] = json!(started.elapsed().as_secs_f64() * 1000.0);
        return entry;
    }
    let Some(book) = books
        .iter()
        .find(|book| !book.book_url.trim().is_empty())
        .cloned()
    else {
        fail(
            &mut entry,
            "search",
            "search results have no usable bookUrl",
        );
        entry["elapsedMs"] = json!(started.elapsed().as_secs_f64() * 1000.0);
        return entry;
    };
    entry["firstBook"] = json!({
        "name": book.name,
        "author": book.author,
        "bookUrl": book.book_url,
    });
    if book.name.trim().is_empty() {
        fail(&mut entry, "search", "first book name is empty");
        entry["elapsedMs"] = json!(started.elapsed().as_secs_f64() * 1000.0);
        return entry;
    }

    let info = match compiled.info(&book.book_url) {
        Ok(info) => info,
        Err(error) => {
            fail(&mut entry, "info", error.to_string());
            entry["elapsedMs"] = json!(started.elapsed().as_secs_f64() * 1000.0);
            return entry;
        }
    };
    entry["info"] = json!({
        "name": info.name,
        "author": info.author,
        "tocUrl": info.toc_url,
    });
    if looks_like_error_page(&info.name) {
        fail(
            &mut entry,
            "info",
            format!("info returned an error/empty page name: {:?}", info.name),
        );
        entry["elapsedMs"] = json!(started.elapsed().as_secs_f64() * 1000.0);
        return entry;
    }
    if info.toc_url.trim().is_empty() {
        fail(&mut entry, "info", "info tocUrl is empty");
        entry["elapsedMs"] = json!(started.elapsed().as_secs_f64() * 1000.0);
        return entry;
    }

    let toc = match compiled.toc_outcome(&info) {
        Ok(toc) => toc,
        Err(error) => {
            fail(&mut entry, "toc", error.to_string());
            entry["elapsedMs"] = json!(started.elapsed().as_secs_f64() * 1000.0);
            return entry;
        }
    };
    entry["chapters"] = json!(toc.chapters.len());
    if toc.truncated {
        entry["tocTruncated"] = json!(true);
    }
    if !toc.warnings.is_empty() {
        entry["tocWarnings"] = json!(toc.warnings);
    }
    if toc.chapters.is_empty() {
        fail(&mut entry, "toc", "toc returned 0 chapters");
        entry["elapsedMs"] = json!(started.elapsed().as_secs_f64() * 1000.0);
        return entry;
    }
    let Some(chapter) = toc
        .chapters
        .iter()
        .find(|chapter| {
            !chapter.is_volume && !chapter.title.trim().is_empty() && !chapter.url.trim().is_empty()
        })
        .cloned()
    else {
        fail(
            &mut entry,
            "toc",
            "toc chapters have no non-volume chapter with title and url",
        );
        entry["elapsedMs"] = json!(started.elapsed().as_secs_f64() * 1000.0);
        return entry;
    };
    entry["firstChapter"] = json!({
        "title": chapter.title,
        "url": chapter.url,
    });

    let content = match compiled.content_outcome(&info, &chapter) {
        Ok(content) => content,
        Err(error) => {
            fail(&mut entry, "content", error.to_string());
            entry["elapsedMs"] = json!(started.elapsed().as_secs_f64() * 1000.0);
            return entry;
        }
    };
    let chars = content.text.chars().count();
    entry["contentChars"] = json!(chars);
    entry["contentPreview"] = json!(content.text.chars().take(80).collect::<String>());
    if content.text.trim().is_empty() {
        fail(&mut entry, "content", "content body is empty");
    } else if content.truncated {
        entry["contentTruncated"] = json!(true);
    }
    if !content.warnings.is_empty() {
        entry["contentWarnings"] = json!(content.warnings);
    }
    entry["elapsedMs"] = json!(started.elapsed().as_secs_f64() * 1000.0);
    entry
}

fn main() -> ExitCode {
    let options = match parse_args() {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    let engine = match Engine::new(Config {
        timeout: options.timeout,
        ..Config::default()
    }) {
        Ok(engine) => engine,
        Err(error) => {
            eprintln!("engine error: {error}");
            return ExitCode::FAILURE;
        }
    };
    let files = collect_files(&options.inputs);
    if files.is_empty() {
        eprintln!("no source json files found");
        return ExitCode::from(2);
    }

    let mut results = Vec::new();
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut allowed_failures = 0usize;
    let mut total_sources = 0usize;
    for file in files {
        let file_label = file
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("")
            .to_string();
        let raw = match fs::read_to_string(&file) {
            Ok(raw) => raw,
            Err(error) => {
                failed += 1;
                results.push(json!({
                    "file": file_label,
                    "status": "fail",
                    "stage": "read",
                    "error": error.to_string(),
                }));
                continue;
            }
        };
        let value: Value = match serde_json::from_str(&raw) {
            Ok(value) => value,
            Err(error) => {
                failed += 1;
                results.push(json!({
                    "file": file_label,
                    "status": "fail",
                    "stage": "parse",
                    "error": error.to_string(),
                }));
                continue;
            }
        };
        let sources = match value {
            Value::Array(items) => items,
            other => vec![other],
        };
        for source in sources {
            total_sources += 1;
            let mut entry = run_source(&engine, &options.key, &source);
            entry["file"] = json!(file_label);
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("?")
                .to_string();
            if entry.get("status").and_then(Value::as_str) == Some("fail") {
                if source_allowed(&name, &file_label, &options.allow) {
                    entry["status"] = json!("allowed");
                    entry["allowedBy"] = json!(options.allow);
                    allowed_failures += 1;
                } else {
                    failed += 1;
                }
                eprintln!(
                    "FAIL {} [{}] {}: {}",
                    name,
                    entry.get("stage").and_then(Value::as_str).unwrap_or("?"),
                    file_label,
                    entry.get("error").and_then(Value::as_str).unwrap_or("")
                );
            } else {
                passed += 1;
                eprintln!(
                    "PASS {} [{}] books={} chapters={} contentChars={}",
                    name,
                    entry.get("mode").and_then(Value::as_str).unwrap_or("?"),
                    entry.get("books").and_then(Value::as_u64).unwrap_or(0),
                    entry.get("chapters").and_then(Value::as_u64).unwrap_or(0),
                    entry
                        .get("contentChars")
                        .and_then(Value::as_u64)
                        .unwrap_or(0)
                );
            }
            results.push(entry);
        }
    }
    let report = json!({
        "keyword": options.key,
        "summary": {
            "totalSources": total_sources,
            "passed": passed,
            "failed": failed,
            "allowedFailures": allowed_failures,
        },
        "results": results,
    });
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    if failed > 0 {
        eprintln!(
            "live pipeline test failed: {} failed, {} passed, {} allowed",
            failed, passed, allowed_failures
        );
        ExitCode::FAILURE
    } else {
        eprintln!(
            "live pipeline test passed: {} passed, {} allowed",
            passed, allowed_failures
        );
        ExitCode::SUCCESS
    }
}
