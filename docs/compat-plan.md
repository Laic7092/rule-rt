# Compatibility execution plan

This is the working checklist for closing rule-runtime gaps against upstream
Legado Kotlin (`upstream/legado`), Jsoup, and Rhino behavior. It turns ad-hoc
live-source findings into ordered work packages with explicit verification.

Working rules:

- Every behavior is checked against one of: upstream Kotlin source, Jsoup/Rhino
  with a small oracle fixture, or upstream tests. Guesses are not ported.
- Every fixed gap gets a deterministic local test and an entry in
  `docs/upstream-test-coverage.md` or `docs/corpus.md`.
- A live-source failure is only a discovery input. Before fixing, classify it
  as engine gap vs external site/network/rate-limit issue.
- A phase is complete only when its checklist is covered and `cargo fmt`,
  `clippy -D warnings` (for touched code), and `cargo test` pass.

## Phase A — DOM, selectors, extractors (complete)

Reference: `AnalyzeByJSoup.kt`, Jsoup `Element`/`Elements`/`Selector`, Jsoup
1.17.2 oracle fixtures.

Fixed and tested in this phase:

- Legacy selector prefixes: `tag.` / `class.` / `id.` / `text.` / `children`.
  Legacy `class.` follows Jsoup `hasClass` (case-insensitive token/full-string
  match) and `tag.`/`id.`/`text.` take only the first dotted segment.
- Jsoup whitespace/inline/block/`<br>`/script-style semantics for `text` and
  `ownText`; `textNodes` uses normalized `TextNode.text()` and ASCII-only trim.
- Attribute extractor result deduplication in order; blank attributes skipped.
- Raw JS `Element.html()` vs CSS `@html` script/style stripping.
- Void-element serialization (no `</br>`, `</img>`, etc.), text/attribute
  escaping, comments, boolean attribute collapsing, and raw script/style text.
- Bracket index syntax `[start:end:step]` including omitted bounds, negative
  indices, all step-conversion edge cases, dedup/order, exclusions (prefix or
  per-token `!`), plus legacy `.1:2` / `!1:2` lists and root index `[0]`.
- Selector filters: Jsoup sibling semantics for `:eq/:lt/:gt`, inline and
  trailing usage, balanced/escaped `:contains(Own)` and `:matches(Own)`
  arguments, case-insensitive attribute value operators (`=`, `^=`, `$=`,
  `*=`) and case-insensitive `.class` selectors, `:not`/native selectors.
- Extractor matrix: `text`, `ownText`, `textNodes`, `html`, `all`,
  `@attr`, `attr[...]`, `abs:attr` with `<base href>`, and multi-element joins.
- Jsoup oracle expectations are checked into `tests/upstream_dom.rs`; tests do
  not require Java/Jsoup at runtime.

Known deliberate/remaining deviations (documented, not silent):

- HTML serialization stays compact; Jsoup's pretty-printer whitespace is not
  emitted. Attribute order is sorted because `scraper` stores attributes in a
  hash map (Jsoup preserves source order).
- Inline pseudo filters on sibling combinators (`div:contains(x) + p`) and
  pseudos nested inside `:not(...)`/`:has(...)` are not evaluated by the staged
  matcher; outer native `:not` selectors work when they do not wrap staged
  pseudos.
- Malformed index syntax (for example trailing commas) is tolerated rather
  than reproducing Jsoup's runtime selector exception.

## Phase B — URL, HTTP and request options (complete)

Reference: `AnalyzeUrl.kt`, `AnalyzeUrlNetworkOptions.kt`, `AnalyzeUrl.kt`
header/login contracts, `HttpClient` helpers, `BaseSource.getHeaderMap`.

Fixed and tested in this phase:

- Lenient URL option JSON (`{'key':...}`, comments, trailing commas) and
  lenient JSON string `headers`, matching Gson fallback behavior.
- Exact option normalization: unknown methods map to GET; timeout accepts
  integer JSON values/strings and integral floats within Int range; invalid
  timeout/followRedirects values are ignored; `webView` is false only for
  null/empty/false/"false"; negative retry clamps to zero.
- POST preparation matches upstream: GET/HEAD drop body; fields are encoded
  even without `=`; explicit Content-Type leaves body untouched; JSON/XML
  bodies default to `application/json; charset=UTF-8`; empty POST uses empty
  form body. Form encoding distinguishes already-encoded fields, always-encode
  charsets, and `charset: "escape"` JavaScript escaping.
- URL option `js` and `bodyJs` receive the resolved URL origin as `baseUrl`;
  `javascript:` links resolve to empty like `NetworkUtils.getAbsoluteURL`.
- XML response content types get the upstream `<?xml version="1.0"?>` prefix
  once when missing.
- Source-header `proxy`/`Proxy` is an internal option: removed from request
  headers, blank values ignored, conflicting values fail explicitly.
- Existing coverage retained: header precedence, login headers scoped by
  effective domain, cookies/session stores, gzip/br/deflate, decompression
  guards, pagination, `concurrentRate` pacing.

Covered by `tests/upstream_url.rs`,
`tests/host_stores_events.rs`, `tests/upstream_compat.rs`, and
`tests/ported_legado.rs`.

Known deliberate/remaining deviations:

- GET/HEAD default transient retries and 429 no-blind-retry are existing
  engine policy; upstream `AnalyzeUrl` passes default retry 0.
- `charset` option continues to force response decoding in addition to request
  encoding (covered by existing tests).
- `dnsIp`/`resolveIp`, `serverID`, and `webViewDelayTime` are parsed/ignored at
  the host boundary until the host protocol exposes them.
