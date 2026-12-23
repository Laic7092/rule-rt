# Upstream Kotlin Legado reference

The correctness reference for this library is the official Kotlin Legado
implementation:

- Repository: <https://github.com/LegadoTeam/legado>
- Local checkout: `upstream/legado/` (git-ignored, not part of this repo)

It is a source/behavior reference only. Do not treat the old Rust
`legado-engine` as the target.

## Fetch or refresh

Use the helper script:

```sh
./scripts/fetch-legado-upstream.sh
```

The script sparse-clones with `--depth 1 --filter=blob:none` into
`upstream/legado/` and checks out only the engine-relevant directories:

- `app/src/main/java/io/legado/app/model/` — rule engine, analysis, web book,
  RSS, `jsSource`
- `app/src/main/java/io/legado/app/help/` — JS extensions, Rhino helpers,
  HTTP, WebView, crypto, source helpers
- `app/src/main/java/io/legado/app/utils/`
- `app/src/main/java/io/legado/app/constant/`
- `app/src/main/java/io/legado/app/data/entities/`
- `app/src/main/java/io/legado/app/service/`
- `app/src/main/java/io/legado/app/web/` and `api/`
- `app/src/test/` and `app/src/androidTest/`
- `app/src/main/assets/defaultData/` — default sources, RSS, HTTP TTS data
- `app/src/main/assets/web/help/md/` — official rule/JS/XPath/RSS/TTS docs
- `modules/rhino/src/` — upstream Rhino/JS integration reference

Android UI resources, fonts/images, the `modules/web` frontend, and build
artifacts are intentionally excluded. Add another directory on demand:

```sh
git -C upstream/legado sparse-checkout add <path>
```

A custom destination can be passed as the first argument:

```sh
./scripts/fetch-legado-upstream.sh /path/to/legado
```
