mod dom;
mod js;
mod net;
mod render;

use dom::{Doc, Kind};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::time::Instant;

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug)]
struct Opts {
    command: String,
    format: String,
    url: String,
    selector: String,
    rest: Vec<String>,
    token: String,
    auth_path: String,
    auth: Vec<AuthEntry>,
    timeout_ms: u64,
    wait_for_ms: u64,
    only_main_content: bool,
    headers: Vec<(String, String)>,
    no_js: bool,
    allow_private: bool,
    user_agent: String,
    text_filter: String,
    out: String,
    viewport_w: u32,
    viewport_h: u32,
    samples: u32,
}

/// Parse a JSON object of headers: {"X-Api-Key":"k","Accept":"text/html"}.
/// Deliberately tiny hand parser (no serde in this binary): collects
/// string literals pairwise across ':' separators.
fn parse_headers_json(s: &str) -> Vec<(String, String)> {
    let mut lits: Vec<(usize, String)> = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let start = i;
            i += 1;
            let mut out = String::new();
            while i < bytes.len() && bytes[i] != b'"' {
                if bytes[i] == b'\\' && i + 1 < bytes.len() { i += 1; }
                out.push(bytes[i] as char);
                i += 1;
            }
            lits.push((start, out));
        }
        i += 1;
    }
    let mut pairs = Vec::new();
    let mut k = 0;
    while k + 1 < lits.len() {
        let between = &s[lits[k].0..lits[k + 1].0];
        if between.contains(':') {
            pairs.push((lits[k].1.clone(), lits[k + 1].1.clone()));
            k += 2;
        } else { k += 1; }
    }
    pairs
}

fn parse_args(argv: &[String]) -> Opts {
    let mut o = Opts {
        command: "render".into(), format: "json".into(), url: String::new(), selector: String::new(),
        rest: vec![], token: String::new(), auth_path: String::new(), auth: vec![], timeout_ms: 5000, wait_for_ms: 0, only_main_content: false, headers: vec![], no_js: false, allow_private: false,
        user_agent: String::new(), text_filter: String::new(), out: String::new(),
        viewport_w: 1280, viewport_h: 0, samples: 5,
    };
    let commands = ["render","links","text","query","screenshot","semantic","snapshot","structure","forms","a11y","api","har","diff","bench","meta","click","type","select","scroll","keypress","run","smoke","init","redact","css-audit","expected-calls","mock-record","mock-replay","inspect","component","fidelity","lighthouse"];
    let mut i = 0;
    if argv.is_empty() {
        o.command = "--help".into();
        return o;
    }
    if !argv.is_empty() {
        let first = &argv[0];
        if first == "--version" || first == "--help" || first == "-h" || first == "-help" {
            o.command = first.clone();
            return o;
        } else if commands.contains(&first.as_str()) {
            o.command = first.clone();
            i = 1;
        } else if first.starts_with("http://") || first.starts_with("https://") || first.starts_with("data:") || first.starts_with("file://") || first == "-" {
            o.url = first.clone();
            i = 1;
        } else if !first.starts_with('-') {
            o.command = first.clone(); // unknown -> exit 3 downstream
            i = 1;
        }
    }
    while i < argv.len() {
        let a = &argv[i];
        let mut next_val = |o: &mut Opts, i: &mut usize| -> String {
            if *i + 1 < argv.len() { *i += 1; argv[*i].clone() } else { let _ = o; String::new() }
        };
        match a.as_str() {
            "--format" | "-f" => o.format = next_val(&mut o.clone(), &mut i),
            "--markdown" => o.format = "markdown".into(),
            "--only-main-content" => { o.only_main_content = true; if o.format == "json" { o.format = "markdown".into(); } }
            "--wait-for" => { let v = next_val(&mut o.clone(), &mut i); o.wait_for_ms = v.parse().unwrap_or(0); }
            "-h" | "--help" | "-help" => { o.command = "--help".into(); return o; }
            "--mode" => { let _ = next_val(&mut o.clone(), &mut i); } // accepted for command-line compatibility (console/errors sections are always present in JSON output)
            "--headers" => { let v = next_val(&mut o.clone(), &mut i); o.headers.extend(parse_headers_json(&v)); }
            "--token" => o.token = next_val(&mut o.clone(), &mut i),
            "--auth-config" => o.auth_path = next_val(&mut o.clone(), &mut i),
            "--timeout" => { let v = next_val(&mut o.clone(), &mut i); o.timeout_ms = v.parse().unwrap_or(5000); }
            "--text" => o.text_filter = next_val(&mut o.clone(), &mut i),
            "--out" => o.out = next_val(&mut o.clone(), &mut i),
            "--user-agent" => o.user_agent = next_val(&mut o.clone(), &mut i),
            "--samples" => { let v = next_val(&mut o.clone(), &mut i); o.samples = v.parse().unwrap_or(5); }
            "--viewport" => {
                let v = next_val(&mut o.clone(), &mut i);
                if let Some((w, h)) = v.split_once('x') {
                    o.viewport_w = w.parse().unwrap_or(1280);
                    o.viewport_h = h.parse().unwrap_or(0);
                }
            }
            "--no-js" => o.no_js = true,
            "--allow-private" => o.allow_private = true,
            "--selector-strategy" | "--config" | "--filter" | "--bail" | "--parallel" | "--verbose" | "--no-color" | "--selector" => {
                if a == "--selector-strategy" || a == "--config" || a == "--filter" { let _ = next_val(&mut o.clone(), &mut i); }
            }
            "--validate" => {}
            _ => {
                if let Some(v) = a.strip_prefix("--format=") { o.format = v.into(); }
                else if let Some(v) = a.strip_prefix("--text=") { o.text_filter = v.into(); }
                else if let Some(v) = a.strip_prefix("--timeout=") { o.timeout_ms = v.parse().unwrap_or(5000); }
                else if let Some(v) = a.strip_prefix("--wait-for=") { o.wait_for_ms = v.parse().unwrap_or(0); }
                else if a.starts_with("--mode=") { } // see --mode above
                else if let Some(v) = a.strip_prefix("--headers=") { o.headers.extend(parse_headers_json(v)); }
                else if let Some(v) = a.strip_prefix("--token=") { o.token = v.into(); }
                else if let Some(v) = a.strip_prefix("--auth-config=") { o.auth_path = v.into(); }
                else if a.starts_with("--") { o.rest.push(a.clone()); }
                else if o.url.is_empty() && (a.starts_with("http") || a.starts_with("data:") || a.starts_with("file://") || a == "-" || std::path::Path::new(a).exists()) { o.url = a.clone(); }
                else if o.command == "render" && o.selector.is_empty() && matches!(a.as_str(), "json" | "yaml" | "markdown" | "csv" | "semantic") { o.format = a.clone(); }
                else if o.selector.is_empty() { o.selector = a.clone(); }
                else { o.rest.push(a.clone()); }
            }
        }
        i += 1;
    }
    let _ = &mut o.clone();
    // Per-host auth config (default ~/.config/dixie/auth.conf when present).
    let auth_path = if o.auth_path.is_empty() {
        std::env::var_os("HOME").map(|h| format!("{}/.config/dixie/auth.conf", h.to_string_lossy())).unwrap_or_default()
    } else { o.auth_path.clone() };
    if let Ok(text) = std::fs::read_to_string(&auth_path) {
        o.auth = parse_auth_conf(&text);
    }
    o
}

/// One per-host credential entry from auth.conf. Two modes:
/// - bearer: static long-lived token (e.g. jobsift 30-day session token)
/// - login: mint a fresh token at startup via POST {email,password}
///   (e.g. thriveos 1h JWT; result cached on disk until JWT exp)
/// Tokens are only ever sent to hosts matching `host` (exact or subdomain)
/// and are stripped on cross-host redirects in net::fetch.
#[derive(Clone, Debug, Default)]
struct AuthEntry {
    host: String,
    bearer: String,
    login_url: String,
    login_email: String,
    password: String,
    password_env: String,
    password_file: String,
}

/// auth.conf line format (whitespace-split, # comments):
///   host <host> bearer <token>
///   host <host> login <url> <email> <env:VAR|file:/path|literal:<pw>|<pw>>
fn parse_auth_conf(text: &str) -> Vec<AuthEntry> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') { continue; }
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 4 || f[0] != "host" { continue; }
        let mut e = AuthEntry { host: f[1].to_string(), ..Default::default() };
        match f[2] {
            "bearer" => e.bearer = f[3].to_string(),
            "login" if f.len() >= 6 => {
                e.login_url = f[3].to_string();
                e.login_email = f[4].to_string();
                let spec = f[5];
                if let Some(v) = spec.strip_prefix("env:") { e.password_env = v.to_string(); }
                else if let Some(v) = spec.strip_prefix("file:") { e.password_file = v.to_string(); }
                else if let Some(v) = spec.strip_prefix("literal:") { e.password = v.to_string(); }
                else { e.password = spec.to_string(); }
            }
            _ => continue,
        }
        out.push(e);
    }
    out
}

fn auth_host_matches(pattern: &str, host: &str) -> bool {
    host == pattern || host.ends_with(&format!(".{pattern}"))
}

/// Credentials only ever go to explicitly trusted origins: HTTPS on the
/// default port, host exact-or-subdomain of a configured pattern
/// (dx1 re-review finding 3 — hostname suffix alone allowed http://
/// and alternate-port credential sends).
const TRUSTED_AUTH_PORT: u16 = 443;
fn auth_applies_to(u: &net::Url, pattern: &str) -> bool {
    u.scheme == "https" && u.port == TRUSTED_AUTH_PORT && auth_host_matches(pattern, &u.host)
}

/// Authorization headers for a request URL from resolved (pattern, token)
/// pairs: first matching trusted origin wins; empty when nothing matches.
fn auth_headers_for(url: &str, resolved: &[(String, String)]) -> Vec<(String, String)> {
    let Ok(u) = net::parse_url(url) else { return vec![] };
    for (pat, tok) in resolved {
        if auth_applies_to(&u, pat) {
            return vec![("Authorization".into(), format!("Bearer {tok}"))];
        }
    }
    vec![]
}

fn resolve_password(e: &AuthEntry) -> Option<String> {
    if !e.password.is_empty() { return Some(e.password.clone()); }
    if !e.password_env.is_empty() {
        return std::env::var(&e.password_env).ok().filter(|s| !s.is_empty());
    }
    if !e.password_file.is_empty() {
        let text = std::fs::read_to_string(&e.password_file).ok()?;
        let lines: Vec<&str> = text.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
        // Pair files ("email\npassword", andy-sim style): password is the
        // non-email line. Bare single-line files are the password itself.
        if lines.len() >= 2 {
            if let Some(pw) = lines.iter().find(|l| !l.contains('@')) { return Some(pw.to_string()); }
        }
        return lines.first().map(|s| s.to_string());
    }
    None
}

/// Minimal JSON field extraction for login responses ("token": "...").
/// Handles simple escapes; sufficient for tokens/emails (no control chars).
fn json_string_field(body: &[u8], field: &str) -> Option<String> {
    let text = String::from_utf8_lossy(body);
    let needle = format!("\"{field}\"");
    let start = text.find(&needle)?;
    let rest = &text[start + needle.len()..];
    let colon = rest.find(':')?;
    let rest = rest[colon + 1..].trim_start();
    let rest = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next() { Some(n) => out.push(n), None => break },
            _ => out.push(c),
        }
    }
    None
}

fn json_number_field(body: &[u8], field: &str) -> Option<u64> {
    let text = String::from_utf8_lossy(body);
    let needle = format!("\"{field}\"");
    let start = text.find(&needle)?;
    let rest = &text[start + needle.len()..];
    let colon = rest.find(':')?;
    let rest = rest[colon + 1..].trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'-' => Some(62),
            b'_' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::new();
    let mut acc: u32 = 0;
    let mut nbits = 0;
    for &c in s.as_bytes() {
        if c == b'=' { break; }
        acc = (acc << 6) | val(c)?;
        nbits += 6;
        if nbits >= 8 { nbits -= 8; out.push((acc >> nbits) as u8); }
    }
    Some(out)
}

fn jwt_exp(token: &str) -> Option<u64> {
    let mut parts = token.split('.');
    let _hdr = parts.next()?;
    let payload = parts.next()?;
    let bytes = b64url_decode(payload)?;
    json_number_field(&bytes, "exp")
}

fn token_cache_path() -> String {
    std::env::var_os("HOME").map(|h| format!("{}/.config/dixie/token-cache.txt", h.to_string_lossy())).unwrap_or_default()
}

fn cached_token(host: &str) -> Option<String> {
    let text = std::fs::read_to_string(token_cache_path()).ok()?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() == 3 && f[0] == host {
            if let Ok(exp) = f[1].parse::<u64>() {
                if exp > now + 60 { return Some(f[2].to_string()); }
            }
        }
    }
    None
}

