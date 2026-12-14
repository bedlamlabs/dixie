# Dixie Rust Rewrite — plan, feature ledger, benchmarks

Status source of truth for the total Rust rewrite (Hosaka run
`pi-67b95ee6957547eab8c13e16370e7989`, owner-approved 2026-12-11).
Work happens on branch `rust-rewrite` in this repo; Scout/ThriveOS cutover
happens only after the benchmark gate passes (owner decision).

## Decisions (owner-confirmed)

- Total Rust rewrite in place (`bedlamlabs/dixie`). No Node, Chrome,
  Lightpanda, or Playwright at runtime. std-only Rust except: QuickJS
  vendored in-tree (`vendor/quickjs/`, MIT) compiled static via `build.rs`,
  and OS OpenSSL/zlib via FFI for TLS/gzip. No crates.io dependencies.
- Own visual engine: HTML parser → DOM → CSS cascade/computed style →
  block/inline/flex layout → software paint → PNG screenshot. No layout
  stubs (the TS engine returned zero rects and empty computed styles).
- All current Dixie + Lightpanda + Firecrawl-local features are in the
  ledger below. PDF/Office parsing is a stretch target.
- Drop-in for Scout first: `render`/`links`/`fetch` JSON shapes and the
  renderer-broker protocol are preserved. Cutover to ThriveOS/Jobsift
  after the gate.

## Why not a from-scratch JS engine (owner decision A)

ECMAScript compliance (test262, ~50k tests) is a cliff: V8/SpiderMonkey/
JavaScriptCore are person-decades; QuickJS (~60k lines C, one expert
author, still incomplete) is the smallest serious engine. A from-scratch
interpreter in this build would fail on the Vite/React bundles Jobsift
crawls (modules, Proxy, generators, MessageChannel schedulers). The
visual engine is incremental and corpus-testable per feature; JS
correctness is all-or-nothing per script. Hence: vendored QuickJS with
our own DOM bindings (`src/js.rs`), everything else ours.

## Baseline measured 2026-12-11 (this host, N=3 median, real URLs)

Harness: `bench/bench.py` (committed). Raw: `bench/results/2026-12-11-baseline.json`.

| URL | curl ms/MB | Lightpanda md ms/MB | Dixie TS render ms/MB | Chrome dump-dom ms/MB |
|---|---|---|---|---|
| example.com | 55/6 | 282/22 (235 @wait2s) | 339/70 | 1036/191 |
| mccalebhomedesigns.com | 174/7 | 5154/46 (2206 @wait2s) | 615/79 | 2023/196 |
| thriveos.pro | 219/6 | 745/26 | 803/76 | 1798/186 |
| jobsift.app | 177/8 | 5176/32 (2184 @wait2s) | 579/74 | 1361/193 |

Findings: Lightpanda's settle policy burns its full 5s wait on 2 of 4
URLs; TS Dixie wins wall-clock there but pays a ~70MB Node floor per
spawn and emits 33–36KB JSON vs Lightpanda's 5–8.5KB markdown. Network
(curl) is 55–219ms of every engine.

**Budget gate** (per scenario, in `bench/bench.py`): dixie wall and
RSS each ≤ 25% of mean(Chrome, Lightpanda-best-mode, Dixie-TS), plus
ceilings startup ≤15ms, RSS ≤25MB static / ≤35MB JS-heavy.

## Architecture (Rust, `src/`)

- `net.rs` — HTTP/1.1 client, HTTPS via OpenSSL FFI (peer+hostname
  verified), gzip via zlib FFI, redirects, de-chunk→gunzip order, SSRF
  guard (private/loopback/CGNAT/link-local denied by default),
  `--allow-private` override.
- `dom.rs` — arena DOM, forgiving HTML parser (void/raw-text/auto-close),
  entity decoding, CSS selectors (tag/class/id/attr/descendant/comma),
  serializer, visible-text extraction.
- `render.rs` — CSS parser (@media width evaluation), cascade with
  specificity + inline styles, block/inline layout with real rects,
  TrueType glyf rasterizer (format 4/12 cmap, simple+composite glyphs),
  software paint, PNG encoder (stored DEFLATE blocks; valid PNG,
  uncompressed — compressor is future work).
- `js.rs` — QuickJS FFI + C shim (`ffi_shim.c`) for the header-inline
  Dup/Free; DOM bindings: document/element queries, textContent/innerHTML
  (+setters), attributes, appendChild/remove, addEventListener+click
  dispatch (anchor nav recorded), console capture, timers pumped after
  scripts, Promise-based `fetch()` over our HTTP client, localStorage,
  location/navigator, MessageChannel/IntersectionObserver/ResizeObserver/
  XHR stubs. Scripts execute in a fresh QuickJS context; no host APIs are
  exposed to page JS beyond the bound DOM surface above. NOTE: `vm`-style
  escape history does not apply (no Node), but the binding surface must
  be audited as it grows — page JS must never reach the Rust host.
- `main.rs` — CLI: render/links/text/query/semantic/snapshot/structure/
  forms/a11y/css-audit/api/har/meta/screenshot/click/type/select/diff/
  bench/run/smoke/redact/init; formats json/yaml/markdown/csv/semantic.

## Feature ledger vs status

Legend: ✅ working in slice · 🟡 partial · ❌ not yet (tracked below)

