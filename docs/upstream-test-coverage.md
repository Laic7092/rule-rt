# Upstream Legado test coverage

Upstream checkout: `upstream/legado` at commit `95b1f97`.

Upstream's JVM/Android tests exercise Kotlin classes and the Android app, so
they cannot run directly against this Rust crate. Instead, rule-engine
semantics are ported to deterministic local-fixture tests. Each ported test
names the upstream file/case it mirrors; entry points are adapted to the Rust
API (`CompiledSource` + local HTTP fixture), while fixtures and expected values
stay aligned with upstream.

## Ported or already covered semantics

### DOM and selector semantics

- `app/src/test/java/io/legado/app/model/analyzeRule/AnalyzeByJSoupDomTest.kt`
  - self-closing non-void tags preserve Jsoup direct-text semantics
  - `textNodes` excludes descendant text for ordinary nested tags
  - reading a name/thread-title does not mutate the document or replace links
  - chained element selection, `||` fallback, and excluding/signed indexes
  - covered by `tests/upstream_dom.rs` and `tests/ported_legado.rs`
- `AnalyzeRuleElementsNormalizationTest.kt`
  - JS array results become element lists and drop `null`
  - covered by `tests/ported_legado.rs`
- Jsoup/legacy DOM and rule-engine differentials (checked against Jsoup 1.17.2
  and `AnalyzeRule.kt`/`RuleAnalyzer.kt`)
  - selector filter matrix, index/range parsing, serialization escaping, and
    extractor matrices (Phase A)
  - JS Jsoup wrapper traversal/mutation helpers and `getElementsByAttribute*`
    family, `wrap`/`unwrap`, `clone` (Phase C)
  - balanced chain splitting (`&&`, `||`, `%%` inside selectors/templates),
    `@put` lenient JSON and last-write-wins ordering
  - JS input matrix (text/HTML/single element/list/JSON), scalar array
    coercion, template expression coercion, and `result` rebinding
  - cancellation propagation for TOC/review scripts and script-error warnings
  - covered by `tests/upstream_dom.rs`, `tests/upstream_compat.rs`, and
    `tests/cancellation.rs`
- Rule-format/pipeline differentials (Phase D)
  - JSONPath filters/deep lists, embedded `{$.field}` templates, XPath
    predicates/attribute/axis extractors, and list/string coercion
  - full-content `replaceRegex` ordering/trimming with `@js:` replacements,
    `subContent` append/media exposure, and multi-URL `nextContentUrl`
  - default RSS/Atom parsing (`summary`, Atom link href/content/image)
  - covered by `tests/upstream_compat.rs`, `tests/pipeline.rs`,
    `tests/replace_import_capabilities.rs`, and `tests/rss_pipeline.rs`

### Rule/JS/HTTP compatibility

- `app/src/test/java/io/legado/app/SourceCompatibilityTest.kt`
  - native JSON objects use JSONPath rules; missing lists are empty
  - `@@$.literal` keeps direct access to JSONPath-like keys
  - Jsoup elements keep legacy `attr/text/html/length/tagName/index` access
    through `java.getElements()`
  - crypto helper calls work through direct, `eval`, nested `eval`, `with
    (java)` scopes, and dynamic method calls
  - JS request headers accept maps, JSON strings, and null; invalid JSON and
    non-map values throw catchable errors before sending requests
  - brotli, gzip, and raw-deflate responses are transparently decompressed;
    invalid compressed bodies fail; Range or explicit `Accept-Encoding`
    requests skip transparent decompression while default requests advertise
    `gzip, deflate, br`
  - covered by `tests/ported_legado.rs` (plus existing header tests in
    `tests/upstream_compat.rs`)
- `app/src/test/java/io/legado/app/model/CryptoJsCompatibilityTest.kt`
  - global `CryptoJS` is exposed through a lazy global accessor before source
    libs/scripts run and materializes on first access (MD5/SHA1/SHA256/HMAC,
    Base64, AES with explicit key/IV)
  - `WordArray.random` and passphrase salts use an OS secure-random native
    binding instead of `Math.random`; no temporary random global is created
  - blank `jsLib` still exposes CryptoJS in header, URL/rule scripts
  - jsLib functions can access runtime bindings through explicit top-level
    `this`
  - covered by `tests/ported_legado.rs`; bundled CryptoJS is crypto-js 4.2.0
    (MIT, `src/assets/cryptojs.min.js` + license)
- `app/src/test/java/io/legado/app/data/entities/BaseSourceHeaderTest.kt`
  - legacy single-quoted/unquoted-key header JSON is accepted
  - whitespace/mixed-case `<JS>` and `@JS:` header wrappers work
  - covered by `tests/ported_legado.rs`
- `app/src/test/java/io/legado/app/model/analyzeRule/AnalyzeUrlNetworkOptionsTest.kt`
  - supported/ignored timeout and `followRedirects` URL-option values are
    accepted without breaking requests
  - covered by `tests/ported_legado.rs`; proxy/DNS/cookie-domain cases remain
    unported (see below)
- `app/src/androidTest/java/io/legado/app/model/webBook/SourceContentCompatibilityTest.kt`
  and `app/src/androidTest/assets/issue1180-content-rules.json`
  - self-closing anchor content with `textNodes` and full `##...##` replace
    rules retains chapter paragraphs
  - XPath `text()` selects direct text nodes only
  - JS Base64 content extraction and `{{book.name}}` replacement retain content
  - covered by `tests/ported_legado.rs`

