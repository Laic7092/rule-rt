use std::borrow::Cow;
use std::sync::{Arc, OnceLock};

use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::Value;

#[derive(Debug)]
pub enum ParsedBody {
    Html(Html),
    Json(Value),
    Text(String),
}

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
fn preprocess_legacy_self_closing(input: &str) -> Cow<'_, str> {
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

pub(crate) fn parse_document(input: &str) -> Html {
    let normalized = preprocess_legacy_self_closing(input);
    Html::parse_document(&normalized)
}

pub(crate) fn parse_fragment(input: &str) -> Html {
    let normalized = preprocess_legacy_self_closing(input);
    Html::parse_fragment(&normalized)
}

impl ParsedBody {
    pub fn parse(body: &str) -> Self {
        let trimmed = body.trim_start_matches('\u{feff}').trim();
        if (trimmed.starts_with('{') || trimmed.starts_with('['))
            && serde_json::from_str::<Value>(trimmed).is_ok()
        {
            return Self::Json(serde_json::from_str(trimmed).unwrap_or(Value::Null));
        }
        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            return Self::Text(body.to_string());
        }
        Self::Html(parse_document(body))
    }

    pub fn as_html(&self) -> Option<&Html> {
        match self {
            Self::Html(html) => Some(html),
            _ => None,
        }
    }

    pub fn as_json(&self) -> Option<&Value> {
        match self {
            Self::Json(value) => Some(value),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Item<'a> {
    Element(ElementRef<'a>),
    Json(&'a Value),
    OwnedJson(Value),
    Text(Cow<'a, str>),
    Markup(Cow<'a, str>),
}

#[derive(Debug, Clone)]
pub enum Filter {
    Eq(i32),
    Lt(i32),
    Gt(i32),
    Contains(String),
    ContainsOwn(String),
    Matches(Regex),
    MatchesOwn(Regex),
    First,
    Last,
    Empty,
}

type InlineFilter = (Option<Arc<Selector>>, Filter);

#[derive(Debug, Clone)]
pub struct CssSelector {
    selector: Option<Arc<Selector>>,
    children_only: bool,
    contains: Vec<ContainsCheck>,
    inline_filters: Vec<InlineFilter>,
    filters: Vec<Filter>,
    index: Option<IndexSelection>,
}

#[derive(Debug, Clone)]
struct IndexSelection {
    tokens: Vec<IndexToken>,
    exclude: bool,
}

#[derive(Debug, Clone)]
enum IndexToken {
    Single(i32),
    Range(Option<i32>, Option<i32>, i32),
}

impl IndexSelection {
    fn resolve(&self, len: i32) -> Vec<usize> {
        if len <= 0 {
            return Vec::new();
        }
        let mut ordered = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut push = |value: i32| {
            if value >= 0 && value < len {
                let value = value as usize;
                if seen.insert(value) {
                    ordered.push(value);
                }
            }
        };
        for token in &self.tokens {
            match token {
                IndexToken::Single(index) => {
                    let index = if *index < 0 { *index + len } else { *index };
                    push(index);
                }
                IndexToken::Range(start, end, step) => {
                    let mut start = start.unwrap_or(0);
                    if start < 0 {
                        start += len;
                    }
                    let mut end = end.unwrap_or(len - 1);
                    if end < 0 {
                        end += len;
                    }
                    if (start < 0 && end < 0) || (start >= len && end >= len) {
                        continue;
                    }
                    start = start.clamp(0, len - 1);
                    end = end.clamp(0, len - 1);
                    let step_value = if *step == 0 { 1 } else { step.abs() };
                    if start == end || step_value >= len {
                        push(start);
                        continue;
                    }
                    if end > start {
                        let mut current = start;
                        while current <= end {
                            push(current);
                            current += step_value;
                        }
                    } else {
                        let mut current = start;
                        while current >= end {
                            push(current);
                            current -= step_value;
                        }
                    }
                }
            }
        }
        ordered
    }
}

#[derive(Debug, Clone)]
struct ContainsCheck {
    selector: Option<Arc<Selector>>,
    needle: String,
    own: bool,
}

impl CssSelector {
    pub fn parse(raw: &str) -> std::result::Result<Self, String> {
        let (base, index) = extract_selector_index(raw.trim());
        let children_only = base.trim() == "children";
        let mut text = if children_only {
            String::new()
        } else {
            normalize_legacy_selector(&base)
        };
        text = normalize_attribute_values(&text);
        let (text_without_contains, contains) = extract_contains(&text);
        let (text_without_filters, inline_filters) = extract_inline_filters(&text_without_contains);
        let mut text = text_without_filters;

        let mut filters = Vec::new();
        loop {
            let Some((base, filter)) = strip_trailing_filter(&text) else {
                break;
            };
            text = base.to_string();
            filters.push(filter);
        }
        filters.reverse();

        let trimmed = text.trim();
        let selector = if trimmed.is_empty() {
            None
        } else {
            Some(Arc::new(Selector::parse(trimmed).map_err(|error| {
                format!("invalid CSS selector `{trimmed}`: {error:?}")
            })?))
        };

        Ok(Self {
            selector,
            children_only,
            contains,
            inline_filters,
            filters,
            index,
        })
    }

    pub fn is_current(&self) -> bool {
        !self.children_only
            && self.selector.is_none()
            && self.contains.is_empty()
            && self.inline_filters.is_empty()
            && self.filters.is_empty()
            && self.index.is_none()
    }

    pub fn select_document<'a>(&self, doc: &'a Html) -> Vec<ElementRef<'a>> {
        let base: Vec<ElementRef<'a>> = if self.children_only {
            doc.root_element()
                .children()
                .filter_map(ElementRef::wrap)
                .collect()
        } else {
            match &self.selector {
                Some(selector) => doc.select(selector).collect(),
                None => doc
                    .root_element()
                    .descendants()
                    .filter_map(ElementRef::wrap)
                    .collect(),
            }
        };
        self.apply(base)
    }

    pub fn select_within<'a>(&self, element: ElementRef<'a>) -> Vec<ElementRef<'a>> {
        if self.is_current() {
            return vec![element];
        }
        let base: Vec<ElementRef<'a>> = if self.children_only {
            element.children().filter_map(ElementRef::wrap).collect()
        } else {
            match &self.selector {
                Some(selector) => {
                    let mut matches = Vec::new();
                    if selector.matches(&element) {
                        matches.push(element);
                    }
                    matches.extend(element.select(selector));
                    matches
                }
                None => element.descendants().filter_map(ElementRef::wrap).collect(),
            }
        };
        self.apply(base)
    }

    fn apply<'a>(&self, mut matches: Vec<ElementRef<'a>>) -> Vec<ElementRef<'a>> {
        if !self.contains.is_empty() {
            matches.retain(|el| self.matches_contains(*el));
        }
        if !self.inline_filters.is_empty() {
            matches.retain(|el| self.matches_inline_filters(*el));
        }
        for filter in &self.filters {
            match filter {
                Filter::Eq(n) => matches.retain(|el| matches_sibling_index(el, *n)),
                Filter::Lt(n) => matches.retain(|el| (sibling_index(el) as i32) < *n),
                Filter::Gt(n) => matches.retain(|el| (sibling_index(el) as i32) > *n),
                Filter::Contains(text) => {
                    let needle = text.to_lowercase();
                    matches.retain(|el| element_text(el).to_lowercase().contains(&needle));
                }
                Filter::ContainsOwn(text) => {
                    let needle = text.to_lowercase();
                    matches.retain(|el| own_text(el).to_lowercase().contains(&needle));
                }
                Filter::Matches(re) => {
                    matches.retain(|el| re.is_match(&element_text(el)));
                }
                Filter::MatchesOwn(re) => {
                    matches.retain(|el| re.is_match(&own_text(el)));
                }
                Filter::First => matches.truncate(1),
                Filter::Last => {
                    if matches.len() > 1 {
                        let last = matches.len() - 1;
                        matches.drain(..last);
                    }
                }
                Filter::Empty => matches.retain(|el| {
                    el.children().all(|child| {
                        child
                            .value()
                            .as_text()
                            .map(|text| text.trim().is_empty())
                            .unwrap_or(false)
                    })
                }),
            }
        }

        if let Some(selection) = &self.index {
            let len = matches.len() as i32;
            if len == 0 {
                return matches;
            }
            let selected = selection.resolve(len);
            if selection.exclude {
                let excluded: std::collections::HashSet<usize> = selected.into_iter().collect();
                matches = matches
                    .into_iter()
                    .enumerate()
                    .filter_map(|(index, element)| (!excluded.contains(&index)).then_some(element))
                    .collect();
            } else {
                matches = selected
                    .into_iter()
                    .filter_map(|index| matches.get(index).copied())
                    .collect();
            }
        }
        matches
    }

    fn matches_inline_filters(&self, el: ElementRef<'_>) -> bool {
        self.inline_filters.iter().all(|(selector, filter)| {
            let Some(selector) = selector else {
                return filter_matches_node(el, filter);
            };
            let mut current = Some(el);
            while let Some(node) = current {
                if selector.matches(&node) && filter_matches_node(node, filter) {
                    return true;
                }
                current = node.parent().and_then(ElementRef::wrap);
            }
            false
        })
    }

    fn matches_contains(&self, el: ElementRef<'_>) -> bool {
        self.contains.iter().all(|check| {
            let needle = check.needle.to_lowercase();
            let Some(selector) = &check.selector else {
                let text = if check.own {
                    own_text(&el)
                } else {
                    element_text(&el)
                };
                return text.to_lowercase().contains(&needle);
            };
            let mut current = Some(el);
            while let Some(node) = current {
                if selector.matches(&node) {
                    let text = if check.own {
                        own_text(&node)
                    } else {
                        element_text(&node)
                    };
                    if text.to_lowercase().contains(&needle) {
                        return true;
                    }
                }
                current = node.parent().and_then(ElementRef::wrap);
            }
            false
        })
    }
}

