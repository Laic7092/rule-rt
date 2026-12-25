use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use ego_tree::NodeId;
use regex::Regex;
use scraper::{ElementRef, Html};
use serde::Serialize;
use serde_json::Value;

use crate::dom::{self, CssSelector, DocumentHandle, Item, ParsedBody};
use crate::error::{Error, Result};
use crate::js::{self, JsInput};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Capability {
    Http,
    Css,
    XPath,
    JsonPath,
    Regex,
    Template,
    Js,
    Browser,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleIssueKind {
    InvalidRule,
}

#[derive(Debug, Clone)]
pub struct RuleIssue {
    pub kind: RuleIssueKind,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct TemplatePlan {
    parts: Vec<TemplatePart>,
}

#[derive(Debug, Clone)]
enum TemplatePart {
    Text(String),
    Get(String),
    Expr {
        raw: String,
        rule: Option<Box<RulePlan>>,
    },
}

impl TemplatePlan {
    fn compile(template: &str) -> Self {
        let mut parts = Vec::new();
        let mut rest = template;
        loop {
            let mustache = rest.find("{{");
            let get_tok = find_ascii_ci(rest, "@get:").filter(|idx| {
                rest.get(*idx + 5..)
                    .is_some_and(|tail| tail.starts_with('{'))
            });
            let next = match (mustache, get_tok) {
                (None, None) => break,
                (Some(a), None) => Some((a, 't')),
                (None, Some(b)) => Some((b, 'g')),
                (Some(a), Some(b)) => Some(if a <= b { (a, 't') } else { (b, 'g') }),
            };
            let Some((idx, kind)) = next else { break };
            if idx > 0 {
                parts.push(TemplatePart::Text(rest[..idx].to_string()));
            }
            if kind == 'g' {
                let after = &rest[idx + "@get:{".len()..];
                let Some(end) = after.find('}') else {
                    parts.push(TemplatePart::Text(rest[idx..].to_string()));
                    return Self { parts };
                };
                parts.push(TemplatePart::Get(after[..end].trim().to_string()));
                rest = &after[end + 1..];
            } else {
                let after = &rest[idx + 2..];
                let Some(end) = after.find("}}") else {
                    parts.push(TemplatePart::Text(rest[idx..].to_string()));
                    return Self { parts };
                };
                let expr = after[..end].trim();
                let rule = is_rule_expression(expr).then(|| Box::new(RulePlan::compile(expr)));
                parts.push(TemplatePart::Expr {
                    raw: expr.to_string(),
                    rule,
                });
                rest = &after[end + 2..];
            }
        }
        if !rest.is_empty() {
            parts.push(TemplatePart::Text(rest.to_string()));
        }
        Self { parts }
    }

    fn render(
        &self,
        item: &Item<'_>,
        base_url: &str,
        vars: &HashMap<String, String>,
    ) -> Result<String> {
        let mut out = String::new();
        for part in &self.parts {
            match part {
                TemplatePart::Text(text) => out.push_str(text),
                TemplatePart::Get(key) => {
                    if let Some(value) = vars.get(key) {
                        out.push_str(value);
                    }
                }
                TemplatePart::Expr { raw, rule } => {
                    let value = if let Some(value) = vars.get(raw) {
                        value.clone()
                    } else if let Some(rule) = rule {
                        rule.eval_string(item, base_url, vars)?.unwrap_or_default()
                    } else {
                        let input = item_to_js_input(item);
                        js::eval_js_scalar(raw, &input, base_url, vars)?
                    };
                    out.push_str(&value);
                }
            }
        }
        Ok(out)
    }
}

fn template_for_js_script(script: &str) -> Option<TemplatePlan> {
    if script.contains("{{") || script.contains("@get:") {
        Some(TemplatePlan::compile(script))
    } else {
        None
    }
}

fn template_for_dynamic(raw: &str) -> Option<TemplatePlan> {
    if raw.contains("{{") || contains_put_get(raw) {
        Some(TemplatePlan::compile(raw))
    } else {
        None
    }
}

#[derive(Debug, Clone)]
pub struct RulePlan {
    pub raw: String,
    pub expr: Expr,
    pub transform: Option<RegexReplace>,
    pub issues: Vec<RuleIssue>,
    pub capabilities: BTreeSet<Capability>,
    pub puts: Vec<(String, RulePlan)>,
}

#[derive(Clone, Copy)]
enum BodyRef<'a> {
    Html(&'a Html),
    Shared(&'a DocumentHandle),
    Node {
        doc: &'a DocumentHandle,
        node: NodeId,
    },
    Json(&'a Value),
    Text(&'a str),
}

impl<'a> BodyRef<'a> {
    fn from_parsed(body: &'a ParsedBody) -> Self {
        match body {
            ParsedBody::Html(doc) => Self::Html(doc),
            ParsedBody::Shared(doc) => Self::Shared(doc),
            ParsedBody::Json(value) => Self::Json(value),
            ParsedBody::Text(text) => Self::Text(text),
        }
    }

    fn is_html(self) -> bool {
        matches!(self, Self::Html(_) | Self::Shared(_) | Self::Node { .. })
    }

    fn item(self) -> Item<'a> {
        match self {
            Self::Html(doc) => Item::Element(doc.root_element()),
            Self::Shared(doc) => Item::Node {
                doc: doc.clone(),
                node: doc.root_id(),
            },
            Self::Node { doc, node } => Item::Node {
                doc: doc.clone(),
                node,
            },
            Self::Json(value) => Item::Json(value),
            Self::Text(text) => Item::Text(Cow::Borrowed(text)),
        }
    }
}

#[derive(Debug, Clone)]
pub enum Expr {
    Empty,
    Leaf(Leaf),
    Js {
        prefix: Option<Box<RulePlan>>,
        script: String,
        template: Option<TemplatePlan>,
    },
    Captures(String),
    Sequence(Vec<RulePlan>),
    Chain {
        op: ChainOp,
        parts: Vec<RulePlan>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainOp {
    And,
    Or,
    Zip,
}

#[derive(Debug, Clone)]
pub struct RegexPattern {
    pub regex: Arc<Regex>,
}

impl RegexPattern {
    fn compile(pattern: &str) -> std::result::Result<Self, regex::Error> {
        let regex = Regex::new(&normalize_regex_pattern(pattern))?;
        Ok(Self {
            regex: Arc::new(regex),
        })
    }
}

#[derive(Debug, Clone)]
pub struct JsonPath {
    raw: String,
    compiled: Option<jsonpath_lib::Compiled>,
}

impl std::fmt::Display for JsonPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.raw)
    }
}

impl JsonPath {
    fn compile(raw: &str) -> Self {
        let is_inner_template = raw.contains("{$") && !raw.contains("{{");
        let normalized = if is_inner_template {
            raw.to_string()
        } else {
            normalize_json_path(raw)
        };
        let compiled = if is_inner_template {
            None
        } else {
            jsonpath_lib::Compiled::compile(&normalized).ok()
        };
        Self {
            raw: normalized,
            compiled,
        }
    }

    fn as_str(&self) -> &str {
        &self.raw
    }

    fn is_inner_template(&self) -> bool {
        self.raw.contains("{$")
    }

    fn select<'a>(&self, value: &'a Value) -> Vec<&'a Value> {
        self.compiled
            .as_ref()
            .and_then(|compiled| compiled.select(value).ok())
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone)]
pub enum Leaf {
    Css(CssRule),
    XPath {
        path: String,
        extractor: Option<String>,
    },
    Json {
        path: JsonPath,
    },
    DirectKey {
        key: String,
        css: std::result::Result<CssRule, String>,
    },
    Flexible {
        css: std::result::Result<CssRule, String>,
        json: JsonPath,
    },
    Template(TemplatePlan),
    Regex {
        pattern: RegexPattern,
    },
    RegexStages(Vec<RegexPattern>),
    Identity,
    Error {
        rule: String,
        reason: String,
    },
}

#[derive(Debug, Clone)]
pub struct CssRule {
    pub steps: Vec<CssSelector>,
    pub list_steps: Vec<CssSelector>,
    pub extractor: String,
}

impl CssRule {
    fn new(steps: Vec<CssSelector>, extractor: String, explicit_extractor: bool) -> Self {
        let mut list_steps = steps.clone();
        if explicit_extractor && !extractor.trim().is_empty() {
            if let Ok(step) = CssSelector::parse(&extractor) {
                list_steps.push(step);
            }
        }
        Self {
            steps,
            list_steps,
            extractor,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RegexReplace {
    pub pattern: String,
    pub replacement: String,
    pub first_only: bool,
    pub compiled: Option<Regex>,
    pub negative_lookahead: Option<Regex>,
    pattern_template: Option<TemplatePlan>,
    replacement_template: Option<TemplatePlan>,
}

const MAX_COMPILED_RULE_CACHE_ENTRIES: usize = 128;
const MAX_COMPILED_RULE_CACHE_BYTES: usize = 256 * 1024;

thread_local! {
    static COMPILED_RULE_CACHE: RefCell<Vec<(String, Rc<RulePlan>)>> =
        const { RefCell::new(Vec::new()) };
}

/// Compile a rule once per evaluation thread and reuse it for repeated JS
/// helper calls such as `java.getString` / `java.getElements`.
pub(crate) fn clear_compiled_rule_cache() {
    COMPILED_RULE_CACHE.with(|cell| cell.borrow_mut().clear());
}

pub(crate) fn with_compiled_rule<R>(rule: &str, f: impl FnOnce(&RulePlan) -> R) -> R {
    let cached = COMPILED_RULE_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        let index = cache.iter().position(|(key, _)| key == rule)?;
        let item = cache.remove(index);
        let plan = Rc::clone(&item.1);
        cache.insert(0, item);
        Some(plan)
    });
    if let Some(plan) = cached {
        return f(&plan);
    }
    let plan = Rc::new(RulePlan::compile(rule));
    if rule.len() <= MAX_COMPILED_RULE_CACHE_BYTES {
        COMPILED_RULE_CACHE.with(|cell| {
            let mut cache = cell.borrow_mut();
            let mut total_keys: usize = cache.iter().map(|(key, _)| key.len()).sum();
            while !cache.is_empty()
                && (cache.len() >= MAX_COMPILED_RULE_CACHE_ENTRIES
                    || total_keys.saturating_add(rule.len()) > MAX_COMPILED_RULE_CACHE_BYTES)
            {
                if let Some((key, _)) = cache.pop() {
                    total_keys = total_keys.saturating_sub(key.len());
                }
            }
            cache.insert(0, (rule.to_string(), Rc::clone(&plan)));
        });
    }
    f(&plan)
}

impl RulePlan {
    pub fn empty() -> Self {
        Self {
            raw: String::new(),
            expr: Expr::Empty,
            transform: None,
            issues: Vec::new(),
            capabilities: BTreeSet::new(),
            puts: Vec::new(),
        }
    }

    pub fn compile(input: &str) -> Self {
        let (stripped, raw_puts) = extract_put_rules(input);
        let mut plan = Self::compile_without_puts(&stripped);
        plan.raw = input.trim().to_string();
        plan.puts = raw_puts
            .into_iter()
            .map(|(key, rule)| (key, RulePlan::compile(&rule)))
            .collect();
        plan
    }

    fn compile_without_puts(input: &str) -> Self {
        let raw = input.trim();
        if raw.is_empty() {
            return Self::empty();
        }
        if let Some(sequence) = compile_js_sequence(raw) {
            return sequence;
        }
        if let Some((prefix, script)) = split_js_rule(raw) {
            let mut capabilities = BTreeSet::new();
            capabilities.insert(Capability::Js);
            let mut issues = Vec::new();
            let prefix_plan = prefix
                .filter(|value| !value.trim().is_empty())
                .map(|value| {
                    let plan = RulePlan::compile(&value);
                    capabilities.extend(plan.capabilities.iter().copied());
                    issues.extend(plan.issues.clone());
                    Box::new(plan)
                });
            let (script_core, transform, regex_issues, regex_capabilities) = split_regex(&script);
            issues.extend(regex_issues);
            capabilities.extend(regex_capabilities);
            let template = template_for_js_script(script_core);
            return Self {
                raw: raw.to_string(),
                expr: Expr::Js {
                    prefix: prefix_plan,
                    script: script_core.to_string(),
                    template,
                },
                transform,
                issues,
                capabilities,
                puts: Vec::new(),
            };
        }

        let (core, transform, mut issues, mut capabilities) = split_regex(raw);
        if let Some(patterns) = regex_rule_patterns(core) {
            capabilities.insert(Capability::Regex);
            let mut valid = true;
            let mut compiled_patterns = Vec::with_capacity(patterns.len());
            for pattern in &patterns {
                match RegexPattern::compile(pattern) {
                    Ok(compiled) => compiled_patterns.push(compiled),
                    Err(error) => {
                        issues.push(RuleIssue {
                            kind: RuleIssueKind::InvalidRule,
                            message: format!("invalid regex `{pattern}`: {error}"),
                        });
                        valid = false;
                    }
                }
            }
            let leaf = if !valid {
                Leaf::Error {
                    rule: raw.to_string(),
                    reason: "invalid regex".to_string(),
                }
            } else if compiled_patterns.len() == 1 {
                Leaf::Regex {
                    pattern: compiled_patterns.into_iter().next().expect("one regex"),
                }
            } else {
                Leaf::RegexStages(compiled_patterns)
            };
            return Self {
                raw: raw.to_string(),
                expr: Expr::Leaf(leaf),
                transform,
                issues,
                capabilities,
                puts: Vec::new(),
            };
        }
        let (parts, delimiter) = split_top_level(core, &["&&", "||", "%%", "&"]);
        if let Some(delimiter) = delimiter {
            let op = match delimiter {
                "&&" | "&" => ChainOp::And,
                "||" => ChainOp::Or,
                _ => ChainOp::Zip,
            };
            let children: Vec<RulePlan> =
                parts.iter().map(|part| RulePlan::compile(part)).collect();
            for child in &children {
                issues.extend(child.issues.clone());
                capabilities.extend(child.capabilities.iter().copied());
            }
            return Self {
                raw: raw.to_string(),
                expr: Expr::Chain {
                    op,
                    parts: children,
                },
                transform,
                issues,
                capabilities,
                puts: Vec::new(),
            };
        }

        if !is_regex_prefixed(core) && contains_capture_placeholder(core) {
            return Self {
                raw: raw.to_string(),
                expr: Expr::Captures(core.trim().to_string()),
                transform,
                issues,
                capabilities,
                puts: Vec::new(),
            };
        }

        let leaf = if core.trim().is_empty() && transform.is_some() {
            Leaf::Identity
        } else {
            parse_leaf(core, &mut issues, &mut capabilities)
        };
        Self {
            raw: raw.to_string(),
            expr: Expr::Leaf(leaf),
            transform,
            issues,
            capabilities,
            puts: Vec::new(),
        }
    }

    fn eval_raw_string(
        &self,
        item: &Item<'_>,
        base_url: &str,
        vars: &HashMap<String, String>,
        js_list: bool,
    ) -> Result<Option<String>> {
        match &self.expr {
            Expr::Empty => Ok(None),
            Expr::Leaf(leaf) => eval_leaf_string(leaf, item, base_url, vars),
            Expr::Js {
                prefix,
                script,
                template,
            } => {
                if js_list {
                    eval_js_leaf_list(
                        prefix.as_deref(),
                        script,
                        template.as_ref(),
                        item,
                        base_url,
                        vars,
                    )
                } else {
                    eval_js_leaf(
                        prefix.as_deref(),
                        script,
                        template.as_ref(),
                        item,
                        base_url,
                        vars,
                    )
                }
            }
            Expr::Captures(raw) => Ok(eval_capture_template(raw, item)),
            Expr::Sequence(parts) => {
                if js_list {
                    eval_sequence_list(parts, item, base_url, vars)
                } else {
                    eval_sequence_string(parts, item, base_url, vars)
                }
            }
            Expr::Chain { op, parts } => eval_chain_string(*op, parts, item, base_url, vars),
        }
    }

    pub fn eval_string(
        &self,
        item: &Item<'_>,
        base_url: &str,
        vars: &HashMap<String, String>,
    ) -> Result<Option<String>> {
        let mut value = self.eval_raw_string(item, base_url, vars, false)?;
        if let Some(transform) = &self.transform {
            if let Some(text) = value.take() {
                value = Some(transform.apply_in(&text, item, base_url, vars)?);
            }
        }
        value = value.map(|text| unescape_html_entities(&text));
        Ok(value.filter(|text| !text.is_empty()))
    }

    /// Evaluate an AllInOne leading-`:` regex rule into the first match's
    /// capture array (`[full, group1, ...]`), used by init rules.
    pub(crate) fn eval_regex_groups(
        &self,
        item: &Item<'_>,
        base_url: &str,
        vars: &HashMap<String, String>,
    ) -> Result<Option<Vec<String>>> {
        let patterns: &[RegexPattern] = match &self.expr {
            Expr::Leaf(Leaf::Regex { pattern }) => std::slice::from_ref(pattern),
            Expr::Leaf(Leaf::RegexStages(patterns)) => patterns.as_slice(),
            _ => return Ok(None),
        };
        let source = regex_source_for_item(item);
        let Some(mut groups) = regex_first_captures(&source, patterns) else {
            return Ok(None);
        };
        if let Some(transform) = &self.transform {
            for value in &mut groups {
                *value = transform.apply_in(value, item, base_url, vars)?;
            }
        }
        Ok(Some(groups))
    }

    /// Evaluate a rule as a string list like upstream
    /// `AnalyzeRule.getStringList(rule, isUrl = true)`.
    ///
    /// JS rules returning an array are unpacked; every other multi-match
    /// result uses the newline-joined string form and is split back into
    /// lines. Transforms apply to each resulting item rather than the joined
    /// text.
    pub fn eval_string_list(
        &self,
        item: &Item<'_>,
        base_url: &str,
        vars: &HashMap<String, String>,
    ) -> Result<Vec<String>> {
        let Some(raw) = self.eval_raw_string(item, base_url, vars, true)? else {
            return Ok(Vec::new());
        };
        let mut values: Vec<String> = if matches!(self.expr, Expr::Js { .. }) {
            match serde_json::from_str::<Value>(raw.trim()) {
                Ok(Value::Array(items)) => items
                    .into_iter()
                    .filter_map(|value| match value {
                        Value::Null => None,
                        Value::String(text) => Some(text),
                        other => Some(other.to_string()),
                    })
                    .collect(),
                _ => raw
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(str::to_string)
                    .collect(),
            }
        } else {
            raw.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_string)
                .collect()
        };
        if let Some(transform) = &self.transform {
            for value in &mut values {
                *value = transform.apply_in(value, item, base_url, vars)?;
            }
        }
        for value in &mut values {
            *value = unescape_html_entities(value).trim().to_string();
        }
        values.retain(|value| !value.is_empty());
        Ok(values)
    }

    /// Evaluate a URL field like upstream `AnalyzeRule.getString(rule, isUrl = true)`:
    /// multi-match selector results only use the first value instead of being
    /// joined with newlines.
    pub fn eval_string_first(
        &self,
        item: &Item<'_>,
        base_url: &str,
        vars: &HashMap<String, String>,
    ) -> Result<Option<String>> {
        let value = self.eval_string(item, base_url, vars)?;
        Ok(value.and_then(|text| {
            let first_line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
            // A URL rule may carry a multiline `,{...}` request-options block.
            // Splitting on the first newline would truncate it at the opening brace.
            if first_line.ends_with(',') || first_line.ends_with(",{") || text.contains(",\n{") {
                return Some(text.trim().to_string());
            }
            Some(first_line.to_string())
        }))
    }

    pub fn select_list<'a>(
        &self,
        body: &'a ParsedBody,
        base_url: &str,
        vars: &HashMap<String, String>,
    ) -> Result<Vec<Item<'a>>> {
        self.select_list_body(BodyRef::from_parsed(body), base_url, vars)
    }

    pub(crate) fn select_list_html<'a>(
        &self,
        document: &'a Html,
        base_url: &str,
        vars: &HashMap<String, String>,
    ) -> Result<Vec<Item<'a>>> {
        self.select_list_body(BodyRef::Html(document), base_url, vars)
    }

    pub(crate) fn select_list_json<'a>(
        &self,
        value: &'a Value,
        base_url: &str,
        vars: &HashMap<String, String>,
    ) -> Result<Vec<Item<'a>>> {
        self.select_list_body(BodyRef::Json(value), base_url, vars)
    }

    pub(crate) fn select_list_text<'a>(
        &self,
        text: &'a str,
        base_url: &str,
        vars: &HashMap<String, String>,
    ) -> Result<Vec<Item<'a>>> {
        self.select_list_body(BodyRef::Text(text), base_url, vars)
    }

    pub(crate) fn select_list_node<'a>(
        &self,
        doc: &'a DocumentHandle,
        node: NodeId,
        base_url: &str,
        vars: &HashMap<String, String>,
    ) -> Result<Vec<Item<'a>>> {
        self.select_list_body(BodyRef::Node { doc, node }, base_url, vars)
    }

    fn select_list_body<'a>(
        &self,
        body: BodyRef<'a>,
        base_url: &str,
        vars: &HashMap<String, String>,
    ) -> Result<Vec<Item<'a>>> {
        match &self.expr {
            Expr::Empty => Ok(Vec::new()),
            Expr::Leaf(leaf) => select_leaf_list(leaf, body, base_url, vars),
            Expr::Js {
                prefix,
                script,
                template,
            } => eval_js_list(
                prefix.as_deref(),
                script,
                template.as_ref(),
                body,
                base_url,
                vars,
            ),
            Expr::Captures(raw) => {
                let item = body.item();
                Ok(eval_capture_template(raw, &item)
                    .map(|text| {
                        text.lines()
                            .map(str::trim)
                            .filter(|line| !line.is_empty())
                            .map(|line| Item::Text(Cow::Owned(line.to_string())))
                            .collect()
                    })
                    .unwrap_or_default())
            }
            Expr::Sequence(parts) => select_sequence_list(parts, body, base_url, vars),
            Expr::Chain { op, parts } => match op {
                ChainOp::Or => {
                    for part in parts {
                        let items = part.select_list_body(body, base_url, vars)?;
                        if !items.is_empty() {
                            return Ok(items);
                        }
                    }
                    Ok(Vec::new())
                }
                ChainOp::And => {
                    let mut out = Vec::new();
                    for part in parts {
                        out.extend(part.select_list_body(body, base_url, vars)?);
                    }
                    Ok(out)
                }
                ChainOp::Zip => {
                    let mut lists: Vec<Vec<Item<'a>>> = Vec::new();
                    for part in parts {
                        lists.push(part.select_list_body(body, base_url, vars)?);
                    }
                    let max_len = lists.iter().map(Vec::len).max().unwrap_or(0);
                    let mut zipped = Vec::new();
                    for idx in 0..max_len {
                        for list in &lists {
                            if let Some(item) = list.get(idx) {
                                zipped.push(item.clone());
                            }
                        }
                    }
                    Ok(zipped)
                }
            },
        }
    }
}