### Content/URL/page semantics

- `app/src/test/java/io/legado/app/model/webBook/WebBookTest.kt`
  - volume chapters whose URL starts with their title return empty content
  - missing/empty `ruleContent.content` returns the chapter URL
  - toc volume chapters without a URL get the upstream title+index placeholder
  - covered by `tests/ported_legado.rs`
- `app/src/test/java/io/legado/app/model/analyzeRule/AnalyzeUrlLoginHeaderContractTest.kt`
  and `BaseSource.getHeaderMap` / `putLoginHeader`
  - cached login headers are applied to HTTP requests
  - login headers override source headers and are overridden by URL option headers
  - login headers are restricted to the source's effective domain
  - covered by `tests/host_bridge.rs`
- `app/src/test/java/io/legado/app/JsTest.kt`
  - regex match/substr replacement example and `chapter.title` bindings
  - scripts run in sloppy mode like Rhino, so implicit globals and `with`
    scopes work
  - covered by `tests/ported_legado.rs`
- `app/src/test/java/io/legado/app/model/rss/RssContentPaginationTest.kt`
  - historical media articles stay single-page after the source type changes
  - multiple first-page next links are merged in rule order
  - covered by `tests/rss_pipeline.rs` (main pagination/loop/media cases were
    already covered there)
- `app/src/test/java/io/legado/app/help/source/RssSortUrlsTest.kt`
  - multi-category parsing, `@js:` / `<js>` script results, malformed/empty
    fallback to source URL, and script-exception fallback
  - covered by `tests/rss_pipeline.rs`; automatic persistence/cache of script
    results is left to the host cache and not auto-written by the engine

### Review rule semantics

- `app/src/test/java/io/legado/app/model/analyzeRule/ReviewRuleParserFallbackTest.kt`
  and `ReviewRuleParserTest.kt`
  - missing optional JSONPath fields stay empty without warnings
  - summary falls back to list order and ignores unusable counts
  - JS-returned JSON array strings parse as summary lists
  - regex list rules keep every match with `[fullMatch, groups...]` semantics
  - main summary/detail/reply protocols and 64-bit ids are covered by
    `tests/review_pipeline.rs` and `tests/ported_legado.rs`

## Known gaps / not ported

### Rule runtime gaps exposed by upstream tests

- Rhino Java-wrapper quirks in `JsTest.javaStringInteropBoundary` (for example
  `chapter.title.length()` and Java `String.replace` overload ambiguity) are
  not emulated; QuickJS strings use standard JavaScript string semantics.
- `CryptoJsCompatibilityTest` shared-scope/cache/concurrency mechanics
  (per-owner and per-thread CryptoJS scope reuse, compiled-script cache,
  concurrent scope creation, `globalThis` state surviving across separate
  eval entry points, and `JsSourceConfig`/`JsSourceEngine` extraction) are
  Rhino/app-runtime scope features not exposed by the Rust API; this crate
  creates a fresh QuickJS context per evaluation, so those tests are not
  ported. Functional CryptoJS behavior is covered as noted above.
- `SourceCompatibilityTest.ordinaryListSubclassesKeepExistingRuntimeMethods`
  requires a host-injected Java object/list subclass bridge (`LegacyList`
  with custom `legacyValue()` method), which the Rust `HostBridge` value model
  does not expose to scripts; not ported.
- `AnalyzeUrlNetworkOptionsTest` proxy stripping/conflict handling, per-URL DNS
  override, and cookie-domain reflection are not ported. The crate currently
  supports a source-wide proxy via `Config`, not the upstream internal
  `Proxy` header option.
- `ReviewRuleParserFallbackTest` checks upstream `AppLog` once-per-rule logging
  for missing required count/content JSONPaths; the Rust API has no AppLog
  equivalent, so the empty-results behavior is ported without log-count
  assertions.
- `RssContentPaginationTest` internal `getNextPageUrl=false` is not a public
  host API; source-structure/editor wiring assertions are app-layer and not
  ported. Script result caching for RSS `sortUrl` is not auto-persisted by the
  engine.
- `JsTest` `$=result` Rhino scope shorthand, Java collection subclass custom
  methods, and Rhino Java String wrapper overload ambiguity are Rhino/Java
  wrapping features, not implemented in QuickJS.

### Application/layer scope

These upstream tests target Android/app features outside the rule runtime and
are intentionally not ported:

- UI, reader, theme, backup/restore, database/DAO, EPUB/PDF/local-book, audio
  playback, auto-task, cron, release/workflow, and Android instrumentation
  tests.
- Model serialization/wrapper tests such as `ContentRuleCompatibilityTest`,
  `BookSourceMainJsTest`, and most of `JsEngineCapabilitiesTest` (Rhino scope
  mechanics rather than source-rule semantics).
- Reading presentation tests such as `ContentProcessorTitleTest`
  (paragraph indentation/title-line coordinates), which are host-reader
  formatting rather than source-rule extraction.
- `SourceCompatibilityTest` cases for HttpTTS login capabilities and UI login
  selection.

When an upstream test exposes a rule-runtime gap, port it as a deterministic
Rust test and fix the engine or record the gap here explicitly. Random live
sources remain discovery-only and never replace this regression suite.
