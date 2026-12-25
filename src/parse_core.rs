//! Pure HTML parsing helpers shared by the DOM layer.
//!
//! These functions only transform strings and contain no I/O, global state, or
//! scraper document ownership. They keep legacy Jsoup compatibility semantics
//! (self-closing non-void tags, whitespace normalization, HTML escaping) in one
//! deterministic place.

use std::borrow::Cow;

fn find_tag_end(input: &str, start: usize) -> Option<usize> {
    let bytes = input.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = start;
    while i < bytes.len() {
        let byte = bytes[i];
        if let Some(active) = quote {
            if byte == active {
                quote = None;
            }
        } else if byte == b'"' || byte == b'\'' {
            quote = Some(byte);
        } else if byte == b'>' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn find_ascii_case_insensitive(haystack: &str, start: usize, needle: &str) -> Option<usize> {
    let haystack_bytes = haystack.as_bytes();
    let needle_bytes = needle.as_bytes();
    if needle_bytes.is_empty() || start >= haystack_bytes.len() {
        return None;
    }
    let mut i = start;
    while i + needle_bytes.len() <= haystack_bytes.len() {
        if haystack_bytes[i..i + needle_bytes.len()].eq_ignore_ascii_case(needle_bytes) {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Jsoup accepts XML-style self-closing syntax on ordinary HTML elements.
/// html5ever ignores the slash on non-void tags, so expand those tags before
/// parsing to preserve Jsoup's direct-text and sibling semantics.
pub(crate) fn preprocess_legacy_self_closing(input: &str) -> Cow<'_, str> {
    const VOID: &[&str] = &[
        "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param",
        "source", "track", "wbr",
    ];
    if !input.contains("/>") {
        return Cow::Borrowed(input);
    }
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len() + 64);
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"<!--") {
            let end = input[i + 4..]
                .find("-->")
                .map(|offset| i + 4 + offset + 3)
                .unwrap_or(bytes.len());
            out.push_str(&input[i..end]);
            i = end;
            continue;
        }
        if bytes[i] != b'<' {
            let ch = input[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        let next = bytes.get(i + 1).copied();
        if matches!(next, Some(b'!') | Some(b'?') | Some(b'/')) {
            let Some(end) = find_tag_end(input, i + 1) else {
                out.push_str(&input[i..]);
                break;
            };
            out.push_str(&input[i..=end]);
            i = end + 1;
            continue;
        }
        let Some(first) = next else {
            out.push('<');
            i += 1;
            continue;
        };
        if !(first.is_ascii_alphabetic() || first == b'_' || first == b':') {
            out.push('<');
            i += 1;
            continue;
        }
        let Some(tag_end) = find_tag_end(input, i + 1) else {
            out.push_str(&input[i..]);
            break;
        };
        let name_end = input[i + 1..=tag_end]
            .bytes()
            .position(|b| b.is_ascii_whitespace() || b == b'/' || b == b'>')
            .map(|offset| i + 1 + offset)
            .unwrap_or(tag_end);
        let tag_name = &input[i + 1..name_end];
        let lower_name = tag_name.to_ascii_lowercase();
        let before_end = &input[i..tag_end];
        let self_closing = before_end.trim_end().ends_with('/');
        if self_closing && !VOID.contains(&lower_name.as_str()) {
            let slash = input[i..tag_end]
                .rfind('/')
                .map(|offset| i + offset)
                .unwrap_or(tag_end);
            out.push_str(input[i..slash].trim_end());
            out.push('>');
            out.push_str("</");
            out.push_str(tag_name);
            out.push('>');
            i = tag_end + 1;
            continue;
        }
        out.push_str(&input[i..=tag_end]);
        i = tag_end + 1;
        if lower_name == "script" || lower_name == "style" {
            let closing = format!("</{lower_name}");
            if let Some(pos) = find_ascii_case_insensitive(input, i, &closing) {
                out.push_str(&input[i..pos]);
                i = pos;
            }
        }
    }
    Cow::Owned(out)
}

pub(crate) fn is_jsoup_block(name: &str) -> bool {
    matches!(
        name,
        "html"
            | "head"
            | "body"
            | "frameset"
            | "script"
            | "noscript"
            | "style"
            | "meta"
            | "link"
            | "title"
            | "frame"
            | "noframes"
            | "section"
            | "nav"
            | "aside"
            | "hgroup"
            | "header"
            | "footer"
            | "p"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "ul"
            | "ol"
            | "pre"
            | "div"
            | "blockquote"
            | "hr"
            | "address"
            | "figure"
            | "figcaption"
            | "form"
            | "fieldset"
            | "ins"
            | "del"
            | "dl"
            | "dt"
            | "dd"
            | "li"
            | "table"
            | "caption"
            | "th"
            | "td"
            | "article"
            | "main"
            | "details"
            | "template"
            | "canvas"
            | "video"
            | "audio"
    )
}

pub(crate) fn is_jsoup_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\x0C' | '\r' | '\u{00A0}')
}

pub(crate) fn last_char_is_whitespace(text: &str) -> bool {
    text.chars().last().is_some_and(is_jsoup_whitespace)
}

pub(crate) fn append_normalised_whitespace(out: &mut String, text: &str) {
    for ch in text.chars() {
        if is_jsoup_whitespace(ch) {
            if !out.is_empty() && !last_char_is_whitespace(out) {
                out.push(' ');
            }
        } else {
            out.push(ch);
        }
    }
}

pub(crate) fn normalise_jsoup_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_whitespace = false;
    for ch in text.chars() {
        if is_jsoup_whitespace(ch) {
            if !in_whitespace {
                out.push(' ');
                in_whitespace = true;
            }
        } else {
            out.push(ch);
            in_whitespace = false;
        }
    }
    out
}

pub(crate) fn escape_html_text(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\u{00A0}' => out.push_str("&nbsp;"),
            _ => out.push(ch),
        }
    }
}

