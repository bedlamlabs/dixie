#!/usr/bin/env python3
"""Dixie benchmark harness — baseline vs budget gate.

Engines: dixie (this repo, target/release/dixie), dixie-legacy (JS bundle,
pre-1.0 result files use the dixie-rust/dixie-ts keys; renamed in 1.0 with
flag aliases kept for old invocations), dixie-ts (current
TypeScript Dixie dist bundle), lightpanda, headless Chrome (Google
Chrome), headless Chromium (separate binary, reference column only;
not part of the budget aggregate).
Scenarios: real URLs (no local fixtures for the gate; network included
identically for every engine).
Budget rule (owner contract): per scenario, wall time and peak RSS of
dixie must each be <= 25% of the aggregate mean of
(Chrome, Lightpanda-best-mode, dixie-legacy). Ceilings: startup <= 15ms is
measured on --version; RSS <= 25MB static / <= 35MB JS-heavy scenarios
(example.com = static; the rest = JS-heavy for ceiling purposes).

Usage: python3 bench/bench.py [--runs N] [--engines a,b] [--label name]
       [--dixie PATH] [--dixie-legacy-dist PATH] (--dixie-rust/--dixie-ts-dist accepted as aliases) [--out results.json]
Exit code 0 when every scenario is within budget, 1 otherwise.
"""
import argparse, json, re, statistics, subprocess, sys, time
from pathlib import Path

DEFAULT_URLS = [
    "https://example.com",
    "https://mccalebhomedesigns.com",
    "https://thriveos.pro",
    "https://jobsift.app",
]
STATIC_URLS = {"https://example.com"}
CHROME_CANDIDATES = [
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "chromium", "google-chrome", "chromium-browser",
]
CHROMIUM_CANDIDATES = [
    "/opt/homebrew/bin/chromium",
    "chromium", "chromium-browser",
]
REPO = Path(__file__).resolve().parent.parent


def time_wrap(argv):
    """Run argv under /usr/bin/time -l (macOS) or /usr/bin/time -v (Linux)."""
    import platform
    if platform.system() == "Darwin":
        return ["/usr/bin/time", "-l"] + argv
    return ["/usr/bin/time", "-v"] + argv


def parse_rss_macos(stderr: str) -> int:
    m = re.search(r"(\d+)\s+maximum resident set size", stderr)
    return int(m.group(1)) // 1024 // 1024 if m else -1


def parse_rss_linux(stderr: str) -> int:
    m = re.search(r"Maximum resident set size \(kbytes\):\s*(\d+)", stderr)
    return int(m.group(1)) // 1024 if m else -1


def run_once(argv, timeout=60):
    t0 = time.time()
    try:
        p = subprocess.run(time_wrap(argv), capture_output=True, text=True, timeout=timeout)
        wall = (time.time() - t0) * 1000
        rss = parse_rss_macos(p.stderr)
        if rss < 0:
            rss = parse_rss_linux(p.stderr)
        return {"wallMs": round(wall), "rssMB": rss, "rc": p.returncode,
                "outBytes": len(p.stdout.encode())}
    except subprocess.TimeoutExpired:
        return {"wallMs": round((time.time() - t0) * 1000), "rssMB": -1,
                "rc": "timeout", "outBytes": 0}
    except FileNotFoundError as e:
        return {"wallMs": -1, "rssMB": -1, "rc": f"missing: {e}", "outBytes": 0}


def find_chrome(explicit=None):
    if explicit:
        return explicit
    import shutil
    for c in CHROME_CANDIDATES:
        if Path(c).exists() or shutil.which(c):
            return c
    return None


