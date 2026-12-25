use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use ego_tree::{NodeId, NodeRef};
use html5ever::{namespace_url, ns, LocalName, QualName};
use regex::Regex;
use scraper::node::Element as ScraperElement;
use scraper::{ElementRef, Html, Node, Selector};
use serde::Serialize;
use serde_json::Value;

use crate::parse_core::{
    append_normalised_whitespace, escape_html_attr, escape_html_text, is_jsoup_block,
    is_void_element, last_char_is_whitespace, normalise_jsoup_whitespace,
    preprocess_legacy_self_closing, should_collapse_attribute,
};

#[derive(Debug)]
pub enum ParsedBody {
    Html(Html),
    Json(Value),
    Text(String),
}

pub(crate) fn parse_document(input: &str) -> Html {
    let normalized = preprocess_legacy_self_closing(input);
    Html::parse_document(&normalized)
}

pub(crate) fn parse_fragment(input: &str) -> Html {
    let normalized = preprocess_legacy_self_closing(input);
    Html::parse_fragment(&normalized)
}

const MAX_CACHE_ENTRIES: usize = 4;
// Parsed DOM trees are usually several times larger than their source HTML;
// budget against an estimated DOM size rather than raw key bytes only.
const MAX_CACHE_ESTIMATED_DOM_BYTES: usize = 4 * 1024 * 1024;
const MAX_SELECTOR_CACHE_ENTRIES: usize = 128;
const MAX_SELECTOR_KEY_BYTES: usize = 64 * 1024;

fn estimated_dom_bytes(input_len: usize) -> usize {
    input_len.saturating_mul(4)
}

type CachedSelector = Result<Arc<Selector>, String>;

thread_local! {
    static DOCUMENT_CACHE: RefCell<Vec<(String, Rc<Html>)>> = const { RefCell::new(Vec::new()) };
    static SELECTOR_CACHE: RefCell<Vec<(String, CachedSelector)>> = const { RefCell::new(Vec::new()) };
}

/// Run a reader against a parsed document cached for the current evaluation
/// thread. The cache is keyed by the full HTML text and bounded by entry count
/// and key bytes. Mutation/serialization paths still parse their own document
/// copies, but repeated selector and element reads on the same `__html` value
/// avoid reparsing it with html5ever.
pub(crate) fn cached_document(input: &str) -> Rc<Html> {
    let cached = DOCUMENT_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        let index = cache.iter().position(|(key, _)| key == input)?;
        let item = cache.remove(index);
        let document = Rc::clone(&item.1);
        cache.insert(0, item);
        Some(document)
    });
    if let Some(document) = cached {
        return document;
    }
    let document = Rc::new(parse_document(input));
    let estimated = estimated_dom_bytes(input.len());
    if estimated <= MAX_CACHE_ESTIMATED_DOM_BYTES {
        DOCUMENT_CACHE.with(|cell| {
            let mut cache = cell.borrow_mut();
            let mut total: usize = cache
                .iter()
                .map(|(key, _)| estimated_dom_bytes(key.len()))
                .sum();
            while !cache.is_empty()
                && (cache.len() >= MAX_CACHE_ENTRIES
                    || total.saturating_add(estimated) > MAX_CACHE_ESTIMATED_DOM_BYTES)
            {
                if let Some((key, _)) = cache.pop() {
                    total = total.saturating_sub(estimated_dom_bytes(key.len()));
                }
            }
            cache.insert(0, (input.to_string(), Rc::clone(&document)));
        });
    }
    document
}

fn with_document<R>(input: &str, f: impl FnOnce(&Html) -> R) -> R {
    let document = cached_document(input);
    f(&document)
}

pub(crate) fn clear_query_cache() {
    DOCUMENT_CACHE.with(|cell| cell.borrow_mut().clear());
    SELECTOR_CACHE.with(|cell| cell.borrow_mut().clear());
    XPATH_CACHE.with(|cell| cell.borrow_mut().clear());
}

fn cached_selector(input: &str) -> Result<Arc<Selector>, String> {
    let cached = SELECTOR_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        let index = cache.iter().position(|(key, _)| key == input)?;
        let item = cache.remove(index);
        let result = item.1.clone();
        cache.insert(0, item);
        Some(result)
    });
    if let Some(result) = cached {
        return result;
    }
    let result = Selector::parse(input)
        .map(Arc::new)
        .map_err(|error| format!("{error:?}"));
    if input.len() <= MAX_SELECTOR_KEY_BYTES {
        SELECTOR_CACHE.with(|cell| {
            let mut cache = cell.borrow_mut();
            let mut total_keys: usize = cache.iter().map(|(key, _)| key.len()).sum();
            while !cache.is_empty()
                && (cache.len() >= MAX_SELECTOR_CACHE_ENTRIES
                    || total_keys.saturating_add(input.len()) > MAX_SELECTOR_KEY_BYTES)
            {
                if let Some((key, _)) = cache.pop() {
                    total_keys = total_keys.saturating_sub(key.len());
                }
            }
            cache.insert(0, (input.to_string(), result.clone()));
        });
    }
    result
}

impl ParsedBody {
    pub fn parse(body: &str) -> Self {
        let trimmed = body.trim_start_matches('\u{feff}').trim();
        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
                return Self::Json(value);
            }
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
    legacy_class: Option<String>,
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
                    if start == end || *step >= len {
                        push(start);
                        continue;
                    }
                    // Upstream Kotlin conversion for `stepX`: positive values
                    // stay unchanged, negative values below the list length wrap
                    // by adding len, and otherwise step falls back to 1.
                    let step_value = if *step > 0 {
                        *step
                    } else if -*step < len {
                        *step + len
                    } else {
                        1
                    };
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

impl CssSelector {
    pub fn parse(raw: &str) -> std::result::Result<Self, String> {
        let (base, index) = extract_selector_index(raw.trim());
        let trimmed_base = base.trim();
        let children_only = trimmed_base == "children";
        let legacy_class = if children_only {
            None
        } else {
            trimmed_base.strip_prefix("class.").and_then(|rest| {
                let class = rest.split('.').next().unwrap_or("");
                (!class.is_empty()).then(|| class.to_string())
            })
        };
        let legacy_text = if children_only || legacy_class.is_some() {
            None
        } else {
            trimmed_base
                .strip_prefix("text.")
                .map(|rest| rest.split('.').next().unwrap_or("").trim().to_string())
                .filter(|needle| !needle.is_empty())
        };
        let legacy_needle = legacy_text.clone();
        let mut text = if children_only || legacy_class.is_some() {
            String::new()
        } else if legacy_text.is_some() {
            "*".to_string()
        } else {
            normalize_legacy_selector(&base)
        };
        text = normalize_attribute_values(&text);
        let (text_without_inline, mut inline_filters) = extract_inline_filters(&text)?;
        let mut text = text_without_inline;
        if let Some(needle) = legacy_needle {
            inline_filters.insert(0, (None, Filter::ContainsOwn(needle)));
        }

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
            let rewritten = rewrite_attribute_selectors(&rewrite_class_selectors(trimmed));
            Some(
                cached_selector(&rewritten)
                    .map_err(|error| format!("invalid CSS selector `{trimmed}`: {error}"))?,
            )
        };

        Ok(Self {
            selector,
            children_only,
            legacy_class,
            inline_filters,
            filters,
            index,
        })
    }

    pub fn is_current(&self) -> bool {
        !self.children_only
            && self.legacy_class.is_none()
            && self.selector.is_none()
            && self.inline_filters.is_empty()
            && self.filters.is_empty()
            && self.index.is_none()
    }

    pub fn select_document<'a>(&self, doc: &'a Html) -> Vec<ElementRef<'a>> {
        let base: Vec<ElementRef<'a>> = if self.children_only {
            // Upstream starts from the Jsoup Document, whose children are the
            // root `<html>` element.
            vec![doc.root_element()]
        } else if let Some(class) = &self.legacy_class {
            let mut matches = Vec::new();
            collect_by_jsoup_class(doc.root_element(), class, &mut matches);
            matches
        } else {
            match &self.selector {
                Some(selector) => doc.select(selector).collect(),
                None => vec![doc.root_element()],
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
        } else if let Some(class) = &self.legacy_class {
            let mut matches = Vec::new();
            collect_by_jsoup_class(element, class, &mut matches);
            matches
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
                // Before-rule empty in upstream selects direct children.
                None => element.children().filter_map(ElementRef::wrap).collect(),
            }
        };
        self.apply(base)
    }

    fn apply<'a>(&self, mut matches: Vec<ElementRef<'a>>) -> Vec<ElementRef<'a>> {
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