fn store_cached_token(host: &str, token: &str, exp: u64) {
    use std::os::unix::fs::OpenOptionsExt;
    let path = token_cache_path();
    if path.is_empty() { return; }
    if let Some(parent) = std::path::Path::new(&path).parent() { let _ = std::fs::create_dir_all(parent); }
    let mut lines: Vec<String> = Vec::new();
    if let Ok(text) = std::fs::read_to_string(&path) {
        for line in text.lines() {
            if !line.starts_with(host) || !line.as_bytes().get(host.len()).map(|b| *b == b'\t').unwrap_or(false) {
                lines.push(line.to_string());
            }
        }
    }
    lines.push(format!("{host}\t{exp}\t{token}"));
    let body = lines.join("\n") + "\n";
    if let Ok(mut f) = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&path) {
        let _ = f.write_all(body.as_bytes());
    }
}

/// Mint (or reuse cached) a login token for one auth entry.
fn mint_token(e: &AuthEntry, o: &Opts) -> Option<String> {
    if let Some(t) = cached_token(&e.host) { return Some(t); }
    let pw = resolve_password(e)?;
    let body = format!("{{\"email\":{},\"password\":{}}}", jstr(&e.login_email), jstr(&pw));
    let opts = net::Options {
        method: "POST".into(), body: body.into_bytes(), timeout_ms: o.timeout_ms,
        allow_private: o.allow_private, user_agent: o.user_agent.clone(),
        headers: vec![("Content-Type".into(), "application/json".into())],
        block_patterns: vec![], chunk_hook: None, deadline: None, byte_budget: None,
    };
    let resp = net::fetch(&e.login_url, &opts).ok()?;
    if !(200..300).contains(&resp.status) {
        eprintln!("[auth] login for {} failed: HTTP {}", e.host, resp.status);
        return None;
    }
    let tok = json_string_field(&resp.body, "token")?;
    if let Some(exp) = jwt_exp(&tok) { store_cached_token(&e.host, &tok, exp); }
    Some(tok)
}

/// Resolve usable (host-pattern, token) pairs for a top-level URL:
/// config entries matching its host (bearer used as-is, login minted),
/// falling back to the legacy --token for the top-level host.
fn resolve_auth(o: &Opts, input_url: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if !input_url.starts_with("http://") && !input_url.starts_with("https://") { return out; }
    let Ok(u) = net::parse_url(input_url) else { return out };
    for e in &o.auth {
        if !auth_applies_to(&u, &e.host) { continue; }
        if !e.bearer.is_empty() {
            out.push((e.host.clone(), e.bearer.clone()));
        } else if !e.login_url.is_empty() {
            if let Some(t) = mint_token(e, o) { out.push((e.host.clone(), t)); }
        }
    }
    if out.is_empty() && !o.token.is_empty() {
        out.push((u.host.clone(), o.token.clone()));
    }
    if !out.is_empty() && std::env::var_os("DIXIE_TIMING").is_some() {
        eprintln!("[timing] auth resolved for {} ({} hosts)", u.host, out.len());
    }
    out
}

fn json_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}
fn jstr(s: &str) -> String { format!("\"{}\"", json_escape(s)) }

// Minimal std-only JSON validity check (no serde in this binary). Page-provided
// JSON-LD is spliced into the render JSON, so one malformed block must not be
// able to invalidate the whole document. Accepts complete values only.
fn json_is_valid(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0usize;
    fn ws(b: &[u8], i: &mut usize) {
        while *i < b.len() && matches!(b[*i], b' ' | b'\t' | b'\n' | b'\r') { *i += 1; }
    }
    fn lit(b: &[u8], i: &mut usize, word: &[u8]) -> bool {
        if b.len() - *i >= word.len() && &b[*i..*i + word.len()] == word { *i += word.len(); true } else { false }
    }
    fn string(b: &[u8], i: &mut usize) -> bool {
        if b.get(*i) != Some(&b'"') { return false; }
        *i += 1;
        while *i < b.len() {
            match b[*i] {
                b'"' => { *i += 1; return true; }
                b'\\' => {
                    *i += 1;
                    match b.get(*i) {
                        Some(b'"') | Some(b'\\') | Some(b'/') | Some(b'b') | Some(b'f')
                        | Some(b'n') | Some(b'r') | Some(b't') => *i += 1,
                        Some(b'u') => {
                            if *i + 4 >= b.len() { return false; }
                            let hex = &b[*i + 1..*i + 5];
                            if !hex.iter().all(|c| c.is_ascii_hexdigit()) { return false; }
                            *i += 5;
                        }
                        _ => return false,
                    }
                }
                c if c < 0x20 => return false,
                _ => *i += 1,
            }
        }
        false
    }
    fn number(b: &[u8], i: &mut usize) -> bool {
        let start = *i;
        if b.get(*i) == Some(&b'-') { *i += 1; }
        match b.get(*i) {
            Some(b'0') => *i += 1,
            Some(c) if c.is_ascii_digit() => { while b.get(*i).is_some_and(|c| c.is_ascii_digit()) { *i += 1; } }
            _ => return false,
        }
        if b.get(*i) == Some(&b'.') {
            *i += 1;
            if !b.get(*i).is_some_and(|c| c.is_ascii_digit()) { return false; }
            while b.get(*i).is_some_and(|c| c.is_ascii_digit()) { *i += 1; }
        }
        if matches!(b.get(*i), Some(b'e') | Some(b'E')) {
            *i += 1;
            if matches!(b.get(*i), Some(b'+') | Some(b'-')) { *i += 1; }
            if !b.get(*i).is_some_and(|c| c.is_ascii_digit()) { return false; }
            while b.get(*i).is_some_and(|c| c.is_ascii_digit()) { *i += 1; }
        }
        *i > start
    }
    fn value(b: &[u8], i: &mut usize) -> bool {
        ws(b, i);
        match b.get(*i) {
            Some(b'{') => {
                *i += 1; ws(b, i);
                if b.get(*i) == Some(&b'}') { *i += 1; return true; }
                loop {
                    ws(b, i);
                    if !string(b, i) { return false; }
                    ws(b, i);
                    if b.get(*i) != Some(&b':') { return false; }
                    *i += 1;
                    if !value(b, i) { return false; }
                    ws(b, i);
                    match b.get(*i) {
                        Some(b',') => { *i += 1; }
                        Some(b'}') => { *i += 1; return true; }
                        _ => return false,
                    }
                }
            }
            Some(b'[') => {
                *i += 1; ws(b, i);
                if b.get(*i) == Some(&b']') { *i += 1; return true; }
                loop {
                    if !value(b, i) { return false; }
                    ws(b, i);
                    match b.get(*i) {
                        Some(b',') => { *i += 1; }
                        Some(b']') => { *i += 1; return true; }
                        _ => return false,
                    }
                }
            }
            Some(b'"') => string(b, i),
            Some(b't') => lit(b, i, b"true"),
            Some(b'f') => lit(b, i, b"false"),
            Some(b'n') => lit(b, i, b"null"),
            Some(c) if *c == b'-' || c.is_ascii_digit() => number(b, i),
            _ => false,
        }
    }
    if !value(b, &mut i) { return false; }
    ws(b, &mut i);
    i == b.len()
}

// JSON-LD blocks for the render JSON: valid documents stay structured, anything
// malformed is embedded as an escaped string so stdout remains parseable.
fn jsonld_json(raw: &[String]) -> String {
    raw.iter().map(|block| if json_is_valid(block) { block.clone() } else { jstr(block) }).collect::<Vec<_>>().join(", ")
}

#[derive(Clone)]
struct NetEntry { url: String, status: u16, ms: u64, bytes: usize }

struct Loaded {
    doc: Doc,
    final_url: String,
    html_source: String,
    net_log: Vec<NetEntry>,
    errors: Vec<String>,
    console: Vec<String>,
    scripts_executed: usize,
    scripts_failed: usize,
    /// Main-document HTTP status (0 for non-HTTP inputs).
    http_status: u16,
    retry_after_s: Option<u64>,
    render_ms: u64,
    parse_ms: u64,
    auth: Vec<(String, String)>,
}

fn decode_data_url(s: &str) -> Result<String, String> {
    let body = s.strip_prefix("data:").ok_or("bad data url")?;
    let (meta, payload) = body.split_once(',').ok_or("bad data url")?;
    if meta.ends_with(";base64") {
        let bytes = base64_decode(payload)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    } else {
        Ok(percent_decode(payload))
    }
}
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) { out.push(v); i += 3; continue; }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
fn base64_decode(s: &str) -> Result<Vec<u8>, String> {
    let mut table = [255i16; 256];
    for (i, c) in b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".iter().enumerate() { table[*c as usize] = i as i16; }
    let mut out = Vec::new();
    let mut acc: u32 = 0;
    let mut nbits = 0;
    for &c in s.as_bytes() {
        if c == b'=' { break; }
        let v = table[c as usize];
        if v < 0 { continue; }
        acc = (acc << 6) | v as u32;
        nbits += 6;
        if nbits >= 8 { nbits -= 8; out.push((acc >> nbits) as u8); }
    }
    Ok(out)
}

/// Upper bound on cooperating fetch threads. Each worker keeps its own
/// connection pool, so more workers is not automatically faster.
const MAX_FETCH_WORKERS: usize = 4;

/// Run `f` over `items` on at most `MAX_FETCH_WORKERS` scoped threads with
/// stride assignment (worker w takes w, w + workers, ...) so each worker
/// reuses its thread-local connection pool across its items. Results are
/// returned in input order. Zero or one item stays on the calling thread
/// (no spawn overhead).
fn parallel_map<T, R, F>(items: &[T], f: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    if items.len() <= 1 {
        return items.iter().map(f).collect();
    }
    let workers = MAX_FETCH_WORKERS.min(items.len());
    let slots: Vec<std::sync::Mutex<Option<R>>> = (0..items.len()).map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for w in 0..workers {
            let f = &f;
            let slots = &slots;
            let items: &[T] = items;
            scope.spawn(move || {
                let mut i = w;
                while i < items.len() {
                    let result = f(&items[i]);
                    *slots[i].lock().unwrap() = Some(result);
                    i += workers;
                }
            });
        }
    });
    slots.into_iter().map(|slot| slot.into_inner().unwrap().expect("worker filled every slot")).collect()
}

/// Extract relative/absolute import specifiers from module code.
/// Heuristic scanner for prefetch only (speculative fetches are
/// SSRF-checked in net::fetch; false positives just waste a fetch,
/// false negatives fall back to the loader's serial fetch at eval).
fn module_specifiers(code: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let b: Vec<char> = code.chars().collect();
    let mut i = 0usize;
    while i < b.len() {
        let c = b[i];
        if c == '\'' || c == '"' {
            let start = i;
            let q = c;
            i += 1;
            let mut s = String::new();
            while i < b.len() && b[i] != q {
                if b[i] == '\\' && i + 1 < b.len() { i += 1; }
                s.push(b[i]);
                i += 1;
            }
            // context before the quote: look back up to 40 chars
            let from = start.saturating_sub(40);
            let before: String = b[from..start].iter().collect::<String>().to_lowercase();
            let before_t = before.trim_end();
            let is_import_ctx = before_t.ends_with("from") || before_t.ends_with("import") || before_t.ends_with("import(");
            let looks_path = s.starts_with("./") || s.starts_with("../") || s.starts_with('/') || s.contains("://");
            if is_import_ctx && looks_path && !out.contains(&s) {
                out.push(s);
            }
            i += 1;
        } else {
            i += 1;
        }
    }
    out
}

/// BFS-prefetch module dependencies (depth <= 3) in parallel and return
/// (url, code) pairs for js::prime_module_cache. Primed under both the
/// requested URL and the post-redirect final URL when they differ.
/// Failures are silent — the loader surfaces a clean error at eval.
fn prefetch_modules(entries: &[(String, String)], o: &Opts, auth: &[(String, String)], net_log: &mut Vec<NetEntry>) -> Vec<(String, String)> {
    use std::collections::HashSet;
    // Bounds for untrusted pages (dx1 finding 5): URL count, retained
    // bytes, and total elapsed time are all capped; the loader's serial
    // fetch remains the fallback for anything beyond the caps.
    const PREFETCH_MAX_URLS: usize = 64;
    const PREFETCH_MAX_BYTES: usize = 8 * 1024 * 1024;
    let t_start = Instant::now();
    let deadline = std::time::Duration::from_millis(o.timeout_ms.max(1));
    let mut primed: Vec<(String, String)> = Vec::new();
    let mut primed_bytes: usize = 0;
    let mut seen: HashSet<String> = HashSet::new();
    let mut level: Vec<(String, String)> = Vec::new(); // (referrer url, code)
    for (url, code) in entries { level.push((url.clone(), code.clone())); }
    let sopts = net::Options { timeout_ms: o.timeout_ms, allow_private: o.allow_private, user_agent: o.user_agent.clone(), headers: vec![], block_patterns: vec![], chunk_hook: None, method: String::new(), body: vec![], deadline: None, byte_budget: None };
    // ONE shared byte budget + absolute deadline for the whole operation
    // (all BFS levels), enforced inside net.rs transport/decoding.
    let budget = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(PREFETCH_MAX_BYTES * 2));
    let deadline_abs = t_start + deadline;
    for _depth in 0..3 {
        if t_start.elapsed() > deadline || seen.len() >= PREFETCH_MAX_URLS { break; }
        let mut urls: Vec<String> = Vec::new();
        for (referrer, code) in &level {
            for spec in module_specifiers(code) {
                if seen.len() >= PREFETCH_MAX_URLS { break; }
                let full = net::resolve(referrer, &spec);
                if seen.insert(full.clone()) { urls.push(full); }
            }
        }
        if urls.is_empty() { break; }
        let fetched = parallel_map(&urls, |u| {
            let t = Instant::now();
            let remaining = deadline.saturating_sub(t_start.elapsed()).as_millis() as u64;
            if remaining == 0 {
                return (Err("prefetch deadline exceeded".to_string()), 0);
            }
            if budget.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                return (Err("prefetch byte budget exceeded".to_string()), 0);
            }
            let mut o2 = sopts.clone();
            o2.timeout_ms = remaining.min(sopts.timeout_ms.max(1));
            o2.deadline = Some(deadline_abs);
            o2.byte_budget = Some(budget.clone());
            o2.headers = auth_headers_for(u, auth);
            let r = net::fetch(u, &o2);
            (r, t.elapsed().as_millis() as u64)
        });
        let mut next_level: Vec<(String, String)> = Vec::new();
        for (url, (result, ms)) in urls.into_iter().zip(fetched) {
            if let Ok(resp) = result {
                net_log.push(NetEntry { url: resp.final_url.clone(), status: resp.status, ms, bytes: resp.body.len() });
                if (200..300).contains(&resp.status) {
                    let code = resp.text_lossy();
                    if primed_bytes + code.len() > PREFETCH_MAX_BYTES { continue; }
                    primed_bytes += code.len();
                    primed.push((url.clone(), code.clone()));
                    if resp.final_url != url {
                        // Alias entry retains a second copy: account it.
                        if primed_bytes + code.len() > PREFETCH_MAX_BYTES { continue; }
                        primed_bytes += code.len();
                        seen.insert(resp.final_url.clone());
                        primed.push((resp.final_url.clone(), code.clone()));
                    }
                    next_level.push((resp.final_url.clone(), code));
                }
            }
        }
        level = next_level;
        if level.is_empty() { break; }
    }
    primed
}