impl RegexReplace {
    pub(crate) fn apply_in(
        &self,
        text: &str,
        item: &Item<'_>,
        base_url: &str,
        vars: &HashMap<String, String>,
    ) -> Result<String> {
        if self.pattern_template.is_none() && self.replacement_template.is_none() {
            return self.apply_with(text, None, None);
        }
        let pattern = match &self.pattern_template {
            Some(template) => template.render(item, base_url, vars)?,
            None => self.pattern.clone(),
        };
        let replacement = match &self.replacement_template {
            Some(template) => template.render(item, base_url, vars)?,
            None => self.replacement.clone(),
        };
        self.apply_with(text, Some(&pattern), Some(&replacement))
    }

    fn apply_with(
        &self,
        text: &str,
        pattern: Option<&str>,
        replacement: Option<&str>,
    ) -> Result<String> {
        let replacement = replacement.unwrap_or(&self.replacement);
        if pattern.is_none() {
            if let Some(inner) = &self.negative_lookahead {
                if inner.is_match(text) {
                    return Ok(text.to_string());
                }
                return Ok(replacement.to_string());
            }
            if let Some(regex) = &self.compiled {
                return self.apply_regex(text, regex, replacement, self.first_only);
            }
        }
        let raw_pattern = pattern.unwrap_or(&self.pattern);
        let normalized = normalize_regex_pattern(raw_pattern);
        if let Some(regex) = parse_last_occurrence(&normalized) {
            let matches: Vec<_> = regex.find_iter(text).collect();
            let Some(last) = matches.last() else {
                return Ok(if self.first_only {
                    String::new()
                } else {
                    text.to_string()
                });
            };
            let tail = regex.replacen(&text[last.start()..], 1, replacement);
            let mut out = String::with_capacity(text.len() + tail.len());
            out.push_str(&text[..last.start()]);
            out.push_str(&tail);
            return Ok(out);
        }
        let regex = match Regex::new(&normalized) {
            Ok(regex) => regex,
            Err(error) => {
                #[cfg(feature = "js")]
                {
                    return crate::replace::replace_all_with_js(text, &normalized, replacement)
                        .map_err(|why| Error::InvalidRule {
                            rule: raw_pattern.to_string(),
                            reason: format!(
                                "invalid regex: {error}; JavaScript fallback failed: {why}"
                            ),
                        });
                }
                #[cfg(not(feature = "js"))]
                {
                    let _ = replacement;
                    return Err(Error::InvalidRule {
                        rule: raw_pattern.to_string(),
                        reason: format!("invalid regex: {error}"),
                    });
                }
            }
        };
        if let Some(inner) = parse_negative_lookahead(&normalized) {
            if inner.is_match(text) {
                return Ok(text.to_string());
            }
            return Ok(replacement.to_string());
        }
        self.apply_regex(text, &regex, replacement, self.first_only)
    }