fn extract_inline_filters(input: &str) -> Result<(String, Vec<InlineFilter>), String> {
    let mut text = input.to_string();
    let mut filters = Vec::new();
    let mut from = 0usize;
    while let Some(found) = find_next_inline_filter(&text, from) {
        let prefix = text[..found.start]
            .trim_end()
            .trim_end_matches(['>', '+', '~'])
            .trim_end()
            .to_string();
        let selector = if prefix.is_empty() {
            None
        } else {
            Some(
                cached_selector(&prefix)
                    .map_err(|error| format!("invalid CSS selector `{prefix}`: {error}"))?,
            )
        };
        let filter = match found.kind {
            InlineFilterKind::Contains(text) => Filter::Contains(text),
            InlineFilterKind::ContainsOwn(text) => Filter::ContainsOwn(text),
            InlineFilterKind::Matches(pattern) => Filter::Matches(
                Regex::new(&pattern)
                    .map_err(|error| format!("invalid CSS :matches regex `{pattern}`: {error}"))?,
            ),
            InlineFilterKind::MatchesOwn(pattern) => {
                Filter::MatchesOwn(Regex::new(&pattern).map_err(|error| {
                    format!("invalid CSS :matchesOwn regex `{pattern}`: {error}")
                })?)
            }
            InlineFilterKind::Eq(value) => Filter::Eq(value),
            InlineFilterKind::Lt(value) => Filter::Lt(value),
            InlineFilterKind::Gt(value) => Filter::Gt(value),
            InlineFilterKind::First => Filter::First,
            InlineFilterKind::Last => Filter::Last,
        };
        filters.push((selector, filter));
        text.replace_range(found.start..found.end, "");
        from = found.start;
    }
    Ok((text, filters))
}

enum InlineFilterKind {
    Contains(String),
    ContainsOwn(String),
    Matches(String),
    MatchesOwn(String),
    Eq(i32),
    Lt(i32),
    Gt(i32),
    First,
    Last,
}

struct FoundInlineFilter {
    start: usize,
    end: usize,
    kind: InlineFilterKind,
}

fn unescape_selector_argument(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn parse_nonnegative_index(raw: &str) -> Option<i32> {
    raw.trim().parse::<i32>().ok().filter(|value| *value >= 0)
}

fn find_next_inline_filter(text: &str, from: usize) -> Option<FoundInlineFilter> {
    let bytes = text.as_bytes();
    let mut colon = from;
    while colon < bytes.len() {
        let rel = text[colon..].find(':')?;
        colon += rel;
        let after = colon + 1;
        let rest = &text[after..];
        const FUNCTION_NAMES: &[&str] = &[
            "containsOwn",
            "contains",
            "matchesOwn",
            "matches",
            "eq",
            "lt",
            "gt",
        ];
        let mut function_match = None;
        for name in FUNCTION_NAMES {
            if let Some(tail) = rest.strip_prefix(name) {
                if tail.starts_with('(') {
                    function_match = Some((*name, after + name.len()));
                    break;
                }
            }
        }
        if let Some((name, open_index)) = function_match {
            let mut depth = 0i32;
            let mut escaped = false;
            let mut close = None;
            for (offset, ch) in text[open_index..].char_indices() {
                if escaped {
                    escaped = false;
                    continue;
                }
                if ch == '\\' {
                    escaped = true;
                    continue;
                }
                match ch {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            close = Some(open_index + offset);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let close = close?;
            let raw_args = &text[open_index + 1..close];
            let kind = match name {
                "contains" => InlineFilterKind::Contains(unescape_selector_argument(raw_args)),
                "containsOwn" => {
                    InlineFilterKind::ContainsOwn(unescape_selector_argument(raw_args))
                }
                "matches" => InlineFilterKind::Matches(raw_args.to_string()),
                "matchesOwn" => InlineFilterKind::MatchesOwn(raw_args.to_string()),
                "eq" => InlineFilterKind::Eq(parse_nonnegative_index(raw_args)?),
                "lt" => InlineFilterKind::Lt(parse_nonnegative_index(raw_args)?),
                "gt" => InlineFilterKind::Gt(parse_nonnegative_index(raw_args)?),
                _ => unreachable!(),
            };
            return Some(FoundInlineFilter {
                start: colon,
                end: close + 1,
                kind,
            });
        }
        for (name, kind) in [
            ("first", InlineFilterKind::First),
            ("last", InlineFilterKind::Last),
        ] {
            if let Some(tail) = rest.strip_prefix(name) {
                let next = tail.chars().next();
                let valid_boundary = match next {
                    None => true,
                    Some(ch) => {
                        ch.is_whitespace() || matches!(ch, '>' | '+' | '~' | '.' | '#' | '[' | ':')
                    }
                };
                if valid_boundary {
                    return Some(FoundInlineFilter {
                        start: colon,
                        end: after + name.len(),
                        kind,
                    });
                }
            }
        }
        colon = after;
    }
    None
}

fn rewrite_class_selectors(selector: &str) -> String {
    let mut out = String::with_capacity(selector.len() + 16);
    let chars: Vec<char> = selector.chars().collect();
    let mut i = 0usize;
    let mut square = 0i32;
    let mut quote: Option<char> = None;
    while i < chars.len() {
        let ch = chars[i];
        if let Some(active) = quote {
            out.push(ch);
            if ch == '\\' && i + 1 < chars.len() {
                i += 1;
                out.push(chars[i]);
            } else if ch == active {
                quote = None;
            }
            i += 1;
            continue;
        }
        match ch {
            '"' | '\'' => {
                quote = Some(ch);
                out.push(ch);
                i += 1;
            }
            '\\' => {
                out.push(ch);
                i += 1;
                if i < chars.len() {
                    out.push(chars[i]);
                    i += 1;
                }
            }
            '[' => {
                square += 1;
                out.push(ch);
                i += 1;
            }
            ']' => {
                square -= 1;
                out.push(ch);
                i += 1;
            }
            '.' if square == 0 => {
                let start = i + 1;
                let mut j = start;
                let mut name = String::new();
                while j < chars.len() {
                    let c = chars[j];
                    if c == '\\' && j + 1 < chars.len() {
                        name.push(chars[j + 1]);
                        j += 2;
                    } else if c.is_alphanumeric() || matches!(c, '_' | '-' | '\u{80}'..) {
                        name.push(c);
                        j += 1;
                    } else {
                        break;
                    }
                }
                if name.is_empty() {
                    out.push('.');
                    i += 1;
                } else {
                    let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
                    out.push_str("[class~=\"");
                    out.push_str(&escaped);
                    out.push_str("\" i]");
                    i = j;
                }
            }
            _ => {
                out.push(ch);
                i += 1;
            }
        }
    }
    out
}

fn rewrite_attribute_selectors(selector: &str) -> String {
    let mut out = String::with_capacity(selector.len() + 8);
    let chars: Vec<char> = selector.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] != '[' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        let mut quote: Option<char> = None;
        while i < chars.len() {
            let ch = chars[i];
            if let Some(active) = quote {
                if ch == '\\' && i + 1 < chars.len() {
                    i += 2;
                    continue;
                }
                if ch == active {
                    quote = None;
                }
                i += 1;
            } else {
                match ch {
                    '"' | '\'' => {
                        quote = Some(ch);
                        i += 1;
                    }
                    '\\' => i += 2,
                    ']' => {
                        i += 1;
                        break;
                    }
                    _ => i += 1,
                }
            }
        }
        let bracket: String = chars[start..i].iter().collect();
        let inner = &bracket[1..bracket.len().saturating_sub(1)];
        let trimmed_inner = inner.trim();
        let mut operator_end = None;
        let mut operator_kind = None;
        let mut j = 0usize;
        let inner_chars: Vec<char> = trimmed_inner.chars().collect();
        let mut in_value_quote: Option<char> = None;
        while j < inner_chars.len() {
            let ch = inner_chars[j];
            if let Some(active) = in_value_quote {
                if ch == '\\' {
                    j += 2;
                    continue;
                }
                if ch == active {
                    in_value_quote = None;
                }
                j += 1;
                continue;
            }
            match ch {
                '"' | '\'' => {
                    in_value_quote = Some(ch);
                    j += 1;
                }
                '=' => {
                    let (start_op, kind) = if j > 0 {
                        match inner_chars[j - 1] {
                            '^' | '$' | '*' | '~' | '|' | '!' => (j - 1, inner_chars[j - 1]),
                            _ => (j, '='),
                        }
                    } else {
                        (j, '=')
                    };
                    operator_end = Some(j + 1);
                    operator_kind = Some(kind);
                    let _ = start_op;
                    break;
                }
                _ => j += 1,
            }
        }
        if let (Some(op_end), Some(kind)) = (operator_end, operator_kind) {
            let needs_flag = matches!(kind, '=' | '^' | '$' | '*');
            let value_part = trimmed_inner[op_end..].trim();
            let has_flag = {
                let mut pieces = value_part.rsplitn(2, char::is_whitespace);
                let last = pieces.next().unwrap_or("");
                let before = pieces.next().unwrap_or("");
                !before.is_empty() && (last == "i" || last == "s")
            };
            if needs_flag && !has_flag {
                out.push('[');
                out.push_str(trimmed_inner);
                out.push_str(" i]");
            } else {
                out.push_str(&bracket);
            }
        } else {
            out.push_str(&bracket);
        }
    }
    out
}

fn normalize_legacy_selector(raw: &str) -> String {
    let selector = raw.trim();
    if let Some(rest) = selector.strip_prefix("id.") {
        let rest = rest.split('.').next().unwrap_or("").trim();
        if !rest.is_empty() {
            return format!("#{rest}");
        }
    }
    if let Some(rest) = selector.strip_prefix("tag.") {
        let rest = rest.split('.').next().unwrap_or("").trim();
        if !rest.is_empty() {
            return rest.to_string();
        }
    }
    selector.trim_end_matches('.').to_string()
}

fn jsoup_has_class(el: ElementRef<'_>, class_name: &str) -> bool {
    let Some(class_attr) = el.value().attr("class") else {
        return false;
    };
    if class_attr.is_empty() {
        return false;
    }
    if class_attr.len() == class_name.len() {
        return class_attr.eq_ignore_ascii_case(class_name);
    }
    class_attr
        .split(char::is_whitespace)
        .filter(|token| !token.is_empty())
        .any(|token| token.len() == class_name.len() && token.eq_ignore_ascii_case(class_name))
}

fn collect_by_jsoup_class<'a>(el: ElementRef<'a>, class_name: &str, out: &mut Vec<ElementRef<'a>>) {
    if jsoup_has_class(el, class_name) {
        out.push(el);
    }
    for child in el.children() {
        if let Some(child_el) = ElementRef::wrap(child) {
            collect_by_jsoup_class(child_el, class_name, out);
        }
    }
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
                    return (base, Some(selection));
                }
            }
        }
    }
    static LEGACY: OnceLock<Regex> = OnceLock::new();
    let legacy = LEGACY.get_or_init(|| {
        Regex::new(r"^(.*?)([.!])(-?\d+(?::-?\d+)*)$").expect("valid legacy index regex")
    });
    if let Some(captures) = legacy.captures(trimmed) {
        let base = captures.get(1).map(|m| m.as_str()).unwrap_or("");
        let delim = captures.get(2).map(|m| m.as_str()).unwrap_or(".");
        let raw_indexes = captures.get(3).map(|m| m.as_str()).unwrap_or("");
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
        let mut part = raw_part.trim();
        if let Some(stripped) = part.strip_prefix('!') {
            exclude = true;
            part = stripped.trim_start();
        }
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
    outer_html(&doc.root_element())
}