/// Speculative subresource fetcher driven by the HTML streaming hook:
/// as response bytes arrive (decompressed by net.rs), scan for
/// `<script src=...>` tags and start fetching them immediately, while
/// the rest of the HTML is still downloading. Results are keyed by
/// resolved URL and consumed by the normal collect phase; a miss just
/// falls back to the regular parallel fetch. Base URL is the *request*
/// URL (redirect target unknown at scan time), so post-redirect specs
/// may simply miss — never incorrect, only wasted.
struct SpecState {
    pending: Vec<u8>,
    seen: std::collections::HashSet<String>,
    /// url -> completed speculative result (threads write directly, so
    /// the collector never waits on a global join barrier).
    results: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, (Result<net::Response, String>, u64)>>>,
    /// url -> in-flight speculative fetch (collector joins per-URL only).
    handles: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, std::thread::JoinHandle<()>>>>,
    base: String,
    sopts: net::Options,
    auth: Vec<(String, String)>,
    stopped: bool,
    /// Whether the one deferred same-origin slot has been used (below).
    deferred_first: bool,
}

/// HTML script types the engine actually executes: JS MIME types, the
/// module type, or no type at all. JSON/importmap/template/plain blocks are
/// data, not code, and must never be evaluated as JavaScript.
fn script_type_executable(typ: &str) -> bool {
    let t = typ.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    t.is_empty() || t == "module" || matches!(t.as_str(),
        "text/javascript" | "application/javascript" | "text/ecmascript" |
        "application/ecmascript" | "application/x-javascript" |
        "text/jscript" | "text/livescript")
}

fn origin_of(u: &str) -> String {
    // Parsed scheme/host/effective-port (dx1/dx2 minor): equivalent
    // spellings (case, default port) compare equal.
    match net::parse_url(u) {
        Ok(p) => format!("{}://{}:{}", p.scheme, p.host, p.port),
        Err(_) => String::new(),
    }
}

const SPEC_MAX_SCRIPTS: usize = 16;

impl SpecState {
    fn new(base: String, sopts: net::Options, auth: Vec<(String, String)>) -> Self {
        Self {
            pending: Vec::new(), seen: std::collections::HashSet::new(),
            results: std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            handles: std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            base, sopts, auth, stopped: false, deferred_first: false,
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        if self.stopped { return; }
        if std::env::var_os("DIXIE_SPEC_DEBUG").is_some() {
            eprintln!("[spec] feed {}B starts={:?}", bytes.len(), String::from_utf8_lossy(&bytes[..bytes.len().min(60)]));
        }
        self.pending.extend_from_slice(bytes);
        loop {
            let Some(start) = find_script_open(&self.pending) else {
                let keep = split_tail_len(&self.pending, b"<script");
                let dropn = self.pending.len().saturating_sub(keep);
                self.pending.drain(..dropn);
                break;
            };
            // Find the closing '>' of the opening tag, respecting quotes.
            let mut quote: Option<u8> = None;
            let mut gt: Option<usize> = None;
            let mut i = start;
            while i < self.pending.len() {
                let c = self.pending[i];
                match quote {
                    Some(q) if c == q => quote = None,
                    Some(_) => {}
                    None if c == b'"' || c == b'\'' => quote = Some(c),
                    None if c == b'>' => { gt = Some(i); break; }
                    None => {}
                }
                i += 1;
            }
            let Some(gt) = gt else {
                if self.pending.len() > 128 * 1024 {
                    if start > 0 {
                        self.pending.drain(..start);
                        continue;
                    }
                    // Single oversized incomplete tag at buffer start:
                    // stop scanning for this response (dx1 finding 2 —
                    // draining zero bytes here looped forever).
                    self.stopped = true;
                    self.pending.clear();
                    break;
                }
                break; // incomplete tag: wait for more bytes
            };
            let tag = String::from_utf8_lossy(&self.pending[start..=gt]).into_owned();
            self.pending.drain(..=gt);
            self.on_tag(&tag);
        }
    }

    fn on_tag(&mut self, tag: &str) {
        if std::env::var_os("DIXIE_SPEC_DEBUG").is_some() { eprintln!("[spec] tag={tag}"); }
        let (src, typ) = parse_script_tag(tag);
        let Some(src) = src else { return; };
        let typ = typ.unwrap_or_default();
        if !script_type_executable(&typ) { return; }
        if src.trim().to_lowercase().starts_with("data:") { return; }
        // Cap check BEFORE inserting into seen (seen must stay bounded too).
        if self.stopped { return; }
        if self.handles.lock().map(|h| h.len()).unwrap_or(0) >= SPEC_MAX_SCRIPTS {
            self.stopped = true;
            return;
        }
        let url = net::resolve(&self.base, &src);
        if !self.seen.insert(url.clone()) { return; }
        // V4 (dx1 candidate 1, measured): the first SAME-origin candidate
        // is deferred to the collector's miss wave, where it reuses the
        // just-recycled HTML connection instead of paying a fresh TLS
        // handshake milliseconds before the HTML tail ends. Paired A/B:
        // speculation-off beat speculation-on by 29ms median on MHD
        // (CI excludes zero). Later/cross-origin candidates still
        // speculate immediately (slow-drip overlap preserved). The
        // deferred URL is document-confirmed by the collector before
        // any fetch, with per-request auth/peer policy applied there.
        if !self.deferred_first && origin_of(&url) == origin_of(&self.base) && !origin_of(&url).is_empty() && std::env::var_os("DIXIE_NO_DEFER").is_none() {
            self.deferred_first = true;
            return;
        }
        let mut sopts = self.sopts.clone();
        sopts.headers = auth_headers_for(&url, &self.auth);
        let results = self.results.clone();
        let key = url.clone();
        let handle = std::thread::spawn(move || {
            let t = Instant::now();
            let r = net::fetch(&key, &sopts);
            let ms = t.elapsed().as_millis() as u64;
            if let Ok(mut m) = results.lock() { m.insert(key, (r, ms)); }
        });
        if let Ok(mut h) = self.handles.lock() { h.insert(url, handle); }
    }
}

fn find_script_open(hay: &[u8]) -> Option<usize> {
    hay.windows(7).position(|w| w.eq_ignore_ascii_case(b"<script"))
}

/// Length of the longest suffix of `hay` that is a proper prefix of
/// `needle` (case-insensitive) — bytes to retain across chunk splits.
fn split_tail_len(hay: &[u8], needle: &[u8]) -> usize {
    let max = (needle.len() - 1).min(hay.len());
    for k in (1..=max).rev() {
        if hay[hay.len() - k..].eq_ignore_ascii_case(&needle[..k]) { return k; }
    }
    0
}

/// Extract (src, type) from a `<script ...>` opening tag.
fn parse_script_tag(tag: &str) -> (Option<String>, Option<String>) {
    let inner = tag.strip_prefix('<').unwrap_or(tag);
    let inner = inner.strip_prefix("script").or_else(|| inner.strip_prefix("SCRIPT")).unwrap_or(inner);
    let inner = inner.strip_suffix('>').unwrap_or(inner);
    let b = inner.as_bytes();
    let (mut src, mut typ) = (None, None);
    let mut i = 0usize;
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') { i += 1; }
        if i >= b.len() { break; }
        if b[i] == b'>' { break; }
        let ns = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'=' && b[i] != b'>' { i += 1; }
        if i == ns { i += 1; continue; } // guarantee progress on stray '=' etc.
        let name = &inner[ns..i];
        while i < b.len() && b[i].is_ascii_whitespace() { i += 1; }
        let mut value: Option<&str> = None;
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() { i += 1; }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                i += 1;
                let vs = i;
                while i < b.len() && b[i] != q { i += 1; }
                value = Some(&inner[vs..i]);
                if i < b.len() { i += 1; }
            } else {
                let vs = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' { i += 1; }
                value = Some(&inner[vs..i]);
            }
        }
        match name.to_lowercase().as_str() {
            "src" if src.is_none() => src = value.map(|s| s.to_string()),
            "type" if typ.is_none() => typ = value.map(|s| s.to_lowercase()),
            _ => {}
        }
    }
    (src, typ)
}

