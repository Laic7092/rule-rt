use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use url::Url;

use crate::compile::{compile_source, CompiledSource, ContentPlan};
use crate::dom::{Item, ParsedBody};
use crate::error::{Error, Result};
use crate::host::BrowserRequest;
use crate::host::HostBridge;
use crate::http::{Fetched, FetchedBytes, HttpSession, RequestOptions};
use crate::js::{JsConfig, JsInput};
use crate::pipeline::{body_root_item, extract_media_resources};
use crate::request::{base_origin_string, encode_form_body_for_charset, encode_url_query, UrlSpec};
use crate::rule::{render_url_rule, RulePlan};
use crate::spec::{
    Book, BookSource, Chapter, ContentOutcome, ExploreEntry, MediaKind, MediaResource, SearchBook,
    TocOutcome,
};

const DEFAULT_MAX_TOC_PAGES: usize = 40;
const DEFAULT_MAX_CONTENT_PAGES: usize = 10;
const DEFAULT_THREAD_COUNT: usize = 32;
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;

struct ParsedTocPage {
    chapters: Vec<Chapter>,
    body: ParsedBody,
    field_base: Url,
    warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub timeout: Duration,
    pub proxy: Option<String>,
    pub host: HostBridge,
    /// Maximum TOC pages fetched before reporting truncation.
    pub max_toc_pages: usize,
    /// Maximum content pages fetched before reporting truncation.
    pub max_content_pages: usize,
    /// Worker count for bounded concurrent operations such as multi-URL TOC pages.
    pub thread_count: usize,
    /// Maximum decoded response body size; `None` disables the limit.
    pub max_response_bytes: Option<usize>,
    /// Resource limits for the embedded JavaScript runtime.
    pub js: JsConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(15),
            proxy: None,
            host: HostBridge::default(),
            max_toc_pages: DEFAULT_MAX_TOC_PAGES,
            max_content_pages: DEFAULT_MAX_CONTENT_PAGES,
            thread_count: DEFAULT_THREAD_COUNT,
            max_response_bytes: Some(DEFAULT_MAX_RESPONSE_BYTES),
            js: JsConfig::default(),
        }
    }
}

impl Config {
    pub fn with_host(mut self, host: HostBridge) -> Self {
        self.host = host;
        self
    }

    pub fn with_page_caps(mut self, max_toc_pages: usize, max_content_pages: usize) -> Self {
        self.max_toc_pages = max_toc_pages.max(1);
        self.max_content_pages = max_content_pages.max(1);
        self
    }

    pub fn with_thread_count(mut self, thread_count: usize) -> Self {
        self.thread_count = thread_count.max(1);
        self
    }

    /// Override the maximum accepted decoded HTTP response body size.
    pub fn with_max_response_bytes(mut self, max_response_bytes: usize) -> Self {
        self.max_response_bytes = Some(max_response_bytes);
        self
    }

    /// Disable the HTTP response body size limit.
    pub fn without_max_response_bytes(mut self) -> Self {
        self.max_response_bytes = None;
        self
    }

    pub fn with_js_config(mut self, js: JsConfig) -> Self {
        self.js = js;
        self
    }

    pub fn with_transport(
        mut self,
        transport: std::sync::Arc<dyn crate::host::HttpTransport>,
    ) -> Self {
        self.host = self.host.with_transport(transport);
        self
    }

    pub fn with_browser(
        mut self,
        browser: std::sync::Arc<dyn crate::host::BrowserCapability>,
    ) -> Self {
        self.host = self.host.with_browser(browser);
        self
    }

    pub fn with_variable_store(
        mut self,
        store: std::sync::Arc<dyn crate::store::VariableStore>,
    ) -> Self {
        self.host = self.host.with_variable_store(store);
        self
    }

    pub fn with_cache_store(mut self, store: std::sync::Arc<dyn crate::store::CacheStore>) -> Self {
        self.host = self.host.with_cache_store(store);
        self
    }

    pub fn with_cookie_store(
        mut self,
        store: std::sync::Arc<dyn crate::store::CookieStore>,
    ) -> Self {
        self.host = self.host.with_cookie_store(store);
        self
    }

    pub fn with_event_sink(mut self, sink: std::sync::Arc<dyn crate::event::EventSink>) -> Self {
        self.host = self.host.with_event_sink(sink);
        self
    }
}

fn first_source_value(raw: &str, label: &str) -> Result<serde_json::Value> {
    let value: serde_json::Value = serde_json::from_str(raw)?;
    match value {
        serde_json::Value::Array(mut items) => {
            items.drain(..).next().ok_or_else(|| Error::InvalidRule {
                rule: label.to_string(),
                reason: format!("the JSON array contains no {label}"),
            })
        }
        other => Ok(other),
    }
}

pub struct Engine {
    config: Config,
}

impl Engine {
    pub fn new(config: Config) -> Result<Self> {
        Ok(Self { config })
    }

    pub fn compile_json(&self, raw: &str) -> Result<CompiledSource> {
        self.compile_source(raw)
    }

    /// Compile either a native JavaScript source (`defineSource({...})` or
    /// `export default {...}`) or a legacy Legado book-source JSON document.
    pub fn compile_source(&self, raw: &str) -> Result<CompiledSource> {
        if crate::native_js::is_native_js_text(raw) {
            let source = crate::spec::BookSource {
                native_js: Some(raw.to_string()),
                ..Default::default()
            };
            return self.compile(source);
        }
        let source = serde_json::from_value(first_source_value(raw, "book source")?)?;
        self.compile(source)
    }

    pub fn compile(&self, source: crate::spec::BookSource) -> Result<CompiledSource> {
        compile_source(
            source,
            self.config.timeout,
            self.config.proxy.as_deref(),
            self.config.host.clone(),
            self.config.max_toc_pages,
            self.config.max_content_pages,
            self.config.thread_count,
            self.config.max_response_bytes,
            self.config.js.clone(),
        )
    }

    pub fn compile_rss_json(&self, raw: &str) -> Result<crate::compile::CompiledRssSource> {
        let source = serde_json::from_value(first_source_value(raw, "RSS source")?)?;
        self.compile_rss(source)
    }

    pub fn compile_rss(
        &self,
        source: crate::spec::RssSource,
    ) -> Result<crate::compile::CompiledRssSource> {
        crate::compile::compile_rss_source(
            source,
            self.config.timeout,
            self.config.proxy.as_deref(),
            self.config.host.clone(),
            self.config.max_content_pages,
            self.config.thread_count,
            self.config.max_response_bytes,
            self.config.js.clone(),
        )
    }

    /// Parse an import payload (share link, base64, gzip or bare JSON) into
    /// book sources, RSS sources and replace rules without touching storage.
    /// Remote URLs are rejected here; the host fetches them and calls
    /// [`crate::decode_bytes`] / [`crate::split_sources`] instead.
    pub fn import_text(&self, text: &str) -> Result<crate::import::Imported> {
        crate::import::import_text(text)
    }

    /// Convert a legacy Legado book-source JSON object (or single-element
    /// array) into a native JavaScript source string.
    pub fn convert_book_source(&self, raw: &str) -> Result<String> {
        if crate::native_js::is_native_js_text(raw) {
            return Ok(raw.to_string());
        }
        let value: serde_json::Value = serde_json::from_str(raw)?;
        crate::convert::legacy_book_source_to_native_js(&value)
    }

    /// Evaluate Legado replace/purification rules against text.
    pub fn replace_text(
        &self,
        text: &str,
        rules: &[crate::replace::ReplaceRule],
        context: &crate::replace::ReplaceContext,
        target: crate::replace::ReplaceTarget,
    ) -> crate::replace::ReplaceOutcome {
        crate::replace::apply(text, rules, context, target)
    }
}