def find_chromium(explicit=None):
    if explicit:
        return explicit
    import glob, shutil
    home = Path.home()
    patterns = [
        str(home / "Library/Caches/ms-playwright" / "chromium_headless_shell-*" / "chrome-headless-shell-mac-arm64" / "chrome-headless-shell"),
        str(home / "Library/Caches/ms-playwright" / "chromium_headless_shell-*" / "chrome-linux" / "headless_shell"),
        str(home / ".cache/ms-playwright" / "chromium_headless_shell-*" / "chrome-linux" / "headless_shell"),
    ]
    for pat in patterns:
        hits = glob.glob(pat)
        if hits:
            # Numeric revision sort (lexical puts 999 above 1200).
            def rev(p):
                m = re.search(r"-(\d+)", p)
                return int(m.group(1)) if m else 0
            return sorted(hits, key=rev)[-1]
    for c in CHROMIUM_CANDIDATES:
        if Path(c).exists() or shutil.which(c):
            return c
    return None


def engine_commands(url, engines, dixie_rust, dixie_ts_dist, chrome, chromium=None):
    cmds = {}
    if "dixie" in engines:
        cmds["dixie"] = [dixie_rust, "render", url, "--format", "json", "--timeout", "15000"]
    if "dixie-legacy" in engines:
        cmds["dixie-legacy"] = ["node", dixie_ts_dist, "render", url, "--format", "json", "--timeout", "15000"]
    if "lightpanda" in engines:
        cmds["lightpanda-md"] = ["lightpanda", "fetch", "--dump", "markdown", "--wait-until", "done", url]
        cmds["lightpanda-md-w2s"] = ["lightpanda", "fetch", "--dump", "markdown", "--wait-ms", "2000", url]
        cmds["lightpanda-semantic"] = ["lightpanda", "fetch", "--dump", "semantic_tree_text", "--wait-until", "done", url]
    if "chrome" in engines and chrome:
        cmds["chrome-dumpdom"] = [chrome, "--headless", "--disable-gpu", "--no-sandbox",
                                  "--virtual-time-budget=8000", "--dump-dom", url]
    if "chromium" in engines and chromium:
        # Playwright headless-shell binaries are headless by construction
        # and reject/ignore --headless; full Chromium needs the flag.
        if "headless" in Path(chromium).name:
            cmds["chromium-headless"] = [chromium, "--no-sandbox",
                                         "--virtual-time-budget=8000", "--dump-dom", url]
        else:
            cmds["chromium-headless"] = [chromium, "--headless", "--disable-gpu", "--no-sandbox",
                                         "--virtual-time-budget=8000", "--dump-dom", url]
    if "curl" in engines:
        cmds["curl"] = ["curl", "-s", "-A", "Mozilla/5.0", url]
    return cmds