pub(crate) fn escape_html_attr(value: &str, out: &mut String) {
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\u{00A0}' => out.push_str("&nbsp;"),
            _ => out.push(ch),
        }
    }
}

pub(crate) fn is_void_element(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

pub(crate) fn should_collapse_attribute(key: &str, value: &str) -> bool {
    const BOOLEAN_ATTRIBUTES: &[&str] = &[
        "allowfullscreen",
        "async",
        "autofocus",
        "checked",
        "compact",
        "declare",
        "default",
        "defer",
        "disabled",
        "formnovalidate",
        "hidden",
        "inert",
        "ismap",
        "itemscope",
        "multiple",
        "muted",
        "nohref",
        "noresize",
        "noshade",
        "novalidate",
        "nowrap",
        "open",
        "readonly",
        "required",
        "reversed",
        "seamless",
        "selected",
        "sortable",
        "truespeed",
        "typemustmatch",
    ];
    BOOLEAN_ATTRIBUTES.contains(&key.to_ascii_lowercase().as_str())
        && (value.is_empty() || value.eq_ignore_ascii_case(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_self_closing_non_void_tags_are_expanded() {
        let input = r#"<div>当前<a href="/x">链接<a/>正文</div>"#;
        assert_eq!(
            preprocess_legacy_self_closing(input),
            r#"<div>当前<a href="/x">链接<a></a>正文</div>"#
        );
    }

    #[test]
    fn void_tags_and_unicode_are_preserved() {
        let input = r#"<p>中文<br/><img src="a"/><span>ok</span></p>"#;
        assert_eq!(preprocess_legacy_self_closing(input).as_ref(), input);
    }

    #[test]
    fn quoted_greater_than_and_comments_do_not_break_preprocessing() {
        let input = r#"<!-- <a/> --><div title="a > b"><a/></div>"#;
        assert_eq!(
            preprocess_legacy_self_closing(input),
            r#"<!-- <a/> --><div title="a > b"><a></a></div>"#
        );
    }

    #[test]
    fn script_and_style_contents_are_not_rewritten() {
        let input = r#"<script>var x = "<a/>";</script><style>.x{content:"<b/>"}</style><p>x</p>"#;
        assert_eq!(preprocess_legacy_self_closing(input).as_ref(), input);

        let with_closing = r#"<script>var x = "<a/>";</script><a/>"#;
        assert_eq!(
            preprocess_legacy_self_closing(with_closing),
            r#"<script>var x = "<a/>";</script><a></a>"#
        );
    }

    #[test]
    fn unterminated_or_partial_tags_fall_back_without_panicking() {
        for input in ["<", "<a", "<a href=\">", "<!--", "plain < 1 text"] {
            let _ = preprocess_legacy_self_closing(input);
        }
        assert_eq!(
            preprocess_legacy_self_closing("<a href=\">\">x</a>"),
            "<a href=\">\">x</a>"
        );
    }

    #[test]
    fn whitespace_normalisation_matches_jsoup_rules() {
        assert_eq!(normalise_jsoup_whitespace(" a \t\n b\u{00A0}c "), " a b c ");
        let mut out = String::from("A");
        append_normalised_whitespace(&mut out, " \n\t B  ");
        assert_eq!(out, "A B ");
        assert!(last_char_is_whitespace("a "));
        assert!(!last_char_is_whitespace("a"));
    }

    #[test]
    fn escaping_and_boolean_attributes_are_deterministic() {
        let mut text = String::new();
        escape_html_text("<a & b>\u{00A0}", &mut text);
        assert_eq!(text, "&lt;a &amp; b&gt;&nbsp;");

        let mut attr = String::new();
        escape_html_attr("a\"b&c<d>\u{00A0}", &mut attr);
        assert_eq!(attr, "a&quot;b&amp;c<d>&nbsp;");

        assert!(should_collapse_attribute("checked", ""));
        assert!(should_collapse_attribute("CHECKED", "checked"));
        assert!(!should_collapse_attribute("checked", "false"));
        assert!(!should_collapse_attribute("class", "checked"));
    }

    #[test]
    fn void_element_list_is_exact() {
        for name in ["br", "img", "meta", "input"] {
            assert!(is_void_element(name));
        }
        for name in ["div", "span", "a", "script"] {
            assert!(!is_void_element(name));
        }
        assert!(is_jsoup_block("p"));
        assert!(!is_jsoup_block("span"));
    }

    fn next_rand(state: &mut u64) -> u32 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        (*state >> 16) as u32
    }

    #[test]
    fn property_arbitrary_markup_never_panics_and_is_deterministic() {
        const ALPHABET: &[char] = &[
            '<', '>', '/', '!', '-', '?', '=', '\'', '"', ' ', '\n', '\t', 'a', 'A', 'p', '1', '&',
            ';', '中', '\u{00A0}', '\u{FEFF}', ':', '_', '.',
        ];
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        for _ in 0..1500 {
            let len = (next_rand(&mut seed) % 160) as usize;
            let mut input = String::new();
            for _ in 0..len {
                let index = next_rand(&mut seed) as usize % ALPHABET.len();
                input.push(ALPHABET[index]);
            }
            let first = preprocess_legacy_self_closing(&input).into_owned();
            let second = preprocess_legacy_self_closing(&input).into_owned();
            assert_eq!(first, second);
            let again = preprocess_legacy_self_closing(&first).into_owned();
            assert_eq!(
                first, again,
                "preprocessor should be idempotent for {input:?}"
            );

            let mut escaped = String::new();
            escape_html_text(&input, &mut escaped);
            assert!(!escaped.contains('<'));
            assert!(!escaped.contains('>'));
            let mut escaped_attr = String::new();
            escape_html_attr(&input, &mut escaped_attr);
            assert!(!escaped_attr.contains('"'));
        }
    }
}