    fn apply_regex(
        &self,
        text: &str,
        regex: &Regex,
        replacement: &str,
        first_only: bool,
    ) -> Result<String> {
        if first_only {
            let Some(found) = regex.find(text) else {
                return Ok(String::new());
            };
            return Ok(regex.replacen(found.as_str(), 1, replacement).into_owned());
        }
        Ok(regex.replace_all(text, replacement).into_owned())
    }
}

fn eval_chain_string(
    op: ChainOp,
    parts: &[RulePlan],
    item: &Item<'_>,
    base_url: &str,
    vars: &HashMap<String, String>,
) -> Result<Option<String>> {
    match op {
        ChainOp::Or => {
            for part in parts {
                if let Some(value) = part.eval_string(item, base_url, vars)? {
                    if !value.is_empty() {
                        return Ok(Some(value));
                    }
                }
            }
            Ok(None)
        }
        ChainOp::And => {
            let mut values = Vec::new();
            for part in parts {
                if let Some(value) = part.eval_string(item, base_url, vars)? {
                    if !value.is_empty() {
                        values.push(value);
                    }
                }
            }
            Ok((!values.is_empty()).then(|| values.join("\n")))
        }
        ChainOp::Zip => {
            let mut lists: Vec<Vec<String>> = Vec::new();
            for part in parts {
                let value = part.eval_string(item, base_url, vars)?.unwrap_or_default();
                let values: Vec<String> = value
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(str::to_string)
                    .collect();
                lists.push(values);
            }
            let max_len = lists.iter().map(Vec::len).max().unwrap_or(0);
            let mut joined = Vec::new();
            for index in 0..max_len {
                for list in &lists {
                    if let Some(value) = list.get(index) {
                        joined.push(value.clone());
                    }
                }
            }
            Ok((!joined.is_empty()).then(|| joined.join("\n")))
        }
    }
}

fn eval_leaf_string(
    leaf: &Leaf,
    item: &Item<'_>,
    base_url: &str,
    vars: &HashMap<String, String>,
) -> Result<Option<String>> {
    match leaf {
        Leaf::Error { rule, reason } => Err(Error::InvalidRule {
            rule: rule.clone(),
            reason: reason.clone(),
        }),
        Leaf::Template(template) => {
            let rendered = template.render(item, base_url, vars)?;
            Ok((!rendered.is_empty()).then_some(rendered))
        }
        Leaf::Regex { pattern } => Ok(eval_regex_string(pattern, item)),
        Leaf::RegexStages(patterns) => Ok(eval_regex_stages_string(patterns, item)),
        Leaf::Identity => Ok(identity_string(item)),
        Leaf::Css(css) => Ok(eval_css_string(css, item, base_url)),
        Leaf::Flexible { css, json } => match item {
            Item::Json(value) => Ok(json_value_string(value, json)),
            Item::OwnedJson(value) => Ok(json_value_string(value, json)),
            _ => match css {
                Ok(css) => Ok(eval_css_string(css, item, base_url)),
                Err(reason) => Err(Error::InvalidRule {
                    rule: format!("json:{json}"),
                    reason: format!("not valid CSS in HTML context: {reason}"),
                }),
            },
        },
        Leaf::Json { path } => match item {
            Item::Json(value) => Ok(json_value_string(value, path)),
            Item::OwnedJson(value) => Ok(json_value_string(value, path)),
            _ => Ok(None),
        },
        Leaf::DirectKey { key, css } => match item {
            Item::Json(value) => Ok(direct_json_key(value, key)),
            Item::OwnedJson(value) => Ok(direct_json_key(value, key)),
            _ => match css {
                Ok(css) => Ok(eval_css_string(css, item, base_url)),
                Err(_) => Ok(None),
            },
        },
        Leaf::XPath { path, extractor } => eval_xpath_string(item, path, extractor.as_deref()),
    }
}

fn join_extracted_values(values: impl Iterator<Item = String>, dedupe: bool) -> Option<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for value in values {
        if value.is_empty() {
            continue;
        }
        if dedupe && !seen.insert(value.clone()) {
            continue;
        }
        out.push(value);
    }
    (!out.is_empty()).then(|| out.join("\n"))
}

fn eval_css_string(css: &CssRule, item: &Item<'_>, _base_url: &str) -> Option<String> {
    let dedupe = dom::is_attribute_extractor(&css.extractor);
    match item {
        Item::Element(element) => {
            let selected = select_within_steps(*element, &css.steps);
            join_extracted_values(
                selected
                    .into_iter()
                    .filter_map(|el| dom::extract_element(&el, &css.extractor)),
                dedupe,
            )
        }
        Item::Node { doc, node } => doc
            .with_node(*node, |element| {
                let selected = select_within_steps(element, &css.steps);
                join_extracted_values(
                    selected
                        .into_iter()
                        .filter_map(|el| dom::extract_element(&el, &css.extractor)),
                    dedupe,
                )
            })
            .flatten(),
        Item::Markup(markup) => {
            let doc = dom::parse_fragment(markup);
            eval_css_on_document(&doc, css)
        }
        Item::Text(text) => {
            if css.steps.is_empty() {
                return non_empty(text.to_string());
            }
            let doc = dom::parse_fragment(text);
            eval_css_on_document(&doc, css)
        }
        Item::Json(_) | Item::OwnedJson(_) => None,
    }
}

fn eval_css_on_document(doc: &Html, css: &CssRule) -> Option<String> {
    let elements = select_from_document(doc, &css.steps);
    join_extracted_values(
        elements
            .into_iter()
            .filter_map(|el| dom::extract_element(&el, &css.extractor)),
        dom::is_attribute_extractor(&css.extractor),
    )
}

fn select_within_steps<'a>(element: ElementRef<'a>, steps: &[CssSelector]) -> Vec<ElementRef<'a>> {
    let mut current = vec![element];
    for step in steps {
        if step.is_current() {
            continue;
        }
        let mut next = Vec::new();
        for element in current {
            next.extend(step.select_within(element));
        }
        current = next;
        if current.is_empty() {
            break;
        }
    }
    current
}

fn select_from_document<'a>(doc: &'a Html, steps: &[CssSelector]) -> Vec<ElementRef<'a>> {
    let Some(first) = steps.first() else {
        return doc
            .root_element()
            .children()
            .filter_map(ElementRef::wrap)
            .collect();
    };
    let mut current = if first.is_current() {
        vec![doc.root_element()]
    } else {
        first.select_document(doc)
    };
    for step in steps.iter().skip(1) {
        if step.is_current() {
            continue;
        }
        let mut next = Vec::new();
        for element in current {
            next.extend(step.select_within(element));
        }
        current = next;
        if current.is_empty() {
            break;
        }
    }
    current
}

fn eval_xpath_string(
    item: &Item<'_>,
    path: &str,
    extractor: Option<&str>,
) -> Result<Option<String>> {
    let full = match extractor {
        Some(ext) if ext.starts_with('@') => format!("{path}{ext}"),
        Some(ext) => format!("{path}::{ext}"),
        None => path.to_string(),
    };
    match item {
        Item::Element(element) => Ok(join_values(
            dom::select_xpath_strings_element(*element, &full).into_iter(),
        )),
        Item::Node { doc, node } => Ok(join_values(
            dom::select_xpath_strings_node(doc, *node, &full).into_iter(),
        )),
        Item::Markup(markup) | Item::Text(markup) => Ok(join_values(
            dom::select_xpath_strings(markup, &full).into_iter(),
        )),
        Item::Json(_) | Item::OwnedJson(_) => Ok(None),
    }
}