#[derive(Debug, Clone, Serialize)]
pub struct SelectedContext {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub html: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ancestors: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prev: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub siblings: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    pub path: Vec<usize>,
}

fn path_from_root(el: ElementRef<'_>, root: ElementRef<'_>) -> Option<Vec<usize>> {
    let mut path = Vec::new();
    let mut current = el;
    while current != root {
        let parent = current.parent().and_then(ElementRef::wrap)?;
        let index = parent
            .children()
            .filter_map(ElementRef::wrap)
            .position(|child| child == current)?;
        path.push(index);
        current = parent;
    }
    path.reverse();
    Some(path)
}

fn is_descendant_or_self(el: ElementRef<'_>, root: ElementRef<'_>) -> bool {
    let mut current = el;
    loop {
        if current == root {
            return true;
        }
        match current.parent().and_then(ElementRef::wrap) {
            Some(parent) => current = parent,
            None => return false,
        }
    }
}

fn light_context_for_element(el: ElementRef<'_>, root: ElementRef<'_>) -> SelectedContext {
    SelectedContext {
        html: String::new(),
        parent: None,
        ancestors: Vec::new(),
        prev: None,
        next: None,
        siblings: Vec::new(),
        index: None,
        path: path_from_root(el, root).unwrap_or_default(),
    }
}

fn context_for_element(el: ElementRef<'_>, root: ElementRef<'_>) -> SelectedContext {
    let html = outer_html(&el);
    let mut ancestors = Vec::new();
    let mut current = el;
    while let Some(parent) = current.parent().and_then(ElementRef::wrap) {
        ancestors.push(outer_html(&parent));
        current = parent;
    }
    let parent = ancestors.first().cloned();
    let (prev, next, siblings, index) =
        if let Some(parent_el) = el.parent().and_then(ElementRef::wrap) {
            let siblings: Vec<(ElementRef<'_>, String)> = parent_el
                .children()
                .filter_map(ElementRef::wrap)
                .map(|child| (child, outer_html(&child)))
                .collect();
            let idx = siblings.iter().position(|(child, _)| *child == el);
            let prev = idx
                .and_then(|i| i.checked_sub(1))
                .map(|i| siblings[i].1.clone());
            let next = idx
                .and_then(|i| siblings.get(i + 1))
                .map(|(_, value)| value.clone());
            let values = siblings.into_iter().map(|(_, value)| value).collect();
            (prev, next, values, idx)
        } else {
            (None, None, vec![html.clone()], Some(0))
        };
    let path = path_from_root(el, root).unwrap_or_default();
    SelectedContext {
        html,
        parent,
        ancestors,
        prev,
        next,
        siblings,
        index,
        path,
    }
}

fn selected_elements<'a>(doc: &'a Html, css: &CssSelector) -> Vec<ElementRef<'a>> {
    if css.is_current() {
        doc.root_element()
            .children()
            .filter_map(ElementRef::wrap)
            .collect()
    } else {
        css.select_document(doc)
    }
}

#[cfg(test)]
pub fn select_outer_htmls(html: &str, selector: &str) -> Vec<String> {
    select_document_outer_html_contexts(html, selector)
        .into_iter()
        .map(|context| context.html)
        .collect()
}

#[cfg(test)]
pub fn element_context_at_path(
    root_html: &str,
    document_mode: bool,
    path: &[usize],
) -> Option<SelectedContext> {
    with_document(root_html, |doc| {
        context_at_path_in_doc(root_html, doc, document_mode, path)
    })
}

pub(crate) fn select_contexts_in_document(
    html: &str,
    doc: &Html,
    document_mode: bool,
    selector: &str,
) -> Vec<SelectedContext> {
    let Ok(css) = CssSelector::parse(selector) else {
        return Vec::new();
    };
    let root = if document_mode {
        doc.root_element()
    } else {
        wrapper_element(html, doc)
    };
    selected_elements(doc, &css)
        .into_iter()
        .filter(|element| is_descendant_or_self(*element, root))
        .map(|element| light_context_for_element(element, root))
        .collect()
}

pub(crate) fn select_contexts_in_element(
    doc: &Html,
    root: ElementRef<'_>,
    selector: &str,
) -> Vec<SelectedContext> {
    let Ok(css) = CssSelector::parse(selector) else {
        return Vec::new();
    };
    selected_elements(doc, &css)
        .into_iter()
        .filter(|element| is_descendant_or_self(*element, root))
        .map(|element| light_context_for_element(element, root))
        .collect()
}

#[cfg(test)]
pub fn select_document_outer_html_contexts(html: &str, selector: &str) -> Vec<SelectedContext> {
    let Ok(css) = CssSelector::parse(selector) else {
        return Vec::new();
    };
    with_document(html, |doc| {
        let root = doc.root_element();
        selected_elements(doc, &css)
            .into_iter()
            .map(|el| light_context_for_element(el, root))
            .collect()
    })
}

pub fn html_node_body(html: &str) -> String {
    with_document(html, |doc| {
        doc.root_element()
            .children()
            .filter_map(ElementRef::wrap)
            .find(|el| el.value().name() == "body")
            .map(|el| outer_html(&el))
            .unwrap_or_default()
    })
}

