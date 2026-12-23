# RuleRT

A Rust runtime library for declarative content-source rules.

It compiles source rules (including the Legado source JSON format) into
native plans, keeps one DOM/selector core, and adds a small QuickJS sandbox
only for rules that really need JavaScript. It does **not** emulate a JVM,
Rhino, Android, or arbitrary Java reflection.

See [`ROADMAP.md`](ROADMAP.md) for planned work and milestone criteria.

## Direction and scope

- **North star is the official Kotlin Legado implementation.** Book-source
  specification, rule semantics, selector/JSONPath/regex behavior, and JS/Java
  compatibility behavior are judged against upstream Kotlin Legado.
- **The old Rust `legado-engine` is a stepping stone, not the target.** It is a
  reference implementation, test corpus source, and differential-testing aid;
  it is not a feature checklist or an architectural template for this crate.
- **This crate is a library/engine, not an app.** The library owns source
  compilation and diagnostics, rule execution, HTTP/session/cookie/cache
  primitives, the JS sandbox and compatibility layer, execution pipelines
  (`search` / `info` / `toc` / `content` and future engine primitives), and
  injectable capability abstractions such as a browser bridge. The host owns
  the UI, bookshelf, reading progress, login/verification screens, playback,
  rendering, storage policy, and backup/restore.
- Browser/login capability is exposed as an injectable host capability, never
  as a bundled UI or browser container.
- **Current focus is compatibility breadth and depth against Kotlin Legado**,
  not expanding app features or chasing old Rust `legado-engine` ABI parity.
  Unsupported behavior must be reported explicitly rather than silently
  degraded.

### Upstream Kotlin reference

A sparse checkout of the official Kotlin implementation lives at
`upstream/legado/` (git-ignored; see `docs/upstream.md`).
Fetch or recreate it with:

```sh
./scripts/fetch-legado-upstream.sh
```

The checkout keeps the rule engine, JS/Java extension helpers, models, tests,
default source data, upstream rule docs, and Rhino reference, while excluding
Android UI assets and unrelated frontend/build files.

```text
Legado book source JSON
        │
        ▼
compile / validate ──► typed plans + compile report
        │                native / needs_js / unsupported
        ├── native path: HTTP + DOM + CSS/XPath/JSONPath + template + regex
        └── JS path: QuickJS sandbox + legacy java/DOM bridge + engine HTTP
        │
        ▼
search / info / toc / content
```

## What is implemented

- Legado source parsing, including tolerant numbers/booleans used by real
  sources (`"1796..."` timestamps, `1` booleans, etc.)
- CSS selection with legacy syntax:
  - `class.` / `id.` / `tag.` aliases
  - trailing `.N`, `[N]`, `[!N]`, `!N`
  - `:eq/:lt/:gt/:contains/:containsOwn/:matches/:matchesOwn/:first/:last/:empty`
  - inline `:contains(...)` / `:eq(...)` / `:first` / `:last`
  - unquoted attribute values with `:` such as `meta[property=og:title]`
- XPath 1.0 via `sxd-xpath`, `::text/::html/::outerHtml/...` and `@attr`
- JSONPath via `jsonpath_lib`, flexible `name` / `$.name` / `.name` paths
- Rule chains `&&`, `||`, `%%`; `##` regex replacement, including a
  fallback for negative-lookahead `^(?!...).*$` patterns
- `@regex:` / regex rules
- Per-source HTTP client: headers, cookie jar toggle, charset detection,
  retries for GET/HEAD, proxy, gzip/brotli/deflate
- Formal host capability bridge (`HostBridge`):
  - `HttpTransport` replaces the built-in `reqwest` transport for custom
    networking/signing/offline cache/session management
  - `BrowserCapability` handles synchronous `webView` URLs, `java.webView`,
    `java.startBrowser*/Await`, and `java.getVerificationCode`
  - `BrowserBroker` / `BrowserHandshakeQueue` support asynchronous WebView
    handshakes with request IDs, polling/cancellation/timeout, and host-side
    completion from UI/WebView event loops
  - browser/login rendering stays in the host; the engine only exposes
    capability requests and accepts rendered HTML/cookies/results back
  - injectable persistence: `VariableStore` (source/book/chapter variables),
    `CacheStore` (TTL/LRU memory default), `CookieStore` (shared HTTP/browser
    session cookies)
  - public host APIs on `CompiledSource` / `CompiledRssSource`:
    `source_variable` / `set_source_variable`, `source_get` / `source_put` /
    `source_remove`, book/chapter variable accessors, `cookie_header` /
    `set_cookie` / `clear_cookies`, and `cache_get` / `cache_set` /
    `cache_remove`
  - structured `EventSink` / `EngineEvent` stream for HTTP and browser
    start/finish, JS logs, progress, verification requests, and warnings
