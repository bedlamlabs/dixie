//! HTTP(S) client: std TCP + OpenSSL FFI for TLS, zlib FFI for gzip.
//! SSRF guard lives here: private/loopback/link-local destinations are
//! denied by default (JS page fetches and top-level URLs alike).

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

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub timeout_ms: u64,
    pub allow_private: bool,
    pub user_agent: String,
    pub headers: Vec<(String, String)>,
    pub block_patterns: Vec<String>,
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
    for _hop in 0..=10 {
        let parsed = parse_url(&current)?;
        if !opts.allow_private && is_private_host(&parsed.host) {
            return Err(format!("SSRF_BLOCKED: {} resolves to a private/loopback address (pass --allow-private to override)", parsed.host));
        }
        for pat in &opts.block_patterns {
            if glob_match(pat, &current) { return Err(format!("SSRF_BLOCKED: URL matches block pattern {pat}")); }
        }
        let resp = fetch_once(&parsed, opts)?;
        if matches!(resp.status, 301 | 302 | 303 | 307 | 308) {
            if let Some(loc) = resp.header("location") {
                current = resolve(&current, loc);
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
    let timeout = Duration::from_millis(if opts.timeout_ms == 0 { 15_000 } else { opts.timeout_ms });
    let mut req = format!("GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {}\r\nAccept: */*\r\nAccept-Encoding: gzip\r\nConnection: close\r\n", u.path_query, hostport(u), if opts.user_agent.is_empty() { "Dixie/1.0 (Rust; agent browser)" } else { &opts.user_agent });
    for (k, v) in &opts.headers { req.push_str(&format!("{k}: {v}\r\n")); }
    req.push_str("\r\n");

    let raw: Vec<u8> = if u.scheme == "https" {
        #[cfg(has_openssl)]
        { tls_fetch(u, req.as_bytes(), timeout)? }
        #[cfg(not(has_openssl))]
        { return Err("https unavailable: OpenSSL not found at build time".into()); }
    } else {
        let mut stream = TcpStream::connect((u.host.as_str(), u.port)).map_err(|e| format!("connect {}:{}: {e}", u.host, u.port))?;
        stream.set_read_timeout(Some(timeout)).ok();
        stream.set_write_timeout(Some(timeout)).ok();
        stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).map_err(|e| e.to_string())?;
        buf
    };
    parse_response(raw)
}

fn parse_response(raw: Vec<u8>) -> Result<Response, String> {
    let split = find_header_end(&raw).ok_or("malformed HTTP response (no header terminator)")?;
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut status = 0u16;
    let mut headers: HashMap<String, String> = HashMap::new();
    for (i, line) in head.lines().enumerate() {
        if i == 0 {
            status = line.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
        } else if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_lowercase(), v.trim().to_string());
        }
    }
    let mut body = raw[split + 4..].to_vec();
    // transfer-encoding wraps content-encoding: de-chunk first, then gunzip.
    if headers.get("transfer-encoding").map(|v| v.to_lowercase()).as_deref() == Some("chunked") {
        body = decode_chunked(&body);
    }
    if headers.get("content-encoding").map(|v| v.to_lowercase()).as_deref() == Some("gzip") {
        #[cfg(has_zlib)]
        { body = gunzip(&body)?; }
        #[cfg(not(has_zlib))]
        { return Err("gzip body but zlib not found at build time".into()); }
    }
    Ok(Response { status, headers, body, final_url: String::new() })
}

fn find_header_end(b: &[u8]) -> Option<usize> {
    b.windows(4).position(|w| w == b"\r\n\r\n")
}

fn decode_chunked(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let line_end = match b[i..].windows(2).position(|w| w == b"\r\n") { Some(p) => i + p, None => break };
        let size_owned = String::from_utf8_lossy(&b[i..line_end]).into_owned();
        let size_str = size_owned.trim().split(';').next().unwrap_or("");
        let size = usize::from_str_radix(size_str, 16).unwrap_or(0);
        i = line_end + 2;
        if size == 0 { break; }
        let take = size.min(b.len() - i);
        out.extend_from_slice(&b[i..i + take]);
        i += take + 2; // data + CRLF
    }
    out
}

#[cfg(has_zlib)]
fn gunzip(data: &[u8]) -> Result<Vec<u8>, String> {
    // zlib FFI inflate with gzip window bits (31 = 16 + 15)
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
    #[link(name = "z")]
    extern "C" {
        fn inflateInit2_(strm: *mut ZStream, window_bits: i32, version: *const std::ffi::c_char, stream_size: i32) -> i32;
        fn inflate(strm: *mut ZStream, flush: i32) -> i32;
        fn inflateEnd(strm: *mut ZStream) -> i32;
        fn zlibVersion() -> *const std::ffi::c_char;
    }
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
            out.extend_from_slice(&chunk[..produced]);
            if r == 1 { break; } // Z_STREAM_END
            if r != 0 { inflateEnd(&mut zs); return Err(format!("inflate failed: {r}")); }
            if produced == 0 { break; }
        }
        inflateEnd(&mut zs);
        Ok(out)
    }
}

