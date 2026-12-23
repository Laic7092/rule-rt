use std::collections::HashMap;

use serde_json::Value;

/// Parsed Legado URL with optional trailing `,{...}` request options.
#[derive(Debug, Clone, Default)]
pub struct UrlSpec {
    pub url: String,
    pub method: Option<String>,
    pub charset: Option<String>,
    pub headers: HashMap<String, String>,
    pub body: Option<String>,
    pub retry: Option<u32>,
    pub timeout_ms: Option<u64>,
    pub body_js: Option<String>,
    pub follow_redirects: Option<bool>,
    pub web_view: bool,
    pub web_js: Option<String>,
    pub web_view_delay_time: Option<u64>,
    pub response_type: Option<String>,
    pub js: Option<String>,
}

impl UrlSpec {
    pub fn parse(raw: &str) -> Self {
        let (url, options) = split_url_options(raw.trim());
        let mut spec = Self {
            url: url.to_string(),
            ..Self::default()
        };
        let Some(Value::Object(map)) = options else {
            return spec;
        };
        if let Some(value) = map.get("method") {
            if let Some(method) = non_empty_string(value) {
                spec.method = Some(method.to_ascii_uppercase());
            }
        }
        if let Some(value) = map.get("charset") {
            spec.charset = non_empty_string(value);
        }
        if let Some(value) = map.get("headers") {
            parse_headers(value, &mut spec.headers);
        }
        if let Some(value) = map.get("body") {
            if !value.is_null() {
                spec.body = Some(match value {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                });
            }
        }
        if let Some(value) = map.get("retry") {
            spec.retry = value
                .as_u64()
                .map(|v| v as u32)
                .or_else(|| value.as_str().and_then(|v| v.trim().parse().ok()));
        }
        if let Some(value) = map.get("timeout") {
            spec.timeout_ms = value
                .as_u64()
                .or_else(|| value.as_str().and_then(|v| v.trim().parse().ok()));
        }
        if let Some(value) = map.get("bodyJs") {
            spec.body_js = non_empty_string(value);
        }
        if let Some(value) = map.get("followRedirects") {
            spec.follow_redirects = match value {
                Value::Bool(flag) => Some(*flag),
                Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
                    "false" | "0" | "no" => Some(false),
                    "true" | "1" | "yes" => Some(true),
                    _ => None,
                },
                Value::Number(num) => Some(num.as_i64().unwrap_or(0) != 0),
                _ => None,
            };
        }
        if let Some(value) = map.get("type") {
            spec.response_type = non_empty_string(value);
        }
        if let Some(value) = map.get("js") {
            spec.js = non_empty_string(value);
        }
        if let Some(value) = map.get("webJs") {
            spec.web_js = non_empty_string(value);
        }
        if let Some(value) = map.get("webViewDelayTime") {
            spec.web_view_delay_time = value
                .as_u64()
                .or_else(|| value.as_str().and_then(|v| v.trim().parse().ok()));
        }
        if let Some(value) = map.get("webView") {
            spec.web_view = match value {
                Value::Bool(flag) => *flag,
                Value::String(text) => !matches!(
                    text.trim().to_ascii_lowercase().as_str(),
                    "" | "false" | "0" | "no"
                ),
                Value::Number(num) => num.as_i64().unwrap_or(0) != 0,
                _ => false,
            };
        }
        spec
    }
}

pub(crate) fn split_url_options(raw: &str) -> (&str, Option<Value>) {
    let mut search = 0usize;
    while let Some(rel) = raw[search..].find(',') {
        let idx = search + rel;
        let mut cursor = idx + 1;
        while cursor < raw.len() && raw.as_bytes()[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if raw[cursor..].starts_with('{') {
            if let Ok(value) = serde_json::from_str::<Value>(&raw[cursor..]) {
                if value.is_object() {
                    return (raw[..idx].trim_end(), Some(value));
                }
            }
        }
        search = idx + 1;
    }
    (raw, None)
}

fn non_empty_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.trim().is_empty() => Some(text.trim().to_string()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn parse_headers(value: &Value, out: &mut HashMap<String, String>) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                if !value.is_null() {
                    out.insert(key.clone(), header_value_to_string(value));
                }
            }
        }
        Value::String(raw) => {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw) {
                for (key, value) in map {
                    if !value.is_null() {
                        out.insert(key, header_value_to_string(&value));
                    }
                }
            }
        }
        _ => {}
    }
}

fn header_value_to_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Encode the query part of a URL when it contains unescaped non-ASCII/spaces.
/// Mirrors Legado `AnalyzeUrl.analyzeQuery` using the charset option.
pub fn encode_url_query(url: &str, charset: Option<&str>) -> String {
    let (before_fragment, fragment) = match url.split_once('#') {
        Some((before, fragment)) => (before, Some(fragment)),
        None => (url, None),
    };
    let Some((base, query)) = before_fragment.split_once('?') else {
        return url.to_string();
    };
    let encoded = encode_query(query, charset);
    let mut out = format!("{base}?{encoded}");
    if let Some(fragment) = fragment {
        out.push('#');
        out.push_str(fragment);
    }
    out
}

