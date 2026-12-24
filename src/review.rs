use std::collections::{BTreeMap, HashMap};

use serde_json::Value;
use url::Url;

use crate::compile::{CompiledSource, ReviewPlan};
use crate::dom::{Item, ParsedBody};
use crate::error::{Error, Result};
use crate::rule::{render_url_rule, RulePlan};
use crate::spec::{
    Book, Chapter, ReviewDetailPage, ReviewItem, ReviewPageLocals, ReviewRule, ReviewSummary,
};

impl CompiledSource {
    pub fn review_rule(&self) -> Option<&ReviewRule> {
        self.review.as_ref().map(|plan| &plan.rule)
    }

    /// Fetch and parse the configured `reviewSummaryUrl`.
    pub fn review_summary(&self, book: &Book, chapter: &Chapter) -> Result<Option<ReviewSummary>> {
        let Some(plan) = self.review.as_ref() else {
            return Ok(None);
        };
        let rule = &plan.rule;
        let configured = rule.enabled.unwrap_or(false)
            && plan.summary_list.is_some()
            && plan.summary_paragraph_index.is_some()
            && plan.summary_count.is_some()
            && rule
                .review_summary_url
                .as_deref()
                .map(str::trim)
                .is_some_and(|value| !value.is_empty());
        if !configured {
            return Ok(None);
        }
        let url = rule
            .review_summary_url
            .as_deref()
            .map(str::trim)
            .unwrap_or("");
        let locals = ReviewPageLocals::new("", "", "1");
        let (_, fetched) = self.review_fetch(url, book, chapter, &locals, &HashMap::new())?;
        let base = if self.source().load_with_base_url.unwrap_or(false) {
            self.base_url()?.to_string()
        } else {
            fetched.final_url.clone()
        };
        self.review_summary_from_body(&fetched.body, &base, book, chapter)
            .map(Some)
    }

    pub fn review_summary_from_body(
        &self,
        body: &str,
        base_url: &str,
        book: &Book,
        chapter: &Chapter,
    ) -> Result<ReviewSummary> {
        crate::cancel::check()?;
        let Some(plan) = self.review.as_ref() else {
            return Ok(ReviewSummary::default());
        };
        let mut warnings = Vec::new();
        if body.trim().is_empty() {
            return Ok(ReviewSummary {
                warnings,
                ..Default::default()
            });
        }
        let Some(list_rule) = plan.summary_list.as_ref() else {
            return Ok(ReviewSummary {
                warnings,
                ..Default::default()
            });
        };
        if plan.summary_paragraph_index.is_none() {
            return Ok(ReviewSummary {
                warnings,
                ..Default::default()
            });
        }
        let _runtime = self.review_runtime(book, chapter, &ReviewPageLocals::new("", "", "1"));
        let mut vars = self.review_vars(book, chapter, "", "", "1");
        let parsed = ParsedBody::parse(body);
        let root = body_root_item(&parsed);
        if let Err(error) = self.apply_puts(list_rule, &root, base_url, &mut vars) {
            if matches!(error, Error::Cancelled) {
                return Err(error);
            }
            warnings.push(format!("review summary list: {error}"));
            crate::event::warnings(
                &self.host,
                "review_summary",
                &self.source.book_source_url,
                &warnings,
            );
            return Ok(ReviewSummary {
                warnings,
                ..Default::default()
            });
        }
        crate::cancel::check()?;
        let items = match list_rule.select_list(&parsed, base_url, &vars) {
            Ok(items) => items,
            Err(error) => {
                if matches!(error, Error::Cancelled) {
                    return Err(error);
                }
                warnings.push(format!("review summary list: {error}"));
                crate::event::warnings(
                    &self.host,
                    "review_summary",
                    &self.source.book_source_url,
                    &warnings,
                );
                return Ok(ReviewSummary {
                    warnings,
                    ..Default::default()
                });
            }
        };
        crate::cancel::check()?;
        let mut counts = BTreeMap::new();
        let mut keys = BTreeMap::new();
        for (offset, item) in items.iter().enumerate() {
            crate::cancel::check()?;
            let fallback_index = (offset + 1) as i32;
            let index_raw = self.review_eval_value(
                &plan.summary_paragraph_index,
                item,
                base_url,
                &vars,
                "summary paragraph index",
                &mut warnings,
            )?;
            let paragraph_index = index_raw
                .as_deref()
                .and_then(parse_i32)
                .unwrap_or(fallback_index);
            let count = if let Some(_rule) = &plan.summary_count {
                self.review_eval_value(
                    &plan.summary_count,
                    item,
                    base_url,
                    &vars,
                    "summary count",
                    &mut warnings,
                )?
                .as_deref()
                .and_then(parse_i32)
                .unwrap_or(0)
            } else {
                0
            };
            if paragraph_index != 0 && count > 0 {
                let data = self.review_eval_value(
                    &plan.summary_paragraph_data,
                    item,
                    base_url,
                    &vars,
                    "summary paragraph data",
                    &mut warnings,
                )?;
                let key = data
                    .or(index_raw)
                    .unwrap_or_else(|| paragraph_index.to_string());
                counts.insert(paragraph_index, count);
                keys.insert(paragraph_index, key);
            }
        }
        crate::cancel::check()?;
        crate::event::warnings(
            &self.host,
            "review_summary",
            &self.source.book_source_url,
            &warnings,
        );
        Ok(ReviewSummary {
            counts,
            keys,
            warnings,
        })
    }