pub fn html_node_head(html: &str) -> String {
    with_document(html, |doc| {
        doc.root_element()
            .children()
            .filter_map(ElementRef::wrap)
            .find(|el| el.value().name() == "head")
            .map(|el| outer_html(&el))
            .unwrap_or_default()
    })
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

fn wrapper_element<'a>(html: &str, doc: &'a Html) -> ElementRef<'a> {
    let lower = html.trim_start().to_ascii_lowercase();
    if lower.starts_with("<html") || lower.starts_with("<!doctype") {
        return doc.root_element();
    }
    if lower.starts_with("<body") {
        let root = content_root(doc);
        if root.value().name() == "body" {
            return root;
        }
    }
    if lower.starts_with("<head") {
        if let Some(head) = doc
            .root_element()
            .children()
            .filter_map(ElementRef::wrap)
            .find(|el| el.value().name() == "head")
        {
            return head;
        }
    }
    let root = content_root(doc);
    root.children().find_map(ElementRef::wrap).unwrap_or(root)
}

fn element_attr<'a>(el: &ElementRef<'a>, name: &str) -> Option<&'a str> {
    el.value()
        .attrs()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
}

fn matching_contexts<'a>(root: ElementRef<'a>, matches: &[ElementRef<'a>]) -> Vec<SelectedContext> {
    matches
        .iter()
        .map(|element| light_context_for_element(*element, root))
        .collect()
}

fn collect_elements_where<'a>(
    el: ElementRef<'a>,
    predicate: &mut impl FnMut(ElementRef<'a>) -> bool,
    out: &mut Vec<ElementRef<'a>>,
) {
    if predicate(el) {
        out.push(el);
    }
    for child in el.children() {
        if let Some(child_el) = ElementRef::wrap(child) {
            collect_elements_where(child_el, predicate, out);
        }
    }
}

pub fn html_node_wrapper_depth(html: &str) -> usize {
    let fragment = parse_fragment(html);
    let Some(mut current) = fragment
        .root_element()
        .children()
        .filter_map(ElementRef::wrap)
        .next()
    else {
        return 0;
    };
    let mut depth = 1;
    while let Some(child) = current.children().filter_map(ElementRef::wrap).next() {
        depth += 1;
        current = child;
    }
    depth
}

/// Select descendant-or-self elements using Jsoup's `getElementsBy*` family.
/// Returns full selection contexts so JS mutation and traversal keep working.
fn collect_matching_elements<'a>(
    root: ElementRef<'a>,
    op: &str,
    key: &str,
    value: &str,
) -> Vec<ElementRef<'a>> {
    let mut matches = Vec::new();
    match op {
        "tag" => collect_elements_where(
            root,
            &mut |el| el.value().name().eq_ignore_ascii_case(key),
            &mut matches,
        ),
        "id" => collect_elements_where(
            root,
            &mut |el| element_attr(&el, "id").is_some_and(|v| v == value),
            &mut matches,
        ),
        "class" => collect_by_jsoup_class(root, value, &mut matches),
        "attr" => collect_elements_where(
            root,
            &mut |el| element_attr(&el, key).is_some(),
            &mut matches,
        ),
        "attrStarting" => {
            let prefix = key.to_lowercase();
            collect_elements_where(
                root,
                &mut |el| {
                    el.value()
                        .attrs()
                        .any(|(name, _)| name.to_lowercase().starts_with(&prefix))
                },
                &mut matches,
            )
        }
        "attrValue" => {
            let needle = value.to_lowercase();
            collect_elements_where(
                root,
                &mut |el| element_attr(&el, key).is_some_and(|v| v.to_lowercase() == needle),
                &mut matches,
            )
        }
        "attrValueNot" => {
            let needle = value.to_lowercase();
            collect_elements_where(
                root,
                &mut |el| element_attr(&el, key).is_none_or(|v| v.to_lowercase() != needle),
                &mut matches,
            )
        }
        "attrValueStarting" => {
            let needle = value.to_lowercase();
            collect_elements_where(
                root,
                &mut |el| {
                    element_attr(&el, key).is_some_and(|v| v.to_lowercase().starts_with(&needle))
                },
                &mut matches,
            )
        }
        "attrValueEnding" => {
            let needle = value.to_lowercase();
            collect_elements_where(
                root,
                &mut |el| {
                    element_attr(&el, key).is_some_and(|v| v.to_lowercase().ends_with(&needle))
                },
                &mut matches,
            )
        }
        "attrValueContaining" => {
            let needle = value.to_lowercase();
            collect_elements_where(
                root,
                &mut |el| {
                    element_attr(&el, key).is_some_and(|v| v.to_lowercase().contains(&needle))
                },
                &mut matches,
            )
        }
        "attrValueMatching" => {
            let pattern = Regex::new(value);
            collect_elements_where(
                root,
                &mut |el| {
                    pattern
                        .as_ref()
                        .is_ok_and(|re| element_attr(&el, key).is_some_and(|v| re.is_match(v)))
                },
                &mut matches,
            )
        }
        _ => {}
    }
    matches
}

/// Select descendant-or-self elements using Jsoup's `getElementsBy*` family
/// directly on an already parsed document subtree.
pub(crate) fn select_by_in_document(
    doc: &Html,
    html: &str,
    document_mode: bool,
    path: &[usize],
    op: &str,
    key: &str,
    value: &str,
) -> Vec<SelectedContext> {
    let Some(root) = element_at_path(html, doc, document_mode, path) else {
        return Vec::new();
    };
    let matches = collect_matching_elements(root, op, key, value);
    matching_contexts(root, &matches)
}
fn content_root(doc: &Html) -> ElementRef<'_> {
    let selector = Selector::parse("body").expect("valid body selector");
    doc.select(&selector)
        .next()
        .unwrap_or_else(|| doc.root_element())
}

fn collect_element_data(el: ElementRef<'_>, out: &mut String) {
    let name = el.value().name();
    if name == "script" || name == "style" {
        for child in el.children() {
            if let Some(text) = child.value().as_text() {
                out.push_str(&text.text);
            }
        }
        return;
    }
    for child in el.children() {
        match child.value() {
            Node::Comment(comment) => out.push_str(&comment.comment),
            Node::Element(_) => {
                if let Some(child_el) = ElementRef::wrap(child) {
                    collect_element_data(child_el, out);
                }
            }
            _ => {}
        }
    }
}

fn append_element_text(el: ElementRef<'_>, out: &mut String) {
    let name = el.value().name();
    if !out.is_empty() && (name == "br" || is_jsoup_block(name)) && !last_char_is_whitespace(out) {
        out.push(' ');
    }
    // Jsoup's TextNode traversal does not expose script/style data as text,
    // while their block boundaries still separate surrounding text.
    if name == "script" || name == "style" {
        return;
    }
    for child in el.children() {
        if let Some(node) = child.value().as_text() {
            append_normalised_whitespace(out, &node.text);
        } else if let Some(child_el) = ElementRef::wrap(child) {
            append_element_text(child_el, out);
        }
    }
}

pub fn element_text(el: &ElementRef<'_>) -> String {
    let mut text = String::new();
    append_element_text(*el, &mut text);
    text.trim().to_string()
}

pub fn own_text(el: &ElementRef<'_>) -> String {
    let mut text = String::new();
    for child in el.children() {
        if let Some(node) = child.value().as_text() {
            append_normalised_whitespace(&mut text, &node.text);
        } else if let Some(child_el) = ElementRef::wrap(child) {
            if child_el.value().name() == "br"
                && !text.is_empty()
                && !last_char_is_whitespace(&text)
            {
                text.push(' ');
            }
        }
    }
    text.trim().to_string()
}