impl CompiledSource {
    pub(crate) fn runtime(
        &self,
        key: Option<&str>,
        page: i32,
        book: Option<&Book>,
        chapter: Option<&Chapter>,
    ) -> crate::js::RuntimeGuard {
        self.runtime_arcs(
            key,
            page,
            book.map(|book| Arc::new(book.clone())),
            chapter.map(|chapter| Arc::new(chapter.clone())),
        )
    }

    fn runtime_arcs(
        &self,
        key: Option<&str>,
        page: i32,
        book: Option<Arc<Book>>,
        chapter: Option<Arc<Chapter>>,
    ) -> crate::js::RuntimeGuard {
        self.runtime_state(self.source.clone(), key, page, book, chapter, None)
            .enter()
    }

    pub(crate) fn operation_vars(
        &self,
        key: Option<&str>,
        page: i32,
        book: Option<&Book>,
        chapter: Option<&Chapter>,
    ) -> HashMap<String, String> {
        build_operation_vars(&self.source, &self.variables, key, page, book, chapter)
    }

    pub(crate) fn apply_puts(
        &self,
        rule: &RulePlan,
        item: &Item<'_>,
        base_url: &str,
        vars: &mut HashMap<String, String>,
    ) -> Result<()> {
        apply_puts(rule, item, base_url, vars)
    }

    pub(crate) fn fetch_url(
        &self,
        raw_url: &str,
        base: &Url,
        vars: &HashMap<String, String>,
    ) -> Result<Fetched> {
        self.fetch_url_with_source_regex(raw_url, base, vars, None)
    }

    pub(crate) fn fetch_url_with_source_regex(
        &self,
        raw_url: &str,
        base: &Url,
        vars: &HashMap<String, String>,
        source_regex: Option<&str>,
    ) -> Result<Fetched> {
        let spec = UrlSpec::parse(raw_url.trim());
        let extra_headers = HashMap::new();
        fetch_url_with_context(
            &self.http,
            &self.host,
            &self.source,
            base,
            FetchInput {
                spec: &spec,
                extra_headers: &extra_headers,
                default_method: None,
                default_body: None,
                source_regex,
            },
            vars,
        )
    }

