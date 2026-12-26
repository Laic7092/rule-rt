# RuleRT

A Rust runtime library for declarative content-source rules, including the
Legado book-source JSON format. Rules compile into native plans; JavaScript
rules run in a small QuickJS sandbox. It is an engine library, not an app.

See [`ROADMAP.md`](ROADMAP.md) for status and milestones, and
[`docs/host-bridge.md`](docs/host-bridge.md) for the host integration API.

## Capabilities

- Legado book, RSS, and review pipelines: `search` / `info` / `toc` / `content`
- Native single-file JavaScript book sources (`sources/*.js`): structured
  `defineSource({...})` declarations, machine-readable variable schema,
  DOM/rule helpers, async/Promise actions, compile reports; legacy Legado JSON
  imports auto-convert to this format. See
  [`docs/native-js-sources.md`](docs/native-js-sources.md)
- CSS, XPath, JSONPath, regex, template, and rule-chain evaluation
- QuickJS rules with a compact `java.*` / `Packages.*` compatibility bridge
- Async HTTP client with cookies, charsets, retries, proxy, compression, and a
  callback-based host transport (no host polling or blocking)
- Analysis, import/share parsing, replace rules, media descriptors, and
  cancellation
- Injectable async host bridge for HTTP transport, browser/login flows,
  storage, cookies, variables, events, and callback-based source sessions
- Compile reports with per-field issues and `native` / `needs_js` / `unsupported`
- Cargo features: `http` (built-in `reqwest` transport) and `js` (QuickJS),
  both enabled by default

Not provided by the engine: browser/WebView rendering, UI, playback,
image rendering, downloading, JVM/Android emulation, or arbitrary Java
reflection. Unsupported behavior returns explicit errors or diagnostics.

## Build and test

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
cargo run --release --example bench_core
```

The lightweight benchmark prints JSON lines for compile, HTML parse, search
pipeline, host-transport, and JavaScript rule paths; pass an iteration count
as the first argument for longer local baselines.

本地手工测试 Web UI:

```sh
cargo run --release --bin rule-rt-web
# 打开 http://127.0.0.1:8787/
```

CLI:

```sh
cargo run --release -- inspect sources/wenku8.js
cargo run --release -- search sources/wenku8.js "我的" 1
cargo run --release -- info sources/wenku8.js https://www.wenku8.net/book/1.htm
cargo run --release -- toc sources/wenku8.js https://www.wenku8.net/book/1.htm
cargo run --release -- content sources/wenku8.js https://www.wenku8.net/book/1.htm https://www.wenku8.net/novel/0/1/2.htm
cargo run --release -- convert old-legado-source.json > source.js
```

## Corpus

```sh
node scripts/fetch-shuyuan.mjs 30 50
cargo run --example corpus_scan -- corpus/shuyuan
```

The upstream Kotlin Legado reference checkout can be created with
`./scripts/fetch-legado-upstream.sh`.

## Layout

```text
src/spec.rs      Legado JSON models
src/compile.rs   source compilation and reports
src/rule.rs      rule parser / planner / evaluator
src/dom.rs       HTML tree and extraction
src/js.rs        QuickJS host and JS bridge
src/js_shim.js      core DOM / Java compatibility shim
src/js_shim_java.js lazily loaded Java, Jsoup, OkHttp and source bindings
src/http.rs      async HTTP client and callback transport
src/async_runtime.rs worker pool, callback waits, and bounded task scopes
src/net_core.rs  pure HTTP policy/decoding decisions
src/session.rs   callback-based SourceSession/RssSession operation launchers
src/native_js.rs native JS source describe/validate/run + report schema
src/convert.rs   legacy Legado JSON -> native JS source converter
src/js_shim_native.js legado.fetch/dom/rule/vars helpers
src/pipeline.rs  shared body/item/media pipeline helpers
src/parse_core.rs pure HTML preprocessing helpers
src/engine.rs    search / info / toc / content pipeline
src/bin/         CLI
examples/        host, task, benchmark, and corpus tools
scripts/         corpus fetcher
tests/           pipeline and compatibility tests
```
