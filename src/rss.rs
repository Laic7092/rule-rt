use std::collections::{HashMap, HashSet};

use url::Url;

use crate::compile::CompiledRssSource;
use crate::dom::{Item, ParsedBody};
use crate::error::{Error, Result};
use crate::host::BrowserRequest;
use crate::js::{JsInput, RuntimeGuard, RuntimeState};
use crate::request::{base_origin_string, encode_url_query, UrlSpec};
use crate::rule::{render_url_rule, RulePlan};
use crate::spec::{ExploreEntry, RssArticle, RssFeed};

impl CompiledRssSource {
    /// RSS source-scoped cancellation token.
    pub fn cancellation(&self) -> crate::CancelToken {
        self.cancel.clone()
    }

    /// Run a closure with an additional cancellation token for this call only.
    pub fn with_cancel<T>(
        &self,
        token: &crate::CancelToken,
        f: impl FnOnce(&Self) -> Result<T>,
    ) -> Result<T> {
        let _guard = crate::cancel::enter(token.clone());
        token.check()?;
        f(self)
    }

    /// Current Legado RSS source variable.
    pub fn source_variable(&self) -> Option<String> {
        self.variables.get(
            &crate::store::source_namespace(&self.source.source_url),
            "__source_variable",
        )
    }

    /// Set the Legado RSS source variable.
    pub fn set_source_variable(&self, value: &str) {
        self.variables.set(
            &crate::store::source_namespace(&self.source.source_url),
            "__source_variable",
            value,
        );
    }

    /// Read a source key/value entry (source.get(key)).
    pub fn source_get(&self, key: &str) -> Option<String> {
        self.variables.get(
            &crate::store::source_namespace(&self.source.source_url),
            &format!("__source_kv:{key}"),
        )
    }

    /// Write a source key/value entry (source.put(key, value)).
    pub fn source_put(&self, key: &str, value: &str) {
        self.variables.set(
            &crate::store::source_namespace(&self.source.source_url),
            &format!("__source_kv:{key}"),
            value,
        );
    }