pub fn text_nodes(el: &ElementRef<'_>) -> String {
    // Jsoup's TextNode.text() normalises whitespace, then Legado trims ASCII
    // control/space characters (`it <= ' '`) from each direct text node.
    let mut out = Vec::new();
    for child in el.children() {
        if let Some(text) = child.value().as_text() {
            let normalised = normalise_jsoup_whitespace(&text.text);
            let trimmed = normalised.trim_matches(|ch: char| ch <= ' ');
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
    }
    out.join("\n")
}

pub fn inner_html(el: &ElementRef<'_>) -> String {
    // Jsoup's `Element.html()` returns raw inner HTML, including script/style.
    // Legado only strips script/style for the CSS `@html` extractor.
    let mut out = String::new();
    write_children(*el, &mut out, false);
    out
}

pub fn outer_html(el: &ElementRef<'_>) -> String {
    serialize_element(*el, false)
}

// Legado CSS @html returns outer HTML with script/style elements removed.
pub fn outer_html_without_scripts(el: &ElementRef<'_>) -> String {
    serialize_element(*el, true)
}

fn serialize_element(el: ElementRef<'_>, skip_script_style: bool) -> String {
    let mut out = String::new();
    write_element(el, &mut out, skip_script_style);
    out
}

fn write_element(el: ElementRef<'_>, out: &mut String, skip_script_style: bool) {
    let name = el.value().name();
    if skip_script_style && (name == "script" || name == "style") {
        return;
    }
    out.push('<');
    out.push_str(name);
    // scraper stores attributes in a hash map; sort them so serialization is
    // deterministic. Jsoup preserves source order, which scraper does not keep.
    let mut attrs: Vec<(&str, &str)> = el.value().attrs().collect();
    attrs.sort_by(|left, right| left.0.cmp(right.0));
    for (key, value) in attrs {
        out.push(' ');
        out.push_str(key);
        if !should_collapse_attribute(key, value) {
            out.push_str("=\"");
            escape_html_attr(value, out);
            out.push('"');
        }
    }
    out.push('>');
    if !is_void_element(name) {
        if name == "script" || name == "style" {
            for child in el.children() {
                if let Some(text) = child.value().as_text() {
                    out.push_str(&text.text);
                }
            }
        } else {
            write_children(el, out, skip_script_style);
        }
        out.push_str("</");
        out.push_str(name);
        out.push('>');
    }
}

fn write_children(el: ElementRef<'_>, out: &mut String, skip_script_style: bool) {
    for child in el.children() {
        match child.value() {
            Node::Text(text) => escape_html_text(&text.text, out),
            Node::Comment(comment) => {
                out.push_str("<!--");
                out.push_str(&comment.comment);
                out.push_str("-->");
            }
            Node::Element(_) => {
                if let Some(child_el) = ElementRef::wrap(child) {
                    write_element(child_el, out, skip_script_style);
                }
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy)]
enum AttrEdit<'a> {
    None,
    Set(&'a str, &'a str),
    Remove(&'a str),
    AddClass(&'a str),
    RemoveClass(&'a str),
}

fn edited_attrs(el: ElementRef<'_>, edit: AttrEdit<'_>) -> Vec<(String, String)> {
    let mut attrs: Vec<(String, String)> = el
        .value()
        .attrs()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
    apply_attr_edit(&mut attrs, edit);
    attrs.sort_by(|left, right| left.0.cmp(&right.0));
    attrs
}

fn apply_attr_edit(attrs: &mut Vec<(String, String)>, edit: AttrEdit<'_>) {
    match edit {
        AttrEdit::None => {}
        AttrEdit::Set(name, value) => {
            if let Some(existing) = attrs
                .iter_mut()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
            {
                existing.0 = name.to_string();
                existing.1 = value.to_string();
            } else {
                attrs.push((name.to_string(), value.to_string()));
            }
        }
        AttrEdit::Remove(name) => {
            attrs.retain(|(key, _)| !key.eq_ignore_ascii_case(name));
        }
        AttrEdit::AddClass(classes) => {
            let current = attrs
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case("class"))
                .map(|(_, value)| value.trim().to_string())
                .unwrap_or_default();
            let addition = classes.trim();
            if !addition.is_empty() {
                let combined = if current.is_empty() {
                    addition.to_string()
                } else {
                    let mut tokens: Vec<&str> = current.split_whitespace().collect();
                    for token in addition.split_whitespace() {
                        if !tokens.contains(&token) {
                            tokens.push(token);
                        }
                    }
                    tokens.join(" ")
                };
                if let Some(existing) = attrs
                    .iter_mut()
                    .find(|(key, _)| key.eq_ignore_ascii_case("class"))
                {
                    existing.0 = "class".to_string();
                    existing.1 = combined;
                } else {
                    attrs.push(("class".to_string(), combined));
                }
            }
        }
        AttrEdit::RemoveClass(classes) => {
            let remove: Vec<&str> = classes.split_whitespace().collect();
            if let Some(existing) = attrs
                .iter_mut()
                .find(|(key, _)| key.eq_ignore_ascii_case("class"))
            {
                let kept: Vec<&str> = existing
                    .1
                    .split_whitespace()
                    .filter(|token| !remove.contains(token))
                    .collect();
                existing.0 = "class".to_string();
                existing.1 = kept.join(" ");
            }
        }
    }
}

fn write_open_tag(el: ElementRef<'_>, edit: AttrEdit<'_>, out: &mut String) {
    let name = el.value().name();
    out.push('<');
    out.push_str(name);
    for (key, value) in edited_attrs(el, edit) {
        out.push(' ');
        out.push_str(&key);
        if !should_collapse_attribute(&key, &value) {
            out.push_str("=\"");
            escape_html_attr(&value, out);
            out.push('"');
        }
    }
    out.push('>');
}

fn write_close_tag(name: &str, out: &mut String) {
    out.push_str("</");
    out.push_str(name);
    out.push('>');
}

fn write_wrapped(wrapper: ElementRef<'_>, target: ElementRef<'_>, out: &mut String) {
    let tag = wrapper.value().name();
    write_open_tag(wrapper, AttrEdit::None, out);
    if is_void_element(tag) {
        return;
    }
    let first_el = wrapper.children().filter_map(ElementRef::wrap).next();
    let mut wrote_target = false;
    if let Some(first_el) = first_el {
        // Jsoup wraps into the deepest first child of the parsed wrapper while
        // preserving any text/comments and later children around it.
        for child in wrapper.children() {
            match child.value() {
                Node::Text(text) => escape_html_text(&text.text, out),
                Node::Comment(comment) => {
                    out.push_str("<!--");
                    out.push_str(&comment.comment);
                    out.push_str("-->");
                }
                Node::Element(_) => {
                    if let Some(child_el) = ElementRef::wrap(child) {
                        if !wrote_target && child_el == first_el {
                            write_wrapped(child_el, target, out);
                            wrote_target = true;
                        } else {
                            write_element(child_el, out, false);
                        }
                    }
                }
                _ => {}
            }
        }
    } else {
        write_children(wrapper, out, false);
    }
    if !wrote_target {
        write_element(target, out, false);
    }
    write_close_tag(tag, out);
}

fn write_element_with_mutation(
    el: ElementRef<'_>,
    path: &[usize],
    op: &str,
    name: &str,
    value: &str,
    out: &mut String,
    mut target: Option<&mut Option<String>>,
) -> bool {
    if !path.is_empty() {
        let tag = el.value().name();
        out.push('<');
        out.push_str(tag);
        let mut attrs: Vec<(&str, &str)> = el.value().attrs().collect();
        attrs.sort_by(|left, right| left.0.cmp(right.0));
        for (key, value) in attrs {
            out.push(' ');
            out.push_str(key);
            if !should_collapse_attribute(key, value) {
                out.push_str("=\"");
                escape_html_attr(value, out);
                out.push('"');
            }
        }
        out.push('>');
        if is_void_element(tag) {
            return false;
        }
        if tag == "script" || tag == "style" {
            for child in el.children() {
                if let Some(text) = child.value().as_text() {
                    out.push_str(&text.text);
                }
            }
            write_close_tag(tag, out);
            return false;
        }
        let mut found = false;
        let mut child_element_index = 0usize;
        for child in el.children() {
            match child.value() {
                Node::Text(text) => escape_html_text(&text.text, out),
                Node::Comment(comment) => {
                    out.push_str("<!--");
                    out.push_str(&comment.comment);
                    out.push_str("-->");
                }
                Node::Element(_) => {
                    if let Some(child_el) = ElementRef::wrap(child) {
                        if !found && child_element_index == path[0] {
                            found = write_element_with_mutation(
                                child_el,
                                &path[1..],
                                op,
                                name,
                                value,
                                out,
                                target.as_deref_mut(),
                            );
                        } else {
                            write_element(child_el, out, false);
                        }
                        child_element_index += 1;
                    }
                }
                _ => {}
            }
        }
        write_close_tag(tag, out);
        return found;
    }
    let tag = el.value().name();
    let capture_target = target.is_some()
        && matches!(
            op,
            "attr"
                | "removeAttr"
                | "remove_attr"
                | "addClass"
                | "removeClass"
                | "text"
                | "html"
                | "empty"
                | "append"
                | "appendChild"
                | "appendText"
                | "prepend"
                | "prependText"
        );
    let target_start = out.len();
    let found = match op {
        "remove" => true,
        "before" => {
            out.push_str(value);
            write_element(el, out, false);
            true
        }
        "after" => {
            write_element(el, out, false);
            out.push_str(value);
            true
        }
        "replaceWith" | "replace_with" => {
            out.push_str(value);
            true
        }
        "attr" => {
            write_open_tag(el, AttrEdit::Set(name, value), out);
            if !is_void_element(tag) {
                write_children(el, out, false);
                write_close_tag(tag, out);
            }
            true
        }
        "removeAttr" | "remove_attr" => {
            write_open_tag(el, AttrEdit::Remove(name), out);
            if !is_void_element(tag) {
                write_children(el, out, false);
                write_close_tag(tag, out);
            }
            true
        }
        "addClass" => {
            write_open_tag(el, AttrEdit::AddClass(value), out);
            if !is_void_element(tag) {
                write_children(el, out, false);
                write_close_tag(tag, out);
            }
            true
        }
        "removeClass" => {
            write_open_tag(el, AttrEdit::RemoveClass(value), out);
            if !is_void_element(tag) {
                write_children(el, out, false);
                write_close_tag(tag, out);
            }
            true
        }
        "text" => {
            write_open_tag(el, AttrEdit::None, out);
            if !is_void_element(tag) {
                escape_html_text(value, out);
                write_close_tag(tag, out);
            }
            true
        }
        "html" => {
            write_open_tag(el, AttrEdit::None, out);
            if !is_void_element(tag) {
                out.push_str(value);
                write_close_tag(tag, out);
            }
            true
        }
        "empty" => {
            write_open_tag(el, AttrEdit::None, out);
            if !is_void_element(tag) {
                write_close_tag(tag, out);
            }
            true
        }
        "append" | "appendChild" => {
            write_open_tag(el, AttrEdit::None, out);
            if !is_void_element(tag) {
                write_children(el, out, false);
                out.push_str(value);
                write_close_tag(tag, out);
            }
            true
        }
        "appendText" => {
            write_open_tag(el, AttrEdit::None, out);
            if !is_void_element(tag) {
                write_children(el, out, false);
                escape_html_text(value, out);
                write_close_tag(tag, out);
            }
            true
        }
        "prepend" => {
            write_open_tag(el, AttrEdit::None, out);
            if !is_void_element(tag) {
                out.push_str(value);
                write_children(el, out, false);
                write_close_tag(tag, out);
            }
            true
        }
        "prependText" => {
            write_open_tag(el, AttrEdit::None, out);
            if !is_void_element(tag) {
                escape_html_text(value, out);
                write_children(el, out, false);
                write_close_tag(tag, out);
            }
            true
        }
        "unwrap" => {
            write_children(el, out, false);
            true
        }
        "wrap" => {
            let fragment = parse_fragment(value);
            let wrapper = fragment
                .root_element()
                .children()
                .filter_map(ElementRef::wrap)
                .next();
            match wrapper {
                Some(wrapper) => {
                    write_wrapped(wrapper, el, out);
                    true
                }
                None => {
                    write_element(el, out, false);
                    true
                }
            }
        }
        _ => {
            write_element(el, out, false);
            true
        }
    };
    if found && capture_target {
        if let Some(slot) = target {
            *slot = Some(out[target_start..].to_string());
        }
    }
    found
}

/// Mutate an element and return both the new root HTML and the serialized
/// targeted element when the operation keeps it at the same path. Capturing
/// it during the same serialization pass avoids reparsing the whole document
/// in the JS DOM shim.
pub fn mutate_element_html_with_target(
    root_html: &str,
    document_mode: bool,
    path: &[usize],
    op: &str,
    name: &str,
    value: &str,
) -> Option<(String, Option<String>)> {
    let doc = cached_document(root_html);
    let root = if document_mode {
        doc.root_element()
    } else {
        wrapper_element(root_html, &doc)
    };
    let mut out = String::new();
    let mut target = None;
    let found =
        write_element_with_mutation(root, path, op, name, value, &mut out, Some(&mut target));
    found.then_some((out, target))
}

pub(crate) struct DocumentMutation {
    pub root: String,
    pub target: Option<String>,
}

fn node_id_at_path(doc: &Html, root_id: NodeId, path: &[usize]) -> Option<NodeId> {
    let mut current = ElementRef::wrap(doc.tree.get(root_id)?)?;
    for index in path {
        current = current
            .children()
            .filter_map(ElementRef::wrap)
            .nth(*index)?;
    }
    Some(current.id())
}

fn clone_subtree(source: NodeRef<'_, Node>, doc: &mut Html) -> Option<NodeId> {
    let value = source.value().clone();
    let id = doc.tree.orphan(value).id();
    for child in source.children() {
        let child_id = clone_subtree(child, doc)?;
        doc.tree.get_mut(id)?.append_id(child_id);
    }
    Some(id)
}

fn clone_fragment_children(doc: &mut Html, html: &str) -> Vec<NodeId> {
    let fragment = parse_fragment(html);
    let root = fragment.root_element();
    root.children()
        .filter_map(|child| clone_subtree(child, doc))
        .collect()
}

fn text_node(value: &str) -> Node {
    Node::Text(scraper::node::Text {
        text: scraper::StrTendril::from(value),
    })
}

fn orphan_text(doc: &mut Html, value: &str) -> NodeId {
    doc.tree.orphan(text_node(value)).id()
}

fn edit_node_attrs(doc: &mut Html, node_id: NodeId, edit: AttrEdit<'_>) {
    let Some(mut node) = doc.tree.get_mut(node_id) else {
        return;
    };
    let Some(element) = node.value().as_element() else {
        return;
    };
    let element_name = element.name.clone();
    let mut attrs: Vec<(String, String)> = element
        .attrs()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
    apply_attr_edit(&mut attrs, edit);
    attrs.sort_by(|left, right| left.0.cmp(&right.0));
    let attributes: Vec<html5ever::Attribute> = attrs
        .into_iter()
        .map(|(key, value)| html5ever::Attribute {
            name: QualName::new(None, ns!(), LocalName::from(key)),
            value: scraper::StrTendril::from(value),
        })
        .collect();
    *node.value() = Node::Element(ScraperElement::new(element_name, attributes));
}

fn clear_node_children(doc: &mut Html, node_id: NodeId) {
    let Some(mut node) = doc.tree.get_mut(node_id) else {
        return;
    };
    while let Some(mut child) = node.first_child() {
        child.detach();
    }
}

fn append_nodes(doc: &mut Html, node_id: NodeId, nodes: Vec<NodeId>) {
    for child in nodes {
        if let Some(mut node) = doc.tree.get_mut(node_id) {
            node.append_id(child);
        }
    }
}

fn prepend_nodes(doc: &mut Html, node_id: NodeId, nodes: Vec<NodeId>) {
    for child in nodes.into_iter().rev() {
        if let Some(mut node) = doc.tree.get_mut(node_id) {
            node.prepend_id(child);
        }
    }
}

fn insert_nodes_before(doc: &mut Html, node_id: NodeId, nodes: Vec<NodeId>) {
    for child in nodes {
        if let Some(mut node) = doc.tree.get_mut(node_id) {
            node.insert_id_before(child);
        }
    }
}

fn insert_after_all(doc: &mut Html, node_id: NodeId, nodes: Vec<NodeId>) {
    let mut anchor = node_id;
    for child in nodes {
        if let Some(mut node) = doc.tree.get_mut(anchor) {
            node.insert_id_after(child);
            anchor = child;
        } else {
            return;
        }
    }
}

fn detach_node(doc: &mut Html, node_id: NodeId) {
    if let Some(mut node) = doc.tree.get_mut(node_id) {
        node.detach();
    }
}

fn replace_node_children(doc: &mut Html, node_id: NodeId, nodes: Vec<NodeId>) {
    clear_node_children(doc, node_id);
    append_nodes(doc, node_id, nodes);
}

fn set_node_text(doc: &mut Html, node_id: NodeId, value: &str) {
    clear_node_children(doc, node_id);
    if !value.is_empty() {
        let text = orphan_text(doc, value);
        append_nodes(doc, node_id, vec![text]);
    }
}

fn wrap_node(doc: &mut Html, node_id: NodeId, wrapper_id: NodeId) {
    if let Some(mut target) = doc.tree.get_mut(node_id) {
        target.insert_id_before(wrapper_id);
    }
    detach_node(doc, node_id);
    let mut holder = wrapper_id;
    loop {
        let next = doc.tree.get(holder).and_then(|node| {
            node.children()
                .filter_map(ElementRef::wrap)
                .next()
                .map(|element| element.id())
        });
        match next {
            Some(child) => holder = child,
            None => break,
        }
    }
    if let Some(mut target) = doc.tree.get_mut(holder) {
        target.append_id(node_id);
    }
}

fn unwrap_node(doc: &mut Html, node_id: NodeId) {
    let child_ids: Vec<NodeId> = match doc.tree.get(node_id) {
        Some(node) => node.children().map(|child| child.id()).collect(),
        None => return,
    };
    for child_id in child_ids {
        detach_node(doc, child_id);
        if let Some(mut target) = doc.tree.get_mut(node_id) {
            target.insert_id_before(child_id);
        }
    }
    detach_node(doc, node_id);
}

/// Apply a JS DOM mutation directly to the registered document tree.
pub(crate) fn mutate_document_tree(
    doc: &mut Html,
    html: &str,
    document_mode: bool,
    path: &[usize],
    op: &str,
    name: &str,
    value: &str,
) -> Option<DocumentMutation> {
    let root_id = if document_mode {
        doc.root_element().id()
    } else {
        wrapper_element(html, doc).id()
    };
    let target_id = node_id_at_path(doc, root_id, path)?;
    let tag = doc
        .tree
        .get(target_id)?
        .value()
        .as_element()?
        .name()
        .to_string();
    let void = is_void_element(&tag);
    let capture_target = matches!(
        op,
        "attr"
            | "removeAttr"
            | "remove_attr"
            | "addClass"
            | "removeClass"
            | "text"
            | "html"
            | "empty"
            | "append"
            | "appendChild"
            | "appendText"
            | "prepend"
            | "prependText"
    );
    match op {
        "remove" => detach_node(doc, target_id),
        "before" => {
            let nodes = clone_fragment_children(doc, value);
            insert_nodes_before(doc, target_id, nodes);
        }
        "after" => {
            let nodes = clone_fragment_children(doc, value);
            insert_after_all(doc, target_id, nodes);
        }
        "replaceWith" | "replace_with" => {
            let nodes = clone_fragment_children(doc, value);
            insert_nodes_before(doc, target_id, nodes);
            detach_node(doc, target_id);
        }
        "attr" => edit_node_attrs(doc, target_id, AttrEdit::Set(name, value)),
        "removeAttr" | "remove_attr" => edit_node_attrs(doc, target_id, AttrEdit::Remove(name)),
        "addClass" => edit_node_attrs(doc, target_id, AttrEdit::AddClass(value)),
        "removeClass" => edit_node_attrs(doc, target_id, AttrEdit::RemoveClass(value)),
        "text" => {
            if !void {
                set_node_text(doc, target_id, value);
            }
        }
        "html" => {
            if !void {
                let nodes = clone_fragment_children(doc, value);
                replace_node_children(doc, target_id, nodes);
            }
        }
        "empty" => {
            if !void {
                clear_node_children(doc, target_id);
            }
        }
        "append" | "appendChild" => {
            if !void {
                let nodes = clone_fragment_children(doc, value);
                append_nodes(doc, target_id, nodes);
            }
        }
        "appendText" => {
            if !void && !value.is_empty() {
                let text = orphan_text(doc, value);
                append_nodes(doc, target_id, vec![text]);
            }
        }
        "prepend" => {
            if !void {
                let nodes = clone_fragment_children(doc, value);
                prepend_nodes(doc, target_id, nodes);
            }
        }
        "prependText" => {
            if !void && !value.is_empty() {
                let text = orphan_text(doc, value);
                prepend_nodes(doc, target_id, vec![text]);
            }
        }
        "unwrap" => unwrap_node(doc, target_id),
        "wrap" => {
            let wrapper_id = {
                let fragment = parse_fragment(value);
                fragment
                    .root_element()
                    .children()
                    .filter_map(ElementRef::wrap)
                    .next()
                    .and_then(|element| clone_subtree(*element, doc))
            };
            if let Some(wrapper_id) = wrapper_id {
                wrap_node(doc, target_id, wrapper_id);
            }
        }
        _ => {}
    }
    let root = doc
        .tree
        .get(root_id)
        .and_then(ElementRef::wrap)
        .map(|element| outer_html(&element))?;
    let target = if capture_target {
        doc.tree
            .get(target_id)
            .and_then(ElementRef::wrap)
            .map(|element| outer_html(&element))
    } else {
        None
    };
    Some(DocumentMutation { root, target })
}

/// Return the current outer HTML at an element path, if it still exists.
pub(crate) fn element_at_path<'a>(
    html: &str,
    doc: &'a Html,
    document_mode: bool,
    path: &[usize],
) -> Option<ElementRef<'a>> {
    let mut current = if document_mode {
        doc.root_element()
    } else {
        wrapper_element(html, doc)
    };
    for index in path {
        current = current
            .children()
            .filter_map(ElementRef::wrap)
            .nth(*index)?;
    }
    Some(current)
}

pub(crate) fn outer_html_at_path_in_doc(
    html: &str,
    doc: &Html,
    document_mode: bool,
    path: &[usize],
) -> Option<String> {
    element_at_path(html, doc, document_mode, path).map(|element| outer_html(&element))
}

pub(crate) fn context_at_path_in_doc(
    html: &str,
    doc: &Html,
    document_mode: bool,
    path: &[usize],
) -> Option<SelectedContext> {
    let root = if document_mode {
        doc.root_element()
    } else {
        wrapper_element(html, doc)
    };
    let mut current = root;
    for index in path {
        current = current
            .children()
            .filter_map(ElementRef::wrap)
            .nth(*index)?;
    }
    Some(context_for_element(current, root))
}

pub(crate) fn element_children_contexts(el: ElementRef<'_>) -> Vec<SelectedContext> {
    el.children()
        .filter_map(ElementRef::wrap)
        .map(|child| light_context_for_element(child, el))
        .collect()
}

pub(crate) fn element_attr_value(el: &ElementRef<'_>, name: &str) -> Option<String> {
    if let Some(abs_attr) = name.strip_prefix("abs:") {
        resolve_abs_attribute(el, abs_attr)
    } else {
        element_attr(el, name).map(str::to_string)
    }
}

pub(crate) fn element_has_class_value(el: &ElementRef<'_>, class_name: &str) -> bool {
    jsoup_has_class(*el, class_name)
}

pub(crate) fn element_title_value(el: &ElementRef<'_>) -> String {
    fn find_title(el: ElementRef<'_>) -> Option<String> {
        if el.value().name().eq_ignore_ascii_case("title") {
            return Some(el.text().collect::<String>());
        }
        for child in el.children() {
            if let Some(child_el) = ElementRef::wrap(child) {
                if let Some(title) = find_title(child_el) {
                    return Some(title);
                }
            }
        }
        None
    }
    find_title(*el).unwrap_or_default().trim().to_string()
}

pub(crate) fn element_data_value(el: &ElementRef<'_>) -> String {
    let mut out = String::new();
    collect_element_data(*el, &mut out);
    out
}

/// Load the parent/ancestor/sibling context for one element path on demand.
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
            let value = if let Some(abs_attr) = attr.strip_prefix("abs:") {
                resolve_abs_attribute(el, abs_attr)?
            } else {
                element_attr(el, attr)?.to_string()
            };
            if value.trim().is_empty() {
                None
            } else {
                Some(value)
            }
        }
    }
}