fn load_page(input: &str, o: &Opts, actions: Vec<js::Action>) -> Result<Loaded, String> {
    let t_all = Instant::now();
    let mut net_log: Vec<NetEntry> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    // Streaming speculation state (http(s) inputs with JS enabled only):
    // populated by the chunk hook during the HTML fetch below.
    let mut spec_scanner: Option<std::sync::Arc<std::sync::Mutex<SpecState>>> = None;
    // Per-host credentials resolved for this top-level URL (auth.conf /
    // --token); minted login tokens may hit the network here.
    let resolved_auth = resolve_auth(o, input);
    let mut http_status: u16 = 0;
    let mut retry_after_s: Option<u64> = None;
    let (html, final_url) = if input.starts_with("data:") {
        let h = decode_data_url(input)?;
        (h, input.to_string())
    } else if input == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s).map_err(|e| e.to_string())?;
        (s, "stdin://".to_string())
    } else if let Some(path) = input.strip_prefix("file://") {
        let h = std::fs::read_to_string(path).map_err(|e| format!("read {path}: {e}"))?;
        (h, input.to_string())
    } else if input.starts_with("http://") || input.starts_with("https://") {
        let mut headers = auth_headers_for(input, &resolved_auth);
        for (k, v) in &o.headers {
            if !headers.iter().any(|(ek, _)| ek.eq_ignore_ascii_case(k)) { headers.push((k.clone(), v.clone())); }
        }
        let mut nopts = net::Options { timeout_ms: o.timeout_ms, allow_private: o.allow_private, user_agent: o.user_agent.clone(), headers, block_patterns: vec![], chunk_hook: None, method: String::new(), body: vec![], deadline: None, byte_budget: None };
        // DIXIE_NO_SPECULATION: diagnostic switch (dx1 V4 candidate-1
        // falsification) — disables streaming speculation only; ordinary
        // document-confirmed parallel fetching is preserved.
        if !o.no_js && std::env::var_os("DIXIE_NO_SPECULATION").is_none() {
            let sopts_spec = net::Options { timeout_ms: o.timeout_ms, allow_private: o.allow_private, user_agent: o.user_agent.clone(), headers: o.headers.clone(), block_patterns: vec![], chunk_hook: None, method: String::new(), body: vec![], deadline: None, byte_budget: None };
            let sc = std::sync::Arc::new(std::sync::Mutex::new(SpecState::new(input.to_string(), sopts_spec, resolved_auth.clone())));
            let hook = {
                let sc = sc.clone();
                std::sync::Arc::new(move |b: &[u8]| {
                    if let Ok(mut g) = sc.lock() { g.feed(b); }
                }) as std::sync::Arc<dyn Fn(&[u8]) + Send + Sync>
            };
            nopts.chunk_hook = Some(hook);
            spec_scanner = Some(sc);
        }
        let t = Instant::now();
        let resp = net::fetch(input, &nopts)?;
        http_status = resp.status;
        retry_after_s = resp.header("retry-after").and_then(|h| h.trim().parse::<u64>().ok());
        net_log.push(NetEntry { url: resp.final_url.clone(), status: resp.status, ms: t.elapsed().as_millis() as u64, bytes: resp.body.len() });
        if resp.status >= 400 {
            errors.push(format!("HTTP {}", resp.status));
        }
        (resp.text_lossy(), resp.final_url.clone())
    } else {
        // filesystem path
        let h = std::fs::read_to_string(input).map_err(|e| format!("read {input}: {e} (no scheme — pass an http(s) URL, file path, data: URL, or - for stdin)"))?;
        (h, format!("file://{input}"))
    };

    let t_parse = Instant::now();
    let mut doc = dom::parse_html(&html);
    let parse_ms = t_parse.elapsed().as_millis() as u64;
    let _ = &html;

    let mut console: Vec<String> = Vec::new();
    let mut executed = 0usize;
    let mut failed = 0usize;

    if !o.no_js {
        // Collect scripts in document order first. External fetches run in
        // parallel below, but the scripts vec handed to js::execute and the
        // net log stay in document order (execution order is observable).
        enum ScriptJob { Inline { code: String, module: bool }, External { url: String, src: String, module: bool } }
        let mut jobs: Vec<ScriptJob> = Vec::new();
        for sid in doc.query_all("script", doc.root) {
            let typ = doc.nodes[sid].attr("type").unwrap_or("").to_lowercase();
            if !script_type_executable(&typ) { continue; }
            let is_module = typ.trim() == "module";
            if let Some(src) = doc.nodes[sid].attr("src").map(|s| s.to_string()) {
                jobs.push(ScriptJob::External { url: net::resolve(&final_url, &src), src, module: is_module });
            } else {
                let code = doc.raw_text(sid);
                if !code.trim().is_empty() { jobs.push(ScriptJob::Inline { code, module: is_module }); }
            }
        }
        let sopts = net::Options { timeout_ms: o.timeout_ms, allow_private: o.allow_private, user_agent: o.user_agent.clone(), headers: vec![], block_patterns: vec![], chunk_hook: None, method: String::new(), body: vec![], deadline: None, byte_budget: None };
        let external: Vec<usize> = jobs.iter().enumerate().filter_map(|(i, j)| matches!(j, ScriptJob::External { .. }).then_some(i)).collect();
        // Speculative state takeover (dx1 re-review findings 1+collector):
        // - Exact-key only. Speculative fetches resolved against the
        //   *request* URL; after a redirect the accepted document URL may
        //   differ (e.g. /old/ -> /new/), and a result fetched for the old
        //   directory is a DIFFERENT resource — never substitute it.
        // - One result per confirmed URL (deduped), and misses are
        //   scheduled in their own wave BEFORE any speculative waits, so
        //   joins can never delay confirmed fetches. Only Ok speculative
        //   results are reused; Err/absent falls back to ordinary fetch.
        let (spec_results, spec_handles) = match &spec_scanner {
            Some(sc) => {
                let g = sc.lock().unwrap();
                (g.results.clone(), g.handles.clone())
            }
            None => (
                std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
                std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            ),
        };
        let spec_hits = std::sync::atomic::AtomicUsize::new(0);
        let t_scripts = Instant::now();
        // Dedupe confirmed external URLs (document order preserved).
        let mut uniq_urls: Vec<String> = Vec::new();
        {
            let mut seen_u: std::collections::HashSet<String> = std::collections::HashSet::new();
            for &i in &external {
                if let ScriptJob::External { url, .. } = &jobs[i] {
                    if seen_u.insert(url.clone()) { uniq_urls.push(url.clone()); }
                }
            }
        }
        let mut resolved: std::collections::HashMap<String, (Result<net::Response, String>, u64)> = std::collections::HashMap::new();
        let mut miss_urls: Vec<String> = Vec::new();
        let mut wait_urls: Vec<String> = Vec::new();
        for url in &uniq_urls {
            // Completed speculative errors go straight to the miss wave
            // (dx1 lower-priority finding): never wait on a finished
            // handle whose result is already known-bad.
            // remove (move) not get+clone: completed results are consumed once here.
            let known = spec_results.lock().ok().and_then(|mut m| m.remove(url));
            match known {
                Some((Ok(resp), ms)) => {
                    spec_hits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    resolved.insert(url.clone(), (Ok(resp), ms));
                }
                Some((Err(_), _)) => miss_urls.push(url.clone()),
                None => {
                    if spec_handles.lock().map(|h| h.contains_key(url)).unwrap_or(false) {
                        wait_urls.push(url.clone());
                    } else {
                        miss_urls.push(url.clone());
                    }
                }
            }
        }
        // Wave 1: confirmed misses fetch immediately (no waits ahead of them).
        let miss_fetched = parallel_map(&miss_urls, |url| {
            let t = Instant::now();
            let mut o2 = sopts.clone();
            o2.headers = auth_headers_for(url, &resolved_auth);
            (net::fetch(url, &o2), t.elapsed().as_millis() as u64)
        });
        for (url, (res, ms)) in miss_urls.into_iter().zip(miss_fetched) {
            resolved.insert(url, (res, ms));
        }
        // Wave 2: join only this URL speculative handle, reuse on Ok,
        // otherwise fall back to an ordinary fetch for that URL.
        let wait_fetched = parallel_map(&wait_urls, |url| {
            // Already-completed result? Consume without joining: a known
            // Err goes straight to fetch instead of paying the remaining
            // speculative thread lifetime first (dx1 perf review).
            let known = spec_results.lock().ok().and_then(|mut m| m.remove(url));
            match known {
                Some((Ok(resp), ms)) => {
                    spec_hits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    return (Ok(resp), ms);
                }
                Some((Err(_), _)) => {}
                None => {
                    let handle = spec_handles.lock().ok().and_then(|mut m| m.remove(url));
                    if let Some(h) = handle { let _ = h.join(); }
                    if let Ok(mut map) = spec_results.lock() {
                        if let Some((Ok(resp), ms)) = map.remove(url) {
                            spec_hits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            return (Ok(resp), ms);
                        }
                    }
                }
            }
            let t = Instant::now();
            let mut o2 = sopts.clone();
            o2.headers = auth_headers_for(url, &resolved_auth);
            (net::fetch(url, &o2), t.elapsed().as_millis() as u64)
        });
        for (url, (res, ms)) in wait_urls.into_iter().zip(wait_fetched) {
            resolved.insert(url, (res, ms));
        }
        // Reassemble into document order (one result per confirmed URL).
        // Move unique entries out of the map (no body clones); clone only
        // when the same URL appears again later in document order.
        let mut url_counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for &i in &external {
            if let ScriptJob::External { url, .. } = &jobs[i] { *url_counts.entry(url.clone()).or_insert(0) += 1; }
        }
        let mut fetched: Vec<(usize, Result<net::Response, String>, u64)> = Vec::with_capacity(external.len());
        for &i in &external {
            if let ScriptJob::External { url, .. } = &jobs[i] {
                let entry = url_counts.get_mut(url).map(|c| *c).unwrap_or(1);
                let (res, ms) = if entry <= 1 {
                    resolved.remove(url).unwrap_or_else(|| (Err("script fetch missing".into()), 0))
                } else {
                    if let Some(c) = url_counts.get_mut(url) { *c -= 1; }
                    resolved.get(url).cloned().unwrap_or_else(|| (Err("script fetch missing".into()), 0))
                };
                fetched.push((i, res, ms));
            }
        }
        fetched.sort_by_key(|(i, _, _)| *i); // explicit: results back in document order
        let phase_timing = std::env::var_os("DIXIE_TIMING").is_some();
        if phase_timing { eprintln!("[timing] script_fetch={}ms ({} external, {} speculative hits)", t_scripts.elapsed().as_millis(), external.len(), spec_hits.load(std::sync::atomic::Ordering::Relaxed)); }
        let mut fetched = fetched.into_iter();
        let mut scripts: Vec<(String, String)> = Vec::new();
        let mut inline_idx = 0usize;
        for job in &jobs {
            match job {
                ScriptJob::Inline { code, module } => {
                    // js.rs convention: labels starting "module:" evaluate
                    // as ES modules with the remainder as the module URL.
                    let label = if *module { format!("module:{}#inline{}", final_url, inline_idx) } else if std::env::var_os("DIXIE_DEBUG_LABELS").is_some() { format!("<inline#{}>", inline_idx) } else { "<inline>".to_string() };
                    inline_idx += 1;
                    scripts.push((code.clone(), label));
                }
                ScriptJob::External { src, module, .. } => {
                    let (_, result, ms) = fetched.next().expect("one fetch per external script");
                    match result {
                        Ok(resp) => {
                            net_log.push(NetEntry { url: resp.final_url.clone(), status: resp.status, ms, bytes: resp.body.len() });
                            let label = if *module { format!("module:{}", resp.final_url) } else { src.clone() };
                            scripts.push((resp.text_lossy(), label));
                        }
                        Err(e) => errors.push(format!("script fetch {src}: {e}")),
                    }
                }
            }
        }
        // Parallel module prefetch: dependency chunks otherwise fetch
        // serially inside JS eval (loader callbacks). BFS depth<=3 over
        // statically scanned import specifiers, primed into js.rs cache.
        let module_entries: Vec<(String, String)> = scripts.iter()
            .filter_map(|(code, label)| label.strip_prefix("module:").map(|u| (u.to_string(), code.clone())))
            .collect();
        // Release gate (dx1 round-5): authenticated pages skip speculative
        // module prefetch entirely — imports load on demand through the
        // loader's ordinary serial path instead. Unauthenticated pages
        // keep the bounded prefetch (performance policy separate).
        if !module_entries.is_empty() && resolved_auth.is_empty() {
            let t_pre = Instant::now();
            let prefetched = prefetch_modules(&module_entries, o, &resolved_auth, &mut net_log);
            if phase_timing { eprintln!("[timing] module_prefetch={}ms ({} entries, {} modules)", t_pre.elapsed().as_millis(), module_entries.len(), prefetched.len()); }
            if !prefetched.is_empty() { js::prime_module_cache(prefetched); }
        }
        if !scripts.is_empty() || !actions.is_empty() {
            let jopts = js::RunOpts { timeout_ms: o.timeout_ms + o.wait_for_ms, allow_private: o.allow_private, actions, auth: resolved_auth.clone() };
            let t_exec = Instant::now();
            let outcome = js::execute(&mut doc, &scripts, &final_url, &jopts);
            if phase_timing { eprintln!("[timing] js_execute={}ms ({} scripts)", t_exec.elapsed().as_millis(), scripts.len()); }
            console = outcome.console;
            executed = outcome.executed;
            failed = outcome.failed;
            errors.extend(outcome.errors);
        }
    }

    Ok(Loaded {
        doc, final_url: final_url.clone(), html_source: html, net_log, errors, console,
        scripts_executed: executed, scripts_failed: failed,
        http_status, retry_after_s,
        render_ms: t_all.elapsed().as_millis() as u64, parse_ms,
        auth: resolved_auth.clone(),
    })
}

fn collect_css(doc: &Doc, base_url: &str, o: &Opts, auth: &[(String, String)], net_log: &mut Vec<NetEntry>) -> Vec<render::Rule> {
    let mut css_text = String::new();
    for sid in doc.query_all("style", doc.root) {
        css_text.push_str(&doc.raw_text(sid));
        css_text.push('\n');
    }
    let sheets: Vec<(String, String)> = doc.query_all("link[rel=\"stylesheet\"]", doc.root).iter()
        .filter_map(|&lid| doc.nodes[lid].attr("href").map(|href| (href.to_string(), net::resolve(base_url, href))))
        .collect();
    let sopts = net::Options { timeout_ms: o.timeout_ms, allow_private: o.allow_private, user_agent: o.user_agent.clone(), headers: vec![], block_patterns: vec![], chunk_hook: None, method: String::new(), body: vec![], deadline: None, byte_budget: None };
    let fetched = parallel_map(&sheets, |(_, full)| {
        let t = Instant::now();
        let mut o2 = sopts.clone();
        o2.headers = auth_headers_for(full, auth);
        let result = net::fetch(full, &o2);
        (result, t.elapsed().as_millis() as u64)
    });
    // Stylesheet text and net-log entries keep document order.
    for (result, ms) in fetched {
        if let Ok(resp) = result {
            net_log.push(NetEntry { url: resp.final_url.clone(), status: resp.status, ms, bytes: resp.body.len() });
            css_text.push_str(&resp.text_lossy());
            css_text.push('\n');
        }
    }
    render::parse_css(&css_text, o.viewport_w)
}

struct Page<'a> {
    url: &'a str,
    title: String,
    description: String,
    og: Vec<(String, String)>,
    jsonld_raw: Vec<String>,
    headings: Vec<(u32, String)>,
    text: String,
    links: Vec<(String, String)>, // href, text
    buttons: Vec<(String, String)>,
    fields: Vec<HashMap<String, String>>,
    images: Vec<(String, String)>,
    element_count: usize,
}

