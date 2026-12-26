# Host capability bridge

`rule-rt` is a library, not an application. Host-owned concerns are plugged in
through `HostBridge`, attached to `Config`:

```rust
let config = Config::default()
    .with_page_caps(40, 10)
    .with_js_config(JsConfig {
        timeout: Duration::from_secs(8),
        memory_limit: 64 * 1024 * 1024,
        max_stack_size: 1024 * 1024,
    })
    .with_transport(Arc::new(MyAsyncTransport))
    .with_browser(Arc::new(MyAsyncBrowser))
    .with_variable_store(Arc::new(MyVariableStore))
    .with_cache_store(Arc::new(MyCacheStore))
    .with_cookie_store(Arc::new(MyCookieStore))
    .with_event_sink(Arc::new(MyEventSink));
let engine = Engine::new(config)?;
```

## Async HTTP transport

`HttpTransport::send` is callback-based and must return immediately:

```rust
pub trait HttpTransport: Send + Sync {
    fn send(&self, request: HttpRequest, done: HttpCompletion);
    // optional cookie helpers: cookie_header / set_cookie / clear_cookies
}
```

`HttpCompletion = Box<dyn FnOnce(Result<HttpResponse>) + Send + 'static>`.
The host starts/enqueues the request and invokes `done` later from its async
runtime or event loop. It must not block inside `send`. `HttpRequest` contains
method, URL, merged headers, optional body bytes, timeout, redirect policy,
cancellation token, and an optional `maxResponseBytes` streaming hint.

The engine performs source header rules, retries, charset decoding, URL-option
handling, and JS HTTP helpers through the active transport. Without an injected
`CookieStore`, custom transports own network cookie handling; implement
`cookie_header` / `set_cookie` so JS `cookie.getCookie` / `setCookie` see the
same session. With a `CookieStore`, the engine handles HTTP cookie injection
and `Set-Cookie` persistence itself.

The effective request timeout is a total budget shared by all retry attempts and
retry waits. When it expires the engine returns `Error::Timeout`
(`code = "timeout"`). `HttpRequest.cancel` is the active cancellation token;
hosts can honor it for in-flight aborts. `HttpRequest.timeout` is the remaining
part of that budget when the request is sent.

The default path uses asynchronous `reqwest` (rustls, async cookie jar,
gzip/brotli/deflate decoded by the engine) and callback completion. No `reqwest`
type appears in the host bridge API.

## Browser capability

`BrowserCapability` is the asynchronous counterpart for WebView/login flows:

```rust
pub trait BrowserCapability: Send + Sync {
    fn render(&self, request: BrowserRequest, done: BrowserCompletion);
    fn open(&self, request: BrowserRequest, done: BrowserCompletion) {
        self.render(request, done);
    }
    fn verification_code(&self, image_url: &str, done: VerificationCompletion) {
        done(Err(Error::UnsupportedRule { /* ... */ }));
    }
}
```

- `render` handles `webView` URL options and `java.webView*`
- `open` handles `java.startBrowser*` flows that may wait for user interaction
- `verification_code` supplies `java.getVerificationCode`

Each method returns immediately and completes later through its callback. There
is no polling broker. Requests include URL, optional inline HTML, method,
headers, body, optional JS snippet, title, timeout, `wait_for_user`, and a
cancellation token. Responses provide rendered HTML, final URL, status, headers,
and cookies. Browser responses go through the same `max_response_bytes` limit as
HTTP bodies. Without a configured `BrowserCapability`, browser-dependent
operations return a typed `UnsupportedRule` error.

## Async sessions and callbacks

`SourceSession` and `RssSession` launch typed engine operations without blocking
the host:

```rust
let session = SourceSession::new(compiled);
let (tx, rx) = std::sync::mpsc::sync_channel(1);
let handle = session.search("rust", 1, move |result| {
    // Completion callback, called from an engine worker thread. Bridge it to
    // your event loop / Promise / Future with a channel or callback adapter.
    let _ = tx.send(result);
})?;
// `search` returns immediately; the host event loop stays free.
// Optional cancellation:
handle.cancel();
let books = rx.recv_timeout(Duration::from_secs(15))??;
```

Operations run on the source's bounded worker pool (`Config::thread_count`).
`SourceSession` covers `explore_entries`, `explore`, `search`, `info`, `toc`,
`toc_outcome`, `content`, `content_outcome`, `decode_cover_url`, `fetch_bytes`,
`download_resources`, and `spawn` for custom operations. `RssSession` has the
RSS equivalents. `OperationHandle` is cloneable and exposes `cancel`, `token`,
and `is_cancelled`; dropping it does not cancel the operation.