fn list_css_steps(css: &CssRule) -> &[CssSelector] {
    &css.list_steps
}

fn select_list_from_shared<'a>(
    doc: &DocumentHandle,
    node: NodeId,
    steps: &[CssSelector],
) -> Vec<Item<'a>> {
    let ids: Vec<NodeId> = doc.with(|tree| {
        let Some(root) = dom::element_by_id(tree, node) else {
            return Vec::new();
        };
        select_within_steps(root, steps)
            .into_iter()
            .map(|element| element.id())
            .collect()
    });
    ids.into_iter()
        .map(|node| Item::Node {
            doc: doc.clone(),
            node,
        })
        .collect()
}

fn select_leaf_list<'a>(
    leaf: &Leaf,
    body: BodyRef<'a>,
    _base_url: &str,
    _vars: &HashMap<String, String>,
) -> Result<Vec<Item<'a>>> {
    match leaf {
        Leaf::Template(_) | Leaf::Identity => Ok(Vec::new()),
        Leaf::Error { rule, reason } => Err(Error::InvalidRule {
            rule: rule.clone(),
            reason: reason.clone(),
        }),
        Leaf::Regex { pattern } => {
            let source = match body {
                BodyRef::Html(doc) => dom::serialize_document(doc),
                BodyRef::Shared(doc) => doc.with(dom::serialize_document),
                BodyRef::Node { doc, node } => dom::node_outer_html(doc, node).unwrap_or_default(),
                BodyRef::Json(value) => value.to_string(),
                BodyRef::Text(text) => text.to_string(),
            };
            let patterns = std::slice::from_ref(pattern);
            Ok(regex_get_elements(&source, patterns)
                .into_iter()
                .map(|groups| {
                    Item::OwnedJson(Value::Array(
                        groups.into_iter().map(Value::String).collect(),
                    ))
                })
                .collect())
        }
        Leaf::RegexStages(patterns) => {
            let source = match body {
                BodyRef::Html(doc) => dom::serialize_document(doc),
                BodyRef::Shared(doc) => doc.with(dom::serialize_document),
                BodyRef::Node { doc, node } => dom::node_outer_html(doc, node).unwrap_or_default(),
                BodyRef::Json(value) => value.to_string(),
                BodyRef::Text(text) => text.to_string(),
            };
            Ok(regex_get_elements(&source, patterns)
                .into_iter()
                .map(|groups| {
                    Item::OwnedJson(Value::Array(
                        groups.into_iter().map(Value::String).collect(),
                    ))
                })
                .collect())
        }
        Leaf::Css(css) => match body {
            BodyRef::Html(doc) => {
                let steps = list_css_steps(css);
                if steps.is_empty() {
                    return Ok(Vec::new());
                }
                let elements = select_from_document(doc, steps);
                Ok(elements.into_iter().map(Item::Element).collect())
            }
            BodyRef::Shared(doc) => {
                let steps = list_css_steps(css);
                if steps.is_empty() {
                    return Ok(Vec::new());
                }
                Ok(select_list_from_shared(doc, doc.root_id(), steps))
            }
            BodyRef::Node { doc, node } => {
                let steps = list_css_steps(css);
                if steps.is_empty() {
                    return Ok(Vec::new());
                }
                Ok(select_list_from_shared(doc, node, steps))
            }
            _ => Ok(Vec::new()),
        },
        Leaf::Flexible { css, json } => match body {
            BodyRef::Json(value) => json_rule_list(value, json),
            BodyRef::Html(doc) => match css {
                Ok(css) => {
                    let steps = list_css_steps(css);
                    if steps.is_empty() {
                        return Ok(Vec::new());
                    }
                    let elements = select_from_document(doc, steps);
                    Ok(elements.into_iter().map(Item::Element).collect())
                }
                Err(reason) => Err(Error::InvalidRule {
                    rule: json.as_str().to_string(),
                    reason: reason.clone(),
                }),
            },
            BodyRef::Shared(doc) => match css {
                Ok(css) => {
                    let steps = list_css_steps(css);
                    if steps.is_empty() {
                        return Ok(Vec::new());
                    }
                    Ok(select_list_from_shared(doc, doc.root_id(), steps))
                }
                Err(reason) => Err(Error::InvalidRule {
                    rule: json.as_str().to_string(),
                    reason: reason.clone(),
                }),
            },
            BodyRef::Node { doc, node } => match css {
                Ok(css) => {
                    let steps = list_css_steps(css);
                    if steps.is_empty() {
                        return Ok(Vec::new());
                    }
                    Ok(select_list_from_shared(doc, node, steps))
                }
                Err(reason) => Err(Error::InvalidRule {
                    rule: json.as_str().to_string(),
                    reason: reason.clone(),
                }),
            },
            BodyRef::Text(_) => Ok(Vec::new()),
        },
        Leaf::Json { path } => match body {
            BodyRef::Json(value) => json_rule_list(value, path),
            _ => Ok(Vec::new()),
        },
        Leaf::DirectKey { key, css } => match body {
            BodyRef::Json(Value::Object(map)) => Ok(match map.get(key) {
                Some(Value::Array(items)) => items.iter().map(Item::Json).collect(),
                Some(item) => vec![Item::Json(item)],
                None => Vec::new(),
            }),
            BodyRef::Json(_) => Ok(Vec::new()),
            BodyRef::Html(doc) => {
                let Ok(css) = css else {
                    return Ok(Vec::new());
                };
                let steps = list_css_steps(css);
                if steps.is_empty() {
                    return Ok(Vec::new());
                }
                Ok(select_from_document(doc, steps)
                    .into_iter()
                    .map(Item::Element)
                    .collect())
            }
            BodyRef::Shared(doc) => {
                let Ok(css) = css else {
                    return Ok(Vec::new());
                };
                let steps = list_css_steps(css);
                if steps.is_empty() {
                    return Ok(Vec::new());
                }
                Ok(select_list_from_shared(doc, doc.root_id(), steps))
            }
            BodyRef::Node { doc, node } => {
                let Ok(css) = css else {
                    return Ok(Vec::new());
                };
                let steps = list_css_steps(css);
                if steps.is_empty() {
                    return Ok(Vec::new());
                }
                Ok(select_list_from_shared(doc, node, steps))
            }
            _ => Ok(Vec::new()),
        },
        Leaf::XPath { path, extractor } => match body {
            BodyRef::Html(doc) => {
                let full = match extractor {
                    Some(ext) if ext.starts_with('@') => format!("{path}{ext}"),
                    Some(ext) => format!("{path}::{ext}"),
                    None => path.clone(),
                };
                let markup = dom::select_xpath_markup_in_document(doc, &full);
                Ok(markup
                    .into_iter()
                    .map(|value| Item::Markup(Cow::Owned(value)))
                    .collect())
            }
            BodyRef::Shared(doc) => {
                let full = match extractor {
                    Some(ext) if ext.starts_with('@') => format!("{path}{ext}"),
                    Some(ext) => format!("{path}::{ext}"),
                    None => path.clone(),
                };
                let markup = doc.with(|tree| dom::select_xpath_markup_in_document(tree, &full));
                Ok(markup
                    .into_iter()
                    .map(|value| Item::Markup(Cow::Owned(value)))
                    .collect())
            }
            BodyRef::Node { doc, node } => {
                let full = match extractor {
                    Some(ext) if ext.starts_with('@') => format!("{path}{ext}"),
                    Some(ext) => format!("{path}::{ext}"),
                    None => path.clone(),
                };
                let markup = dom::select_xpath_markup_node(doc, node, &full);
                Ok(markup
                    .into_iter()
                    .map(|value| Item::Markup(Cow::Owned(value)))
                    .collect())
            }
            _ => Ok(Vec::new()),
        },
    }
}
fn json_rule_list<'a>(value: &'a Value, path: &JsonPath) -> Result<Vec<Item<'a>>> {
    if path.is_inner_template() {
        return Ok(json_value_string(value, path)
            .map(|text| vec![Item::Text(Cow::Owned(text))])
            .unwrap_or_default());
    }
    Ok(json_select_list(value, path)
        .into_iter()
        .map(Item::Json)
        .collect())
}

fn direct_json_key(value: &Value, key: &str) -> Option<String> {
    match value {
        Value::Object(map) => map.get(key).and_then(dom::value_to_string),
        _ => None,
    }
}

fn json_value_string(value: &Value, path: &JsonPath) -> Option<String> {
    if path.is_inner_template() {
        return eval_json_inner_string(value, path.as_str());
    }
    join_values(
        path.select(value)
            .into_iter()
            .filter_map(dom::value_to_string),
    )
}

fn json_value_string_raw(value: &Value, rule: &str) -> Option<String> {
    if rule.contains("{$") {
        return eval_json_inner_string(value, rule);
    }
    let path = JsonPath::compile(rule);
    json_value_string(value, &path)
}

/// Evaluate embedded JSONPath templates like `prefix-{$.id}-{$.name}`.
fn eval_json_inner_string(value: &Value, rule: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = rule;
    let mut replaced = false;
    while let Some(start) = rest.find("{$") {
        out.push_str(&rest[..start]);
        let candidate = &rest[start..];
        let Some(end) = balanced_brace_end(candidate) else {
            out.push_str(candidate);
            rest = "";
            break;
        };
        let inner = &candidate[1..end];
        let replacement = json_value_string_raw(value, inner).unwrap_or_default();
        if replacement.is_empty() {
            out.push_str(&candidate[..=end]);
        } else {
            out.push_str(&replacement);
            replaced = true;
        }
        rest = &candidate[end + 1..];
    }
    out.push_str(rest);
    if replaced {
        (!out.is_empty()).then_some(out)
    } else {
        None
    }
}