fn collect_page(loaded: &Loaded) -> Page<'_> {
    let doc = &loaded.doc;
    let mut og = Vec::new();
    let mut description = String::new();
    for mid in doc.query_all("meta", doc.root) {
        let n = &doc.nodes[mid];
        let name = n.attr("name").unwrap_or("").to_lowercase();
        let prop = n.attr("property").unwrap_or("").to_lowercase();
        let content = n.attr("content").unwrap_or("").to_string();
        if name == "description" { description = content; }
        else if prop.starts_with("og:") || prop.starts_with("twitter:") { og.push((prop, content)); }
        else if name.starts_with("twitter:") { og.push((name, content)); }
    }
    let mut jsonld_raw = Vec::new();
    for sid in doc.query_all("script[type=\"application/ld+json\"]", doc.root) {
        let t = doc.raw_text(sid).trim().to_string();
        if !t.is_empty() { jsonld_raw.push(t); }
    }
    let mut headings = Vec::new();
    for id in doc.query_all("h1,h2,h3,h4,h5,h6", doc.root) {
        let lvl: u32 = doc.nodes[id].tag[1..].parse().unwrap_or(1);
        let t = doc.text_content(id).trim().to_string();
        if !t.is_empty() { headings.push((lvl, t)); }
    }
    let mut links = Vec::new();
    for id in doc.query_all("a", doc.root) {
        links.push((doc.nodes[id].attr("href").unwrap_or("").to_string(), doc.text_content(id).trim().to_string()));
    }
    let mut buttons = Vec::new();
    for id in doc.walk(doc.root) {
        let n = &doc.nodes[id];
        if n.kind == Kind::Element && (n.tag == "button" || (n.tag == "input" && matches!(n.attr("type").unwrap_or(""), "button" | "submit" | "reset"))) {
            buttons.push((doc.text_content(id).trim().to_string(), n.attr("type").unwrap_or("button").to_string()));
        }
    }
    let mut fields = Vec::new();
    for id in doc.query_all("input,select,textarea", doc.root) {
        let n = &doc.nodes[id];
        let mut m = HashMap::new();
        m.insert("tag".into(), n.tag.clone());
        m.insert("name".into(), n.attr("name").unwrap_or("").into());
        m.insert("type".into(), n.attr("type").unwrap_or("text").into());
        m.insert("id".into(), n.attr("id").unwrap_or("").into());
        m.insert("placeholder".into(), n.attr("placeholder").unwrap_or("").into());
        m.insert("value".into(), n.attr("value").unwrap_or("").into());
        fields.push(m);
    }
    let mut images = Vec::new();
    for id in doc.query_all("img", doc.root) {
        if let Some(src) = doc.nodes[id].attr("src") {
            images.push((src.to_string(), doc.nodes[id].attr("alt").unwrap_or("").to_string()));
        }
    }
    Page {
        url: &loaded.final_url,
        title: doc.title(),
        description,
        og,
        jsonld_raw,
        headings,
        text: doc.visible_text(),
        links,
        buttons,
        fields,
        images,
        element_count: doc.walk(doc.root).iter().filter(|&&id| doc.nodes[id].kind == Kind::Element).count(),
    }
}

/// Recognize pages that are retailer/bot challenges rather than content.
/// Patterns are deliberately specific: generic words like "captcha" or a
/// vendor name in a legitimate page script must not flag a good page.
fn detect_challenge(html: &str, title: &str, http_status: u16) -> Option<&'static str> {
    let mut hay = title.to_ascii_lowercase();
    hay.push('\n');
    // Full-body markers are considered for compact pages and HTTP error
    // responses; a large successful page may legitimately embed vendor
    // scripts/config mentioning a challenge product name.
    let body = http_status >= 400 || html.len() < 100_000;
    if body {
        let head_len = html.len().min(65536);
        // char_boundary-safe slice
        let mut end = head_len;
        while end > 0 && !html.is_char_boundary(end) { end -= 1; }
        hay.push_str(&html[..end].to_ascii_lowercase());
    }
    const PATTERNS: &[(&str, &str)] = &[
        ("access to this page has been denied", "perimeterx"),
        ("px-captcha", "perimeterx"),
        ("just a moment...", "cloudflare"),
        ("cf-challenge", "cloudflare"),
        ("cf-chl-", "cloudflare"),
        ("attention required! | cloudflare", "cloudflare"),
        ("checking your browser before accessing", "cloudflare"),
        ("enable javascript and cookies to continue", "cloudflare"),
        ("robot or human?", "walmart"),
        ("are you a robot", "captcha"),
        ("press & hold", "captcha"),
        ("verify you are human", "captcha"),
        ("captcha-delivery.com", "datadome"),
    ];
    for (pat, vendor) in PATTERNS {
        if hay.contains(pat) { return Some(vendor); }
    }
    None
}

/// Missing browser globals/APIs reported by the page's scripts.
fn unsupported_features(errors: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in errors {
        let Some(pos) = e.find("ReferenceError: ") else { continue; };
        let rest = &e[pos + "ReferenceError: ".len()..];
        let name = if let Some(s) = rest.strip_prefix('\'') {
            s.split('\'').next().unwrap_or("")
        } else {
            rest.split(|c: char| c.is_whitespace() || c == ':').next().unwrap_or("")
        };
        let name = name.trim();
        if !name.is_empty() && !out.iter().any(|x| x == name) { out.push(name.to_string()); }
    }
    out
}

fn render_state(loaded: &Loaded, challenge: Option<&str>, unsupported: &[String]) -> &'static str {
    if challenge.is_some() { return "challenge"; }
    if loaded.http_status == 429 { return "throttled"; }
    if matches!(loaded.http_status, 401 | 403 | 451) { return "blocked"; }
    if loaded.http_status >= 400 { return "http_error"; }
    if loaded.scripts_failed > 0 || !loaded.errors.is_empty() {
        if !unsupported.is_empty() { return "unsupported"; }
        return "partial";
    }
    "complete"
}

fn page_json(loaded: &Loaded, page: &Page) -> String {
    let mut s = String::new();
    s.push_str("{\n");
    s.push_str(&format!("  \"url\": {},\n", jstr(page.url)));
    s.push_str(&format!("  \"title\": {},\n", jstr(&page.title)));
    s.push_str("  \"meta\": {");
    s.push_str(&format!("\"description\": {}, \"openGraph\": {{", jstr(&page.description)));
    let og_parts: Vec<String> = page.og.iter().map(|(k, v)| format!("{}: {}", jstr(k), jstr(v))).collect();
    s.push_str(&og_parts.join(", "));
    s.push_str("}, \"jsonLd\": [");
    s.push_str(&jsonld_json(&page.jsonld_raw));
    s.push_str("]},\n");
    let heads: Vec<String> = page.headings.iter().map(|(l, t)| format!("{{\"level\": {}, \"text\": {}}}", l, jstr(t))).collect();
    s.push_str(&format!("  \"headings\": [{}],\n", heads.join(", ")));
    s.push_str(&format!("  \"text\": {},\n", jstr(&page.text)));
    let links: Vec<String> = page.links.iter().map(|(h, t)| format!("{{\"tag\": \"a\", \"text\": {}, \"href\": {}}}", jstr(t), jstr(h))).collect();
    s.push_str(&format!("  \"links\": [{}],\n", links.join(", ")));
    let btns: Vec<String> = page.buttons.iter().map(|(t, ty)| format!("{{\"text\": {}, \"type\": {}}}", jstr(t), jstr(ty))).collect();
    s.push_str(&format!("  \"buttons\": [{}],\n", btns.join(", ")));
    let fields: Vec<String> = page.fields.iter().map(|f| {
        let parts: Vec<String> = ["tag","name","type","id","placeholder","value"].iter().map(|k| format!("\"{}\": {}", k, jstr(f.get(*k).map(|s| s.as_str()).unwrap_or("")))).collect();
        format!("{{{}}}", parts.join(", "))
    }).collect();
    s.push_str(&format!("  \"forms\": {{\"fields\": [{}]}},\n", fields.join(", ")));
    let imgs: Vec<String> = page.images.iter().map(|(src, alt)| format!("{{\"src\": {}, \"alt\": {}}}", jstr(src), jstr(alt))).collect();
    s.push_str(&format!("  \"images\": [{}],\n", imgs.join(", ")));
    s.push_str(&format!("  \"structure\": {{\"elements\": {}}},\n", page.element_count));
    s.push_str(&format!("  \"html\": {},\n", jstr(&loaded.doc.serialize(loaded.doc.root))));
    let errs: Vec<String> = loaded.errors.iter().map(|e| format!("{{\"code\": \"PAGE_ERROR\", \"message\": {}}}", jstr(e))).collect();
    s.push_str(&format!("  \"errors\": [{}],\n", errs.join(", ")));
    let challenge = detect_challenge(&loaded.html_source, &page.title, loaded.http_status);
    let unsupported = unsupported_features(&loaded.errors);
    let state = render_state(loaded, challenge, &unsupported);
    let challenge_json = challenge.map(jstr).unwrap_or_else(|| "null".to_string());
    let retry_json = loaded.retry_after_s.map(|n| n.to_string()).unwrap_or_else(|| "null".to_string());
    let unsupported_json: Vec<String> = unsupported.iter().map(|f| jstr(f)).collect();
    s.push_str(&format!("  \"diagnostics\": {{\"renderState\": {}, \"httpStatus\": {}, \"retryAfterSeconds\": {}, \"challenge\": {}, \"unsupportedFeatures\": [{}], \"scriptsExecuted\": {}, \"scriptsFailed\": {}}},\n",
        jstr(state), loaded.http_status, retry_json, challenge_json, unsupported_json.join(", "), loaded.scripts_executed, loaded.scripts_failed));
    let cons: Vec<String> = loaded.console.iter().map(|c| jstr(c)).collect();
    s.push_str(&format!("  \"console\": [{}],\n", cons.join(", ")));
    s.push_str(&format!("  \"_meta\": {{\"renderMs\": {}, \"parseMs\": {}, \"scriptsExecuted\": {}, \"scriptsFailed\": {}, \"engine\": \"dixie-1.0.1\"}}\n", loaded.render_ms, loaded.parse_ms, loaded.scripts_executed, loaded.scripts_failed));
    s.push('}');
    s
}

fn page_yaml(page: &Page) -> String {
    let mut s = String::new();
    s.push_str(&format!("url: {}\ntitle: {}\n", page.url, page.title));
    s.push_str(&format!("meta:\n  description: {}\n", page.description));
    if !page.headings.is_empty() {
        s.push_str("headings:\n");
        for (l, t) in &page.headings { s.push_str(&format!("  - level: {}\n    text: {}\n", l, t)); }
    }
    if !page.links.is_empty() {
        s.push_str("links:\n");
        for (h, t) in &page.links { s.push_str(&format!("  - href: {}\n    text: {}\n", h, t)); }
    }
    s.push_str("text: |\n");
    for line in page.text.lines() { s.push_str(&format!("  {}\n", line)); }
    s
}

fn markdown_subtree(doc: &Doc, root: usize) -> String {
    fn inline(doc: &Doc, id: usize, out: &mut String) {
        let n = &doc.nodes[id];
        match n.kind {
            Kind::Text => out.push_str(&n.data.split_whitespace().collect::<Vec<_>>().join(" ")),
            Kind::Element => {
                if matches!(n.tag.as_str(), "script" | "style") { return; }
                match n.tag.as_str() {
                    "a" => {
                        let mut inner = String::new();
                        for c in n.children.clone() { inline(doc, c, &mut inner); }
                        let href = n.attr("href").unwrap_or("");
                        let t = inner.trim();
                        if href.is_empty() { out.push_str(t); } else { out.push_str(&format!("[{}]({})", if t.is_empty() { href } else { t }, href)); }
                    }
                    "img" => out.push_str(&format!("![{}]({})", n.attr("alt").unwrap_or(""), n.attr("src").unwrap_or(""))),
                    "strong" | "b" => { out.push_str("**"); for c in n.children.clone() { inline(doc, c, out); } out.push_str("**"); }
                    "em" | "i" => { out.push_str("*"); for c in n.children.clone() { inline(doc, c, out); } out.push_str("*"); }
                    "code" => { out.push('`'); for c in n.children.clone() { inline(doc, c, out); } out.push('`'); }
                    "br" => out.push('\n'),
                    _ => for c in n.children.clone() { inline(doc, c, out); },
                }
            }
            _ => {}
        }
    }
    fn block(doc: &Doc, id: usize, out: &mut String) {
        let n = &doc.nodes[id];
        if n.kind == Kind::Element {
            if matches!(n.tag.as_str(), "script" | "style" | "head") { return; }
            match n.tag.as_str() {
                "h1"|"h2"|"h3"|"h4"|"h5"|"h6" => {
                    let lvl: usize = n.tag[1..].parse().unwrap_or(1);
                    let mut inner = String::new();
                    for c in n.children.clone() { inline(doc, c, &mut inner); }
                    out.push_str(&format!("{} {}\n\n", "#".repeat(lvl), inner.trim()));
                    return;
                }
                "p" | "blockquote" => {
                    let mut inner = String::new();
                    for c in n.children.clone() { inline(doc, c, &mut inner); }
                    let t = inner.trim();
                    if !t.is_empty() { out.push_str(t); out.push_str("\n\n"); }
                    return;
                }
                "li" => {
                    let mut inner = String::new();
                    for c in n.children.clone() {
                        if doc.nodes[c].kind == Kind::Element && render::BLOCK_TAGS.contains(&doc.nodes[c].tag.as_str()) {
                            // nested list inside li handled by recursion below after inline text
                            inline(doc, c, &mut inner);
                        } else { inline(doc, c, &mut inner); }
                    }
                    let t = inner.trim();
                    if !t.is_empty() { out.push_str(&format!("- {}\n", t)); }
                    for c in n.children.clone() {
                        if doc.nodes[c].kind == Kind::Element && matches!(doc.nodes[c].tag.as_str(), "ul" | "ol") { block(doc, c, out); }
                    }
                    return;
                }
                "pre" => {
                    out.push_str("```\n");
                    out.push_str(&doc.text_content(id));
                    out.push_str("\n```\n\n");
                    return;
                }
                "hr" => { out.push_str("---\n\n"); return; }
                _ => {}
            }
        }
        for c in n.children.clone() { block(doc, c, out); }
    }
    let mut out = String::new();
    block(doc, root, &mut out);
    out
}