    /// Remove a source key/value entry.
    pub fn source_remove(&self, key: &str) -> bool {
        self.variables.remove(
            &crate::store::source_namespace(&self.source.source_url),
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
        self.cache.get(
            &crate::store::source_namespace(&self.source.source_url),
            key,
        )
    }

    /// Write a source-scoped cache entry with an optional TTL.
    pub fn cache_set(&self, key: &str, value: &str, ttl: Option<std::time::Duration>) {
        self.cache.set(
            &crate::store::source_namespace(&self.source.source_url),
            key,
            value,
            ttl,
        );
    }

    /// Remove a source-scoped cache entry.
    pub fn cache_remove(&self, key: &str) -> bool {
        self.cache.remove(
            &crate::store::source_namespace(&self.source.source_url),
            key,
        )
    }

    pub fn source(&self) -> &crate::spec::RssSource {
        &self.source
    }

    pub fn report(&self) -> &crate::compile::CompileReport {
        &self.report
    }

    pub fn base_url(&self) -> Result<Url> {
        Ok(self.source_base.clone())
    }

    fn runtime(&self, key: Option<&str>, page: i32, article: Option<&RssArticle>) -> RuntimeGuard {
        RuntimeState {
            http: self.http.clone(),
            host: self.host.clone(),
            source: self.source_projection.clone(),
            variables: self.variables.clone(),
            cache: self.cache.clone(),
            key: key.map(str::to_string),
            page,
            book: None,
            chapter: None,
            rss_article: article.cloned(),
            cancel: self.cancel.clone(),
            js: self.js.clone(),
        }
        .enter()
    }

    fn operation_vars(
        &self,
        key: Option<&str>,
        page: i32,
        article: Option<&RssArticle>,
    ) -> HashMap<String, String> {
        let mut vars = HashMap::new();
        for (name, value) in self
            .variables
            .list(&crate::store::source_namespace(&self.source.source_url))
        {
            if !name.starts_with("__") {
                vars.insert(name, value);
            }
        }
        if let Some(key) = key {
            vars.insert("key".to_string(), key.to_string());
            vars.insert("searchKey".to_string(), key.to_string());
        }
        vars.insert("page".to_string(), page.to_string());
        if let Some(article) = article {
            vars.insert("title".to_string(), article.title.clone());
            vars.insert("link".to_string(), article.link.clone());
            vars.insert("origin".to_string(), article.origin.clone());
            vars.insert("sort".to_string(), article.sort.clone());
            vars.insert(
                "pubDate".to_string(),
                article.pub_date.clone().unwrap_or_default(),
            );
            vars.insert(
                "description".to_string(),
                article.description.clone().unwrap_or_default(),
            );
            vars.insert(
                "content".to_string(),
                article.content.clone().unwrap_or_default(),
            );
            vars.insert(
                "image".to_string(),
                article.image.clone().unwrap_or_default(),
            );
            vars.insert("url".to_string(), article.link.clone());
            vars.insert("baseUrl".to_string(), article.link.clone());
            if let Some(variable) = article.variable.as_deref() {
                if let Ok(serde_json::Value::Object(map)) =
                    serde_json::from_str::<serde_json::Value>(variable)
                {
                    for (name, value) in map {
                        let value = match value {
                            serde_json::Value::String(text) => text,
                            other => other.to_string(),
                        };
                        vars.insert(name, value);
                    }
                }
            }
        }
        vars
    }

    fn apply_puts(
        &self,
        rule: &RulePlan,
        item: &Item<'_>,
        base_url: &str,
        vars: &mut HashMap<String, String>,
    ) -> Result<()> {
        for (key, put_rule) in &rule.puts {
            crate::cancel::check()?;
            let plan = RulePlan::compile(put_rule);
            let value = plan.eval_string(item, base_url, vars)?.unwrap_or_default();
            vars.insert(key.clone(), value);
        }
        Ok(())
    }

    fn eval_field(
        &self,
        rule: &Option<RulePlan>,
        item: &Item<'_>,
        base_url: &str,
        vars: &mut HashMap<String, String>,
    ) -> Result<Option<String>> {
        let Some(rule) = rule else {
            return Ok(None);
        };
        crate::cancel::check()?;
        self.apply_puts(rule, item, base_url, vars)?;
        Ok(rule
            .eval_string(item, base_url, vars)?
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty()))
    }