fn balanced_brace_end(input: &str) -> Option<usize> {
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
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
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

/// Matches upstream `AnalyzeRule.getString` unescaping via `StringEscapeUtils.unescapeHtml4`.
fn unescape_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        let after = &rest[index + 1..];
        let mut consumed = None;
        for (offset, ch) in after.char_indices().take(32) {
            if ch == ';' {
                let entity = &rest[index..index + 1 + offset + 1];
                if let Some(decoded) = dom::decode_html_entity(entity) {
                    out.push_str(&decoded);
                    consumed = Some(offset + 2);
                }
                break;
            }
            if !(ch.is_ascii_alphanumeric() || ch == '#') {
                break;
            }
        }
        match consumed {
            Some(len) => rest = &after[len - 1..],
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn join_values(values: impl Iterator<Item = String>) -> Option<String> {
    let joined = values
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    (!joined.is_empty()).then_some(joined)
}

fn regex_source_for_item(item: &Item<'_>) -> String {
    match item {
        Item::Element(element) => dom::outer_html(element),
        Item::Node { doc, node } => dom::node_outer_html(doc, *node).unwrap_or_default(),
        Item::Markup(markup) | Item::Text(markup) => markup.to_string(),
        Item::Json(value) => value.to_string(),
        Item::OwnedJson(value) => value.to_string(),
    }
}

fn regex_apply_stages(source: &str, patterns: &[RegexPattern]) -> Option<String> {
    let mut current = source.to_string();
    for pattern in patterns {
        let mut next = String::new();
        for found in pattern.regex.find_iter(&current) {
            next.push_str(found.as_str());
        }
        if next.is_empty() {
            return None;
        }
        current = next;
    }
    Some(current)
}

fn regex_first_captures(source: &str, patterns: &[RegexPattern]) -> Option<Vec<String>> {
    let (last, prefix) = patterns.split_last()?;
    let current = if prefix.is_empty() {
        source.to_string()
    } else {
        regex_apply_stages(source, prefix)?
    };
    let captures = last.regex.captures(&current)?;
    Some(
        captures
            .iter()
            .map(|group| group.map(|m| m.as_str()).unwrap_or("").to_string())
            .collect(),
    )
}

fn regex_get_elements(source: &str, patterns: &[RegexPattern]) -> Vec<Vec<String>> {
    let Some((last, prefix)) = patterns.split_last() else {
        return Vec::new();
    };
    let current = if prefix.is_empty() {
        source.to_string()
    } else {
        let Some(current) = regex_apply_stages(source, prefix) else {
            return Vec::new();
        };
        current
    };
    last.regex
        .captures_iter(&current)
        .map(|captures| {
            captures
                .iter()
                .map(|group| group.map(|m| m.as_str()).unwrap_or("").to_string())
                .collect()
        })
        .collect()
}

fn eval_regex_string(pattern: &RegexPattern, item: &Item<'_>) -> Option<String> {
    let source = regex_source_for_item(item);
    let captures = pattern.regex.captures(&source)?;
    captures
        .get(1)
        .or_else(|| captures.get(0))
        .map(|m| m.as_str().to_string())
        .filter(|value| !value.is_empty())
}

fn eval_regex_stages_string(patterns: &[RegexPattern], item: &Item<'_>) -> Option<String> {
    let source = regex_source_for_item(item);
    let groups = regex_first_captures(&source, patterns)?;
    groups
        .get(1)
        .or_else(|| groups.first())
        .cloned()
        .filter(|value| !value.is_empty())
}

fn looks_like_html(value: &str) -> bool {
    value.contains('<')
        && value.contains('>')
        && value.contains('<')
        && (value.contains("</")
            || value.starts_with('<')
            || value.contains("<div")
            || value.contains("<a ")
            || value.contains("<span")
            || value.contains("<li"))
}

fn script_uses_dom(script: &str) -> bool {
    [
        ".select(",
        ".attr(",
        ".text(",
        ".html(",
        ".ownText(",
        ".get(",
        ".size(",
        ".outerHtml(",
    ]
    .iter()
    .any(|needle| script.contains(needle))
}

fn eval_js_leaf(
    prefix: Option<&RulePlan>,
    script: &str,
    template: Option<&TemplatePlan>,
    item: &Item<'_>,
    base_url: &str,
    vars: &HashMap<String, String>,
) -> Result<Option<String>> {
    eval_js_leaf_mode(prefix, script, template, item, base_url, vars, true)
}

fn eval_js_leaf_list(
    prefix: Option<&RulePlan>,
    script: &str,
    template: Option<&TemplatePlan>,
    item: &Item<'_>,
    base_url: &str,
    vars: &HashMap<String, String>,
) -> Result<Option<String>> {
    eval_js_leaf_mode(prefix, script, template, item, base_url, vars, false)
}

fn eval_js_leaf_mode(
    prefix: Option<&RulePlan>,
    script: &str,
    template: Option<&TemplatePlan>,
    item: &Item<'_>,
    base_url: &str,
    vars: &HashMap<String, String>,
    scalar: bool,
) -> Result<Option<String>> {
    let input = if let Some(prefix) = prefix {
        let value = prefix
            .eval_string(item, base_url, vars)?
            .unwrap_or_default();
        if looks_like_html(&value) && script_uses_dom(script) {
            JsInput::Html(value)
        } else {
            JsInput::Text(value)
        }
    } else {
        match item {
            Item::Element(element) if element.value().name().eq_ignore_ascii_case("html") => {
                JsInput::Text(dom::outer_html(element))
            }
            Item::Element(element) => JsInput::Html(dom::outer_html(element)),
            Item::Node { doc, node } => {
                if doc
                    .node_name(*node)
                    .is_some_and(|name| name.eq_ignore_ascii_case("html"))
                {
                    JsInput::Text(dom::node_outer_html(doc, *node).unwrap_or_default())
                } else {
                    JsInput::Document {
                        doc: doc.clone(),
                        node: *node,
                    }
                }
            }
            Item::Markup(markup) | Item::Text(markup) => {
                let value = markup.to_string();
                if looks_like_html(&value) {
                    JsInput::Html(value)
                } else {
                    JsInput::Text(value)
                }
            }
            Item::Json(value) => JsInput::Json((**value).clone()),
            Item::OwnedJson(value) => JsInput::Json(value.clone()),
        }
    };
    let rendered_script = match template {
        Some(template) => template.render(item, base_url, vars)?,
        None => script.to_string(),
    };
    let output = if scalar {
        js::eval_js_scalar(&rendered_script, &input, base_url, vars)?
    } else {
        js::eval_js(&rendered_script, &input, base_url, vars)?
    };
    Ok((!output.is_empty()).then_some(output))
}

fn plan_is_dom_selector(plan: &RulePlan) -> bool {
    match &plan.expr {
        Expr::Leaf(Leaf::Css(_)) => true,
        Expr::Leaf(Leaf::Flexible { css, .. }) => css.is_ok(),
        Expr::Chain { parts, .. } => !parts.is_empty() && parts.iter().all(plan_is_dom_selector),
        _ => false,
    }
}

fn eval_js_list<'a>(
    prefix: Option<&RulePlan>,
    script: &str,
    template: Option<&TemplatePlan>,
    body: BodyRef<'a>,
    base_url: &str,
    vars: &HashMap<String, String>,
) -> Result<Vec<Item<'a>>> {
    let input = if let Some(prefix) = prefix {
        let items = prefix.select_list_body(body, base_url, vars)?;
        let has_dom_elements = items
            .iter()
            .any(|item| matches!(item, Item::Element(_) | Item::Node { .. } | Item::Markup(_)))
            || (items.is_empty() && body.is_html() && plan_is_dom_selector(prefix));
        let all_handles =
            !items.is_empty() && items.iter().all(|item| matches!(item, Item::Node { .. }));
        if all_handles {
            let handles = items
                .iter()
                .filter_map(|item| match item {
                    Item::Node { doc, node } => Some(js::JsElementHandle {
                        doc: doc.clone(),
                        node: *node,
                    }),
                    _ => None,
                })
                .collect();
            JsInput::DocumentElements(handles)
        } else {
            let rendered = items
                .iter()
                .map(|item| match item {
                    Item::Element(element) => dom::outer_html(element),
                    Item::Node { doc, node } => {
                        dom::node_outer_html(doc, *node).unwrap_or_default()
                    }
                    Item::Markup(markup) | Item::Text(markup) => markup.to_string(),
                    Item::Json(value) => (*value).to_string(),
                    Item::OwnedJson(value) => value.to_string(),
                })
                .collect::<Vec<_>>();
            if has_dom_elements {
                JsInput::Elements(rendered)
            } else {
                let html = rendered.join("\n");
                if looks_like_html(&html) {
                    JsInput::Html(html)
                } else {
                    JsInput::Text(html)
                }
            }
        }
    } else {
        match body {
            BodyRef::Html(doc) => JsInput::Text(dom::outer_html(&doc.root_element())),
            BodyRef::Shared(doc) => {
                JsInput::Text(doc.with(|tree| dom::outer_html(&tree.root_element())))
            }
            BodyRef::Node { doc, node } => {
                JsInput::Text(dom::node_outer_html(doc, node).unwrap_or_default())
            }
            BodyRef::Json(value) => JsInput::Json(value.clone()),
            BodyRef::Text(text) => JsInput::Text(text.to_string()),
        }
    };
    let rendered_script = match template {
        Some(template) => {
            let template_item = body.item();
            template.render(&template_item, base_url, vars)?
        }
        None => script.to_string(),
    };
    let output = js::eval_js(&rendered_script, &input, base_url, vars)?;
    Ok(parse_js_list_items(&output))
}

fn parse_js_list_items(output: &str) -> Vec<Item<'static>> {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return match value {
            Value::Array(items) => items
                .into_iter()
                .filter(|item| !item.is_null())
                .map(js_value_to_item)
                .collect(),
            Value::Object(_) => vec![Item::OwnedJson(value)],
            Value::Null => Vec::new(),
            other => vec![Item::Text(Cow::Owned(
                dom::value_to_string(&other).unwrap_or_default(),
            ))],
        };
    }
    if looks_like_html(trimmed) {
        let mut items = dom::split_top_level_elements(trimmed)
            .into_iter()
            .map(|html| Item::Markup(Cow::Owned(html)))
            .collect::<Vec<_>>();
        if items.is_empty() {
            items.push(Item::Markup(Cow::Owned(trimmed.to_string())));
        }
        return items;
    }
    let lines: Vec<String> = trimmed
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    if lines.is_empty() {
        vec![Item::Text(Cow::Owned(trimmed.to_string()))]
    } else {
        lines
            .into_iter()
            .map(|line| Item::Text(Cow::Owned(line)))
            .collect()
    }
}

fn js_value_to_item(value: Value) -> Item<'static> {
    match value {
        Value::String(text) => {
            let trimmed = text.trim();
            if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                if parsed.is_object() || parsed.is_array() {
                    return Item::OwnedJson(parsed);
                }
            }
            if looks_like_html(&text) {
                Item::Markup(Cow::Owned(text))
            } else {
                Item::Text(Cow::Owned(text))
            }
        }
        other => Item::OwnedJson(other),
    }
}

#[derive(Debug, Clone)]
enum JsPiece {
    Text(String),
    Script(String),
}

fn split_js_pieces(raw: &str) -> Option<Vec<JsPiece>> {
    let mut pieces = Vec::new();
    let mut pos = 0usize;
    let mut found = false;
    while pos < raw.len() {
        let rest = &raw[pos..];
        let lt = find_top_level_token_ci(rest, "<js>");
        let at = find_top_level_token_ci(rest, "@js:");
        let (idx, is_at) = match (lt, at) {
            (None, None) => break,
            (Some(a), None) => (a, false),
            (None, Some(b)) => (b, true),
            (Some(a), Some(b)) => {
                if a <= b {
                    (a, false)
                } else {
                    (b, true)
                }
            }
        };
        let before = &rest[..idx];
        if !before.trim().is_empty() {
            pieces.push(JsPiece::Text(before.to_string()));
        }
        found = true;
        if is_at {
            pieces.push(JsPiece::Script(rest[idx + 4..].to_string()));
            pos = raw.len();
            break;
        }
        let after = &rest[idx + 4..];
        if let Some(end) = find_ascii_ci(after, "</js>") {
            pieces.push(JsPiece::Script(after[..end].to_string()));
            pos += idx + 4 + end + 5;
        } else {
            pieces.push(JsPiece::Script(after.to_string()));
            pos = raw.len();
        }
    }
    if pos < raw.len() {
        let tail = &raw[pos..];
        if !tail.trim().is_empty() {
            pieces.push(JsPiece::Text(tail.to_string()));
        }
    }
    found.then_some(pieces)
}