def median_of(runs, key):
    ok = [r[key] for r in runs if isinstance(r.get("rc"), int) and r["rc"] == 0 and r[key] > 0]
    return statistics.median(ok) if ok else None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("--label", default="run")
    ap.add_argument("--engines", default="dixie,dixie-legacy,lightpanda,chrome,chromium,curl")
    ap.add_argument("--urls", default=",".join(DEFAULT_URLS))
    ap.add_argument("--dixie", "--dixie-rust", dest="dixie_rust", default=str(REPO / "target/release/dixie"))
    ap.add_argument("--dixie-legacy-dist", "--dixie-ts-dist", dest="dixie_ts_dist", default=str(REPO / "dist/dixie.mjs"))
    ap.add_argument("--chrome", default=None)
    ap.add_argument("--chromium", default=None)
    ap.add_argument("--out", default=None)
    ap.add_argument("--skip-budget", action="store_true", help="measure only, never fail")
    args = ap.parse_args()

    engines = set(args.engines.split(","))
    urls = args.urls.split(",")
    chrome = find_chrome(args.chrome)
    if "chrome" in engines and not chrome:
        print("chrome not found; skipping chrome engine", file=sys.stderr)
        engines.discard("chrome")
    chromium = find_chromium(args.chromium)
    if "chromium" in engines and not chromium:
        print("chromium not found; skipping chromium engine", file=sys.stderr)
        engines.discard("chromium")

    results = {"label": args.label, "runsPerEngine": args.runs, "scenarios": {}}
    failures = []

    # startup ceiling: dixie --version wall, median of 5 after one warmup
    # (a single cold-cache invocation once measured 150ms vs <5ms warm).
    startup = None
    if "dixie" in engines:
        run_once([args.dixie_rust, "--version"], timeout=10)
        s_runs = [run_once([args.dixie_rust, "--version"], timeout=10) for _ in range(5)]
        s_wall = median_of(s_runs, "wallMs")
        startup = {"wallMs": s_wall, "runs": s_runs}
    results["dixieStartup"] = startup
    if startup and startup["wallMs"] > 15 and not args.skip_budget:
        failures.append(f"startup {startup['wallMs']}ms > 15ms ceiling")

    for url in urls:
        results["scenarios"][url] = {}
        for name, argv in engine_commands(url, engines, args.dixie_rust, args.dixie_ts_dist, chrome, chromium).items():
            runs = [run_once(argv) for _ in range(args.runs)]
            results["scenarios"][url][name] = {
                "medianWallMs": median_of(runs, "wallMs"),
                "medianRssMB": median_of(runs, "rssMB"),
                "medianOutKB": round(median_of(runs, "outBytes") / 1024, 1) if median_of(runs, "outBytes") else None,
                "okRuns": sum(1 for r in runs if r["rc"] == 0),
                "runs": runs,
            }
            m = results["scenarios"][url][name]
            print(f"{url} {name}: {m['medianWallMs']}ms {m['medianRssMB']}MB ok={m['okRuns']}/{args.runs}", flush=True)

        if args.skip_budget or "dixie" not in engines:
            continue
        sc = results["scenarios"][url]
        rust = sc.get("dixie", {})
        # aggregate components: chrome-dumpdom, lightpanda best (min wall mode), dixie-legacy
        def comp_wall(key):
            v = sc.get(key, {}).get("medianWallMs")
            return v
        lp_walls = [sc[k]["medianWallMs"] for k in sc if k.startswith("lightpanda") and sc[k]["medianWallMs"]]
        lp_rsss = [sc[k]["medianRssMB"] for k in sc if k.startswith("lightpanda") and sc[k]["medianRssMB"]]
        agg_wall_parts = [x for x in [comp_wall("chrome-dumpdom"), comp_wall("dixie-legacy"), (min(lp_walls) if lp_walls else None)] if x]
        agg_rss_parts = [x for x in [sc.get("chrome-dumpdom", {}).get("medianRssMB"), sc.get("dixie-legacy", {}).get("medianRssMB"), (min(lp_rsss) if lp_rsss else None)] if x]
        if rust.get("medianWallMs") and agg_wall_parts:
            budget = 0.25 * statistics.mean(agg_wall_parts)
            if rust["medianWallMs"] > budget:
                failures.append(f"{url} wall {rust['medianWallMs']}ms > 25% budget {budget:.0f}ms")
        if rust.get("medianRssMB") and agg_rss_parts:
            budget = 0.25 * statistics.mean(agg_rss_parts)
            ceiling = 25 if url in STATIC_URLS else 35
            if rust["medianRssMB"] > budget or rust["medianRssMB"] > ceiling:
                failures.append(f"{url} RSS {rust['medianRssMB']}MB > min(25% budget {budget:.0f}MB, ceiling {ceiling}MB)")

    out = Path(args.out) if args.out else REPO / "bench" / "results" / f"{args.label}.json"
    out.parent.mkdir(parents=True, exist_ok=True)
    results["budgetFailures"] = failures
    out.write_text(json.dumps(results, indent=1))
    print(f"results: {out}")
    if failures:
        print("BUDGET FAILURES:")
        for f in failures:
            print(f"  - {f}")
        return 1
    print("budget: PASS (all scenarios within 25% aggregate + ceilings)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
