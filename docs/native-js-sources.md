# Native JavaScript book sources

`rule-rt` keeps legacy Legado book-source JSON as an import-compatible input
format and uses a single-file JavaScript format as its native source format.
A `.js` source is compiled through the same API as JSON:

```rust
let source = engine.compile_source(&std::fs::read_to_string("sources/zxcs.js")?)?;
```

`compile_json` remains as an alias. Formats are detected automatically:
`defineSource({...})`, `export default {...}`, or `module.exports = {...}`
select the native JS format; everything else goes through the legacy Legado
JSON compiler.

## Declaration

A source declares one object and implements its actions as methods:

```js
defineSource({
  meta: {
    name: "轻小说文库",
    url: "https://www.wenku8.net",
    type: "text",              // text | audio | comic | file | video | 0..4
    group: "轻小说, 在线, 需登录",
    header: { "Sec-Fetch-Site": "none" },
    loginUrl: "https://www.wenku8.net/login.php",
    explore: [
      { title: "热门", url: "/modules/article/toplist.php?page={{page}}" }
    ],
    description: "多行说明",
  },
  variables: [
    { name: "wenku8_user", label: "账号", required: true },
    { name: "wenku8_pass", label: "密码", required: true, secret: true }
  ],
  capabilities: ["search", "explore", "info", "toc", "content", "login"],

  async login() {},
  async search(keyword, page) {},       // BookItem[]
  async explore(page, category) {},     // BookItem[]; category is an explore entry URL
  async bookInfo(bookUrl) {},           // BookItem
  async chapterList(tocUrl) {},         // [{ title, url, ... }]
  async chapterContent(chapterUrl) {},  // string
});
```

Actions can be synchronous or `async` and may return a `Promise`; the runtime
drives the QuickJS job queue and host I/O completions until the action settles.
`legado.fetch` and `legado.http.*` start real concurrent host requests and
return Promises, so `Promise.all([legado.fetch(a), legado.fetch(b)])` overlaps
both network requests. While waiting for host I/O, the JS execution timeout is
paused and cancellation is still checked.

The source script is evaluated once into the QuickJS baseline context for that
source and reused by subsequent actions (the session is rebuilt after a bounded
number of evaluations). Metadata and function names are extracted into
`CompileReport`:

- `report.variables`: machine-readable `SourceVariable[]` (`name`, `label`,
  `description`, `required`, `secret`, `defaultValue`)
- `report.functions`: implemented actions (`search`, `explore`, `info`, `toc`,
  `content`, `login`, `download`)
- `report.issues`: missing functions for declared capabilities, duplicate/invalid
  variables, unknown source types, unsupported capabilities

## `legado` host helpers

Inside a source, `legado` (also `ctx`) provides:

- `legado.fetch(urlTemplate, baseUrl?)` — returns a `Promise` resolving to
  `{ body, text, code, url, headers, header(name), json() }`. It renders a
  Legado URL template with the current operation variables (`{{key}}`,
  `{{page}}`, source variables, URL options like `,{"method":"POST"}`) and
  fetches through the async engine HTTP path. Multiple calls run concurrently.
- `legado.http.get(url, headers?)` / `.post(url, body, headers?)` / `.request(...)`
  — asynchronous HTTP helpers returning Promises with the same response shape
- `legado.cookies.get(url?)` / `.set(url, value)`
- `legado.vars.raw()` / `.get(name)` / `.set(name, value)`
- `legado.dom(html)` — a Jsoup-like DOM wrapper with `.select(css)`,
  `.text()`, `.attr()`, `.html()`, `.remove()`, etc.
- `legado.rule(html, rule, baseUrl?)` — evaluate a Legado rule (CSS, XPath,
  JSONPath, template, regex, `@js:`) against HTML/JSON/text
- `legado.ruleList(html, rule, baseUrl?)`
- `legado.elements(html, rule, baseUrl?)` — element wrappers for list rules
- `legado.render(template, baseUrl?)`, `legado.resolve(value, baseUrl?)`
- `legado.jsonPath(data, path)`, `legado.replace(text, rule, baseUrl?)`
- `legado.evalScript(script, html, baseUrl?)`
- `legado.encodeURI(text, charset?)` (supports GBK for legacy Chinese sites)
- `legado.log(message)`, `legado.sleep(ms)`

The existing Legado compatibility globals (`java`, `source`, `cookie`,
`Packages`, `Jsoup`, ...) remain available, so complex video/crypto helpers can
be reused.

## Importing legacy JSON

`Engine::import_text` / `rule-rt-web` convert every imported legacy book source
automatically:

```rust
let imported = engine.import_text(old_json_or_share_link)?;
// imported.book_sources: original JSON values (compat inspection)
// imported.book_scripts: converted defineSource(...) scripts
let source = engine.compile_source(&imported.book_scripts[0])?;
```

Raw `.js` sources are accepted by import too and returned in `book_scripts`.
The conversion keeps the original rules in a `const RULES = {...}` block and
generates async `search/explore/bookInfo/chapterList/chapterContent` methods
built on `legado.fetch`/`legado.elements`/`legado.rule`, so imported sources run
through the native JS pipeline and can be edited as normal JavaScript.

CLI conversion:

```sh
cargo run --release -- convert legacy.json > source.js
```

## Examples

- `sources/zxcs.js` — file source, `legado.fetch`, source variables, download
  links
- `sources/wenku8.js` — login flow, GBK search, `legado.dom` content decoding,
  source variables and explore entries