#[cfg(has_openssl)]
fn tls_fetch(u: &Url, request: &[u8], timeout: Duration) -> Result<Vec<u8>, String> {
    use std::ffi::{c_char, c_int, c_long, c_void, CString};
    use std::os::unix::io::AsRawFd;
    #[link(name = "ssl")]
    #[link(name = "crypto")]
    extern "C" {
        fn TLS_client_method() -> *const c_void;
        fn SSL_CTX_new(method: *const c_void) -> *mut c_void;
        fn SSL_CTX_set_default_verify_paths(ctx: *mut c_void) -> c_int;
        fn SSL_CTX_set_verify(ctx: *mut c_void, mode: c_int, cb: *const c_void);
        fn SSL_new(ctx: *mut c_void) -> *mut c_void;
        fn SSL_set_fd(ssl: *mut c_void, fd: c_int) -> c_int;
        fn SSL_ctrl(ssl: *mut c_void, cmd: c_int, larg: c_long, par: *mut c_void) -> c_long;
        fn SSL_set1_host(ssl: *mut c_void, name: *const c_char) -> c_int;
        fn SSL_connect(ssl: *mut c_void) -> c_int;
        fn SSL_write(ssl: *mut c_void, buf: *const c_void, num: c_int) -> c_int;
        fn SSL_read(ssl: *mut c_void, buf: *mut c_void, num: c_int) -> c_int;
        fn SSL_get_verify_result(ssl: *mut c_void) -> c_long;
        fn SSL_shutdown(ssl: *mut c_void) -> c_int;
        fn SSL_free(ssl: *mut c_void);
        fn SSL_CTX_free(ctx: *mut c_void);
        fn ERR_error_string_n(e: usize, buf: *mut c_char, len: usize);
        fn ERR_get_error() -> usize;
    }
    unsafe {
        let err_str = |ctx_err: &str| -> String {
            let e = ERR_get_error();
            if e == 0 { return ctx_err.to_string(); }
            let mut buf = vec![0u8; 256];
            ERR_error_string_n(e, buf.as_mut_ptr() as *mut c_char, buf.len());
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            format!("{ctx_err}: {}", String::from_utf8_lossy(&buf[..end]))
        };
        let stream = TcpStream::connect((u.host.as_str(), u.port)).map_err(|e| format!("connect {}:{}: {e}", u.host, u.port))?;
        stream.set_read_timeout(Some(timeout)).ok();
        stream.set_write_timeout(Some(timeout)).ok();
        let ctx = SSL_CTX_new(TLS_client_method());
        if ctx.is_null() { return Err(err_str("SSL_CTX_new failed")); }
        SSL_CTX_set_default_verify_paths(ctx);
        SSL_CTX_set_verify(ctx, 0x01, std::ptr::null()); // SSL_VERIFY_PEER
        let ssl = SSL_new(ctx);
        if ssl.is_null() { SSL_CTX_free(ctx); return Err(err_str("SSL_new failed")); }
        let host_c = CString::new(u.host.trim_matches(|c| c == '[' || c == ']').as_bytes()).unwrap_or_else(|_| CString::new("").unwrap());
        SSL_ctrl(ssl, 55, 0, host_c.as_ptr() as *mut c_void); // SSL_CTRL_SET_TLSEXT_HOSTNAME
        SSL_set1_host(ssl, host_c.as_ptr());
        SSL_set_fd(ssl, stream.as_raw_fd());
        let r = SSL_connect(ssl);
        if r != 1 {
            let m = err_str("TLS handshake failed");
            SSL_free(ssl); SSL_CTX_free(ctx);
            return Err(m);
        }
        let verify = SSL_get_verify_result(ssl);
        if verify != 0 {
            SSL_free(ssl); SSL_CTX_free(ctx);
            return Err(format!("TLS certificate verification failed (code {verify})"));
        }
        let mut off = 0;
        while off < request.len() {
            let n = SSL_write(ssl, request[off..].as_ptr() as *const c_void, (request.len() - off) as c_int);
            if n <= 0 { let m = err_str("TLS write failed"); SSL_free(ssl); SSL_CTX_free(ctx); return Err(m); }
            off += n as usize;
        }
        let mut buf = Vec::new();
        let mut chunk = vec![0u8; 32 * 1024];
        loop {
            let n = SSL_read(ssl, chunk.as_mut_ptr() as *mut c_void, chunk.len() as c_int);
            if n <= 0 { break; }
            buf.extend_from_slice(&chunk[..n as usize]);
        }
        SSL_shutdown(ssl);
        SSL_free(ssl);
        SSL_CTX_free(ctx);
        Ok(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