    pub fn review_detail(
        &self,
        book: &Book,
        chapter: &Chapter,
        para_index: &str,
        para_data: &str,
        page: &str,
    ) -> Result<ReviewDetailPage> {
        crate::cancel::check()?;
        let Some(plan) = self.review.as_ref() else {
            return Err(Error::MissingRule("ruleReview"));
        };
        let url = plan
            .rule
            .review_detail_url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or(Error::MissingRule("ruleReview.reviewDetailUrl"))?;
        let locals = ReviewPageLocals::new(para_index, para_data, page);
        let (_, fetched) = self.review_fetch(url, book, chapter, &locals, &HashMap::new())?;
        let base = if self.source().load_with_base_url.unwrap_or(false) {
            self.base_url()?.to_string()
        } else {
            fetched.final_url.clone()
        };
        self.review_detail_from_body(&fetched.body, &base, book, chapter, &locals)
    }

    pub fn review_detail_from_body(
        &self,
        body: &str,
        base_url: &str,
        book: &Book,
        chapter: &Chapter,
        locals: &ReviewPageLocals,
    ) -> Result<ReviewDetailPage> {
        let Some(plan) = self.review.as_ref() else {
            return Ok(ReviewDetailPage::default());
        };
        let mut warnings = Vec::new();
        if body.trim().is_empty() {
            return Ok(ReviewDetailPage {
                warnings,
                ..Default::default()
            });
        }
        let _runtime = self.review_runtime(book, chapter, locals);
        let mut vars = self.review_vars(
            book,
            chapter,
            &locals.para_index,
            &locals.para_data,
            &locals.page,
        );
        let parsed = ParsedBody::parse(body);
        let root = body_root_item(&parsed);
        let list_items = match plan.detail_list.as_ref() {
            Some(rule) => {
                if let Err(error) = self.apply_puts(rule, &root, base_url, &mut vars) {
                    if matches!(error, Error::Cancelled) {
                        return Err(error);
                    }
                    warnings.push(format!("review detail list: {error}"));
                    Vec::new()
                } else {
                    match rule.select_list(&parsed, base_url, &vars) {
                        Ok(items) => items,
                        Err(error) => {
                            if matches!(error, Error::Cancelled) {
                                return Err(error);
                            }
                            warnings.push(format!("review detail list: {error}"));
                            Vec::new()
                        }
                    }
                }
            }
            None => Vec::new(),
        };
        crate::cancel::check()?;
        let mut items = Vec::new();
        for item in &list_items {
            crate::cancel::check()?;
            if let Some(parsed_item) =
                self.review_parse_item(plan, item, base_url, &vars, false, &mut warnings)?
            {
                items.push(parsed_item);
            }
        }
        let raw_next = self.review_eval_value(
            &plan.detail_next_page,
            &root,
            base_url,
            &vars,
            "detail next page",
            &mut warnings,
        )?;
        let next_url = raw_next.and_then(|raw| {
            let raw = raw.trim();
            if raw.is_empty() {
                None
            } else if raw.contains("{{") || raw.contains('<') || raw.starts_with("@js:") {
                Some(raw.to_string())
            } else {
                let base = Url::parse(base_url)
                    .or_else(|_| Url::parse(&self.source().book_source_url))
                    .unwrap_or_else(|_| self.source_base.clone());
                Some(self.resolve_url_string(&base, raw))
            }
        });
        crate::cancel::check()?;
        crate::event::warnings(
            &self.host,
            "review_detail",
            &self.source.book_source_url,
            &warnings,
        );
        Ok(ReviewDetailPage {
            items,
            next_url,
            warnings,
        })
    }

