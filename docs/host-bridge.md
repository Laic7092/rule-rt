# Host capability bridge

`rule-rt` is a library, not an application. Host-owned concerns are
plugged in through `HostBridge`, attached to `Config`:

```rust
let config = Config::default()
    .with_page_caps(40, 10)
    .with_js_config(JsConfig {
        timeout: Duration::from_secs(8),
        memory_limit: 64 * 1024 * 1024,
        max_stack_size: 1024 * 1024,
    })
    .with_transport(Arc::new(MyTransport))
    .with_browser(Arc::new(MyBrowser))
    .with_variable_store(Arc::new(MyVariableStore))
    .with_cache_store(Arc::new(MyCacheStore))
    .with_cookie_store(Arc::new(MyCookieStore))
    .with_event_sink(Arc::new(MyEventSink));
let engine = Engine::new(config)?;
```

## HTTP transport

`HttpTransport::send(HttpRequest) -> Result<HttpResponse>` replaces the
built-in `reqwest` transport. The request contains method, URL, merged headers,
optional body bytes, timeout, and redirect policy. `HttpResponse` returns raw
body bytes, status, final URL, and headers.

The engine still performs source header rules, retries, charset decoding,
URL-option handling, and JS HTTP helpers through the active transport. Without
an injected `CookieStore`, custom transports own network cookie handling;
implement `cookie_header` / `set_cookie` so JS `cookie.getCookie` / `setCookie`
see the same session. With a `CookieStore`, the engine handles HTTP cookie
injection and `Set-Cookie` persistence itself.

The default path keeps using `reqwest` (rustls, cookie jar, gzip/brotli/deflate).
No `reqwest` type appears in the host bridge API.

## Persistence stores

All three stores are optional injectable traits on `HostBridge` / `Config`.
When omitted, the engine uses per-compiled-source in-memory defaults.

- `VariableStore`: namespaced `get/set/remove/list` for source variables,
  source KV, and book/chapter variables. Namespaces are stable strings such as
  `source:<sourceUrl>`, `book:<sourceUrl>:<bookUrl>`, and
  `chapter:<sourceUrl>:<chapterUrl>`. `MemoryVariableStore` is a ready
  in-memory implementation.
- `CacheStore`: namespaced `get/set(namespace, key, value, ttl)/remove/clear`.
  `MemoryCacheStore` supports capacity-bounded LRU eviction, default/explicit
  TTL, and clear. `CompiledSource` / `CompiledRssSource` also expose
  `cache_get`, `cache_set(key, value, ttl)`, and `cache_remove`.
- `CookieStore`: `cookie_header`, `set_cookie`, `clear_cookies`. When
  supplied, it replaces transport-local cookie helpers for engine HTTP and
  browser responses, injects cookies into outgoing requests, records
  `Set-Cookie` response headers, and persists sessions across compiled source
  instances. `MemoryCookieStore` is available for host use.

`CompiledSource` exposes the stable host-facing APIs for these stores:

- `source_variable` / `set_source_variable` (`source.getVariable/setVariable`)
- `source_get` / `source_put` / `source_remove` (`source.get/put`)
- `book_variable` / `set_book_variable` / `remove_book_variable`
- `chapter_variable` / `set_chapter_variable` / `remove_chapter_variable`
- `cookie_header` / `set_cookie` / `clear_cookies`
- `cache_get` / `cache_set` / `cache_remove`

`CompiledRssSource` exposes the source-variable, source KV, cookie, and cache
equivalents. These methods share the exact namespace/keys used by JS rules, so
host-side login updates and JS-side reads stay consistent. Clearing cookies
returns `false` for the default `reqwest` jar; with a `CookieStore` or a host
transport implementing `HttpTransport::clear_cookies`, it returns `true`.

Response/offline caching remains a transport concern: a custom `HttpTransport`
can serve cached/offline responses or combine with the engine cache.

## Structured events

`EventSink::emit(EngineEvent)` receives structured events for:

- HTTP requests (`http_started`, `http_finished` with method, URL, status,
  error, elapsed time)
- Browser capability calls (`browser_started`, `browser_finished`,
  `verification_code_requested`)
- JavaScript `log`/console output (`js_log`)
- Page progress (`progress` for search/explore/info/toc/content/RSS content)
- Warnings returned by review/RSS/TOC/content rule execution

Events derive `Serialize` with a tagged `type` field, so hosts can forward them
to logs, progress UI, or task orchestration. Emission is synchronous on the
calling thread and optional; an unconsumed event sink adds no queue.

## Browser capability

`BrowserCapability` covers capabilities the engine must not bundle:

- `render(BrowserRequest) -> Result<BrowserResponse>` for `webView` URL
  options and `java.webView*`
- `open(BrowserRequest)` for `java.startBrowser*` flows that may wait for user
  interaction (login/verification)
- `verification_code(image_url)` for `java.getVerificationCode`

Requests include URL, optional inline HTML, method, headers, body, optional JS
snippet, title, timeout, and `wait_for_user`. Responses provide rendered HTML,
final URL, status, headers, and cookies to apply to the source session.

Without a configured `BrowserCapability`, browser-dependent operations return a
typed `UnsupportedRule` error instead of silently degrading.

## Asynchronous WebView handshake

For UI/WebView event loops that cannot block inside `render`/`open`, configure
a `BrowserBroker` with `HostBridge::with_browser_broker` or use the built-in
`BrowserHandshakeQueue` via `with_browser_queue`. The engine generates a stable
`request_id`, submits a `BrowserHandshakeRequest`, and polls for completion
while honoring cancellation and optional `timeout_ms`.