- `CompiledSource::fetch_bytes` fetches raw media/file bytes through the
  active transport (with source headers/cookies)
- Legado URL options after `,`: `method`, `headers`, `body`, `charset`,
  `retry`, `timeout`, `bodyJs`; charset-aware query/form encoding; `<1,2,3>`
  page templates; `webView: true` routes through the host `BrowserCapability`
- Dynamic source `header` rules (`<js>` / `@js:`) evaluated per request
- Rule templates: `{{...}}` rule/JS interpolation, `@put:{...}` / `@get:{key}`
  variables, `@@` forced default CSS rule
- Search URL JS segments (`<js>...</js>` / `@js:`) and `{{...}}` JS
  expressions, including `{{java.encodeURI(key)}}` and `@result`
- CSS list indexing: `[0,2]`, `![1]`, `[1:3]`, `[-1]`, legacy `.n`,
  `!`, `tag.`, `class.`, `id.`, `children`; element selectors include
  the current item like JSoup; `&&` / `||` / `%%` combine results
- CSS extractor semantics aligned with upstream `AnalyzeByJSoup`: `@html` is
  outer HTML with script/style removed, `@all` is raw outer HTML, and
  multi-match CSS/XPath/JSONPath strings join with newline
- `search`, `info`, `toc` (40-page cap with `truncated` report), `content`
  (10-page cap with `nextUrl` and `truncated` report)
- replace/purification rules (`ReplaceRule`): plain/`isRegex` rules with `order`, `scope`, `excludeScope`, `scopeTitle`/`scopeContent`, `@js:` replacements, protected `<img>`/`<script>`/`<style>`/newpage markers, and a QuickJS fallback for Java regex constructs
- import parsing (`Engine::import_text` / `parse_share_text` / `decode_bytes` / `split_sources`): `legado://` / `yuedu://` share links, base64/data URLs, gzip, bare JSON, classification into book sources / RSS sources / replace rules, and unknown-field preservation; remote-URL fetching and storage stay with the host
- `loginCheckJs` runs after every fetch with a `StrResponse` `result` and may rewrite body/url/status; failures keep the original response and surface a warning
- `coverDecodeJs` is evaluated by the library via `decode_cover_url` (and during search/info cover resolution); `imageDecode` and `imageStyle` are applied to content `<img>` tags before media extraction
- `explore_entries()` / `explore(entry, page)` for JSON and `title::url`
  explore categories, including `{{page}}` and URL options; JSON parsing is
  lenient like upstream Gson (single quotes, unquoted keys, comments, trailing
  commas); entries expose `type` / `action` / `chars` / `default` / `viewName` /
  `style`; empty `ruleExplore.bookList` falls back to `ruleSearch`; JS
  `infoMap` bindings persist through the source CacheStore
- `CancelToken` cooperative cancellation: source-scoped `cancellation()`,
  per-call `with_cancel()`, cancellation-aware retry/rate-limit waits, QuickJS
  loop interruption, and `HttpRequest.cancel` / `BrowserRequest.cancel` for
  host transports
- source `concurrentRate` enforcement (`<interval_ms>` or
  `<limit>/<interval_ms>`) shared per source URL, plus bounded-concurrency
  `TaskScope` with fail-fast cancellation and ordered results
- RSS source pipeline (`compile_rss_json` / `compile_rss`):
  - `CompiledRssSource::sort_entries()` for RSS categories
  - `articles()` / `articles_for_entry()` for rule-based feeds and the
    built-in RSS/Atom XML parser
  - `content(article)` with `ruleContent` and `nextContentUrl` pagination,
    preserving the single-page media contract for image/video RSS sources
  - `rssArticle` is available to RSS JavaScript rules