fn normalize_attribute_values(selector: &str) -> String {
    static ATTR_VALUE: OnceLock<Regex> = OnceLock::new();
    let regex = ATTR_VALUE.get_or_init(|| {
        Regex::new(r#"\[([A-Za-z0-9_:\-]+)\s*([~|^$*]?=)\s*([^"'\]]+?)\s*\]"#)
            .expect("valid attribute regex")
    });
    regex
        .replace_all(selector, |captures: &regex::Captures<'_>| {
            let name = captures.get(1).map(|m| m.as_str()).unwrap_or("");
            let op = captures.get(2).map(|m| m.as_str()).unwrap_or("=");
            let value = captures.get(3).map(|m| m.as_str().trim()).unwrap_or("");
            format!("[{name}{op}\"{value}\"]")
        })
        .into_owned()
}

fn extract_contains(input: &str) -> (String, Vec<ContainsCheck>) {
    static CONTAINS: OnceLock<Regex> = OnceLock::new();
    let regex = CONTAINS.get_or_init(|| {
        Regex::new(r#":contains(Own)?\(\s*(?:"([^"]*)"|'([^']*)'|([^)]*))\s*\)"#)
            .expect("valid contains regex")
    });
    let mut text = input.to_string();
    let mut checks = Vec::new();
    while let Some(captures) = regex.captures(&text) {
        let Some(full) = captures.get(0) else {
            break;
        };
        let own = captures.get(1).is_some();
        let needle = captures
            .get(2)
            .or_else(|| captures.get(3))
            .or_else(|| captures.get(4))
            .map(|m| m.as_str().trim().to_string())
            .unwrap_or_default();
        let prefix = text[..full.start()]
            .trim_end()
            .trim_end_matches(['>', '+', '~'])
            .trim_end()
            .to_string();
        let prefix = if prefix.is_empty() {
            None
        } else {
            Selector::parse(&prefix).ok().map(Arc::new)
        };
        checks.push(ContainsCheck {
            selector: prefix,
            needle,
            own,
        });
        text.replace_range(full.start()..full.end(), "");
    }
    (text, checks)
}

fn filter_matches_node(el: ElementRef<'_>, filter: &Filter) -> bool {
    match filter {
        Filter::Eq(n) => matches_sibling_index(&el, *n),
        Filter::Lt(n) => (sibling_index(&el) as i32) < *n,
        Filter::Gt(n) => (sibling_index(&el) as i32) > *n,
        Filter::Contains(text) => element_text(&el)
            .to_lowercase()
            .contains(&text.to_lowercase()),
        Filter::ContainsOwn(text) => own_text(&el).to_lowercase().contains(&text.to_lowercase()),
        Filter::Matches(re) => re.is_match(&element_text(&el)),
        Filter::MatchesOwn(re) => re.is_match(&own_text(&el)),
        Filter::First => matches_sibling_index(&el, 0),
        Filter::Last => matches_sibling_index(&el, -1),
        Filter::Empty => el.children().all(|child| {
            child
                .value()
                .as_text()
                .map(|text| text.trim().is_empty())
                .unwrap_or(false)
        }),
    }
}

fn extract_inline_filters(input: &str) -> (String, Vec<InlineFilter>) {
    static INDEX_FILTER: OnceLock<Regex> = OnceLock::new();
    static FLAG_FILTER: OnceLock<Regex> = OnceLock::new();
    let index_regex = INDEX_FILTER.get_or_init(|| {
        Regex::new(r":(eq|lt|gt)\(\s*(-?\d+)\s*\)").expect("valid inline filter regex")
    });
    let flag_regex = FLAG_FILTER.get_or_init(|| {
        Regex::new(r":(first|last)([\s>+~.#\[:]|$)").expect("valid inline flag regex")
    });
    let mut text = input.to_string();
    let mut filters = Vec::new();
    loop {
        let index_match = index_regex.captures(&text);
        let flag_match = flag_regex.captures(&text);
        let use_index = match (&index_match, &flag_match) {
            (Some(index), Some(flag)) => {
                index.get(0).unwrap().start() <= flag.get(0).unwrap().start()
            }
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => break,
        };
        let (start, end, replacement, filter) = if use_index {
            let captures = index_match.as_ref().unwrap();
            let full = captures.get(0).unwrap();
            let kind = captures.get(1).unwrap().as_str();
            let value = captures
                .get(2)
                .unwrap()
                .as_str()
                .parse::<i32>()
                .unwrap_or(0);
            let filter = match kind {
                "lt" => Filter::Lt(value),
                "gt" => Filter::Gt(value),
                _ => Filter::Eq(value),
            };
            (full.start(), full.end(), String::new(), filter)
        } else {
            let captures = flag_match.as_ref().unwrap();
            let full = captures.get(0).unwrap();
            let kind = captures.get(1).unwrap().as_str();
            let tail = captures.get(2).unwrap().as_str();
            let filter = if kind == "first" {
                Filter::First
            } else {
                Filter::Last
            };
            (full.start(), full.end(), tail.to_string(), filter)
        };
        let prefix = text[..start]
            .trim_end()
            .trim_end_matches(['>', '+', '~'])
            .trim_end()
            .to_string();
        let selector = if prefix.is_empty() {
            None
        } else {
            Selector::parse(&prefix).ok().map(Arc::new)
        };
        filters.push((selector, filter));
        text.replace_range(start..end, &replacement);
    }
    (text, filters)
}

fn normalize_legacy_selector(raw: &str) -> String {
    let selector = raw.trim();
    if let Some(rest) = selector.strip_prefix("class.") {
        let rest = rest.trim_end_matches('.').trim();
        let classes: Vec<&str> = rest
            .split_whitespace()
            .filter(|part| !part.is_empty())
            .collect();
        if !classes.is_empty() {
            return format!(".{}", classes.join("."));
        }
    }
    if let Some(rest) = selector.strip_prefix("id.") {
        let rest = rest.trim_end_matches('.').trim();
        if !rest.is_empty() {
            return format!("#{rest}");
        }
    }
    if let Some(rest) = selector.strip_prefix("tag.") {
        let rest = rest.trim_end_matches('.').trim();
        if !rest.is_empty() {
            return rest.to_string();
        }
    }
    if selector == "children" {
        return "> *".to_string();
    }
    selector.trim_end_matches('.').to_string()
}

fn extract_selector_index(selector: &str) -> (String, Option<IndexSelection>) {
    let trimmed = selector.trim_end();
    if let Some(base) = trimmed.strip_suffix('!') {
        let base = base.trim_end();
        if !base.is_empty() && !base.ends_with('!') {
            return (base.to_string(), None);
        }
    }
    if let Some(open) = trimmed.rfind('[') {
        if trimmed.ends_with(']') && open + 1 < trimmed.len() {
            let inner = &trimmed[open + 1..trimmed.len() - 1];
            if is_index_list(inner) {
                if let Some(mut selection) = parse_index_list(inner) {
                    let mut base = trimmed[..open].trim_end().to_string();
                    if let Some(stripped) = base.strip_suffix('!') {
                        base = stripped.trim_end().to_string();
                        selection.exclude = true;
                    }
                    if !base.is_empty() {
                        return (base, Some(selection));
                    }
                }
            }
        }
    }
    static LEGACY: OnceLock<Regex> = OnceLock::new();
    let legacy = LEGACY.get_or_init(|| {
        Regex::new(r"^(.+?)([.!])(-?\d+(?::-?\d+)*)$").expect("valid legacy index regex")
    });
    if let Some(captures) = legacy.captures(trimmed) {
        let base = captures.get(1).map(|m| m.as_str()).unwrap_or("");
        let delim = captures.get(2).map(|m| m.as_str()).unwrap_or(".");
        let raw_indexes = captures.get(3).map(|m| m.as_str()).unwrap_or("");
        if !base.is_empty() {
            let tokens: Option<Vec<IndexToken>> = raw_indexes
                .split(':')
                .map(|item| item.parse::<i32>().ok().map(IndexToken::Single))
                .collect();
            if let Some(tokens) = tokens.filter(|tokens| !tokens.is_empty()) {
                return (
                    base.to_string(),
                    Some(IndexSelection {
                        tokens,
                        exclude: delim == "!",
                    }),
                );
            }
        }
    }
    (trimmed.to_string(), None)
}

fn is_index_list(inner: &str) -> bool {
    !inner.trim().is_empty()
        && inner.chars().any(|ch| ch.is_ascii_digit())
        && inner
            .chars()
            .all(|ch| ch.is_ascii_digit() || matches!(ch, '-' | ':' | ',' | '!' | ' ' | '\t'))
}

fn parse_index_list(inner: &str) -> Option<IndexSelection> {
    let mut exclude = false;
    let mut content = inner.trim();
    if let Some(stripped) = content.strip_prefix('!') {
        exclude = true;
        content = stripped.trim_start();
    }
    let mut tokens = Vec::new();
    for raw_part in content.split(',') {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }
        let pieces: Vec<&str> = part.split(':').map(str::trim).collect();
        let parse = |value: &str| -> Option<Option<i32>> {
            if value.is_empty() {
                Some(None)
            } else {
                value.parse::<i32>().ok().map(Some)
            }
        };
        match pieces.as_slice() {
            [single] => {
                let value = parse(single)??;
                tokens.push(IndexToken::Single(value));
            }
            [start, end] => {
                let start = parse(start)?;
                let end = parse(end)?;
                tokens.push(IndexToken::Range(start, end, 1));
            }
            [start, end, step] => {
                let start = parse(start)?;
                let end = parse(end)?;
                let step = if step.is_empty() {
                    1
                } else {
                    step.parse::<i32>().ok()?
                };
                tokens.push(IndexToken::Range(start, end, step));
            }
            _ => return None,
        }
    }
    (!tokens.is_empty()).then_some(IndexSelection { tokens, exclude })
}

