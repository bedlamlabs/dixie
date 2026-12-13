//! HTTP(S) client: std TCP + OpenSSL FFI for TLS, zlib FFI for gzip.
//! SSRF guard lives here: private/loopback/link-local destinations are
//! denied by default (JS page fetches and top-level URLs alike).

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Url {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub path_query: String, // starts with /
    pub explicit_port: bool,
}

pub fn parse_url(s: &str) -> Result<Url, String> {
    let (scheme, rest) = s.split_once("://").ok_or_else(|| format!("bad URL: {s}"))?;
    let scheme = scheme.to_lowercase();
    if scheme != "http" && scheme != "https" { return Err(format!("unsupported scheme: {scheme}")); }
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let (host, port, explicit) = if let Some(stripped) = authority.strip_prefix('[') {
        // IPv6 literal [::1]:8080
        let end = stripped.find(']').ok_or("bad IPv6 URL")?;
        let h = &stripped[..end];
        let tail = &stripped[end + 1..];
        let p: u16 = tail.strip_prefix(':').and_then(|p| p.parse().ok()).unwrap_or(if scheme == "https" { 443 } else { 80 });
        (h.to_string(), p, tail.starts_with(':'))
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        if let Ok(port) = p.parse::<u16>() { (h.to_string(), port, true) } else { (authority.to_string(), if scheme == "https" { 443 } else { 80 }, false) }
    } else {
        (authority.to_string(), if scheme == "https" { 443 } else { 80 }, false)
    };
    if host.is_empty() { return Err("empty host".into()); }
    Ok(Url { scheme, host, port, path_query: if path.is_empty() { "/".into() } else { path.split('#').next().unwrap_or("/").to_string() }, explicit_port: explicit })
}

impl Url {
    pub fn to_string_full(&self) -> String {
        if self.explicit_port || (self.scheme == "https" && self.port != 443) || (self.scheme == "http" && self.port != 80) {
            format!("{}://{}:{}{}", self.scheme, self.host, self.port, self.path_query)
        } else {
            format!("{}://{}{}", self.scheme, self.host, self.path_query)
        }
    }
    pub fn origin(&self) -> String { format!("{}://{}", self.scheme, self.host) }
}

pub fn resolve(base: &str, reference: &str) -> String {
    let reference = reference.trim();
    if reference.is_empty() { return base.split('#').next().unwrap_or(base).to_string(); }
    if reference.contains("://") { return reference.to_string(); }
    let Ok(b) = parse_url(base) else { return reference.to_string(); };
    if let Some(rest) = reference.strip_prefix("//") {
        return format!("{}://{}", b.scheme, rest);
    }
    if let Some(q) = reference.strip_prefix('?') {
        let path = b.path_query.split('?').next().unwrap_or("/");
        return format!("{}://{}{}?{}", b.origin(), if b.explicit_port { format!(":{}", b.port) } else { String::new() }, path, q);
    }
    if reference.starts_with('#') {
        return format!("{}{}", b.to_string_full().split('#').next().unwrap_or("").to_string(), reference);
    }
    if reference.starts_with('/') {
        return format!("{}://{}{}", b.scheme, hostport(&b), reference);
    }
    // relative path merge against base directory
    let base_path = b.path_query.split('?').next().unwrap_or("/");
    let dir_end = base_path.rfind('/').map(|i| i + 1).unwrap_or(1);
    let merged = format!("{}{}", &base_path[..dir_end], reference);
    format!("{}://{}{}", b.scheme, hostport(&b), normalize_path(&merged))
}

fn hostport(u: &Url) -> String {
    if u.host.contains(':') && !u.host.starts_with('[') { format!("[{}]:{}", u.host, u.port) } else if u.explicit_port || (u.scheme == "https" && u.port != 443) || (u.scheme == "http" && u.port != 80) { format!("{}:{}", u.host, u.port) } else { u.host.clone() }
}

fn normalize_path(p: &str) -> String {
    let trailing = p.ends_with('/') || p.ends_with("/.") || p.ends_with("/..");
    let mut out: Vec<&str> = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => { out.pop(); }
            s => out.push(s),
        }
    }
    let mut r = format!("/{}", out.join("/"));
    if trailing && !r.ends_with('/') { r.push('/'); }
    r
}

pub fn is_private_host(host: &str) -> bool {
    let host = host.trim_matches(|c| c == '[' || c == ']');
    if host.eq_ignore_ascii_case("localhost") || host.ends_with(".local") || host.ends_with(".internal") { return true; }
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return match ip {
            std::net::IpAddr::V4(v4) => {
                let o = v4.octets();
                v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified()
                    || (o[0] == 100 && (o[1] & 0xC0) == 0x40) // CGNAT 100.64/10
                    || o[0] == 192 && o[1] == 0 && o[2] == 0 // 192.0.0.0/24
                    || o[0] == 198 && (o[1] & 0xFE) == 18 // benchmarking 198.18/15
                    || o[0] >= 224 // multicast/reserved
            }
            std::net::IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified() || v6.is_unique_local() || v6.is_unicast_link_local(),
        };
    }
    false
}

#[derive(Clone, Default)]
pub struct Options {
    pub timeout_ms: u64,
    pub allow_private: bool,
    pub user_agent: String,
    pub headers: Vec<(String, String)>,
    pub block_patterns: Vec<String>,
    /// Streaming body hook: invoked with each framed body chunk as it is
    /// read (still gzip-compressed if the server gzipped; the fetch layer
    /// inflates before invoking user hooks). Used by main.rs to speculatively
    /// fetch <script src> subresources while the HTML is still downloading.
    pub chunk_hook: Option<std::sync::Arc<dyn Fn(&[u8]) + Send + Sync>>,
    /// HTTP method; empty means GET. Non-GET exists for auth token minting
    /// (POST /api/auth/login) — page fetches stay GET.
    pub method: String,
    /// Request body (sent with Content-Length when non-empty).
    pub body: Vec<u8>,
    /// Absolute deadline for the whole exchange (connect + transfer).
    /// Enforced in connect (connect_timeout) and in BodyReader fills —
    /// per-operation socket timeouts alone cannot bound total time.
    pub deadline: Option<std::time::Instant>,
    /// Shared remaining-byte budget charged per wire byte read inside
    /// BodyReader::fill; exceeded → fetch aborts immediately, even
    /// mid-body, across all concurrent fetches sharing the Arc.
    pub byte_budget: Option<std::sync::Arc<std::sync::atomic::AtomicUsize>>,
}

#[derive(Clone, Debug)]
pub struct Response {
    pub status: u16,
    pub headers: HashMap<String, String>, // lowercase keys
    pub body: Vec<u8>,
    pub final_url: String,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> { self.headers.get(&name.to_lowercase()).map(|s| s.as_str()) }
    pub fn text_lossy(&self) -> String { String::from_utf8_lossy(&self.body).into_owned() }
}

pub fn fetch(url: &str, opts: &Options) -> Result<Response, String> {
    let mut current = url.to_string();
    let mut hop_opts = opts.clone();
    for _hop in 0..=10 {
        // Streaming hooks fire only for the first (direct) response:
        // after any redirect the scanner's base URL (the request URL)
        // no longer names the accepted document, so suppress
        // speculation entirely rather than guess (dx1 re-review).
        if _hop > 0 { hop_opts.chunk_hook = None; }
        let parsed = parse_url(&current)?;
        if !opts.allow_private && is_private_host(&parsed.host) {
            return Err(format!("SSRF_BLOCKED: {} resolves to a private/loopback address (pass --allow-private to override)", parsed.host));
        }
        for pat in &opts.block_patterns {
            if glob_match(pat, &current) { return Err(format!("SSRF_BLOCKED: URL matches block pattern {pat}")); }
        }
        let resp = fetch_once(&parsed, &hop_opts)?;
        if matches!(resp.status, 301 | 302 | 303 | 307 | 308) {
            if let Some(loc) = resp.header("location") {
                let next = resolve(&current, loc);
                if let Ok(np) = parse_url(&next) {
                    let has_auth = hop_opts.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("authorization"));
                    match redirect_action(resp.status, &parsed, &np, &hop_opts.method, !hop_opts.body.is_empty(), has_auth) {
                        RedirectAction::Refuse => {
                            return Err(format!("SSRF_BLOCKED: refusing cross-origin redirect of credential-bearing request: {} -> {}", parsed.origin(), np.origin()));
                        }
                        RedirectAction::FollowAsGet => {
                            hop_opts.method = String::new();
                            hop_opts.body = vec![];
                            if origin_changed(&parsed, &np) { strip_credentials(&mut hop_opts.headers); }
                        }
                        RedirectAction::Follow => {
                            if origin_changed(&parsed, &np) { strip_credentials(&mut hop_opts.headers); }
                        }
                    }
                }
                current = next;
                continue;
            }
        }
        let mut resp = resp;
        resp.final_url = current.clone();
        return Ok(resp);
    }
    Err("too many redirects".into())
}

fn glob_match(pat: &str, text: &str) -> bool {
    // simple * wildcard glob, case-insensitive
    let p: Vec<char> = pat.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    fn inner(p: &[char], t: &[char]) -> bool {
        if p.is_empty() { return t.is_empty(); }
        if p[0] == '*' {
            for i in 0..=t.len() { if inner(&p[1..], &t[i..]) { return true; } }
            false
        } else if !t.is_empty() && p[0] == t[0] { inner(&p[1..], &t[1..]) } else { false }
    }
    inner(&p, &t)
}