    pub fn review_replies_from_body(
        &self,
        body: &str,
        base_url: &str,
        book: &Book,
        chapter: &Chapter,
        locals: &ReviewPageLocals,
    ) -> Result<Vec<ReviewItem>> {
        crate::cancel::check()?;
        let Some(plan) = self.review.as_ref() else {
            return Ok(Vec::new());
        };
        if body.trim().is_empty() {
            return Err(Error::InvalidRule {
                rule: "reviewReplyPage".to_string(),
                reason: "review reply body is empty".to_string(),
            });
        }
        let Some(list_rule) = plan.reply_list.as_ref() else {
            return Ok(Vec::new());
        };
        let _runtime = self.review_runtime(book, chapter, locals);
        let mut vars = self.review_vars(
            book,
            chapter,
            &locals.para_index,
            &locals.para_data,
            &locals.page,
        );
        let parsed = ParsedBody::parse(body);
        let root = body_root_item(&parsed);
        self.apply_puts(list_rule, &root, base_url, &mut vars)?;
        let list = list_rule.select_list(&parsed, base_url, &vars)?;
        let mut warnings = Vec::new();
        let mut replies = Vec::new();
        for item in &list {
            crate::cancel::check()?;
            if let Some(reply) =
                self.review_parse_item(plan, item, base_url, &vars, true, &mut warnings)?
            {
                replies.push(reply);
            }
        }
        if !list.is_empty() && replies.is_empty() {
            return Err(Error::InvalidRule {
                rule: "ruleReview.replyListRule".to_string(),
                reason: "review reply parsing produced no items".to_string(),
            });
        }
        crate::cancel::check()?;
        Ok(replies)
    }