pub fn encode_query(query: &str, charset: Option<&str>) -> String {
    if query.is_empty() || !query_needs_encoding(query) {
        return query.to_string();
    }
    let encoding = charset
        .and_then(|label| encoding_rs::Encoding::for_label(label.trim().as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    let mut out = String::with_capacity(query.len());
    let bytes = query.as_bytes();
    let mut idx = 0usize;
    while idx < query.len() {
        let ch = query[idx..].chars().next().unwrap();
        if ch == '%' && idx + 2 < query.len() && is_hex(bytes[idx + 1]) && is_hex(bytes[idx + 2]) {
            out.push('%');
            out.push(bytes[idx + 1] as char);
            out.push(bytes[idx + 2] as char);
            idx += 3;
            continue;
        }
        if ch.is_ascii() && query_safe(ch) {
            out.push(ch);
        } else {
            let mut scratch = [0u8; 4];
            let text = ch.encode_utf8(&mut scratch);
            let (cow, _, _) = encoding.encode(text);
            for byte in cow.iter() {
                out.push('%');
                out.push(hex_upper(byte >> 4));
                out.push(hex_upper(byte & 0x0f));
            }
        }
        idx += ch.len_utf8();
    }
    out
}

fn query_needs_encoding(query: &str) -> bool {
    let bytes = query.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        let byte = bytes[idx];
        if byte == b'%' && idx + 2 < bytes.len() && is_hex(bytes[idx + 1]) && is_hex(bytes[idx + 2])
        {
            idx += 3;
            continue;
        }
        if byte < 0x80 && query_safe(byte as char) {
            idx += 1;
            continue;
        }
        return true;
    }
    false
}

fn query_safe(ch: char) -> bool {
    ch.is_ascii_alphanumeric()
        || matches!(
            ch,
            '!' | '$'
                | '&'
                | '('
                | ')'
                | '*'
                | '+'
                | ','
                | '-'
                | '.'
                | '/'
                | ':'
                | ';'
                | '='
                | '?'
                | '@'
                | '['
                | '\\'
                | ']'
                | '^'
                | '_'
                | '`'
                | '{'
                | '|'
                | '}'
                | '~'
        )
}

fn is_hex(byte: u8) -> bool {
    byte.is_ascii_hexdigit()
}

fn hex_upper(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        _ => (b'A' + (nibble - 10)) as char,
    }
}

/// Upstream encodes non-JSON/XML form bodies when no Content-Type is supplied.
pub fn encode_form_body_for_charset(
    method: &str,
    body: Option<&str>,
    headers: &mut HashMap<String, String>,
    charset: Option<&str>,
) -> Option<String> {
    let body = body?;
    if !method.eq_ignore_ascii_case("POST") {
        return Some(body.to_string());
    }
    if header_lookup(headers, "content-type").is_some()
        || body.trim_start().starts_with('{')
        || body.trim_start().starts_with('[')
        || body.trim_start().starts_with("<?xml")
    {
        return Some(body.to_string());
    }
    if !body.contains('=') {
        return Some(body.to_string());
    }
    headers
        .entry("Content-Type".to_string())
        .or_insert_with(|| "application/x-www-form-urlencoded".to_string());
    Some(encode_form_pairs(body, charset))
}

pub fn header_lookup<'a>(headers: &'a HashMap<String, String>, needle: &str) -> Option<&'a String> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(needle))
        .map(|(_, value)| value)
}

pub fn encode_form_pairs(raw: &str, charset: Option<&str>) -> String {
    let encoding = charset
        .and_then(|label| encoding_rs::Encoding::for_label(label.trim().as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    raw.split('&')
        .map(|pair| {
            let (key, value) = match pair.split_once('=') {
                Some((key, value)) => (key, Some(value)),
                None => (pair, None),
            };
            match value {
                Some(value) => format!(
                    "{}={}",
                    form_encode_component(key, encoding),
                    form_encode_component(value, encoding)
                ),
                None => form_encode_component(key, encoding),
            }
        })
        .collect::<Vec<_>>()
        .join("&")
}

fn form_encode_component(input: &str, encoding: &'static encoding_rs::Encoding) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut idx = 0usize;
    while idx < input.len() {
        let ch = input[idx..].chars().next().unwrap();
        if ch == '%' && idx + 2 < bytes.len() && is_hex(bytes[idx + 1]) && is_hex(bytes[idx + 2]) {
            out.push('%');
            out.push(bytes[idx + 1] as char);
            out.push(bytes[idx + 2] as char);
            idx += 3;
            continue;
        }
        if ch.is_ascii_alphanumeric() || matches!(ch, '*' | '-' | '.' | '_') {
            out.push(ch);
        } else if ch == ' ' {
            out.push('+');
        } else {
            let mut scratch = [0u8; 4];
            let text = ch.encode_utf8(&mut scratch);
            let (cow, _, _) = encoding.encode(text);
            for byte in cow.iter() {
                push_percent(&mut out, *byte);
            }
        }
        idx += ch.len_utf8();
    }
    out
}

fn push_percent(out: &mut String, byte: u8) {
    out.push('%');
    out.push(hex_upper(byte >> 4));
    out.push(hex_upper(byte & 0x0f));
}