fn strip_trailing_filter(selector: &str) -> Option<(&str, Filter)> {
    let trimmed = selector.trim_end();
    if !trimmed.ends_with(')')
        && !trimmed.ends_with(":first")
        && !trimmed.ends_with(":last")
        && !trimmed.ends_with(":empty")
    {
        return None;
    }
    let colon = find_last_top_level_colon(trimmed)?;
    let name_args = &trimmed[colon + 1..];
    let (name, args) = if let Some(open) = name_args.find('(') {
        let close = name_args.rfind(')')?;
        if close != name_args.len() - 1 {
            return None;
        }
        (&name_args[..open], &name_args[open + 1..close])
    } else {
        (name_args, "")
    };
    let unescape = |value: &str| value.replace("\\(", "(").replace("\\)", ")");
    let filter = match name {
        "eq" => Filter::Eq(args.trim().parse().ok()?),
        "lt" => Filter::Lt(args.trim().parse().ok()?),
        "gt" => Filter::Gt(args.trim().parse().ok()?),
        "contains" => Filter::Contains(unescape(args)),
        "containsOwn" => Filter::ContainsOwn(unescape(args)),
        "matches" => Filter::Matches(Regex::new(args).ok()?),
        "matchesOwn" => Filter::MatchesOwn(Regex::new(args).ok()?),
        "first" if args.is_empty() => Filter::First,
        "last" if args.is_empty() => Filter::Last,
        "empty" if args.is_empty() => Filter::Empty,
        _ => return None,
    };
    Some((&trimmed[..colon], filter))
}

