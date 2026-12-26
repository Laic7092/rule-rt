//! Native JavaScript source format.
//!
//! A `.js` source is a single script that declares one object via
//! `defineSource({ ... })` (or `export default { ... }`):
//!
//! ```js
//! defineSource({
//!   meta: { name, url, type, group, header, explore, loginUrl, description },
//!   variables: [{ name, label, required, secret, defaultValue }],
//!   capabilities: ["search", "info", "toc", "content"],
//!   async search(keyword, page) {},
//!   async bookInfo(bookUrl) {},
//!   async chapterList(tocUrl) {},
//!   async chapterContent(chapterUrl) {},
//! });
//! ```
//!
//! The script is loaded into the QuickJS session baseline once per source
//! definition, so repeated actions reuse the compiled functions. Source action
//! functions may be synchronous or return a Promise; the runtime drives the
//! QuickJS job queue to completion.

use std::collections::{BTreeSet, HashMap};

use serde::Deserialize;
use serde_json::Value;

use crate::compile::{Capability, Issue, IssueKind};
use crate::error::{Error, Result};
use crate::spec::{Book, BookSource, Chapter, SearchBook, SourceVariable};

pub(crate) const ACTIONS: [&str; 7] = [
    "search", "explore", "info", "toc", "content", "login", "download",
];

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct DescribeMeta {
    name: String,
    url: String,
    #[serde(rename = "type")]
    source_type: Option<Value>,
    group: String,
    header: Option<Value>,
    explore: Option<Value>,
    login_url: String,
    description: String,
    variable_comment: String,
    enabled: Option<bool>,
    enabled_explore: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct DescribeOutput {
    meta: DescribeMeta,
    variables: Vec<SourceVariable>,
    capabilities: Vec<String>,
    functions: HashMap<String, bool>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct NativeDescription {
    pub meta: DescribeMeta,
    pub variables: Vec<SourceVariable>,
    pub capabilities: Vec<String>,
    pub functions: Vec<String>,
}

pub(crate) fn is_native_js_text(text: &str) -> bool {
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return false;
    }
    trimmed.starts_with("defineSource")
        || trimmed.starts_with("export default")
        || trimmed.starts_with("module.exports")
        || trimmed.starts_with("//")
        || trimmed.starts_with("/*")
        || trimmed.starts_with("const ")
        || trimmed.starts_with("var ")
        || trimmed.starts_with("let ")
        || trimmed.starts_with("function ")
        || trimmed.contains("defineSource(")
}

/// Normalize `export default { ... }` / `module.exports = { ... }` into a
/// script that registers the definition through `defineSource`.
pub(crate) fn prepare_script(text: &str) -> String {
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    let rest = trimmed
        .strip_prefix("export default")
        .or_else(|| trimmed.strip_prefix("module.exports ="));
    let Some(rest) = rest else {
        return text.to_string();
    };
    format!(
        "(function() {{\n  var __exported = (function() {{ return {rest} }})();\n  if (__exported !== undefined) defineSource(__exported);\n}})()"
    )
}

pub(crate) fn describe_script(prepared_script: &str) -> Result<NativeDescription> {
    let script = format!(
        "(function () {{\n\
         var __saved = globalThis.__nativeSourceDef;\n\
         globalThis.__nativeSourceDef = undefined;\n\
         try {{\n\
           {prepared_script}\n\
           var d = globalThis.__nativeSourceDef;\n\
           if (!d || typeof d !== 'object') throw new Error('JS source must call defineSource({{...}}) or use export default {{...}}');\n\
           var meta = (d.meta && typeof d.meta === 'object') ? d.meta : d;\n\
           var rawType = meta.type !== undefined ? meta.type : d.type;\n\
           var header = d.header !== undefined ? d.header : meta.header;\n\
           if (typeof header === 'string') {{ try {{ header = JSON.parse(header); }} catch (e) {{}} }}\n\
           var explore;\n\
           if (meta !== d && meta.explore !== undefined) explore = meta.explore;\n\
           else if (d.exploreUrl !== undefined) explore = d.exploreUrl;\n\
           else if (d.explore !== undefined && typeof d.explore !== 'function') explore = d.explore;\n\
           else if (meta.exploreUrl !== undefined) explore = meta.exploreUrl;\n\
           var vars = Array.isArray(d.variables) ? d.variables.map(function (v) {{\n\
             if (typeof v === 'string') return {{ name: v, label: v, description: '', required: false, secret: false, defaultValue: null }};\n\
             v = v || {{}};\n\
             return {{\n\
               name: String(v.name == null ? '' : v.name),\n\
               label: String(v.label == null ? (v.name == null ? '' : v.name) : v.label),\n\
               description: String(v.description == null ? '' : v.description),\n\
               required: !!v.required,\n\
               secret: !!v.secret,\n\
               defaultValue: v.defaultValue == null ? null : String(v.defaultValue)\n\
             }};\n\
           }}) : [];\n\
           var caps = Array.isArray(d.capabilities) ? d.capabilities.map(function (v) {{ return String(v); }}) : [];\n\
           var fnNames = ['search','explore','info','bookInfo','toc','chapterList','content','chapterContent','login','download'];\n\
           var funcs = {{}};\n\
           for (var i = 0; i < fnNames.length; i++) funcs[fnNames[i]] = typeof d[fnNames[i]] === 'function';\n\
           var description = [meta.description, meta.comment, d.description, d.comment]\n\
             .filter(function (v) {{ return v !== undefined && v !== null && String(v).trim() !== ''; }})\n\
             .map(function (v) {{ return String(v); }}).join('\\n');\n\
           var variableComment = meta.variableComment !== undefined ? meta.variableComment : d.variableComment;\n\
           var out = {{\n\
             meta: {{\n\
               name: String(meta.name !== undefined ? meta.name : (d.name || '')),\n\
               url: String(meta.url !== undefined ? meta.url : (d.url || '')),\n\
               type: rawType === undefined ? null : rawType,\n\
               group: String(meta.group !== undefined ? meta.group : (d.group || '')),\n\
               header: header === undefined ? null : header,\n\
               explore: explore === undefined ? null : explore,\n\
               loginUrl: String(meta.loginUrl !== undefined ? meta.loginUrl : (d.loginUrl || '')),\n\
               description: description,\n\
               variableComment: variableComment == null ? '' : String(variableComment),\n\
               enabled: meta.enabled !== undefined ? !!meta.enabled : undefined,\n\
               enabledExplore: meta.enabledExplore !== undefined ? !!meta.enabledExplore : undefined\n\
             }},\n\
             variables: vars,\n\
             capabilities: caps,\n\
             functions: funcs\n\
           }};\n\
           return JSON.stringify(out);\n\
         }} finally {{\n\
           globalThis.__nativeSourceDef = __saved;\n\
         }}\n\
         }})()"
    );
    let raw = crate::js::eval_js(
        &script,
        &crate::js::JsInput::Text(String::new()),
        "",
        &HashMap::new(),
    )?;
    let output: DescribeOutput = serde_json::from_str(&raw)
        .map_err(|error| Error::Js(format!("invalid native JS source declaration: {error}")))?;
    let mut functions = Vec::new();
    for action in ACTIONS {
        let present = match action {
            "info" => {
                *output.functions.get("info").unwrap_or(&false)
                    || *output.functions.get("bookInfo").unwrap_or(&false)
            }
            "toc" => {
                *output.functions.get("toc").unwrap_or(&false)
                    || *output.functions.get("chapterList").unwrap_or(&false)
            }
            "content" => {
                *output.functions.get("content").unwrap_or(&false)
                    || *output.functions.get("chapterContent").unwrap_or(&false)
            }
            other => *output.functions.get(other).unwrap_or(&false),
        };
        if present {
            functions.push(action.to_string());
        }
    }
    Ok(NativeDescription {
        meta: output.meta,
        variables: output.variables,
        capabilities: output.capabilities,
        functions,
    })
}

fn parse_source_type(value: Option<&Value>, issues: &mut Vec<Issue>) -> Option<i32> {
    let value = value?;
    match value {
        Value::Null => None,
        Value::Number(number) => number
            .as_i64()
            .map(|value| value.clamp(i32::MIN as i64, i32::MAX as i64) as i32),
        Value::String(text) => {
            let lower = text.trim().to_ascii_lowercase();
            let mapped = match lower.as_str() {
                "text" | "novel" | "小说" => Some(0),
                "audio" | "听书" => Some(1),
                "comic" | "image" | "漫画" | "图片" => Some(2),
                "file" | "文件" | "下载" => Some(3),
                "video" | "视频" => Some(4),
                other => other.parse::<i32>().ok(),
            };
            if mapped.is_none() {
                issues.push(Issue {
                    field: "meta.type".to_string(),
                    kind: IssueKind::InvalidRule,
                    message: format!("unknown native source type `{text}`"),
                });
            }
            mapped
        }
        other => {
            issues.push(Issue {
                field: "meta.type".to_string(),
                kind: IssueKind::InvalidRule,
                message: format!("native source type must be a string or number, got {other}"),
            });
            None
        }
    }
}

fn canonical_capability(name: &str) -> Option<&'static str> {
    match name.trim().to_ascii_lowercase().as_str() {
        "search" => Some("search"),
        "explore" => Some("explore"),
        "info" | "bookinfo" | "book_info" | "book-info" => Some("info"),
        "toc" | "chapterlist" | "chapter_list" | "chapter-list" => Some("toc"),
        "content" | "chaptercontent" | "chapter_content" | "chapter-content" => Some("content"),
        "login" => Some("login"),
        "download" => Some("download"),
        "browser" => Some("browser"),
        "css" => Some("css"),
        "xpath" => Some("xpath"),
        "jsonpath" => Some("jsonpath"),
        "regex" => Some("regex"),
        "template" => Some("template"),
        "js" => Some("js"),
        "http" => Some("http"),
        _ => None,
    }
}

