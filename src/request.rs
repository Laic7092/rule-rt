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
                spec.method = Some(
                    match method.trim().to_ascii_uppercase().as_str() {
                        "POST" => "POST",
                        "HEAD" => "HEAD",
                        _ => "GET",
                    }
                    .to_string(),
                );
            }
        }
        if let Some(value) = map.get("charset") {
            spec.charset = non_empty_string(value);
        }
        if let Some(value) = map.get("headers") {
            parse_headers(value, &mut spec.headers);
        }
        if let Some(value) = map.get("body") {
            spec.body = parse_body_option(value);
        }
        if let Some(value) = map.get("retry") {
            spec.retry = parse_retry_option(value);
        }
        if let Some(value) = map.get("timeout") {
            spec.timeout_ms = parse_timeout_option(value);
        }
        if let Some(value) = map.get("bodyJs") {
            spec.body_js = non_empty_string(value);
        }
        if let Some(value) = map.get("followRedirects") {
            spec.follow_redirects = parse_boolean_option(value);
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
            spec.web_view_delay_time = parse_delay_option(value);
        }
        if let Some(value) = map.get("webView") {
            spec.web_view = match value {
                Value::Null => false,
                Value::Bool(flag) => *flag,
                Value::String(text) => !(text.is_empty() || text == "false"),
                _ => true,
            };
        }
        spec
    }
}

fn parse_body_option(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) if text.trim().is_empty() => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

fn parse_retry_option(value: &Value) -> Option<u32> {
    let parsed = match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().filter(|v| v.is_finite()).map(|v| v as i64)),
        Value::String(text) if !text.is_empty() => text.trim().parse::<i64>().ok(),
        _ => None,
    }?;
    Some(parsed.max(0).min(i32::MAX as i64) as u32)
}

fn parse_timeout_option(value: &Value) -> Option<u64> {
    let millis = match value {
        Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                Some(value)
            } else if let Some(value) = number.as_u64() {
                (value <= i64::MAX as u64).then_some(value as i64)
            } else {
                number.as_f64().and_then(|value| {
                    (value.is_finite()
                        && value.fract() == 0.0
                        && value >= i64::MIN as f64
                        && value <= i64::MAX as f64)
                        .then_some(value as i64)
                })
            }
        }
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }?;
    (1..=i32::MAX as i64)
        .contains(&millis)
        .then_some(millis as u64)
}

fn parse_boolean_option(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(flag) => Some(*flag),
        Value::Number(number) => {
            let value = number.as_f64()?;
            if value == 0.0 {
                Some(false)
            } else if value == 1.0 {
                Some(true)
            } else {
                None
            }
        }
        Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn parse_delay_option(value: &Value) -> Option<u64> {
    let parsed = match value {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }?;
    Some(parsed.max(0) as u64)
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
            if let Ok(value) = crate::json_lenient::parse_lenient_json(&raw[cursor..]) {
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
            if let Ok(Value::Object(map)) = crate::json_lenient::parse_lenient_json(raw) {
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

/// Upstream AnalyzeUrl resolves JS `baseUrl` to `NetworkUtils.getBaseUrl(url)`
/// (scheme + authority) before evaluating URL-option scripts and bodyJs.
pub fn base_origin_string(url: &str) -> String {
    match url::Url::parse(url.trim()) {
        Ok(parsed) => match parsed.origin().ascii_serialization().as_str() {
            "null" => url.trim().to_string(),
            origin => origin.to_string(),
        },
        Err(_) => url.trim().to_string(),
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
    if query.is_empty() {
        return String::new();
    }
    let charset_label = charset.map(str::trim).filter(|label| !label.is_empty());
    if charset_label.is_some_and(|label| label.eq_ignore_ascii_case("escape")) {
        return encode_query_escape_mode(query);
    }
    if !query_needs_encoding(query) {
        return query.to_string();
    }
    let encoding = charset_label
        .and_then(|label| encoding_rs::Encoding::for_label(label.as_bytes()))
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
                push_percent_upper(&mut out, *byte);
            }
        }
        idx += ch.len_utf8();
    }
    out
}

fn encode_query_escape_mode(query: &str) -> String {
    let len = query.len();
    let mut out = String::new();
    let mut pos = 0usize;
    while pos <= len {
        if !out.is_empty() {
            out.push('&');
        }
        let amp = query[pos..]
            .find('&')
            .map(|offset| pos + offset)
            .unwrap_or(len);
        let eq = query[pos..]
            .find('=')
            .map(|offset| pos + offset)
            .filter(|eq| *eq <= amp);
        let key = match eq {
            Some(eq) => &query[pos..eq],
            None => &query[pos..amp],
        };
        out.push_str(&escape_js_component(key));
        if let Some(eq) = eq {
            out.push('=');
            out.push_str(&escape_js_component(&query[eq + 1..amp]));
        }
        pos = amp + 1;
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

fn push_percent_upper(out: &mut String, byte: u8) {
    out.push('%');
    out.push(hex_upper(byte >> 4));
    out.push(hex_upper(byte & 0x0f));
}

/// Mirrors `EncoderUtils.escape` (JavaScript-style escape) used by Legado
/// when a URL option's charset is `escape`.
fn escape_js_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for unit in input.encode_utf16() {
        let code = unit as u32;
        if (0x30..=0x39).contains(&code)
            || (0x41..=0x5A).contains(&code)
            || (0x61..=0x7A).contains(&code)
        {
            out.push(char::from_u32(code).unwrap_or('?'));
        } else if code < 16 {
            out.push_str("%0");
            out.push_str(&format!("{code:x}"));
        } else if code < 256 {
            out.push('%');
            out.push_str(&format!("{code:x}"));
        } else {
            out.push_str("%u");
            out.push_str(&format!("{code:x}"));
        }
    }
    out
}

fn set_header(headers: &mut HashMap<String, String>, name: &str, value: &str) {
    let existing: Vec<String> = headers
        .keys()
        .filter(|key| key.eq_ignore_ascii_case(name))
        .cloned()
        .collect();
    for key in existing {
        headers.remove(&key);
    }
    headers.insert(name.to_string(), value.to_string());
}

fn is_json_or_xml_body(text: &str) -> bool {
    let trimmed = text.trim();
    (trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']'))
        || (trimmed.starts_with('<') && trimmed.ends_with('>'))
}

/// Mirrors Legado's POST body preparation: form bodies are encoded when no
/// explicit Content-Type is supplied, JSON/XML bodies default to JSON media
/// type, and non-POST requests drop the body.
pub fn encode_form_body_for_charset(
    method: &str,
    body: Option<&str>,
    headers: &mut HashMap<String, String>,
    charset: Option<&str>,
) -> Option<String> {
    if !method.eq_ignore_ascii_case("POST") {
        return None;
    }
    let existing_content_type = header_lookup(headers, "content-type")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());

    let Some(body) = body else {
        set_header(headers, "Content-Type", "application/x-www-form-urlencoded");
        return Some(String::new());
    };

    if !is_json_or_xml_body(body) && existing_content_type.is_none() {
        set_header(headers, "Content-Type", "application/x-www-form-urlencoded");
        return Some(encode_form_pairs(body, charset));
    }
    if let Some(content_type) = existing_content_type {
        // Upstream leaves the body untouched when an explicit media type is set.
        let _ = content_type;
        return Some(body.to_string());
    }
    if body.trim().is_empty() {
        set_header(headers, "Content-Type", "application/x-www-form-urlencoded");
        return Some(String::new());
    }
    set_header(headers, "Content-Type", "application/json; charset=UTF-8");
    Some(body.to_string())
}

pub fn header_lookup<'a>(headers: &'a HashMap<String, String>, needle: &str) -> Option<&'a String> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(needle))
        .map(|(_, value)| value)
}

