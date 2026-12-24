# Shuyuan corpus notes

Source: <https://shuyuan.yiove.com/> (API base `https://shuyuan-api.yiove.com`).

Docs in this repository intentionally do not record volatile corpus counts,
sample sizes, page numbers, or benchmark snapshots. The corpus directory and
index are the source of truth; rerun the commands below to inspect the current
sample.

## Fetching a sample

`scripts/fetch-shuyuan.mjs` replaces the previous sample with a random sample
from the catalog:

```sh
node scripts/fetch-shuyuan.mjs <target> <pageSize>
# example: node scripts/fetch-shuyuan.mjs 30 50
```

It removes previous source JSON files in `corpus/shuyuan/`, probes the catalog
total, picks random list pages, shuffles candidates, and fetches detail records
until the target is reached or the detail endpoint stops responding. Raw source
JSON is stored in `corpus/shuyuan/`; sample metadata (selected pages, candidate
count, target, saved count, fetch time) is stored in
`corpus/shuyuan/index.json`.

## Compile scan

```sh
cargo run --example corpus_scan -- corpus/shuyuan
cargo test --test corpus
```

`corpus_scan` prints the current report as JSON: total, compiled, run modes,
capability usage, issue fields, parse/compile errors, and unsupported examples.
`tests/corpus.rs` asserts that the saved corpus compiles without errors and
without unexpected unsupported sources.

## Full live pipeline checks

`examples/corpus_smoke.rs` is the strict full-pipeline live test. It runs
`search -> info -> toc -> content` for every source and fails on empty or
obviously wrong intermediate results (0 books, an error-page title from
`info`, 0 chapters, chapters without a title/URL, or empty content). It exits
non-zero when any source fails unless the failure is explicitly allow-listed
with `--allow <source-name-substring>` for a known external site problem.

Directory arguments or JSON files containing one source or an array of sources
are accepted, so a shared collection URL can be tested after downloading it:

```sh
curl -sS -o /tmp/collection.json \
  https://shuyuan-api.yiove.com/import/book-source-collection/<id>
cargo run --example corpus_smoke -- --key 剑来 /tmp/collection.json
```

`--timeout <seconds>` changes the per-request timeout. `--allow` can be
repeated and should only be used for externally broken sites, with the reason
recorded in the test notes. Random samples are useful for discovery, not as a
regression baseline: every discovered engine gap must become a deterministic
test in `tests/` (see `tests/live_pipeline.rs` for the full search/info/toc/
content regression pipeline).

## Compatibility semantics covered by local tests

These are durable engine behaviors, not sample-specific results:

- tolerant metadata deserialization (numeric strings, `1`/`0` booleans,
  unknown fields)
- tolerant header parsing: invalid names/values are skipped, malformed
  embedded newlines do not fail compilation, and Gson-style single-quoted or
  unquoted-key header maps are accepted
- invalid or relative `bookSourceUrl` compiles with an ignored-field
  diagnostic and placeholder base URL; runtime requests still fail honestly
- CSS selection: balanced/escaped `:contains`/`:containsOwn`/`:matches`/
  `:matchesOwn`, Jsoup sibling semantics for inline/trailing `:eq/:lt/:gt`,
  `:first/:last`, case-insensitive `.class` and attribute `=^=$=*=` values
  (with `~=` remaining case-sensitive), attributes containing `:`, legacy
  `tag.`/`class.`/`id.`/`text.` (`class.` matches Jsoup `hasClass`), compact
  legacy steps such as `.block.p.4 a`, legacy `!N` exclusion and `!0:1:2`
  index lists, `[start:end:step]` brackets with omitted/negative bounds and
  upstream step conversion, root index `[0]`, root `children` selecting the
  document child, trailing `!`/`.`, root self selection, and list rules with
  leading `+`/`-`
- XPath: trailing `/` and `@attr()` attribute forms; slash-prefixed templates
  such as `/cdn/{{$.id}}.html` are templates, not XPath
- JSONPath: embedded `{$.rule}` templates and JSON-array JS lists; `@@`
  escapes a rule prefix for direct key access on JSON objects (for example
  `@@$.literal` reads the literal key `$.literal`)
- templates and variables: `{{...}}`, `@put:` / `@get:`, dynamic `header` JS,
  and JS URL/query templates