fn find_last_top_level_colon(input: &str) -> Option<usize> {
    let mut square = 0i32;
    let mut paren = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut last = None;
    for (idx, ch) in input.char_indices() {
        if let Some(active) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == active {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '[' => square += 1,
            ']' => square -= 1,
            '(' => paren += 1,
            ')' => paren -= 1,
            ':' if square == 0 && paren == 0 => last = Some(idx),
            _ => {}
        }
    }
    last
}

fn sibling_index(el: &ElementRef<'_>) -> usize {
    let Some(parent) = el.parent().and_then(ElementRef::wrap) else {
        return 0;
    };
    parent
        .children()
        .filter(|node| node.value().is_element())
        .position(|node| node.id() == el.id())
        .unwrap_or(0)
}

fn matches_sibling_index(el: &ElementRef<'_>, target: i32) -> bool {
    let index = sibling_index(el) as i32;
    if target >= 0 {
        return index == target;
    }
    let Some(parent) = el.parent().and_then(ElementRef::wrap) else {
        return false;
    };
    let total = parent
        .children()
        .filter(|node| node.value().is_element())
        .count() as i32;
    index == total + target
}

pub fn serialize_document(doc: &Html) -> String {
    format!("<html>{}</html>", doc.root_element().inner_html())
}

pub fn select_outer_htmls(html: &str, selector: &str) -> Vec<String> {
    let Ok(css) = CssSelector::parse(selector) else {
        return Vec::new();
    };
    let doc = parse_document(html);
    let elements = if css.is_current() {
        doc.root_element()
            .children()
            .filter_map(ElementRef::wrap)
            .collect()
    } else {
        css.select_document(&doc)
    };
    elements.into_iter().map(|el| outer_html(&el)).collect()
}

