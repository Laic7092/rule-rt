//! Lenient JSON parsing for legacy source fields.
//!
//! Upstream Legado parses source JSON with a lenient Gson reader, so exported
//! sources sometimes contain single-quoted strings, unquoted object keys,
//! comments, or trailing commas. Standard JSON is attempted first; these
//! extensions are only applied as a fallback.

use serde_json::Value;

pub(crate) fn parse_lenient_json(input: &str) -> serde_json::Result<Value> {
    if let Ok(value) = serde_json::from_str(input) {
        return Ok(value);
    }
    let normalized = normalize(input);
    serde_json::from_str(&normalized)
}

fn normalize(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len() + 16);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '"' => {
                out.push('"');
                i += 1;
                copy_double_quoted(&chars, &mut i, &mut out);
            }
            '\'' => {
                out.push('"');
                i += 1;
                copy_single_quoted(&chars, &mut i, &mut out);
            }
            '/' if i + 1 < chars.len() && chars[i + 1] == '/' => {
                i += 2;
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '/' if i + 1 < chars.len() && chars[i + 1] == '*' => {
                i += 2;
                while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                    i += 1;
                }
                i = (i + 2).min(chars.len());
            }
            ',' => {
                let mut j = i + 1;
                while j < chars.len() && chars[j].is_whitespace() {
                    j += 1;
                }
                if j < chars.len() && (chars[j] == ']' || chars[j] == '}') {
                    i += 1;
                } else {
                    out.push(',');
                    i += 1;
                }
            }
            c if is_ident_start(c) => {
                let start = i;
                while i < chars.len() && is_ident_continue(chars[i]) {
                    i += 1;
                }
                let token: String = chars[start..i].iter().collect();
                let mut j = i;
                while j < chars.len() && chars[j].is_whitespace() {
                    j += 1;
                }
                if j < chars.len() && chars[j] == ':' {
                    out.push('"');
                    out.push_str(&token);
                    out.push('"');
                } else {
                    out.push_str(&token);
                }
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

fn copy_double_quoted(chars: &[char], i: &mut usize, out: &mut String) {
    while *i < chars.len() {
        let c = chars[*i];
        out.push(c);
        *i += 1;
        if c == '\\' && *i < chars.len() {
            out.push(chars[*i]);
            *i += 1;
        } else if c == '"' {
            break;
        }
    }
}

fn copy_single_quoted(chars: &[char], i: &mut usize, out: &mut String) {
    while *i < chars.len() {
        let c = chars[*i];
        *i += 1;
        if c == '\\' && *i < chars.len() {
            let escaped = chars[*i];
            *i += 1;
            match escaped {
                '\'' => out.push('\''),
                '"' => out.push_str("\\\""),
                other => {
                    out.push('\\');
                    out.push(other);
                }
            }
        } else if c == '\'' {
            out.push('"');
            break;
        } else if c == '"' {
            out.push_str("\\\"");
        } else {
            out.push(c);
        }
    }
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || c == '$'
}

fn is_ident_continue(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$'
}