/// Copy the declared metadata onto `BookSource`, validate capability/function
/// consistency, and return the report capabilities.
pub(crate) fn apply_description(
    source: &mut BookSource,
    description: &NativeDescription,
    issues: &mut Vec<Issue>,
) -> Result<Vec<Capability>> {
    let meta = &description.meta;
    let name = meta.name.trim();
    if name.is_empty() {
        return Err(Error::InvalidRule {
            rule: "meta.name".to_string(),
            reason: "native JS source is missing meta.name".to_string(),
        });
    }
    let url = meta.url.trim();
    if url.is_empty() {
        return Err(Error::InvalidRule {
            rule: "meta.url".to_string(),
            reason: "native JS source is missing meta.url".to_string(),
        });
    }
    if description.functions.is_empty() {
        return Err(Error::InvalidRule {
            rule: "defineSource".to_string(),
            reason: "native JS source implements no action functions".to_string(),
        });
    }
    source.book_source_name = name.to_string();
    source.book_source_url = url.to_string();
    if !meta.group.trim().is_empty() {
        source.book_source_group = Some(meta.group.trim().to_string());
    }
    if let Some(source_type) = parse_source_type(meta.source_type.as_ref(), issues) {
        source.book_source_type = Some(source_type);
    } else {
        source.book_source_type = Some(0);
    }
    source.header = match meta.header.as_ref() {
        Some(Value::String(text)) if !text.trim().is_empty() => Some(text.trim().to_string()),
        Some(Value::Object(_)) => meta
            .header
            .as_ref()
            .and_then(|value| serde_json::to_string(value).ok()),
        _ => None,
    };
    source.explore_url = match meta.explore.as_ref() {
        Some(Value::String(text)) if !text.trim().is_empty() => Some(text.clone()),
        Some(Value::Array(_)) | Some(Value::Object(_)) => meta
            .explore
            .as_ref()
            .and_then(|value| serde_json::to_string(value).ok()),
        _ => None,
    };
    if !meta.login_url.trim().is_empty() {
        source.login_url = Some(meta.login_url.trim().to_string());
    }
    if !meta.description.trim().is_empty() {
        source.book_source_comment = Some(meta.description.trim().to_string());
    }
    if !meta.variable_comment.trim().is_empty() {
        source.variable_comment = Some(meta.variable_comment.trim().to_string());
    } else if !description.variables.is_empty() {
        let map: serde_json::Map<String, Value> = description
            .variables
            .iter()
            .filter(|variable| !variable.name.trim().is_empty())
            .map(|variable| {
                (
                    variable.name.clone(),
                    Value::String(if variable.label.trim().is_empty() {
                        variable.name.clone()
                    } else {
                        variable.label.clone()
                    }),
                )
            })
            .collect();
        if !map.is_empty() {
            source.variable_comment = serde_json::to_string(&map).ok();
        }
    }
    source.enabled = meta.enabled;
    source.enabled_explore = meta
        .enabled_explore
        .or_else(|| source.explore_url.as_ref().map(|_| true));

    // Validate variables.
    let mut seen_variables = BTreeSet::new();
    for variable in &description.variables {
        if variable.name.trim().is_empty() {
            issues.push(Issue {
                field: "variables".to_string(),
                kind: IssueKind::InvalidRule,
                message: "source variable is missing a name".to_string(),
            });
        } else if !seen_variables.insert(variable.name.clone()) {
            issues.push(Issue {
                field: format!("variables.{}", variable.name),
                kind: IssueKind::InvalidRule,
                message: format!("duplicate source variable `{}`", variable.name),
            });
        }
    }

    let mut capabilities = BTreeSet::new();
    capabilities.insert(Capability::Http);
    capabilities.insert(Capability::Js);
    let declared = if description.capabilities.is_empty() {
        description.functions.clone()
    } else {
        description.capabilities.clone()
    };
    for raw in &declared {
        let Some(capability) = canonical_capability(raw) else {
            issues.push(Issue {
                field: "capabilities".to_string(),
                kind: IssueKind::IgnoredField,
                message: format!("unknown native source capability `{raw}`"),
            });
            continue;
        };
        match capability {
            "browser" => {
                capabilities.insert(Capability::Browser);
            }
            "css" => {
                capabilities.insert(Capability::Css);
            }
            "xpath" => {
                capabilities.insert(Capability::XPath);
            }
            "jsonpath" => {
                capabilities.insert(Capability::JsonPath);
            }
            "regex" => {
                capabilities.insert(Capability::Regex);
            }
            "template" => {
                capabilities.insert(Capability::Template);
            }
            "js" | "http" => {
                capabilities.insert(Capability::Js);
            }
            "search" | "explore" | "info" | "toc" | "content" | "login" | "download"
                if !description
                    .functions
                    .iter()
                    .any(|present| present == capability) =>
            {
                issues.push(Issue {
                    field: format!("capabilities.{capability}"),
                    kind: IssueKind::InvalidRule,
                    message: format!(
                        "native JS source declares capability `{capability}` but does not implement the function"
                    ),
                });
            }
            _ => {}
        }
    }
    Ok(capabilities.into_iter().collect())
}

