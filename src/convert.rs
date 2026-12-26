//! Convert legacy Legado book-source JSON into the native JavaScript format.
//!
//! The generated `.js` source keeps the original field/URL/toc/content rules
//! as data and wraps them with readable JS functions built on the synchronous
//! `legado` helpers (`legado.fetch`, `legado.rule`, `legado.elements`, ...).
//! Hosts can then compile/run the converted script through the same
//! `Engine::compile_source` path as hand-written native sources.

use serde_json::{Map, Value};

use crate::error::{Error, Result};

fn string_field(map: &Map<String, Value>, key: &str) -> String {
    match map.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn parse_legacy_type(map: &Map<String, Value>) -> Value {
    match map.get("bookSourceType") {
        Some(Value::Number(number)) => Value::Number(number.clone()),
        Some(Value::String(text)) => match text.trim().to_ascii_lowercase().as_str() {
            "audio" | "1" => Value::from(1),
            "comic" | "image" | "2" => Value::from(2),
            "file" | "3" => Value::from(3),
            "video" | "4" => Value::from(4),
            _ => Value::from(0),
        },
        _ => Value::from(0),
    }
}

fn parse_header(map: &Map<String, Value>) -> Option<Value> {
    let raw = string_field(map, "header");
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    match crate::json_lenient::parse_lenient_json(trimmed) {
        Ok(value) if value.is_object() => Some(value),
        _ => Some(Value::String(trimmed.to_string())),
    }
}

fn parse_explore(map: &Map<String, Value>) -> Option<Value> {
    let raw = string_field(map, "exploreUrl");
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(value) = crate::json_lenient::parse_lenient_json(trimmed) {
        return Some(value);
    }
    let mut entries = Vec::new();
    for chunk in trimmed.split("&&") {
        for line in chunk.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let mut parts = line.split("::");
            let title = parts.next().unwrap_or("").trim();
            let url = parts.next().map(str::trim).unwrap_or("");
            if title.is_empty() {
                continue;
            }
            entries.push(serde_json::json!({
                "title": title,
                "url": if url.is_empty() { Value::Null } else { Value::String(url.to_string()) },
            }));
        }
    }
    if entries.is_empty() {
        Some(Value::String(trimmed.to_string()))
    } else {
        Some(Value::Array(entries))
    }
}

fn parse_variables(map: &Map<String, Value>) -> Vec<Value> {
    let raw = string_field(map, "variableComment").trim().to_string();
    if raw.is_empty() {
        return Vec::new();
    }
    if let Ok(Value::Object(entries)) = crate::json_lenient::parse_lenient_json(&raw) {
        let mut out = Vec::new();
        for (name, label) in entries {
            if name.trim().is_empty() {
                continue;
            }
            let label = match label {
                Value::String(text) => text,
                Value::Object(object) => object
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or(name.as_str())
                    .to_string(),
                _ => name.clone(),
            };
            let lower = name.to_ascii_lowercase();
            let secret =
                lower.contains("pass") || lower.contains("token") || lower.contains("secret");
            out.push(serde_json::json!({
                "name": name,
                "label": label,
                "required": false,
                "secret": secret,
            }));
        }
        return out;
    }
    if let Ok(Value::Array(entries)) = crate::json_lenient::parse_lenient_json(&raw) {
        return entries
            .into_iter()
            .filter_map(|entry| match entry {
                Value::String(name) if !name.trim().is_empty() => Some(serde_json::json!({
                    "name": name,
                    "label": name,
                })),
                Value::Object(_) => Some(entry),
                _ => None,
            })
            .collect();
    }
    Vec::new()
}

fn capability_list(map: &Map<String, Value>) -> Vec<&'static str> {
    let has_rule = |key: &str, field: &str| {
        map.get(key)
            .and_then(Value::as_object)
            .and_then(|object| object.get(field))
            .and_then(Value::as_str)
            .is_some_and(|value| !value.trim().is_empty())
    };
    let mut caps = Vec::new();
    if !string_field(map, "searchUrl").trim().is_empty()
        || has_rule("ruleSearch", "bookList")
        || has_rule("ruleSearch", "name")
    {
        caps.push("search");
    }
    if !string_field(map, "exploreUrl").trim().is_empty()
        && (has_rule("ruleExplore", "bookList") || has_rule("ruleSearch", "bookList"))
    {
        caps.push("explore");
    }
    if map
        .get("ruleBookInfo")
        .is_some_and(|value| !value.is_null())
    {
        caps.push("info");
    }
    if has_rule("ruleToc", "chapterList") {
        caps.push("toc");
    }
    if has_rule("ruleContent", "content") {
        caps.push("content");
    }
    if !string_field(map, "loginUrl").trim().is_empty()
        || !string_field(map, "loginCheckJs").trim().is_empty()
    {
        caps.push("login");
    }
    caps
}

