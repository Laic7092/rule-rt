//! Shared pipeline adapters used by book, RSS, review, and JS rule paths.
//!
//! Pure body/item conversions live here so the orchestration modules do not
//! duplicate representations and so nested JS content evaluation uses the same
//! text semantics as the top-level pipelines.

use std::borrow::Cow;

use url::Url;

use crate::dom::{Item, ParsedBody};
use crate::spec::{MediaKind, MediaResource};

pub(crate) fn body_root_item(body: &ParsedBody) -> Item<'_> {
    match body {
        ParsedBody::Html(doc) => Item::Element(doc.root_element()),
        ParsedBody::Shared(doc) => Item::Node {
            doc: doc.clone(),
            node: doc.root_id(),
        },
        ParsedBody::Json(value) => Item::Json(value),
        ParsedBody::Text(text) => Item::Text(Cow::Borrowed(text.as_str())),
    }
}

pub(crate) fn item_to_body(item: &Item<'_>) -> ParsedBody {
    match item {
        Item::Element(element) => ParsedBody::parse(&crate::dom::outer_html(element)),
        Item::Node { doc, node } => match crate::dom::node_outer_html(doc, *node) {
            Some(html) => ParsedBody::parse_shared(&html),
            None => ParsedBody::Shared(doc.clone()),
        },
        Item::Json(value) => ParsedBody::Json((*value).clone()),
        Item::OwnedJson(value) => ParsedBody::Json(value.clone()),
        Item::Markup(markup) | Item::Text(markup) => ParsedBody::parse_shared(markup),
    }
}

pub(crate) fn item_to_text(item: &Item<'_>) -> Option<String> {
    match item {
        Item::Element(element) => Some(crate::dom::element_text(element)),
        Item::Node { doc, node } => {
            doc.with_node(*node, |element| crate::dom::element_text(&element))
        }
        Item::Markup(markup) | Item::Text(markup) => Some(markup.to_string()),
        Item::Json(value) => Some(value.to_string()),
        Item::OwnedJson(value) => Some(value.to_string()),
    }
    .filter(|value| !value.trim().is_empty())
}

pub(crate) fn extract_media_resources(
    text: &str,
    kind: MediaKind,
    base: &Url,
    http: &crate::http::HttpSession,
    referer: &str,
    title: Option<String>,
) -> Vec<MediaResource> {
    let mut urls = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let doc = crate::dom::parse_fragment(text);
    let attr_names: &[&str] = match kind {
        MediaKind::Image => &[
            "src",
            "data-src",
            "data-original",
            "data-url",
            "data-lazy-src",
        ],
        MediaKind::Audio | MediaKind::Video => &["src", "href", "data-src", "data-url"],
        _ => &[],
    };
    let tag_attrs: &[(&str, bool)] = match kind {
        MediaKind::Image => &[("img", true), ("source", true)],
        MediaKind::Audio => &[("audio", true), ("source", true), ("a", false)],
        MediaKind::Video => &[("video", true), ("source", true), ("a", false)],
        _ => &[],
    };
    if !attr_names.is_empty() {
        for (selector, trusted_attr) in tag_attrs {
            let Ok(selector) = scraper::Selector::parse(selector) else {
                continue;
            };
            for element in doc.select(&selector) {
                for attr in attr_names {
                    if let Some(value) = element.value().attr(attr) {
                        if media_url_allowed(value, kind, *trusted_attr) {
                            push_media_url(&mut urls, &mut seen, base, value);
                        }
                    }
                }
            }
        }
    }
    if urls.is_empty() {
        // URL extraction from plain text/JSON and fallback for direct URL rules.
        let mut idx = 0usize;
        while let Some(rel) = text[idx..].find("http") {
            let start = idx + rel;
            if text[start..].starts_with("http://") || text[start..].starts_with("https://") {
                let end = text[start..]
                    .find(|ch: char| {
                        ch.is_whitespace() || matches!(ch, '"' | '\'' | '<' | '>' | ')' | ']')
                    })
                    .map(|offset| start + offset)
                    .unwrap_or(text.len());
                push_media_url(&mut urls, &mut seen, base, &text[start..end]);
                idx = end.max(start + 4);
            } else {
                idx = start + 4;
            }
        }
        for line in text.lines() {
            let line = line
                .trim()
                .trim_matches(|ch| matches!(ch, '"' | '\'' | ',' | ']' | '['));
            if looks_like_media_url(line, kind) && !line.chars().any(char::is_whitespace) {
                push_media_url(&mut urls, &mut seen, base, line);
            }
        }
    }
    urls.into_iter()
        .map(|url| MediaResource {
            headers: http.request_headers_for(&url),
            referer: (!referer.trim().is_empty()).then(|| referer.to_string()),
            url,
            kind,
            title: title.clone(),
            mime_type: None,
        })
        .collect()
}