fn compile_js_sequence(raw: &str) -> Option<RulePlan> {
    let pieces = split_js_pieces(raw)?;
    let js_count = pieces
        .iter()
        .filter(|piece| matches!(piece, JsPiece::Script(_)))
        .count();
    if js_count == 1 {
        let last_is_script = matches!(pieces.last(), Some(JsPiece::Script(_)));
        let prefix_shape = pieces.len() == 1
            || (pieces.len() == 2 && matches!(pieces.first(), Some(JsPiece::Text(_))));
        if last_is_script && prefix_shape {
            return None;
        }
    }
    let mut plans = Vec::new();
    let mut issues = Vec::new();
    let mut capabilities = BTreeSet::new();
    for piece in pieces {
        let plan = match piece {
            JsPiece::Text(text) => RulePlan::compile(&text),
            JsPiece::Script(script) => {
                let (script_core, transform, _regex_issues, regex_capabilities) =
                    split_regex(&script);
                let mut plan_capabilities = regex_capabilities;
                plan_capabilities.insert(Capability::Js);
                let template = template_for_js_script(script_core);
                RulePlan {
                    raw: script.trim().to_string(),
                    expr: Expr::Js {
                        prefix: None,
                        script: script_core.to_string(),
                        template,
                    },
                    transform,
                    issues: Vec::new(),
                    capabilities: plan_capabilities,
                    puts: Vec::new(),
                }
            }
        };
        issues.extend(plan.issues.clone());
        capabilities.extend(plan.capabilities.iter().copied());
        plans.push(plan);
    }
    if plans.is_empty() {
        return None;
    }
    if plans.len() == 1 {
        let mut plan = plans.remove(0);
        plan.raw = raw.to_string();
        return Some(plan);
    }
    Some(RulePlan {
        raw: raw.to_string(),
        expr: Expr::Sequence(plans),
        transform: None,
        issues,
        capabilities,
        puts: Vec::new(),
    })
}

fn regex_rule_patterns(raw: &str) -> Option<Vec<String>> {
    let trimmed = raw.trim();
    let rest = if let Some(rest) = strip_prefix_ci(trimmed, "@regex:") {
        rest
    } else {
        trimmed.strip_prefix(':')?
    };
    let patterns: Vec<String> = rest
        .split("&&")
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect();
    (!patterns.is_empty()).then_some(patterns)
}

fn is_regex_prefixed(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.starts_with(':') || strip_prefix_ci(trimmed, "@regex:").is_some()
}

fn contains_capture_placeholder(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'$' && idx + 1 < bytes.len() && bytes[idx + 1].is_ascii_digit() {
            return true;
        }
        idx += 1;
    }
    false
}

fn capture_array<'a>(item: &'a Item<'_>) -> Option<&'a [Value]> {
    match item {
        Item::Json(Value::Array(values)) | Item::OwnedJson(Value::Array(values)) => {
            Some(values.as_slice())
        }
        _ => None,
    }
}

fn eval_capture_template(raw: &str, item: &Item<'_>) -> Option<String> {
    let Some(values) = capture_array(item) else {
        return (!raw.is_empty()).then(|| raw.to_string());
    };
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'$' && idx + 1 < bytes.len() && bytes[idx + 1].is_ascii_digit() {
            let start_digits = idx + 1;
            let mut end_digits = start_digits + 1;
            if end_digits < bytes.len() && bytes[end_digits].is_ascii_digit() {
                end_digits += 1;
            }
            let token = &raw[start_digits..end_digits];
            if let Ok(index) = token.parse::<usize>() {
                if let Some(value) = values.get(index) {
                    if let Some(text) = dom::value_to_string(value) {
                        out.push_str(&text);
                    }
                    idx = end_digits;
                    continue;
                }
            }
        }
        let ch = raw[idx..].chars().next().unwrap_or('?');
        out.push(ch);
        idx += ch.len_utf8();
    }
    (!out.is_empty()).then_some(out)
}

fn parsed_root_item(parsed: &ParsedBody) -> Item<'_> {
    match parsed {
        ParsedBody::Html(doc) => Item::Element(doc.root_element()),
        ParsedBody::Shared(doc) => Item::Node {
            doc: doc.clone(),
            node: doc.root_id(),
        },
        ParsedBody::Json(value) => Item::Json(value),
        ParsedBody::Text(text) => Item::Text(Cow::Borrowed(text.as_str())),
    }
}

fn eval_plan_on_text(
    plan: &RulePlan,
    text: &str,
    base_url: &str,
    vars: &HashMap<String, String>,
) -> Result<Option<String>> {
    if let Expr::Js {
        prefix: None,
        script,
        ..
    } = &plan.expr
    {
        let mut out = if script.trim().is_empty() {
            Some(text.to_string())
        } else {
            let value =
                js::eval_js_scalar(script, &JsInput::Text(text.to_string()), base_url, vars)?;
            (!value.is_empty()).then_some(value)
        };
        if let Some(transform) = &plan.transform {
            if let Some(value) = out.take() {
                out = Some(transform.apply_in(
                    &value,
                    &Item::Text(Cow::Borrowed(text)),
                    base_url,
                    vars,
                )?);
            }
        }
        return Ok(out
            .map(|value| unescape_html_entities(&value))
            .filter(|value| !value.is_empty()));
    }
    if matches!(plan.expr, Expr::Leaf(Leaf::Identity) | Expr::Empty) {
        return plan.eval_string(&Item::Text(Cow::Borrowed(text)), base_url, vars);
    }
    let parsed = ParsedBody::parse_shared(text);
    let root = parsed_root_item(&parsed);
    plan.eval_string(&root, base_url, vars)
}

fn eval_sequence_string(
    parts: &[RulePlan],
    item: &Item<'_>,
    base_url: &str,
    vars: &HashMap<String, String>,
) -> Result<Option<String>> {
    let Some((first, rest)) = parts.split_first() else {
        return Ok(None);
    };
    let mut value = first.eval_string(item, base_url, vars)?;
    for part in rest {
        let Some(text) = value.take() else {
            return Ok(None);
        };
        value = eval_plan_on_text(part, &text, base_url, vars)?;
    }
    Ok(value)
}

fn eval_sequence_list(
    parts: &[RulePlan],
    item: &Item<'_>,
    base_url: &str,
    vars: &HashMap<String, String>,
) -> Result<Option<String>> {
    if let Some((last, prefix)) = parts.split_last() {
        if let Expr::Js {
            prefix: None,
            script,
            ..
        } = &last.expr
        {
            if let Some(input) = eval_sequence_string(prefix, item, base_url, vars)? {
                let mut out = if script.trim().is_empty() {
                    input
                } else {
                    js::eval_js(script, &JsInput::Text(input), base_url, vars)?
                };
                if let Some(transform) = &last.transform {
                    let next = transform.apply_in(
                        &out,
                        &Item::Text(Cow::Borrowed(out.as_str())),
                        base_url,
                        vars,
                    )?;
                    out = next;
                }
                return Ok((!out.is_empty()).then_some(out));
            }
            return Ok(None);
        }
    }
    eval_sequence_string(parts, item, base_url, vars)
}

fn own_item_owned(item: Item<'_>) -> Item<'static> {
    match item {
        Item::Element(element) => Item::Markup(Cow::Owned(dom::outer_html(&element))),
        Item::Node { doc, node } => Item::Node { doc, node },
        Item::Markup(markup) => Item::Markup(Cow::Owned(markup.into_owned())),
        Item::Text(text) => Item::Text(Cow::Owned(text.into_owned())),
        Item::Json(value) => Item::OwnedJson(value.clone()),
        Item::OwnedJson(value) => Item::OwnedJson(value),
    }
}

fn select_sequence_list(
    parts: &[RulePlan],
    body: BodyRef<'_>,
    base_url: &str,
    vars: &HashMap<String, String>,
) -> Result<Vec<Item<'static>>> {
    let Some((last, prefix)) = parts.split_last() else {
        return Ok(Vec::new());
    };
    if prefix.is_empty() {
        return Ok(last
            .select_list_body(body, base_url, vars)?
            .into_iter()
            .map(own_item_owned)
            .collect());
    }
    let root = body.item();
    let Some(text) = eval_sequence_string(prefix, &root, base_url, vars)? else {
        return Ok(Vec::new());
    };
    let parsed = ParsedBody::parse_shared(&text);
    let parsed_body = BodyRef::from_parsed(&parsed);
    let items = last.select_list_body(parsed_body, base_url, vars)?;
    Ok(items.into_iter().map(own_item_owned).collect())
}

fn split_js_rule(raw: &str) -> Option<(Option<String>, String)> {
    let trimmed = raw.trim();
    if let Some(idx) = find_top_level_token_ci(trimmed, "@js:") {
        let prefix = trimmed[..idx].trim();
        let script = trimmed[idx + 4..].to_string();
        return Some(((!prefix.is_empty()).then(|| prefix.to_string()), script));
    }
    if let Some(idx) = find_top_level_token_ci(trimmed, "<js>") {
        let prefix = trimmed[..idx].trim();
        let rest = &trimmed[idx + 4..];
        let script = match find_ascii_ci(rest, "</js>") {
            Some(end) => rest[..end].to_string(),
            None => rest.to_string(),
        };
        return Some(((!prefix.is_empty()).then(|| prefix.to_string()), script));
    }
    if let Some(rest) = strip_prefix_ci(trimmed, "js:") {
        return Some((None, rest.to_string()));
    }
    None
}

fn find_top_level_token_ci(input: &str, token: &str) -> Option<usize> {
    let mut square = 0i32;
    let mut paren = 0i32;
    let mut brace = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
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
            '{' => brace += 1,
            '}' => brace -= 1,
            _ => {}
        }
        if square == 0
            && paren == 0
            && brace == 0
            && input
                .get(idx..idx + token.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(token))
        {
            return Some(idx);
        }
    }
    None
}

pub(crate) fn extract_js_script(raw: &str) -> Option<String> {
    split_js_rule(raw).and_then(|(prefix, script)| {
        if prefix.as_deref().map(str::trim).unwrap_or("").is_empty() {
            Some(script)
        } else {
            None
        }
    })
}

fn json_select_list<'a>(value: &'a Value, path: &JsonPath) -> Vec<&'a Value> {
    let mut out = Vec::new();
    for item in path.select(value) {
        match item {
            Value::Array(entries) => out.extend(entries.iter()),
            other => out.push(other),
        }
    }
    out
}

pub fn normalize_json_path(rule: &str) -> String {
    let rule = rule.trim();
    if rule.starts_with('$') {
        return rule.to_string();
    }
    if let Some(rest) = rule.strip_prefix('.') {
        return format!("${rest}");
    }
    format!("$.{rule}")
}