- Review/comment pipeline (`ruleReview`):
  - `review_summary()` / `review_summary_from_body()` parse paragraph summary
    counts and keys from JSON or JS rule arrays
  - `review_detail()` / `review_detail_from_body()` parse detail items,
    nested replies, badges, and the JSON content protocol (text, media URLs,
    reply target, time, counts)
  - `review_replies_from_body()` parses standalone reply pages
  - review rules compile into the same native/JS rule core and report issues
    per field
- Media descriptors for host rendering/playback:
  - `bookSourceType=1` audio, `2` image/comic, `4` video produce
    `ContentOutcome.media` resources with resolved URLs, request headers and
    referer
  - `ContentOutcome` exposes `imageStyle`, `imageDecode`/`image_decode_js`, and `payAction` hints while decoded image URLs and styles are applied to content
    for the host renderer/action handler
  - `bookSourceType=3` file sources expose `downloadUrls` through
    `download_resources(book)`
- `ruleBookInfo.init`, `ruleToc.init`, `ruleToc.preUpdateJs`, `ruleToc.formatJs`,
  `ruleContent.webJs`, `ruleContent.sourceRegex`
- JavaScript rules (`@js:`, `js:`, `<js>`) and `jsLib`, executed in a small
  sandbox:
  - DOM/Jsoup-like wrappers over the same native selector core
    (`select`, `text`, `ownText`, `html`, `outerHtml`, `attr`, `first`, `last`,
    `get`, `eq`, `size`, `eachText`, ...)
  - `java.ajax`, `java.get`, `java.post`, `java.connect`, `java.getString`,
    `java.getStringList`, `java.getElement(s)`
  - `java.net.URL` + `HttpURLConnection`-like stream flow + `BufferedReader`
  - `java.md5Encode`, `sha1`, `sha256`, HMAC (`javax.crypto.Mac`),
    base64, URL encode, `java.lang.String.getBytes`
  - cookies, `cache.put/get/delete`, `java.put/get`,
    `source.getVariable/setVariable`, `source.put/get`, `book.putVariable`
  - `java.ajaxAll`, `java.head`, `java.connect(url[, headers])` returning
    `StrResponse`, `java.get/post` accepting plain/JSON/JavaMap headers,
    `java.getWebViewUA`, no-arg `java.getCookie()`, `java.toURL`,
    charset-aware `strToBytes/bytesToStr`, base64/hex byte helpers, `JavaURL`
    accessors
  - `source.putLoginHeader/getLoginHeader/getLoginHeaderMap/removeLoginHeader`,
    `source.putLoginInfo/getLoginInfo/getLoginInfoMap/removeLoginInfo`
  - `Packages.io.legado.app.help.http.StrResponse` (used by `loginCheckJs`) and `java.url` / `java.urlNoQuery`
  - persistent `book.getVariable/putVariable` and
    `chapter.getVariable/putVariable`
  - minimal `Packages.okhttp3` shim and `Packages.android.util.Base64`
  - broader `Packages.*` compatibility: `okhttp3` client/request/response
    builders, `MediaType`, `Headers`, `HttpUrl`, `RequestBody` / `ResponseBody`,
    timeouts, headers and `enqueue`; `java.lang` StringBuilder/numeric/Math/
    System helpers; `java.util` collections/Arrays/Collections/Objects/Date/
    UUID; `java.nio.charset.Charset`/`StandardCharsets`; `java.net.URLDecoder`;
    `javax.crypto.Cipher` + `IvParameterSpec`, `javax.xml.bind.DatatypeConverter`,
    `com.jayway.jsonpath.JsonPath`, `JavaImporter`
  - digest/HMAC helpers (`digestHex`, `digestBase64Str`, `HMacHex`,
    `HMacBase64`), AES/DES/3DES legacy helper variants (`*ArgsBase64*`,
    `*ToBase64ByteArray`, byte-array crypto methods) and `SymmetricCrypto`
    byte-array `encrypt`/`decrypt`
  - `Packages.org.jsoup.Jsoup`, `org.jsoup.Jsoup`, `Packages.java.*` common stubs
  - browser APIs (`java.webView`, `java.startBrowser*`, verification code)
    route through `BrowserCapability` when configured, and fail explicitly
    when no browser capability is present
