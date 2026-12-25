# RuleRT Roadmap

RuleRT (`rule-rt`, Rust library `rule_rt`) is a runtime library for
declarative content-source rules. Legado source JSON is an input format;
Kotlin Legado is the semantic north star, not a runtime to emulate.

## Principles

- **Library, not app.** UI, bookshelf, login/verification screens, playback,
  rendering, and download UX belong to the host.
- **Explicit over silent.** Unsupported behavior appears in compile diagnostics
  or as a typed runtime error.
- **Host capabilities are protocols.** Network, browser, and persistence are
  injected through traits.
- **Compatibility is measured.** Fixes are driven by real corpus failures and
  checked against upstream Kotlin behavior.
- **Durable docs.** Counts, timings, snapshots, and page numbers belong in
  command output or corpus metadata, not prose docs.

## v0.1 — Foundation (complete)

Compiled rule plans and diagnostics; unified CSS/XPath/JSONPath/Regex/template
core; QuickJS sandbox; HTTP session with replaceable `HttpTransport`;
`BrowserCapability`; `search` / `info` / `toc` / `content` / `explore`;
media and file descriptors; corpus scan and upstream reference workflows.

## v0.2 — Compatibility and pipeline depth (complete baseline)

Execution checklist: [`docs/compat-plan.md`](docs/compat-plan.md).

- Close rule/selector/JSONPath/Regex/legacy-field and JS-extension gaps observed
  in real sources and upstream Kotlin.
- Complete pipeline coverage: explore formats, RSS, file downloads,
  replace/purification evaluation, import parsing, and review/pay/login host
  actions (engine evaluates rule JS such as `loginCheckJs`, `coverDecodeJs`,
  and `imageDecode`; hosts own UI, browser, media I/O, and downloads).
- Execution control: cancellation, retries, `concurrentRate`, progress events,
  and configurable page caps.

## v0.3 — Host bridge and media hardening (complete baseline)

- Persistence traits for cookies, variables, cache, and source state.
- Browser login/challenge/verification flows and structured host events.
- QuickJS governance: timeout, memory, interruption, logging, external script
  resolution, optional host natives.
- Complete media extraction and post-processing hooks for audio, comic/image,
  video, and file sources.

## v0.4 — Core hardening (current)

- Pure decision modules (`net_core`, `parse_core`, `pipeline`, `rate_limit`)
  with deterministic unit/property tests.
- Response limits across HTTP, browser, `data:`, compression; cancellable
  chunked reads; total request timeout budgets; bounded rate-limiter registry;
  cookie domain/path/secure matching.
- JS DOM mutation target capture; per-evaluation DOM read cache; lazy element
  traversal contexts; shared content/media pipeline helpers.
- Bounded compiled-selector and compiled-rule caches; JS helper body parsing
  reuses the per-evaluation document cache; `TaskScope` converts worker panics
  to host errors and `TaskHandle::wait` cleans leftover broker requests.
- Lazy-loaded `CryptoJS` and Java/Jsoup/OkHttp shim layers: simple rule scripts
  no longer parse the full 60 KB crypto and Java compatibility bundles on every
  evaluation; all globals remain transparently available on first access.
- Task/browser cancellation stress coverage; Web tester loopback/Origin/CSRF
  and media proxy validation; CI formatting, clippy, tests, and benchmark smoke.

## v0.5 — Remaining performance and resource architecture

- Resident JS DOM tree instead of HTML string round-trips; reduce QuickJS
  context/shim setup cost for long rule pipelines.
- Full HTML/DOM/JSON parse budgets beyond the current XPath and response limits.
- Stronger explicit task-context propagation with stress/fuzz coverage.
- Split remaining large orchestration modules where shared pipeline stages
  duplicate fetch/parse/field/pagination flow.

## v1.0 — Stable library surface

- Stable Rust API and diagnostic CLI.
- Feature flags for transport/JS runtime and a minimal host example.
- Corpus regression suite, differential checks where useful, fuzz/property
  tests, and standalone benchmarks.

## Non-goals

- JVM, Rhino, or Android emulation; arbitrary Java reflection.
- Bundled browser/WebView, UI, bookshelf, players, renderer, or downloader.
- 1:1 Java API parity.
- C ABI/FFI bindings for now; revisit only after the Rust API stabilizes.

## Milestone exit criteria

- Representative corpus sources compile and run without silent degradation.
- Newly observed rule/JS patterns become regression tests.
- Key behaviors are checked against upstream Kotlin reference paths.
- `cargo fmt`, clippy with `-D warnings`, and the full test suite pass.