| Area | Feature | Status |
|---|---|---|
| CLI | render/links/text/query/screenshot/semantic/snapshot/structure/forms/a11y/css-audit/api/har/meta/diff/bench/run/smoke(JSON)/redact/init | ✅ |
| CLI | mock-record/mock-replay/inspect/component/fidelity/lighthouse/expected-calls | ❌ exit 2 unimplemented (explicit) |
| Output | JSON (Scout PageContent superset incl. `html`), YAML, Markdown, semantic tree, CSV links | ✅ |
| Network | HTTP, HTTPS (verified), redirects, gzip, chunked, per-host bearer auth (`~/.config/dixie/auth.conf`: static token or login-mint with JWT cache; host-scoped, stripped on cross-host redirects; localStorage-seeded), legacy `--token` | 🟡 cookie jar not yet |
| Security | SSRF deny-by-default in-binary, sandbox process per render is the *binary itself* (one-shot process), resource caps (timeout/interrupt deadline) | 🟡 memory ceiling not enforced |
| DOM/JS | parser, selectors, events (click), forms mutation, timers, fetch(), storage, console/errors capture | 🟡 module scripts (`type=module`/imports) not bundled — recorded as script failures; `spa-module-fetch` worktree learnings to fold in |
| Visual | cascade/computed (subset props), media width, block/inline layout, real rects, TTF text paint, PNG screenshot, backgrounds | 🟡 flex/grid not implemented (blocks flow as stacked blocks); no image decoding (alt text + placeholder boxes); no animations/canvas/WebGL |
| Collectors | links/buttons/headings/forms/images/meta/JSON-LD/text/structure counts | ✅ (forms fields simplified) |
| QA | run test files, JSON smoke config, snapshot/diff, HAR export | 🟡 TS smoke configs unsupported; HAR record/replay ❌ |
| Surfaces | MCP stdio/HTTP, CDP serve, localhost REST, batch/crawl/map, schema extraction | ❌ not yet (next milestone) |
| Documents | PDF/Office parse | ❌ stretch |

## Firecrawl diff (learned from firecrawl/firecrawl README + controllers; AGPL — shapes only, no code)

Take: scrape format breadth (markdown/html/links/screenshot/branding/
summary/schema-JSON, `onlyMainContent`), actions, crawl (limits/depth/
exclude paths) + map (relevance-ordered URL discovery) + batch-scrape
async jobs, parse-upload for documents, change-tracking via snapshots,
`llms.txt` generation, robots.txt respect, provenance marking, MCP
`init` ergonomics, localhost v2-API `serve` shape.
Leave: cloud fallback, search/Alexandria/Agent/Interact-as-LLM-service
(all need external services; we take only deterministic subsets),
credits/accounts. Note Firecrawl Local itself shells to system Chrome
for JS pages — the dependency this rewrite eliminates.

Lightpanda takeaways baked in: semantic_tree_text as an agent view,
wait-until/selector/script/terminate semantics (with the settle-at-
stability fix), strip modes (planned), cookie jar (planned), CDP+MCP
surfaces (planned), SSRF block lists (done, URL/CIDR forms partial).

## Remaining work to contract-complete (ordered)

1. Module script loading/bundling (fold in `spa-module-fetch` worktree
   `fix/spa-module-fetch` @5c20287 learnings; own module loader).
2. Flex layout (then grid if corpus demands); image decode (PNG/JPEG/WebP
   own decoders or OS FFI); deflate compressor for PNG size.
3. MCP stdio+HTTP, CDP serve, localhost REST, batch/crawl/map commands.
4. HAR record/replay, mock routes, expected-calls, fidelity diff command,
   TS smoke-config compatibility decision.
5. Cookie jar persistence (per-domain bearer/login auth acquisition
   shipped via auth.conf; cookie sessions remain).
6. Memory ceiling enforcement; binding-surface security audit.
7. PDF/Office parse (stretch).
8. Scout contract suite (86 tests) + TS Dixie suite golden suite against
   the new binary; fleet install via repair-crawler-host.sh swap.

## Renderer hardening 2026-12-14

- Render JSON embeds JSON-LD safely: valid `application/ld+json` blocks stay
  structured under `meta.jsonLd`; malformed blocks become escaped JSON strings
  (std-only validator in `src/main.rs`, `json_is_valid` / `jsonld_json`), so one
  bad block can no longer invalidate the whole stdout document. Test:
  `tests::jsonld_blocks_cannot_break_render_json`.
- `build.rs` library probes are target-aware: the zlib search now includes
  `/usr/lib/aarch64-linux-gnu` (it already covered x86_64), runtime sonames
  (`libz.so.1`, `libssl.so.3`) are accepted without `-dev` symlinks, and a
  missing library emits a `cargo:warning` instead of silently dropping
  `has_zlib` / `has_openssl`.
- Release matrix covers the Scout fleet architectures: `macos-arm64`,
  `macos-x64` (Intel Mac, native `macos-13` runner), `linux-x64` and
  `linux-aarch64` (cross-compiled for the Raspberry Pi fleet).

## Build / test / bench

```bash
cargo test --release
cargo build --release            # target/release/dixie (1.6MB)
./target/release/dixie https://example.com --format markdown
./target/release/dixie screenshot https://mccalebhomedesigns.com --out /tmp/mhd.png
python3 bench/bench.py --label <name>   # budget gate; exit 1 over budget
```