/// Build a native JavaScript source script from a legacy Legado book-source
/// JSON object (or a single-element JSON array).
pub fn legacy_book_source_to_native_js(value: &Value) -> Result<String> {
    let value = match value {
        Value::Array(items) => items.first().ok_or_else(|| {
            Error::Import("cannot convert an empty book source array".to_string())
        })?,
        other => other,
    };
    let map = value
        .as_object()
        .ok_or_else(|| Error::Import("a book source must be a JSON object".to_string()))?;

    let mut name = string_field(map, "bookSourceName");
    let mut url = string_field(map, "bookSourceUrl");
    if name.trim().is_empty() {
        name = url.clone();
    }
    if name.trim().is_empty() {
        name = "未命名书源".to_string();
    }
    if url.trim().is_empty() {
        url = "https://invalid.local/".to_string();
    }

    let mut meta = Map::new();
    meta.insert("name".to_string(), Value::String(name.clone()));
    meta.insert("url".to_string(), Value::String(url.clone()));
    meta.insert("type".to_string(), parse_legacy_type(map));
    for (source_key, target_key) in [
        ("bookSourceGroup", "group"),
        ("loginUrl", "loginUrl"),
        ("bookSourceComment", "description"),
    ] {
        let value = string_field(map, source_key);
        if !value.trim().is_empty() {
            meta.insert(target_key.to_string(), Value::String(value));
        }
    }
    if let Some(header) = parse_header(map) {
        meta.insert("header".to_string(), header);
    }
    if let Some(explore) = parse_explore(map) {
        meta.insert("explore".to_string(), explore);
    }
    if let Some(enabled) = map.get("enabled") {
        if !enabled.is_null() {
            meta.insert("enabled".to_string(), enabled.clone());
        }
    }
    if let Some(enabled_explore) = map.get("enabledExplore") {
        if !enabled_explore.is_null() {
            meta.insert("enabledExplore".to_string(), enabled_explore.clone());
        }
    }
    let variables = parse_variables(map);
    let capabilities = capability_list(map);
    let rules_json = serde_json::to_string_pretty(value)?;
    let mut out = String::new();
    out.push_str("// Converted from Legado JSON by rule-rt.\n");
    out.push_str("const RULES = ");
    out.push_str(&rules_json);
    out.push_str(";\n\n");
    if let Some(lib) = map.get("jsLib").and_then(Value::as_str) {
        if !lib.trim().is_empty() {
            out.push_str("// Legacy jsLib\n");
            out.push_str(lib.trim());
            out.push_str("\n\n");
        }
    }
    out.push_str("function __ruleOn(el, rule, baseUrl) {\n");
    out.push_str("  if (!rule) return '';\n");
    out.push_str("  var r = String(rule).trim();\n");
    out.push_str("  if (/^@[A-Za-z0-9_:-]+$/.test(r)) {\n");
    out.push_str("    var name = r.slice(1);\n");
    out.push_str("    var direct = el.attr ? String(el.attr(name) || '') : '';\n");
    out.push_str("    if (direct) return direct;\n");
    out.push_str(r#"    var m = new RegExp("\\b" + name.replace(/[-]/g, "\\-") + "\\s*=\\s*([\"'])([\\s\\S]*?)\\1", "i").exec(String(el));"#);
    out.push('\n');
    out.push_str("    return m ? m[2] : '';\n");
    out.push_str("  }\n");
    out.push_str("  if (r === 'text') return String(el.text() || '');\n");
    out.push_str("  if (r === 'ownText') return String(el.ownText() || '');\n");
    out.push_str("  if (r === 'html') return String(el.html() || '');\n");
    out.push_str("  if (r === 'outerHtml') return String(el.outerHtml ? el.outerHtml() : el);\n");
    out.push_str("  return legado.rule(String(el), r, baseUrl || '');\n");
    out.push_str("}\n\n");
    out.push_str("function __field(html, rule, baseUrl) {\n");
    out.push_str("  if (!rule) return '';\n");
    out.push_str("  return legado.rule(html, String(rule), baseUrl || '');\n");
    out.push_str("}\n\n");
    out.push_str("function __resolveDownloadUrls(raw, baseUrl) {\n");
    out.push_str("  if (!raw) return '';\n");
    out.push_str("  return String(raw).split(/\\r?\\n/).map(function (line) {\n");
    out.push_str("    line = String(line).trim();\n");
    out.push_str("    if (!line) return '';\n");
    out.push_str("    var at = line.indexOf('::');\n");
    out.push_str("    if (at >= 0) return line.slice(0, at) + '::' + legado.resolve(line.slice(at + 2), baseUrl);\n");
    out.push_str("    return legado.resolve(line, baseUrl);\n");
    out.push_str("  }).filter(function (line) { return line !== ''; }).join('\\n');\n");
    out.push_str("}\n\n");
    out.push_str("function __extractList(html, ruleSearch, baseUrl) {\n");
    out.push_str("  var rule = ruleSearch || {};\n");
    out.push_str("  if (!rule.bookList) return [];\n");
    out.push_str("  var items = legado.elements(html, rule.bookList, baseUrl);\n");
    out.push_str("  var elements = [];\n");
    out.push_str("  for (var i = 0; i < items.length; i++) elements.push(items[i]);\n");
    out.push_str("  if (rule.reverse) elements.reverse();\n");
    out.push_str("  var out = [];\n");
    out.push_str("  for (var j = 0; j < elements.length; j++) {\n");
    out.push_str("    var el = elements[j];\n");
    out.push_str("    out.push({\n");
    out.push_str("      name: __ruleOn(el, rule.name, baseUrl),\n");
    out.push_str("      author: __ruleOn(el, rule.author, baseUrl),\n");
    out.push_str("      intro: __ruleOn(el, rule.intro, baseUrl),\n");
    out.push_str("      kind: __ruleOn(el, rule.kind, baseUrl),\n");
    out.push_str("      lastChapter: __ruleOn(el, rule.lastChapter, baseUrl),\n");
    out.push_str("      updateTime: __ruleOn(el, rule.updateTime, baseUrl),\n");
    out.push_str("      bookUrl: legado.resolve(__ruleOn(el, rule.bookUrl, baseUrl), baseUrl),\n");
    out.push_str(
        "      coverUrl: legado.resolve(__ruleOn(el, rule.coverUrl, baseUrl), baseUrl),\n",
    );
    out.push_str("      wordCount: __ruleOn(el, rule.wordCount, baseUrl)\n");
    out.push_str("    });\n");
    out.push_str("  }\n");
    out.push_str("  return out;\n");
    out.push_str("}\n\n");
    out.push_str("defineSource({\n");
    out.push_str("  meta: ");
    out.push_str(&serde_json::to_string_pretty(&Value::Object(meta))?);
    out.push_str(",\n");
    out.push_str("  variables: ");
    out.push_str(&serde_json::to_string_pretty(&Value::Array(variables))?);
    out.push_str(",\n");
    out.push_str("  capabilities: ");
    out.push_str(&serde_json::to_string(&Value::Array(
        capabilities
            .iter()
            .map(|cap| Value::String((*cap).to_string()))
            .collect(),
    ))?);
    out.push_str(",\n");
    out.push_str(
        r#"  async search(keyword, page) {
    if (!RULES.searchUrl && !RULES.ruleSearch) return [];
    const res = await legado.fetch(RULES.searchUrl || '', '');
    const html = String(res.body || '');
    const rule = RULES.ruleSearch || {};
    if (rule.checkKeyWord) {
      const check = __field(html, rule.checkKeyWord, res.url);
      if (check && check.indexOf(String(keyword || '')) < 0) return [];
    }
    return __extractList(html, rule, res.url);
  },
  async explore(page, category) {
    const template = String(category == null ? '' : category);
    if (!template) return [];
    const res = await legado.fetch(template, '');
    const rule = (RULES.ruleExplore && RULES.ruleExplore.bookList) ? RULES.ruleExplore : (RULES.ruleSearch || {});
    return __extractList(res.body, rule, res.url);
  },
  async bookInfo(bookUrl) {
    const url = legado.resolve(String(bookUrl == null ? '' : bookUrl), '');
    const res = await legado.fetch(url, '');
    const base = res.url || url;
    let html = String(res.body || '');
    const rule = RULES.ruleBookInfo || {};
    if (rule.init) {
      const init = __field(html, rule.init, base);
      if (init) html = init;
    }
    const field = function (name) { return __field(html, rule[name], base); };
    const tocRaw = field('tocUrl');
    return {
      name: field('name'),
      author: field('author'),
      bookUrl: url,
      tocUrl: tocRaw ? legado.resolve(tocRaw, base) : url,
      intro: field('intro'),
      kind: field('kind'),
      lastChapter: field('lastChapter'),
      updateTime: field('updateTime'),
      coverUrl: legado.resolve(field('coverUrl'), base),
      wordCount: field('wordCount'),
      downloadUrls: __resolveDownloadUrls(field('downloadUrls'), base)
    };
  },
  async chapterList(tocUrl) {
    const rule = RULES.ruleToc || {};
    if (!rule.chapterList) return [];
    let next = legado.resolve(String(tocUrl == null ? '' : tocUrl), '');
    const seen = {};
    const chapters = [];
    while (next && !seen[next] && chapters.length < 100000) {
      seen[next] = true;
      const res = await legado.fetch(next, '');
      const base = res.url || next;
      let html = String(res.body || '');
      if (rule.init) {
        const init = __field(html, rule.init, base);
        if (init) html = init;
      }
      const items = legado.elements(html, rule.chapterList, base);
      const list = [];
      for (let i = 0; i < items.length; i++) list.push(items[i]);
      if (rule.reverse) list.reverse();
      for (let i = 0; i < list.length; i++) {
        const el = list[i];
        const title = __ruleOn(el, rule.chapterName || 'text', base);
        const rawUrl = __ruleOn(el, rule.chapterUrl || 'a@href', base);
        const url = legado.resolve(rawUrl, base);
        if (!title && !url) continue;
        chapters.push({
          title: title,
          url: url,
          updateTime: __ruleOn(el, rule.updateTime, base),
          isVolume: /^(true|1)$/i.test(__ruleOn(el, rule.isVolume, base)),
          isVip: /^(true|1)$/i.test(__ruleOn(el, rule.isVip, base)),
          isPay: /^(true|1)$/i.test(__ruleOn(el, rule.isPay, base))
        });
      }
      const nextRaw = rule.nextTocUrl ? __field(html, rule.nextTocUrl, base) : '';
      const nextLine = String(nextRaw || '').split(/\r?\n/).filter(Boolean)[0] || '';
      next = nextLine ? legado.resolve(nextLine, base) : '';
    }
    return chapters;
  },
  async chapterContent(chapterUrl) {
    const rule = RULES.ruleContent || {};
    if (!rule.content) return '';
    let next = legado.resolve(String(chapterUrl == null ? '' : chapterUrl), '');
    const seen = {};
    const texts = [];
    let firstBase = '';
    while (next && !seen[next] && texts.length < 128) {
      seen[next] = true;
      const res = await legado.fetch(next, '');
      const base = res.url || next;
      if (!firstBase) firstBase = base;
      let html = String(res.body || '');
      if (rule.webJs) {
        try {
          const replaced = legado.evalScript(rule.webJs, html, base);
          if (replaced) html = replaced;
        } catch (e) {}
      }
      let text = __field(html, rule.content, base);
      if (rule.subContent) {
        const sub = __field(html, rule.subContent, base);
        if (sub) text = text ? (text + '\n' + sub) : sub;
      }
      if (text) texts.push(text);
      const nextRaw = rule.nextContentUrl ? __field(html, rule.nextContentUrl, base) : '';
      const nextLine = String(nextRaw || '').split(/\r?\n/).filter(Boolean)[0] || '';
      next = nextLine ? legado.resolve(nextLine, base) : '';
    }
    let out = texts.join('\n');
    if (rule.replaceRegex) {
      const raw = String(rule.replaceRegex).trim();
      if (/^(?:@js:|js:|<js>)/i.test(raw)) {
        let script = raw.replace(/^(?:@js:|js:)/i, '');
        if (/^<js>/i.test(raw)) script = raw.replace(/^<js>/i, '').replace(/<\/js>\s*$/i, '');
        out = legado.evalScript(script, out, firstBase);
      } else {
        out = legado.replace(out, raw, firstBase);
      }
    }
    return out;
  }
});
"#,
    );
    Ok(out)
}