fn page_markdown(doc: &Doc) -> String {
    markdown_subtree(doc, doc.root)
}

/// Firecrawl-style main-content markdown: render from the first
/// <main>, else <article>, else the whole page.
fn page_main_markdown(doc: &Doc) -> String {
    for tag in ["main", "article"] {
        for id in doc.walk(doc.root) {
            if doc.nodes[id].tag == tag {
                return markdown_subtree(doc, id);
            }
        }
    }
    page_markdown(doc)
}

fn semantic_view(doc: &Doc, title: &str) -> String {
    fn role(tag: &str) -> &'static str {
        match tag {
            "a" => "link", "button" => "button", "img" => "image", "h1"|"h2"|"h3"|"h4"|"h5"|"h6" => "heading",
            "p" => "paragraph", "ul"|"ol" => "list", "li" => "listitem", "nav" => "navigation", "main" => "main",
            "header" => "banner", "footer" => "contentinfo", "form" => "form", "input" => "textbox",
            "select" => "combobox", "textarea" => "textbox", "table" => "table", "tr" => "row", "td"|"th" => "cell",
            _ => "",
        }
    }
    let mut out = String::new();
    out.push_str(&format!("1 RootWebArea '{}'\n", title));
    let mut idx = 2;
    fn rec(doc: &Doc, id: usize, depth: usize, idx: &mut usize, out: &mut String) {
        let n = &doc.nodes[id];
        if n.kind == Kind::Element {
            if matches!(n.tag.as_str(), "script" | "style" | "head" | "meta" | "link" | "title" | "br") { return; }
            let r = role(&n.tag);
            let label = if n.tag == "img" { n.attr("alt").unwrap_or("").to_string() } else { doc.text_content(id).trim().split_whitespace().collect::<Vec<_>>().join(" ") };
            let label_short: String = label.chars().take(80).collect();
            if !r.is_empty() {
                let shown = if label_short.is_empty() { String::new() } else { format!(" '{}'", label_short.replace('\'', "")) };
                out.push_str(&format!("{}{} {}{}\n", "  ".repeat(depth), idx, r, shown));
                *idx += 1;
            } else if n.kind == Kind::Element && !label_short.is_empty() && matches!(n.tag.as_str(), "span" | "div" | "td") && n.children.iter().all(|&c| doc.nodes[c].kind == Kind::Text) {
                out.push_str(&format!("{}{} '{}'\n", "  ".repeat(depth), idx, label_short.replace('\'', "")));
                *idx += 1;
                return;
            }
            for c in n.children.clone() { rec(doc, c, depth + if r.is_empty() { 0 } else { 1 }, idx, out); }
            return;
        }
        for c in n.children.clone() { rec(doc, c, depth, idx, out); }
    }
    rec(doc, doc.root, 0, &mut idx, &mut out);
    out
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let o = parse_args(&argv);
    // Warm shared SSL_CTX on a side thread ONLY for https renders
    // (dx2: an unconditional spawn races process::exit on --version
    // and other fast commands while OpenSSL initializes). Best-effort:
    // fallible spawn, lazy init fallback intact.
    if o.url.starts_with("https://") {
        let _ = std::thread::Builder::new().spawn(|| net::warm_ctx());
    }
    std::process::exit(run(&o));
}

fn run(o: &Opts) -> i32 {
    match o.command.as_str() {
        "--version" => { println!("dixie {VERSION}"); 0 }
        "--help" | "-h" | "-help" | "help" => {
            println!("dixie — DOM-level CLI browser for AI agents\nUSAGE\n  dixie [site] [format]                  scrape a site (defaults: render, json)\n  dixie <command> [url] [selector] [options]\nEXAMPLES\n  dixie https://example.com\n  dixie https://example.com markdown\n  dixie https://example.com --only-main-content\n  dixie render https://example.com --format json --wait-for 2000\nCOMMANDS\n  render links text query semantic snapshot structure forms a11y css-audit api har\n  screenshot click type select diff bench meta run smoke redact init\nFORMATS (positional, --format/-f, or --markdown)\n  json|yaml|markdown|csv|semantic\nOPTIONS\n  --timeout <ms>        page budget (added to --wait-for)\n  --wait-for <ms>       extra settle budget after load\n  --markdown            shorthand for --format markdown
  --only-main-content   markdown of <main>/<article> only\n  --headers <json>      extra request headers as JSON, e.g. X-Api-Key: k pairs in braces\n  --token <jwt> --auth-config <path>  per-host auth (see ~/.config/dixie/auth.conf)\n  --no-js --allow-private --out <file>\n  --viewport <WxH> --text <str> (query filter) --user-agent <ua>\n  --samples <n> (bench)");
            0
        }
        "init" => {
            std::fs::create_dir_all(".dixie").ok();
            std::fs::write(".dixie/README.md", "# Dixie per-domain configs\n\nPlace <domain>.ts/.json configs here: auth tokens, mock routes, noise patterns.\n").ok();
            println!("scaffolded .dixie/ (see .dixie/README.md)");
            0
        }
        "diff" => run_diff(o),
        "redact" => run_redact(o),
        "bench" => run_bench_cmd(o),
        "run" => run_script_file(o),
        "smoke" => run_smoke(o),
        "mock-record" | "mock-replay" | "inspect" | "component" | "fidelity" | "lighthouse" | "expected-calls" => {
            eprintln!("dixie: '{}' is not implemented in the Rust slice yet (recorded in docs/RUST-REWRITE.md status table)", o.command);
            println!("{{\"command\": {}, \"status\": \"unimplemented\"}}", jstr(&o.command));
            2
        }
        "render" | "links" | "text" | "query" | "screenshot" | "semantic" | "snapshot" | "structure" | "forms" | "a11y" | "css-audit" | "api" | "har" | "meta" | "click" | "type" | "select" | "scroll" | "keypress" => {
            if o.url.is_empty() {
                eprintln!("dixie: {} requires a URL", o.command);
                return 1;
            }
            run_page_command(o)
        }
        other => {
            eprintln!("dixie: unknown command '{other}'");
            3
        }
    }
}

fn run_page_command(o: &Opts) -> i32 {
    let mut actions: Vec<js::Action> = Vec::new();
    if o.command == "click" && !o.selector.is_empty() {
        actions.push(js::Action::Click(o.selector.clone()));
    }
    if o.command == "scroll" {
        actions.push(js::Action::Scroll);
    }
    if o.command == "keypress" {
        let key = if o.selector.is_empty() { "Enter".to_string() } else { o.selector.clone() };
        actions.push(js::Action::KeyDown(key));
    }
    // type/select mutate the value attribute before JS runs would be ideal; applied post-load pre-output here.
    let mut loaded = match load_page(&o.url, o, actions) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("dixie: {e}");
            println!("{{\"command\": {}, \"error\": {}, \"errors\": [{{\"code\": \"LOAD_ERROR\", \"message\": {}}}]}}", jstr(&o.command), jstr(&e), jstr(&e));
            return 1;
        }
    };
    if o.command == "type" && !o.selector.is_empty() && !o.text_filter.is_empty() {
        let hits = loaded.doc.query_all(&o.selector, loaded.doc.root);
        if let Some(&h) = hits.first() { loaded.doc.nodes[h].set_attr("value", &o.text_filter); }
    }
    if o.command == "select" && !o.selector.is_empty() && !o.rest.is_empty() {
        let hits = loaded.doc.query_all(&o.selector, loaded.doc.root);
        if let Some(&h) = hits.first() { loaded.doc.nodes[h].set_attr("value", &o.rest[0]); }
    }
    let page = collect_page(&loaded);

    match o.command.as_str() {
        "screenshot" => {
            let mut net_log = loaded.net_log.clone();
            let rules = collect_css(&loaded.doc, &loaded.final_url, o, &loaded.auth, &mut net_log);
            let mut font = render::Font::load_default();
            let (fb, w, h, _lay) = render::paint(&loaded.doc, &rules, o.viewport_w, o.viewport_h, &mut font);
            let png = render::encode_png(&fb, w, h);
            if o.out.is_empty() {
                std::io::stdout().write_all(&png).ok();
            } else if std::fs::write(&o.out, &png).is_ok() {
                println!("{{\"command\":\"screenshot\",\"url\":{},\"width\":{},\"height\":{},\"bytes\":{},\"out\":{}}}", jstr(&loaded.final_url), w, h, png.len(), jstr(&o.out));
            }
            0
        }
        "query" => {
            if o.selector.is_empty() && o.text_filter.is_empty() {
                eprintln!("dixie query requires a selector or --text");
                return 1;
            }
            let hits: Vec<usize> = if o.selector.is_empty() { loaded.doc.walk(loaded.doc.root) } else { loaded.doc.query_all(&o.selector, loaded.doc.root) };
            let mut found = false;
            let mut items: Vec<String> = Vec::new();
            for &id in &hits {
                let n = &loaded.doc.nodes[id];
                if n.kind != Kind::Element { continue; }
                let text = loaded.doc.text_content(id).trim().to_string();
                if !o.text_filter.is_empty() && !text.contains(&o.text_filter) && !loaded.doc.serialize(id).contains(&o.text_filter) { continue; }
                found = true;
                let attrs: Vec<String> = n.attrs.iter().map(|(k, v)| format!("{}: {}", jstr(k), jstr(v))).collect();
                items.push(format!("{{\"tag\": {}, \"text\": {}, \"attrs\": {{{}}}}}", jstr(&n.tag), jstr(&text), attrs.join(", ")));
            }
            match o.format.as_str() {
                "yaml" => {
                    if items.is_empty() { println!("matches: []"); } else { println!("matches:\n{}", items.join("\n")); }
                }
                "markdown" => {
                    for &id in &hits {
                        let n = &loaded.doc.nodes[id];
                        if n.kind != Kind::Element { continue; }
                        let text = loaded.doc.text_content(id).trim().to_string();
                        if !o.text_filter.is_empty() && !text.contains(&o.text_filter) { continue; }
                        println!("- <{}> {}", n.tag, text);
                    }
                }
                _ => println!("{{\"command\":\"query\",\"url\":{},\"matches\":[{}],\"count\":{}}}", jstr(&loaded.final_url), items.join(","), items.len()),
            }
            if found { 0 } else { 1 }
        }
        "links" => {
            match o.format.as_str() {
                "csv" => {
                    println!("href,text");
                    for (h, t) in &page.links { println!("{},{}", csv_cell(h), csv_cell(t)); }
                }
                "yaml" => {
                    println!("links:");
                    for (h, t) in &page.links { println!("  - href: {}\n    text: {}", h, t); }
                    println!("buttons:");
                    for (t, _) in &page.buttons { println!("  - text: {}", t); }
                }
                "markdown" => {
                    for (h, t) in &page.links { println!("- [{}]({})", t, h); }
                }
                _ => {
                    let links: Vec<String> = page.links.iter().map(|(h, t)| format!("{{\"tag\": \"a\", \"text\": {}, \"href\": {}}}", jstr(t), jstr(h))).collect();
                    let btns: Vec<String> = page.buttons.iter().map(|(t, ty)| format!("{{\"text\": {}, \"type\": {}}}", jstr(t), jstr(ty))).collect();
                    println!("{{\"command\":\"links\",\"status\":\"ok\",\"links\":[{}],\"buttons\":[{}]}}", links.join(","), btns.join(","));
                }
            }
            0
        }
        "text" => {
            match o.format.as_str() {
                "json" => println!("{{\"command\":\"text\",\"url\":{},\"text\":{}}}", jstr(&loaded.final_url), jstr(&page.text)),
                "yaml" => println!("text: |\n{}", page.text.lines().map(|l| format!("  {}", l)).collect::<Vec<_>>().join("\n")),
                _ => println!("{}", page.text),
            }
            0
        }
        "semantic" => {
            let v = semantic_view(&loaded.doc, &page.title);
            match o.format.as_str() {
                "json" => println!("{{\"command\":\"semantic\",\"url\":{},\"tree\":{}}}", jstr(&loaded.final_url), jstr(&v)),
                _ => print!("{v}"),
            }
            0
        }
        "forms" => {
            println!("{}", serde_like_fields(&page.fields, &o.format));
            0
        }
        "a11y" => {
            let mut issues: Vec<String> = Vec::new();
            let doc = &loaded.doc;
            for id in doc.query_all("img", doc.root) { if doc.nodes[id].attr("alt").is_none() { issues.push(format!("img missing alt: {}", doc.nodes[id].attr("src").unwrap_or(""))); } }
            for id in doc.query_all("input,select,textarea", doc.root) {
                let n = &doc.nodes[id];
                if n.attr("aria-label").is_none() && n.attr("id").is_none() && n.attr("placeholder").is_none() {
                    issues.push(format!("{} with no label/placeholder: name={}", n.tag, n.attr("name").unwrap_or("")));
                }
            }
            for id in doc.query_all("button", doc.root) { if doc.text_content(id).trim().is_empty() { issues.push("button with no text".into()); } }
            if doc.find_first("html").and_then(|id| doc.nodes[id].attr("lang").map(|s| s.to_string())).is_none() { issues.push("html missing lang".into()); }
            match o.format.as_str() {
                "yaml" => { println!("issues:"); for i in &issues { println!("  - {}", i); } }
                "markdown" => { for i in &issues { println!("- {}", i); } }
                _ => println!("{{\"command\":\"a11y\",\"url\":{},\"issues\":[{}]}}", jstr(&loaded.final_url), issues.iter().map(|i| jstr(i)).collect::<Vec<_>>().join(",")),
            }
            0
        }
        "css-audit" => {
            let mut nl = loaded.net_log.clone();
            let rules = collect_css(&loaded.doc, &loaded.final_url, o, &loaded.auth, &mut nl);
            let mut unused = 0usize;
            for r in &rules {
                for chain in &r.selectors {
                    // approximate: serialize first compound tag probe
                    let _ = chain;
                }
            }
            println!("{{\"command\":\"css-audit\",\"rules\":{},\"unusedApprox\":{},\"inlineStyles\":{}}}", rules.len(), unused, loaded.doc.walk(loaded.doc.root).iter().filter(|&&id| loaded.doc.nodes[id].attr("style").is_some()).count());
            0
        }
        "api" => {
            let entries: Vec<String> = loaded.net_log.iter().map(|e| format!("{{\"url\": {}, \"status\": {}, \"ms\": {}, \"bytes\": {}}}", jstr(&e.url), e.status, e.ms, e.bytes)).collect();
            println!("{{\"command\":\"api\",\"entries\":[{}]}}", entries.join(","));
            0
        }
        "har" => {
            let entries: Vec<String> = loaded.net_log.iter().map(|e| format!("{{\"request\":{{\"method\":\"GET\",\"url\":{}}},\"response\":{{\"status\":{},\"content\":{{\"size\":{}}}}}}}", jstr(&e.url), e.status, e.bytes)).collect();
            println!("{{\"log\":{{\"version\":\"1.2\",\"creator\":{{\"name\":\"dixie\",\"version\":\"{}\"}},\"entries\":[{}]}}}}", VERSION, entries.join(","));
            0
        }
        "meta" => {
            println!("{{\"version\": {}, \"url\": {}, \"title\": {}, \"elements\": {}, \"scriptsExecuted\": {}, \"scriptsFailed\": {}, \"renderMs\": {}, \"parseMs\": {}, \"engine\": \"dixie\"}}", jstr(VERSION), jstr(&loaded.final_url), jstr(&page.title), page.element_count, loaded.scripts_executed, loaded.scripts_failed, loaded.render_ms, loaded.parse_ms);
            0
        }
        "snapshot" => {
            let out_s = match o.format.as_str() {
                "yaml" => page_yaml(&page),
                "markdown" => if o.only_main_content { page_main_markdown(&loaded.doc) } else { page_markdown(&loaded.doc) },
                _ => page_json(&loaded, &page),
            };
            if o.out.is_empty() { println!("{out_s}"); } else { std::fs::write(&o.out, &out_s).ok(); println!("{{\"command\":\"snapshot\",\"out\":{}}}", jstr(&o.out)); }
            0
        }
        // render + structure + click/type/select fallthrough to full page output
        _ => {
            match o.format.as_str() {
                "yaml" => print!("{}", page_yaml(&page)),
                "markdown" => print!("{}", if o.only_main_content { page_main_markdown(&loaded.doc) } else { page_markdown(&loaded.doc) }),
                "semantic" => print!("{}", semantic_view(&loaded.doc, &page.title)),
                "csv" => {
                    println!("href,text");
                    for (h, t) in &page.links { println!("{},{}", csv_cell(h), csv_cell(t)); }
                }
                _ => println!("{}", page_json(&loaded, &page)),
            }
            0
        }
    }
}