- Compile report with per-field issues and `native` / `needs_js` / `unsupported`

- configurable pagination caps (`Config::with_page_caps`) and QuickJS resource
  governance (`JsConfig`: timeout, memory limit, stack size; `Config::with_js_config`)
- Cargo features: `http` (built-in `reqwest` transport) and `js` (QuickJS
  sandbox); both are enabled by default and disabling one yields explicit
  unsupported errors when a capability is needed

## What is explicitly not supported in the engine

- no built-in browser/WebView rendering, login UI, verification UI, media
  player, image renderer, or downloader; hosts supply these via the capability
  bridge and media descriptors
- browser/WebView rules fail explicitly when no `BrowserCapability` is
  configured
- `loginUrl` remains a host/browser responsibility and is reported as ignored;
  media playback/rendering and file/image downloading remain host responsibilities, while `loginCheckJs`, `coverDecodeJs`, `imageDecode`, and `imageStyle` are evaluated by the engine
- arbitrary Java reflection / `Packages.*` outside the compact bridge
- `okhttp3` is only a partial JS shim (no real interceptors, TLS/proxy
  configuration, or full OkHttp API surface)

No invalid/unsupported rule is silently swallowed: compile issues are returned
in `CompileReport.issues`, runtime failures return typed errors, and pagination
caps return `truncated` plus warnings.

## Corpus from shuyuan.yiove.com

The live corpus is fetched with `scripts/fetch-shuyuan.mjs` from
`https://shuyuan.yiove.com/` (API `https://shuyuan-api.yiove.com`). The script
samples random catalog pages and replaces the previous sample; source JSON and
sample metadata live under `corpus/shuyuan/` (`index.json`). Volatile counts
and scan results are intentionally not duplicated here.

Inspect the current sample and its compatibility report with:

```sh
node scripts/fetch-shuyuan.mjs 30 50
cargo run --example corpus_scan -- corpus/shuyuan
cargo test --test corpus
```

`docs/corpus.md` describes the fetch/scan workflow and the durable
compatibility behaviors driven by real corpus work.

## Why this MVP is better than the old engine

`bench-compare/` runs the old engine and the new engine against the same local
HTTP fixture and prints the current timings. Numbers are intentionally not
recorded here because they depend on the machine and change as the engines
evolve.

Structural reasons:

- selectors are parsed/compiled once at source compile time, not on every
  field extraction;
- pure-rule sources stay entirely on the native path;
- one DOM/selector core is shared by native rules and the JS wrappers;
- the JS layer is a compact bridge over that core, not a large Rhino/JSoup/Java
  compatibility shim.

Reproduce:

```sh
cd bench-compare
cargo run --release
```

The benchmark prints both engines' compile reports too.

## Build, test, CLI

```sh
cargo test
cargo build --release
```

CLI:

```sh
cargo run --release -- inspect source.json
cargo run --release -- search source.json "我的" 1
cargo run --release -- info source.json http://127.0.0.1:8080/book/1
cargo run --release -- toc source.json http://127.0.0.1:8080/book/1
cargo run --release -- content source.json http://127.0.0.1:8080/book/1 http://127.0.0.1:8080/content/1
```

## Layout

```text
src/spec.rs      Legado JSON models + tolerant deserializers
src/compile.rs   source compilation, capability/issue reporting
src/rule.rs      rule parser/planner/evaluator
src/dom.rs       HTML tree, CSS/XPath/text extraction
src/js.rs        QuickJS host, native HTTP/DOM/crypto bridge
src/js_shim.js   compact DOM/Jsoup + Java-legacy compatibility shim
src/http.rs      HTTP client, cookies, charset decoding
src/engine.rs    search / info / toc / content pipeline
src/bin/         tiny CLI
examples/        corpus_scan + corpus_smoke tools
scripts/         shuyuan corpus fetcher
corpus/shuyuan/  live source corpus sample
bench-compare/   differential benchmark against the old library
tests/           local HTTP pipeline tests + corpus compile test
```