    fn review_parse_item(
        &self,
        plan: &ReviewPlan,
        item: &Item<'_>,
        base_url: &str,
        vars: &HashMap<String, String>,
        is_reply: bool,
        warnings: &mut Vec<String>,
    ) -> Result<Option<ReviewItem>> {
        crate::cancel::check()?;
        let (id_rule, avatar_rule, name_rule, badge_rule, content_rule) = if is_reply {
            (
                &plan.reply_id,
                &plan.reply_avatar,
                &plan.reply_name,
                &plan.reply_badge,
                &plan.reply_content,
            )
        } else {
            (
                &plan.detail_id,
                &plan.detail_avatar,
                &plan.detail_name,
                &plan.detail_badge,
                &plan.detail_content,
            )
        };
        let id = self.review_eval_value(id_rule, item, base_url, vars, "review id", warnings)?;
        let avatar = self
            .review_eval_value(avatar_rule, item, base_url, vars, "review avatar", warnings)?
            .map(|raw| {
                let base = Url::parse(base_url).unwrap_or_else(|_| self.source_base.clone());
                self.resolve_url_string(&base, &raw)
            });
        let name =
            self.review_eval_value(name_rule, item, base_url, vars, "review name", warnings)?;
        let badges = self.review_eval_badges(badge_rule, item, base_url, vars, warnings)?;
        let raw_content = self.review_eval_value(
            content_rule,
            item,
            base_url,
            vars,
            "review content",
            warnings,
        )?;
        let protocol = parse_content_protocol(raw_content.as_deref(), base_url);
        let content = match &protocol {
            Some(protocol) => protocol.text.clone(),
            None => raw_content.clone(),
        };
        let replies = if !is_reply
            && plan
                .rule
                .review_quote_url
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
        {
            if let Some(reply_list) = plan.reply_list.as_ref() {
                let reply_body = item_to_body(item);
                match reply_list.select_list(&reply_body, base_url, vars) {
                    Ok(reply_items) => {
                        let mut replies = Vec::new();
                        for reply_item in &reply_items {
                            crate::cancel::check()?;
                            if let Some(reply) = self.review_parse_item(
                                plan, reply_item, base_url, vars, true, warnings,
                            )? {
                                replies.push(reply);
                            }
                        }
                        replies
                    }
                    Err(error) => {
                        if matches!(error, Error::Cancelled) {
                            return Err(error);
                        }
                        warnings.push(format!("review reply list: {error}"));
                        Vec::new()
                    }
                }
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        let protocol_image = protocol.as_ref().and_then(|value| value.image_url.clone());
        let protocol_audio = protocol.as_ref().and_then(|value| value.audio_url.clone());
        if name.as_deref().map(str::trim).unwrap_or("").is_empty()
            && content.as_deref().map(str::trim).unwrap_or("").is_empty()
            && protocol_image.is_none()
            && protocol_audio.is_none()
        {
            return Ok(None);
        }
        Ok(Some(ReviewItem {
            id,
            avatar,
            name,
            reply_to_name: protocol
                .as_ref()
                .and_then(|value| value.reply_to_name.clone()),
            badges,
            content,
            image_url: protocol_image,
            audio_url: protocol_audio,
            time: protocol.as_ref().and_then(|value| value.time.clone()),
            like_count: protocol.as_ref().and_then(|value| value.like_count),
            reply_count: if is_reply {
                None
            } else {
                protocol.as_ref().and_then(|value| value.reply_count)
            },
            replies,
            reply_to_id: if is_reply {
                protocol
                    .as_ref()
                    .and_then(|value| value.reply_to_id.clone())
            } else {
                None
            },
        }))
    }

    fn review_eval_value(
        &self,
        rule: &Option<RulePlan>,
        item: &Item<'_>,
        base_url: &str,
        vars: &HashMap<String, String>,
        label: &str,
        warnings: &mut Vec<String>,
    ) -> Result<Option<String>> {
        let Some(rule) = rule.as_ref() else {
            return Ok(None);
        };
        let mut local_vars = vars.clone();
        if let Err(error) = self.apply_puts(rule, item, base_url, &mut local_vars) {
            if matches!(error, Error::Cancelled) {
                return Err(error);
            }
            warnings.push(format!("{label}: {error}"));
            return Ok(None);
        }
        match rule.eval_string(item, base_url, &local_vars) {
            Ok(value) => Ok(value
                .map(|text| text.trim().to_string())
                .filter(|text| !text.is_empty())),
            Err(error) => {
                if matches!(error, Error::Cancelled) {
                    return Err(error);
                }
                warnings.push(format!("{label}: {error}"));
                Ok(None)
            }
        }
    }

    fn review_eval_badges(
        &self,
        rule: &Option<RulePlan>,
        item: &Item<'_>,
        base_url: &str,
        vars: &HashMap<String, String>,
        warnings: &mut Vec<String>,
    ) -> Result<Vec<String>> {
        let Some(raw) =
            self.review_eval_value(rule, item, base_url, vars, "review badges", warnings)?
        else {
            return Ok(Vec::new());
        };
        Ok(split_badge_values(&raw))
    }

    fn review_vars(
        &self,
        book: &Book,
        chapter: &Chapter,
        para_index: &str,
        para_data: &str,
        page: &str,
    ) -> HashMap<String, String> {
        let mut vars = self.operation_vars(None, 1, Some(book), Some(chapter));
        vars.insert("paraIndex".to_string(), para_index.to_string());
        vars.insert("paraData".to_string(), para_data.to_string());
        vars.insert("page".to_string(), page.to_string());
        vars
    }

    fn review_runtime(
        &self,
        book: &Book,
        chapter: &Chapter,
        locals: &ReviewPageLocals,
    ) -> crate::js::RuntimeGuard {
        crate::js::RuntimeState {
            http: self.http.clone(),
            host: self.host.clone(),
            source: self.source().clone(),
            variables: self.variables.clone(),
            cache: self.cache.clone(),
            key: None,
            page: parse_i32(&locals.page).unwrap_or(1),
            book: Some(book.clone()),
            chapter: Some(chapter.clone()),
            rss_article: None,
            cancel: self.cancel.clone(),
            js: self.js.clone(),
        }
        .enter()
    }

    fn review_fetch(
        &self,
        url_template: &str,
        book: &Book,
        chapter: &Chapter,
        locals: &ReviewPageLocals,
        extra_vars: &HashMap<String, String>,
    ) -> Result<(String, crate::http::Fetched)> {
        let _runtime = self.review_runtime(book, chapter, locals);
        let mut vars = self.review_vars(
            book,
            chapter,
            &locals.para_index,
            &locals.para_data,
            &locals.page,
        );
        vars.extend(extra_vars.clone());
        let rendered = render_url_rule(url_template, self.source().book_source_url.trim(), &vars)?;
        let base = self.base_url()?;
        let target = self.resolve_url_string(&base, &rendered);
        let fetched = self.fetch_url(&target, &base, &vars)?;
        Ok((target, fetched))
    }
}

fn body_root_item(body: &ParsedBody) -> Item<'_> {
    match body {
        ParsedBody::Html(doc) => Item::Element(doc.root_element()),
        ParsedBody::Json(value) => Item::Json(value),
        ParsedBody::Text(text) => Item::Text(std::borrow::Cow::Borrowed(text.as_str())),
    }
}

fn item_to_body(item: &Item<'_>) -> ParsedBody {
    match item {
        Item::Element(element) => ParsedBody::parse(&crate::dom::outer_html(element)),
        Item::Json(value) => ParsedBody::Json((*value).clone()),
        Item::OwnedJson(value) => ParsedBody::Json(value.clone()),
        Item::Markup(markup) | Item::Text(markup) => ParsedBody::parse(markup),
    }
}

fn parse_i32(value: &str) -> Option<i32> {
    let value = value.trim();
    value
        .parse::<i32>()
        .ok()
        .or_else(|| value.parse::<f64>().ok().map(|value| value as i32))
}

fn split_badge_values(raw: &str) -> Vec<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Vec::new();
    }
    if raw.starts_with("data:") {
        return vec![raw.to_string()];
    }
    if raw.starts_with('[') && raw.ends_with(']') {
        if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw) {
            let values: Vec<String> = items
                .into_iter()
                .filter_map(|item| item.as_str().map(str::trim).map(str::to_string))
                .filter(|item| !item.is_empty())
                .collect();
            if !values.is_empty() {
                return values;
            }
        }
    }
    let separator = if raw.contains('\n') {
        '\n'
    } else if raw.contains('|') {
        '|'
    } else if raw.contains(',')
        && (!raw.contains("://") || raw.contains(",http://") || raw.contains(",https://"))
    {
        ','
    } else {
        return vec![raw.to_string()];
    };
    raw.split(separator)
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .collect()
}