pub fn split_top_level_elements(html: &str) -> Vec<String> {
    let fragment = parse_fragment(html);
    let root = fragment.root_element();
    let mut out: Vec<String> = root
        .children()
        .filter_map(ElementRef::wrap)
        .map(|el| outer_html(&el))
        .collect();
    if out.len() == 1 {
        let first = &out[0];
        let lower = first.to_ascii_lowercase();
        if lower.starts_with("<html") || lower.starts_with("<!doctype") {
            let doc = parse_document(html);
            let body = doc.root_element();
            let nested: Vec<String> = body
                .children()
                .filter_map(ElementRef::wrap)
                .map(|el| outer_html(&el))
                .collect();
            if !nested.is_empty() {
                out = nested;
            }
        }
    }
    out
}

/// Decode a single HTML entity token like `&amp;` or `&#x4e2d;` using html5ever.
/// Returns `None` when the token is not a recognized entity.
pub fn decode_html_entity(entity: &str) -> Option<String> {
    if !entity.starts_with('&') || !entity.ends_with(';') || entity.len() < 3 {
        return None;
    }
    let fragment = parse_fragment(&format!("<span>{entity}</span>"));
    let root = fragment.root_element();
    let span = root.children().find_map(ElementRef::wrap)?;
    let decoded = span.text().collect::<String>();
    (decoded != entity).then_some(decoded)
}