fn action_candidates(action: &str) -> &'static [&'static str] {
    match action {
        "search" => &["search"],
        "explore" => &["explore"],
        "info" => &["bookInfo", "info"],
        "toc" => &["chapterList", "toc"],
        "content" => &["chapterContent", "content"],
        "login" => &["login"],
        "download" => &["download"],
        _ => &[],
    }
}

pub(crate) fn run(
    source: &BookSource,
    action: &str,
    args: &[Value],
    vars: &HashMap<String, String>,
) -> Result<String> {
    if source.native_js.is_none() {
        return Err(Error::InvalidRule {
            rule: "nativeJs".to_string(),
            reason: "this is not a native JS source".to_string(),
        });
    }
    let candidates = action_candidates(action);
    let names_json = serde_json::to_string(candidates).unwrap_or_else(|_| "[]".to_string());
    let args_json = serde_json::to_string(args).unwrap_or_else(|_| "[]".to_string());
    let action_json = serde_json::to_string(action).unwrap_or_else(|_| "\"\"".to_string());
    let script = format!(
        "(function () {{\n\
         var d = globalThis.__nativeSourceDef;\n\
         if (!d || typeof d !== 'object') throw new Error('native JS source definition is not loaded');\n\
         var names = {names_json};\n\
         var action = {action_json};\n\
         var fn = null;\n\
         for (var i = 0; i < names.length; i++) {{\n\
           if (typeof d[names[i]] === 'function') {{ fn = d[names[i]]; break; }}\n\
         }}\n\
         if (typeof fn !== 'function') throw new Error('JS source does not implement action ' + action);\n\
         return fn.apply(d, {args_json});\n\
         }})()"
    );
    let base = source.book_source_url.clone();
    match crate::js::eval_js_with_bindings(
        &script,
        &crate::js::JsInput::Text(String::new()),
        &base,
        vars,
        &[],
    ) {
        Ok(raw) => Ok(raw),
        Err(Error::Js(message)) if message.contains("does not implement action") => {
            let rule = match action {
                "search" => "search",
                "explore" => "explore",
                "info" => "bookInfo",
                "toc" => "chapterList",
                "content" => "chapterContent",
                "login" => "login",
                "download" => "download",
                _ => "defineSource",
            };
            Err(Error::MissingRule(rule))
        }
        Err(error) => Err(error),
    }
}

pub(crate) fn parse_search_books(raw: &str) -> Result<Vec<SearchBook>> {
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(raw).map_err(Error::from)
}

pub(crate) fn parse_book(book_url: &str, raw: &str) -> Result<Book> {
    let mut book: Book = serde_json::from_str(raw).map_err(Error::from)?;
    if book.book_url.trim().is_empty() {
        book.book_url = book_url.to_string();
    }
    if book.toc_url.trim().is_empty() {
        book.toc_url = book.book_url.clone();
    }
    Ok(book)
}

pub(crate) fn parse_chapters(raw: &str) -> Result<Vec<Chapter>> {
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let value: Value = serde_json::from_str(raw).map_err(Error::from)?;
    let list = match value {
        Value::Array(items) => Value::Array(items),
        Value::Object(mut map) => map
            .remove("chapters")
            .or_else(|| map.remove("list"))
            .unwrap_or(Value::Array(Vec::new())),
        _ => Value::Array(Vec::new()),
    };
    let mut chapters: Vec<Chapter> = serde_json::from_value(list).map_err(Error::from)?;
    for (index, chapter) in chapters.iter_mut().enumerate() {
        chapter.index = index as i32;
    }
    Ok(chapters)
}
