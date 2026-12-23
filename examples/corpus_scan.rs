use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use rule_rt::{Config, Engine, RunMode};
use serde_json::{json, Value};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "corpus/shuyuan".to_string());
    let engine = Engine::new(Config::default())?;
    let mut files: Vec<_> = fs::read_dir(&dir)?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .filter(|path| path.file_name().is_some_and(|name| name != "index.json"))
        .collect();
    files.sort();

    let mut total = 0usize;
    let mut compiled = 0usize;
    let mut modes: BTreeMap<String, usize> = BTreeMap::new();
    let mut capabilities: BTreeMap<String, usize> = BTreeMap::new();
    let mut issue_fields: BTreeMap<String, usize> = BTreeMap::new();
    let mut parse_errors = Vec::new();
    let mut compile_errors = Vec::new();
    let mut examples = Vec::new();

    for path in files {
        let raw = fs::read_to_string(&path)?;
        let value: Value = match serde_json::from_str(&raw) {
            Ok(value) => value,
            Err(error) => {
                parse_errors.push(json!({"file": file_name(&path), "error": error.to_string()}));
                continue;
            }
        };
        let sources = match value {
            Value::Array(items) => items,
            other => vec![other],
        };
        for source in sources {
            let name = source
                .get("bookSourceName")
                .and_then(Value::as_str)
                .unwrap_or("<unnamed>")
                .to_string();
            let source_type = source
                .get("bookSourceType")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            total += 1;
            let serialized = serde_json::to_string(&source)?;
            match engine.compile_json(&serialized) {
                Ok(compiled_source) => {
                    compiled += 1;
                    let report = compiled_source.report();
                    let mode = match report.mode {
                        RunMode::Native => "native",
                        RunMode::NeedsJs => "needs_js",
                        RunMode::Unsupported => "unsupported",
                    };
                    *modes.entry(mode.to_string()).or_default() += 1;
                    for cap in &report.capabilities {
                        *capabilities
                            .entry(
                                serde_json::to_value(cap)?
                                    .as_str()
                                    .unwrap_or("?")
                                    .to_string(),
                            )
                            .or_default() += 1;
                    }
                    for issue in &report.issues {
                        *issue_fields.entry(issue.field.clone()).or_default() += 1;
                    }
                    if report.mode == RunMode::Unsupported && examples.len() < 50 {
                        let reasons: Vec<String> = report
                            .issues
                            .iter()
                            .filter(|issue| {
                                matches!(
                                    issue.kind,
                                    rule_rt::IssueKind::UnsupportedRule
                                        | rule_rt::IssueKind::UnsupportedJs
                                        | rule_rt::IssueKind::InvalidRule
                                )
                            })
                            .map(|issue| format!("{}: {}", issue.field, issue.message))
                            .collect();
                        examples.push(json!({
                            "name": name,
                            "type": source_type,
                            "reasons": reasons,
                        }));
                    }
                }
                Err(error) => {
                    *modes.entry("compile_error".to_string()).or_default() += 1;
                    if compile_errors.len() < 50 {
                        compile_errors.push(json!({
                            "file": file_name(&path),
                            "name": name,
                            "error": error.to_string(),
                        }));
                    }
                }
            }
        }
    }

    let report = json!({
        "dir": dir,
        "total": total,
        "compiled": compiled,
        "modes": modes,
        "capabilities": capabilities,
        "issueFields": issue_fields,
        "parseErrors": parse_errors,
        "compileErrors": compile_errors,
        "unsupportedExamples": examples,
    });
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default()
}
