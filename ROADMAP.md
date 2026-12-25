# RuleRT Roadmap

RuleRT (`rule-rt`, Rust library `rule_rt`) is a runtime library for
declarative content-source rules. Legado source JSON is an input format;
Kotlin Legado is the semantic north star, not a runtime to emulate.

## Principles

- **Library, not app.** UI, bookshelf, login screens, playback, and download
  UX belong to the host.
- **Explicit over silent.** Unsupported behavior appears in compile diagnostics
  or as a typed runtime error.
- **Host capabilities are protocols.** Network, browser, and persistence are
  injected through traits.

## Status

v0.1–v0.4 are complete: rule compilation and diagnostics, the
CSS/XPath/JSONPath/Regex/template engine, QuickJS sandbox, host bridge and task
protocol, HTTP session with replaceable transport, book/RSS/review pipelines,
media descriptors, persistence traits, cancellation, and core hardening.
Remaining work is tracked below.

## v0.5 — Performance and resource architecture

- Resident JS DOM tree instead of HTML string round-trips; reduce QuickJS
  context/shim setup cost for long rule pipelines.
- Full HTML/DOM/JSON parse budgets beyond the current XPath and response limits.
- Stronger explicit task-context propagation with stress coverage.
- Split remaining large orchestration modules where shared pipeline stages
  duplicate fetch/parse/field/pagination flow.

## v1.0 — Stable library surface

- Stable Rust API and diagnostic CLI.
- Feature flags for transport/JS runtime and a minimal host example.
- Corpus regression suite and standalone benchmarks.
- `cargo fmt`, clippy with `-D warnings`, full test suite, and minimal-feature
  build pass in CI.

## Non-goals

- JVM, Rhino, or Android emulation; arbitrary Java reflection.
- Bundled browser/WebView, UI, bookshelf, players, renderer, or downloader.
- 1:1 Java API parity.
- C ABI/FFI bindings before the Rust API stabilizes.