pub fn html_node_text(html: &str) -> String {
    let doc = parse_document(html);
    let root = content_root(&doc);
    element_text(&root)
}

pub fn html_node_own_text(html: &str) -> String {
    let doc = parse_document(html);
    let root = content_root(&doc);
    let first = root.children().find_map(ElementRef::wrap).unwrap_or(root);
    own_text(&first)
}

pub fn html_node_inner(html: &str) -> String {
    let doc = parse_document(html);
    let root = content_root(&doc);
    let first = root.children().find_map(ElementRef::wrap).unwrap_or(root);
    inner_html(&first)
}

pub fn html_node_attr(html: &str, name: &str) -> String {
    let doc = parse_document(html);
    let root = content_root(&doc);
    let first = root.children().find_map(ElementRef::wrap).unwrap_or(root);
    first.value().attr(name).unwrap_or_default().to_string()
}

pub fn html_node_tag(html: &str) -> String {
    let doc = parse_document(html);
    let root = content_root(&doc);
    let first = root.children().find_map(ElementRef::wrap).unwrap_or(root);
    first.value().name().to_string()
}

fn content_root(doc: &Html) -> ElementRef<'_> {
    let selector = Selector::parse("body").expect("valid body selector");
    doc.select(&selector)
        .next()
        .unwrap_or_else(|| doc.root_element())
}

pub fn html_node_title(html: &str) -> String {
    let doc = parse_document(html);
    doc.select(&Selector::parse("title").expect("valid title selector"))
        .next()
        .map(|el| el.text().collect::<String>())
        .unwrap_or_default()
        .trim()
        .to_string()
}

pub fn element_text(el: &ElementRef<'_>) -> String {
    let joined = el.text().collect::<Vec<_>>().join(" ");
    joined.trim().to_string()
}

pub fn own_text(el: &ElementRef<'_>) -> String {
    let mut text = String::new();
    for child in el.children() {
        if let Some(node) = child.value().as_text() {
            text.push_str(node.text.trim());
            text.push(' ');
        }
    }
    text.trim().to_string()
}