fn parse_leaf(
    core: &str,
    issues: &mut Vec<RuleIssue>,
    capabilities: &mut BTreeSet<Capability>,
) -> Leaf {
    let raw = core.trim();
    if raw.is_empty() {
        return Leaf::Error {
            rule: String::new(),
            reason: "empty rule".to_string(),
        };
    }

    if let Some(rest) = strip_prefix_ci(raw, "@regex:") {
        capabilities.insert(Capability::Regex);
        let pattern = rest.trim();
        return match RegexPattern::compile(pattern) {
            Ok(pattern) => Leaf::Regex { pattern },
            Err(error) => {
                issues.push(RuleIssue {
                    kind: RuleIssueKind::InvalidRule,
                    message: format!("invalid regex `{pattern}`: {error}"),
                });
                Leaf::Error {
                    rule: raw.to_string(),
                    reason: error.to_string(),
                }
            }
        };
    }
    if raw.starts_with(':') {
        capabilities.insert(Capability::Regex);
        let pattern = raw.trim_start_matches(':').trim();
        return match RegexPattern::compile(pattern) {
            Ok(pattern) => Leaf::Regex { pattern },
            Err(error) => {
                issues.push(RuleIssue {
                    kind: RuleIssueKind::InvalidRule,
                    message: format!("invalid regex `{pattern}`: {error}"),
                });
                Leaf::Error {
                    rule: raw.to_string(),
                    reason: error.to_string(),
                }
            }
        };
    }

    if let Some(rest) = raw.strip_prefix("@@") {
        capabilities.insert(Capability::JsonPath);
        let key = rest.to_string();
        let css = parse_css_rule(&key);
        return Leaf::DirectKey { key, css };
    }

    if let Some(rest) = strip_prefix_ci(raw, "@css:") {
        capabilities.insert(Capability::Css);
        return match parse_css_rule(rest) {
            Ok(css) => Leaf::Css(css),
            Err(reason) => {
                issues.push(RuleIssue {
                    kind: RuleIssueKind::InvalidRule,
                    message: format!("invalid CSS rule `{rest}`: {reason}"),
                });
                Leaf::Error {
                    rule: raw.to_string(),
                    reason,
                }
            }
        };
    }

    if let Some(rest) = strip_prefix_ci(raw, "@xpath:") {
        return compile_xpath(rest, raw, issues, capabilities);
    }

    if let Some(rest) = strip_prefix_ci(raw, "@json:") {
        capabilities.insert(Capability::JsonPath);
        return Leaf::Json {
            path: JsonPath::compile(rest.trim()),
        };
    }

    // Template rules may start with a slash (for example a JSON-derived path
    // like `/cdn/book/{{$.id}}.html`); they are not XPath expressions.
    if raw.contains("{{") || contains_put_get(raw) {
        capabilities.insert(Capability::Template);
        if template_contains_js(raw) {
            capabilities.insert(Capability::Js);
        }
        return Leaf::Template(TemplatePlan::compile(raw));
    }

    if raw.contains("{$") && !raw.contains("{{") {
        capabilities.insert(Capability::JsonPath);
        return Leaf::Json {
            path: JsonPath::compile(raw),
        };
    }

    if raw.starts_with('/') || raw.starts_with("./") {
        return compile_xpath(raw, raw, issues, capabilities);
    }

    if raw.starts_with('$') {
        capabilities.insert(Capability::JsonPath);
        return Leaf::Json {
            path: JsonPath::compile(raw),
        };
    }

    let css = parse_css_rule(raw);
    capabilities.insert(Capability::Css);
    capabilities.insert(Capability::JsonPath);
    Leaf::Flexible {
        css: css.map_err(|reason| {
            if raw.contains('@') {
                issues.push(RuleIssue {
                    kind: RuleIssueKind::InvalidRule,
                    message: format!("invalid CSS rule `{raw}`: {reason}"),
                });
            }
            reason
        }),
        json: JsonPath::compile(raw),
    }
}

fn compile_xpath(
    path: &str,
    raw: &str,
    issues: &mut Vec<RuleIssue>,
    capabilities: &mut BTreeSet<Capability>,
) -> Leaf {
    capabilities.insert(Capability::XPath);
    let (path, extractor) = dom::split_xpath_axis(path.trim());
    if let Err(error) = sxd_xpath::Factory::new().build(&path) {
        issues.push(RuleIssue {
            kind: RuleIssueKind::InvalidRule,
            message: format!("invalid XPath `{path}`: {error}"),
        });
        return Leaf::Error {
            rule: raw.to_string(),
            reason: error.to_string(),
        };
    }
    Leaf::XPath { path, extractor }
}

fn parse_css_rule(raw: &str) -> std::result::Result<CssRule, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("empty CSS rule".to_string());
    }
    let normalized = normalize_compact_legacy_steps(raw);
    let raw = normalized.as_str();
    let parts = split_by_delimiter(raw, "@");
    let parts: Vec<String> = parts
        .into_iter()
        .map(|part| part.trim().to_string())
        .collect();

    if parts.len() == 1 {
        let part = &parts[0];
        if is_bare_extractor(part) {
            return Ok(CssRule::new(Vec::new(), normalize_extractor(part), true));
        }
        if part.is_empty() {
            return Err("empty selector".to_string());
        }
        return Ok(CssRule::new(
            vec![CssSelector::parse(part)?],
            "text".to_string(),
            false,
        ));
    }

    let mut parts = parts;
    let last = parts.pop().unwrap_or_default();
    let mut steps = Vec::new();
    for part in parts {
        if part.is_empty() {
            continue;
        }
        steps.push(CssSelector::parse(&part)?);
    }

    let last_is_selector = last.is_empty()
        || last.starts_with("tag.")
        || last.starts_with("class.")
        || last.starts_with("id.")
        || (!last.starts_with("attr[")
            && !last.starts_with("abs:")
            && !last.starts_with('\\')
            && !last.contains('|')
            && last
                .chars()
                .any(|ch| matches!(ch, '.' | '#' | '[' | ']' | ':' | ' ' | '>' | '+' | '~')));
    if last_is_selector {
        if last.is_empty() {
            return Err("empty extractor".to_string());
        }
        steps.push(CssSelector::parse(&last)?);
        Ok(CssRule::new(steps, "text".to_string(), false))
    } else {
        Ok(CssRule::new(steps, normalize_extractor(&last), true))
    }
}

fn is_bare_extractor(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "text"
            | "owntext"
            | "html"
            | "outerhtml"
            | "textnodes"
            | "all"
            | "node"
            | "href"
            | "src"
            | "data-src"
            | "data-original"
            | "value"
            | "title"
            | "alt"
            | "content"
            | "datetime"
            | "poster"
    ) || value.starts_with("attr[")
        || value.starts_with('@')
}

/// Convert compact legacy forms like `.block.p.4 a` into step rules
/// `.block@p.4@a`, which our CSS/index compiler already understands.
fn normalize_compact_legacy_steps(raw: &str) -> String {
    static COMPACT: OnceLock<Regex> = OnceLock::new();
    let regex = COMPACT.get_or_init(|| {
        Regex::new(r"^(\.[A-Za-z0-9_-]+)\.([A-Za-z][A-Za-z0-9-]*)\.(-?\d+)((?:\s+[^\s@]+)*)(@.*)?$")
            .expect("valid compact legacy regex")
    });
    let Some(captures) = regex.captures(raw) else {
        return raw.to_string();
    };
    let class = captures.get(1).map(|m| m.as_str()).unwrap_or("");
    let tag = captures.get(2).map(|m| m.as_str()).unwrap_or("");
    let index = captures.get(3).map(|m| m.as_str()).unwrap_or("");
    let rest = captures.get(4).map(|m| m.as_str()).unwrap_or("").trim();
    let tail = captures.get(5).map(|m| m.as_str()).unwrap_or("");
    let mut out = format!("{class}@{tag}.{index}");
    for part in rest.split_whitespace().filter(|part| !part.is_empty()) {
        out.push('@');
        out.push_str(part);
    }
    out.push_str(tail);
    out
}

fn normalize_extractor(extractor: &str) -> String {
    let extractor = extractor.trim();
    match extractor.to_ascii_lowercase().as_str() {
        "text" => "text".to_string(),
        "owntext" => "ownText".to_string(),
        "html" => "html".to_string(),
        "outerhtml" => "outerHtml".to_string(),
        "textnodes" => "textNodes".to_string(),
        "all" => "all".to_string(),
        "node" => "node".to_string(),
        _ => extractor.strip_prefix('@').unwrap_or(extractor).to_string(),
    }
}

fn split_regex(
    raw: &str,
) -> (
    &str,
    Option<RegexReplace>,
    Vec<RuleIssue>,
    BTreeSet<Capability>,
) {
    let Some(idx) = find_top_level_pair(raw, "##") else {
        return (raw, None, Vec::new(), BTreeSet::new());
    };
    let core = raw[..idx].trim();
    let mut rest = &raw[idx + 2..];
    let mut first_only = false;
    if let Some(stripped) = rest.strip_suffix("###") {
        rest = stripped;
        first_only = true;
    } else if let Some(stripped) = rest.strip_suffix("##") {
        rest = stripped;
    }
    let mut segments: Vec<&str> = rest.split("##").collect();
    while segments.len() > 2 && segments.last().is_some_and(|value| value.is_empty()) {
        segments.pop();
    }
    let pattern = segments.first().copied().unwrap_or_default();
    let replacement = segments.get(1).copied().unwrap_or("");
    if segments.len() > 2 {
        first_only = true;
    }

    let mut issues = Vec::new();
    let mut capabilities = BTreeSet::new();
    capabilities.insert(Capability::Regex);
    let dynamic = pattern.contains("{{")
        || contains_put_get(pattern)
        || replacement.contains("{{")
        || contains_put_get(replacement);
    if dynamic {
        capabilities.insert(Capability::Template);
        if template_contains_js(pattern) || template_contains_js(replacement) {
            capabilities.insert(Capability::Js);
        }
    }
    let mut negative_lookahead = None;
    let normalized = normalize_regex_pattern(pattern);
    let compiled = if pattern.is_empty() || dynamic {
        None
    } else {
        match Regex::new(&normalized) {
            Ok(regex) => Some(regex),
            Err(error) => {
                negative_lookahead = parse_negative_lookahead(&normalized);
                let last_occurrence = parse_last_occurrence(&normalized);
                if negative_lookahead.is_none() && last_occurrence.is_none() {
                    let js_fallback = {
                        #[cfg(feature = "js")]
                        {
                            if crate::replace::validate_js_regex(&normalized).is_ok() {
                                capabilities.insert(Capability::Js);
                                true
                            } else {
                                false
                            }
                        }
                        #[cfg(not(feature = "js"))]
                        {
                            false
                        }
                    };
                    if !js_fallback {
                        issues.push(RuleIssue {
                            kind: RuleIssueKind::InvalidRule,
                            message: format!("invalid regex `{pattern}`: {error}"),
                        });
                    }
                }
                None
            }
        }
    };
    (
        core,
        Some(RegexReplace {
            pattern: pattern.to_string(),
            replacement: replacement.to_string(),
            first_only,
            compiled,
            negative_lookahead,
            pattern_template: template_for_dynamic(pattern),
            replacement_template: template_for_dynamic(replacement),
        }),
        issues,
        capabilities,
    )
}