    pub fn explore_entries(&self) -> Result<Vec<ExploreEntry>> {
        let _runtime = self.runtime(None, 1, None, None);
        crate::cancel::check()?;
        let raw = self
            .source
            .explore_url
            .as_deref()
            .map(str::trim)
            .unwrap_or("");
        if raw.is_empty() {
            return Ok(Vec::new());
        }
        let text = if let Some(script) = crate::rule::extract_js_script(raw) {
            crate::js::eval_js(
                &script,
                &JsInput::Text(String::new()),
                self.source.book_source_url.trim(),
                &HashMap::new(),
            )?
        } else {
            raw.to_string()
        };
        let text = text.trim();
        if text.is_empty() {
            return Ok(Vec::new());
        }
        if text.starts_with('[') {
            let value = crate::json_lenient::parse_lenient_json(text)?;
            return serde_json::from_value(value).map_err(Error::from);
        }
        let mut entries = Vec::new();
        for chunk in text.split("&&") {
            for line in chunk.lines() {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                let mut parts = line.split("::");
                let title = parts.next().unwrap_or("").trim().to_string();
                let url = parts
                    .next()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_string);
                if title.is_empty() {
                    continue;
                }
                entries.push(ExploreEntry {
                    title,
                    url,
                    ..Default::default()
                });
            }
        }
        Ok(entries)
    }

    pub fn explore(&self, entry: &ExploreEntry, page: i32) -> Result<Vec<SearchBook>> {
        let _runtime = self.runtime(None, page, None, None);
        crate::cancel::check()?;
        if self.source.native_js.is_some() {
            let vars = self.operation_vars(None, page, None, None);
            let category = entry
                .url
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or(entry.title.as_str());
            let raw = crate::native_js::run(
                &self.source,
                "explore",
                &[serde_json::json!(page), serde_json::json!(category)],
                &vars,
            )?;
            crate::event::progress(
                &self.host,
                "explore",
                &self.source.book_source_url,
                Some(page),
            );
            return crate::native_js::parse_search_books(&raw);
        }
        let plan = self
            .explore
            .as_ref()
            .ok_or(Error::MissingRule("ruleExplore"))?;
        let template = entry
            .url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| Error::InvalidRule {
                rule: entry.title.clone(),
                reason: "explore entry has no URL".to_string(),
            })?;
        let mut vars = self.operation_vars(None, page, None, None);
        let rendered = render_url_rule(template, self.source.book_source_url.trim(), &vars)?;
        let fetched = self.fetch_url(&rendered, &self.source_base, &vars)?;
        crate::event::progress(
            &self.host,
            "explore",
            &self.source.book_source_url,
            Some(page),
        );
        let body = ParsedBody::parse_shared(&fetched.body);
        let field_base = self.field_base(&fetched.final_url);
        self.parse_books(plan, &body, &field_base, &mut vars)
    }

    pub fn search(&self, key: &str, page: i32) -> Result<Vec<SearchBook>> {
        let _runtime = self.runtime(Some(key), page, None, None);
        crate::cancel::check()?;
        if self.source.native_js.is_some() {
            let vars = self.operation_vars(Some(key), page, None, None);
            let raw = crate::native_js::run(
                &self.source,
                "search",
                &[serde_json::json!(key), serde_json::json!(page)],
                &vars,
            )?;
            crate::event::progress(
                &self.host,
                "search",
                &self.source.book_source_url,
                Some(page),
            );
            return crate::native_js::parse_search_books(&raw);
        }
        let plan = self
            .search
            .as_ref()
            .ok_or(Error::MissingRule("ruleSearch"))?;
        let template = plan
            .url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or(Error::MissingRule("searchUrl"))?;

        let mut vars = self.operation_vars(Some(key), page, None, None);

        let rendered = render_url_rule(template, self.source.book_source_url.trim(), &vars)?;
        let fetched = self.fetch_url(&rendered, &self.source_base, &vars)?;
        crate::event::progress(
            &self.host,
            "search",
            &self.source.book_source_url,
            Some(page),
        );
        let body = ParsedBody::parse_shared(&fetched.body);
        let field_base = self.field_base(&fetched.final_url);
        self.parse_books(plan, &body, &field_base, &mut vars)
    }

    pub fn info(&self, book_url: &str) -> Result<Book> {
        let _runtime = self.runtime(None, 1, None, None);
        crate::cancel::check()?;
        if self.source.native_js.is_some() {
            let mut vars = self.operation_vars(None, 1, None, None);
            vars.insert("bookUrl".to_string(), book_url.to_string());
            vars.insert("url".to_string(), book_url.to_string());
            let raw =
                crate::native_js::run(&self.source, "info", &[serde_json::json!(book_url)], &vars)?;
            crate::event::progress(&self.host, "info", &self.source.book_source_url, Some(1));
            return crate::native_js::parse_book(book_url, &raw);
        }
        let book_spec = UrlSpec::parse(book_url.trim());
        let target = self.resolve_url_string(&self.source_base, &book_spec.url);
        if target.is_empty() {
            return Err(Error::Url("empty bookUrl".to_string()));
        }
        let mut vars = self.operation_vars(None, 1, None, None);
        let fetched = self.fetch_url(book_url, &self.source_base, &vars)?;
        crate::event::progress(&self.host, "info", &self.source.book_source_url, Some(1));
        let body = ParsedBody::parse_shared(&fetched.body);
        let field_base = self.field_base(&fetched.final_url);

        let Some(plan) = self.info.as_ref() else {
            return Ok(Book {
                book_url: target.clone(),
                toc_url: target,
                ..Default::default()
            });
        };

        if let Some(init_plan) = plan.init.as_ref() {
            let root_item = body_root_item(&body);
            self.apply_puts(init_plan, &root_item, field_base.as_str(), &mut vars)?;
            let computed = if let Some(groups) =
                init_plan.eval_regex_groups(&root_item, field_base.as_str(), &vars)?
            {
                let value = serde_json::Value::Array(
                    groups.into_iter().map(serde_json::Value::String).collect(),
                );
                Some(ParsedBody::parse_shared(&value.to_string()))
            } else {
                init_plan
                    .eval_string(&root_item, field_base.as_str(), &vars)?
                    .map(|text| ParsedBody::parse_shared(&text))
            };
            let init_body = computed;
            return self.info_from_body(
                plan,
                init_body.as_ref().unwrap_or(&body),
                &target,
                &field_base,
                &mut vars,
            );
        }

        self.info_from_body(plan, &body, &target, &field_base, &mut vars)
    }

    fn info_from_body(
        &self,
        plan: &crate::compile::InfoPlan,
        body: &ParsedBody,
        target: &str,
        field_base: &url::Url,
        vars: &mut HashMap<String, String>,
    ) -> Result<Book> {
        let name = self.eval_on_body(&plan.name, body, field_base, vars)?;
        let author = self.eval_on_body(&plan.author, body, field_base, vars)?;
        let intro = self.eval_on_body(&plan.intro, body, field_base, vars)?;
        let kind = self.eval_on_body(&plan.kind, body, field_base, vars)?;
        let last_chapter = self.eval_on_body(&plan.last_chapter, body, field_base, vars)?;
        let update_time = self.eval_on_body(&plan.update_time, body, field_base, vars)?;
        let cover_raw = self
            .eval_on_body(&plan.cover_url, body, field_base, vars)?
            .unwrap_or_default();
        let word_count = self.eval_on_body(&plan.word_count, body, field_base, vars)?;
        let toc_raw = self
            .eval_on_body_first(&plan.toc_url, body, field_base, vars)?
            .unwrap_or_default();
        let download_raw = self
            .eval_on_body(&plan.download_urls, body, field_base, vars)?
            .unwrap_or_default();

        let toc_url = if toc_raw.trim().is_empty() {
            target.to_string()
        } else {
            self.resolve_url_string(field_base, &toc_raw)
        };

        Ok(Book {
            name: name.unwrap_or_default(),
            author: author.unwrap_or_default(),
            book_url: target.to_string(),
            toc_url,
            intro: intro.unwrap_or_default(),
            kind: kind.unwrap_or_default(),
            last_chapter: last_chapter.unwrap_or_default(),
            update_time: update_time.unwrap_or_default(),
            cover_url: {
                let resolved = self.resolve_url_string(field_base, &cover_raw);
                self.decode_cover_url(&resolved)?
            },
            word_count: word_count.unwrap_or_default(),
            download_urls: self.resolve_download_urls(field_base, &download_raw),
        })
    }

    pub fn toc(&self, book: &Book) -> Result<Vec<Chapter>> {
        Ok(self.toc_outcome(book)?.chapters)
    }

    pub fn toc_outcome(&self, book: &Book) -> Result<TocOutcome> {
        let book_arc = Arc::new(book.clone());
        let _runtime = self.runtime_arcs(None, 1, Some(Arc::clone(&book_arc)), None);
        if self.source.native_js.is_some() && self.source.source_type() != 3 {
            let start = if book.toc_url.trim().is_empty() {
                book.book_url.trim()
            } else {
                book.toc_url.trim()
            };
            let vars = self.operation_vars(None, 1, Some(book), None);
            let raw =
                crate::native_js::run(&self.source, "toc", &[serde_json::json!(start)], &vars)?;
            let chapters = crate::native_js::parse_chapters(&raw)?;
            if chapters.is_empty() {
                return Err(Error::MissingRule("ruleToc.chapterList"));
            }
            crate::event::progress(&self.host, "toc", &self.source.book_source_url, Some(1));
            return Ok(TocOutcome {
                chapters,
                truncated: false,
                warnings: Vec::new(),
            });
        }
        if self.source.source_type() == 3
            && self
                .toc
                .as_ref()
                .and_then(|plan| (!plan.list.raw.trim().is_empty()).then_some(()))
                .is_none()
        {
            return Ok(TocOutcome {
                chapters: Vec::new(),
                truncated: false,
                warnings: vec!["file source has no chapter list".to_string()],
            });
        }
        let plan = self.toc.as_ref().ok_or(Error::MissingRule("ruleToc"))?;
        if plan.list.raw.trim().is_empty() {
            return Err(Error::MissingRule("ruleToc.chapterList"));
        }
        if let Some(init) = self
            .source
            .rule_toc
            .as_ref()
            .and_then(|rule| rule.init.as_deref())
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let _ = init;
        }
        let start = if book.toc_url.trim().is_empty() {
            &book.book_url
        } else {
            &book.toc_url
        };
        let mut current_url = self.resolve_url_string(&self.source_base, start);
        let mut chapters = Vec::new();
        let mut visited = std::collections::HashSet::new();
        let mut truncated = false;
        let mut warnings = Vec::new();
        let mut vars = self.operation_vars(None, 1, Some(book), None);

        let max_toc_pages = self.max_toc_pages.max(1);
        let mut pages_fetched = 0usize;
        loop {
            crate::cancel::check()?;
            if pages_fetched >= max_toc_pages {
                break;
            }
            if current_url.is_empty() || !visited.insert(current_url.clone()) {
                break;
            }
            let fetched = self.fetch_url(&current_url, &self.source_base, &vars)?;
            warnings.extend(fetched.warnings.clone());
            pages_fetched += 1;
            crate::event::progress(
                &self.host,
                "toc",
                &self.source.book_source_url,
                Some(pages_fetched as i32),
            );
            let parsed = self.parse_toc_page(plan, &fetched, &mut vars)?;
            warnings.extend(parsed.warnings);
            chapters.extend(parsed.chapters);

            let raw_next = self.eval_on_body_list(
                &plan.next_toc_url,
                &parsed.body,
                &parsed.field_base,
                &mut vars,
            )?;
            let mut next_urls = Vec::new();
            for raw in raw_next {
                let resolved = self.resolve_url_string(&parsed.field_base, &raw);
                if resolved.is_empty()
                    || resolved == current_url
                    || resolved == fetched.final_url
                    || visited.contains(&resolved)
                    || next_urls.iter().any(|existing| existing == &resolved)
                {
                    continue;
                }
                next_urls.push(resolved);
            }
            if next_urls.is_empty() {
                break;
            }
            if next_urls.len() == 1 {
                let next_url = next_urls.remove(0);
                if pages_fetched >= max_toc_pages {
                    truncated = true;
                    warnings.push(format!(
                        "toc stopped after {max_toc_pages} pages; nextUrl={next_url}"
                    ));
                    break;
                }
                current_url = next_url;
                continue;
            }

            // Multiple next-page URLs: fetch them concurrently like upstream
            // BookChapterList's mapAsync branch. We do not follow nextTocUrl
            // from these pages to match upstream semantics.
            let remaining = max_toc_pages.saturating_sub(pages_fetched);
            if remaining == 0 {
                truncated = true;
                warnings.push(format!(
                    "toc stopped after {max_toc_pages} pages; nextUrl={}",
                    next_urls[0]
                ));
                break;
            }
            let total = next_urls.len();
            let take = remaining.min(total);
            if take < total {
                truncated = true;
                warnings.push(format!(
                    "toc stopped after {max_toc_pages} pages; nextUrl={}",
                    next_urls[take]
                ));
            }
            let jobs: Vec<(usize, String)> = next_urls
                .into_iter()
                .take(take)
                .enumerate()
                .map(|(index, url)| (pages_fetched + index + 1, url))
                .collect();
            let results = self.fetch_toc_pages_concurrently(plan, book, jobs, &vars)?;
            for (page_warnings, page_chapters) in results {
                warnings.extend(page_warnings);
                chapters.extend(page_chapters);
            }
            break;
        }

        if plan.reverse {
            chapters.reverse();
        }
        for (index, chapter) in chapters.iter_mut().enumerate() {
            chapter.index = index as i32;
        }

        if let Some(format_js) = self
            .source
            .rule_toc
            .as_ref()
            .and_then(|rule| rule.format_js.as_deref())
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            for (index, chapter) in chapters.iter_mut().enumerate() {
                crate::cancel::check()?;
                let current = Arc::new(chapter.clone());
                let _chapter_runtime = self.runtime_arcs(
                    None,
                    1,
                    Some(Arc::clone(&book_arc)),
                    Some(Arc::clone(&current)),
                );
                let vars = self.operation_vars(None, 1, Some(book), Some(current.as_ref()));
                let bindings = [
                    ("gInt", serde_json::json!(0)),
                    ("index", serde_json::json!(index + 1)),
                    ("title", serde_json::json!(current.title)),
                ];
                match crate::js::eval_js_with_bindings(
                    format_js,
                    &JsInput::Text(current.title.clone()),
                    &self.source.book_source_url,
                    &vars,
                    &bindings,
                ) {
                    Ok(output) if !output.is_empty() => {
                        chapter.title = output;
                    }
                    Ok(_) => {}
                    Err(error) => {
                        if matches!(error, Error::Cancelled) {
                            return Err(error);
                        }
                        warnings.push(format!("toc.formatJs index={}: {error}", index + 1));
                    }
                }
            }
        }

        crate::event::warnings(&self.host, "toc", &self.source.book_source_url, &warnings);
        Ok(TocOutcome {
            chapters,
            truncated,
            warnings,
        })
    }

    fn parse_toc_page(
        &self,
        plan: &crate::compile::TocPlan,
        fetched: &Fetched,
        vars: &mut HashMap<String, String>,
    ) -> Result<ParsedTocPage> {
        let mut body = ParsedBody::parse_shared(&fetched.body);
        let field_base = self.field_base(&fetched.final_url);
        let mut warnings = Vec::new();
        if let Some(init_plan) = plan.init.as_ref() {
            let computed = {
                let root_item = body_root_item(&body);
                self.apply_puts(init_plan, &root_item, field_base.as_str(), vars)?;
                if let Some(groups) =
                    init_plan.eval_regex_groups(&root_item, field_base.as_str(), vars)?
                {
                    let value = serde_json::Value::Array(
                        groups.into_iter().map(serde_json::Value::String).collect(),
                    );
                    Some(value.to_string())
                } else {
                    init_plan.eval_string(&root_item, field_base.as_str(), vars)?
                }
            };
            if let Some(output) = computed.filter(|output| !output.trim().is_empty()) {
                body = ParsedBody::parse_shared(&output);
            }
        }
        if let Some(pre_plan) = plan.pre_update_js.as_ref() {
            let root_item = body_root_item(&body);
            self.apply_puts(pre_plan, &root_item, field_base.as_str(), vars)?;
            if let Err(error) = pre_plan.eval_string(&root_item, field_base.as_str(), vars) {
                if matches!(error, Error::Cancelled) {
                    return Err(error);
                }
                warnings.push(format!("preUpdateJs: {error}"));
            }
        }

        let toc_root = body_root_item(&body);
        self.apply_puts(&plan.list, &toc_root, field_base.as_str(), vars)?;
        let items = plan.list.select_list(&body, field_base.as_str(), vars)?;
        let mut chapters = Vec::with_capacity(items.len());
        for item in &items {
            crate::cancel::check()?;
            let title = self
                .eval_field(&plan.chapter_name, item, &field_base, vars)?
                .unwrap_or_default();
            let raw_url = self
                .eval_field(&plan.chapter_url, item, &field_base, vars)?
                .unwrap_or_default();
            let update_time = self
                .eval_field(&plan.update_time, item, &field_base, vars)?
                .unwrap_or_default();
            let is_volume = self
                .eval_field(&plan.is_volume, item, &field_base, vars)?
                .is_some_and(|value| truthy(&value));
            let chapter_url = if is_volume && (raw_url.is_empty() || raw_url.starts_with(&title)) {
                if raw_url.is_empty() {
                    // Upstream uses a synthetic URL starting with the volume
                    // title when a volume rule returns no chapter URL.
                    format!("{title}{}", chapters.len())
                } else {
                    raw_url.clone()
                }
            } else {
                self.resolve_url_string(&field_base, &raw_url)
            };
            let is_vip = self
                .eval_field(&plan.is_vip, item, &field_base, vars)?
                .is_some_and(|value| truthy(&value));
            let is_pay = self
                .eval_field(&plan.is_pay, item, &field_base, vars)?
                .is_some_and(|value| truthy(&value));
            chapters.push(Chapter {
                title,
                url: chapter_url,
                update_time,
                is_volume,
                is_vip,
                is_pay,
                index: 0,
            });
        }
        Ok(ParsedTocPage {
            chapters,
            body,
            field_base,
            warnings,
        })
    }

    fn fetch_toc_pages_concurrently(
        &self,
        plan: &crate::compile::TocPlan,
        book: &Book,
        jobs: Vec<(usize, String)>,
        vars: &HashMap<String, String>,
    ) -> Result<Vec<(Vec<String>, Vec<Chapter>)>> {
        let parent_cancel = crate::cancel::current().unwrap_or_else(|| self.cancel.clone());
        let snapshot = vars.clone();
        let book = Arc::new(book.clone());
        let scope = crate::async_runtime::TaskScope::new(self.thread_count);
        scope.map(jobs, move |(page_no, url), _| {
            let _parent = crate::cancel::enter(parent_cancel.clone());
            let _runtime = self.runtime_arcs(None, 1, Some(Arc::clone(&book)), None);
            crate::cancel::check()?;
            let fetched = self.fetch_url(&url, &self.source_base, &snapshot)?;
            crate::event::progress(
                &self.host,
                "toc",
                &self.source.book_source_url,
                Some(page_no as i32),
            );
            let mut page_vars = snapshot.clone();
            let parsed = self.parse_toc_page(plan, &fetched, &mut page_vars)?;
            let mut page_warnings = fetched.warnings;
            page_warnings.extend(parsed.warnings);
            Ok((page_warnings, parsed.chapters))
        })
    }

    pub fn content(&self, book: &Book, chapter: &Chapter) -> Result<String> {
        Ok(self.content_outcome(book, chapter)?.text)
    }

    pub fn content_outcome(&self, book: &Book, chapter: &Chapter) -> Result<ContentOutcome> {
        let _runtime = self.runtime(None, 1, Some(book), Some(chapter));
        if self.source.native_js.is_some() {
            crate::cancel::check()?;
            let vars = self.operation_vars(None, 1, Some(book), Some(chapter));
            let raw = crate::native_js::run(
                &self.source,
                "content",
                &[serde_json::json!(chapter.url.trim())],
                &vars,
            )?;
            if raw.trim().is_empty() {
                return Err(Error::MissingRule("ruleContent.content"));
            }
            crate::event::progress(&self.host, "content", &self.source.book_source_url, Some(1));
            return Ok(ContentOutcome {
                text: raw,
                ..Default::default()
            });
        }
        if chapter.is_volume && chapter.url.starts_with(&chapter.title) {
            return Ok(ContentOutcome::default());
        }
        let Some(plan) = self.content.as_ref() else {
            return Ok(ContentOutcome {
                text: chapter.url.clone(),
                ..Default::default()
            });
        };
        let Some(content_rule) = plan.content.clone() else {
            return Ok(ContentOutcome {
                text: chapter.url.clone(),
                ..Default::default()
            });
        };
        let content_rule = Some(content_rule);

        let mut current_url = self.resolve_url_string(&self.source_base, &chapter.url);
        if current_url.is_empty() {
            return Err(Error::Url("empty chapterUrl".to_string()));
        }
        let mut texts = Vec::new();
        let mut title: Option<String> = None;
        let mut next_url = String::new();
        let mut truncated = false;
        let mut warnings = Vec::new();
        let mut media = Vec::new();
        let mut visited = std::collections::HashSet::new();
        let mut vars = self.operation_vars(None, 1, Some(book), Some(chapter));
        let mut first_page_body: Option<String> = None;
        let mut first_page_base: Option<String> = None;

        let max_content_pages = self.max_content_pages.max(1);
        for page in 0..max_content_pages {
            crate::cancel::check()?;
            if !visited.insert(current_url.clone()) {
                break;
            }
            let fetched = self.fetch_url_with_source_regex(
                &current_url,
                &self.source_base,
                &vars,
                plan.source_regex.as_deref(),
            )?;
            warnings.extend(fetched.warnings.clone());
            crate::event::progress(
                &self.host,
                "content",
                &self.source.book_source_url,
                Some(page as i32 + 1),
            );
            if first_page_body.is_none() {
                first_page_body = Some(fetched.body.clone());
                first_page_base = Some(fetched.final_url.clone());
            }
            let (body, field_base, text) = self.evaluate_content_page(
                plan,
                &content_rule,
                chapter,
                &fetched,
                &mut vars,
                &mut media,
            )?;
            if !text.is_empty() {
                texts.push(text);
            }
            if title.is_none() {
                title = self.eval_on_body(&plan.title, &body, &field_base, &mut vars)?;
            }
            let raw_next =
                self.eval_on_body_list(&plan.next_content_url, &body, &field_base, &mut vars)?;
            let mut next_urls: Vec<String> = Vec::new();
            for raw in raw_next {
                for line in raw.lines() {
                    let resolved = self.resolve_url_string(&field_base, line.trim());
                    if resolved.is_empty()
                        || resolved == current_url
                        || visited.contains(&resolved)
                        || next_urls.contains(&resolved)
                    {
                        continue;
                    }
                    next_urls.push(resolved);
                }
            }
            if next_urls.is_empty() {
                next_url.clear();
                break;
            }
            if next_urls.len() == 1 {
                let candidate = next_urls.remove(0);
                if page + 1 >= max_content_pages {
                    truncated = true;
                    next_url = candidate;
                    warnings.push(format!(
                        "content stopped after {max_content_pages} pages; nextUrl={next_url}"
                    ));
                    break;
                }
                current_url = candidate;
                continue;
            }

            // Multiple next-page URLs are fetched once in rule order; their
            // own nextContentUrl links are ignored to match upstream semantics.
            let remaining = max_content_pages.saturating_sub(page + 1);
            if remaining == 0 {
                truncated = true;
                next_url = next_urls[0].clone();
                warnings.push(format!(
                    "content stopped after {max_content_pages} pages; nextUrl={next_url}"
                ));
                break;
            }
            let take = remaining.min(next_urls.len());
            if take < next_urls.len() {
                truncated = true;
                next_url = next_urls[take].clone();
                warnings.push(format!(
                    "content stopped after {max_content_pages} pages; nextUrl={next_url}"
                ));
            }
            for (extra_index, extra_url) in next_urls.into_iter().take(take).enumerate() {
                crate::cancel::check()?;
                if !visited.insert(extra_url.clone()) {
                    continue;
                }
                let fetched = self.fetch_url_with_source_regex(
                    &extra_url,
                    &self.source_base,
                    &vars,
                    plan.source_regex.as_deref(),
                )?;
                warnings.extend(fetched.warnings.clone());
                crate::event::progress(
                    &self.host,
                    "content",
                    &self.source.book_source_url,
                    Some(page as i32 + 2 + extra_index as i32),
                );
                let (_, _, extra) = self.evaluate_content_page(
                    plan,
                    &content_rule,
                    chapter,
                    &fetched,
                    &mut vars,
                    &mut media,
                )?;
                if !extra.is_empty() {
                    texts.push(extra);
                }
            }
            next_url.clear();
            break;
        }

        // Upstream BookContent evaluates `subContent` against the first page
        // body: text sources append it to the chapter body before `replaceRegex`,
        // while media sources keep it as a separate lyric/danmaku payload.
        let mut sub_content: Option<String> = None;
        if let Some(sub_rule) = plan.sub_content.as_ref() {
            let parsed_first = first_page_body.as_deref().map(ParsedBody::parse);
            let first_base = first_page_base
                .as_deref()
                .unwrap_or(self.source.book_source_url.trim());
            if let Some(first_body) = parsed_first.as_ref() {
                let root_item = body_root_item(first_body);
                self.apply_puts(sub_rule, &root_item, first_base, &mut vars)?;
                let raw = sub_rule
                    .eval_string(&root_item, first_base, &vars)?
                    .unwrap_or_default();
                if !raw.trim().is_empty() {
                    if self.source.source_type() == 0 {
                        texts.push(raw);
                    } else {
                        let trimmed = raw.trim();
                        let value = if trimmed.to_ascii_lowercase().starts_with("http") {
                            match self.fetch_url(trimmed, &self.source_base, &vars) {
                                Ok(fetched) => fetched.body,
                                Err(Error::Cancelled) => return Err(Error::Cancelled),
                                Err(error) => {
                                    warnings.push(format!("subContent fetch failed: {error}"));
                                    trimmed.to_string()
                                }
                            }
                        } else {
                            trimmed.to_string()
                        };
                        sub_content = Some(value);
                    }
                }
            }
        }

        let mut content_str = texts.join("\n");
        if plan.replace_regex.is_some() || plan.replace_js.is_some() {
            content_str = content_str
                .lines()
                .map(str::trim)
                .collect::<Vec<_>>()
                .join("\n");
            let replace_base = first_page_base
                .as_deref()
                .unwrap_or(self.source.book_source_url.trim());
            let content_json = serde_json::Value::String(content_str.clone());
            let replace_item = Item::Json(&content_json);
            if let Some(js_replace) = plan.replace_js.as_ref() {
                content_str = js_replace
                    .eval_string(&replace_item, replace_base, &vars)?
                    .unwrap_or_default();
            } else if let Some(replace) = &plan.replace_regex {
                content_str = replace.apply_in(&content_str, &replace_item, replace_base, &vars)?;
            }
        }

        crate::event::warnings(
            &self.host,
            "content",
            &self.source.book_source_url,
            &warnings,
        );
        Ok(ContentOutcome {
            text: content_str,
            sub_content,
            title,
            next_url,
            truncated,
            warnings,
            media,
            image_style: plan.image_style.clone(),
            image_decode_js: plan.image_decode_js.clone(),
            pay_action: plan.pay_action.clone(),
        })
    }

    /// Evaluate `coverDecodeJs` for a cover URL. A broken script keeps the raw
    /// URL and reports a warning event instead of costing the host its cover.
    pub fn decode_cover_url(&self, cover_url: &str) -> Result<String> {
        let raw = cover_url.trim();
        if raw.is_empty() {
            return Ok(String::new());
        }
        let Some(script) = self
            .source
            .cover_decode_js
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return Ok(raw.to_string());
        };
        let _runtime = self.runtime(None, 1, None, None);
        let vars = self.operation_vars(None, 1, None, None);
        decode_cover_with_script(&self.host, script, &self.source.book_source_url, raw, &vars)
    }

    fn apply_image_rules(
        &self,
        plan: &crate::compile::ContentPlan,
        text: &str,
        base_url: &str,
        vars: &HashMap<String, String>,
    ) -> Result<String> {
        if plan.image_decode.is_none() && plan.image_style.is_none() {
            return Ok(text.to_string());
        }
        if !text.to_ascii_lowercase().contains("<img") {
            return Ok(text.to_string());
        }
        let mut out = String::with_capacity(text.len());
        let mut last = 0usize;
        for tag_match in img_tag_re().find_iter(text) {
            out.push_str(&text[last..tag_match.start()]);
            let mut tag = tag_match.as_str().to_string();
            if let Some(decode) = plan.image_decode.as_ref() {
                if let Some(captures) = img_src_re().captures(&tag) {
                    let raw = captures
                        .get(3)
                        .or_else(|| captures.get(4))
                        .or_else(|| captures.get(5))
                        .map(|value| value.as_str().to_string())
                        .unwrap_or_default();
                    if !raw.trim().is_empty() {
                        let decoded = {
                            let item = Item::Text(Cow::Borrowed(raw.as_str()));
                            decode
                                .eval_string(&item, base_url, vars)?
                                .unwrap_or_default()
                        };
                        if !decoded.trim().is_empty() && decoded != raw {
                            let whole = captures.get(0).expect("full match");
                            let attr = captures.get(1).map(|m| m.as_str()).unwrap_or("src");
                            let replacement =
                                format!("{attr}=\"{}\"", decoded.replace('"', "&quot;"));
                            tag = format!(
                                "{}{}{}",
                                &tag[..whole.start()],
                                replacement,
                                &tag[whole.end()..]
                            );
                        }
                    }
                }
            }
            if let Some(style) = plan.image_style.as_deref() {
                let attr = format!("style=\"{}\"", style.replace('"', "&quot;"));
                match img_style_re().find(&tag) {
                    Some(found) => {
                        tag = format!("{}{}{}", &tag[..found.start()], attr, &tag[found.end()..]);
                    }
                    None => {
                        if let Some(end) = tag.rfind('>') {
                            tag.insert_str(end, &format!(" {attr}"));
                        }
                    }
                }
            }
            out.push_str(&tag);
            last = tag_match.end();
        }
        out.push_str(&text[last..]);
        Ok(out)
    }

    /// Fetch raw bytes through the source transport (host transport or reqwest).
    pub fn fetch_bytes(&self, url: &str) -> Result<FetchedBytes> {
        let _runtime = self.runtime(None, 1, None, None);
        crate::cancel::check()?;
        let spec = UrlSpec::parse(url.trim());
        let mut resolved = self.resolve_url_string(&self.source_base, &spec.url);
        if let Some(rest) = resolved.strip_prefix("data:") {
            let fetched = decode_data_uri(&resolved, rest)?;
            self.http
                .enforce_body_limit(&fetched.final_url, fetched.body.len())?;
            return Ok(fetched);
        }
        resolved = encode_url_query(&resolved, spec.charset.as_deref());
        let method = spec.method.clone().unwrap_or_else(|| "GET".to_string());
        let mut headers = spec.headers.clone();
        let body = encode_form_body_for_charset(
            &method,
            spec.body.as_deref(),
            &mut headers,
            spec.charset.as_deref(),
        );
        if spec.web_view {
            if !self.host.has_browser() {
                return Err(Error::UnsupportedRule {
                    rule: "webView".to_string(),
                    reason: "webView requests require a host BrowserCapability".to_string(),
                });
            }
            crate::cancel::check()?;
            self.http.acquire_rate_limit()?;
            crate::cancel::check()?;
            let mut browser_headers = self.http.request_headers_for(&resolved);
            browser_headers.extend(headers.clone());
            let response = crate::browser::browser_request(
                &self.host,
                Some(self.source.book_source_url.clone()),
                BrowserRequest {
                    url: resolved.clone(),
                    method: Some(method),
                    headers: browser_headers,
                    body,
                    script: spec.web_js.clone(),
                    timeout_ms: spec.timeout_ms,
                    cancel: crate::cancel::current(),
                    ..Default::default()
                },
                false,
                self.http.max_response_bytes(),
            )?;
            crate::cancel::check()?;
            let final_url = if response.final_url.trim().is_empty() {
                resolved
            } else {
                response.final_url
            };
            for cookie in &response.cookies {
                self.http.cookie_set(&final_url, cookie);
            }
            let body = response.html.into_bytes();
            self.http.enforce_body_limit(&final_url, body.len())?;
            return Ok(FetchedBytes {
                final_url,
                body,
                status: if response.status == 0 {
                    200
                } else {
                    response.status
                },
                headers: response.headers,
            });
        }
        let resolved = resolved.trim().to_string();
        self.http.request_bytes(
            &method,
            &resolved,
            &headers,
            body.as_deref(),
            RequestOptions {
                retry: spec.retry,
                timeout_ms: spec.timeout_ms,
                forced_charset: spec.charset.as_deref(),
                follow_redirects: spec.follow_redirects,
                raw_hex: false,
            },
        )
    }

    /// Build download descriptors from a Book's resolved downloadUrls.
    pub fn download_resources(&self, book: &Book) -> Result<Vec<MediaResource>> {
        crate::cancel::check()?;
        let mut resources = Vec::new();
        for raw in book.download_urls.lines() {
            crate::cancel::check()?;
            let line = raw.trim();
            if line.is_empty() {
                continue;
            }
            let (title, raw_url) = match line.split_once("::") {
                Some((name, url)) => (Some(name.trim().to_string()), url.trim()),
                None => (None, line),
            };
            let url = self.resolve_url_string(&self.source_base, raw_url);
            if url.trim().is_empty() {
                continue;
            }
            resources.push(MediaResource {
                headers: self.http.request_headers_for(&url),
                url,
                kind: MediaKind::File,
                title,
                mime_type: None,
                referer: Some(book.book_url.clone()).filter(|value| !value.trim().is_empty()),
            });
        }
        Ok(resources)
    }

    fn parse_books(
        &self,
        plan: &crate::compile::SearchPlan,
        body: &ParsedBody,
        field_base: &Url,
        vars: &mut HashMap<String, String>,
    ) -> Result<Vec<SearchBook>> {
        let root_item = body_root_item(body);
        self.apply_puts(&plan.list, &root_item, field_base.as_str(), vars)?;
        let items = plan.list.select_list(body, field_base.as_str(), vars)?;
        let mut books = Vec::with_capacity(items.len());
        for item in &items {
            crate::cancel::check()?;
            let name = self.eval_field(&plan.fields.name, item, field_base, vars)?;
            let author = self.eval_field(&plan.fields.author, item, field_base, vars)?;
            let intro = self.eval_field(&plan.fields.intro, item, field_base, vars)?;
            let kind = self.eval_field(&plan.fields.kind, item, field_base, vars)?;
            let last_chapter =
                self.eval_field(&plan.fields.last_chapter, item, field_base, vars)?;
            let update_time = self.eval_field(&plan.fields.update_time, item, field_base, vars)?;
            let word_count = self.eval_field(&plan.fields.word_count, item, field_base, vars)?;
            let raw_book_url = self
                .eval_field_first(&plan.fields.book_url, item, field_base, vars)?
                .unwrap_or_default();
            let raw_cover_url = self
                .eval_field(&plan.fields.cover_url, item, field_base, vars)?
                .unwrap_or_default();
            if name.is_none() && raw_book_url.is_empty() && author.is_none() {
                continue;
            }
            books.push(SearchBook {
                name: name.unwrap_or_default(),
                author: author.unwrap_or_default(),
                book_url: self.resolve_url_string(field_base, &raw_book_url),
                cover_url: {
                    let resolved = self.resolve_url_string(field_base, &raw_cover_url);
                    self.decode_cover_url(&resolved)?
                },
                intro: intro.unwrap_or_default(),
                kind: kind.unwrap_or_default(),
                last_chapter: last_chapter.unwrap_or_default(),
                update_time: update_time.unwrap_or_default(),
                word_count: word_count.unwrap_or_default(),
            });
        }
        if plan.reverse {
            books.reverse();
        }
        Ok(books)
    }

    pub(crate) fn eval_field_first(
        &self,
        rule: &Option<RulePlan>,
        item: &Item<'_>,
        base_url: impl AsRef<str>,
        vars: &mut HashMap<String, String>,
    ) -> Result<Option<String>> {
        let Some(rule) = rule else {
            return Ok(None);
        };
        crate::cancel::check()?;
        let base_url = base_url.as_ref();
        self.apply_puts(rule, item, base_url, vars)?;
        Ok(rule
            .eval_string_first(item, base_url, vars)?
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty()))
    }

    pub(crate) fn eval_field(
        &self,
        rule: &Option<RulePlan>,
        item: &Item<'_>,
        base_url: impl AsRef<str>,
        vars: &mut HashMap<String, String>,
    ) -> Result<Option<String>> {
        eval_field_plan(rule, item, base_url.as_ref(), vars)
    }

    fn evaluate_content_page(
        &self,
        plan: &ContentPlan,
        content_rule: &Option<RulePlan>,
        chapter: &Chapter,
        fetched: &Fetched,
        vars: &mut HashMap<String, String>,
        media: &mut Vec<MediaResource>,
    ) -> Result<(ParsedBody, Url, String)> {
        let field_base = self.field_base(&fetched.final_url);
        let body = self.parse_content_body(plan, &fetched.body, &field_base, vars)?;
        let mut text = self
            .eval_on_body(content_rule, &body, &field_base, vars)?
            .unwrap_or_default();
        text = self.apply_image_rules(plan, &text, field_base.as_str(), vars)?;
        if !text.is_empty() && self.source.source_type() != 0 {
            let kind = MediaKind::from_source_type(self.source.source_type());
            let referer = field_base.to_string();
            let resources = extract_media_resources(
                &text,
                kind,
                &field_base,
                &self.http,
                &referer,
                Some(chapter.title.clone()),
            );
            for resource in resources {
                if !media
                    .iter()
                    .any(|existing: &MediaResource| existing.url == resource.url)
                {
                    media.push(resource);
                }
            }
        }
        Ok((body, field_base, text))
    }

    fn parse_content_body(
        &self,
        plan: &ContentPlan,
        raw: &str,
        field_base: &Url,
        vars: &mut HashMap<String, String>,
    ) -> Result<ParsedBody> {
        let original = ParsedBody::parse_shared(raw);
        let Some(web_plan) = plan.web_js.as_ref() else {
            return Ok(original);
        };
        let output = {
            let root_item = body_root_item(&original);
            self.apply_puts(web_plan, &root_item, field_base.as_str(), vars)?;
            web_plan.eval_string(&root_item, field_base.as_str(), vars)?
        };
        match output {
            Some(output) if !output.trim().is_empty() => Ok(ParsedBody::parse_shared(&output)),
            _ => Ok(ParsedBody::parse_shared(raw)),
        }
    }

    pub(crate) fn eval_on_body_first(
        &self,
        rule: &Option<RulePlan>,
        body: &ParsedBody,
        base_url: impl AsRef<str>,
        vars: &mut HashMap<String, String>,
    ) -> Result<Option<String>> {
        let Some(rule) = rule else {
            return Ok(None);
        };
        crate::cancel::check()?;
        let base_url = base_url.as_ref();
        let item = body_root_item(body);
        self.apply_puts(rule, &item, base_url, vars)?;
        Ok(rule
            .eval_string_first(&item, base_url, vars)?
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty()))
    }

    pub(crate) fn eval_on_body(
        &self,
        rule: &Option<RulePlan>,
        body: &ParsedBody,
        base_url: impl AsRef<str>,
        vars: &mut HashMap<String, String>,
    ) -> Result<Option<String>> {
        eval_on_body_plan(rule, body, base_url.as_ref(), vars)
    }

    pub(crate) fn eval_on_body_list(
        &self,
        rule: &Option<RulePlan>,
        body: &ParsedBody,
        base_url: impl AsRef<str>,
        vars: &mut HashMap<String, String>,
    ) -> Result<Vec<String>> {
        let Some(rule) = rule else {
            return Ok(Vec::new());
        };
        crate::cancel::check()?;
        let base_url = base_url.as_ref();
        let item = body_root_item(body);
        self.apply_puts(rule, &item, base_url, vars)?;
        rule.eval_string_list(&item, base_url, vars)
    }

    pub(crate) fn field_base(&self, final_url: &str) -> Url {
        if self.source.load_with_base_url.unwrap_or(false) {
            return self.source_base.clone();
        }
        Url::parse(final_url).unwrap_or_else(|_| self.source_base.clone())
    }

    pub(crate) fn resolve_url_string(&self, base: &Url, value: &str) -> String {
        resolve_url_string(base, value)
    }

    fn resolve_download_urls(&self, base: &Url, raw: &str) -> String {
        let raw = raw.trim();
        if raw.is_empty() {
            return String::new();
        }
        raw.lines()
            .filter_map(|line| {
                let line = line.trim();
                if line.is_empty() {
                    return None;
                }
                if let Some((name, url)) = line.split_once("::") {
                    let resolved = self.resolve_url_string(base, url);
                    Some(format!("{name}::{resolved}"))
                } else {
                    Some(line.to_string())
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub(crate) fn build_operation_vars(
    source: &BookSource,
    variables: &crate::store::SharedVariableStore,
    key: Option<&str>,
    page: i32,
    book: Option<&Book>,
    chapter: Option<&Chapter>,
) -> HashMap<String, String> {
    let mut vars = HashMap::new();
    for (name, value) in variables.list(&crate::store::source_namespace(&source.book_source_url)) {
        if !name.starts_with("__") {
            vars.insert(name, value);
        }
    }
    if let Some(key) = key {
        vars.insert("key".to_string(), key.to_string());
        vars.insert("searchKey".to_string(), key.to_string());
    }
    vars.insert("page".to_string(), page.to_string());
    if let Some(book) = book {
        vars.insert("bookName".to_string(), book.name.clone());
        vars.insert("bookAuthor".to_string(), book.author.clone());
        vars.insert("bookUrl".to_string(), book.book_url.clone());
        vars.insert("bookKind".to_string(), book.kind.clone());
        vars.insert("bookIntro".to_string(), book.intro.clone());
    }
    if let Some(chapter) = chapter {
        vars.insert("title".to_string(), chapter.title.clone());
        vars.insert("chapterTitle".to_string(), chapter.title.clone());
        vars.insert("chapterUrl".to_string(), chapter.url.clone());
    }
    vars
}

pub(crate) fn resolve_url_string(base: &Url, value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        return String::new();
    }
    if value.starts_with("javascript") {
        return String::new();
    }
    if value.starts_with("data:") {
        return value.to_string();
    }
    let (url_part, options) = crate::request::split_url_options(value);
    let suffix = &value[url_part.len()..];
    if options.is_some() {
        if Url::parse(url_part).is_ok() {
            return value.to_string();
        }
        return base
            .join(url_part)
            .map(|url| format!("{url}{suffix}"))
            .unwrap_or_else(|_| value.to_string());
    }
    if Url::parse(value).is_ok() {
        return value.to_string();
    }
    base.join(value)
        .map(|url| url.to_string())
        .unwrap_or_else(|_| value.to_string())
}

pub(crate) fn apply_puts(
    rule: &RulePlan,
    item: &Item<'_>,
    base_url: &str,
    vars: &mut HashMap<String, String>,
) -> Result<()> {
    for (key, plan) in &rule.puts {
        crate::cancel::check()?;
        let value = plan.eval_string(item, base_url, vars)?.unwrap_or_default();
        vars.insert(key.clone(), value);
    }
    Ok(())
}

pub(crate) fn eval_field_plan(
    rule: &Option<RulePlan>,
    item: &Item<'_>,
    base_url: &str,
    vars: &mut HashMap<String, String>,
) -> Result<Option<String>> {
    let Some(rule) = rule else {
        return Ok(None);
    };
    crate::cancel::check()?;
    apply_puts(rule, item, base_url, vars)?;
    Ok(rule
        .eval_string(item, base_url, vars)?
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty()))
}

pub(crate) fn eval_on_body_plan(
    rule: &Option<RulePlan>,
    body: &ParsedBody,
    base_url: &str,
    vars: &mut HashMap<String, String>,
) -> Result<Option<String>> {
    let Some(rule) = rule else {
        return Ok(None);
    };
    crate::cancel::check()?;
    let item = body_root_item(body);
    apply_puts(rule, &item, base_url, vars)?;
    Ok(rule
        .eval_string(&item, base_url, vars)?
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty()))
}

pub(crate) fn decode_cover_with_script(
    host: &HostBridge,
    script: &str,
    source_url: &str,
    cover_url: &str,
    vars: &HashMap<String, String>,
) -> Result<String> {
    let script = crate::rule::extract_js_script(script).unwrap_or_else(|| script.to_string());
    match crate::js::eval_js(
        &script,
        &JsInput::Text(cover_url.to_string()),
        source_url.trim(),
        vars,
    ) {
        Ok(output) if !output.trim().is_empty() => Ok(output.trim().to_string()),
        Ok(_) => Ok(cover_url.to_string()),
        Err(Error::Cancelled) => Err(Error::Cancelled),
        Err(error) => {
            let warning = format!("coverDecodeJs failed, keeping the raw url: {error}");
            crate::event::warnings(host, "coverDecodeJs", source_url, &[warning]);
            Ok(cover_url.to_string())
        }
    }
}

pub(crate) struct FetchInput<'a> {
    pub spec: &'a UrlSpec,
    pub extra_headers: &'a HashMap<String, String>,
    pub default_method: Option<&'a str>,
    pub default_body: Option<&'a str>,
    pub source_regex: Option<&'a str>,
}