fn fetch_once(u: &Url, opts: &Options) -> Result<Response, String> {
    // Socket timeouts are sampled ONCE per fetch from the remaining
    // deadline: a blocking read/write entered just before expiry can
    // therefore continue until that sampled interval elapses (bounded
    // by min(configured timeout, remaining-at-fetch-start)). The
    // absolute deadline is enforced at operation boundaries — connect
    // attempts, header loop, BodyReader fills, DNS wait — not as a
    // hard preemption of an in-flight blocking call (dx1 round-5).
    let timeout = {
        let base = Duration::from_millis(if opts.timeout_ms == 0 { 15_000 } else { opts.timeout_ms });
        match opts.deadline {
            Some(d) => base.min(d.saturating_duration_since(std::time::Instant::now())),
            None => base,
        }
    };
    if timeout.is_zero() { return Err("deadline exceeded".into()); }
    let request = build_request(u, opts);

    // Reuse an idle connection for this origin when one is pooled. A stale
    // keep-alive connection may fail before any response headers arrive; that
    // is the one case we retry on a freshly opened connection.
    if let Some(mut conn) = pool_take(u).filter(|c| conn_peer_allowed(c, opts.allow_private)) {
        conn.set_timeouts(timeout);
        match send_and_read(&mut conn, &request, opts.chunk_hook.clone(), opts.deadline, opts.byte_budget.clone()) {
            Ok((raw, clean)) => {
                recycle(u, conn, &raw, clean);
                return finalize(raw, opts);
            }
            // Retry on a fresh connection only when replay is provably
            // safe: nothing was written, or the method is GET/HEAD. A
            // written POST (e.g. login) is never silently resubmitted.
            Err(err) if err.before_headers && replay_safe(&opts.method, err.sent_bytes) => { /* stale pooled connection: retry once, fresh */ }
            Err(err) => return Err(err.message),
        }
    }

    let mut conn = connect(u, opts, timeout)?;
    let (raw, clean) = send_and_read(&mut conn, &request, opts.chunk_hook.clone(), opts.deadline, opts.byte_budget.clone()).map_err(|e| e.message)?;
    recycle(u, conn, &raw, clean);
    finalize(raw, opts)
}

fn build_request(u: &Url, opts: &Options) -> Vec<u8> {
    // No "Connection: close": HTTP/1.1 is keep-alive by default so the
    // connection can go back to the pool after a framed response.
    let method = if opts.method.is_empty() { "GET" } else { &opts.method };
    let mut req = format!(
        "{} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {}\r\nAccept: */*\r\nAccept-Encoding: gzip\r\n",
        method,
        u.path_query,
        hostport(u),
        if opts.user_agent.is_empty() { "Dixie/1.0 (Rust; agent browser)" } else { &opts.user_agent }
    );
    for (k, v) in &opts.headers { req.push_str(&format!("{k}: {v}\r\n")); }
    if !opts.body.is_empty() {
        req.push_str(&format!("Content-Length: {}\r\n", opts.body.len()));
    }
    req.push_str("\r\n");
    let mut bytes = req.into_bytes();
    bytes.extend_from_slice(&opts.body);
    bytes
}

/// Drop credential headers (used when a redirect crosses hosts, so a
/// bearer/cookie scoped to the origin host never leaks to a third party).
fn strip_credentials(headers: &mut Vec<(String, String)>) {
    headers.retain(|(k, _)| !k.eq_ignore_ascii_case("authorization") && !k.eq_ignore_ascii_case("cookie"));
}

/// Credentials are scoped to an origin: any scheme/host/effective-port
/// change on redirect strips them (dx1 finding 4).
fn origin_changed(a: &Url, b: &Url) -> bool {
    a.scheme != b.scheme || a.host != b.host || a.port != b.port
}

/// Destination policy on the *resolved socket address* (not the hostname
/// string): private/loopback/link-local destinations are refused unless
/// allow_private, including IPv4-mapped IPv6 forms. Applied at every
/// fresh connect and to pooled-connection peer addresses at checkout
/// (dx1 finding 3: hostname checks alone miss DNS rebinding/proxies).
/// Per-attempt connect budget: the caller's per-operation timeout,
/// capped by the remaining time to the absolute deadline. None when
/// the deadline has already expired (no attempt may start).
fn attempt_budget(timeout: Duration, deadline: Option<std::time::Instant>) -> Option<Duration> {
    match deadline {
        Some(d) => {
            let r = d.saturating_duration_since(std::time::Instant::now());
            if r.is_zero() { None } else { Some(r.min(timeout)) }
        }
        None => Some(timeout),
    }
}

/// Dial one address if any budget remains at dial time.
fn dial_before(
    addr: &std::net::SocketAddr,
    timeout: Duration,
    deadline: Option<std::time::Instant>,
) -> std::io::Result<TcpStream> {
    match attempt_budget(timeout, deadline) {
        Some(budget) => TcpStream::connect_timeout(addr, budget),
        None => Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "connect deadline exceeded")),
    }
}

/// Sequential connect over pre-filtered addresses (dx1 v3 outcome: the
/// happy-eyeballs race showed no measurable gain in three paired
/// rounds and carried thread/permit overhead on the fast path, so v3
/// keeps v2's sequential policy with the deadline re-checked before
/// EVERY attempt — nothing starts at/after expiry, and fallbacks
/// never receive a fresh full duration past the deadline).
fn connect_sequential(
    addrs: Vec<std::net::SocketAddr>,
    timeout: Duration,
    deadline: Option<std::time::Instant>,
) -> std::io::Result<TcpStream> {
    let mut last_err: Option<std::io::Error> = None;
    for a in &addrs {
        match dial_before(a, timeout, deadline) {
            Ok(s) => return Ok(s),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::TimedOut, "connect deadline exceeded")))
}

fn addr_allowed(addr: &std::net::SocketAddr, allow_private: bool) -> bool {
    if allow_private { return true; }
    match addr.ip() {
        std::net::IpAddr::V4(v4) => !is_private_host(&v4.to_string()),
        std::net::IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => !is_private_host(&v4.to_string()),
            None => !is_private_host(&v6.to_string()),
        },
    }
}

fn conn_peer_allowed(conn: &Conn, allow_private: bool) -> bool {
    let peer = match conn {
        Conn::Http(s) => s.peer_addr(),
        #[cfg(has_openssl)]
        Conn::Tls(t) => t.stream.peer_addr(),
    };
    match peer {
        Ok(addr) => addr_allowed(&addr, allow_private),
        // Unverifiable peer: discard rather than reuse (the pooled
        // connection may have been opened under a permissive policy).
        Err(_) => false,
    }
}

/// What a redirect hop may do with the in-flight request (dx1 finding 2):
/// - Refuse: credential-bearing requests (body present or Authorization
///   header set) must never be resent to a different origin.
/// - FollowAsGet: 301/302/303 rewrite non-GET to GET and drop the body
///   (RFC 9110 semantics), same-origin only when a body was present.
/// - Follow: 307/308 preserve method+body (same-origin), any GET/HEAD
///   follows freely (headers already origin-stripped by the caller).
#[derive(Debug, PartialEq)]
enum RedirectAction { Follow, FollowAsGet, Refuse }

fn redirect_action(status: u16, from: &Url, to: &Url, method: &str, has_body: bool, has_auth: bool) -> RedirectAction {
    let cross_origin = origin_changed(from, to);
    let is_get = method.is_empty() || method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD");
    if cross_origin && (has_body || has_auth) { return RedirectAction::Refuse; }
    // Method rewrite rules (dx1 re-review): 303 rewrites any non-GET/HEAD
    // to GET; 301/302 rewrite only POST. Other methods preserve.
    if !is_get && status == 303 { return RedirectAction::FollowAsGet; }
    if method.eq_ignore_ascii_case("POST") && matches!(status, 301 | 302) {
        return RedirectAction::FollowAsGet;
    }
    if !is_get && has_body && cross_origin { return RedirectAction::Refuse; }
    RedirectAction::Follow
}

/// A pooled-connection retry replays the request on a fresh connection.
/// Safe only when provably nothing was sent (sent_bytes == 0, e.g. stale
/// pooled conn refused the first write) or the method is replay-safe
/// (GET/HEAD). A written non-idempotent request (login POST) whose
/// response was lost must never be silently resubmitted (dx1 finding).
fn replay_safe(method: &str, sent_bytes: usize) -> bool {
    if sent_bytes == 0 { return true; }
    method.is_empty() || method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD")
}

// ---------------------------------------------------------------------------
// Connection pool: idle keep-alive connections per origin, shared across
// all threads. (Was thread-local: script fetches on spawned workers could
// not see the HTML connection pooled on the main thread, so every
// subresource paid a fresh DNS+TCP+TLS handshake.) A checked-out
// connection is owned by exactly one thread at a time; the pool mutex
// only guards checkout/checkin, never concurrent use of a connection.
// ---------------------------------------------------------------------------

type Origin = (String, String, u16);

const MAX_IDLE_PER_ORIGIN: usize = 6;

static POOL: std::sync::LazyLock<std::sync::Mutex<HashMap<Origin, Vec<Conn>>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

fn origin_of(u: &Url) -> Origin { (u.scheme.clone(), u.host.clone(), u.port) }

fn pool_take(u: &Url) -> Option<Conn> {
    let mut pool = POOL.lock().ok()?;
    pool.get_mut(&origin_of(u))?.pop()
}

fn pool_put(u: &Url, conn: Conn) {
    if let Ok(mut pool) = POOL.lock() {
        let idle = pool.entry(origin_of(u)).or_default();
        if idle.len() < MAX_IDLE_PER_ORIGIN { idle.push(conn); }
    }
}

fn recycle(u: &Url, conn: Conn, raw: &RawResponse, clean_boundary: bool) {
    if clean_boundary && raw.permits_reuse() {
        capture_session(u, &conn);
        pool_put(u, conn);
    }
}

// ---------------------------------------------------------------------------
// DNS cache: resolve each host:port once (60s TTL), share across connects.
// ---------------------------------------------------------------------------

