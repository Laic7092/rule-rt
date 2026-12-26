use std::collections::BTreeSet;
use std::time::Duration;

use serde::Serialize;

use crate::cancel::CancelToken;
use crate::error::Result;
use crate::host::HostBridge;
use crate::http::HttpSession;
pub use crate::rule::Capability;
use crate::rule::{template_contains_js, RegexReplace, RuleIssueKind, RulePlan};
use crate::spec::{
    Book, BookInfoRule, BookSource, ContentRule, MediaConfig, ReviewRule, RssSource, SearchRule,
    TocRule,
};
use crate::store::{MemoryCacheStore, MemoryVariableStore, SharedCacheStore, SharedVariableStore};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunMode {
    Native,
    NeedsJs,
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueKind {
    UnsupportedJs,
    InvalidRule,
    UnsupportedRule,
    IgnoredField,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    pub field: String,
    pub kind: IssueKind,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompileReport {
    pub source_name: String,
    pub source_url: String,
    pub mode: RunMode,
    pub capabilities: Vec<Capability>,
    pub issues: Vec<Issue>,
    /// Machine-readable variable declarations for native JS sources.
    pub variables: Vec<crate::spec::SourceVariable>,
    /// Implemented source action functions for native JS sources.
    pub functions: Vec<String>,
}

pub struct SourceRuntime {
    pub(crate) source_base: url::Url,
    pub(crate) http: std::sync::Arc<HttpSession>,
    pub(crate) host: HostBridge,
    pub(crate) variables: SharedVariableStore,
    pub(crate) cache: SharedCacheStore,
    pub(crate) cancel: CancelToken,
    pub(crate) js: crate::js::JsConfig,
    pub(crate) workers: std::sync::Arc<crate::async_runtime::WorkerPool>,
}

pub struct CompiledRssSource {
    pub(crate) source: RssSource,
    pub(crate) source_projection: std::sync::Arc<BookSource>,
    pub(crate) runtime: SourceRuntime,
    pub(crate) report: CompileReport,
    pub(crate) max_content_pages: usize,
    pub(crate) plan: RssPlan,
}

impl std::ops::Deref for CompiledRssSource {
    type Target = SourceRuntime;

    fn deref(&self) -> &Self::Target {
        &self.runtime
    }
}

#[derive(Clone)]
pub(crate) struct RssPlan {
    pub articles: Option<RulePlan>,
    pub reverse: bool,
    pub next_page: Option<RulePlan>,
    pub title: Option<RulePlan>,
    pub pub_date: Option<RulePlan>,
    pub description: Option<RulePlan>,
    pub image: Option<RulePlan>,
    pub link: Option<RulePlan>,
    pub content: Option<RulePlan>,
    pub next_content_url: Option<RulePlan>,
}

pub struct CompiledSource {
    pub(crate) source: std::sync::Arc<BookSource>,
    pub(crate) runtime: SourceRuntime,
    pub(crate) report: CompileReport,
    pub(crate) search: Option<SearchPlan>,
    pub(crate) explore: Option<SearchPlan>,
    pub(crate) info: Option<InfoPlan>,
    pub(crate) toc: Option<TocPlan>,
    pub(crate) content: Option<ContentPlan>,
    pub(crate) review: Option<ReviewPlan>,
    pub(crate) max_toc_pages: usize,
    pub(crate) max_content_pages: usize,
    pub(crate) thread_count: usize,
}

impl SourceRuntime {
    pub(crate) fn runtime_state(
        &self,
        source: std::sync::Arc<BookSource>,
        key: Option<&str>,
        page: i32,
        book: Option<std::sync::Arc<Book>>,
        chapter: Option<std::sync::Arc<crate::spec::Chapter>>,
        rss_article: Option<std::sync::Arc<crate::spec::RssArticle>>,
    ) -> crate::js::RuntimeState {
        crate::js::RuntimeState {
            http: self.http.clone(),
            host: self.host.clone(),
            source,
            source_base: self.source_base.clone(),
            variables: self.variables.clone(),
            cache: self.cache.clone(),
            key: key.map(str::to_string),
            page,
            book,
            chapter,
            rss_article,
            cancel: self.cancel.clone(),
            js: self.js.clone(),
            workers: self.workers.clone(),
        }
    }
}

impl std::ops::Deref for CompiledSource {
    type Target = SourceRuntime;

    fn deref(&self) -> &Self::Target {
        &self.runtime
    }
}

#[derive(Clone)]
pub(crate) struct SearchPlan {
    pub url: Option<String>,
    pub list: RulePlan,
    pub fields: SearchFields,
    pub reverse: bool,
}

#[derive(Clone)]
pub(crate) struct SearchFields {
    pub name: Option<RulePlan>,
    pub author: Option<RulePlan>,
    pub intro: Option<RulePlan>,
    pub kind: Option<RulePlan>,
    pub last_chapter: Option<RulePlan>,
    pub update_time: Option<RulePlan>,
    pub book_url: Option<RulePlan>,
    pub cover_url: Option<RulePlan>,
    pub word_count: Option<RulePlan>,
}

pub(crate) struct InfoPlan {
    pub init: Option<RulePlan>,
    pub name: Option<RulePlan>,
    pub author: Option<RulePlan>,
    pub intro: Option<RulePlan>,
    pub kind: Option<RulePlan>,
    pub last_chapter: Option<RulePlan>,
    pub update_time: Option<RulePlan>,
    pub cover_url: Option<RulePlan>,
    pub word_count: Option<RulePlan>,
    pub toc_url: Option<RulePlan>,
    pub download_urls: Option<RulePlan>,
}

pub(crate) struct TocPlan {
    pub init: Option<RulePlan>,
    pub pre_update_js: Option<RulePlan>,
    pub list: RulePlan,
    pub chapter_name: Option<RulePlan>,
    pub chapter_url: Option<RulePlan>,
    pub update_time: Option<RulePlan>,
    pub is_volume: Option<RulePlan>,
    pub is_vip: Option<RulePlan>,
    pub is_pay: Option<RulePlan>,
    pub next_toc_url: Option<RulePlan>,
    pub reverse: bool,
}

#[derive(Clone)]
pub(crate) struct ReviewPlan {
    pub rule: ReviewRule,
    pub summary_list: Option<RulePlan>,
    pub summary_paragraph_index: Option<RulePlan>,
    pub summary_paragraph_data: Option<RulePlan>,
    pub summary_count: Option<RulePlan>,
    pub detail_list: Option<RulePlan>,
    pub detail_id: Option<RulePlan>,
    pub detail_avatar: Option<RulePlan>,
    pub detail_name: Option<RulePlan>,
    pub detail_badge: Option<RulePlan>,
    pub detail_content: Option<RulePlan>,
    pub detail_next_page: Option<RulePlan>,
    pub reply_list: Option<RulePlan>,
    pub reply_id: Option<RulePlan>,
    pub reply_avatar: Option<RulePlan>,
    pub reply_name: Option<RulePlan>,
    pub reply_badge: Option<RulePlan>,
    pub reply_content: Option<RulePlan>,
}

pub(crate) struct ContentPlan {
    pub web_js: Option<RulePlan>,
    pub content: Option<RulePlan>,
    pub sub_content: Option<RulePlan>,
    pub title: Option<RulePlan>,
    pub next_content_url: Option<RulePlan>,
    pub replace_regex: Option<RegexReplace>,
    pub replace_js: Option<RulePlan>,
    pub image_style: Option<String>,
    pub image_decode_js: Option<String>,
    pub image_decode: Option<RulePlan>,
    pub pay_action: Option<String>,
    pub source_regex: Option<String>,
}
fn mark_js_capabilities(capabilities: &mut BTreeSet<Capability>, fields: &[Option<&str>]) {
    if fields
        .iter()
        .flatten()
        .any(|value| !value.trim().is_empty())
    {
        capabilities.insert(Capability::Js);
    }
}

fn push_login_url_issue(issues: &mut Vec<Issue>, login_url: Option<&str>) {
    if login_url
        .map(str::trim)
        .is_some_and(|value| !value.is_empty())
    {
        issues.push(Issue {
            field: "loginUrl".to_string(),
            kind: IssueKind::IgnoredField,
            message: "loginUrl is a host/browser responsibility and is not executed by the engine"
                .to_string(),
        });
    }
}

fn build_source_report(
    source_name: String,
    source_url: String,
    capabilities: BTreeSet<Capability>,
    issues: Vec<Issue>,
) -> CompileReport {
    let mode = if issues.iter().any(|issue| {
        matches!(
            issue.kind,
            IssueKind::UnsupportedRule | IssueKind::InvalidRule | IssueKind::UnsupportedJs
        )
    }) {
        RunMode::Unsupported
    } else if capabilities.contains(&Capability::Js) {
        RunMode::NeedsJs
    } else {
        RunMode::Native
    };
    CompileReport {
        source_name,
        source_url,
        mode,
        capabilities: capabilities.into_iter().collect(),
        issues,
        variables: Vec::new(),
        functions: Vec::new(),
    }
}

fn resolve_source_base(
    base_result: std::result::Result<url::Url, url::ParseError>,
    field: &str,
    issues: &mut Vec<Issue>,
) -> url::Url {
    match base_result {
        Ok(url) => url,
        Err(error) => {
            issues.push(Issue {
                field: field.to_string(),
                kind: IssueKind::IgnoredField,
                message: format!("invalid {field} ({error}); using placeholder base URL"),
            });
            url::Url::parse("https://invalid.local/").expect("valid placeholder URL")
        }
    }
}

struct SourceRuntimeParts {
    http: HttpSession,
    variables: SharedVariableStore,
    cache: SharedCacheStore,
}

#[allow(clippy::too_many_arguments)]
fn build_runtime_parts(
    host: &HostBridge,
    source_url: &str,
    header: Option<&str>,
    enabled_cookie_jar: Option<bool>,
    concurrent_rate: Option<&str>,
    timeout: Duration,
    proxy: Option<&str>,
    max_response_bytes: Option<usize>,
) -> Result<SourceRuntimeParts> {
    let variables = host
        .variable_store()
        .unwrap_or_else(|| std::sync::Arc::new(MemoryVariableStore::new()));
    let cache = host
        .cache_store()
        .unwrap_or_else(|| std::sync::Arc::new(MemoryCacheStore::default()));
    let mut http = HttpSession::new_from_parts(
        host,
        crate::http::HttpSessionOptions {
            header,
            enabled_cookie_jar,
            concurrent_rate,
            source_url,
            timeout,
            proxy,
            max_response_bytes,
        },
    )?;
    http.attach_cache_store(cache.clone());
    Ok(SourceRuntimeParts {
        http,
        variables,
        cache,
    })
}

macro_rules! impl_source_state_methods {
    ($ty:ty, $source_ty:ty) => {
        impl $ty {
            /// Source-scoped cancellation token. Cancelling it aborts in-flight
            /// operations that check cancellation (HTTP retries, pagination, JS loops).
            pub fn cancellation(&self) -> crate::CancelToken {
                self.cancel.clone()
            }

            /// Run a closure with an additional cancellation token for this call only.
            pub fn with_cancel<T>(
                &self,
                token: &crate::cancel::CancelToken,
                f: impl FnOnce(&Self) -> Result<T>,
            ) -> crate::error::Result<T> {
                let _guard = crate::cancel::enter(token.clone());
                token.check()?;
                f(self)
            }

            /// Current Legado source variable (source.getVariable).
            pub fn source_variable(&self) -> Option<String> {
                let url = self.__source_url();
                self.variables
                    .get(&crate::store::source_namespace(url), "__source_variable")
            }

            /// Set the Legado source variable (source.setVariable(value)).
            pub fn set_source_variable(&self, value: &str) {
                let url = self.__source_url();
                self.variables.set(
                    &crate::store::source_namespace(url),
                    "__source_variable",
                    value,
                );
            }

            /// Read a source key/value entry (source.get(key)).
            pub fn source_get(&self, key: &str) -> Option<String> {
                let url = self.__source_url();
                self.variables.get(
                    &crate::store::source_namespace(url),
                    &format!("__source_kv:{key}"),
                )
            }

            /// Write a source key/value entry (source.put(key, value)).
            pub fn source_put(&self, key: &str, value: &str) {
                let url = self.__source_url();
                self.variables.set(
                    &crate::store::source_namespace(url),
                    &format!("__source_kv:{key}"),
                    value,
                );
            }

            /// Remove a source key/value entry.
            pub fn source_remove(&self, key: &str) -> bool {
                let url = self.__source_url();
                self.variables.remove(
                    &crate::store::source_namespace(url),
                    &format!("__source_kv:{key}"),
                )
            }

            /// Cookie header currently stored for a URL.
            pub fn cookie_header(&self, url: &str) -> String {
                self.http.cookie_get(url)
            }

            /// Store a cookie for a URL in the active session/cookie store.
            pub fn set_cookie(&self, url: &str, cookie: &str) -> bool {
                self.http.cookie_set(url, cookie)
            }

            /// Clear cookies for a URL when the configured store/transport supports it.
            pub fn clear_cookies(&self, url: &str) -> bool {
                self.http.cookie_clear(url)
            }

            /// Read a source-scoped cache entry from the configured CacheStore.
            pub fn cache_get(&self, key: &str) -> Option<String> {
                let url = self.__source_url();
                self.cache.get(&crate::store::source_namespace(url), key)
            }

            /// Write a source-scoped cache entry with an optional TTL.
            pub fn cache_set(&self, key: &str, value: &str, ttl: Option<std::time::Duration>) {
                let url = self.__source_url();
                self.cache
                    .set(&crate::store::source_namespace(url), key, value, ttl);
            }

            /// Remove a source-scoped cache entry.
            pub fn cache_remove(&self, key: &str) -> bool {
                let url = self.__source_url();
                self.cache.remove(&crate::store::source_namespace(url), key)
            }

            pub fn source(&self) -> &$source_ty {
                &self.source
            }

            pub fn report(&self) -> &crate::CompileReport {
                &self.report
            }

            pub fn base_url(&self) -> crate::error::Result<url::Url> {
                Ok(self.source_base.clone())
            }
        }
    };
}

pub(crate) use impl_source_state_methods;

impl_source_state_methods!(CompiledSource, BookSource);

#[allow(clippy::too_many_arguments)]
fn compile_native_source(
    mut source: BookSource,
    timeout: Duration,
    proxy: Option<&str>,
    host: HostBridge,
    max_toc_pages: usize,
    max_content_pages: usize,
    thread_count: usize,
    max_response_bytes: Option<usize>,
    js: crate::js::JsConfig,
) -> Result<CompiledSource> {
    let original = source.native_js.clone().unwrap_or_default();
    let prepared = crate::native_js::prepare_script(&original);
    let description = crate::native_js::describe_script(&prepared)?;
    source.native_js = Some(prepared);
    let mut issues = Vec::new();
    let capabilities: BTreeSet<Capability> =
        crate::native_js::apply_description(&mut source, &description, &mut issues)?
            .into_iter()
            .collect();
    let mut report = build_source_report(
        source.book_source_name.clone(),
        source.book_source_url.trim().to_string(),
        capabilities,
        issues,
    );
    report.variables = description.variables.clone();
    report.functions = description.functions.clone();
    let SourceRuntimeParts {
        http,
        variables,
        cache,
    } = build_runtime_parts(
        &host,
        &source.book_source_url,
        source.header.as_deref(),
        source.enabled_cookie_jar,
        source.concurrent_rate.as_deref(),
        timeout,
        proxy,
        max_response_bytes,
    )?;
    let source_base = resolve_source_base(source.base_url(), "bookSourceUrl", &mut report.issues);
    Ok(CompiledSource {
        source: std::sync::Arc::new(source),
        runtime: SourceRuntime {
            source_base,
            http: std::sync::Arc::new(http),
            host,
            variables,
            cache,
            cancel: CancelToken::new(),
            js,
            workers: std::sync::Arc::new(crate::async_runtime::WorkerPool::new(thread_count)),
        },
        report,
        search: None,
        explore: None,
        info: None,
        toc: None,
        content: None,
        review: None,
        max_toc_pages,
        max_content_pages,
        thread_count,
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_source(
    source: BookSource,
    timeout: Duration,
    proxy: Option<&str>,
    host: HostBridge,
    max_toc_pages: usize,
    max_content_pages: usize,
    thread_count: usize,
    max_response_bytes: Option<usize>,
    js: crate::js::JsConfig,
) -> Result<CompiledSource> {
    if source.native_js.is_some() {
        return compile_native_source(
            source,
            timeout,
            proxy,
            host,
            max_toc_pages,
            max_content_pages,
            thread_count,
            max_response_bytes,
            js,
        );
    }
    let source_url = source.book_source_url.trim().to_string();
    let mut issues = Vec::new();
    let mut capabilities = BTreeSet::new();
    capabilities.insert(Capability::Http);
    if host.has_transport() {
        capabilities.insert(Capability::Http);
    }

    mark_js_capabilities(
        &mut capabilities,
        &[
            source.js_lib.as_deref(),
            source.login_check_js.as_deref(),
            source.cover_decode_js.as_deref(),
        ],
    );
    push_login_url_issue(&mut issues, source.login_url.as_deref());
    let review = match source.rule_review.as_ref() {
        Some(value) => match parse_review_rule(value) {
            Some(rule) => Some(compile_review_plan(&rule, &mut issues, &mut capabilities)),
            None => {
                issues.push(Issue {
                    field: "ruleReview".to_string(),
                    kind: IssueKind::InvalidRule,
                    message: "ruleReview must be an object or JSON string object".to_string(),
                });
                None
            }
        },
        None => None,
    };

    let search = source.rule_search.clone().map(|rule| {
        compile_search_plan(
            &rule,
            source.search_url.as_deref(),
            &mut issues,
            &mut capabilities,
        )
    });

    let explore = if source
        .explore_url
        .as_deref()
        .map(str::trim)
        .is_some_and(|value| !value.is_empty())
    {
        // Upstream falls back to the search list rule when ruleExplore has no
        // non-blank bookList.
        let explore_rule = source.rule_explore.clone().filter(|rule| {
            rule.book_list
                .as_deref()
                .map(str::trim)
                .is_some_and(|value| !value.is_empty())
        });
        if let Some(rule) = explore_rule {
            Some(compile_search_plan(
                &rule,
                None,
                &mut issues,
                &mut capabilities,
            ))
        } else {
            search.clone()
        }
    } else {
        None
    };

    let info = source
        .rule_book_info
        .clone()
        .map(|rule| compile_info_plan(&rule, &mut issues, &mut capabilities));

    let toc = source
        .rule_toc
        .clone()
        .map(|rule| compile_toc_plan(&rule, &mut issues, &mut capabilities));

    let content = source
        .rule_content
        .clone()
        .map(|rule| compile_content_plan(&rule, &mut issues, &mut capabilities));

    if let Some(plan) = &search {
        if plan.url.as_deref().map(str::trim).unwrap_or("").is_empty() {
            // A source may be explore-only; this is a metadata warning rather
            // than a hard failure.
            issues.push(Issue {
                field: "searchUrl".to_string(),
                kind: IssueKind::IgnoredField,
                message: "searchUrl is empty; search() cannot run for this source".to_string(),
            });
        }
    }

    for (_field, value) in [
        (
            "ruleToc.preUpdateJs",
            source
                .rule_toc
                .as_ref()
                .and_then(|r| r.pre_update_js.as_deref()),
        ),
        (
            "ruleToc.formatJs",
            source
                .rule_toc
                .as_ref()
                .and_then(|r| r.format_js.as_deref()),
        ),
        (
            "ruleToc.init",
            source.rule_toc.as_ref().and_then(|r| r.init.as_deref()),
        ),
        (
            "ruleBookInfo.init",
            source
                .rule_book_info
                .as_ref()
                .and_then(|r| r.init.as_deref()),
        ),
        (
            "ruleContent.webJs",
            source
                .rule_content
                .as_ref()
                .and_then(|r| r.web_js.as_deref()),
        ),
    ] {
        if value.map(str::trim).is_some_and(|value| {
            let lower = value.to_ascii_lowercase();
            lower.starts_with("@js:") || lower.contains("<js>") || lower.starts_with("js:")
        }) {
            capabilities.insert(Capability::Js);
        }
    }
    if source
        .rule_toc
        .as_ref()
        .and_then(|r| r.format_js.as_deref())
        .map(str::trim)
        .is_some_and(|value| !value.is_empty())
    {
        // formatJs is raw JavaScript in upstream Legado (no `js:` prefix).
        capabilities.insert(Capability::Js);
    }

    if let Some(pattern) = source
        .book_url_pattern
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if let Err(error) = regex::Regex::new(pattern) {
            issues.push(Issue {
                field: "bookUrlPattern".to_string(),
                kind: IssueKind::InvalidRule,
                message: format!("invalid bookUrlPattern regex `{pattern}`: {error}"),
            });
        }
    }

    let mut report = build_source_report(
        source.book_source_name.clone(),
        source_url,
        capabilities,
        issues,
    );
    let SourceRuntimeParts {
        http,
        variables,
        cache,
    } = build_runtime_parts(
        &host,
        &source.book_source_url,
        source.header.as_deref(),
        source.enabled_cookie_jar,
        source.concurrent_rate.as_deref(),
        timeout,
        proxy,
        max_response_bytes,
    )?;
    let source_base = resolve_source_base(source.base_url(), "bookSourceUrl", &mut report.issues);
    Ok(CompiledSource {
        source: std::sync::Arc::new(source),
        runtime: SourceRuntime {
            source_base,
            http: std::sync::Arc::new(http),
            host,
            variables,
            cache,
            cancel: CancelToken::new(),
            js,
            workers: std::sync::Arc::new(crate::async_runtime::WorkerPool::new(thread_count)),
        },
        report,
        search,
        explore,
        info,
        toc,
        content,
        review,
        max_toc_pages,
        max_content_pages,
        thread_count,
    })
}

impl CompiledSource {
    fn __source_url(&self) -> &str {
        self.source.book_source_url.as_str()
    }

    /// Read a book-scoped variable (book.getVariable(key)).
    pub fn book_variable(&self, book_url: &str, key: &str) -> Option<String> {
        self.variables.get(
            &crate::store::book_namespace(&self.source.book_source_url, book_url),
            key,
        )
    }

    /// Write a book-scoped variable (book.putVariable(key, value)).
    pub fn set_book_variable(&self, book_url: &str, key: &str, value: &str) {
        self.variables.set(
            &crate::store::book_namespace(&self.source.book_source_url, book_url),
            key,
            value,
        );
    }

    /// Remove a book-scoped variable.
    pub fn remove_book_variable(&self, book_url: &str, key: &str) -> bool {
        self.variables.remove(
            &crate::store::book_namespace(&self.source.book_source_url, book_url),
            key,
        )
    }

    /// Read a chapter-scoped variable (chapter.getVariable(key)).
    pub fn chapter_variable(&self, chapter_url: &str, key: &str) -> Option<String> {
        self.variables.get(
            &crate::store::chapter_namespace(&self.source.book_source_url, chapter_url),
            key,
        )
    }

    /// Write a chapter-scoped variable (chapter.putVariable(key, value)).
    pub fn set_chapter_variable(&self, chapter_url: &str, key: &str, value: &str) {
        self.variables.set(
            &crate::store::chapter_namespace(&self.source.book_source_url, chapter_url),
            key,
            value,
        );
    }

    /// Remove a chapter-scoped variable.
    pub fn remove_chapter_variable(&self, chapter_url: &str, key: &str) -> bool {
        self.variables.remove(
            &crate::store::chapter_namespace(&self.source.book_source_url, chapter_url),
            key,
        )
    }

    pub fn source_type(&self) -> i32 {
        self.source.source_type()
    }

    /// True when the source declares a `bookUrlPattern` regex that matches
    /// `url`. Sources without a pattern never claim a URL (`bookUrlPattern`
    /// is used by hosts when identifying a source for a book URL).
    pub fn matches_book_url(&self, url: &str) -> bool {
        self.source
            .book_url_pattern
            .as_deref()
            .map(str::trim)
            .filter(|pattern| !pattern.is_empty())
            .and_then(|pattern| regex::Regex::new(pattern).ok())
            .is_some_and(|regex| regex.is_match(url.trim()))
    }

    /// Run detail-page extraction and apply `ruleBookInfo.canReName` when
    /// merging with an existing search-page book.
    pub fn info_with_existing(
        &self,
        book_url: &str,
        existing: &Book,
        can_re_name: bool,
    ) -> Result<Book> {
        let detail = self.info(book_url)?;
        let rename_allowed = can_re_name
            && self
                .source
                .rule_book_info
                .as_ref()
                .and_then(|rule| rule.can_re_name.as_deref())
                .is_some_and(|value| !value.trim().is_empty());
        let mut merged = detail;
        merged.name = if !merged.name.is_empty() && (rename_allowed || existing.name.is_empty()) {
            merged.name
        } else {
            existing.name.clone()
        };
        merged.author =
            if !merged.author.is_empty() && (rename_allowed || existing.author.is_empty()) {
                merged.author
            } else {
                existing.author.clone()
            };
        merged.book_url = if merged.book_url.is_empty() {
            existing.book_url.clone()
        } else {
            merged.book_url
        };
        Ok(merged)
    }

    pub fn media_config(&self) -> MediaConfig {
        let content = self.source.rule_content.as_ref();
        MediaConfig {
            source_type: self.source.source_type(),
            image_style: content
                .and_then(|rule| rule.image_style.clone())
                .filter(|value| !value.trim().is_empty()),
            image_decode_js: content
                .and_then(|rule| rule.image_decode.clone())
                .filter(|value| !value.trim().is_empty()),
            pay_action: content
                .and_then(|rule| rule.pay_action.clone())
                .filter(|value| !value.trim().is_empty()),
            cover_decode_js: self
                .source
                .cover_decode_js
                .clone()
                .filter(|value| !value.trim().is_empty()),
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_rss_source(
    source: RssSource,
    timeout: Duration,
    proxy: Option<&str>,
    host: HostBridge,
    max_content_pages: usize,
    thread_count: usize,
    max_response_bytes: Option<usize>,
    js: crate::js::JsConfig,
) -> Result<CompiledRssSource> {
    let source_url = source.source_url.trim().to_string();
    let mut issues = Vec::new();
    let mut capabilities = BTreeSet::new();
    capabilities.insert(Capability::Http);
    mark_js_capabilities(
        &mut capabilities,
        &[
            source.js_lib.as_deref(),
            source.login_check_js.as_deref(),
            source.cover_decode_js.as_deref(),
        ],
    );
    push_login_url_issue(&mut issues, source.login_url.as_deref());
    if let Some(sort_url) = source
        .sort_url
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        capabilities.insert(Capability::Template);
        if sort_url.to_ascii_lowercase().starts_with("@js:")
            || sort_url.to_ascii_lowercase().starts_with("js:")
            || sort_url.contains("<js>")
            || template_contains_js(sort_url)
        {
            capabilities.insert(Capability::Js);
        }
        if crate::request::UrlSpec::parse(sort_url).web_view {
            capabilities.insert(Capability::Browser);
        }
    }
    let raw_articles = source
        .rule_articles
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let reverse = raw_articles.is_some_and(|value| value.starts_with('-'));
    let articles = raw_articles.and_then(|value| {
        let list = value
            .strip_prefix('-')
            .or_else(|| value.strip_prefix('+'))
            .unwrap_or(value)
            .trim();
        compile_opt(Some(list), "ruleArticles", &mut issues, &mut capabilities)
    });
    let next_page = source
        .rule_next_page
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("PAGE"))
        .and_then(|value| compile_opt(Some(value), "ruleNextPage", &mut issues, &mut capabilities));
    let plan = RssPlan {
        articles,
        reverse,
        next_page,
        title: compile_opt(
            source.rule_title.as_deref(),
            "ruleTitle",
            &mut issues,
            &mut capabilities,
        ),
        pub_date: compile_opt(
            source.rule_pub_date.as_deref(),
            "rulePubDate",
            &mut issues,
            &mut capabilities,
        ),
        description: compile_opt(
            source.rule_description.as_deref(),
            "ruleDescription",
            &mut issues,
            &mut capabilities,
        ),
        image: compile_opt(
            source.rule_image.as_deref(),
            "ruleImage",
            &mut issues,
            &mut capabilities,
        ),
        link: compile_opt(
            source.rule_link.as_deref(),
            "ruleLink",
            &mut issues,
            &mut capabilities,
        ),
        content: compile_opt(
            source.rule_content.as_deref(),
            "ruleContent",
            &mut issues,
            &mut capabilities,
        ),
        next_content_url: compile_opt(
            source.next_content_url.as_deref(),
            "nextContentUrl",
            &mut issues,
            &mut capabilities,
        ),
    };
    let SourceRuntimeParts {
        http,
        variables,
        cache,
    } = build_runtime_parts(
        &host,
        &source.source_url,
        source.header.as_deref(),
        source.enabled_cookie_jar,
        source.concurrent_rate.as_deref(),
        timeout,
        proxy,
        max_response_bytes,
    )?;
    let mut report =
        build_source_report(source.source_name.clone(), source_url, capabilities, issues);
    let source_projection = std::sync::Arc::new(BookSource {
        book_source_name: source.source_name.clone(),
        book_source_url: source.source_url.clone(),
        book_source_group: source.source_group.clone(),
        book_source_comment: source.source_comment.clone(),
        book_source_type: Some(source.rss_type()),
        enabled: source.enabled,
        enabled_cookie_jar: source.enabled_cookie_jar,
        header: source.header.clone(),
        js_lib: source.js_lib.clone(),
        concurrent_rate: source.concurrent_rate.clone(),
        login_url: source.login_url.clone(),
        login_ui: source.login_ui.clone(),
        login_check_js: source.login_check_js.clone(),
        cover_decode_js: source.cover_decode_js.clone(),
        variable_comment: source.variable_comment.clone(),
        ..Default::default()
    });
    let source_base = resolve_source_base(source.base_url(), "sourceUrl", &mut report.issues);
    Ok(CompiledRssSource {
        source,
        source_projection,
        runtime: SourceRuntime {
            source_base,
            http: std::sync::Arc::new(http),
            host,
            variables,
            cache,
            cancel: CancelToken::new(),
            js,
            workers: std::sync::Arc::new(crate::async_runtime::WorkerPool::new(thread_count)),
        },
        report,
        max_content_pages,
        plan,
    })
}

fn parse_review_rule(value: &serde_json::Value) -> Option<ReviewRule> {
    match value {
        serde_json::Value::Object(_) => serde_json::from_value(value.clone()).ok(),
        serde_json::Value::String(text) => serde_json::from_str(text).ok(),
        _ => None,
    }
}

fn compile_review_plan(
    rule: &ReviewRule,
    issues: &mut Vec<Issue>,
    capabilities: &mut BTreeSet<Capability>,
) -> ReviewPlan {
    let mut compile = |rule: Option<&str>, field: &str| {
        compile_opt(rule, &format!("ruleReview.{field}"), issues, capabilities)
    };
    ReviewPlan {
        rule: rule.clone(),
        summary_list: compile(rule.summary_list_rule.as_deref(), "summaryListRule"),
        summary_paragraph_index: compile(
            rule.summary_paragraph_index_rule.as_deref(),
            "summaryParagraphIndexRule",
        ),
        summary_paragraph_data: compile(
            rule.summary_paragraph_data_rule.as_deref(),
            "summaryParagraphDataRule",
        ),
        summary_count: compile(rule.summary_count_rule.as_deref(), "summaryCountRule"),
        detail_list: compile(rule.detail_list_rule.as_deref(), "detailListRule"),
        detail_id: compile(rule.detail_id_rule.as_deref(), "detailIdRule"),
        detail_avatar: compile(rule.detail_avatar_rule.as_deref(), "detailAvatarRule"),
        detail_name: compile(rule.detail_name_rule.as_deref(), "detailNameRule"),
        detail_badge: compile(rule.detail_badge_rule.as_deref(), "detailBadgeRule"),
        detail_content: compile(rule.detail_content_rule.as_deref(), "detailContentRule"),
        detail_next_page: compile(
            rule.review_detail_next_page_url.as_deref(),
            "reviewDetailNextPageUrl",
        ),
        reply_list: compile(rule.reply_list_rule.as_deref(), "replyListRule"),
        reply_id: compile(rule.reply_id_rule.as_deref(), "replyIdRule"),
        reply_avatar: compile(rule.reply_avatar_rule.as_deref(), "replyAvatarRule"),
        reply_name: compile(rule.reply_name_rule.as_deref(), "replyNameRule"),
        reply_badge: compile(rule.reply_badge_rule.as_deref(), "replyBadgeRule"),
        reply_content: compile(rule.reply_content_rule.as_deref(), "replyContentRule"),
    }
}

fn compile_search_plan(
    rule: &SearchRule,
    search_url: Option<&str>,
    issues: &mut Vec<Issue>,
    capabilities: &mut BTreeSet<Capability>,
) -> SearchPlan {
    let url = search_url
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if let Some(url) = &url {
        let lower = url.to_ascii_lowercase();
        if lower.starts_with("@js:")
            || lower.starts_with("js:")
            || lower.contains("<js>")
            || template_contains_js(url)
        {
            capabilities.insert(Capability::Js);
        }
        if crate::request::UrlSpec::parse(url).web_view {
            capabilities.insert(Capability::Browser);
        }
        capabilities.insert(Capability::Template);
    }
    let (list_rule, reverse) = split_list_prefix(rule.book_list.as_deref());
    let list = compile_opt(list_rule, "ruleSearch.bookList", issues, capabilities)
        .unwrap_or_else(RulePlan::empty);
    let fields = SearchFields {
        name: compile_opt(
            rule.name.as_deref(),
            "ruleSearch.name",
            issues,
            capabilities,
        ),
        author: compile_opt(
            rule.author.as_deref(),
            "ruleSearch.author",
            issues,
            capabilities,
        ),
        intro: compile_opt(
            rule.intro.as_deref(),
            "ruleSearch.intro",
            issues,
            capabilities,
        ),
        kind: compile_opt(
            rule.kind.as_deref(),
            "ruleSearch.kind",
            issues,
            capabilities,
        ),
        last_chapter: compile_opt(
            rule.last_chapter.as_deref(),
            "ruleSearch.lastChapter",
            issues,
            capabilities,
        ),
        update_time: compile_opt(
            rule.update_time.as_deref(),
            "ruleSearch.updateTime",
            issues,
            capabilities,
        ),
        book_url: compile_opt(
            rule.book_url.as_deref(),
            "ruleSearch.bookUrl",
            issues,
            capabilities,
        ),
        cover_url: compile_opt(
            rule.cover_url.as_deref(),
            "ruleSearch.coverUrl",
            issues,
            capabilities,
        ),
        word_count: compile_opt(
            rule.word_count.as_deref(),
            "ruleSearch.wordCount",
            issues,
            capabilities,
        ),
    };
    SearchPlan {
        url,
        list,
        fields,
        reverse,
    }
}

fn compile_info_plan(
    rule: &BookInfoRule,
    issues: &mut Vec<Issue>,
    capabilities: &mut BTreeSet<Capability>,
) -> InfoPlan {
    InfoPlan {
        init: compile_raw_rule(rule.init.as_deref()),
        name: compile_opt(
            rule.name.as_deref(),
            "ruleBookInfo.name",
            issues,
            capabilities,
        ),
        author: compile_opt(
            rule.author.as_deref(),
            "ruleBookInfo.author",
            issues,
            capabilities,
        ),
        intro: compile_opt(
            rule.intro.as_deref(),
            "ruleBookInfo.intro",
            issues,
            capabilities,
        ),
        kind: compile_opt(
            rule.kind.as_deref(),
            "ruleBookInfo.kind",
            issues,
            capabilities,
        ),
        last_chapter: compile_opt(
            rule.last_chapter.as_deref(),
            "ruleBookInfo.lastChapter",
            issues,
            capabilities,
        ),
        update_time: compile_opt(
            rule.update_time.as_deref(),
            "ruleBookInfo.updateTime",
            issues,
            capabilities,
        ),
        cover_url: compile_opt(
            rule.cover_url.as_deref(),
            "ruleBookInfo.coverUrl",
            issues,
            capabilities,
        ),
        word_count: compile_opt(
            rule.word_count.as_deref(),
            "ruleBookInfo.wordCount",
            issues,
            capabilities,
        ),
        toc_url: compile_opt(
            rule.toc_url.as_deref(),
            "ruleBookInfo.tocUrl",
            issues,
            capabilities,
        ),
        download_urls: compile_opt(
            rule.download_urls.as_deref(),
            "ruleBookInfo.downloadUrls",
            issues,
            capabilities,
        ),
    }
}

fn compile_toc_plan(
    rule: &TocRule,
    issues: &mut Vec<Issue>,
    capabilities: &mut BTreeSet<Capability>,
) -> TocPlan {
    let (list_rule, reverse) = split_list_prefix(rule.chapter_list.as_deref());
    let list = compile_opt(list_rule, "ruleToc.chapterList", issues, capabilities)
        .unwrap_or_else(RulePlan::empty);
    TocPlan {
        init: compile_raw_rule(rule.init.as_deref()),
        pre_update_js: compile_raw_rule(rule.pre_update_js.as_deref()),
        list,
        reverse,
        chapter_name: compile_opt(
            rule.chapter_name.as_deref(),
            "ruleToc.chapterName",
            issues,
            capabilities,
        ),
        chapter_url: compile_opt(
            rule.chapter_url.as_deref(),
            "ruleToc.chapterUrl",
            issues,
            capabilities,
        ),
        update_time: compile_opt(
            rule.update_time.as_deref(),
            "ruleToc.updateTime",
            issues,
            capabilities,
        ),
        is_volume: compile_opt(
            rule.is_volume.as_deref(),
            "ruleToc.isVolume",
            issues,
            capabilities,
        ),
        is_vip: compile_opt(
            rule.is_vip.as_deref(),
            "ruleToc.isVip",
            issues,
            capabilities,
        ),
        is_pay: compile_opt(
            rule.is_pay.as_deref(),
            "ruleToc.isPay",
            issues,
            capabilities,
        ),
        next_toc_url: compile_opt(
            rule.next_toc_url.as_deref(),
            "ruleToc.nextTocUrl",
            issues,
            capabilities,
        ),
    }
}

fn compile_content_plan(
    rule: &ContentRule,
    issues: &mut Vec<Issue>,
    capabilities: &mut BTreeSet<Capability>,
) -> ContentPlan {
    if rule
        .source_regex
        .as_deref()
        .map(str::trim)
        .is_some_and(|value| !value.is_empty())
    {
        capabilities.insert(Capability::Regex);
    }
    if rule
        .web_js
        .as_deref()
        .map(str::trim)
        .is_some_and(|value| !value.is_empty())
    {
        capabilities.insert(Capability::Js);
    }

    let replace_pattern = rule
        .replace_regex
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let is_js_replace = replace_pattern.is_some_and(|pattern| {
        let lower = pattern.to_ascii_lowercase();
        lower.starts_with("@js:") || lower.starts_with("js:") || lower.starts_with("<js>")
    });
    let (replace_regex, replace_js) = if is_js_replace {
        let plan = compile_opt(
            replace_pattern,
            "ruleContent.replaceRegex",
            issues,
            capabilities,
        );
        (None, plan)
    } else {
        let replace_regex = replace_pattern.and_then(|pattern| {
            capabilities.insert(Capability::Regex);
            let rule = if pattern.starts_with("##") {
                format!("content{pattern}")
            } else {
                format!("content##{pattern}")
            };
            let plan = RulePlan::compile(&rule);
            for issue in &plan.issues {
                issues.push(Issue {
                    field: "ruleContent.replaceRegex".to_string(),
                    kind: map_issue_kind(issue.kind),
                    message: issue.message.clone(),
                });
            }
            plan.transform
        });
        (replace_regex, None)
    };

    ContentPlan {
        web_js: compile_raw_rule(rule.web_js.as_deref()),
        content: compile_opt(
            rule.content.as_deref(),
            "ruleContent.content",
            issues,
            capabilities,
        ),
        sub_content: compile_opt(
            rule.sub_content.as_deref(),
            "ruleContent.subContent",
            issues,
            capabilities,
        ),
        title: compile_opt(
            rule.title.as_deref(),
            "ruleContent.title",
            issues,
            capabilities,
        ),
        next_content_url: compile_opt(
            rule.next_content_url.as_deref(),
            "ruleContent.nextContentUrl",
            issues,
            capabilities,
        ),
        replace_regex,
        replace_js,
        image_style: rule
            .image_style
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        image_decode_js: rule
            .image_decode
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        image_decode: {
            let raw = rule
                .image_decode
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty());
            match raw {
                Some(value)
                    if !value.to_ascii_lowercase().starts_with("@js:")
                        && !value.to_ascii_lowercase().starts_with("js:")
                        && !value.to_ascii_lowercase().starts_with("<js>")
                        && !value.contains("##")
                        && (value.starts_with("return ")
                            || value.starts_with("function")
                            || value.contains(';')) =>
                {
                    let script = format!("@js:{value}");
                    compile_opt(
                        Some(script.as_str()),
                        "ruleContent.imageDecode",
                        issues,
                        capabilities,
                    )
                }
                other => compile_opt(other, "ruleContent.imageDecode", issues, capabilities),
            }
        },
        pay_action: rule
            .pay_action
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        source_regex: rule
            .source_regex
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
    }
}

fn split_list_prefix(rule: Option<&str>) -> (Option<&str>, bool) {
    let Some(raw) = rule else {
        return (None, false);
    };
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('-') {
        return (Some(rest.trim_start()), true);
    }
    if let Some(rest) = trimmed.strip_prefix('+') {
        return (Some(rest.trim_start()), false);
    }
    (Some(raw), false)
}

fn compile_raw_rule(rule: Option<&str>) -> Option<RulePlan> {
    let raw = rule?.trim();
    (!raw.is_empty()).then(|| RulePlan::compile(raw))
}

fn compile_opt(
    rule: Option<&str>,
    field: &str,
    issues: &mut Vec<Issue>,
    capabilities: &mut BTreeSet<Capability>,
) -> Option<RulePlan> {
    let raw = rule?.trim();
    if raw.is_empty() {
        return None;
    }
    let plan = RulePlan::compile(raw);
    for issue in &plan.issues {
        issues.push(Issue {
            field: field.to_string(),
            kind: map_issue_kind(issue.kind),
            message: issue.message.clone(),
        });
    }
    capabilities.extend(plan.capabilities.iter().copied());
    Some(plan)
}

fn map_issue_kind(kind: RuleIssueKind) -> IssueKind {
    match kind {
        RuleIssueKind::InvalidRule => IssueKind::InvalidRule,
    }
}