- TOC formatting: `ruleToc.formatJs` runs per chapter after parsing with the
  upstream bindings (`index`, `title`, `chapter`, `gInt`); per-chapter failures
  surface as `toc` warnings
- regex: `@regex:` / `:pattern`, `##` / `###` replacements, regex list rules
  returning one `[fullMatch, group1, ...]` array per match, dynamic
  `##{{...}}` patterns/replacements, empty-core regex rules, Java-style
  escaped fullwidth punctuation, negative-lookahead and last-occurrence
  compatibility rewrites
- chains: `&&`, single `&`, `||`, `%%` with newline/zip semantics
- URL options: lenient JSON and lenient string `headers`; `method` / `body` /
  `charset` / `headers` / `retry` / `timeout` / `bodyJs` / `type` / `js` /
  `followRedirects` / `webView`; unknown methods fall back to GET, invalid
  timeout/redirect values are ignored, `webView` follows upstream truthiness;
  GET/HEAD drop bodies; POST form encoding uses upstream already-encoded /
  always-encode / `charset: "escape"` JavaScript-escape modes; JSON/XML bodies
  default to `application/json; charset=UTF-8`; URL-option and `bodyJs` JS
  receive the URL origin as `baseUrl`; XML responses get one XML declaration
  prefix when missing; `<1,2,3>` page templates; HTTP 4xx/5xx returned with body
- source header `proxy` is consumed internally (not sent), conflicting proxy
  entries fail; `javascript:` URLs resolve to empty
- QuickJS sandbox for `@js:` / `<js>` / `jsLib` / `init` / `preUpdateJs` /
  `webJs`: `java.*`, `Packages.*` shims, DOM/Jsoup methods (document
  `html()`/`outerHtml()`/`body()`/`head()`, element `parent()`/`parents()`/
  sibling traversal, `children`, `getElementsByClass` Jsoup `hasClass`
  semantics, `getElementsByTag`/`getElementById`, the
  `getElementsByAttribute*` family with Jsoup case-insensitive value matching
  and contextual mutation results, `clone()`, empty-attribute `hasAttr`,
  case-insensitive/`abs:` attr lookup, `data`, `select`,
  `outerHtml`/`html`/`text`/`ownText`, and common DOM mutations `remove`/
  `before`/`after`/`replaceWith`/`append`/`prepend`/`appendText`/`text(value)`/
  `attr(name,value)`/`addClass`/`removeClass`/`wrap`/`unwrap` plus
  `new Element(tag)`), http helpers, cookies, source/book/chapter variables,
  cache, crypto/encoding helpers, and a bundled crypto-js 4.2.0 `CryptoJS`
  global with OS-secure `WordArray.random`; scripts run in sloppy mode like
  Rhino (implicit globals and `with` scopes); whole-page HTML content reaches
  a no-prefix JS rule as a string like upstream, while selected elements stay
  DOM wrappers; scalar fields/templates coerce JS arrays with `String(array)`
  while list rules retain structured arrays; assigning `result` without
  returning uses the rebound value; TOC/review/RSS script cancellation
  propagates instead of being downgraded to warnings
- JS request-header maps accept objects, JSON strings, or null; invalid JSON
  and non-map values throw catchable errors, matching upstream
  `parseJsRequestHeaders`
- login headers stored by `source.putLoginHeader` are cached per source, applied
  to same-effective-domain HTTP requests, override source headers, and are
  overridden by URL option headers
- content `ruleContent.replaceRegex` accepts either a bare regex, a full
  `##pattern##replacement` rule with `{{...}}` templates, or a JS replacement
  rule; it runs once on the full trimmed joined content, matching upstream
- `ruleContent.subContent` is evaluated against the first page body; text
  sources append it before replacement, media sources expose it as
  `ContentOutcome.subContent` (URL values are fetched for non-text sources)
- `nextContentUrl` accepts lists/JS arrays; multiple URLs are fetched once in
  order without following their own next links, with page-cap truncation
- volume chapters whose URL starts with their title return empty content; when
  `ruleContent.content` is absent/empty, ordinary chapters return their URL;
  toc volume chapters without URLs get the upstream title+index placeholder