- The source proxy option is read from static source header JSON; dynamic
  proxy headers from `header` JS are stripped but cannot rebuild the client
  per request.

## Phase C — Rule chains, templates and JS bridge (complete)

Reference: `AnalyzeRule.kt`, `AnalyzeRule` rule splits, `js_shim.js`,
`SourceCompatibilityTest.kt`, `JsTest.kt`.

Fixed and tested in this phase:

- Existing suites cover chain operators (`&&`, `&`, `||`, `%%`), `@put`/
  `@get`, `{{...}}` templates, JS timeout/cancellation/warning surfacing,
  Java/Packages compatibility shims, and crypto helpers. `@put` maps now use
  the same lenient JSON reader as source/URL options (single quotes, unquoted
  keys, trailing commas).
- Jsoup DOM wrapper parity:
  - `Jsoup.parse`/`parseBodyFragment` are document wrappers; `html()` and
    `outerHtml()` serialize the document like Jsoup, and `body()`/`head()` are
    available.
  - Selected elements retain Jsoup context: `parent()`, `parents()`,
    `previousElementSibling()`, `nextElementSibling()`, `siblingElements()`,
    `firstElementSibling()`, `lastElementSibling()`, `children()`,
    `hasClass()`, case-insensitive/`abs:` `attr()`, empty-attribute `hasAttr()`,
    exact Jsoup `getElementsByClass()`, and `data()`.
  - Common Jsoup DOM mutations work against the owning document: `remove()`,
    `empty()`, `before()`, `after()`, `replaceWith()`, `append()`,
    `prepend()`, `appendChild()`, `appendText()`, `text(value)`,
    `html(value)`, `attr(name, value)`, `removeAttr()`, `addClass()`,
    `removeClass()`, `toggleClass()`, including `new Element(tag)`.
  - Fragment selections stay scoped to the wrapper element instead of leaking
    synthetic `html`/`body` ancestors.

- Rule splitting and puts: balanced attribute selectors/templates keep
  `&&`/`||`/`%%` inside quotes, CSS chain combinations (`&&` join, `||`
  fallback, `%%` zip), mixed multiple `@put` last-write-wins ordering, and
  lenient `@put` JSON with single quotes/unquoted keys/trailing commas.
- Jsoup element method matrix: `getElementsByTag`, `getElementsByClass`,
  `getElementById`, `getElementsByAttribute`, `...AttributeStarting`,
  `getElementsByAttributeValue`, `...ValueNot`, `...ValueStarting`,
  `...ValueEnding`, `...ValueContaining`, `...ValueMatching` (case-insensitive
  value matching like Jsoup, case-sensitive regex), contextual results that
  still mutate the owner document, `wrap`/`unwrap` (including reusing a
  wrapped element), and detached `clone()`.
- Script inputs/outputs: HTML page/text vs single element vs element list vs
  JSON inputs; `result` rebinding without `return`; scalar field coercion of
  JS arrays via `String(array)` while list rules retain structured arrays;
  template expressions use the same scalar coercion; JSON result objects stay
  structured.
- Cancellation and warnings: TOC `formatJs` and `preUpdateJs`, review
  summary/detail/reply script paths, and RSS `ruleImage` no longer swallow
  `Error::Cancelled`; broken TOC scripts surface as warnings while preserving
  chapters.

## Phase D — Rule formats and pipelines (complete)

Reference: `AnalyzeByJSonPath.kt`, `AnalyzeByXPath.kt`, `AnalyzeByRegex.kt`,
`RssParserDefault.kt`, `BookContent.kt`,
RSS/review/import/replace/explore/search/info/toc/content pipelines.

Fixed and tested in this phase:

- JSONPath/XPath/Regex edge matrix: recursive/filter JSONPath lists, embedded
  `{$.field}` templates, `||`/`%%` chains, XPath predicates/attribute/axis
  extractors (`text`, `html`, `outerHtml`), regex list capture arrays, and
  scalar/template coercion already established in Phase C.
- Content pipeline: `ruleContent.subContent` is evaluated on the first page
  body; text sources append it before replacement rules, media sources expose
  it as `ContentOutcome.subContent` (fetching HTTP URLs when requested).
  `ruleContent.replaceRegex` now runs once on the trimmed chapter content
  (each line is trimmed and lines are joined with `\n` preserving blank lines)
  and supports `@js:`/`<js>` replacement rules as well as
  `##pattern##replacement` and dynamic `{{...}}` templates.
- `nextContentUrl` list rules support newline lists and JS arrays; multiple
  URLs are fetched once in order, their own next links are ignored, and page
  caps mark `truncated` with the first omitted URL. The same list handling is
  applied to RSS content pagination.
- RSS/Atom/import/review/replace/explore coverage retained; the default feed
  parser maps Atom `summary` to description, entry `link href`, content, and
  inline images; existing ported suites cover review protocols, replace,
  share-link import, and explore formats.
- Login/cover/image/media hooks and host boundaries remain covered by
  `tests/replace_import_capabilities.rs`, `tests/host_bridge.rs`, and
  `tests/ported_legado.rs`; cancellation now propagates consistently through
  the hooks exercised in Phase C.

## Cross-cutting tracking

- `docs/upstream-test-coverage.md`: upstream tests ported and known unported.
- `docs/corpus.md`: durable semantics and corpus instructions.
- `tests/upstream_dom.rs` / `tests/upstream_compat.rs` /
  `tests/ported_legado.rs`: deterministic regressions.
- `examples/corpus_smoke.rs`: discovery run; newly found engine gaps must be
  promoted to the deterministic suites above before moving on.