The synchronous `CompiledSource` / `CompiledRssSource` methods and CLI commands
remain available for tools and tests; they internally wait on the same
callback-based I/O and therefore never require host polling.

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
- `CookieStore`: `cookie_header`, `set_cookie`, `clear_cookies`. When supplied,
  it replaces transport-local cookie helpers for engine HTTP and browser
  responses, injects cookies into outgoing requests, records `Set-Cookie`
  response headers, and persists sessions across compiled source instances.
  `MemoryCookieStore` is available for host use and enforces basic RFC 6265
  `Domain`, `Path`, `Secure`, replacement, and deletion semantics.

`CompiledSource` exposes stable host-facing APIs for these stores:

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
worker thread that produced the event and optional; an unconsumed event sink
adds no queue.

## Cancellation and concurrency control

- `CancelToken` is cloneable and supports parent/child cancellation and
  cancellation-aware `sleep`. `CompiledSource::cancellation()` and
  `CompiledRssSource::cancellation()` expose source-scoped tokens;
  `with_cancel(&token, |source| ...)` adds a call-scoped token.
- `OperationHandle::cancel` cancels a `SourceSession`/`RssSession` operation.
- Cancellation is checked before and between retries, rate-limit waits,
  pagination pages, rule-list items, async HTTP waits, and by the QuickJS
  interrupt handler, so cancelled operations return `Error::Cancelled`.
- `HttpRequest.cancel` and `BrowserRequest.cancel` carry the active token to
  host capabilities. Built-in async `reqwest` checks cancellation between body
  chunks; host transports can honor `HttpRequest.cancel` directly.
- Native JS `legado.fetch` / `legado.http.*` are genuinely concurrent: each call
  starts an independent engine worker HTTP job and returns a Promise. Engine
  worker threads wait on host callbacks, while the host never blocks or polls.
- Built-in `reqwest` redirects are capped at `net_core::MAX_REDIRECTS` (10).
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
  rules. Legacy book sources are also converted into native JS in
  `Imported.book_scripts`. The engine never fetches remote import URLs or
  writes a source registry; the host fetches bytes through its transport if
  needed.

## Pagination and JavaScript governance

- `Config::with_page_caps(max_toc_pages, max_content_pages)` overrides the
  default 40 TOC / 10 content page caps used by the book and RSS pipelines;
  hitting a cap still sets `truncated` and returns a warning.
- `Config::with_js_config(JsConfig)` sets the per-evaluation wall-clock
  timeout, QuickJS memory limit, and native stack size. Cancellation remains
  an independent interrupt source. Waiting for async host I/O does not consume
  the JS execution timeout.
- `Config::with_max_response_bytes(n)` overrides the default 64 MiB decoded
  HTTP/browser response body limit; `Config::without_max_response_bytes()`
  disables it. Oversized responses return an `http` error before parsing.
- XPath HTML-to-XML conversion has bounded node count, nesting depth, and
  output size; inputs outside the budget yield no XPath matches instead of
  unbounded recursion or allocation.
- The JS DOM bridge caches parsed read-only documents per evaluation thread
  (bounded by entry count and input bytes, cleared when the evaluation exits),
  and captures the changed element during mutation serialization so repeated
  selectors/attribute reads do not reparse the whole HTML string. Selection
  results carry only the element HTML and path; parent/ancestor/sibling
  contexts are materialized on demand via the owning document path, avoiding
  eager sibling serialization for large result lists. Mutations bump the owner
  version so cached traversal contexts refresh lazily. Mutating operations that
  change tree shape still fall back to path lookup.
- Compiled CSS selectors and rule plans are reused through bounded per-thread
  caches. `java.getString`/`java.getElements` parse HTML through the evaluation
  document cache instead of reparsing the same content per helper call.
- QuickJS loads the bundled `CryptoJS` and the Java/Jsoup/OkHttp compatibility
  layer lazily through global getters on first access.
- `ruleToc.formatJs` runs per chapter after TOC parsing with upstream
  bindings (`index` 1-based, `title`, `chapter`, `gInt`); returned strings
  replace chapter titles, while failures become `toc` warnings without
  aborting the list.

## Cargo features

- `http` (default): built-in async `reqwest` transport. Disable it for hosts
  that always inject an `HttpTransport`; requests without one return an explicit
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