/// Shared URL fetch path used by native engine operations and JS HTTP helpers
/// (`java.ajax`, `http.get`, etc.), so login checks, webView requests and URL
/// option scripts behave identically in both.
pub(crate) fn fetch_url_with_context(
    http: &HttpSession,
    host: &HostBridge,
    source: &BookSource,
    base: &Url,
    input: FetchInput<'_>,
    vars: &HashMap<String, String>,
) -> Result<Fetched> {
    crate::cancel::check()?;
    let spec = input.spec;
    let mut url = resolve_url_string(base, &spec.url);
    let origin_base = base_origin_string(&url);
    if let Some(script) = spec.js.as_deref() {
        let output = crate::js::eval_js(script, &JsInput::Text(url.clone()), &origin_base, vars)?;
        let output = output.trim();
        if !output.is_empty() {
            url = resolve_url_string(base, output);
        }
    }
    let url = encode_url_query(&url, spec.charset.as_deref());
    let method = spec
        .method
        .clone()
        .or_else(|| {
            input
                .default_method
                .map(|value| value.trim().to_ascii_uppercase())
        })
        .unwrap_or_else(|| "GET".to_string());
    let mut headers = spec.headers.clone();
    headers.extend(
        input
            .extra_headers
            .iter()
            .map(|(key, value)| (key.clone(), value.clone())),
    );
    let raw_body = spec.body.as_deref().or(input.default_body);
    let body =
        encode_form_body_for_charset(&method, raw_body, &mut headers, spec.charset.as_deref());
    crate::cancel::check()?;
    let raw_hex = spec.response_type.is_some();
    let mut fetched = if spec.web_view {
        if !host.has_browser() {
            return Err(Error::UnsupportedRule {
                rule: "webView".to_string(),
                reason: "webView requests require a host BrowserCapability".to_string(),
            });
        }
        crate::cancel::check()?;
        http.acquire_rate_limit()?;
        crate::cancel::check()?;
        let mut browser_headers = http.request_headers_for(&url);
        browser_headers.extend(headers.clone());
        let response = crate::browser::browser_request(
            host,
            Some(source.book_source_url.clone()),
            BrowserRequest {
                url: url.clone(),
                method: Some(method.clone()),
                headers: browser_headers,
                body: body.clone(),
                script: spec.web_js.clone(),
                source_regex: input.source_regex.map(str::to_string),
                timeout_ms: spec.timeout_ms,
                cancel: crate::cancel::current(),
                ..Default::default()
            },
            false,
            http.max_response_bytes(),
        )?;
        crate::cancel::check()?;
        let final_url = if response.final_url.trim().is_empty() {
            url
        } else {
            response.final_url
        };
        for cookie in &response.cookies {
            http.cookie_set(&final_url, cookie);
        }
        Fetched {
            final_url,
            body: response.html,
            status: if response.status == 0 {
                200
            } else {
                response.status
            },
            headers: response.headers,
            warnings: Vec::new(),
        }
    } else {
        http.request_options(
            &method,
            &url,
            &headers,
            body.as_deref(),
            RequestOptions {
                retry: spec.retry,
                timeout_ms: spec.timeout_ms,
                forced_charset: spec.charset.as_deref(),
                follow_redirects: spec.follow_redirects,
                raw_hex,
            },
        )?
    };
    crate::cancel::check()?;
    let login_warnings = apply_login_check(source, &mut fetched, vars)?;
    if !login_warnings.is_empty() {
        fetched.warnings.extend(login_warnings);
        crate::event::warnings(
            host,
            "loginCheckJs",
            &source.book_source_url,
            &fetched.warnings,
        );
    }
    if let Some(script) = spec.body_js.as_deref().filter(|_| !raw_hex) {
        let output = crate::js::eval_js(
            script,
            &JsInput::Text(fetched.body.clone()),
            &origin_base,
            vars,
        )?;
        fetched.body = output;
    }
    Ok(fetched)
}