#[derive(Clone, Copy)]
enum FormEncodeMode {
    CheckAndEncode(&'static encoding_rs::Encoding),
    AlwaysEncode(&'static encoding_rs::Encoding),
    Escape,
}

pub fn encode_form_pairs(raw: &str, charset: Option<&str>) -> String {
    let charset_label = charset.map(str::trim).unwrap_or("");
    let mode = if charset_label.is_empty() {
        FormEncodeMode::CheckAndEncode(encoding_rs::UTF_8)
    } else if charset_label.eq_ignore_ascii_case("escape") {
        FormEncodeMode::Escape
    } else {
        FormEncodeMode::AlwaysEncode(
            encoding_rs::Encoding::for_label(charset_label.as_bytes())
                .unwrap_or(encoding_rs::UTF_8),
        )
    };
    raw.split('&')
        .map(|pair| {
            let (key, value) = match pair.split_once('=') {
                Some((key, value)) => (key, Some(value)),
                None => (pair, None),
            };
            match value {
                Some(value) => format!(
                    "{}={}",
                    form_encode_component(key, mode),
                    form_encode_component(value, mode)
                ),
                None => form_encode_component(key, mode),
            }
        })
        .collect::<Vec<_>>()
        .join("&")
}

fn form_component_already_encoded(input: &str) -> bool {
    let bytes = input.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        let byte = bytes[idx];
        if byte == b'%' && idx + 2 < bytes.len() && is_hex(bytes[idx + 1]) && is_hex(bytes[idx + 2])
        {
            idx += 3;
            continue;
        }
        if byte.is_ascii_alphanumeric() || matches!(byte, b'*' | b'-' | b'.' | b'_') {
            idx += 1;
            continue;
        }
        return false;
    }
    true
}

fn form_encode_component(input: &str, mode: FormEncodeMode) -> String {
    match mode {
        FormEncodeMode::CheckAndEncode(_) if form_component_already_encoded(input) => {
            return input.to_string();
        }
        FormEncodeMode::Escape => return escape_js_component(input),
        FormEncodeMode::CheckAndEncode(encoding) | FormEncodeMode::AlwaysEncode(encoding) => {
            return urlencoder_encode(input, encoding);
        }
    }
}

fn urlencoder_encode(input: &str, encoding: &'static encoding_rs::Encoding) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '*' | '-' | '.' | '_') {
            out.push(ch);
        } else if ch == ' ' {
            out.push('+');
        } else {
            let mut scratch = [0u8; 4];
            let text = ch.encode_utf8(&mut scratch);
            let (cow, _, _) = encoding.encode(text);
            for byte in cow.iter() {
                push_percent_upper(&mut out, *byte);
            }
        }
    }
    out
}