fn push_media_url(
    urls: &mut Vec<String>,
    seen: &mut std::collections::HashSet<String>,
    base: &Url,
    raw: &str,
) {
    if let Some(resolved) = normalize_media_url(base, raw) {
        if seen.insert(resolved.clone()) {
            urls.push(resolved);
        }
    }
}

fn normalize_media_url(base: &Url, raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.starts_with("javascript:") {
        return None;
    }
    if Url::parse(raw).is_ok() || raw.starts_with("data:") {
        return Some(raw.to_string());
    }
    Some(
        base.join(raw)
            .map(|url| url.to_string())
            .unwrap_or_else(|_| raw.to_string()),
    )
}

fn looks_like_media_url(value: &str, kind: MediaKind) -> bool {
    media_url_allowed(value, kind, false)
}

fn media_url_allowed(value: &str, kind: MediaKind, trusted_attr: bool) -> bool {
    let value = value.trim();
    if value.is_empty() || value.starts_with('#') || value.starts_with("javascript:") {
        return false;
    }
    if value.starts_with("data:") {
        return match kind {
            MediaKind::Image => value.starts_with("data:image/"),
            MediaKind::Audio => value.starts_with("data:audio/"),
            MediaKind::Video => value.starts_with("data:video/"),
            _ => false,
        };
    }
    if value.contains(char::is_whitespace) {
        return false;
    }
    let path = value
        .split(['?', '#'])
        .next()
        .unwrap_or(value)
        .to_ascii_lowercase();
    let extension = path
        .rsplit('/')
        .next()
        .and_then(|name| name.rsplit_once('.').map(|(_, ext)| ext));
    if let Some(extension) = extension {
        let matches_kind = match kind {
            MediaKind::Image => matches!(
                extension,
                "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "svg" | "avif" | "ico"
            ),
            MediaKind::Audio => matches!(
                extension,
                "mp3" | "aac" | "m4a" | "ogg" | "oga" | "wav" | "flac" | "opus" | "wma"
            ),
            MediaKind::Video => matches!(
                extension,
                "mp4" | "m4v" | "webm" | "mov" | "avi" | "mkv" | "flv" | "m3u8" | "ts"
            ),
            _ => false,
        };
        if matches_kind {
            return true;
        }
    }
    match kind {
        MediaKind::File => {
            Url::parse(value).is_ok()
                || value.starts_with('/')
                || value.starts_with("//")
                || value.starts_with("./")
                || value.contains('.')
        }
        MediaKind::Image | MediaKind::Audio | MediaKind::Video => trusted_attr,
        MediaKind::Other => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_root_item_matches_each_body_kind() {
        let text = ParsedBody::parse("plain text");
        assert!(matches!(body_root_item(&text), Item::Element(_)));

        let json = ParsedBody::parse(r#"{"a":1}"#);
        assert!(matches!(body_root_item(&json), Item::Json(_)));

        let broken = ParsedBody::parse("{not json");
        assert!(matches!(body_root_item(&broken), Item::Text(_)));
    }

    #[test]
    fn item_to_text_filters_blank_values_and_serializes_json() {
        let text = Item::Text(Cow::Borrowed("  value  "));
        assert_eq!(item_to_text(&text).as_deref(), Some("  value  "));
        let blank = Item::Text(Cow::Borrowed("   "));
        assert_eq!(item_to_text(&blank), None);

        let owned = serde_json::json!({"k": 1});
        let json = Item::OwnedJson(owned);
        assert_eq!(item_to_text(&json).as_deref(), Some("{\"k\":1}"));
    }

    #[test]
    fn html_item_roundtrips_through_body_parser() {
        let doc = crate::dom::parse_document("<div><p>Hello</p></div>");
        let root = doc.root_element();
        let item = Item::Element(root);
        let body = item_to_body(&item);
        assert!(matches!(body, ParsedBody::Html(_)));
        assert!(item_to_text(&item).is_some());
    }

    #[test]
    fn media_url_classification_and_resolution_are_deterministic() {
        let base = Url::parse("https://example.test/book/page.html").unwrap();
        assert!(looks_like_media_url("/cover.jpg", MediaKind::Image));
        assert!(looks_like_media_url(
            "data:image/png;base64,AA==",
            MediaKind::Image
        ));
        assert!(!looks_like_media_url("data:text/html,hi", MediaKind::Image));
        assert!(!looks_like_media_url(
            "javascript:alert(1)",
            MediaKind::Image
        ));
        assert_eq!(
            normalize_media_url(&base, "/a.jpg").as_deref(),
            Some("https://example.test/a.jpg")
        );
        assert_eq!(normalize_media_url(&base, "javascript:alert(1)"), None);
    }
}