#[derive(Default)]
struct ContentProtocol {
    text: Option<String>,
    reply_to_name: Option<String>,
    reply_to_id: Option<String>,
    image_url: Option<String>,
    audio_url: Option<String>,
    time: Option<String>,
    like_count: Option<i32>,
    reply_count: Option<i32>,
}

fn parse_content_protocol(raw: Option<&str>, base_url: &str) -> Option<ContentProtocol> {
    let value = raw?.trim();
    if !value.starts_with('{') || !value.ends_with('}') {
        return None;
    }
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(value) else {
        return None;
    };
    let string_value = |key: &str| -> Option<String> {
        map.get(key).and_then(|value| match value {
            Value::String(text) => {
                let text = text.trim();
                (!text.is_empty()).then(|| text.to_string())
            }
            Value::Number(number) => Some(number.to_string()),
            Value::Bool(flag) => Some(flag.to_string()),
            _ => None,
        })
    };
    let parse_number = |key: &str| -> Option<i32> {
        map.get(key).and_then(|value| match value {
            Value::Number(number) => number.as_i64().map(|value| value as i32),
            Value::String(text) => parse_i32(text),
            _ => None,
        })
    };
    let base = Url::parse(base_url).ok();
    let resolve = |key: &str| -> Option<String> {
        let value = string_value(key)?;
        if value.starts_with("data:") || Url::parse(&value).is_ok() {
            return Some(value);
        }
        base.as_ref()
            .and_then(|base| base.join(&value).ok())
            .map(|url| url.to_string())
            .or(Some(value))
    };
    let protocol = ContentProtocol {
        text: string_value("text"),
        reply_to_name: string_value("replyToName"),
        reply_to_id: string_value("replyToId"),
        image_url: resolve("img"),
        audio_url: resolve("audio"),
        time: string_value("time"),
        like_count: parse_number("likeCount"),
        reply_count: parse_number("replyCount"),
    };
    if protocol.text.is_none()
        && protocol.reply_to_name.is_none()
        && protocol.reply_to_id.is_none()
        && protocol.image_url.is_none()
        && protocol.audio_url.is_none()
        && protocol.time.is_none()
        && protocol.like_count.is_none()
        && protocol.reply_count.is_none()
    {
        return None;
    }
    Some(protocol)
}
