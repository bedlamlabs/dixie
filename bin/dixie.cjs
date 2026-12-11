#!/usr/bin/env node

// Shell wrapper for the Dixie CLI.
// npm requires bin scripts to be .js or extensionless, and existing
// callers pass this file to `node` directly (e.g. Scout's renderer
// broker) — so this shim stays plain Node-runnable CJS.
//
// Resolution order:
//   1. Native `dixie` binary (the canonical implementation):
//      $DIXIE_BIN, then ./dixie beside this shim (release packaging),
//      then ../target/release/dixie (repo build), then ../dixie.
//   2. Bundled JS build (dist/dixie.mjs, `npm run build`) via dynamic
//      import in this process — no tsx transpile, no extra node spawn.
//   3. tsx bootstrap of bin/dixie.ts (dev checkouts without a build).
//
// Commands the native binary does not implement yet are routed to the
// JS implementation (step 2/3) so the full historical surface keeps
// working through the one `dixie` entrypoint.

const { resolve, dirname } = require('path');
const { existsSync } = require('fs');
const { pathToFileURL } = require('url');
const { execFileSync } = require('child_process');

// Commands implemented by the native binary. Anything else that looks
// like a command word is routed to the JS implementation.
const NATIVE_COMMANDS = new Set([
  'render', 'links', 'text', 'query', 'screenshot', 'semantic',
  'snapshot', 'structure', 'forms', 'a11y', 'api', 'har', 'diff',
  'bench', 'meta', 'click', 'type', 'select', 'scroll', 'keypress',
  'run', 'smoke', 'init', 'redact', 'css-audit',
]);

function nativeCandidates() {
  const here = __dirname;
  const repo = resolve(here, '..');
  const out = [];
  if (process.env.DIXIE_BIN) out.push(process.env.DIXIE_BIN);
  out.push(resolve(here, 'dixie'));
  out.push(resolve(repo, 'target', 'release', 'dixie'));
  out.push(resolve(repo, 'dixie'));
  return out;
}

function wantsNative(argv) {
  const first = argv[0];
  if (!first) return true; // bare `dixie` -> native prints usage/errors
  if (first.startsWith('-')) return true; // --help/--version/flags
  if (/^(https?:\/\/|data:|file:\/\/)/.test(first) || first === '-') return true; // bare site
  return NATIVE_COMMANDS.has(first);
}

const args = process.argv.slice(2);
if (wantsNative(args)) {
  for (const candidate of nativeCandidates()) {
    if (existsSync(candidate)) {
      try {
        execFileSync(candidate, args, { stdio: 'inherit', env: process.env });
        process.exit(0);
      } catch (err) {
        // Native binary ran and exited nonzero: propagate. ENOENT here
        // means the "binary" was not executable — fall through to JS.
        if (err && err.code === 'ENOENT') continue;
        process.exit(err.status ?? 1);
      }
    }
  }
}

const bundle = resolve(__dirname, '..', 'dist', 'dixie.mjs');

if (existsSync(bundle)) {
  import(pathToFileURL(bundle).href).catch((err) => {
    console.error(err?.stack || String(err));
    process.exit(1);
  });
} else {
  const entry = resolve(__dirname, 'dixie.ts');

  // tsx may be hoisted to the project root or nested in our own node_modules.
  let tsxBin;
  try {
    const tsxPkg = require.resolve('tsx/package.json', { paths: [resolve(__dirname, '..')] });
    tsxBin = resolve(dirname(tsxPkg), 'dist', 'cli.mjs');
  } catch {
    tsxBin = 'tsx';
  }

  try {
    execFileSync(process.execPath, [tsxBin, entry, ...args], {
      stdio: 'inherit',
      env: process.env,
    });
  } catch (err) {
    process.exit(err.status ?? 1);
  }
}