- RSS `sortUrl` supports multi-category `title::url` values and `@js:`/`<js>`
  scripts, falling back to a default entry for the source URL on empty,
  malformed, or failing scripts; media articles remain single-page; default
  feed parsing accepts RSS/Atom items (Atom `link href`, `summary`, `content`,
  `updated`/`published`)
- HTTP transparent decompression for gzip, brotli, and both zlib-wrapped and
  raw deflate responses; default requests advertise `gzip, deflate, br`,
  requests with `Range` or an explicit `Accept-Encoding` stay opaque, and
  malformed compressed bodies fail instead of returning garbage
- multi-match CSS/XPath/JSONPath string rules join with newline like upstream;
  final string results unescape HTML4 entities
- CSS `text`/`ownText` extraction follows Jsoup whitespace normalisation,
  inline adjacency, block/`<br>` spacing, and script/style exclusion;
  `textNodes` normalizes each direct text node and trims ASCII control/space;
  attribute string rules deduplicate raw values in order and skip blanks;
  `abs:attr` resolves through `<base href>` like Jsoup
- HTML extractors keep `@html` script/style stripping separate from raw JS
  `Element.html()`; void elements serialize without closing tags; text and
  attribute escaping, comments, boolean attribute collapsing, and raw
  script/style content match Jsoup (serialization is intentionally compact and
  attributes are sorted for determinism because `scraper` uses a hash map)

### Host bridge and media pipeline

- replaceable `HttpTransport` (default is still `reqwest`) with `HostBridge` / `Config::with_transport`
- injectable `BrowserCapability` for `webView`, `java.webView`, `startBrowser*`, and verification codes
- injectable `VariableStore`, `CacheStore` (TTL/LRU memory default), and `CookieStore` persistence
- public source/book/chapter variable and cookie APIs on compiled sources
- asynchronous WebView handshake via `BrowserBroker` / `BrowserHandshakeQueue` with request IDs
- structured `EventSink` events for HTTP/browser calls, JS logs, page progress, verification requests, and warnings
- `explore_entries()` / `explore()` category parsing and execution
- raw byte fetch through `fetch_bytes()`
- `ContentOutcome.media` descriptors for audio/image/video and `download_resources()` for file sources
- `media_config()` exposes image style/decode/pay/cover-decode hints to the host
- RSS source compilation, default RSS/Atom XML parsing, category/feed rules, and content pagination
- explore parsing: lenient Gson-style JSON arrays (single quotes, unquoted
  keys, comments, trailing commas), upstream `ExploreKind` fields
  (`type`/`action`/`chars`/`default`/`viewName`/`style`), `title::url` text
  split semantics, `ruleExplore.bookList` fallback to `ruleSearch`, and
  persistent JS `infoMap` accessed from `exploreUrl` and rules
- JS packages/helpers: `Packages.*` (`okhttp3`, `java.lang`, `java.util`,
  `java.nio.charset`, `java.net`, `javax.crypto`, `javax.xml.bind`,
  `com.jayway.jsonpath`, `android.util.Base64`, `android.text.TextUtils`),
  `JavaImporter`, digest/HMAC and legacy AES/DES/3DES helpers, byte-array
  `SymmetricCrypto` and `javax.crypto.Cipher`
- `ruleReview` summary/detail/reply parsing with the JSON content protocol and per-rule warnings
- replace/purification rule evaluation (plain, regex, `@js:`, scope/order filtering, protected media markers, Java-regex fallback) and import parsing (share links, base64, gzip, mixed source classification)
- `loginCheckJs` response rewriting, `coverDecodeJs` URL decoding, and `imageDecode`/`imageStyle` content post-processing executed by the engine

## Known remaining gaps

- media playback/rendering and downloads (engine emits media descriptors; host owns players/renderers/downloaders)
- browser/WebView login and verification flows without a configured `BrowserCapability`
- host-side execution of `payAction` (exposed as a hint); `coverDecodeJs`, `imageDecode`, and `imageStyle` are evaluated by the engine
- arbitrary `Packages.*` Java reflection and full `okhttp3` builders
- live sites protected by browser challenges or dynamically injected content
- `loginUrl` remains a host/browser responsibility; `loginCheckJs` is executed by the engine after each fetch
- review vote/post/delete actions remain host-owned URL templates (review
  parsing itself is implemented)