fn resolve_abs_attribute(el: &ElementRef<'_>, attr: &str) -> Option<String> {
    let raw = element_attr(el, attr)?.trim();
    let mut root = *el;
    while let Some(parent) = root.parent().and_then(ElementRef::wrap) {
        root = parent;
    }
    let base = Selector::parse("base[href]")
        .ok()
        .and_then(|selector| root.select(&selector).next())
        .and_then(|base| element_attr(&base, "href"))
        .and_then(|href| url::Url::parse(href.trim()).ok());
    if url::Url::parse(raw).is_ok() {
        return Some(raw.to_string());
    }
    base.and_then(|base| base.join(raw).ok())
        .map(|url| url.to_string())
}

pub fn is_attribute_extractor(extractor: &str) -> bool {
    let lower = extractor.trim().to_ascii_lowercase();
    !matches!(
        lower.as_str(),
        "" | "text"
            | "@text"
            | "owntext"
            | "@owntext"
            | "textnodes"
            | "@textnodes"
            | "html"
            | "@html"
            | "all"
            | "@all"
            | "outerhtml"
            | "@outerhtml"
            | "innerhtml"
            | "@innerhtml"
    )
}

fn non_empty(value: String) -> Option<String> {
    if value.is_empty() {
        None
    } else {
        Some(value)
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

pub const MAX_XPATH_XML_NODES: usize = 200_000;
pub const MAX_XPATH_XML_DEPTH: usize = 256;
pub const MAX_XPATH_XML_BYTES: usize = 64 * 1024 * 1024;

struct XmlWriteBudget {
    nodes: usize,
    bytes: usize,
}

thread_local! {
    static XPATH_CACHE: RefCell<Vec<(String, Rc<sxd_xpath::XPath>)>> =
        const { RefCell::new(Vec::new()) };
}

const MAX_XPATH_CACHE_ENTRIES: usize = 64;

fn cached_xpath(path: &str) -> Option<Rc<sxd_xpath::XPath>> {
    let cached = XPATH_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        let index = cache.iter().position(|(key, _)| key == path)?;
        let item = cache.remove(index);
        let result = Rc::clone(&item.1);
        cache.insert(0, item);
        Some(result)
    });
    if let Some(result) = cached {
        return Some(result);
    }
    let built = match sxd_xpath::Factory::new().build(path) {
        Ok(Some(evaluator)) => Rc::new(evaluator),
        _ => return None,
    };
    XPATH_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if cache.len() >= MAX_XPATH_CACHE_ENTRIES {
            cache.pop();
        }
        cache.insert(0, (path.to_string(), Rc::clone(&built)));
    });
    Some(built)
}