pub(crate) fn normalize_regex_pattern(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    let mut chars = pattern.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.peek().copied() {
                Some(next) if !next.is_ascii() => {
                    chars.next();
                    out.push(next);
                }
                Some(next) => {
                    out.push('\\');
                    out.push(next);
                    chars.next();
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn parse_negative_lookahead(pattern: &str) -> Option<Regex> {
    let rest = pattern.strip_prefix("^(?!")?;
    let end = rest.find(").*$")?;
    Regex::new(&normalize_regex_pattern(&rest[..end])).ok()
}

/// Handles the common Java lookaround style `(X)(?!.*\1)` (last match of X).
fn parse_last_occurrence(pattern: &str) -> Option<Regex> {
    let rest = pattern.strip_prefix('(')?;
    let marker = ")(?!.*\\1)";
    let idx = rest.find(marker)?;
    if idx + marker.len() != rest.len() {
        return None;
    }
    Regex::new(&normalize_regex_pattern(&rest[..idx])).ok()
}

fn identity_string(item: &Item<'_>) -> Option<String> {
    let text = match item {
        Item::Element(element) => dom::outer_html(element),
        Item::Node { doc, node } => dom::node_outer_html(doc, *node).unwrap_or_default(),
        Item::Markup(markup) | Item::Text(markup) => markup.to_string(),
        Item::Json(value) => value.to_string(),
        Item::OwnedJson(value) => value.to_string(),
    };
    (!text.is_empty()).then_some(text)
}

fn find_top_level_pair(input: &str, pair: &str) -> Option<usize> {
    let mut square = 0i32;
    let mut paren = 0i32;
    let mut brace = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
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
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '[' => square += 1,
            ']' => square -= 1,
            '(' => paren += 1,
            ')' => paren -= 1,
            '{' => brace += 1,
            '}' => brace -= 1,
            _ if square == 0 && paren == 0 && brace == 0 && input[idx..].starts_with(pair) => {
                return Some(idx);
            }
            _ => {}
        }
    }
    None
}

fn split_top_level<'a>(input: &'a str, delimiters: &[&'a str]) -> (Vec<String>, Option<&'a str>) {
    let Some((idx, delimiter)) = find_next_delimiter(input, delimiters, 0) else {
        return (vec![input.trim().to_string()], None);
    };
    let parts = split_by_delimiter_from(input, delimiter, 0);
    let _ = idx;
    (parts, Some(delimiter))
}

fn split_by_delimiter(input: &str, delimiter: &str) -> Vec<String> {
    split_by_delimiter_from(input, delimiter, 0)
}

fn split_by_delimiter_from(input: &str, delimiter: &str, from: usize) -> Vec<String> {
    let mut parts = Vec::new();
    let mut start = from;
    let mut search = from;
    while let Some((idx, _)) = find_next_delimiter(input, &[delimiter], search) {
        parts.push(input[start..idx].trim().to_string());
        start = idx + delimiter.len();
        search = start;
    }
    parts.push(input[start..].trim().to_string());
    parts
}

fn find_next_delimiter<'a>(
    input: &'a str,
    delimiters: &[&'a str],
    from: usize,
) -> Option<(usize, &'a str)> {
    let mut square = 0i32;
    let mut paren = 0i32;
    let mut brace = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut in_template = 0i32;
    let mut in_js = false;

    for (idx, ch) in input.char_indices().filter(|(idx, _)| *idx >= from) {
        if in_js {
            if input
                .get(idx..idx + 5)
                .is_some_and(|head| head.eq_ignore_ascii_case("</js>"))
            {
                in_js = false;
            }
            continue;
        }
        if input
            .get(idx..idx + 4)
            .is_some_and(|head| head.eq_ignore_ascii_case("<js>"))
        {
            in_js = true;
            continue;
        }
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
        if in_template > 0 {
            if input[idx..].starts_with("{{") {
                in_template += 1;
            } else if input[idx..].starts_with("}}") {
                in_template -= 1;
            }
            continue;
        }
        match ch {
            '"' | '\'' => {
                quote = Some(ch);
                continue;
            }
            '[' => square += 1,
            ']' => square -= 1,
            '(' => paren += 1,
            ')' => paren -= 1,
            '{' => brace += 1,
            '}' => brace -= 1,
            _ => {}
        }
        if input[idx..].starts_with("{{") {
            in_template += 1;
            continue;
        }
        if square == 0 && paren == 0 && brace == 0 {
            for delimiter in delimiters {
                if input[idx..].starts_with(delimiter) {
                    return Some((idx, delimiter));
                }
            }
        }
    }
    None
}

fn strip_prefix_ci<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    input
        .get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))
        .map(|_| &input[prefix.len()..])
}

fn item_to_js_input(item: &Item<'_>) -> JsInput {
    match item {
        Item::Element(element) => {
            let html = dom::outer_html(element);
            if looks_like_html(&html) {
                JsInput::Html(html)
            } else {
                JsInput::Text(html)
            }
        }
        Item::Node { doc, node } => {
            if doc
                .node_name(*node)
                .is_some_and(|name| name.eq_ignore_ascii_case("html"))
            {
                JsInput::Text(dom::node_outer_html(doc, *node).unwrap_or_default())
            } else {
                JsInput::Document {
                    doc: doc.clone(),
                    node: *node,
                }
            }
        }
        Item::Markup(markup) | Item::Text(markup) => {
            let value = markup.to_string();
            if looks_like_html(&value) {
                JsInput::Html(value)
            } else {
                JsInput::Text(value)
            }
        }
        Item::Json(value) => JsInput::Json((**value).clone()),
        Item::OwnedJson(value) => JsInput::Json(value.clone()),
    }
}

pub(crate) fn template_contains_js(raw: &str) -> bool {
    let mut rest = raw;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            break;
        };
        let expr = after[..end].trim();
        if !expr.is_empty() && !is_simple_identifier(expr) && !is_rule_expression(expr) {
            return true;
        }
        rest = &after[end + 2..];
    }
    false
}

fn is_simple_identifier(expr: &str) -> bool {
    let mut chars = expr.chars();
    match chars.next() {
        Some(ch) if ch.is_ascii_alphabetic() || ch == '_' => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn is_rule_expression(expr: &str) -> bool {
    expr.starts_with('@')
        || expr.starts_with("$.")
        || expr.starts_with("$[")
        || expr.starts_with("//")
        || expr.starts_with("./")
}

fn contains_put_get(raw: &str) -> bool {
    find_ascii_ci(raw, "@get:").is_some()
}

fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    let hay = haystack.as_bytes();
    let ndl = needle.as_bytes();
    if hay.len() < ndl.len() {
        return None;
    }
    hay.windows(ndl.len()).position(|window| {
        window
            .iter()
            .zip(ndl)
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
    })
}

fn extract_put_rules(input: &str) -> (String, Vec<(String, String)>) {
    let mut out = String::with_capacity(input.len());
    let mut puts = Vec::new();
    let mut rest = input;
    while let Some(idx) = find_ascii_ci(rest, "@put:") {
        let after = &rest[idx + 5..];
        if !after.starts_with('{') {
            out.push_str(&rest[..idx + 5]);
            rest = after;
            continue;
        }
        let Some(end) = after.find('}') else {
            out.push_str(&rest[..idx]);
            rest = "";
            break;
        };
        let json = &after[..=end];
        if let Ok(serde_json::Value::Object(map)) = crate::json_lenient::parse_lenient_json(json) {
            for (key, value) in map {
                let value = match value {
                    serde_json::Value::String(text) => text,
                    other => other.to_string(),
                };
                puts.push((key, value));
            }
        }
        // Remove the directive from the rule text, like upstream splitPutRule.
        out.push_str(&rest[..idx]);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    (out, puts)
}

pub fn render_url_rule(
    template: &str,
    base_url: &str,
    vars: &HashMap<String, String>,
) -> Result<String> {
    let expanded = expand_url_js(template, base_url, vars)?;
    let rendered = eval_url_template_js(&expanded, base_url, vars)?;
    Ok(render_url_template(&rendered, vars))
}

fn expand_url_js(template: &str, base_url: &str, vars: &HashMap<String, String>) -> Result<String> {
    let mut result = template.to_string();
    let mut rest = template;
    loop {
        let lt = find_ascii_ci(rest, "<js>");
        let at = find_ascii_ci(rest, "@js:");
        let next = match (lt, at) {
            (None, None) => None,
            (Some(a), None) => Some((a, false)),
            (None, Some(b)) => Some((b, true)),
            (Some(a), Some(b)) => Some(if a <= b { (a, false) } else { (b, true) }),
        };
        let Some((idx, is_at)) = next else { break };
        let prefix = rest[..idx].trim();
        if !prefix.is_empty() {
            result = prefix.replace("@result", &result);
        }
        let (script, consumed) = if is_at {
            (rest[idx + 4..].to_string(), rest.len())
        } else {
            let after = &rest[idx + 4..];
            let Some(end) = find_ascii_ci(after, "</js>") else {
                break;
            };
            (after[..end].to_string(), idx + 4 + end + 5)
        };
        result = js::eval_url_script(&script, base_url, vars, &result)?;
        rest = &rest[consumed..];
    }
    let tail = rest.trim();
    if !tail.is_empty() {
        result = tail.replace("@result", &result);
    }
    Ok(result)
}

fn eval_url_template_js(
    template: &str,
    base_url: &str,
    vars: &HashMap<String, String>,
) -> Result<String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let expr = after[..end].trim();
        let value = if let Some(value) = vars.get(expr) {
            value.clone()
        } else {
            js::eval_url_script(expr, base_url, vars, "")?
        };
        out.push_str(&value);
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

pub fn render_url_template(template: &str, vars: &HashMap<String, String>) -> String {
    let mut rendered = template.to_string();
    for (key, value) in vars {
        rendered = rendered.replace(&format!("{{{{{key}}}}}"), value);
        rendered = rendered.replace(&format!("{{{{ {key} }}}}"), value);
    }
    if let Some(page) = vars.get("page").and_then(|value| value.parse::<i32>().ok()) {
        rendered = replace_page_placeholders(&rendered, page);
    }
    rendered
}

fn replace_page_placeholders(input: &str, page: i32) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('>') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let candidate = &after[..end];
        let valid = !candidate.trim().is_empty()
            && candidate
                .chars()
                .all(|ch| ch.is_ascii_digit() || ch == ',' || ch.is_ascii_whitespace())
            && candidate.chars().any(|ch| ch.is_ascii_digit());
        if valid {
            let pages: Vec<&str> = candidate.split(',').map(str::trim).collect();
            let picked = if page >= 1 && (page as usize) <= pages.len() {
                pages[page as usize - 1]
            } else {
                pages.last().copied().unwrap_or("")
            };
            out.push_str(picked);
        } else {
            out.push('<');
            out.push_str(candidate);
            out.push('>');
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

fn non_empty(value: String) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}
