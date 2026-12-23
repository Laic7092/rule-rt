use std::fs;
use std::path::Path;

use rule_rt::{Config, Engine, RunMode};
use serde_json::Value;

#[test]
fn shuyuan_corpus_compiles_and_reports_gaps() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("corpus")
        .join("shuyuan");
    if !dir.exists() {
        eprintln!("corpus/shuyuan is not present; skipping local corpus scan");
        return;
    }
    let engine = Engine::new(Config::default()).unwrap();
    let mut total = 0usize;
    let mut audio = 0usize;
    let mut unsupported_non_audio = Vec::new();
    let mut compile_errors = Vec::new();
    let mut explore_errors = Vec::new();
    let mut native = 0usize;
    let mut needs_js = 0usize;

    for entry in fs::read_dir(&dir).expect("corpus/shuyuan exists") {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json")
            || path.file_name().and_then(|name| name.to_str()) == Some("index.json")
        {
            continue;
        }
        let raw = fs::read_to_string(&path).unwrap();
        let value: Value = serde_json::from_str(&raw).unwrap();
        let sources = match value {
            Value::Array(items) => items,
            other => vec![other],
        };
        for source in sources {
            total += 1;
            let source_type = source
                .get("bookSourceType")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            if source_type == 1 {
                audio += 1;
            }
            let name = source
                .get("bookSourceName")
                .and_then(Value::as_str)
                .unwrap_or("?")
                .to_string();
            match engine.compile_json(&source.to_string()) {
                Ok(compiled) => {
                    if let Some(explore) = source
                        .get("exploreUrl")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                    {
                        let lower = explore.to_ascii_lowercase();
                        if !lower.starts_with("@js:") && !lower.starts_with("<js>") {
                            if let Err(error) = compiled.explore_entries() {
                                explore_errors.push(format!(
                                    "{name}: {error} ({})",
                                    &explore[..explore.len().min(80)]
                                ));
                            }
                        }
                    }
                    let report = compiled.report();
                    match report.mode {
                        RunMode::Native => native += 1,
                        RunMode::NeedsJs => needs_js += 1,
                        RunMode::Unsupported => {
                            if source_type != 1 {
                                unsupported_non_audio.push(format!("{name}: {:?}", report.issues));
                            }
                        }
                    }
                }
                Err(error) => compile_errors.push(format!("{name}: {error}")),
            }
        }
    }

    if total == 0 {
        eprintln!("corpus/shuyuan is empty; skipping local corpus scan");
        return;
    }
    // `corpus/shuyuan` is a local sample whose size is chosen by the caller
    // (`scripts/fetch-shuyuan.mjs <target>`), so only require a non-empty set.
    assert!(total > 0, "corpus unexpectedly small: {total}");
    assert!(
        compile_errors.is_empty(),
        "corpus compile errors: {compile_errors:#?}"
    );
    assert!(
        explore_errors.is_empty(),
        "corpus exploreUrl parse errors: {explore_errors:#?}"
    );
    assert!(
        unsupported_non_audio.is_empty(),
        "unexpected unsupported non-audio sources: {unsupported_non_audio:#?}"
    );
    let _ = audio;
    assert!(native + needs_js > 0);
}