pub(crate) fn apply_login_check(
    source: &BookSource,
    fetched: &mut Fetched,
    vars: &HashMap<String, String>,
) -> Result<Vec<String>> {
    let Some(script) = source
        .login_check_js
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(Vec::new());
    };
    let script = crate::rule::extract_js_script(script).unwrap_or_else(|| script.to_string());
    let checked = match crate::js::eval_login_check_response(
        &script,
        &fetched.body,
        &fetched.final_url,
        fetched.status,
        &fetched.headers,
        vars,
    ) {
        Ok(checked) => checked,
        Err(Error::Cancelled) => return Err(Error::Cancelled),
        Err(error) => {
            return Ok(vec![format!(
                "loginCheckJs failed, the response was kept: {error}"
            )]);
        }
    };
    let Some(checked) = checked else {
        return Ok(Vec::new());
    };
    let mut warnings = Vec::new();
    if let Some(url) = checked.url.filter(|value| !value.trim().is_empty()) {
        fetched.final_url = url;
    }
    if let Some(status) = checked.status.filter(|status| *status >= 200) {
        fetched.status = status;
    }
    if checked.body != fetched.body {
        warnings.push("loginCheckJs replaced the response body".to_string());
        fetched.body = checked.body;
    }
    Ok(warnings)
}