static DNS_CACHE: std::sync::LazyLock<std::sync::Mutex<HashMap<String, (Vec<std::net::SocketAddr>, std::time::Instant)>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

fn resolve_cached(host: &str, port: u16, deadline: Option<std::time::Instant>) -> Vec<std::net::SocketAddr> {
    use std::net::ToSocketAddrs as _;
    let key = format!("{host}:{port}");
    if let Ok(cache) = DNS_CACHE.lock() {
        if let Some((addrs, at)) = cache.get(&key) {
            if at.elapsed() < Duration::from_secs(60) { return addrs.clone(); }
        }
    }
    // DNS is a blocking OS call with no timeout knob: when an absolute
    // deadline applies, resolve on a helper thread and abandon on
    // timeout (the detached thread finishes whenever the OS answers;
    // the fetch itself returns at the deadline — dx1 round-4 finding 2).
    let addrs: Vec<std::net::SocketAddr> = match deadline {
        Some(d) => {
            let remain = d.saturating_duration_since(std::time::Instant::now());
            if remain.is_zero() { return vec![]; }
            let (tx, rx) = std::sync::mpsc::channel();
            let h = host.to_string();
            std::thread::spawn(move || {
                let v: Vec<std::net::SocketAddr> = (h.as_str(), port).to_socket_addrs().map(|i| i.collect()).unwrap_or_default();
                let _ = tx.send(v);
            });
            rx.recv_timeout(remain).unwrap_or_default()
        }
        None => (host, port).to_socket_addrs().map(|i| i.collect()).unwrap_or_default(),
    };
    if !addrs.is_empty() {
        if let Ok(mut cache) = DNS_CACHE.lock() {
            cache.insert(key, (addrs.clone(), std::time::Instant::now()));
        }
    }
    addrs
}

enum Conn {
    Http(TcpStream),
    #[cfg(has_openssl)]
    Tls(TlsConn),
}

impl Conn {
    fn set_timeouts(&self, timeout: Duration) {
        let stream: &TcpStream = match self {
            Conn::Http(s) => s,
            #[cfg(has_openssl)]
            Conn::Tls(t) => &t.stream,
        };
        stream.set_read_timeout(Some(timeout)).ok();
        stream.set_write_timeout(Some(timeout)).ok();
    }

    /// Returns (bytes_written_before_error, error) on failure so callers
    /// can prove whether any part of the request reached the peer.
    fn write_all(&mut self, bytes: &[u8]) -> Result<usize, (usize, String)> {
        match self {
            Conn::Http(s) => {
                let mut off = 0usize;
                while off < bytes.len() {
                    match s.write(&bytes[off..]) {
                        Ok(0) => return Err((off, "write returned 0".into())),
                        Ok(n) => off += n,
                        Err(e) => return Err((off, e.to_string())),
                    }
                }
                Ok(off)
            }
            #[cfg(has_openssl)]
            Conn::Tls(t) => t.write_all(bytes),
        }
    }
}

fn connect(u: &Url, opts: &Options, timeout: Duration) -> Result<Conn, String> {
    if u.scheme == "https" {
        #[cfg(has_openssl)]
        { TlsConn::connect(u, timeout, opts.allow_private, opts.deadline).map(Conn::Tls) }
        #[cfg(not(has_openssl))]
        { let _ = timeout; Err("https unavailable: OpenSSL not found at build time".into()) }
    } else {
        let allowed: Vec<std::net::SocketAddr> = resolve_cached(&u.host, u.port, opts.deadline)
            .into_iter().filter(|a| addr_allowed(a, opts.allow_private)).collect();
        let stream = match connect_sequential(allowed, timeout, opts.deadline) {
            Ok(s) => s,
            Err(e) => return Err(format!("connect {}:{}: {}", u.host, u.port, e)),
        };
        stream.set_nodelay(true).ok();
        stream.set_read_timeout(Some(timeout)).ok();
        stream.set_write_timeout(Some(timeout)).ok();
        Ok(Conn::Http(stream))
    }
}

/// Warm the shared SSL_CTX on a background thread so CA-bundle loading
/// overlaps DNS/TCP instead of serializing after connect (dx2 V4 item:
/// measured ctx=5-12ms on the first connection of every process).
pub fn warm_ctx() {
    #[cfg(has_openssl)]
    { let _ = shared_ctx(); }
}

// ---------------------------------------------------------------------------
// HTTP/1.1 response framing
// ---------------------------------------------------------------------------

const MAX_HEADER_BYTES: usize = 1 << 20;
const MAX_BODY_BYTES: usize = 512 << 20;

struct RawResponse {
    version: String,
    status: u16,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl RawResponse {
    fn permits_reuse(&self) -> bool { response_allows_reuse(&self.version, self.status, &self.headers) }
}

/// Keep-alive decision: the response must be self-delimiting and not ask for
/// the connection to be closed. HTTP/1.0 defaults to close.
fn response_allows_reuse(version: &str, status: u16, headers: &HashMap<String, String>) -> bool {
    let connection = headers.get("connection").map(|v| v.to_lowercase()).unwrap_or_default();
    let tokens: Vec<&str> = connection.split(',').map(|t| t.trim()).filter(|t| !t.is_empty()).collect();
    if tokens.contains(&"close") { return false; }
    let http11 = version.eq_ignore_ascii_case("HTTP/1.1");
    if !http11 && !(version.eq_ignore_ascii_case("HTTP/1.0") && tokens.contains(&"keep-alive")) { return false; }
    // These statuses never carry a body, so the connection is at a boundary.
    if (100..200).contains(&status) || status == 204 || status == 304 { return true; }
    let te = headers.get("transfer-encoding").map(|v| v.to_lowercase()).unwrap_or_default();
    if te.split(',').any(|t| t.trim() == "chunked") { return true; }
    headers.contains_key("content-length")
}

struct ExchangeError {
    message: String,
    /// True when nothing of the response had been read yet.
    before_headers: bool,
    /// Bytes of the request provably written before the failure;
    /// usize::MAX for read-phase errors (full request was sent).
    sent_bytes: usize,
}

impl ExchangeError {
    fn early(message: impl Into<String>) -> Self { Self { message: message.into(), before_headers: true, sent_bytes: usize::MAX } }
    fn late(message: impl Into<String>) -> Self { Self { message: message.into(), before_headers: false, sent_bytes: usize::MAX } }
}

/// Send one request and read its framed response. The bool is true when the
/// connection sits exactly on a message boundary and may be pooled.
fn send_and_read(conn: &mut Conn, request: &[u8], hook: Option<std::sync::Arc<dyn Fn(&[u8]) + Send + Sync>>, deadline: Option<std::time::Instant>, byte_budget: Option<std::sync::Arc<std::sync::atomic::AtomicUsize>>) -> Result<(RawResponse, bool), ExchangeError> {
    conn.write_all(request).map_err(|(sent, e)| ExchangeError { message: format!("write request: {e}"), before_headers: true, sent_bytes: sent })?;
    read_response(conn, hook, deadline, byte_budget)
}

fn read_response(conn: &mut Conn, hook: Option<std::sync::Arc<dyn Fn(&[u8]) + Send + Sync>>, deadline: Option<std::time::Instant>, byte_budget: Option<std::sync::Arc<std::sync::atomic::AtomicUsize>>) -> Result<(RawResponse, bool), ExchangeError> {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    let header_end = loop {
        if let Some(d) = deadline {
            if std::time::Instant::now() > d { return Err(ExchangeError::early("deadline exceeded")); }
        }
        if let Some(pos) = find_header_end(&buf) { break pos; }
        if buf.len() > MAX_HEADER_BYTES { return Err(ExchangeError::early("HTTP response headers too large")); }
        let n = conn.read_source(&mut chunk).map_err(|e| ExchangeError::early(format!("read response: {e}")))?;
        if n == 0 {
            let msg = if buf.is_empty() { "connection closed before response" } else { "malformed HTTP response (no header terminator)" };
            return Err(ExchangeError::early(msg));
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let pending: Vec<u8> = buf[header_end + 4..].to_vec();
    let (version, status, headers) = parse_head(&head);
    // Hooks receive framed body bytes; for gzip responses wrap the user
    // hook with an incremental inflater so callers see plaintext.
    // Redirect bodies are not the accepted document: never fire hooks
    // for them (dx1 finding 6).
    let is_redirect = (300..400).contains(&status) && headers.contains_key("location");
    let eff_hook = match (&hook, headers.get("content-encoding").map(|v| v.to_lowercase()).as_deref()) {
        _ if is_redirect => None,
        (Some(h), Some(enc)) if enc == "gzip" => Some(wrap_gunzip_hook(h.clone())),
        (Some(h), _) => Some(h.clone()),
        (None, _) => None,
    };
    // Body bytes that arrived coalesced with the headers (pending) never
    // pass through fill(): debit them up front so the shared budget
    // accounts every wire byte (dx1 round-4 finding 1).
    if let Some(b) = &byte_budget {
        if !charge_byte_budget(b, pending.len()) {
            return Err(ExchangeError::early("byte budget exceeded"));
        }
    }
    let mut reader = BodyReader::new(conn, pending).with_hook(eff_hook).with_budget(deadline, byte_budget);
    let body = read_body(&mut reader, status, &headers).map_err(|e| ExchangeError::late(format!("read response body: {e}")))?;
    let clean = reader.at_clean_boundary();
    Ok((RawResponse { version, status, headers, body }, clean))
}

fn parse_head(head: &str) -> (String, u16, HashMap<String, String>) {
    let mut version = String::new();
    let mut status = 0u16;
    let mut headers: HashMap<String, String> = HashMap::new();
    for (i, line) in head.lines().enumerate() {
        if i == 0 {
            let mut parts = line.split_whitespace();
            version = parts.next().unwrap_or("").to_string();
            status = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        } else if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_lowercase(), v.trim().to_string());
        }
    }
    (version, status, headers)
}

fn find_header_end(b: &[u8]) -> Option<usize> {
    b.windows(4).position(|w| w == b"\r\n\r\n")
}

/// Byte source for framed reads: a pooled connection or, in tests, a cursor.
trait ReadSource {
    fn read_source(&mut self, buf: &mut [u8]) -> Result<usize, String>;
}

impl ReadSource for Conn {
    fn read_source(&mut self, buf: &mut [u8]) -> Result<usize, String> {
        match self {
            Conn::Http(s) => s.read(buf).map_err(|e| e.to_string()),
            #[cfg(has_openssl)]
            Conn::Tls(t) => t.read(buf),
        }
    }
}

/// Debit `n` bytes from a shared remaining-bytes budget atomically.
/// Returns false (leaving the remainder unchanged) when insufficient.
fn charge_byte_budget(budget: &std::sync::atomic::AtomicUsize, n: usize) -> bool {
    use std::sync::atomic::Ordering::SeqCst;
    budget.fetch_update(SeqCst, SeqCst, |rem| if rem >= n { Some(rem - n) } else { None }).is_ok()
}

/// Buffered reader that never reads past the end of the current message.
struct BodyReader<'a, S: ReadSource> {
    source: &'a mut S,
    buf: Vec<u8>,
    pos: usize,
    hook: Option<std::sync::Arc<dyn Fn(&[u8]) + Send + Sync>>,
    deadline: Option<std::time::Instant>,
    byte_budget: Option<std::sync::Arc<std::sync::atomic::AtomicUsize>>,
}