pub fn text_nodes(el: &ElementRef<'_>) -> String {
    // Jsoup's Element.textNodes() returns direct child text nodes only.
    // The extractor trims each node and joins non-empty values with newlines.
    let mut out = Vec::new();
    for child in el.children() {
        if let Some(text) = child.value().as_text() {
            let trimmed = text.text.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
    }
    out.join("\n")
}

pub fn inner_html(el: &ElementRef<'_>) -> String {
    let raw = el.inner_html();
    static SCRIPT_STYLE: OnceLock<Regex> = OnceLock::new();
    let regex = SCRIPT_STYLE.get_or_init(|| {
        Regex::new("(?is)<script\\b[^>]*>.*?</script>|<style\\b[^>]*>.*?</style>")
            .expect("valid regex")
    });
    regex.replace_all(&raw, "").into_owned()
}

pub fn outer_html(el: &ElementRef<'_>) -> String {
    outer_html_impl(el, false)
}

// Legado CSS @html returns outer HTML with script/style elements removed.
pub fn outer_html_without_scripts(el: &ElementRef<'_>) -> String {
    outer_html_impl(el, true)
}

fn outer_html_impl(el: &ElementRef<'_>, skip_script_style: bool) -> String {
    fn write(el: ElementRef<'_>, out: &mut String, skip_script_style: bool) {
        let name = el.value().name();
        if skip_script_style && (name == "script" || name == "style") {
            return;
        }
        out.push('<');
        out.push_str(name);
        for (key, value) in el.value().attrs() {
            out.push(' ');
            out.push_str(key);
            out.push_str("=\"");
            out.push_str(&value.replace('&', "&amp;").replace('"', "&quot;"));
            out.push('"');
        }
        out.push('>');
        for child in el.children() {
            match child.value() {
                Node::Text(text) => out.push_str(&text.text),
                Node::Element(_) => {
                    if let Some(child_el) = ElementRef::wrap(child) {
                        write(child_el, out, skip_script_style);
                    }
                }
                _ => {}
            }
        }
        out.push_str("</");
        out.push_str(name);
        out.push('>');
    }
    let mut out = String::new();
    write(*el, &mut out, skip_script_style);
    out
}

pub fn extract_element(el: &ElementRef<'_>, extractor: &str) -> Option<String> {
    let extractor = extractor.trim();
    if extractor.is_empty() {
        return non_empty(element_text(el));
    }
    let lower = extractor.to_ascii_lowercase();
    match lower.as_str() {
        "text" | "@text" => non_empty(element_text(el)),
        "owntext" | "@owntext" => non_empty(own_text(el)),
        "textnodes" | "@textnodes" => non_empty(text_nodes(el)),
        "html" | "@html" => non_empty(outer_html_without_scripts(el)),
        "all" | "@all" => non_empty(outer_html(el)),
        "outerhtml" | "@outerhtml" => non_empty(outer_html(el)),
        "innerhtml" | "@innerhtml" => non_empty(inner_html(el)),
        _ => {
            let attr = extractor
                .strip_prefix("@")
                .or_else(|| {
                    extractor
                        .strip_prefix("attr[")
                        .and_then(|s| s.strip_suffix(']'))
                })
                .unwrap_or(extractor);
            el.value()
                .attr(attr)
                .and_then(|value| non_empty(value.to_string()))
        }
    }
}

fn non_empty(value: String) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

// ---------------------------------------------------------------------------
// XPath (XPath 1.0 via sxd-xpath)
// ---------------------------------------------------------------------------

pub const XPATH_EXTRACTORS: &[&str] = &[
    "text",
    "ownText",
    "html",
    "outerHtml",
    "allText",
    "textNodes",
    "node",
];

pub fn split_xpath_axis(xpath: &str) -> (String, Option<String>) {
    let trimmed = xpath.trim();
    let trimmed = if trimmed.len() > 1 {
        trimmed.trim_end_matches('/')
    } else {
        trimmed
    };
    if let Some(idx) = trimmed.rfind("::") {
        let left = &trimmed[..idx];
        let extractor = &trimmed[idx + 2..];
        if XPATH_EXTRACTORS.contains(&extractor) {
            return (left.trim().to_string(), Some(extractor.to_string()));
        }
    }
    if let Some(idx) = trailing_xpath_attr_start(trimmed) {
        let attr = trimmed[idx + 1..].trim();
        // Legacy sources sometimes write `@attr()` for an attribute.
        let attr = attr.strip_suffix("()").unwrap_or(attr).trim();
        let path = trimmed[..idx].trim().trim_end_matches('/');
        if !attr.is_empty()
            && attr
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return (path.to_string(), Some(format!("@{attr}")));
        }
    }
    (trimmed.to_string(), None)
}

fn trailing_xpath_attr_start(input: &str) -> Option<usize> {
    let mut square = 0i32;
    let mut paren = 0i32;
    let mut quote: Option<char> = None;
    let mut last_at_top = None;
    for (idx, ch) in input.char_indices() {
        if let Some(active) = quote {
            if ch == active {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '[' => square += 1,
            ']' => square -= 1,
            '(' => paren += 1,
            ')' => paren -= 1,
            '@' if square == 0 && paren == 0 => last_at_top = Some(idx),
            _ => {}
        }
    }
    last_at_top
}

pub fn html_to_xml(html: &str) -> String {
    const VOID: &[&str] = &[
        "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param",
        "source", "track", "wbr",
    ];
    fn escape_text(text: &str) -> String {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }
    fn escape_attr(value: &str) -> String {
        value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    }
    fn valid_name(name: &str) -> bool {
        let mut chars = name.chars();
        match chars.next() {
            Some(ch) if ch.is_ascii_alphabetic() || ch == '_' => {}
            _ => return false,
        }
        chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | ':'))
    }
    fn write_element(el: ElementRef<'_>, out: &mut String) {
        let name = el.value().name();
        out.push('<');
        out.push_str(name);
        let mut seen = std::collections::HashSet::new();
        for (key, value) in el.value().attrs() {
            if !valid_name(key) || !seen.insert(key) {
                continue;
            }
            out.push(' ');
            out.push_str(key);
            out.push_str("=\"");
            out.push_str(&escape_attr(value));
            out.push('"');
        }
        if VOID.contains(&name) {
            out.push_str(" />");
            return;
        }
        out.push('>');
        for child in el.children() {
            match ElementRef::wrap(child) {
                Some(child_el) => write_element(child_el, out),
                None => {
                    if let Some(text) = child.value().as_text() {
                        out.push_str(&escape_text(&text.text));
                    }
                }
            }
        }
        out.push_str("</");
        out.push_str(name);
        out.push('>');
    }

    let document = parse_document(html);
    let mut out = String::with_capacity(html.len() + 256);
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    write_element(document.root_element(), &mut out);
    out
}