fn truthy(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty()
        && !matches!(
            value.to_ascii_lowercase().as_str(),
            "false" | "0" | "no" | "null" | "undefined"
        )
}

fn decode_data_uri(full: &str, rest: &str) -> Result<FetchedBytes> {
    use base64::Engine as _;
    let Some((meta, data)) = rest.split_once(',') else {
        return Err(Error::Url(format!("invalid data URI: {full}")));
    };
    let bytes = if meta.contains(";base64") {
        base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|error| Error::Url(format!("invalid base64 data URI: {error}")))?
    } else {
        urlencoding::decode(data)
            .map(|value| value.into_owned().into_bytes())
            .unwrap_or_else(|_| data.as_bytes().to_vec())
    };
    let mime = meta
        .split(';')
        .next()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let mut headers = std::collections::HashMap::new();
    if let Some(mime) = mime {
        headers.insert("content-type".to_string(), mime);
    }
    Ok(FetchedBytes {
        final_url: "data:".to_string(),
        body: bytes,
        status: 200,
        headers,
    })
}

fn img_tag_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"(?is)<img\b[^>]*>").expect("valid img regex"))
}

fn img_src_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(
            r#"(?is)\b(src|data-src|data-original)\s*=\s*("([^"]*)"|'([^']*)'|([^\s>]+))"#,
        )
        .expect("valid img src regex")
    })
}

fn img_style_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r#"(?is)\bstyle\s*=\s*("[^"]*"|'[^']*')"#).expect("valid img style regex")
    })
}