impl<'a, S: ReadSource> BodyReader<'a, S> {
    fn new(source: &'a mut S, pending: Vec<u8>) -> Self { Self { source, buf: pending, pos: 0, hook: None, deadline: None, byte_budget: None } }

    fn with_hook(mut self, hook: Option<std::sync::Arc<dyn Fn(&[u8]) + Send + Sync>>) -> Self {
        self.hook = hook;
        self
    }

    fn with_budget(mut self, deadline: Option<std::time::Instant>, byte_budget: Option<std::sync::Arc<std::sync::atomic::AtomicUsize>>) -> Self {
        self.deadline = deadline;
        self.byte_budget = byte_budget;
        self
    }

    fn fire_hook(&self, from: usize, len: usize) {
        if let Some(h) = &self.hook {
            let end = (from + len).min(self.buf.len());
            if end > from { h(&self.buf[from..end]); }
        }
    }

    /// Discard consumed bytes, then pull more from the source.
    /// Enforces the shared absolute deadline and byte budget *during*
    /// transfer (dx1 re-review): once spent, reading stops immediately
    /// rather than after the response materializes.
    fn fill(&mut self) -> Result<bool, String> {
        if let Some(d) = self.deadline {
            if std::time::Instant::now() > d { return Err("deadline exceeded".into()); }
        }
        if self.pos > 0 {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        let mut chunk = [0u8; 16 * 1024];
        let n = self.source.read_source(&mut chunk)?;
        if n == 0 { return Ok(false); }
        if let Some(budget) = &self.byte_budget {
            if !charge_byte_budget(budget, n) { return Err("byte budget exceeded".into()); }
        }
        self.buf.extend_from_slice(&chunk[..n]);
        Ok(true)
    }

    fn read_line(&mut self) -> Result<Vec<u8>, String> {
        loop {
            if let Some(i) = self.buf[self.pos..].windows(2).position(|w| w == b"\r\n") {
                let line = self.buf[self.pos..self.pos + i].to_vec();
                self.pos += i + 2;
                return Ok(line);
            }
            if self.buf.len() - self.pos > MAX_HEADER_BYTES { return Err("chunk framing line too long".into()); }
            if !self.fill()? { return Err("unexpected EOF while reading chunk framing".into()); }
        }
    }

    fn read_exact_n(&mut self, mut n: usize, out: &mut Vec<u8>) -> Result<(), String> {
        while n > 0 {
            if self.pos >= self.buf.len() && !self.fill()? { return Err("unexpected EOF while reading body".into()); }
            let take = (self.buf.len() - self.pos).min(n);
            let from = self.pos;
            out.extend_from_slice(&self.buf[self.pos..self.pos + take]);
            self.pos += take;
            n -= take;
            self.fire_hook(from, take);
        }
        Ok(())
    }

    fn read_to_end(&mut self, out: &mut Vec<u8>) -> Result<(), String> {
        loop {
            if self.pos < self.buf.len() {
                let from = self.pos;
                let len = self.buf.len() - self.pos;
                out.extend_from_slice(&self.buf[self.pos..]);
                self.pos = self.buf.len();
                self.fire_hook(from, len);
            }
            if !self.fill()? { return Ok(()); }
        }
    }

    /// True when no unread bytes remain buffered: safe to pool the connection.
    fn at_clean_boundary(&self) -> bool { self.pos >= self.buf.len() }
}

fn read_body<S: ReadSource>(reader: &mut BodyReader<'_, S>, status: u16, headers: &HashMap<String, String>) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    if (100..200).contains(&status) || status == 204 || status == 304 { return Ok(body); }
    let te = headers.get("transfer-encoding").map(|v| v.to_lowercase()).unwrap_or_default();
    if te.split(',').any(|t| t.trim() == "chunked") {
        read_chunked(reader, &mut body)?;
        return Ok(body);
    }
    if let Some(len) = headers.get("content-length") {
        let n: usize = len.trim().parse().map_err(|_| format!("invalid content-length: {len}"))?;
        if n > MAX_BODY_BYTES { return Err(format!("body too large: {n} bytes")); }
        reader.read_exact_n(n, &mut body)?;
        return Ok(body);
    }
    // No framing: the body runs to end of stream, so this connection cannot be reused.
    reader.read_to_end(&mut body)?;
    if body.len() > MAX_BODY_BYTES { return Err("body too large".into()); }
    Ok(body)
}

fn read_chunked<S: ReadSource>(reader: &mut BodyReader<'_, S>, out: &mut Vec<u8>) -> Result<(), String> {
    loop {
        let line = String::from_utf8_lossy(&reader.read_line()?).into_owned();
        let size_str = line.trim().split(';').next().unwrap_or("").trim().to_string();
        let size = usize::from_str_radix(&size_str, 16).map_err(|_| format!("invalid chunk size: {line}"))?;
        if size == 0 {
            // Trailer section ends with an empty line.
            loop {
                if reader.read_line()?.is_empty() { break; }
            }
            return Ok(());
        }
        if out.len() + size > MAX_BODY_BYTES { return Err("body too large".into()); }
        reader.read_exact_n(size, out)?;
        let mut crlf = Vec::new();
        // Framing bytes must not reach the body hook (would corrupt the
        // gzip stream for streaming consumers).
        let saved_hook = reader.hook.take();
        let crlf_res = reader.read_exact_n(2, &mut crlf);
        reader.hook = saved_hook;
        crlf_res?;
        if crlf != b"\r\n" { return Err("malformed chunk terminator".into()); }
    }
}

fn finalize(raw: RawResponse, opts: &Options) -> Result<Response, String> {
    let RawResponse { status, headers, body, .. } = raw;
    let mut body = body;
    if headers.get("content-encoding").map(|v| v.to_lowercase()).as_deref() == Some("gzip") {
        #[cfg(has_zlib)]
        {
            // Decoded-size bound: when a shared byte budget is active,
            // cap inflation at the remaining budget and debit the
            // decoded length afterwards so later/concurrent responses
            // see the true decoded consumption (dx1 round-4 finding 1).
            // Without a budget, the absolute MAX_BODY_BYTES cap applies.
            // gunzip debits each produced chunk from the shared budget
            // before appending (strict cap); cap is the absolute backstop.
            let decoded = gunzip(&body, MAX_BODY_BYTES, opts.byte_budget.as_deref())?;
            body = decoded;
        }
        #[cfg(not(has_zlib))]
        { let _ = &body; return Err("gzip body but zlib not found at build time".into()); }
    }
    Ok(Response { status, headers, body, final_url: String::new() })
}

#[cfg(has_zlib)]
#[repr(C)]
struct ZStream {
    next_in: *const u8,
    avail_in: u32,
    total_in: usize,
    next_out: *mut u8,
    avail_out: u32,
    total_out: usize,
    msg: *const std::ffi::c_char,
    state: *mut std::ffi::c_void,
    zalloc: Option<extern "C" fn(*mut std::ffi::c_void, u32, u32) -> *mut std::ffi::c_void>,
    zfree: Option<extern "C" fn(*mut std::ffi::c_void, *mut std::ffi::c_void)>,
    opaque: *mut std::ffi::c_void,
    data_type: i32,
    adler: usize,
    reserved: usize,
}

#[cfg(has_zlib)]
#[link(name = "z")]
extern "C" {
    fn inflateInit2_(strm: *mut ZStream, window_bits: i32, version: *const std::ffi::c_char, stream_size: i32) -> i32;
    fn inflate(strm: *mut ZStream, flush: i32) -> i32;
    fn inflateEnd(strm: *mut ZStream) -> i32;
    fn zlibVersion() -> *const std::ffi::c_char;
}

/// Incremental gzip inflater for streaming body hooks: feed compressed
/// chunks as they arrive, plaintext comes out via the callback. On any
/// inflate error it goes inert (the hook simply stops firing plaintext);
/// the authoritative body is still produced by gunzip() in finalize().
#[cfg(has_zlib)]
struct ChunkInflater {
    zs: Box<ZStream>,
    failed: bool,
    produced_total: usize,
}

/// Cumulative plaintext budget for streaming hooks (dx1 finding 5):
/// past this the hook simply stops firing (body itself is unaffected).
#[cfg(has_zlib)]
const HOOK_PLAINTEXT_CAP: usize = 4 * 1024 * 1024;

/// Only ever touched under its Mutex (inside wrap_gunzip_hook), so moving
/// it between threads is safe.
#[cfg(has_zlib)]
unsafe impl Send for ChunkInflater {}

#[cfg(has_zlib)]
impl ChunkInflater {
    fn new() -> Self {
        let mut zs: Box<ZStream> = Box::new(unsafe { std::mem::zeroed() });
        unsafe { inflateInit2_(&mut *zs, 31, zlibVersion(), std::mem::size_of::<ZStream>() as i32); }
        Self { zs, failed: false, produced_total: 0 }
    }
    fn feed(&mut self, data: &[u8], cb: &dyn Fn(&[u8])) {
        if self.failed || data.is_empty() { return; }
        unsafe {
            self.zs.next_in = data.as_ptr();
            self.zs.avail_in = data.len() as u32;
            let mut out = vec![0u8; 16 * 1024];
            loop {
                self.zs.next_out = out.as_mut_ptr();
                self.zs.avail_out = out.len() as u32;
                let r = inflate(&mut *self.zs, 0);
                let produced = out.len() - self.zs.avail_out as usize;
                if produced > 0 {
                    self.produced_total += produced;
                    if self.produced_total > HOOK_PLAINTEXT_CAP { self.failed = true; break; }
                    cb(&out[..produced]);
                }
                if r == 1 { break; } // Z_STREAM_END
                if r != 0 {
                    if std::env::var_os("DIXIE_SPEC_DEBUG").is_some() { eprintln!("[spec] inflate failed r={r} avail_in={} data_len={}", self.zs.avail_in, data.len()); }
                    self.failed = true; break;
                }
                if self.zs.avail_in == 0 { break; }
            }
        }
    }
}

#[cfg(has_zlib)]
impl Drop for ChunkInflater {
    fn drop(&mut self) {
        unsafe { inflateEnd(&mut *self.zs); }
    }
}

/// Wrap a body hook so it receives decompressed plaintext chunks.
fn wrap_gunzip_hook(hook: std::sync::Arc<dyn Fn(&[u8]) + Send + Sync>) -> std::sync::Arc<dyn Fn(&[u8]) + Send + Sync> {
    #[cfg(has_zlib)]
    {
        let inflater = std::sync::Mutex::new(ChunkInflater::new());
        std::sync::Arc::new(move |bytes: &[u8]| {
            if let Ok(mut inf) = inflater.lock() { inf.feed(bytes, &*hook); }
        })
    }
    #[cfg(not(has_zlib))]
    { hook }
}

#[cfg(has_zlib)]
fn gunzip(data: &[u8], cap: usize, budget: Option<&std::sync::atomic::AtomicUsize>) -> Result<Vec<u8>, String> {
    // zlib FFI inflate with gzip window bits (31 = 16 + 15)
    unsafe {
        let mut zs: ZStream = std::mem::zeroed();
        zs.next_in = data.as_ptr();
        zs.avail_in = data.len() as u32;
        let ver = zlibVersion();
        let r = inflateInit2_(&mut zs, 31, ver, std::mem::size_of::<ZStream>() as i32);
        if r != 0 { return Err(format!("inflateInit2 failed: {r}")); }
        let mut out = Vec::new();
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            zs.next_out = chunk.as_mut_ptr();
            zs.avail_out = chunk.len() as u32;
            let r = inflate(&mut zs, 0);
            let produced = chunk.len() - zs.avail_out as usize;
            // Strict shared decoded bound (dx1 round-5): debit each
            // produced chunk atomically BEFORE appending; a failed
            // debit aborts inflation. Concurrent workers therefore
            // cannot each materialize up to a shared cap — total
            // decoded bytes appended never exceed the budget.
            if produced > 0 {
                if let Some(b) = budget {
                    if !charge_byte_budget(b, produced) {
                        inflateEnd(&mut zs);
                        return Err("decoded byte budget exceeded".into());
                    }
                }
            }
            if out.len() + produced > cap {
                inflateEnd(&mut zs);
                return Err(format!("decoded body exceeds cap: {} + {} > {cap}", out.len(), produced));
            }
            out.extend_from_slice(&chunk[..produced]);
            if r == 1 { break; } // Z_STREAM_END
            if r != 0 { inflateEnd(&mut zs); return Err(format!("inflate failed: {r}")); }
            if produced == 0 { break; }
        }
        inflateEnd(&mut zs);
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// TLS: OpenSSL FFI. One SSL object per pooled connection; the handshake,
// SNI and certificate verification happen only on a fresh connect.
// ---------------------------------------------------------------------------

#[cfg(has_openssl)]
use std::ffi::{c_char, c_int, c_long, c_void, CString};
#[cfg(has_openssl)]
use std::os::unix::io::AsRawFd;

#[cfg(has_openssl)]
#[link(name = "ssl")]
#[link(name = "crypto")]
extern "C" {
    fn TLS_client_method() -> *const c_void;
    fn SSL_CTX_new(method: *const c_void) -> *mut c_void;
    fn SSL_CTX_set_default_verify_paths(ctx: *mut c_void) -> c_int;
    fn SSL_CTX_load_verify_locations(ctx: *mut c_void, cafile: *const c_char, capath: *const c_char) -> c_int;
    fn OPENSSL_init_ssl(opts: u64, settings: *const c_void) -> c_int;
    fn SSL_CTX_get_cert_store(ctx: *const c_void) -> *mut c_void;
    fn BIO_new_mem_buf(buf: *const c_void, len: c_int) -> *mut c_void;
    fn BIO_free(bio: *mut c_void) -> c_int;
    fn PEM_read_bio_X509(bio: *mut c_void, cert: *mut *mut c_void, cb: *mut c_void, u: *mut c_void) -> *mut c_void;
    fn X509_STORE_add_cert(store: *mut c_void, cert: *mut c_void) -> c_int;
    fn X509_free(cert: *mut c_void);
    fn ERR_clear_error();
    fn SSL_CTX_set_verify(ctx: *mut c_void, mode: c_int, cb: *const c_void);
    fn SSL_new(ctx: *mut c_void) -> *mut c_void;
    fn SSL_set_fd(ssl: *mut c_void, fd: c_int) -> c_int;
    fn SSL_ctrl(ssl: *mut c_void, cmd: c_int, larg: c_long, par: *mut c_void) -> c_long;
    fn SSL_set1_host(ssl: *mut c_void, name: *const c_char) -> c_int;
    fn SSL_connect(ssl: *mut c_void) -> c_int;
    fn SSL_write(ssl: *mut c_void, buf: *const c_void, num: c_int) -> c_int;
    fn SSL_read(ssl: *mut c_void, buf: *mut c_void, num: c_int) -> c_int;
    fn SSL_get_verify_result(ssl: *mut c_void) -> c_long;
    fn SSL_free(ssl: *mut c_void);
    fn SSL_CTX_free(ctx: *mut c_void);
    fn SSL_get1_session(ssl: *mut c_void) -> *mut c_void;
    fn SSL_set_session(ssl: *mut c_void, session: *mut c_void) -> c_int;
    fn SSL_SESSION_free(session: *mut c_void);
    fn ERR_error_string_n(e: usize, buf: *mut c_char, len: usize);
    fn ERR_get_error() -> usize;
}

/// Return the first candidate that exists and loads successfully.
/// Pure over its injected predicates so the no-CA-store case is testable
/// without touching the real filesystem or a live SSL_CTX.
#[cfg(has_openssl)]
/// Mozilla CA bundle (https://curl.se/ca/cacert.pem), embedded so the
/// portable binary carries its own trust roots. System bundles are
/// incomplete in practice: Apple's /etc/ssl/cert.pem lacks roots that
/// real chains need (e.g. SSL.com TLS ECC Root CA 2022 behind
/// Cloudflare-fronted sites), and a statically linked OpenSSL's
/// compiled-in default paths may not exist on the target machine.
/// Refresh by re-downloading from the curl.se URL above.
const EMBEDDED_CA_BUNDLE: &[u8] = include_bytes!("../vendor/cacert.pem");

/// Parse every certificate in the embedded bundle into the context
/// store. Returns how many were added (duplicates are ignored by
/// OpenSSL and not counted). Caller must hold a valid ctx.
fn load_embedded_ca(ctx: *mut c_void) -> usize {
    unsafe {
        let store = SSL_CTX_get_cert_store(ctx);
        if store.is_null() || EMBEDDED_CA_BUNDLE.is_empty() {
            return 0;
        }
        let bio = BIO_new_mem_buf(EMBEDDED_CA_BUNDLE.as_ptr() as *const c_void, EMBEDDED_CA_BUNDLE.len() as c_int);
        if bio.is_null() {
            return 0;
        }
        let mut added = 0usize;
        loop {
            let cert = PEM_read_bio_X509(bio, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
            if cert.is_null() {
                break;
            }
            if X509_STORE_add_cert(store, cert) == 1 {
                added += 1;
            }
            X509_free(cert);
        }
        BIO_free(bio);
        // EOF surfaces as a queued PEM error; clear it so later TLS
        // failures report their own error, not this expected one.
        ERR_clear_error();
        added
    }
}

fn first_loadable_ca<F>(candidates: &[&str], exists: impl Fn(&str) -> bool, load: F) -> Option<String>
where
    F: Fn(&str) -> bool,
{
    for cand in candidates {
        if exists(cand) && load(cand) {
            return Some(cand.to_string());
        }
    }
    None
}

/// One process-wide SSL_CTX: verify-paths loading happens once instead of
/// per connection. SSL_CTX is thread-safe for SSL_new use. Never freed
/// (process-lifetime object; the CLI is short-lived).
#[cfg(has_openssl)]
fn shared_ctx() -> *mut c_void {
    static CTX: std::sync::LazyLock<usize> = std::sync::LazyLock::new(|| unsafe {
        // Host openssl.cnf drift must not change behavior: even a static
        // libcrypto reads $OPENSSLDIR/openssl.cnf by default, and a host
        // config activating an unloadable provider breaks TLS differently
        // per machine. Suppress config loading via OPENSSL_init_ssl —
        // never via set_var here (mutating the environment from a possibly
        // non-main thread while others getenv is UB, and it would leak
        // into child processes). Skipped when the operator set OPENSSL_CONF.
        const OPENSSL_INIT_NO_LOAD_CONFIG: u64 = 0x0000_0080;
        if std::env::var_os("OPENSSL_CONF").is_none() {
            OPENSSL_init_ssl(OPENSSL_INIT_NO_LOAD_CONFIG, std::ptr::null());
        }
        let ctx = SSL_CTX_new(TLS_client_method());
        if !ctx.is_null() {
            SSL_CTX_set_default_verify_paths(ctx);
            // set_default_verify_paths only registers lookup locations and
            // returns 1 even when no CA file exists, so decide by file
            // existence: unless the operator configured a CA source via
            // SSL_CERT_FILE/SSL_CERT_DIR, load the first bundle that exists
            // (additive — harmless where defaults already work). Warn only
            // when nothing loads; verification is never skipped.
            let operator_ca = std::env::var_os("SSL_CERT_FILE").is_some() || std::env::var_os("SSL_CERT_DIR").is_some();
            if operator_ca {
                // set_default_verify_paths honors SSL_CERT_FILE/DIR, but a
                // stale operator path (e.g. a runner image pointing at a
                // removed Homebrew bundle) silently loads nothing. Name it.
                if let Some(f) = std::env::var_os("SSL_CERT_FILE") {
                    if !std::path::Path::new(&f).exists() {
                        eprintln!("dixie: warning: SSL_CERT_FILE={} does not exist; TLS verification may fail", f.to_string_lossy());
                    }
                }
            }
            // Embedded Mozilla roots are the floor, additive to any
            // operator/default store above: extra public roots never
            // break a private chain, and a stale or missing system
            // bundle must not be able to break public TLS. Only if the
            // embedded bundle somehow yields nothing do we fall back to
            // probing well-known system/Homebrew bundle paths.
            let embedded_added = load_embedded_ca(ctx);
            if embedded_added == 0 && !operator_ca {
                let loaded = first_loadable_ca(
                    &["/etc/ssl/certs/ca-certificates.crt", "/etc/pki/tls/certs/ca-bundle.crt", "/etc/ssl/cert.pem", "/opt/homebrew/etc/openssl@3/cert.pem", "/usr/local/etc/openssl@3/cert.pem"],
                    |p| std::path::Path::new(p).exists(),
                    |p| match CString::new(p) {
                        Ok(cs) => SSL_CTX_load_verify_locations(ctx, cs.as_ptr(), std::ptr::null()) == 1,
                        Err(_) => false,
                    },
                );
                if loaded.is_none() {
                    eprintln!("dixie: warning: no CA certificate store loaded (embedded bundle empty; system bundle probes also failed); TLS verification will fail");
                }
            }
            SSL_CTX_set_verify(ctx, 0x01, std::ptr::null()); // SSL_VERIFY_PEER
        }
        ctx as usize
    });
    *CTX as *mut c_void
}

/// TLS session cache per (host, port) for resumption on fresh connections.
/// Captured at recycle time (after the exchange, when TLS 1.3 tickets have
/// been processed) as well as opportunistically after handshake.
#[cfg(has_openssl)]
static SESSIONS: std::sync::LazyLock<std::sync::Mutex<HashMap<(String, u16), usize>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

/// Apply the cached session for (host, port) to a fresh SSL object.
/// The cache lock is held across SSL_set_session: a concurrent
/// capture_session replacement must not free the borrowed SSL_SESSION
/// between lookup and use (dx1 critical: use-after-free race).
#[cfg(has_openssl)]
fn session_apply(ssl: *mut c_void, host: &str, port: u16) {
    if let Ok(m) = SESSIONS.lock() {
        if let Some(s) = m.get(&(host.to_string(), port)).copied() {
            unsafe { SSL_set_session(ssl, s as *mut c_void); }
        }
    }
}

#[cfg(has_openssl)]
fn capture_session(u: &Url, conn: &Conn) {
    if let Conn::Tls(t) = conn {
        unsafe {
            let s = SSL_get1_session(t.ssl);
            if !s.is_null() {
                if let Ok(mut m) = SESSIONS.lock() {
                    if let Some(old) = m.insert((u.host.clone(), u.port), s as usize) {
                        SSL_SESSION_free(old as *mut c_void);
                    }
                } else {
                    SSL_SESSION_free(s);
                }
            }
        }
    }
}

#[cfg(not(has_openssl))]
fn capture_session(_u: &Url, _conn: &Conn) {}

#[cfg(has_openssl)]
unsafe fn tls_err_str(ctx_err: &str) -> String {
    let e = ERR_get_error();
    if e == 0 { return ctx_err.to_string(); }
    let mut buf = vec![0u8; 256];
    ERR_error_string_n(e, buf.as_mut_ptr() as *mut c_char, buf.len());
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    format!("{ctx_err}: {}", String::from_utf8_lossy(&buf[..end]))
}

#[cfg(has_openssl)]
struct TlsConn {
    ssl: *mut c_void,
    stream: TcpStream,
}

/// The global pool moves connections between threads, but a connection is
/// only ever *used* by the thread that checked it out (exclusive
/// ownership transfer under the pool lock). OpenSSL objects must not be
/// used concurrently from multiple threads; sequential handoff is safe.
#[cfg(has_openssl)]
unsafe impl Send for TlsConn {}

#[cfg(has_openssl)]
impl TlsConn {
    fn connect(u: &Url, timeout: Duration, allow_private: bool, deadline: Option<std::time::Instant>) -> Result<Self, String> {
        unsafe {
            // DIXIE_NET_TIMING=1: per-phase connect breakdown (diagnostics).
            let timing = std::env::var_os("DIXIE_NET_TIMING").is_some();
            let t0 = std::time::Instant::now();
            let addrs: Vec<std::net::SocketAddr> = resolve_cached(&u.host, u.port, deadline);
            let t_resolve = t0.elapsed().as_millis();
            // Raced tries (happy eyeballs): first success wins; timing kept.
            let n_addrs = addrs.len();
            let allowed: Vec<std::net::SocketAddr> = addrs.into_iter().filter(|a| addr_allowed(a, allow_private)).collect();
            let stream = match connect_sequential(allowed, timeout, deadline) {
                Ok(s) => s,
                Err(e) => return Err(format!("connect {}:{}: {}", u.host, u.port, e)),
            };
            let t_tcp = t0.elapsed().as_millis();
            stream.set_nodelay(true).ok();
            stream.set_read_timeout(Some(timeout)).ok();
            stream.set_write_timeout(Some(timeout)).ok();
            let ctx = shared_ctx();
            if ctx.is_null() { return Err("SSL_CTX_new failed".to_string()); }
            let t_ctx = t0.elapsed().as_millis();
            let ssl = SSL_new(ctx);
            if ssl.is_null() { return Err(tls_err_str("SSL_new failed")); }
            let host_c = CString::new(u.host.trim_matches(|c| c == '[' || c == ']').as_bytes()).unwrap_or_else(|_| CString::new("").unwrap());
            SSL_ctrl(ssl, 55, 0, host_c.as_ptr() as *mut c_void); // SSL_CTRL_SET_TLSEXT_HOSTNAME
            SSL_set1_host(ssl, host_c.as_ptr());
            // Resumption: offer the cached session for this host, if any.
            session_apply(ssl, &u.host, u.port);
            SSL_set_fd(ssl, stream.as_raw_fd());
            if SSL_connect(ssl) != 1 {
                let m = tls_err_str("TLS handshake failed");
                SSL_free(ssl);
                return Err(m);
            }
            if timing {
                let t_end = t0.elapsed().as_millis();
                eprintln!("[net-timing] {} addrs={} resolve={}ms tcp={}ms ctx={}ms handshake={}ms verify={}", u.host, n_addrs, t_resolve, t_tcp.saturating_sub(t_resolve), t_ctx.saturating_sub(t_tcp), t_end.saturating_sub(t_ctx), SSL_get_verify_result(ssl));
            }
            let verify = SSL_get_verify_result(ssl);
            if verify != 0 {
                SSL_free(ssl);
                return Err(format!("TLS certificate verification failed (code {verify})"));
            }
            Ok(Self { ssl, stream })
        }
    }

    fn write_all(&mut self, bytes: &[u8]) -> Result<usize, (usize, String)> {
        unsafe {
            let mut off = 0usize;
            while off < bytes.len() {
                let n = SSL_write(self.ssl, bytes[off..].as_ptr() as *const c_void, (bytes.len() - off) as c_int);
                // A failed SSL_write may still have transmitted a record
                // internally, so off==0 does NOT prove unsent for TLS:
                // report MAX (delivery unknown) on any write failure after
                // an attempt (dx1 round-4 finding 3).
                if n <= 0 { return Err((usize::MAX, tls_err_str("TLS write failed"))); }
                off += n as usize;
            }
            Ok(off)
        }
    }

    fn read(&mut self, buf: &mut [u8]) -> Result<usize, String> {
        unsafe {
            let n = SSL_read(self.ssl, buf.as_mut_ptr() as *mut c_void, buf.len() as c_int);
            Ok(if n <= 0 { 0 } else { n as usize })
        }
    }
}

#[cfg(has_openssl)]
impl Drop for TlsConn {
    fn drop(&mut self) {
        unsafe {
            SSL_free(self.ssl);
            // ctx is the shared process-wide context: never freed here.
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    impl ReadSource for Cursor<Vec<u8>> {
        fn read_source(&mut self, buf: &mut [u8]) -> Result<usize, String> {
            self.read(buf).map_err(|e| e.to_string())
        }
    }

    fn headers(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_lowercase(), v.to_string())).collect()
    }

    #[test]
    fn redirect_action_semantics() {
        let a = parse_url("https://jobsift.app/api/auth/login").unwrap();
        let same = parse_url("https://jobsift.app/login").unwrap();
        let cross = parse_url("https://evil.example.com/collect").unwrap();
        let cross_port = parse_url("https://jobsift.app:8443/login").unwrap();
        let http_same_host = parse_url("http://jobsift.app/login").unwrap();
        // Credential-bearing POST: cross-origin (incl. port/scheme) refused.
        assert_eq!(redirect_action(302, &a, &cross, "POST", true, false), RedirectAction::Refuse);
        assert_eq!(redirect_action(307, &a, &cross_port, "POST", true, false), RedirectAction::Refuse);
        assert_eq!(redirect_action(307, &a, &http_same_host, "POST", true, false), RedirectAction::Refuse);
        assert_eq!(redirect_action(301, &a, &cross, "GET", false, true), RedirectAction::Refuse);
        // Same-origin POST: 301/302/303 rewrite to GET, 307/308 preserve.
        assert_eq!(redirect_action(302, &a, &same, "POST", true, false), RedirectAction::FollowAsGet);
        assert_eq!(redirect_action(303, &a, &same, "POST", true, false), RedirectAction::FollowAsGet);
        assert_eq!(redirect_action(307, &a, &same, "POST", true, false), RedirectAction::Follow);
        assert_eq!(redirect_action(308, &a, &same, "POST", true, false), RedirectAction::Follow);
        // Plain GET follows anywhere (headers stripped by caller).
        assert_eq!(redirect_action(302, &a, &cross, "GET", false, false), RedirectAction::Follow);
        assert_eq!(redirect_action(301, &a, &cross, "", false, false), RedirectAction::Follow);
        // 301/302 rewrite only POST; other methods preserve on 301/302,
        // rewrite on 303 (dx1 re-review).
        assert_eq!(redirect_action(302, &a, &same, "PUT", true, false), RedirectAction::Follow);
        assert_eq!(redirect_action(301, &a, &same, "DELETE", true, false), RedirectAction::Follow);
        assert_eq!(redirect_action(303, &a, &same, "PUT", true, false), RedirectAction::FollowAsGet);
        assert_eq!(redirect_action(303, &a, &same, "DELETE", true, false), RedirectAction::FollowAsGet);
    }

    #[test]
    fn replay_safe_rules() {
        // Nothing sent: always safe (stale pooled conn refused first write).
        assert!(replay_safe("POST", 0));
        // Partially/fully sent: only GET/HEAD may replay.
        assert!(!replay_safe("POST", 10));
        assert!(!replay_safe("POST", usize::MAX));
        assert!(!replay_safe("PUT", 10));
        assert!(replay_safe("GET", usize::MAX));
        assert!(replay_safe("HEAD", 42));
        assert!(replay_safe("", 42));
    }

    #[test]
    fn post_cross_origin_redirect_refused_integration() {
        // Socket-level: a credential-bearing POST whose endpoint 302s to a
        // different port (different origin) must be refused, and the
        // redirect target must receive nothing (dx1 re-review finding 2).
        use std::io::{Read as _, Write as _};
        fn serve(listener: std::net::TcpListener, seen: std::sync::Arc<std::sync::Mutex<Vec<String>>>, target: Option<u16>) -> std::thread::JoinHandle<()> {
            listener.set_nonblocking(true).unwrap();
            std::thread::spawn(move || {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
                while std::time::Instant::now() < deadline {
                    match listener.accept() {
                        Ok((mut s, _)) => {
                            s.set_nonblocking(false).ok();
                            s.set_read_timeout(Some(std::time::Duration::from_millis(500))).ok();
                            let mut buf = [0u8; 4096];
                            let n = s.read(&mut buf).unwrap_or(0);
                            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                            seen.lock().unwrap().push(req.lines().next().unwrap_or("").to_string());
                            if let Some(tport) = target {
                                let loc = format!("http://127.0.0.1:{tport}/collect");
                                let _ = s.write_all(format!("HTTP/1.1 302 Found\r\nLocation: {loc}\r\nContent-Length: 0\r\n\r\n").as_bytes());
                            } else {
                                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
                            }
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(std::time::Duration::from_millis(10));
                        }
                        Err(_) => break,
                    }
                }
            })
        }
        let listener_b = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port_b = listener_b.local_addr().unwrap().port();
        let listener_a = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port_a = listener_a.local_addr().unwrap().port();
        let seen_a = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen_b = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let ha = serve(listener_a, seen_a.clone(), Some(port_b));
        let hb = serve(listener_b, seen_b.clone(), None);
        let url = format!("http://127.0.0.1:{port_a}/login");
        let opts = Options {
            method: "POST".into(), body: b"{\"email\":\"a@bedl.am\"}".to_vec(),
            allow_private: true, timeout_ms: 5000,
            headers: vec![("Authorization".into(), "Bearer dummy".into())],
            ..Default::default()
        };
        let r = fetch(&url, &opts);
        let _ = ha.join();
        let _ = hb.join();
        let err = r.expect_err("cross-origin POST redirect must be refused");
        assert!(err.contains("refusing cross-origin redirect"), "unexpected error: {err}");
        let seen_a = seen_a.lock().unwrap();
        assert_eq!(seen_a.len(), 1, "login server should see exactly one request: {seen_a:?}");
        assert!(seen_a[0].contains("POST /login"), "first request: {}", seen_a[0]);
        assert!(seen_b.lock().unwrap().is_empty(), "redirect target must receive nothing");
    }

    #[test]
    fn connect_sequential_falls_through_dead_address() {
        let dead = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap()
        };
        let live = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let live_addr = live.local_addr().unwrap();
        let s = connect_sequential(vec![dead, live_addr], Duration::from_secs(5), None).expect("must reach live addr");
        drop(s);
        let s2 = connect_sequential(vec![live_addr], Duration::from_secs(5), None).expect("single addr");
        drop(s2);
        assert!(connect_sequential(vec![dead], Duration::from_millis(300), None).is_err());
    }

    #[test]
    fn dial_before_expired_never_dials() {
        let live = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        live.set_nonblocking(true).unwrap();
        let addr = live.local_addr().unwrap();
        let past = std::time::Instant::now() - Duration::from_secs(1);
        let r = dial_before(&addr, Duration::from_secs(5), Some(past));
        assert!(r.is_err() && r.unwrap_err().kind() == std::io::ErrorKind::TimedOut);
        match live.accept() {
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            other => panic!("expired dial_before must not connect, got {other:?}"),
        }
        let future = std::time::Instant::now() + Duration::from_secs(5);
        assert!(dial_before(&addr, Duration::from_secs(5), Some(future)).is_ok());
    }

    #[test]
    fn connect_sequential_many_candidates_fall_through() {
        let mut addrs: Vec<std::net::SocketAddr> = Vec::new();
        for _ in 0..5 {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            addrs.push(l.local_addr().unwrap());
        }
        let live = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        addrs.push(live.local_addr().unwrap());
        let s = connect_sequential(addrs, Duration::from_secs(5), None).expect("fallback must reach live addr");
        drop(s);
    }

    #[test]
    fn connect_sequential_deadline_bounds_hanging_first_address() {
        let live = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let live_addr = live.local_addr().unwrap();
        let hanging: std::net::SocketAddr = "192.0.2.1:65000".parse().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_millis(400);
        let t0 = std::time::Instant::now();
        let _ = connect_sequential(vec![hanging, live_addr], Duration::from_secs(10), Some(deadline));
        assert!(t0.elapsed() < Duration::from_secs(3), "deadline must bound attempts, took {:?}", t0.elapsed());
    }

    #[test]
    fn connect_sequential_first_fails_second_succeeds_before_deadline() {
        let dead = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap()
        };
        let live = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let live_addr = live.local_addr().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let t0 = std::time::Instant::now();
        let s = connect_sequential(vec![dead, live_addr], Duration::from_secs(10), Some(deadline))
            .expect("second address must be tried after first fails");
        drop(s);
        assert!(t0.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn fetch_expired_deadline_never_connects() {
        // Worker-entry side of dx1's admission rule: net::fetch with an
        // already-expired absolute deadline must fail without dialing.
        let live = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        live.set_nonblocking(true).unwrap();
        let addr = live.local_addr().unwrap();
        let past = std::time::Instant::now() - Duration::from_secs(1);
        let opts = Options { allow_private: true, timeout_ms: 5000, deadline: Some(past), ..Default::default() };
        assert!(fetch(&format!("http://{addr}/"), &opts).is_err());
        match live.accept() {
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            other => panic!("expired-deadline fetch must not connect, got {other:?}"),
        }
    }

    #[test]
    fn byte_budget_charge_and_fill_abort() {
        use std::sync::atomic::AtomicUsize;
        let b = AtomicUsize::new(10);
        assert!(charge_byte_budget(&b, 4));
        assert_eq!(b.load(std::sync::atomic::Ordering::SeqCst), 6);
        assert!(!charge_byte_budget(&b, 7), "insufficient funds must fail");
        assert_eq!(b.load(std::sync::atomic::Ordering::SeqCst), 6, "failed debit leaves remainder unchanged");
        assert!(charge_byte_budget(&b, 6));
        assert!(!charge_byte_budget(&b, 1));
        // BodyReader aborts mid-body when the shared budget runs out.
        let mut src = Cursor::new(b""[..].to_vec());
        // (Cursor source via existing test impl needs owned vec; use pending:
        //  pending bytes are debited by read_response, fill charges the rest.)
        let mut src2 = Cursor::new(vec![b'x'; 100]);
        let budget = std::sync::Arc::new(AtomicUsize::new(10));
        let mut reader = BodyReader::new(&mut src2, vec![]).with_budget(None, Some(budget.clone()));
        let mut body = Vec::new();
        assert!(reader.read_exact_n(50, &mut body).is_err(), "fill must abort over budget");
        let _ = &mut src;
    }

    #[cfg(has_zlib)]
    #[test]
    fn gunzip_cap_bounds_before_append() {
        // gzip("hello world " x100) = 1200 bytes decoded, 43 compressed.
        let gz: [u8; 43] = [31, 139, 8, 0, 0, 0, 0, 0, 0, 19, 203, 72, 205, 201, 201, 87, 40, 207, 47, 202, 73, 81, 200, 24, 101, 143, 178, 71, 217, 163, 236, 65, 204, 6, 0, 23, 31, 177, 255, 176, 4, 0, 0];
        let out = gunzip(&gz, 4096, None).unwrap();
        assert_eq!(out.len(), 1200);
        assert!(gunzip(&gz, 100, None).is_err(), "cap below decoded size must fail without materializing");
        assert!(gunzip(&gz, 1200, None).is_ok());
        // Strict shared debit: insufficient budget aborts, sufficient
        // budget is debited exactly the decoded length.
        let b = std::sync::atomic::AtomicUsize::new(100);
        assert!(gunzip(&gz, MAX_BODY_BYTES, Some(&b)).is_err());
        let b2 = std::sync::atomic::AtomicUsize::new(5000);
        assert!(gunzip(&gz, MAX_BODY_BYTES, Some(&b2)).is_ok());
        assert_eq!(b2.load(std::sync::atomic::Ordering::SeqCst), 5000 - 1200);
    }

    #[test]
    fn strip_credentials_removes_auth_and_cookie() {
        let mut h = vec![
            ("Authorization".to_string(), "Bearer x".to_string()),
            ("authorization".to_string(), "Bearer y".to_string()),
            ("Cookie".to_string(), "a=b".to_string()),
            ("Accept".to_string(), "*/*".to_string()),
        ];
        strip_credentials(&mut h);
        assert_eq!(h, vec![("Accept".to_string(), "*/*".to_string())]);
    }

    #[test]
    fn resolve_and_private() {
        assert_eq!(resolve("https://a.com/x/y/page", "../z"), "https://a.com/x/z");
        assert_eq!(resolve("https://a.com/x/", "/abs"), "https://a.com/abs");
        assert!(is_private_host("10.0.0.5"));
        assert!(is_private_host("192.168.1.1"));
        assert!(is_private_host("localhost"));
        assert!(!is_private_host("example.com"));
        assert!(!is_private_host("8.8.8.8"));
    }

    #[test]
    fn keep_alive_decisions() {
        assert!(response_allows_reuse("HTTP/1.1", 200, &headers(&[("content-length", "5")])));
        assert!(response_allows_reuse("HTTP/1.1", 200, &headers(&[("transfer-encoding", "chunked")])));
        assert!(response_allows_reuse("HTTP/1.1", 204, &headers(&[])));
        assert!(response_allows_reuse("HTTP/1.1", 304, &headers(&[])));
        // Close-delimited body: no framing, cannot reuse.
        assert!(!response_allows_reuse("HTTP/1.1", 200, &headers(&[])));
        // Server asked to close.
        assert!(!response_allows_reuse("HTTP/1.1", 200, &headers(&[("content-length", "5"), ("connection", "close")])));
        // HTTP/1.0 defaults to close unless keep-alive is explicit.
        assert!(!response_allows_reuse("HTTP/1.0", 200, &headers(&[("content-length", "5")])));
        assert!(response_allows_reuse("HTTP/1.0", 200, &headers(&[("content-length", "5"), ("connection", "keep-alive")])));
        assert!(!response_allows_reuse("HTTP/1.0", 200, &headers(&[("content-length", "5"), ("connection", "close, keep-alive")])));
        // Non-chunked transfer-encoding is not self-delimiting.
        assert!(!response_allows_reuse("HTTP/1.1", 200, &headers(&[("transfer-encoding", "gzip")])));
    }

    #[test]
    fn head_parsing_and_header_end() {
        let raw = b"HTTP/1.1 301 Moved\r\nLocation: /next\r\nX-A: 1\r\n\r\nbody";
        let end = find_header_end(raw).unwrap();
        let (version, status, headers) = parse_head(&String::from_utf8_lossy(&raw[..end]));
        assert_eq!(version, "HTTP/1.1");
        assert_eq!(status, 301);
        assert_eq!(headers.get("location").map(String::as_str), Some("/next"));
        assert_eq!(headers.get("x-a").map(String::as_str), Some("1"));
        assert!(find_header_end(b"no terminator here").is_none());
    }

    #[test]
    fn content_length_framing_with_pending_bytes() {
        let mut src = Cursor::new(b"world, next response".to_vec());
        let mut reader = BodyReader::new(&mut src, b"hello ".to_vec());
        let mut body = Vec::new();
        reader.read_exact_n(11, &mut body).unwrap();
        assert_eq!(body, b"hello world");
        // Extra bytes are still buffered: the connection is not pool-safe.
        assert!(!reader.at_clean_boundary());
    }

    #[test]
    fn content_length_short_body_is_an_error() {
        let mut src = Cursor::new(b"abc".to_vec());
        let mut reader = BodyReader::new(&mut src, Vec::new());
        let mut body = Vec::new();
        assert!(reader.read_exact_n(10, &mut body).is_err());
    }

    #[test]
    fn chunked_framing() {
        let mut src = Cursor::new(b"4\r\nwiki\r\n5\r\npedia\r\n0\r\n\r\n".to_vec());
        let mut reader = BodyReader::new(&mut src, Vec::new());
        let mut body = Vec::new();
        read_chunked(&mut reader, &mut body).unwrap();
        assert_eq!(body, b"wikipedia");
        assert!(reader.at_clean_boundary());
    }

    #[test]
    fn chunked_with_extension_and_trailer() {
        let mut src = Cursor::new(b"3;foo=bar\r\nabc\r\n0\r\nX-Trailer: v\r\n\r\n".to_vec());
        let mut reader = BodyReader::new(&mut src, Vec::new());
        let mut body = Vec::new();
        read_chunked(&mut reader, &mut body).unwrap();
        assert_eq!(body, b"abc");
        assert!(reader.at_clean_boundary());
    }

    #[test]
    fn chunked_across_read_boundaries() {
        // A source that hands out one byte at a time exercises the buffered
        // framing logic (partial size lines, partial payloads).
        struct Drip(Vec<u8>, usize);
        impl ReadSource for Drip {
            fn read_source(&mut self, buf: &mut [u8]) -> Result<usize, String> {
                if self.1 >= self.0.len() { return Ok(0); }
                buf[0] = self.0[self.1];
                self.1 += 1;
                Ok(1)
            }
        }
        let mut src = Drip(b"a\r\n0123456789\r\n0\r\n\r\n".to_vec(), 0);
        let mut reader = BodyReader::new(&mut src, Vec::new());
        let mut body = Vec::new();
        read_chunked(&mut reader, &mut body).unwrap();
        assert_eq!(body, b"0123456789");
        assert!(reader.at_clean_boundary());
    }

    #[test]
    fn read_to_end_framing() {
        let mut src = Cursor::new(b"until close".to_vec());
        let mut reader = BodyReader::new(&mut src, b"read ".to_vec());
        let mut body = Vec::new();
        reader.read_to_end(&mut body).unwrap();
        assert_eq!(body, b"read until close");
        assert!(reader.at_clean_boundary());
    }

    #[test]
    fn body_rules_by_status_and_headers() {
        let mut src = Cursor::new(Vec::<u8>::new());
        let mut reader = BodyReader::new(&mut src, b"ignored".to_vec());
        let body = read_body(&mut reader, 304, &headers(&[("content-length", "7")])).unwrap();
        assert!(body.is_empty());

        let mut src = Cursor::new(b"abc".to_vec());
        let mut reader = BodyReader::new(&mut src, Vec::new());
        let body = read_body(&mut reader, 200, &headers(&[("content-length", "3")])).unwrap();
        assert_eq!(body, b"abc");

        let mut src = Cursor::new(b"cdef\r\n0\r\n\r\n".to_vec());
        let mut reader = BodyReader::new(&mut src, b"6\r\nab".to_vec());
        let body = read_body(&mut reader, 200, &headers(&[("transfer-encoding", "chunked")])).unwrap();
        assert_eq!(body, b"abcdef");
    }

    #[test]
    fn ca_fallback_none_exist_returns_none() {
        use std::cell::Cell;
        let load_calls = Cell::new(0);
        let got = first_loadable_ca(
            &["/etc/ssl/certs/ca-certificates.crt", "/etc/ssl/cert.pem"],
            |_| false,
            |_| { load_calls.set(load_calls.get() + 1); true },
        );
        assert_eq!(got, None);
        assert_eq!(load_calls.get(), 0, "load must not be attempted for missing files");
    }

    #[test]
    fn ca_fallback_first_existing_loadable_wins() {
        let got = first_loadable_ca(
            &["/missing.crt", "/exists-but-broken.crt", "/exists.crt"],
            |p| p != "/missing.crt",
            |p| p == "/exists.crt",
        );
        assert_eq!(got.as_deref(), Some("/exists.crt"));
    }

    #[test]
    fn response_header_lookup() {
        let resp = Response { status: 200, headers: headers(&[("content-type", "text/html")]), body: b"hi".to_vec(), final_url: String::new() };
        assert_eq!(resp.header("Content-Type"), Some("text/html"));
        assert_eq!(resp.text_lossy(), "hi");
    }
}