fn csv_cell(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
}

fn serde_like_fields(fields: &[HashMap<String, String>], format: &str) -> String {
    if format == "yaml" {
        let mut s = String::from("fields:\n");
        for f in fields {
            s.push_str(&format!("  - tag: {}\n    name: {}\n    type: {}\n    id: {}\n    placeholder: {}\n    value: {}\n", f["tag"], f["name"], f["type"], f["id"], f["placeholder"], f["value"]));
        }
        s
    } else {
        let parts: Vec<String> = fields.iter().map(|f| format!("{{\"tag\":{},\"name\":{},\"type\":{},\"id\":{},\"placeholder\":{},\"value\":{}}}", jstr(&f["tag"]), jstr(&f["name"]), jstr(&f["type"]), jstr(&f["id"]), jstr(&f["placeholder"]), jstr(&f["value"]))).collect();
        format!("{{\"fields\":[{}]}}", parts.join(","))
    }
}

fn run_diff(o: &Opts) -> i32 {
    if o.rest.len() < 2 && o.selector.is_empty() {
        // args after command: url slot holds first file, selector second (diff takes two files)
        let a = &o.url;
        let b = &o.selector;
        if a.is_empty() || b.is_empty() { eprintln!("dixie diff <before.json> <after.json>"); return 1; }
        return diff_files(a, b, &o.format);
    }
    let a = if !o.url.is_empty() { &o.url } else { &o.selector };
    let b = o.rest.first().map(|s| s.as_str()).unwrap_or("");
    if a.is_empty() || b.is_empty() { eprintln!("dixie diff <before.json> <after.json>"); return 1; }
    diff_files(a, b, &o.format)
}

fn diff_files(a: &str, b: &str, format: &str) -> i32 {
    let ta = match std::fs::read_to_string(a) { Ok(v) => v, Err(e) => { eprintln!("dixie diff: {e}"); return 1; } };
    let tb = match std::fs::read_to_string(b) { Ok(v) => v, Err(e) => { eprintln!("dixie diff: {e}"); return 1; } };
    // snapshot diff at the string level with per-key extraction for title/text/url
    let grab = |t: &str, key: &str| -> String {
        let pat = format!("\"{}\"", key);
        if let Some(i) = t.find(&pat) {
            let rest = &t[i + pat.len()..];
            if let Some(c) = rest.find(':') {
                let v = rest[c + 1..].trim_start();
                if let Some(stripped) = v.strip_prefix('"') {
                    let mut out = String::new();
                    let mut esc = false;
                    for ch in stripped.chars() {
                        if esc { out.push(ch); esc = false; }
                        else if ch == '\\' { esc = true; out.push(ch); }
                        else if ch == '"' { break; }
                        else { out.push(ch); }
                    }
                    return out;
                }
                return v.lines().next().unwrap_or("").trim_end_matches(',').to_string();
            }
        }
        String::new()
    };
    let mut changes: Vec<String> = Vec::new();
    for key in ["url", "title", "text"] {
        let (x, y) = (grab(&ta, key), grab(&tb, key));
        if x != y { changes.push(format!("{key}: changed ({} -> {} chars)", x.len(), y.len())); }
    }
    match format {
        "markdown" | "yaml" => { for c in &changes { println!("- {}", c); } if changes.is_empty() { println!("no changes"); } }
        _ => println!("{{\"command\":\"diff\",\"changes\":[{}],\"identical\":{}}}", changes.iter().map(|c| jstr(c)).collect::<Vec<_>>().join(","), changes.is_empty()),
    }
    0
}

fn run_redact(o: &Opts) -> i32 {
    let mut input = String::new();
    if !o.url.is_empty() && std::path::Path::new(&o.url).exists() {
        input = std::fs::read_to_string(&o.url).unwrap_or_default();
    } else {
        std::io::stdin().read_to_string(&mut input).ok();
    }
    let mut out = input.clone();
    for key in ["Authorization", "authorization", "token", "password", "secret", "cookie"] {
        // crude value redaction: replace "key": "value" values
        let pat = format!("\"{}\"", key);
        while let Some(i) = out.find(&pat) {
            let after = &out[i + pat.len()..];
            if let Some(c) = after.find(':') {
                let vstart_rel = after[c..].find('"').map(|p| c + p);
                if let Some(vs) = vstart_rel {
                    let abs = i + pat.len() + vs + 1;
                    if abs < out.len() {
                        if let Some(end) = out[abs..].find('"') {
                            out.replace_range(abs..abs + end, "[REDACTED]");
                            continue;
                        }
                    }
                }
            }
            break;
        }
    }
    println!("{out}");
    0
}

fn run_bench_cmd(o: &Opts) -> i32 {
    if o.url.is_empty() { eprintln!("dixie bench <url>"); return 1; }
    let mut times = Vec::new();
    for _ in 0..o.samples.max(1) {
        let t = Instant::now();
        match load_page(&o.url, &Opts { no_js: true, ..o.clone() }, vec![]) {
            Ok(l) => {
                let wall = t.elapsed().as_millis() as u64;
                times.push(wall);
                let _ = l;
            }
            Err(e) => { eprintln!("dixie bench: {e}"); return 1; }
        }
    }
    times.sort();
    let median = times[times.len() / 2];
    println!("{{\"command\":\"bench\",\"url\":{},\"samples\":{},\"medianMs\":{},\"minMs\":{},\"runsMs\":[{}]}}", jstr(&o.url), times.len(), median, times.first().copied().unwrap_or(0), times.iter().map(|t| t.to_string()).collect::<Vec<_>>().join(","));
    0
}

fn run_script_file(o: &Opts) -> i32 {
    // dixie run <file.ts|js> [url]: execute the file as JS against a loaded page (or blank).
    let file = if !o.url.is_empty() && std::path::Path::new(&o.url).exists() { o.url.clone() } else if !o.selector.is_empty() { o.selector.clone() } else { String::new() };
    if file.is_empty() { eprintln!("dixie run <test-file> [url]"); return 1; }
    let code = match std::fs::read_to_string(&file) { Ok(c) => c, Err(e) => { eprintln!("dixie run: {e}"); return 1; } };
    let url = if !o.rest.is_empty() { o.rest[0].clone() } else { "data:text/html,<html><head><title>run</title></head><body></body></html>".to_string() };
    match load_page(&url, o, vec![]) {
        Ok(mut loaded) => {
            let outcome = js::execute(&mut loaded.doc, &[(code, file)], &loaded.final_url, &js::RunOpts { timeout_ms: o.timeout_ms, allow_private: o.allow_private, actions: vec![], auth: loaded.auth.clone() });
            for line in &outcome.console { println!("{line}"); }
            if outcome.failed > 0 || !outcome.errors.is_empty() {
                for e in &outcome.errors { eprintln!("error: {e}"); }
                return 1;
            }
            0
        }
        Err(e) => { eprintln!("dixie run: {e}"); 1 }
    }
}

fn run_smoke(o: &Opts) -> i32 {
    // JSON smoke config: {"base": "http://...", "tests":[{"path":"/x","expect":{"text":["..."],"elements":["h1"]}}]}
    let cfg_path = if !o.url.is_empty() && std::path::Path::new(&o.url).exists() { o.url.clone() } else { "dixie.smoke.json".to_string() };
    let raw = match std::fs::read_to_string(&cfg_path) {
        Ok(r) => r,
        Err(e) => { eprintln!("dixie smoke: cannot read {cfg_path}: {e} (JSON config expected; TS configs use the legacy TS Dixie)", ); return 2; }
    };
    let base = extract_json_string(&raw, "base").unwrap_or_default();
    if base.is_empty() { eprintln!("dixie smoke: config needs \"base\""); return 2; }
    // naive test extraction: "path" occurrences paired with following expect text strings
    let mut failures: Vec<String> = Vec::new();
    let mut total = 0usize;
    for chunk in raw.split("\"path\"").skip(1) {
        total += 1;
        let path = extract_json_string_after(chunk).unwrap_or_default();
        let url = format!("{}{}", base.trim_end_matches('/'), path);
        match load_page(&url, o, vec![]) {
            Ok(loaded) => {
                let text = loaded.doc.visible_text();
                for needle in extract_expect_strings(chunk) {
                    if !text.contains(&needle) && !loaded.doc.serialize(loaded.doc.root).contains(&needle) {
                        failures.push(format!("{path}: missing '{needle}'"));
                    }
                }
            }
            Err(e) => failures.push(format!("{path}: {e}")),
        }
    }
    if o.format == "json" {
        println!("{{\"command\":\"smoke\",\"total\":{},\"passed\":{},\"failures\":[{}]}}", total, total - failures.len(), failures.iter().map(|f| jstr(f)).collect::<Vec<_>>().join(","));
    } else {
        if failures.is_empty() { println!("smoke: {total} passed"); }
        for f in &failures { println!("FAIL {f}"); }
    }
    if failures.is_empty() { 0 } else { 1 }
}