fn build_xpath_element<'d>(
    xdoc: sxd_document::dom::Document<'d>,
    el: ElementRef<'_>,
    budget: &mut XmlWriteBudget,
    depth: usize,
) -> Option<sxd_document::dom::Element<'d>> {
    if depth > MAX_XPATH_XML_DEPTH || budget.nodes >= MAX_XPATH_XML_NODES {
        return None;
    }
    budget.nodes += 1;
    let name = el.value().name();
    budget.bytes = budget.bytes.saturating_add(name.len() + 5);
    if budget.bytes > MAX_XPATH_XML_BYTES {
        return None;
    }
    let valid_name = |name: &str| {
        let mut chars = name.chars();
        match chars.next() {
            Some(ch) if ch.is_ascii_alphabetic() || ch == '_' => {}
            _ => return false,
        }
        chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | ':'))
    };
    let element = xdoc.create_element(name);
    let mut seen = std::collections::HashSet::new();
    for (key, value) in el.value().attrs() {
        if !valid_name(key) || !seen.insert(key) {
            continue;
        }
        budget.bytes = budget.bytes.saturating_add(key.len() + value.len() + 4);
        if budget.bytes > MAX_XPATH_XML_BYTES {
            return None;
        }
        element.set_attribute_value(key, value);
    }
    for child in el.children() {
        match ElementRef::wrap(child) {
            Some(child_el) => {
                let built = build_xpath_element(xdoc, child_el, budget, depth + 1)?;
                element.append_child(built);
            }
            None => {
                if let Some(text) = child.value().as_text() {
                    budget.bytes = budget.bytes.saturating_add(text.text.len());
                    if budget.bytes > MAX_XPATH_XML_BYTES {
                        return None;
                    }
                    element.append_child(xdoc.create_text(&text.text));
                }
            }
        }
    }
    Some(element)
}

