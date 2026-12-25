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

The effective request timeout is one total budget shared by all retry attempts
and retry waits for that request. When it expires the engine returns
`Error::Timeout` (`code = "timeout"`). The default blocking transport checks
cancellation before sending, after headers, and between response chunks; hosts
can honor `HttpRequest.cancel` for in-flight aborts. `HttpRequest.timeout` is
the remaining part of that budget at the moment the request is sent.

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
  instances. `MemoryCookieStore` is available for host use and enforces basic
  RFC 6265 `Domain`, `Path`, `Secure`, replacement, and deletion semantics.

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
final URL, status, headers, and cookies to apply to the source session. Browser
responses go through the same `max_response_bytes` limit as HTTP bodies.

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

## Deferred task protocol

`TaskBroker` + `TaskHandle` expose the same suspension model as a serializable,
FFI-friendly task protocol. The engine runs one operation on a task worker
with its own cancel token. Browser and verification requests become normal
`TaskRequest` values; the worker suspends in place and resumes when the host
answers with `TaskResponse`, without replaying the operation or encoding
control flow into error strings.

`TaskBroker` implements both `HttpTransport` and `BrowserBroker`, so a host
without a blocking network stack can defer HTTP and browser work through the
same event loop:

```rust
let broker = Arc::new(TaskBroker::new());
let engine = Engine::new(Config::default().with_host(broker.host_bridge()))?;
let source = engine.compile_json(raw)?;
let session = SourceSession::new(source, broker.clone());
let task = session.search("key", 1)?;

// Host loop: any thread or event loop can pump requests.
if let Some(request) = task.next_request_timeout(Duration::from_millis(100)) {
    let json = serde_json::to_string(&request)?;
    // ...load WebView / ask user / decode image, then respond...
    let response: TaskResponse = serde_json::from_str(&reply)?;
    task.complete(request.request_id(), response);
}
let result = task.wait()?;
```

- `TaskBroker::host_bridge()` wires the broker as HTTP transport, browser
  broker, and event sink at once; add stores or other capabilities on the
  returned `HostBridge`.
- `SourceSession` / `RssSession` own a compiled source handle and spawn typed
  operations (`search`, `explore`, `info`, `toc`, `content`, RSS equivalents)
  on a broker. `spawn(|compiled| ...)` covers custom operations.

- `TaskRequest` variants are `browser`, `verification_code`, and `http` (JSON
  tagged by `type`, with `taskId` and `requestId`); `TaskResponse` carries the
  matching response/error (`browser`/`browser_error`,
  `verification_code`/`verification_error`, `http`/`http_error`).
- One `TaskBroker` can be shared by concurrent tasks. `TaskHandle`
  requests/cancellation are isolated by `task_id`; `TaskBroker::next_request`
  is a shared pump over all tasks, while `next_request_for(task_id, ...)`
  filters one task.
- `HttpRequest.timeout` serializes as `timeoutMs` in protocol JSON. Cookie
  helpers on the deferred transport are empty; inject a `CookieStore` when the
  engine should manage cookies for deferred requests.
- Requests are active until completed, cancelled, or failed. Completing twice,
  using an unknown id, or mismatching the request kind returns `false`.
- `TaskHandle::cancel` cancels the task token and clears pending requests;
  dropping a handle also cancels its worker. `TaskHandle::wait` joins the
  worker and maps a panic to `Error::Host`.
- `HttpRequest`, `HttpResponse`, `BrowserRequest`, `BrowserResponse`,
  `TaskRequest`, and `TaskResponse` derive `Serialize`/`Deserialize` with
  camelCase fields; cancellation tokens are not serialized.
- `TaskBroker` also implements `EventSink`. When attached via
  `host_bridge()` or `with_event_sink`, emitted `EngineEvent`s are queued as
  `TaskEvent { task_id, event }` and can be drained with `next_event` /
  `next_event_timeout` (or per-task `next_event_for`), keeping logs,
  progress, and warnings correlated with their task on the host loop. The
  backlog is bounded (default 4096, oldest dropped first; configurable with
  `with_event_capacity`).
- `Error::code()` returns stable machine-readable codes (`cancelled`,
  `timeout`, `host`, `http`, `js`, ...), `Error::Timeout` distinguishes
  deadline failures from transport errors, and `Error` serializes as
  `{ code, message }` (`ErrorInfo`) for FFI replies.
- See `examples/task_host.rs` for a minimal host loop with deferred HTTP and
  correlated events.
- FFI hosts can keep `CompiledSource`/`TaskBroker` handles on the native side
  and pass only request/response JSON across the boundary, instead of
  resending source JSON or replaying the whole pipeline.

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
  attempts, before/after headers, and between response chunks; a read that is
  already blocked in the socket stack wakes at the next chunk or the request
  deadline. Hosts that need immediate in-flight abort can honor
  `HttpRequest.cancel` directly, or use `TaskBroker` whose deferred waits poll
  cancellation every few milliseconds.
- Built-in `reqwest` redirects are capped at
  `net_core::MAX_REDIRECTS` (10). Host transports receive `follow_redirects`
  and own redirect-loop handling for their own network stack.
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
  layer lazily through global getters on first access. Globals such as `java`,
  `org`, `source`, `book`, `cookie`, `cache` and `CryptoJS` have the same API,
  but evaluations that do not touch them avoid parsing those bundles.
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