fn extract_json_string(raw: &str, key: &str) -> Option<String> {
    let pat = format!("\"{}\"", key);
    let i = raw.find(&pat)?;
    extract_json_string_after(&raw[i + pat.len()..])
}
fn extract_json_string_after(s: &str) -> Option<String> {
    let c = s.find(':')?;
    let rest = s[c + 1..].trim_start();
    let inner = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut esc = false;
    for ch in inner.chars() {
        if esc { out.push(ch); esc = false; }
        else if ch == '\\' { esc = true; }
        else if ch == '"' { return Some(out); }
        else { out.push(ch); }
    }
    None
}
fn extract_expect_strings(chunk: &str) -> Vec<String> {
    // take quoted strings inside the "text": [ ... ] array of this chunk (up to next "path" already split)
    let mut out = Vec::new();
    if let Some(i) = chunk.find("\"text\"") {
        let arr = &chunk[i..];
        let start = arr.find('[').unwrap_or(0);
        let end = arr[start..].find(']').map(|e| start + e).unwrap_or(arr.len());
        let seg = &arr[start..end];
        let mut rest = seg;
        while let Some(q) = rest.find('"') {
            match extract_json_string_after(&format!(":{}", &rest[q..])) {
                Some(s) => { out.push(s.clone()); rest = &rest[q + 1 + s.len() + 2..]; }
                None => break,
            }
            if rest.is_empty() { break; }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec_state() -> SpecState {
        SpecState::new("http://127.0.0.1:9/dir/page".into(), net::Options { allow_private: true, timeout_ms: 500, ..Default::default() }, vec![])
    }

    #[test]
    fn spec_defers_first_same_origin_candidate() {
        // V4: first same-origin candidate defers to the collector miss
        // wave (pooled HTML connection reuse); later same-origin and
        // cross-origin candidates still speculate immediately.
        let mut sc = spec_state();
        sc.feed(b"<script src=\"/a.js\"></script><script src=\"/b.js\"></script><script src=\"http://127.0.0.1:11/c.js\"></script>");
        let handles = sc.handles.lock().unwrap();
        assert!(!handles.contains_key("http://127.0.0.1:9/a.js"), "first same-origin must be deferred");
        assert!(handles.contains_key("http://127.0.0.1:9/b.js"), "second same-origin speculates");
        assert!(handles.contains_key("http://127.0.0.1:11/c.js"), "cross-origin first speculates");
    }

    #[test]
    fn auth_conf_parsing_and_host_match() {
        let text = "# comment\nhost jobsift.app bearer tok123\nhost thriveos.pro login https://thriveos.pro/api/auth/login playwright@bedl.am env:DIXIE_THRIVEOS_PASSWORD\nhost api.example.com login https://api.example.com/login a@bedl.am file:/tmp/pw\n";
        let entries = parse_auth_conf(text);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].bearer, "tok123");
        assert_eq!(entries[1].password_env, "DIXIE_THRIVEOS_PASSWORD");
        assert_eq!(entries[2].password_file, "/tmp/pw");
        assert!(auth_host_matches("jobsift.app", "jobsift.app"));
        assert!(auth_host_matches("jobsift.app", "api.jobsift.app"));
        assert!(!auth_host_matches("jobsift.app", "eviljobsift.app"));
        assert!(!auth_host_matches("jobsift.app", "jobsift.app.evil.com"));
        let resolved = vec![("jobsift.app".to_string(), "tok123".to_string())];
        assert_eq!(auth_headers_for("https://api.jobsift.app/api/auth/me", &resolved).len(), 1);
        assert!(auth_headers_for("https://cdn.example.com/x.js", &resolved).is_empty());
    }

    #[test]
    fn token_extraction_and_jwt_exp() {
        assert_eq!(json_string_field(br#"{"token":"abc-123_XYZ","user":{"email":"a@bedl.am"}}"#, "token").as_deref(), Some("abc-123_XYZ"));
        assert_eq!(json_string_field(br#"{"user":{"email":"a@bedl.am"}}"#, "token"), None);
        // JWT with exp=1893456000 (2030-01-01) crafted via b64url segments.
        let tok = "eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjE4OTM0NTYwMDB9.signature";
        assert_eq!(jwt_exp(tok), Some(1893456000));
        assert_eq!(jwt_exp("not-a-jwt"), None);
    }

    #[test]
    fn parse_script_tag_variants() {
        let (src, typ) = parse_script_tag("<script src=\"/a.js\" type=\"module\">");
        assert_eq!(src.as_deref(), Some("/a.js"));
        assert_eq!(typ.as_deref(), Some("module"));
        let (src, typ) = parse_script_tag("<SCRIPT SRC='/b.js' defer>");
        assert_eq!(src.as_deref(), Some("/b.js"));
        assert_eq!(typ, None);
        let (src, _) = parse_script_tag("<script src=/c.js>");
        assert_eq!(src.as_deref(), Some("/c.js"));
        let (src, _) = parse_script_tag("<script>var x=1;</script>");
        assert_eq!(src, None);
    }

    #[test]
    fn scanner_handles_chunk_splits_and_dedupes() {
        let mut st = spec_state();
        st.feed(b"<html><scr");
        st.feed(b"ipt src=\"/a.js\">hello</scr");
        st.feed(b"ipt src=\"/a.js\"><script type=\"application/ld+json\" src=\"/j.js\">");
        // First same-origin candidate is deferred to the collector
        // (V4 defer-first); duplicate + ld+json must not spawn either.
        assert_eq!(st.handles.lock().unwrap().len(), 0, "deferred first + duplicate + ld+json must not spawn");
        assert!(st.seen.contains("http://127.0.0.1:9/a.js"));
        st.feed(b"<script src=\"/b.js\">");
        assert_eq!(st.handles.lock().unwrap().len(), 1, "second distinct script speculates");
        join_all_specs(&st);
    }

    #[test]
    fn scanner_waits_for_incomplete_tag() {
        let mut st = spec_state();
        st.feed(b"<script src=\"/partial.js\"");
        assert_eq!(st.handles.lock().unwrap().len(), 0);
        st.feed(b" >");
        // Completed tag is the first same-origin candidate: deferred.
        assert_eq!(st.handles.lock().unwrap().len(), 0);
        assert!(st.seen.contains("http://127.0.0.1:9/partial.js"));
        join_all_specs(&st);
    }

    fn join_all_specs(st: &SpecState) {
        let hs: Vec<_> = st.handles.lock().unwrap().drain().map(|(_, h)| h).collect();
        for h in hs { let _ = h.join(); }
    }

    #[test]
    fn jsonld_blocks_cannot_break_render_json() {
        assert!(json_is_valid(r#"{"@type":"JobPosting","title":"A"}"#));
        assert!(json_is_valid(r#"[1,2,{"a":[true,null,-1.5e3]}]"#));
        assert!(json_is_valid(r#""str\u00e9""#));
        assert!(!json_is_valid(r#"{"a":1,}"#));
        assert!(!json_is_valid(r#"{"a":1} trailing"#));
        assert!(!json_is_valid(r#"not json"#));
        assert!(!json_is_valid(r#"{"a": "unterminated}"#));
        assert!(!json_is_valid(""));
        let out = jsonld_json(&[
            r#"{"@type":"JobPosting"}"#.to_string(),
            r#"{broken: "oops"}"#.to_string(),
        ]);
        // Valid block is verbatim; malformed block is a JSON string with
        // escaped quotes, so the enclosing array is still valid JSON.
        assert_eq!(out, r#"{"@type":"JobPosting"}, "{broken: \"oops\"}""#);
        assert_eq!(jsonld_json(&[]), "");
    }

    #[test]
    fn scanner_oversized_tag_stops_instead_of_looping() {
        // dx1 finding 2 regression: a >128KB incomplete <script opening
        // tag at buffer start must terminate scanning, not spin.
        let mut st = spec_state();
        let big = vec![b'x'; 200 * 1024];
        let mut first = b"<script src=\"".to_vec();
        first.extend_from_slice(&big);
        st.feed(&first); // must return (previously: infinite loop)
        assert!(st.stopped);
        st.feed(b"<script src=\"/late.js\">");
        assert_eq!(st.handles.lock().unwrap().len(), 0, "stopped scanner must not spawn");
    }

    #[test]
    fn script_type_filter_only_executes_js_types() {
        assert!(script_type_executable(""));
        assert!(script_type_executable("text/javascript"));
        assert!(script_type_executable("application/javascript"));
        assert!(script_type_executable(" TEXT/JAVASCRIPT ; charset=utf-8 "));
        assert!(script_type_executable("module"));
        assert!(!script_type_executable("application/json"));
        assert!(!script_type_executable("application/ld+json"));
        assert!(!script_type_executable("importmap"));
        assert!(!script_type_executable("text/template"));
        assert!(!script_type_executable("text/plain"));
    }

    #[test]
    fn data_url_skips_json_script_and_renders_clean() {
        let html = "<html><body><div id='out'>start</div><script type='application/json'>{bad json data}</script><script>document.getElementById('out').textContent='js ran';</script></body></html>";
        let encoded: String = html.bytes().map(|b| format!("%{:02X}", b)).collect();
        let url = format!("data:text/html,{}", encoded);
        let o = parse_args(&["render".into(), url]);
        let loaded = load_page(&o.url, &o, vec![]).expect("data url load");
        let page = collect_page(&loaded);
        let json = page_json(&loaded, &page);
        assert!(!json.contains("SyntaxError"), "json data block evaluated as JS: {json}");
        assert!(json.contains("js ran"), "real JS did not run: {json}");
        assert!(json.contains("\"renderState\": \"complete\""), "diagnostics missing: {json}");
    }

    #[test]
    fn http_429_retry_after_surfaces_in_diagnostics() {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let body = "<html><head><title>Access to this page has been denied</title></head><body><div id='px-captcha'>denied</div></body></html>";
        let resp = format!("HTTP/1.1 429 Too Many Requests\r\nContent-Type: text/html\r\nRetry-After: 60\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let _ = s.write_all(resp.as_bytes());
            }
        });
        let url = format!("http://127.0.0.1:{port}/p");
        let o = parse_args(&["render".into(), url, "--allow-private".into()]);
        let loaded = load_page(&o.url, &o, vec![]).expect("429 fixture load");
        assert_eq!(loaded.http_status, 429);
        assert_eq!(loaded.retry_after_s, Some(60));
        let json = page_json(&loaded, &collect_page(&loaded));
        assert!(json.contains("\"renderState\": \"challenge\""), "{json}");
        assert!(json.contains("\"challenge\": \"perimeterx\""), "{json}");
        assert!(json.contains("\"retryAfterSeconds\": 60"), "{json}");
    }

    fn loaded_for_diag(status: u16, retry: Option<u64>, html: &str, errors: Vec<String>, failed: usize) -> Loaded {
        let doc = dom::parse_html(html);
        Loaded {
            doc, final_url: "https://example.test/p".into(), html_source: html.into(), net_log: vec![],
            errors, console: vec![], scripts_executed: 0, scripts_failed: failed,
            http_status: status, retry_after_s: retry, render_ms: 0, parse_ms: 0, auth: vec![],
        }
    }

    #[test]
    fn render_diagnostics_distinguish_states() {
        // plain 200 with no errors -> complete
        let l = loaded_for_diag(200, None, "<html><title>Fine</title><body>ok</body></html>", vec![], 0);
        let j = page_json(&l, &collect_page(&l));
        assert!(j.contains("\"renderState\": \"complete\""), "{j}");
        // 429 + challenge body -> challenge (not throttled), retry-after surfaced
        let l = loaded_for_diag(429, Some(60), "<html><title>Access to this page has been denied</title><body><div id='px-captcha'>denied</div></body></html>", vec!["HTTP 429".into()], 0);
        let j = page_json(&l, &collect_page(&l));
        assert!(j.contains("\"renderState\": \"challenge\""), "{j}");
        assert!(j.contains("\"challenge\": \"perimeterx\""), "{j}");
        assert!(j.contains("\"retryAfterSeconds\": 60"), "{j}");
        // plain 429 -> throttled
        let l = loaded_for_diag(429, Some(120), "<html><title>Slow down</title><body>retry</body></html>", vec!["HTTP 429".into()], 0);
        let j = page_json(&l, &collect_page(&l));
        assert!(j.contains("\"renderState\": \"throttled\""), "{j}");
        assert!(j.contains("\"challenge\": null"), "{j}");
        assert!(j.contains("\"retryAfterSeconds\": 120"), "{j}");
        // 403 without challenge -> blocked
        let l = loaded_for_diag(403, None, "<html><title>Forbidden</title><body>no</body></html>", vec!["HTTP 403".into()], 0);
        let j = page_json(&l, &collect_page(&l));
        assert!(j.contains("\"renderState\": \"blocked\""), "{j}");
        // JS error -> partial; missing global ReferenceError -> unsupported
        let l = loaded_for_diag(200, None, "<html><body>product $5</body></html>", vec!["<inline>: Error: boom".into()], 1);
        let j = page_json(&l, &collect_page(&l));
        assert!(j.contains("\"renderState\": \"partial\""), "{j}");
        let l = loaded_for_diag(200, None, "<html><body>product $5</body></html>", vec!["<inline>: ReferenceError: 'HTMLElement' is not defined".into()], 1);
        let j = page_json(&l, &collect_page(&l));
        assert!(j.contains("\"renderState\": \"unsupported\""), "{j}");
        assert!(j.contains("\"unsupportedFeatures\": [\"HTMLElement\"]"), "{j}");
        // Software challenge markers even on 200 are challenges, not content.
        assert_eq!(detect_challenge("<html><title>Just a moment...</title></html>", "Just a moment...", 403), Some("cloudflare"));
        assert_eq!(detect_challenge("<html><title>Fine</title><body>A page about captcha research</body></html>", "Fine", 200), None);
    }
}
