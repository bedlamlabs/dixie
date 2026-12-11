# Dixie

A DOM-level CLI browser for AI agents. Render pages — JavaScript included — and get structured output (JSON, Markdown, YAML, CSV, semantic tree) without a real browser. Fast, scriptable, and pipe-friendly: JSON on stdout, diagnostics on stderr, meaningful exit codes.

**v1.0.0** — the native `dixie` binary (vendored QuickJS, no Node required) is now the canonical CLI. The npm package still ships the JS library (`@bedlamlabs/dixie`) for in-process use; the `bin/dixie.cjs` shim prefers the native binary when present and falls back to the JS bundle.

## Install

- **Release binary:** download `dixie` for your platform from [GitHub Releases](https://github.com/bedlamlabs/dixie/releases) and put it on your PATH (or next to `bin/dixie.cjs` in a checkout).
- **From source (Rust):** `cargo build --release` → `target/release/dixie`.
- **npm:** `npm install -g @bedlamlabs/dixie` (library + shim; uses the bundled JS CLI unless a native binary is found via `$DIXIE_BIN`, `./bin/dixie`, or `target/release/dixie`).

## CLI usage

The one-liner form scrapes a site directly — command and format are optional:

```bash
dixie https://example.com                  # render, JSON (default)
dixie https://example.com markdown         # positional format
dixie https://example.com --only-main-content
dixie https://news.site --format markdown --wait-for 3000
dixie render https://example.com --format json --timeout 15000
dixie links https://example.com --format json --no-js
```

### Commands

| Command | Description | Implementation |
|---|---|---|
| `render` | Render page (default command) | Native |
| `links` | Extract links and buttons | Native |
| `text` | Page text content | Native |
| `query` | Query elements by selector or text | Native |
| `semantic` | Semantic/accessibility tree view | Native |
| `snapshot` | Full structured page snapshot | Native |
| `structure` | DOM structure outline | Native |
| `forms` | Form inventory | Native |
| `a11y` | Accessibility audit | Native |
| `api` | API surface inventory | Native |
| `har` | Network activity as HAR | Native |
| `screenshot` | Screenshot (layout snapshot) | Native |
| `click` | Dispatch click on a selector | Native |
| `type` | Type into an input | Native |
| `select` | Select option(s) | Native |
| `scroll` | Scroll the page | Native |
| `keypress` | Dispatch a key press | Native |
| `diff` | Compare two snapshots | Native |
| `bench` | Benchmark a URL (median of N) | Native |
| `meta` | Version/title/size metadata as JSON | Native |
| `run` | Execute a test/script file against a URL | Native |
| `smoke` | End-to-end smoke check | Native |
| `redact` | Redact secrets from text | Native |
| `init` | Scaffold a `.dixie/` config directory | Native |
| `css-audit` | CSS audit | Native |
| `mock-record` | Record network activity as mock routes | JS-routed |
| `mock-replay` | Replay a HAR file as mock routes | JS-routed |
| `inspect` | Deep page inspection | JS-routed |
| `component` | Component inventory | JS-routed |
| `fidelity` | Render fidelity comparison | JS-routed |
| `lighthouse` | Lighthouse-style audit | JS-routed |
| `expected-calls` | Expected network calls check | JS-routed |

"JS-routed" commands are not yet in the native binary; the `bin/dixie.cjs` shim routes them to the JS implementation automatically, so the full historical surface keeps working through the one `dixie` entrypoint.

### Output formats

Positional second argument or `--format`/`-f`: `json` | `yaml` | `markdown` | `csv` | `semantic`.

### Firecrawl-style flags

| Flag | Meaning |
|---|---|
| `--markdown` | Shorthand for `--format markdown` |
| `--only-main-content` | Markdown of `<main>`/`<article>` only (implies markdown unless `--format` given later) |
| `--wait-for <ms>` | Extra settle budget after load (added to `--timeout`) |
| `--timeout <ms>` | Page budget in milliseconds (default 5000) |
| `--headers <json>` | Extra request headers, e.g. `'{"X-Api-Key":"k"}'` |
| `--no-js` | Don't execute page scripts |
| `--user-agent <ua>` | Custom User-Agent |
| `--viewport <WxH>` | Viewport size |
| `--text <str>` | `query` filter: elements containing text |
| `--selector <sel>` | `query` selector |
| `--out <file>` | Write output to a file instead of stdout |
| `--allow-private` | Allow private/loopback addresses (see Safety) |
| `--token <jwt>`, `--auth-config <path>` | Per-host auth (see below) |
| `--mode <a,b>` | Accepted for compatibility; console/errors sections are always present in JSON output |

On the roadmap (not yet implemented): `--include-tags`/`--exclude-tags` filtering, multi-format `--formats a,b`, `--extract` schema output.

### Examples

```bash
# Render a page, get JSON structure (scripts fetched and executed)
dixie render https://app.example.com

# Query by CSS selector / by text
dixie query https://app.example.com '.card'
dixie query https://app.example.com --text 'Sign in'   # exit 1 when not found — CI-friendly

# Links without executing JS (fast inventory pass)
dixie links https://example.com --no-js --format json

# Benchmark (median of N)
dixie bench https://example.com --samples 9

# Compare two snapshots
dixie diff https://a.example.com https://b.example.com
```

## Safety

By default dixie refuses private/loopback destinations and only sends credentials to trusted https origins (stripped on cross-host redirects). Localhost development targets therefore need an explicit `--allow-private`:

```bash
dixie http://localhost:3000 --allow-private
```

## Per-host auth

`~/.config/dixie/auth.conf` (override with `--auth-config`) holds per-domain credentials — static bearer tokens or login flows that mint fresh JWTs. Tokens are only ever sent to their configured host. `dixie init` scaffolds a `.dixie/` directory for local configs.

## Library (npm)

```bash
npm install @bedlamlabs/dixie
```

The package exports the in-process DOM library (`parseHTML`, collectors, query APIs) with soft-failure semantics for non-crawler consumers, plus a Vitest environment. `npm run build` produces `dist/dixie.mjs` (CLI bundle) and `dist/dixie-lib.mjs` (library bundle) — external tooling pins these artifacts, so keep `npm run build` green when touching `src/`.

## Development

```bash
cargo test && cargo build --release   # native binary + tests
npm test                              # JS library tests (vitest)
npm run build                         # dist bundles
python3 bench/bench.py --engines dixie,dixie-legacy   # performance comparison
```

Benchmark engine ids were renamed in 1.0 (`dixie-rust` → `dixie`, `dixie-ts` → `dixie-legacy`); the old flags `--dixie-rust` / `--dixie-ts-dist` still work as aliases, and pre-1.0 result files under `bench/results/` keep their historical keys.

## License

MIT — see [LICENSE](LICENSE).