```rust
let queue = Arc::new(BrowserHandshakeQueue::new());
let config = Config::default().with_browser_queue(queue.clone());
// Host side, on a UI thread or async bridge:
if let Some(pending) = queue.next_request_timeout(Duration::from_millis(100)) {
    queue.complete(&pending.request_id, Ok(response));
}
```

- `BrowserBroker::submit/poll/cancel` is the low-level protocol; implement it
  directly to plug into an existing async WebView framework.
- `BrowserHandshakeQueue` provides `next_request` /
  `next_request_timeout` / `complete` / `cancel` for thread-based bridges.
- `BrowserStarted` and `BrowserFinished` events include the `request_id`.
- `BrowserBroker::verification_code` can provide `java.getVerificationCode`
  results; otherwise the sync `BrowserCapability` hook is used.

## Cancellation and concurrency control

- `CancelToken` is cloneable and supports parent/child cancellation and
  cancellation-aware `sleep`. `CompiledSource::cancellation()` and
  `CompiledRssSource::cancellation()` expose source-scoped tokens;
  `with_cancel(&token, |source| ...)` adds a call-scoped token.
- Cancellation is checked before and between retries, rate-limit waits,
  pagination pages, rule-list items, and by the QuickJS interrupt handler, so
  cancelled operations return `Error::Cancelled` instead of continuing.
- `HttpRequest.cancel` and `BrowserRequest.cancel` carry the active token to
  host capabilities. The default blocking transport is stopped between
  attempts and checked before/after each request; hosts can use the token to
  abort in-flight work promptly.
- `concurrentRate` follows upstream window semantics and is shared per source
  URL across compiled instances. `TaskScope::map` runs work with bounded
  parallelism, preserves input order, fails fast on the first error, and
  propagates scope cancellation to every task.

## Media descriptors

The engine extracts and resolves media but never plays, renders, decodes, or
downloads it:

- `ContentOutcome.media`: `MediaResource { url, kind, title, headers, referer }`
  for audio (`bookSourceType=1`), image/comic (`2`), and video (`4`)
- `ContentOutcome.image_style`, `image_decode_js`, `pay_action`: host-renderer
  and purchase-flow hints from `ruleContent`
- `CompiledSource::media_config()`: source-level media hints (raw descriptors)
- `CompiledSource::decode_cover_url(cover_url)`: evaluates `coverDecodeJs` and
  returns the decoded URL; failures keep the raw URL and emit a warning
- content `imageDecode` / `imageStyle` are applied to `<img>` tags before media
  descriptors are extracted
- `CompiledSource::download_resources(book)`: file-source (`3`) descriptors from
  resolved `downloadUrls`
- `CompiledSource::fetch_bytes(url)`: fetches raw bytes through the active
  transport (including source headers/cookies) when the host wants the engine to
  perform the request

## Replace rules and imports

- `Engine::replace_text` / `apply_replace_rules(text, rules, context, target)`:
  pure Legado `ReplaceRule` evaluation (scope/order/disabled filtering, plain
  and regex replacements, `@js:` script replacements, protected media markers,
  and QuickJS fallback for Java regex syntax). The host decides when to apply
  the result; caching/display policy stays host-owned.
- `Engine::import_text` / `parse_share_text` / `decode_bytes` /
  `split_sources`: side-effect-free parsing of share links, base64/data URLs,
  gzip payloads, and mixed JSON into book sources, RSS sources, and replace
  rules. The engine never fetches remote import URLs or writes a source
  registry; the host fetches bytes through its transport if needed.

## Pagination and JavaScript governance

- `Config::with_page_caps(max_toc_pages, max_content_pages)` overrides the
  default 40 TOC / 10 content page caps used by the book and RSS pipelines;
  hitting a cap still sets `truncated` and returns a warning.
- `Config::with_js_config(JsConfig)` sets the per-evaluation wall-clock
  timeout, QuickJS memory limit, and native stack size. Cancellation remains
  an independent interrupt source.
- `ruleToc.formatJs` runs per chapter after TOC parsing with upstream
  bindings (`index` 1-based, `title`, `chapter`, `gInt`); returned strings
  replace chapter titles, while failures become `toc` warnings without
  aborting the list.

## Cargo features

- `http` (default): built-in `reqwest` transport. Disable it for hosts that
  always inject an `HttpTransport`; requests without one return an explicit
  unsupported error.
- `js` (default): embedded QuickJS sandbox. Disable it for native-only builds;
  JavaScript-dependent rules return an explicit unsupported error.

## RSS pipeline

`Engine::compile_rss_json` / `compile_rss` compile an upstream `RssSource`
into `CompiledRssSource`. It exposes `sort_entries()`, `articles()`,
`articles_for_entry()`, and `content(article)`. When `ruleArticles` is empty,
the built-in parser extracts RSS `item` / Atom `entry` fields from XML; when
rules are present, list and field rules run through the same native/JS rule
core. `ruleNextPage` supports both explicit URLs and the literal `PAGE`
marker, and `nextContentUrl` follows pagination while keeping image/video
RSS sources on their single media URL contract.

## Review pipeline

When `ruleReview` is present, `CompiledSource` exposes
`review_rule()`, `review_summary()` / `review_summary_from_body()`,
`review_detail()` / `review_detail_from_body()`, and
`review_replies_from_body()`. Detail parsing understands the JSON content
protocol (`text`, `img`, `audio`, `time`, `replyToId`, `replyToName`,
`likeCount`, `replyCount`), resolves media/avatar URLs, preserves 64-bit
numeric IDs, and returns per-rule warnings instead of dropping failures
silently. Vote/post/delete URLs remain host action templates.

## Pipeline additions

`CompiledSource::explore_entries()` parses JSON-array or `title::url` explore
categories, including JS-produced category lists. `explore(entry, page)` runs
the explore rule with the selected category URL, page templates, and URL
options through the same search/parse pipeline.