fn build_xpath_package_from_element(root: ElementRef<'_>) -> Option<sxd_document::Package> {
    let package = sxd_document::Package::new();
    let xdoc = package.as_document();
    let mut budget = XmlWriteBudget { nodes: 0, bytes: 0 };
    let built = build_xpath_element(xdoc, root, &mut budget, 0)?;
    xdoc.root().append_child(built);
    Some(package)
}

fn build_xpath_package(html: &str) -> Option<sxd_document::Package> {
    let document = parse_document(html);
    build_xpath_package_from_element(document.root_element())
}

fn evaluate_xpath_strings(
    package: &sxd_document::Package,
    path: &str,
    extractor: Option<&str>,
) -> Vec<String> {
    let Some(evaluator) = cached_xpath(path) else {
        return Vec::new();
    };
    let document = package.as_document();
    let context = sxd_xpath::Context::new();
    match evaluator.evaluate(&context, document.root()) {
        Ok(sxd_xpath::Value::Nodeset(nodes)) => {
            let mut out = Vec::new();
            for node in nodes.document_order() {
                let value = if let Some(extractor) = extractor {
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

fn evaluate_xpath_markup(package: &sxd_document::Package, path: &str) -> Vec<String> {
    let Some(evaluator) = cached_xpath(path) else {
        return Vec::new();
    };
    let document = package.as_document();
    let context = sxd_xpath::Context::new();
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

pub fn select_xpath_strings(html: &str, rule: &str) -> Vec<String> {
    let (path, extractor) = split_xpath_axis(rule);
    let Some(package) = build_xpath_package(html) else {
        return Vec::new();
    };
    evaluate_xpath_strings(&package, &path, extractor.as_deref())
}

pub fn select_xpath_strings_element(element: ElementRef<'_>, rule: &str) -> Vec<String> {
    let (path, extractor) = split_xpath_axis(rule);
    let Some(package) = build_xpath_package_from_element(element) else {
        return Vec::new();
    };
    evaluate_xpath_strings(&package, &path, extractor.as_deref())
}

#[cfg(test)]
pub fn select_xpath_markup(html: &str, rule: &str) -> Vec<String> {
    let (path, _) = split_xpath_axis(rule);
    let Some(package) = build_xpath_package(html) else {
        return Vec::new();
    };
    evaluate_xpath_markup(&package, &path)
}

pub fn select_xpath_markup_in_document(doc: &Html, rule: &str) -> Vec<String> {
    let (path, _) = split_xpath_axis(rule);
    let Some(package) = build_xpath_package_from_element(doc.root_element()) else {
        return Vec::new();
    };
    evaluate_xpath_markup(&package, &path)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_contexts_load_full_traversal_only_on_demand() {
        let html = r#"<html><body><p id="row"><span id="a">A</span><span id="b">B</span></p></body></html>"#;
        let selected = select_document_outer_html_contexts(html, "#b");
        assert_eq!(selected.len(), 1);
        assert!(selected[0].parent.is_none());
        assert!(selected[0].siblings.is_empty());
        let full = element_context_at_path(html, true, &selected[0].path).unwrap();
        assert_eq!(
            full.parent.as_deref(),
            Some("<p id=\"row\"><span id=\"a\">A</span><span id=\"b\">B</span></p>")
        );
        assert_eq!(full.prev.as_deref(), Some("<span id=\"a\">A</span>"));
        assert_eq!(full.index, Some(1));
        assert_eq!(full.siblings.len(), 2);
    }

    #[test]
    fn selector_cache_returns_identical_compiled_selector() {
        let first = cached_selector("#cached-selector-test").unwrap();
        let second = cached_selector("#cached-selector-test").unwrap();
        assert!(Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn query_cache_reuses_parsed_documents_and_clears_after_evaluation() {
        clear_query_cache();
        let html = "<html><body><div id=\"a\"><span>one</span></div></body></html>";
        let first = select_document_outer_html_contexts(html, "#a");
        let second = select_document_outer_html_contexts(html, "#a");
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].html, second[0].html);
        DOCUMENT_CACHE.with(|cache| assert_eq!(cache.borrow().len(), 1));
        let path = first[0].path.clone();
        let (mutated, target) =
            mutate_element_html_with_target(html, true, &path, "attr", "data-k", "v").unwrap();
        assert!(target.unwrap().contains("data-k=\"v\""));
        assert_eq!(select_outer_htmls(&mutated, "[data-k=\"v\"]").len(), 1);
        assert_eq!(select_document_outer_html_contexts(html, "#a").len(), 1);
        clear_query_cache();
        DOCUMENT_CACHE.with(|cache| assert!(cache.borrow().is_empty()));
    }

    #[test]
    fn xpath_xml_conversion_aborts_on_excessive_depth_and_keeps_normal_documents() {
        assert_eq!(
            select_xpath_strings("<html><body><p>ok</p></body></html>", "//p/text()"),
            vec!["ok"]
        );

        let deep = format!(
            "<html><body>{}{}</body></html>",
            "<div>".repeat(MAX_XPATH_XML_DEPTH + 20),
            "</div>".repeat(MAX_XPATH_XML_DEPTH + 20)
        );
        assert!(select_xpath_strings(&deep, "//div").is_empty());
        assert!(select_xpath_markup(&deep, "//div").is_empty());
    }
}