    fn eval_on_body(
        &self,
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
        self.apply_puts(rule, &item, base_url, vars)?;
        Ok(rule
            .eval_string(&item, base_url, vars)?
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty()))
    }

    fn field_base(&self, final_url: &str) -> Url {
        if self.source.load_with_base_url.unwrap_or(true) {
            return self.source_base.clone();
        }
        Url::parse(final_url).unwrap_or_else(|_| self.source_base.clone())
    }

    fn fetch_url(
        &self,
        raw_url: &str,
        base: &Url,
        vars: &HashMap<String, String>,
    ) -> Result<crate::http::Fetched> {
        crate::cancel::check()?;
        let spec = UrlSpec::parse(raw_url.trim());
        let mut url = resolve_url(base, &spec.url);
        let origin_base = base_origin_string(&url);
        if let Some(script) = spec.js.as_deref() {
            let output =
                crate::js::eval_js(script, &JsInput::Text(url.clone()), &origin_base, vars)?;
            let output = output.trim();
            if !output.is_empty() {
                url = resolve_url(base, output);
            }
        }
        let url = encode_url_query(&url, spec.charset.as_deref());
        let method = spec.method.clone().unwrap_or_else(|| "GET".to_string());
        let mut headers = spec.headers.clone();
        let body = crate::request::encode_form_body_for_charset(
            &method,
            spec.body.as_deref(),
            &mut headers,
            spec.charset.as_deref(),
        );
        crate::cancel::check()?;
        let raw_hex = spec.response_type.is_some();
        let mut fetched = if spec.web_view {
            if !self.host.has_browser() {
                return Err(Error::UnsupportedRule {
                    rule: "webView".to_string(),
                    reason: "webView requests require a host BrowserCapability or BrowserBroker"
                        .to_string(),
                });
            }
            crate::cancel::check()?;
            self.http.acquire_rate_limit()?;
            crate::cancel::check()?;
            let mut browser_headers = self.http.request_headers_for(&url);
            browser_headers.extend(headers.clone());
            let response = crate::browser::browser_request(
                &self.host,
                Some(self.source.source_url.clone()),
                BrowserRequest {
                    url: url.clone(),
                    method: Some(method.clone()),
                    headers: browser_headers,
                    body: body.clone(),
                    script: spec.web_js.clone(),
                    timeout_ms: spec.timeout_ms,
                    cancel: crate::cancel::current(),
                    ..Default::default()
                },
                false,
            )?;
            crate::cancel::check()?;
            let final_url = if response.final_url.trim().is_empty() {
                url
            } else {
                response.final_url
            };
            for cookie in &response.cookies {
                self.http.cookie_set(&final_url, cookie);
            }
            crate::http::Fetched {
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
            self.http.request_options(
                &method,
                &url,
                &headers,
                body.as_deref(),
                crate::http::RequestOptions {
                    retry: spec.retry,
                    timeout_ms: spec.timeout_ms,
                    forced_charset: spec.charset.as_deref(),
                    follow_redirects: spec.follow_redirects,
                    raw_hex,
                },
            )?
        };
        crate::cancel::check()?;
        let login_warnings = self.apply_login_check(&mut fetched, vars)?;
        if !login_warnings.is_empty() {
            fetched.warnings.extend(login_warnings);
            crate::event::warnings(
                &self.host,
                "loginCheckJs",
                &self.source.source_url,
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

    fn apply_login_check(
        &self,
        fetched: &mut crate::http::Fetched,
        vars: &HashMap<String, String>,
    ) -> Result<Vec<String>> {
        let Some(script) = self
            .source_projection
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

    /// Evaluate `coverDecodeJs` for an RSS source. A broken script keeps the
    /// raw URL and reports a warning event.
    pub fn decode_cover_url(&self, cover_url: &str) -> Result<String> {
        let raw = cover_url.trim();
        if raw.is_empty() {
            return Ok(String::new());
        }
        let Some(script) = self
            .source_projection
            .cover_decode_js
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return Ok(raw.to_string());
        };
        let _runtime = self.runtime(None, 1, None);
        let vars = self.operation_vars(None, 1, None);
        let script = crate::rule::extract_js_script(script).unwrap_or_else(|| script.to_string());
        match crate::js::eval_js(
            &script,
            &JsInput::Text(raw.to_string()),
            self.source_projection.book_source_url.trim(),
            &vars,
        ) {
            Ok(output) if !output.trim().is_empty() => Ok(output.trim().to_string()),
            Ok(_) => Ok(raw.to_string()),
            Err(Error::Cancelled) => Err(Error::Cancelled),
            Err(error) => {
                let warning = format!("coverDecodeJs failed, keeping the raw url: {error}");
                crate::event::warnings(
                    &self.host,
                    "coverDecodeJs",
                    &self.source.source_url,
                    &[warning],
                );
                Ok(raw.to_string())
            }
        }
    }

    /// Parse the RSS source `sortUrl` into category entries.
    pub fn sort_entries(&self) -> Result<Vec<ExploreEntry>> {
        let _runtime = self.runtime(None, 1, None);
        crate::cancel::check()?;
        let configured = self.source.sort_url.as_deref().unwrap_or("");
        let resolved = self.resolve_sort_url_value(configured)?;
        let text = resolved.unwrap_or_default();
        let trimmed = text.trim();
        if trimmed.starts_with('[') {
            let value = crate::json_lenient::parse_lenient_json(trimmed)?;
            return serde_json::from_value(value).map_err(Error::from);
        }
        Ok(parse_rss_sort_entries(
            trimmed,
            self.source.source_url.trim(),
        ))
    }

    fn resolve_sort_url_value(&self, configured: &str) -> Result<Option<String>> {
        let eval = |script: &str| -> Result<Option<String>> {
            if script.trim().is_empty() {
                return Ok(None);
            }
            match crate::js::eval_js(
                script,
                &JsInput::Text(String::new()),
                self.source.source_url.trim(),
                &HashMap::new(),
            ) {
                Ok(value) => Ok(Some(value)),
                Err(Error::Cancelled) => Err(Error::Cancelled),
                Err(_) => Ok(None),
            }
        };
        if let Some(script) = configured.strip_prefix("@js:") {
            return eval(script);
        }
        if let Some(rest) = configured.strip_prefix("<js>") {
            let Some(close) = rest.rfind("</js>") else {
                return Ok(None);
            };
            return eval(&rest[..close]);
        }
        Ok(Some(configured.to_string()))
    }

    pub fn articles(
        &self,
        sort_name: &str,
        sort_url: &str,
        page: i32,
        key: Option<&str>,
    ) -> Result<RssFeed> {
        let _runtime = self.runtime(key, page, None);
        crate::cancel::check()?;
        let mut vars = self.operation_vars(key, page, None);
        let rendered = render_url_rule(sort_url, self.source.source_url.trim(), &vars)?;
        let target = resolve_url(&self.source_base, &rendered);
        if target.trim().is_empty() {
            return Err(Error::Url("empty sortUrl".to_string()));
        }
        let fetched = self.fetch_url(&target, &self.source_base, &vars)?;
        let field_base = self.field_base(&fetched.final_url);
        let body = ParsedBody::parse(&fetched.body);
        let mut warnings = fetched.warnings.clone();

        let Some(list_rule) = self.plan.articles.as_ref() else {
            let articles = parse_default_feed(&fetched.body, sort_name, &self.source.source_url)?;
            return Ok(RssFeed {
                articles,
                next_url: None,
                truncated: false,
                warnings,
            });
        };

        let root_item = body_root_item(&body);
        self.apply_puts(list_rule, &root_item, field_base.as_str(), &mut vars)?;
        let items = list_rule.select_list(&body, field_base.as_str(), &vars)?;
        let rule_next_page = self
            .source
            .rule_next_page
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let next_url = match rule_next_page {
            Some(value) if value.eq_ignore_ascii_case("PAGE") => Some(target.clone()),
            Some(_) => {
                let raw = self
                    .eval_on_body(&self.plan.next_page, &body, field_base.as_str(), &mut vars)?
                    .unwrap_or_default();
                let resolved = resolve_url(&field_base, &raw);
                (!resolved.is_empty()).then_some(resolved)
            }
            None => None,
        };

        let stored_variable = {
            let mut map = serde_json::Map::new();
            for (name, value) in &vars {
                if !matches!(name.as_str(), "key" | "searchKey" | "page") {
                    map.insert(name.clone(), serde_json::Value::String(value.clone()));
                }
            }
            (!map.is_empty()).then(|| serde_json::Value::Object(map).to_string())
        };

        let mut articles = Vec::new();
        for item in &items {
            crate::cancel::check()?;
            let mut article = RssArticle {
                origin: self.source.source_url.clone(),
                sort: sort_name.to_string(),
                group: "默认分组".to_string(),
                article_type: self.source.rss_type(),
                variable: stored_variable.clone(),
                ..Default::default()
            };
            let mut item_vars = vars.clone();
            let title = {
                let _article_runtime = self.runtime(key, page, Some(&article));
                self.eval_field(&self.plan.title, item, field_base.as_str(), &mut item_vars)?
            }
            .unwrap_or_default();
            article.title = title;
            if article.title.trim().is_empty() {
                continue;
            }
            let pub_date = {
                let _article_runtime = self.runtime(key, page, Some(&article));
                self.eval_field(
                    &self.plan.pub_date,
                    item,
                    field_base.as_str(),
                    &mut item_vars,
                )?
            };
            article.pub_date = pub_date;
            let description = {
                let _article_runtime = self.runtime(key, page, Some(&article));
                self.eval_field(
                    &self.plan.description,
                    item,
                    field_base.as_str(),
                    &mut item_vars,
                )?
            };
            article.description = description;
            let raw_image = {
                let _article_runtime = self.runtime(key, page, Some(&article));
                match self.eval_field(&self.plan.image, item, field_base.as_str(), &mut item_vars) {
                    Ok(value) => value,
                    Err(error) => {
                        if matches!(error, Error::Cancelled) {
                            return Err(error);
                        }
                        warnings.push(format!("ruleImage: {error}"));
                        None
                    }
                }
            };
            if let Some(raw_image) = raw_image {
                let image = resolve_url(&self.source_base, &raw_image);
                if !image.is_empty() {
                    let image = self.decode_cover_url(&image).unwrap_or(image);
                    article.image = Some(image);
                }
            }
            let raw_link = {
                let _article_runtime = self.runtime(key, page, Some(&article));
                self.eval_field(&self.plan.link, item, field_base.as_str(), &mut item_vars)?
            }
            .unwrap_or_default();
            article.link = resolve_url(&field_base, &raw_link);
            item_vars.insert("title".to_string(), article.title.clone());
            item_vars.insert("link".to_string(), article.link.clone());
            articles.push(article);
        }
        if self.plan.reverse {
            articles.reverse();
        }
        crate::cancel::check()?;
        crate::event::warnings(
            &self.host,
            "rss_articles",
            &self.source.source_url,
            &warnings,
        );
        Ok(RssFeed {
            articles,
            next_url,
            truncated: false,
            warnings,
        })
    }

    pub fn articles_for_entry(
        &self,
        entry: &ExploreEntry,
        page: i32,
        key: Option<&str>,
    ) -> Result<RssFeed> {
        let url = entry
            .url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(entry.title.as_str());
        self.articles(&entry.title, url, page, key)
    }

    pub fn content(&self, article: &RssArticle) -> Result<String> {
        crate::cancel::check()?;
        if self.plan.content.is_none() {
            return Ok(article
                .content
                .clone()
                .filter(|value| !value.trim().is_empty())
                .or_else(|| {
                    article
                        .description
                        .clone()
                        .filter(|value| !value.trim().is_empty())
                })
                .unwrap_or_default());
        }
        let _runtime = self.runtime(None, 1, Some(article));
        let mut vars = self.operation_vars(None, 1, Some(article));
        let first_url = resolve_url(&self.source_base, &article.link);
        if first_url.trim().is_empty() {
            return Err(Error::Url("empty RSS article link".to_string()));
        }
        let mut texts = Vec::new();
        let mut visited = HashSet::new();
        let first = self.fetch_url(&first_url, &self.source_base, &vars)?;
        let first_base = self.field_base(&first.final_url);
        visited.insert(first.final_url.clone());
        let (text, next_urls) =
            self.analyze_content_page(article, &first.body, first_base.as_str(), true, &mut vars)?;
        texts.push(text);

        let media_contract = self.source.rss_type() != 0 || article.article_type != 0;
        if !media_contract && !next_urls.is_empty() {
            if next_urls.len() == 1 {
                let mut current = next_urls[0].clone();
                while !current.is_empty() && visited.insert(current.clone()) {
                    crate::cancel::check()?;
                    if texts.len() >= self.max_content_pages {
                        break;
                    }
                    let fetched = self.fetch_url(&current, &self.source_base, &vars)?;
                    crate::event::progress(
                        &self.host,
                        "rss_content",
                        &self.source.source_url,
                        Some(texts.len() as i32 + 1),
                    );
                    let base = self.field_base(&fetched.final_url);
                    visited.insert(fetched.final_url.clone());
                    let (text, next) = self.analyze_content_page(
                        article,
                        &fetched.body,
                        base.as_str(),
                        true,
                        &mut vars,
                    )?;
                    texts.push(text);
                    current = next.first().cloned().unwrap_or_default();
                }
            } else {
                for next in next_urls {
                    crate::cancel::check()?;
                    if texts.len() >= self.max_content_pages {
                        break;
                    }
                    let fetched = self.fetch_url(&next, &self.source_base, &vars)?;
                    let base = self.field_base(&fetched.final_url);
                    let (text, _) = self.analyze_content_page(
                        article,
                        &fetched.body,
                        base.as_str(),
                        false,
                        &mut vars,
                    )?;
                    texts.push(text);
                }
            }
        }
        Ok(texts.join("\n"))
    }

    fn analyze_content_page(
        &self,
        article: &RssArticle,
        html: &str,
        base_url: &str,
        get_next_page_url: bool,
        vars: &mut HashMap<String, String>,
    ) -> Result<(String, Vec<String>)> {
        let body = ParsedBody::parse(html);
        let text = self
            .eval_on_body(&self.plan.content, &body, base_url, vars)?
            .unwrap_or_default();
        let mut next_urls = Vec::new();
        let media_contract = self.source.rss_type() != 0 || article.article_type != 0;
        if get_next_page_url && !media_contract {
            if let Some(rule) = self.plan.next_content_url.as_ref() {
                let root = body_root_item(&body);
                let base = Url::parse(base_url).unwrap_or_else(|_| self.source_base.clone());
                self.apply_puts(rule, &root, base_url, vars)?;
                let raw_values = rule.eval_string_list(&root, base_url, vars)?;
                for raw in raw_values {
                    for line in raw.lines() {
                        let line = line.trim();
                        if line.is_empty() {
                            continue;
                        }
                        let resolved = resolve_url(&base, line);
                        if !resolved.is_empty() && !next_urls.contains(&resolved) {
                            next_urls.push(resolved);
                        }
                    }
                }
            }
        }
        Ok((text, next_urls))
    }
}

fn parse_rss_sort_entries(value: &str, source_url: &str) -> Vec<ExploreEntry> {
    let mut entries = Vec::new();
    for chunk in value.split("&&") {
        for item in chunk.lines() {
            let item = item.trim();
            if item.is_empty() {
                continue;
            }
            let Some((title, url)) = item.split_once("::") else {
                continue;
            };
            let title = title.trim();
            let url = url.trim();
            if url.is_empty() {
                continue;
            }
            entries.push(ExploreEntry {
                title: title.to_string(),
                url: Some(url.to_string()),
                ..Default::default()
            });
        }
    }
    if entries.is_empty() {
        entries.push(ExploreEntry {
            title: String::new(),
            url: Some(source_url.to_string()),
            ..Default::default()
        });
    }
    entries
}

fn resolve_url(base: &Url, value: &str) -> String {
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
    if Url::parse(value).is_ok() {
        return value.to_string();
    }
    base.join(value)
        .map(|url| url.to_string())
        .unwrap_or_else(|_| value.to_string())
}

fn body_root_item(body: &ParsedBody) -> Item<'_> {
    match body {
        ParsedBody::Html(doc) => Item::Element(doc.root_element()),
        ParsedBody::Json(value) => Item::Json(value),
        ParsedBody::Text(text) => Item::Text(std::borrow::Cow::Borrowed(text.as_str())),
    }
}

fn default_feed_article(sort_name: &str, source_url: &str) -> RssArticle {
    RssArticle {
        origin: source_url.to_string(),
        sort: sort_name.to_string(),
        group: "默认分组".to_string(),
        ..Default::default()
    }
}

fn parse_default_feed(body: &str, sort_name: &str, source_url: &str) -> Result<Vec<RssArticle>> {
    let package = sxd_document::parser::parse(body).map_err(|error| Error::InvalidRule {
        rule: "RSS XML".to_string(),
        reason: error.to_string(),
    })?;
    let document = package.as_document();
    let root = document.root();

    fn element_text(element: sxd_document::dom::Element<'_>) -> String {
        let mut out = String::new();
        for child in element.children() {
            match child {
                sxd_document::dom::ChildOfElement::Element(child) => {
                    out.push_str(&element_text(child));
                }
                sxd_document::dom::ChildOfElement::Text(text) => out.push_str(text.text()),
                _ => {}
            }
        }
        out
    }

    fn first_image_src(html: &str) -> Option<String> {
        static IMG: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        let regex = IMG.get_or_init(|| {
            regex::Regex::new(r#"(?i)<img\b[^>]*\bsrc\s*=\s*["']([^"']+)["']"#)
                .expect("valid image regex")
        });
        regex
            .captures(html)
            .and_then(|captures| captures.get(1))
            .map(|m| m.as_str().trim().to_string())
            .filter(|value| !value.is_empty())
    }

    let mut articles = Vec::new();
    fn process_element(
        child: sxd_document::dom::Element<'_>,
        sort_name: &str,
        source_url: &str,
        articles: &mut Vec<RssArticle>,
    ) {
        let local = child.name().local_part().to_ascii_lowercase();
        if local == "item" || local == "entry" {
            let mut article = default_feed_article(sort_name, source_url);
            for field in child.children() {
                let sxd_document::dom::ChildOfElement::Element(field) = field else {
                    continue;
                };
                let field_name = field.name().local_part().to_ascii_lowercase();
                match field_name.as_str() {
                    "title" => {
                        let text = element_text(field);
                        let text = text.trim();
                        if !text.is_empty() {
                            article.title = text.to_string();
                        }
                    }
                    "link" => {
                        let text = element_text(field);
                        let mut link = text.trim().to_string();
                        if link.is_empty() {
                            if let Some(href) = field.attribute_value("href") {
                                link = href.trim().to_string();
                            }
                        }
                        if !link.is_empty() && article.link.is_empty() {
                            article.link = link;
                        }
                    }
                    "thumbnail" => {
                        if let Some(url) = field.attribute_value("url") {
                            let url = url.trim();
                            if !url.is_empty() {
                                article.image = Some(url.to_string());
                            }
                        }
                    }
                    "enclosure" => {
                        let kind = field.attribute_value("type").unwrap_or_default();
                        if kind.to_ascii_lowercase().contains("image/") {
                            if let Some(url) = field.attribute_value("url") {
                                let url = url.trim();
                                if !url.is_empty() {
                                    article.image = Some(url.to_string());
                                }
                            }
                        }
                    }
                    "description" | "summary" => {
                        let text = element_text(field);
                        let text = text.trim();
                        if article.description.is_none() {
                            article.description = Some(text.to_string());
                        }
                        if article.image.is_none() {
                            article.image = first_image_src(text);
                        }
                    }
                    "encoded" | "content" => {
                        let text = element_text(field);
                        let text = text.trim();
                        if !text.is_empty() {
                            article.content = Some(text.to_string());
                            if article.image.is_none() {
                                article.image = first_image_src(text);
                            }
                        }
                    }
                    "pubdate" | "published" | "updated" | "time" => {
                        let text = element_text(field);
                        let text = text.trim();
                        if !text.is_empty() {
                            article.pub_date = Some(text.to_string());
                        }
                    }
                    _ => {}
                }
            }
            articles.push(article);
        } else {
            for nested in child.children() {
                if let sxd_document::dom::ChildOfElement::Element(nested) = nested {
                    process_element(nested, sort_name, source_url, articles);
                }
            }
        }
    }
    for child in root.children() {
        if let sxd_document::dom::ChildOfRoot::Element(element) = child {
            process_element(element, sort_name, source_url, &mut articles);
        }
    }
    Ok(articles)
}