pub fn select_xpath_strings(html: &str, rule: &str) -> Vec<String> {
    let (path, extractor) = split_xpath_axis(rule);
    let xml = html_to_xml(html);
    let package = match sxd_document::parser::parse(&xml) {
        Ok(package) => package,
        Err(_) => return Vec::new(),
    };
    let document = package.as_document();
    let context = sxd_xpath::Context::new();
    let evaluator = match sxd_xpath::Factory::new().build(&path) {
        Ok(Some(evaluator)) => evaluator,
        _ => return Vec::new(),
    };
    match evaluator.evaluate(&context, document.root()) {
        Ok(sxd_xpath::Value::Nodeset(nodes)) => {
            let mut out = Vec::new();
            for node in nodes.document_order() {
                let value = if let Some(extractor) = extractor.as_deref() {
                    xpath_node_extract(&node, extractor)
                } else {
                    Some(node.string_value())
                };
                if let Some(value) = value.filter(|v| !v.trim().is_empty()) {
                    out.push(value);
                }
            }
            out
        }
        Ok(sxd_xpath::Value::String(value)) => vec![value],
        Ok(sxd_xpath::Value::Number(value)) => vec![value.to_string()],
        Ok(sxd_xpath::Value::Boolean(value)) => vec![value.to_string()],
        Err(_) => Vec::new(),
    }
}

pub fn select_xpath_markup(html: &str, rule: &str) -> Vec<String> {
    let (path, _) = split_xpath_axis(rule);
    let xml = html_to_xml(html);
    let package = match sxd_document::parser::parse(&xml) {
        Ok(package) => package,
        Err(_) => return Vec::new(),
    };
    let document = package.as_document();
    let context = sxd_xpath::Context::new();
    let evaluator = match sxd_xpath::Factory::new().build(&path) {
        Ok(Some(evaluator)) => evaluator,
        _ => return Vec::new(),
    };
    match evaluator.evaluate(&context, document.root()) {
        Ok(sxd_xpath::Value::Nodeset(nodes)) => nodes
            .document_order()
            .into_iter()
            .map(|node| xpath_outer_html(&node))
            .filter(|value| !value.trim().is_empty())
            .collect(),
        Ok(sxd_xpath::Value::String(value)) if !value.trim().is_empty() => vec![value],
        Ok(sxd_xpath::Value::Number(value)) => vec![value.to_string()],
        _ => Vec::new(),
    }
}

fn xpath_node_extract(node: &sxd_xpath::nodeset::Node<'_>, extractor: &str) -> Option<String> {
    use sxd_xpath::nodeset::Node;
    match extractor.to_ascii_lowercase().as_str() {
        "text" | "alltext" | "textnodes" | "node" => Some(node.string_value()),
        "owntext" => {
            let mut own = String::new();
            for child in node.children() {
                if let Node::Text(text) = child {
                    own.push_str(text.text().trim());
                    own.push(' ');
                }
            }
            Some(own.trim().to_string())
        }
        "html" => Some(xpath_inner_html(node)),
        "outerhtml" => Some(xpath_outer_html(node)),
        other if other.starts_with('@') => {
            let attr = &other[1..];
            match node {
                Node::Element(el) => el
                    .attributes()
                    .into_iter()
                    .find(|a| a.name().local_part() == attr)
                    .map(|a| a.value().to_string()),
                _ => None,
            }
        }
        _ => Some(node.string_value()),
    }
}

fn xpath_inner_html(node: &sxd_xpath::nodeset::Node<'_>) -> String {
    let mut out = String::new();
    for child in node.children() {
        xpath_node_to_html(child, &mut out);
    }
    out
}

fn xpath_outer_html(node: &sxd_xpath::nodeset::Node<'_>) -> String {
    let mut out = String::new();
    xpath_node_to_html(*node, &mut out);
    out
}

fn xpath_node_to_html(node: sxd_xpath::nodeset::Node<'_>, out: &mut String) {
    use sxd_document::dom::ChildOfElement;
    use sxd_xpath::nodeset::Node;
    match node {
        Node::Element(el) => {
            let name = el.name().local_part();
            out.push('<');
            out.push_str(name);
            for attr in el.attributes() {
                out.push(' ');
                out.push_str(attr.name().local_part());
                out.push_str("=\"");
                out.push_str(&attr.value().replace('&', "&amp;").replace('"', "&quot;"));
                out.push('"');
            }
            out.push('>');
            for child in el.children() {
                match child {
                    ChildOfElement::Element(child_el) => {
                        xpath_node_to_html(Node::Element(child_el), out);
                    }
                    ChildOfElement::Text(text) => {
                        out.push_str(
                            &text
                                .text()
                                .replace('&', "&amp;")
                                .replace('<', "&lt;")
                                .replace('>', "&gt;"),
                        );
                    }
                    _ => {}
                }
            }
            out.push_str("</");
            out.push_str(name);
            out.push('>');
        }
        Node::Text(text) => out.push_str(
            &text
                .text()
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;"),
        ),
        _ => {}
    }
}

pub fn value_to_string(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Array(items) => Some(
            items
                .iter()
                .filter_map(value_to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        Value::Object(_) => Some(value.to_string()),
    }
}
