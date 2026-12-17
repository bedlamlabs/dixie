//! QuickJS bindings (vendored engine, static). We expose a deliberately
//! small but real DOM surface: document/element queries, textContent /
//! innerHTML, attributes, appendChild, addEventListener + click dispatch,
//! console capture, timers, synchronous-backed fetch() returning Promises,
//! localStorage, location/navigator. Anything not bound here throws a
//! normal JS TypeError and is recorded in the script error list.

#![allow(non_camel_case_types, dead_code)]

use crate::dom::{Doc, Kind};
use crate::net;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, c_int, c_void};
use std::time::{Duration, Instant};

// JSValue layout mirrors quickjs.h exactly, cfg for cfg: NaN-boxed u64
// where the C header defines JS_NAN_BOXING (32-bit targets, x86_64,
// Apple aarch64, riscv64), the 16-byte {u, tag} struct elsewhere
// (Linux aarch64: 48-bit user VA makes the 47-bit NaN-boxing pointer
// assumption false — PIE heap sits above 2^47). Getting this wrong is
// silent memory corruption across every FFI call, hence the ABI check
// exported from ffi_shim.c and asserted in check_jsvalue_abi().
#[cfg(any(target_pointer_width = "32", target_arch = "x86_64", target_arch = "riscv64", all(target_arch = "aarch64", target_vendor = "apple")))]
pub type JSValue = u64;
#[cfg(not(any(target_pointer_width = "32", target_arch = "x86_64", target_arch = "riscv64", all(target_arch = "aarch64", target_vendor = "apple"))))]
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct JSValue { u: u64, tag: i64 }
#[cfg(any(target_pointer_width = "32", target_arch = "x86_64", target_arch = "riscv64", all(target_arch = "aarch64", target_vendor = "apple")))]
const SHIFT: u32 = if cfg!(any(target_arch = "x86_64", target_arch = "riscv64", all(target_arch = "aarch64", target_vendor = "apple"))) { 47 } else { 32 };
#[cfg(any(target_pointer_width = "32", target_arch = "x86_64", target_arch = "riscv64", all(target_arch = "aarch64", target_vendor = "apple")))]
const fn mkval(tag: u64, val: u64) -> JSValue { (tag << SHIFT) | (val & 0xFFFF_FFFF) }
#[cfg(not(any(target_pointer_width = "32", target_arch = "x86_64", target_arch = "riscv64", all(target_arch = "aarch64", target_vendor = "apple"))))]
const fn mkval(tag: u64, val: u64) -> JSValue { JSValue { u: val & 0xFFFF_FFFF, tag: tag as i64 } }
pub const UNDEFINED: JSValue = mkval(3, 0);
const JS_EVAL_TYPE_GLOBAL: c_int = 0;
const JS_EVAL_TYPE_MODULE: c_int = 1 << 0; // quickjs.h: module code
const JS_EVAL_FLAG_COMPILE_ONLY: c_int = 1 << 5; // quickjs.h: return the compiled module/function object
const JS_PROP_C_W_E: c_int = 1 | 2 | 4;
const JS_PROP_CONFIGURABLE_ENUMERABLE: c_int = 1 | 4;

type JSRuntime = c_void;
type JSContext = c_void;
type JSCFunction = unsafe extern "C" fn(*mut JSContext, JSValue, c_int, *const JSValue) -> JSValue;
type JCSetterFunction = unsafe extern "C" fn(*mut JSContext, JSValue, JSValue) -> JSValue;
type JSClassFinalizer = unsafe extern "C" fn(*mut JSRuntime, JSValue);
type JSInterruptHandler = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;
type JSModuleDef = c_void;
type JSModuleNormalizeFunc = unsafe extern "C" fn(*mut JSContext, *const c_char, *const c_char, *mut c_void) -> *mut c_char;
type JSModuleLoaderFunc = unsafe extern "C" fn(*mut JSContext, *const c_char, *mut c_void) -> *mut JSModuleDef;

#[repr(C)]
struct JSClassDef {
    class_name: *const c_char,
    finalizer: Option<JSClassFinalizer>,
    gc_mark: Option<unsafe extern "C" fn(*mut JSRuntime, JSValue, *mut c_void)>,
    call: Option<unsafe extern "C" fn(*mut JSContext, JSValue, JSValue, c_int, *const JSValue, c_int) -> JSValue>,
    exotic: Option<*const c_void>,
}

#[link(name = "dixie_quickjs", kind = "static")]
extern "C" {
    fn JS_NewRuntime() -> *mut JSRuntime;
    fn JS_FreeRuntime(rt: *mut JSRuntime);
    fn JS_NewContext(rt: *mut JSRuntime) -> *mut JSContext;
    fn JS_FreeContext(ctx: *mut JSContext);
    fn JS_GetGlobalObject(ctx: *mut JSContext) -> JSValue;
    fn JS_Eval(ctx: *mut JSContext, input: *const c_char, input_len: usize, filename: *const c_char, eval_flags: c_int) -> JSValue;
    fn JS_GetException(ctx: *mut JSContext) -> JSValue;
    fn JS_IsError(ctx: *mut JSContext, val: JSValue) -> c_int;
    fn JS_ToCStringLen2(ctx: *mut JSContext, plen: *mut usize, val: JSValue, cesu8: c_int) -> *const c_char;
    fn JS_FreeCString(ctx: *mut JSContext, ptr: *const c_char);
    fn JS_NewStringLen(ctx: *mut JSContext, str1: *const c_char, len1: usize) -> JSValue;
    fn JS_NewObject(ctx: *mut JSContext) -> JSValue;
    fn JS_NewObjectClass(ctx: *mut JSContext, class_id: c_int) -> JSValue;
    fn JS_SetClassProto(ctx: *mut JSContext, class_id: u32, obj: JSValue);
    fn JS_SetPropertyStr(ctx: *mut JSContext, this_obj: JSValue, prop: *const c_char, val: JSValue) -> c_int;
    fn JS_GetPropertyStr(ctx: *mut JSContext, this_obj: JSValue, prop: *const c_char) -> JSValue;
    fn JS_SetPropertyUint32(ctx: *mut JSContext, this_obj: JSValue, idx: u32, val: JSValue) -> c_int;
    fn JS_NewCFunction2(ctx: *mut JSContext, func: JSCFunction, name: *const c_char, length: c_int, cproto: c_int, magic: c_int) -> JSValue;
    fn JS_Call(ctx: *mut JSContext, func_obj: JSValue, this_obj: JSValue, argc: c_int, argv: *const JSValue) -> JSValue;
    fn JS_NewClassID(pclass_id: *mut u32) -> u32;
    fn JS_NewClass(rt: *mut JSRuntime, class_id: u32, class_def: *const JSClassDef) -> c_int;
    fn JS_SetOpaque(obj: JSValue, opaque: *mut c_void);
    fn JS_GetOpaque(obj: JSValue, class_id: u32) -> *mut c_void;
    fn JS_DefinePropertyGetSet(ctx: *mut JSContext, obj: JSValue, atom: u32, getter: JSValue, setter: JSValue, flags: c_int) -> c_int;
    fn JS_NewAtom(ctx: *mut JSContext, str: *const c_char) -> u32;
    fn JS_SetInterruptHandler(rt: *mut JSRuntime, cb: Option<JSInterruptHandler>, opaque: *mut c_void);
    fn JS_ExecutePendingJob(rt: *mut JSRuntime, pctx: *mut *mut JSContext) -> c_int;
    fn JS_NewPromiseCapability(ctx: *mut JSContext, resolving_funcs: *mut JSValue) -> JSValue;
    fn JS_GetRuntime(ctx: *mut JSContext) -> *mut JSRuntime;
    fn JS_NewArray(ctx: *mut JSContext) -> JSValue;
    fn JS_NewArrayBufferCopy(ctx: *mut JSContext, buf: *const u8, len: usize) -> JSValue;
    fn JS_SetModuleLoaderFunc(rt: *mut JSRuntime, module_normalize: Option<JSModuleNormalizeFunc>, module_loader: Option<JSModuleLoaderFunc>, opaque: *mut c_void);
    fn JS_ThrowReferenceError(ctx: *mut JSContext, fmt: *const c_char, ...) -> JSValue;
    fn js_malloc(ctx: *mut JSContext, size: usize) -> *mut c_void;
    fn js_free(ctx: *mut JSContext, ptr: *mut c_void);
}

pub const NULL: JSValue = mkval(2, 0);
fn new_int(v: i32) -> JSValue { mkval(0, v as u32 as u64) }
fn new_bool(b: bool) -> JSValue { mkval(1, if b { 1 } else { 0 }) }
fn new_null() -> JSValue { NULL }
fn is_undefined(v: JSValue) -> bool { tag_of(v) == 3 }
fn is_null(v: JSValue) -> bool { tag_of(v) == 2 }
#[cfg(any(target_pointer_width = "32", target_arch = "x86_64", target_arch = "riscv64", all(target_arch = "aarch64", target_vendor = "apple")))]
fn tag_of(v: JSValue) -> i64 { (v as i64) >> SHIFT }
#[cfg(not(any(target_pointer_width = "32", target_arch = "x86_64", target_arch = "riscv64", all(target_arch = "aarch64", target_vendor = "apple"))))]
fn tag_of(v: JSValue) -> i64 { v.tag }
#[cfg(any(target_pointer_width = "32", target_arch = "x86_64", target_arch = "riscv64", all(target_arch = "aarch64", target_vendor = "apple")))]
fn value_payload(v: JSValue) -> u64 { v & 0xFFFF_FFFF }
#[cfg(not(any(target_pointer_width = "32", target_arch = "x86_64", target_arch = "riscv64", all(target_arch = "aarch64", target_vendor = "apple"))))]
fn value_payload(v: JSValue) -> u64 { v.u & 0xFFFF_FFFF }
#[cfg(any(target_pointer_width = "32", target_arch = "x86_64", target_arch = "riscv64", all(target_arch = "aarch64", target_vendor = "apple")))]
fn value_as_module_ptr(v: JSValue) -> *mut JSModuleDef { (v & ((1u64 << SHIFT) - 1)) as *mut JSModuleDef }
#[cfg(not(any(target_pointer_width = "32", target_arch = "x86_64", target_arch = "riscv64", all(target_arch = "aarch64", target_vendor = "apple"))))]
fn value_as_module_ptr(v: JSValue) -> *mut JSModuleDef { v.u as *mut JSModuleDef }

// Real JS_DupValue/JS_FreeValue semantics via the C shim (they are
// header inlines upstream and __JS_FreeValue is not exported).
extern "C" {
    fn dixie_js_dup(ctx: *mut JSContext, v: JSValue) -> JSValue;
    fn dixie_js_free(ctx: *mut JSContext, v: JSValue);
    static dixie_jsvalue_size: usize;
    fn dixie_js_undefined() -> JSValue;
    fn dixie_js_mkint(v: c_int) -> JSValue;
}

/// Verify Rust's JSValue layout agrees with the C side on size AND
/// encoding (a size-only check misses shift/tag mismatches). Cheap
/// enough to assert at every runtime creation in debug builds.
#[cfg(any(target_pointer_width = "32", target_arch = "x86_64", target_arch = "riscv64", all(target_arch = "aarch64", target_vendor = "apple")))]
fn abi_values_match(a: JSValue, b: JSValue) -> bool { a == b }
/// Struct path: C's JS_MKVAL writes only the int32 half of the union —
/// the upper 4 bytes are unspecified (usually zero, not guaranteed), so
/// derived full-width equality would be a flake here (and check_jsvalue_abi
/// runs in execute() via debug_assert). Compare tag + low 32 bits.
#[cfg(not(any(target_pointer_width = "32", target_arch = "x86_64", target_arch = "riscv64", all(target_arch = "aarch64", target_vendor = "apple"))))]
fn abi_values_match(a: JSValue, b: JSValue) -> bool {
    tag_of(a) == tag_of(b) && value_payload(a) == value_payload(b)
}

fn check_jsvalue_abi() -> bool {
    unsafe {
        std::mem::size_of::<JSValue>() == dixie_jsvalue_size
            && abi_values_match(dixie_js_undefined(), UNDEFINED)
            && abi_values_match(dixie_js_mkint(-7), new_int(-7))
    }
}
fn JS_DupValue(ctx: *mut JSContext, v: JSValue) -> JSValue { unsafe { dixie_js_dup(ctx, v) } }
fn JS_FreeValue(ctx: *mut JSContext, v: JSValue) { unsafe { dixie_js_free(ctx, v) } }

fn to_string(ctx: *mut JSContext, v: JSValue) -> String {
    unsafe {
        let mut len: usize = 0;
        let p = JS_ToCStringLen2(ctx, &mut len, v, 0);
        if p.is_null() { return String::new(); }
        let s = std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned();
        JS_FreeCString(ctx, p);
        s
    }
}

fn new_string(ctx: *mut JSContext, s: &str) -> JSValue {
    unsafe { JS_NewStringLen(ctx, s.as_ptr() as *const c_char, s.len()) }
}

// ---------- Dynamically injected scripts ----------
//
// Scripts inserted by page JS (appendChild into a connected tree, or an
// innerHTML set) execute the way main.rs's collection step would have:
// inline code evaluates directly; src is fetched via crate::net (SSRF checks
// and allow_private apply; the timeout comes from the page's remaining
// deadline budget) and the body is evaluated; type="module" goes through the
// module path (label = resolved src URL for external modules so they dedupe
// with imports, module:<doc url>#injected<N> for inline ones). Executed
// scripts are marked data-dixie-executed="1" so no round re-runs them, and
// scripts present before JS started (pre_scripts) never re-run at all.
// Rust-internal DOM writes (set_text, parser, collection) trigger nothing.
//
// The sweep is reentrancy-guarded: mutations made from inside an executing
// injected script don't recurse; the round loop rescans instead, so scripts
// injected by injected scripts also run, capped at 20 rounds — an exceeding
// loop records an error entry instead of spinning forever.

fn script_type_allowed(typ: &str) -> bool {
    // same filter rules as main.rs's collection step: only executable JS types
    let t = typ.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    t.is_empty() || t == "module" || matches!(t.as_str(),
        "text/javascript" | "application/javascript" | "text/ecmascript" |
        "application/ecmascript" | "application/x-javascript" |
        "text/jscript" | "text/livescript")
}

fn chain_connected(doc: &Doc, from: usize) -> bool {
    let mut cur = Some(from);
    while let Some(a) = cur {
        if a == doc.root { return true; }
        cur = doc.nodes[a].parent;
    }
    false
}

// Live = connected, excluding engine artifacts sitting directly under the
// Document node: document.createElement parents new elements to the doc root
// until the page actually inserts them, and uninserted scripts must not run.
fn script_is_live(doc: &Doc, id: usize) -> bool {
    match doc.nodes[id].parent {
        Some(p) if p != doc.root => chain_connected(doc, p),
        _ => false,
    }
}

fn subtree_has_script(doc: &Doc, id: usize) -> bool {
    doc.walk(id).iter().any(|&n| doc.nodes[n].kind == Kind::Element && doc.nodes[n].tag == "script")
}

unsafe fn execute_injected_script(ctx: *mut JSContext, id: usize) {
    // mark first: reentrant innerHTML writes during eval must not re-run this node
    let (code, src, typ) = with_state(|st| {
        let doc = st.doc_mut();
        doc.nodes[id].set_attr("data-dixie-executed", "1");
        let src = doc.nodes[id].attr("src").map(|s| s.to_string());
        let typ = doc.nodes[id].attr("type").unwrap_or("").to_lowercase();
        let code = doc.raw_text(id);
        (code, src, typ)
    });
    let has_src = src.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false);
    let code = if has_src {
        let (base, allow_private, remaining_ms, page_deadline, budget) = with_state(|st| {
            (st.base_url.clone(), st.allow_private, st.deadline.saturating_duration_since(Instant::now()).as_millis() as u64, Some(st.deadline), Some(st.fetch_budget.clone()))
        });
        let full = net::resolve(&base, src.as_deref().unwrap_or(""));
        let mut opts = net::Options { timeout_ms: remaining_ms.clamp(1, 15_000), allow_private, deadline: page_deadline, byte_budget: budget, ..Default::default() };
        opts.headers = scoped_auth_headers(&full, &auth_from_state());
        match net::fetch(&full, &opts) {
            Ok(resp) => resp.text_lossy(),
            Err(e) => {
                with_state(|st| {
                    st.inj_failed += 1;
                    st.errors.push(format!("injected script fetch {}: {e}", src.as_deref().unwrap_or("")));
                });
                return;
            }
        }
    } else {
        code
    };
    // mirrors main.rs's empty-inline skip
    if code.trim().is_empty() { return; }
    let is_module = typ == "module";
    let label = if is_module {
        if has_src {
            // real URL: dedupes with imports of the same module
            with_state(|st| net::resolve(&st.base_url.clone(), src.as_deref().unwrap_or("")))
        } else {
            with_state(|st| {
                st.inj_label += 1;
                format!("module:{}#injected{}", st.base_url.clone(), st.inj_label)
            })
        }
    } else {
        match src.as_deref() {
            Some(s) if !s.trim().is_empty() => s.to_string(),
            _ => "<injected>".to_string(),
        }
    };
    let r = if is_module { eval_module(ctx, &code, &label) } else { eval_code(ctx, &code) };
    if is_error(ctx, r) {
        let e = exception_string(ctx);
        with_state(|st| {
            st.inj_failed += 1;
            st.errors.push(format!("{label}: {e}"));
        });
    } else {
        with_state(|st| st.inj_executed += 1);
    }
    JS_FreeValue(ctx, r);
    let rt = JS_GetRuntime(ctx);
    drain_jobs_bounded(ctx, rt);
}

// Run any sweep a JS mutation requested. Called at shallow stack points
// (after each script/action/timer), never from inside a C callback chain:
// the sweep evaluates page JS, and evaluating it nested inside a live
// listener/dispatch frame is what exhausts the C stack on deep-recursing
// real-world bundles (observed with googletagmanager gtag builds).
unsafe fn flush_pending_sweep(ctx: *mut JSContext) {
    loop {
        if !with_state(|st| std::mem::take(&mut st.pending_sweep)) { break; }
        sweep_injected_scripts(ctx);
    }
}

// Scan the whole document (document order) for unexecuted live scripts that
// JS inserted, and run them. Cheap pre-filtering happens at the mutation
// hooks; only insertions that actually carried a script set the flag.
unsafe fn sweep_injected_scripts(ctx: *mut JSContext) {
    if with_state(|st| st.in_sweep) { return; }
    with_state(|st| st.in_sweep = true);
    let mut round = 0u32;
    loop {
        if with_state(|st| Instant::now() > st.deadline) { break; }
        let cands: Vec<usize> = with_state(|st| {
            let doc = st.doc();
            doc.query_all("script", doc.root).into_iter().filter(|&id| {
                !st.pre_scripts.contains(&id)
                    && doc.nodes[id].attr("data-dixie-executed").is_none()
                    && script_is_live(doc, id)
                    && script_type_allowed(&doc.nodes[id].attr("type").unwrap_or("").to_lowercase())
            }).collect()
        });
        if cands.is_empty() { break; }
        round += 1;
        if round > 20 {
            with_state(|st| st.errors.push(format!("injected script loop exceeded 20 rounds; {} script(s) left unexecuted", cands.len())));
            break;
        }
        for id in cands { execute_injected_script(ctx, id); }
    }
    with_state(|st| st.in_sweep = false);
}

fn eval_code(ctx: *mut JSContext, code: &str) -> JSValue {
    unsafe {
        let name = std::ffi::CString::new("<dixie>").unwrap();
        // QuickJS's tokenizer reads one byte past buf_end in some paths;
        // pass a NUL-terminated copy so the sentinel is a real NUL.
        let buf = std::ffi::CString::new(code).unwrap_or_else(|_| std::ffi::CString::new("").unwrap());
        let len = buf.as_bytes().len();
        JS_Eval(ctx, buf.as_ptr(), len, name.as_ptr(), JS_EVAL_TYPE_GLOBAL)
    }
}

// ---------- ES modules (type=module) ----------
//
// Entry scripts labeled "module:<url>" evaluate with JS_EVAL_TYPE_MODULE
// (the remainder of the label is the module's own URL: filename and import
// base). Imports resolve through a QuickJS module loader pair registered
// only when a module script is present, before any evaluation:
//   - module_normalize joins the specifier against the importing module's
//     URL (net::resolve). Bare specifiers ("react") have no registry/CDN
//     mapping in this engine and fail cleanly as module-not-found.
//   - module_loader fetches the normalized URL via crate::net (SSRF checks
//     and allow_private apply; the timeout comes from the page's remaining
//     deadline budget) and compiles it as a module. Fetch/compile failures
//     throw a JS ReferenceError so the importing module fails cleanly and
//     gets recorded, not a crash.
// QuickJS dedupes loaded modules by normalized name, so each URL is fetched
// at most once per page.
//
// Not handled yet: bare package specifiers (no registry), import attributes
// (with { type: "json" } — everything compiles as JS), data:/blob: URLs
// (handed to net::fetch and fail cleanly), import.meta is an empty object
// (no url/env fields), top-level await (this QuickJS predates TLA), and
// dynamic import() inside classic scripts when no module entry is present
// (loader unregistered → clean "could not load module" error).

/// A bare module specifier names a package, not a URL or a path relative to
/// the importer ("react", "lodash/merge"). Anything with ./ ../ / // or a
/// scheme prefix (":") is resolvable.
pub fn is_bare_specifier(s: &str) -> bool {
    let s = s.trim();
    !s.is_empty() && !s.starts_with("./") && !s.starts_with("../") && !s.starts_with('/') && !s.contains(':')
}

/// Resolve an import specifier against the referring module's URL.
/// Err(msg) for bare specifiers (module-not-found).
pub fn resolve_module_specifier(base: &str, specifier: &str) -> Result<String, String> {
    let spec = specifier.trim();
    if is_bare_specifier(spec) {
        return Err(format!("bare module specifier '{spec}' is not supported (no package registry in this engine; import by URL)"));
    }
    Ok(net::resolve(base, spec))
}

unsafe fn cstr_to_string(p: *const c_char) -> String {
    if p.is_null() { return String::new(); }
    std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned()
}

unsafe fn throw_reference_error(ctx: *mut JSContext, msg: &str) -> JSValue {
    let cmsg = std::ffi::CString::new(msg.replace('\0', " "))
        .unwrap_or_else(|_| std::ffi::CString::new("module error").unwrap());
    JS_ThrowReferenceError(ctx, b"%s\0".as_ptr() as *const c_char, cmsg.as_ptr())
}

// Returns the module specifier (js_malloc'd; QuickJS frees it with js_free).
unsafe extern "C" fn module_normalize(ctx: *mut JSContext, module_base_name: *const c_char, module_name: *const c_char, _opaque: *mut c_void) -> *mut c_char {
    let base = cstr_to_string(module_base_name);
    let spec = cstr_to_string(module_name);
    match resolve_module_specifier(&base, &spec) {
        Ok(full) => {
            let bytes = full.as_bytes();
            let p = js_malloc(ctx, bytes.len() + 1) as *mut u8;
            if p.is_null() {
                throw_reference_error(ctx, "out of memory in module normalize");
                return std::ptr::null_mut();
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            *p.add(bytes.len()) = 0;
            p as *mut c_char
        }
        Err(msg) => {
            throw_reference_error(ctx, &msg);
            std::ptr::null_mut()
        }
    }
}

/// Module code prefetched in parallel by main.rs before eval (parent
/// integration of d1's milestone-3 brief). The loader consults this
/// cache before any network fetch; entries are consumed on use and the
/// cache is cleared at execute() teardown.
thread_local! {
    static MODULE_CACHE: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

pub fn prime_module_cache(entries: Vec<(String, String)>) {
    MODULE_CACHE.with(|c| {
        let mut m = c.borrow_mut();
        for (k, v) in entries { m.insert(k, v); }
    });
}

fn module_cache_take(name: &str) -> Option<String> {
    MODULE_CACHE.try_with(|c| c.borrow_mut().remove(name)).ok().flatten()
}

unsafe extern "C" fn module_loader(ctx: *mut JSContext, module_name: *const c_char, _opaque: *mut c_void) -> *mut JSModuleDef {
    let name = cstr_to_string(module_name);
    // Prefetch cache first: main.rs fetched this dependency in parallel
    // before eval, so serial eval-time network fetches are avoided.
    let cached = module_cache_take(&name);
    let body = match cached {
        Some(b) => b,
        None => {
            // page fetch options: remaining deadline budget; SSRF policy from PageState
            let (allow_private, remaining_ms, page_deadline, budget) = STATE.try_with(|s| {
                let b = s.borrow();
                b.as_ref().map(|st| (st.allow_private, st.deadline.saturating_duration_since(Instant::now()).as_millis() as u64, Some(st.deadline), Some(st.fetch_budget.clone()))).unwrap_or((false, 0, None, None))
            }).unwrap_or((false, 0, None, None));
            let mut opts = net::Options { timeout_ms: remaining_ms.clamp(1, 15_000), allow_private, deadline: page_deadline, byte_budget: budget, ..Default::default() };
            opts.headers = scoped_auth_headers(&name, &auth_from_state());
            let t_fetch = Instant::now();
            let resp = match net::fetch(&name, &opts) {
                Ok(r) => r,
                Err(e) => {
                    throw_reference_error(ctx, &format!("could not load module '{name}': {e}"));
                    return std::ptr::null_mut();
                }
            };
            with_state(|st| st.loader_ms += t_fetch.elapsed().as_millis() as u64);
            if !(200..300).contains(&resp.status) {
                throw_reference_error(ctx, &format!("could not load module '{name}': HTTP {}", resp.status));
                return std::ptr::null_mut();
            }
            resp.text_lossy()
        }
    };
    let cname = match std::ffi::CString::new(name.clone()) {
        Ok(c) => c,
        Err(_) => { throw_reference_error(ctx, &format!("module URL contains NUL: '{name}'")); return std::ptr::null_mut(); }
    };
    // QuickJS's tokenizer reads one byte past buf_end in some paths; pass a
    // NUL-terminated copy so the sentinel is a real NUL (same as eval_code).
    let buf = match std::ffi::CString::new(body) {
        Ok(b) => b,
        Err(_) => { throw_reference_error(ctx, &format!("module '{name}' body contains NUL byte")); return std::ptr::null_mut(); }
    };
    let len = buf.as_bytes().len();
    let val = JS_Eval(ctx, buf.as_ptr(), len, cname.as_ptr(), JS_EVAL_TYPE_MODULE | JS_EVAL_FLAG_COMPILE_ONLY);
    if is_error(ctx, val) {
        // compile/parse exception propagates to the importing module
        return std::ptr::null_mut();
    }
    // JS_Eval(COMPILE_ONLY|MODULE) returns the module object; its payload is
    // the JSModuleDef*. The module stays referenced by ctx->loaded_modules,
    // so free only the wrapper value (same contract as quickjs-libc's
    // js_module_loader).
    let m = value_as_module_ptr(val);
    JS_FreeValue(ctx, val);
    m
}

fn eval_module(ctx: *mut JSContext, code: &str, url: &str) -> JSValue {
    unsafe {
        let name = std::ffi::CString::new(url).unwrap_or_else(|_| std::ffi::CString::new("<module>").unwrap());
        // Same NUL-sentinel contract as eval_code.
        let buf = std::ffi::CString::new(code).unwrap_or_else(|_| std::ffi::CString::new("").unwrap());
        let len = buf.as_bytes().len();
        // Without COMPILE_ONLY, QuickJS links the module (calling the loader
        // for imports) and evaluates it synchronously.
        JS_Eval(ctx, buf.as_ptr(), len, name.as_ptr(), JS_EVAL_TYPE_MODULE)
    }
}

fn exception_string(ctx: *mut JSContext) -> String {
    unsafe {
        let e = JS_GetException(ctx);
        let s = to_string(ctx, e);
        // DIXIE_DEBUG_STACK=1 appends the JS stack to recorded errors (the
        // default message shape stays unchanged for Maxwell/Scout consumers).
        let extra = if std::env::var_os("DIXIE_DEBUG_STACK").is_some() {
            let n = std::ffi::CString::new("stack").unwrap();
            let st = JS_GetPropertyStr(ctx, e, n.as_ptr());
            let r = if is_undefined(st) || is_null(st) { String::new() } else { format!("\n{}", to_string(ctx, st)) };
            JS_FreeValue(ctx, st);
            r
        } else { String::new() };
        JS_FreeValue(ctx, e);
        format!("{s}{extra}")
    }
}

fn is_error(ctx: *mut JSContext, v: JSValue) -> bool {
    unsafe { JS_IsError(ctx, v) != 0 || tag_of(v) == 6 }
}

pub struct PageState {
    doc: *mut Doc,
    base_url: String,
    console: Vec<String>,
    errors: Vec<String>,
    listeners: HashMap<usize, Vec<JSValue>>,
    // Per-node JS wrapper objects for style/dataset (cached so writes survive
    // across property reads on the same element).
    styles: HashMap<usize, JSValue>,
    datasets: HashMap<usize, JSValue>,
    // Stable wrapper identity per DOM node: el.parentNode === document.body
    // and using elements as Map/WeakMap keys require the same wrapper object.
    elements: HashMap<usize, JSValue>,
    timers: Vec<(std::time::Instant, JSValue, Vec<JSValue>)>,
    store: HashMap<String, String>,
    auth: Vec<(String, String)>,
    loader_ms: u64,
    nav: Option<String>,
    deadline: Instant,
    allow_private: bool,
    element_class: u32,
    // scripts present before JS started: main.rs's collection step already owns
    // their execution, so the injection sweep must never re-run them
    pre_scripts: HashSet<usize>,
    in_sweep: bool,
    inj_executed: usize,
    inj_failed: usize,
    inj_label: usize,
    // document/window-level event listeners, stored by type like element
    // listeners (dup'd refs, freed at teardown)
    doc_listeners: HashMap<String, Vec<JSValue>>,
    win_listeners: HashMap<String, Vec<JSValue>>,
    // the JS `document` object (dup'd ref) so document-level dispatch can
    // call listeners with this = document
    doc_obj: JSValue,
    // a JS mutation inserted script(s); the sweep is deferred to the next
    // flush point so it never evaluates JS from deep inside a C callback
    // chain (listener call -> appendChild -> ... ), which exhausts the
    // C stack when injected scripts recurse (real-world gtag builds do).
    pending_sweep: bool,
    // Concurrent fetch() jobs (dx2 V4 item 1): id -> (resolve, reject).
    fetch_jobs: std::collections::HashMap<usize, (JSValue, JSValue)>,
    fetch_queue: std::collections::VecDeque<QueuedFetch>,
    fetch_tx: Option<std::sync::mpsc::Sender<(usize, String)>>,
    fetch_rx: Option<std::sync::mpsc::Receiver<(usize, String)>>,
    fetch_next_id: usize,
    fetch_budget: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    fetch_wait_ms: u64,
    // Terminal admission closure (dx1): set at settle-all entry; async
    // admission and queued dispatch check it before launching workers.
    fetch_closed: bool,
    fetch_alive: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

struct QueuedFetch {
    url: String,
    opts: net::Options,
    resolve: JSValue,
    reject: JSValue,
}

const MAX_CONCURRENT_FETCH: usize = 6;
/// Hard cap on pending page fetches (active + queued); beyond it new
/// fetch() calls settle immediately with an error (dx1/dx2 bound).
const MAX_PENDING_FETCH: usize = 256;

thread_local! {
    /// Test-only spawn-failure injection for start_fetch_job.
    static FAIL_FETCH_SPAWNER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// URL safe for diagnostic logs: strip userinfo, query, and fragment.
fn loggable_url(u: &str) -> String {
    let mut out = u.to_string();
    if let Some(i) = out.find('#') { out.truncate(i); }
    if let Some(i) = out.find('?') { out.truncate(i); }
    if let Some(scheme_end) = out.find("://") {
        let rest = &out[scheme_end + 3..];
        if let Some(at) = rest.find('@') {
            let before = out[..scheme_end + 3].to_string();
            out = format!("{}{}", before, &rest[at + 1..]);
        }
    }
    out
}

impl PageState {
    fn doc(&self) -> &Doc { unsafe { &*self.doc } }
    fn doc_mut(&mut self) -> &mut Doc { unsafe { &mut *self.doc } }
}

thread_local! {
    static STATE: RefCell<Option<Box<PageState>>> = const { RefCell::new(None) };
}

fn with_state<R>(f: impl FnOnce(&mut PageState) -> R) -> R {
    STATE.with(|s| {
        let mut b = s.borrow_mut();
        let st = b.as_mut().expect("JS state not installed");
        f(st)
    })
}

unsafe extern "C" fn elem_finalizer(_rt: *mut JSRuntime, val: JSValue) {
    // Never touch STATE here: finalizers run from inside JS_FreeValue, which
    // can be called from within a with_state closure (e.g. removeEventListener
    // freeing a stored listener); a RefCell borrow there would panic across
    // the C boundary. The class id is a static set once per execute() before
    // any wrapper exists, so read it directly.
    let cid = ELEMENT_CLASS_ID;
    if cid != 0 {
        let opaque = JS_GetOpaque(val, cid);
        if !opaque.is_null() { drop(Box::from_raw(opaque as *mut usize)); }
    }
}

unsafe extern "C" fn interrupt(_rt: *mut c_void, _opaque: *mut c_void) -> c_int {
    let over = STATE.try_with(|s| {
        let b = s.borrow();
        b.as_ref().map(|st| Instant::now() > st.deadline).unwrap_or(false)
    }).unwrap_or(false);
    if over { 1 } else { 0 }
}

unsafe fn node_opaque(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> Option<usize> {
    // The document object is a plain JS object (not a node-class wrapper);
    // resolve it to the arena root so DOM methods/getters work when invoked
    // on `document` (e.g. document.removeChild, b.parentNode === document).
    let is_doc = STATE.try_with(|s| s.borrow().as_ref().map(|st| st.doc_obj == this).unwrap_or(false)).unwrap_or(false);
    if is_doc {
        return STATE.try_with(|s| s.borrow().as_ref().map(|st| st.doc().root)).ok().flatten();
    }
    let cid = STATE.with(|s| s.borrow().as_ref().map(|st| st.element_class))?;
    let p = JS_GetOpaque(this, cid);
    if p.is_null() { return None; }
    let _ = ctx;
    Some(*(p as *const usize))
}

fn define_getset(ctx: *mut JSContext, obj: JSValue, name: &str, getter: JSCFunction, setter: Option<JCSetterFunction>) {
    unsafe {
        let cname = std::ffi::CString::new(name).unwrap();
        let atom = JS_NewAtom(ctx, cname.as_ptr());
        let g = JS_NewCFunction2(ctx, getter, cname.as_ptr(), 0, 9, 0); // JS_CFUNC_getter
        let s = match setter {
            Some(f) => JS_NewCFunction2(ctx, unsafe { std::mem::transmute::<JCSetterFunction, JSCFunction>(f) }, cname.as_ptr(), 1, 10, 0), // JS_CFUNC_setter
            None => UNDEFINED,
        };
        JS_DefinePropertyGetSet(ctx, obj, atom, g, s, JS_PROP_CONFIGURABLE_ENUMERABLE);
        // JS_DefinePropertyGetSet consumes getter/setter internally — do not free again.
    }
}

unsafe extern "C" fn get_tag_name(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    match node_opaque(ctx, this, 0, std::ptr::null()) {
        Some(id) => {
            let t = with_state(|st| st.doc().nodes[id].tag.to_uppercase());
            new_string(ctx, &t)
        }
        None => UNDEFINED,
    }
}
unsafe extern "C" fn get_text_content(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    match node_opaque(ctx, this, 0, std::ptr::null()) {
        Some(id) => { let t = with_state(|st| st.doc().text_content(id)); new_string(ctx, &t) }
        None => UNDEFINED,
    }
}
unsafe extern "C" fn set_text_content(ctx: *mut JSContext, this: JSValue, val: JSValue) -> JSValue {
    if let Some(id) = node_opaque(ctx, this, 0, std::ptr::null()) {
        let t = to_string(ctx, val);
        with_state(|st| st.doc_mut().set_text(id, &t));
    }
    UNDEFINED
}
unsafe extern "C" fn get_inner_html(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    match node_opaque(ctx, this, 0, std::ptr::null()) {
        Some(id) => {
            let kids: Vec<usize> = with_state(|st| st.doc().nodes[id].children.clone());
            let s = with_state(|st| kids.iter().map(|&c| st.doc().serialize(c)).collect::<String>());
            new_string(ctx, &s)
        }
        None => UNDEFINED,
    }
}
unsafe extern "C" fn set_inner_html(ctx: *mut JSContext, this: JSValue, val: JSValue) -> JSValue {
    if let Some(id) = node_opaque(ctx, this, 0, std::ptr::null()) {
        let t = to_string(ctx, val);
        with_state(|st| {
            let doc = &mut *st.doc;
            let old: Vec<usize> = doc.nodes[id].children.clone();
            for c in old { doc.detach(c); }
            let frag = crate::dom::parse_html(&t);
            // move frag top-level children (skip html/body wrappers' children flatten one level if present)
            let mut to_move: Vec<usize> = Vec::new();
            fn collect(frag: &Doc, id: usize, out: &mut Vec<usize>) {
                let n = &frag.nodes[id];
                if n.kind == Kind::Element && (n.tag == "html" || n.tag == "body") {
                    for c in n.children.clone() { collect(frag, c, out); }
                } else if id != frag.root {
                    out.push(id);
                } else {
                    for c in n.children.clone() { collect(frag, c, out); }
                }
            }
            collect(&frag, frag.root, &mut to_move);
            // clone subtrees into doc via serialization reparse per node is simplest & safe:
            for nid in to_move {
                let html = frag.serialize(nid);
                let sub = crate::dom::parse_html(&html);
                let mut roots: Vec<usize> = Vec::new();
                fn roots_of(frag: &Doc, id: usize, out: &mut Vec<usize>) {
                    let n = &frag.nodes[id];
                    if n.kind == Kind::Element && (n.tag == "html" || n.tag == "body") { for c in n.children.clone() { roots_of(frag, c, out); } }
                    else if id != frag.root { out.push(id); }
                    else { for c in n.children.clone() { roots_of(frag, c, out); } }
                }
                roots_of(&sub, sub.root, &mut roots);
                for r in roots {
                    let html2 = sub.serialize(r);
                    let sub2 = crate::dom::parse_html(&html2);
                    move_fragment(doc, &sub2, id);
                }
            }
        });
        // JS-driven innerHTML into a connected tree may have parsed scripts
        let carries_script = with_state(|st| {
            let doc = st.doc();
            chain_connected(doc, id) && subtree_has_script(doc, id)
        });
        if carries_script { with_state(|st| st.pending_sweep = true); }
    }
    UNDEFINED
}

fn move_fragment(dst: &mut Doc, src: &Doc, parent: usize) {
    fn clone_into(dst: &mut Doc, src: &Doc, src_id: usize, parent: usize) -> usize {
        let s = &src.nodes[src_id];
        let new_id = match s.kind {
            Kind::Text => dst.create_text_node(&s.data, parent),
            Kind::Comment => dst.push_pub(crate::dom::Node { kind: Kind::Comment, tag: String::new(), attrs: vec![], children: vec![], parent: None, data: s.data.clone() }, parent),
            Kind::Element => {
                let id = dst.create_element(&s.tag, parent);
                let attrs = s.attrs.clone();
                for (k, v) in attrs { dst.nodes[id].set_attr(&k, &v); }
                id
            }
            Kind::Document => parent,
        };
        if s.kind == Kind::Document {
            for c in src.nodes[src_id].children.clone() { clone_into(dst, src, c, parent); }
        } else {
            for c in s.children.clone() { clone_into(dst, src, c, new_id); }
        }
        new_id
    }
    for c in src.nodes[src.root].children.clone() { clone_into(dst, src, c, parent); }
}

unsafe extern "C" fn get_class_name(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    match node_opaque(ctx, this, 0, std::ptr::null()) {
        Some(id) => { let t = with_state(|st| st.doc().nodes[id].attr("class").unwrap_or("").to_string()); new_string(ctx, &t) }
        None => UNDEFINED,
    }
}
unsafe extern "C" fn set_class_name(ctx: *mut JSContext, this: JSValue, val: JSValue) -> JSValue {
    if let Some(id) = node_opaque(ctx, this, 0, std::ptr::null()) { let t = to_string(ctx, val); with_state(|st| st.doc_mut().nodes[id].set_attr("class", &t)); }
    UNDEFINED
}
unsafe extern "C" fn get_id_prop(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    match node_opaque(ctx, this, 0, std::ptr::null()) {
        Some(id) => { let t = with_state(|st| st.doc().nodes[id].attr("id").unwrap_or("").to_string()); new_string(ctx, &t) }
        None => UNDEFINED,
    }
}
unsafe extern "C" fn set_id_prop(ctx: *mut JSContext, this: JSValue, val: JSValue) -> JSValue {
    if let Some(id) = node_opaque(ctx, this, 0, std::ptr::null()) { let t = to_string(ctx, val); with_state(|st| st.doc_mut().nodes[id].set_attr("id", &t)); }
    UNDEFINED
}
unsafe extern "C" fn get_attr_string(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue, name: &str) -> JSValue {
    match node_opaque(ctx, this, 0, std::ptr::null()) {
        Some(id) => { let v = with_state(|st| st.doc().nodes[id].attr(name).unwrap_or("").to_string()); new_string(ctx, &v) }
        None => UNDEFINED,
    }
}
unsafe extern "C" fn get_src(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    get_attr_string(ctx, this, 0, std::ptr::null(), "src")
}
unsafe extern "C" fn set_src(ctx: *mut JSContext, this: JSValue, val: JSValue) -> JSValue {
    if let Some(id) = node_opaque(ctx, this, 0, std::ptr::null()) { let v = to_string(ctx, val); with_state(|st| st.doc_mut().nodes[id].set_attr("src", &v)); }
    UNDEFINED
}
unsafe extern "C" fn get_type_attr(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    get_attr_string(ctx, this, 0, std::ptr::null(), "type")
}
unsafe extern "C" fn set_type_attr(ctx: *mut JSContext, this: JSValue, val: JSValue) -> JSValue {
    if let Some(id) = node_opaque(ctx, this, 0, std::ptr::null()) { let v = to_string(ctx, val); with_state(|st| st.doc_mut().nodes[id].set_attr("type", &v)); }
    UNDEFINED
}
unsafe fn call_global(ctx: *mut JSContext, name: &str, args: &[JSValue]) -> JSValue {
    let g = JS_GetGlobalObject(ctx);
    let cn = std::ffi::CString::new(name).unwrap();
    let f = JS_GetPropertyStr(ctx, g, cn.as_ptr());
    JS_FreeValue(ctx, g);
    if tag_of(f) != -1 {
        JS_FreeValue(ctx, f);
        return UNDEFINED;
    }
    let r = JS_Call(ctx, f, UNDEFINED, args.len() as c_int, if args.is_empty() { std::ptr::null() } else { args.as_ptr() });
    JS_FreeValue(ctx, f);
    r
}

unsafe fn make_string_array(ctx: *mut JSContext, vals: &[String]) -> JSValue {
    let arr = JS_NewArray(ctx);
    for (i, s) in vals.iter().enumerate() {
        let v = new_string(ctx, s);
        JS_SetPropertyUint32(ctx, arr, i as u32, v);
    }
    arr
}

fn node_type_of(doc: &Doc, id: usize) -> i32 {
    match doc.nodes[id].kind {
        Kind::Element => 1,
        Kind::Text => 3,
        Kind::Comment => 8,
        Kind::Document => 9,
    }
}

fn node_name_of(doc: &Doc, id: usize) -> String {
    let n = &doc.nodes[id];
    match n.kind {
        Kind::Element => n.tag.to_uppercase(),
        Kind::Text => "#text".into(),
        Kind::Comment => "#comment".into(),
        Kind::Document => "#document".into(),
    }
}

fn node_by_id(ctx: *mut JSContext, id: Option<usize>) -> JSValue {
    match id { Some(i) => unsafe { make_element(ctx, i) }, None => new_null() }
}

unsafe extern "C" fn get_children(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    match node_opaque(ctx, this, 0, std::ptr::null()) {
        Some(id) => {
            let kids: Vec<usize> = with_state(|st| {
                let doc = st.doc();
                doc.nodes[id].children.iter().copied().filter(|&c| doc.nodes[c].kind == Kind::Element).collect()
            });
            make_array(ctx, &kids)
        }
        None => new_null(),
    }
}
unsafe extern "C" fn get_child_nodes(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    match node_opaque(ctx, this, 0, std::ptr::null()) {
        Some(id) => {
            let kids = with_state(|st| st.doc().nodes[id].children.clone());
            make_array(ctx, &kids)
        }
        None => new_null(),
    }
}
unsafe extern "C" fn get_parent_node(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    match node_opaque(ctx, this, 0, std::ptr::null()) {
        Some(id) => {
            let (parent, doc_obj, root) = with_state(|st| (st.doc().nodes[id].parent, st.doc_obj, st.doc().root));
            match parent {
                Some(p) if p == root => JS_DupValue(ctx, doc_obj),
                Some(p) => make_element(ctx, p),
                None => new_null(),
            }
        }
        None => new_null(),
    }
}
unsafe extern "C" fn get_parent_element(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    match node_opaque(ctx, this, 0, std::ptr::null()) {
        Some(id) => {
            let p = with_state(|st| {
                let doc = st.doc();
                doc.nodes[id].parent.filter(|&p| doc.nodes[p].kind == Kind::Element)
            });
            node_by_id(ctx, p)
        }
        None => new_null(),
    }
}
unsafe extern "C" fn get_first_child(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    let c = match node_opaque(ctx, this, 0, std::ptr::null()) {
        Some(id) => with_state(|st| st.doc().nodes[id].children.first().copied()),
        None => None,
    };
    node_by_id(ctx, c)
}
unsafe extern "C" fn get_last_child(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    let c = match node_opaque(ctx, this, 0, std::ptr::null()) {
        Some(id) => with_state(|st| st.doc().nodes[id].children.last().copied()),
        None => None,
    };
    node_by_id(ctx, c)
}
fn sibling_of(id: usize, next: bool) -> Option<usize> {
    with_state(|st| {
        let doc = st.doc();
        let p = doc.nodes[id].parent?;
        let pos = doc.nodes[p].children.iter().position(|&c| c == id)?;
        if next { doc.nodes[p].children.get(pos + 1).copied() } else if pos > 0 { Some(doc.nodes[p].children[pos - 1]) } else { None }
    })
}
unsafe extern "C" fn get_next_sibling(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    let c = node_opaque(ctx, this, 0, std::ptr::null()).and_then(|id| sibling_of(id, true));
    node_by_id(ctx, c)
}
unsafe extern "C" fn get_previous_sibling(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    let c = node_opaque(ctx, this, 0, std::ptr::null()).and_then(|id| sibling_of(id, false));
    node_by_id(ctx, c)
}
unsafe extern "C" fn get_node_type(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    match node_opaque(ctx, this, 0, std::ptr::null()) {
        Some(id) => new_int(with_state(|st| node_type_of(st.doc(), id))),
        None => new_int(0),
    }
}
unsafe extern "C" fn get_node_name(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    match node_opaque(ctx, this, 0, std::ptr::null()) {
        Some(id) => { let n = with_state(|st| node_name_of(st.doc(), id)); new_string(ctx, &n) }
        None => new_string(ctx, ""),
    }
}
unsafe extern "C" fn get_node_value(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    match node_opaque(ctx, this, 0, std::ptr::null()) {
        Some(id) => {
            let v = with_state(|st| match st.doc().nodes[id].kind { Kind::Text | Kind::Comment => Some(st.doc().nodes[id].data.clone()), _ => None });
            match v { Some(s) => new_string(ctx, &s), None => new_null() }
        }
        None => new_null(),
    }
}
unsafe extern "C" fn set_node_value(ctx: *mut JSContext, this: JSValue, val: JSValue) -> JSValue {
    if let Some(id) = node_opaque(ctx, this, 0, std::ptr::null()) {
        let s = to_string(ctx, val);
        with_state(|st| {
            let doc = st.doc_mut();
            if matches!(doc.nodes[id].kind, Kind::Text | Kind::Comment) { doc.nodes[id].data = s; }
        });
    }
    UNDEFINED
}
unsafe extern "C" fn get_inner_text(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    match node_opaque(ctx, this, 0, std::ptr::null()) {
        Some(id) => { let t = with_state(|st| st.doc().text_content(id)); new_string(ctx, &t) }
        None => new_string(ctx, ""),
    }
}
unsafe extern "C" fn set_inner_text(ctx: *mut JSContext, this: JSValue, val: JSValue) -> JSValue {
    if let Some(id) = node_opaque(ctx, this, 0, std::ptr::null()) {
        let t = to_string(ctx, val);
        with_state(|st| st.doc_mut().set_text(id, &t));
    }
    UNDEFINED
}
unsafe extern "C" fn get_outer_html(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    match node_opaque(ctx, this, 0, std::ptr::null()) {
        Some(id) => { let s = with_state(|st| st.doc().serialize(id)); new_string(ctx, &s) }
        None => new_string(ctx, ""),
    }
}
unsafe extern "C" fn has_attribute(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc < 1 { return new_bool(false); }
    let name = to_string(ctx, *argv);
    match node_opaque(ctx, this, argc, argv) {
        Some(id) => new_bool(with_state(|st| st.doc().nodes[id].attr(&name).is_some())),
        None => new_bool(false),
    }
}
unsafe extern "C" fn remove_attribute(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc >= 1 {
        let name = to_string(ctx, *argv);
        if let Some(id) = node_opaque(ctx, this, argc, argv) {
            with_state(|st| st.doc_mut().nodes[id].attrs.retain(|(k, _)| !k.eq_ignore_ascii_case(&name)));
        }
    }
    UNDEFINED
}
unsafe extern "C" fn elem_attr_names(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    match node_opaque(ctx, this, 0, std::ptr::null()) {
        Some(id) => { let names: Vec<String> = with_state(|st| st.doc().nodes[id].attrs.iter().map(|(k, _)| k.clone()).collect()); make_string_array(ctx, &names) }
        None => make_string_array(ctx, &[]),
    }
}
unsafe fn tag_and_class_hits(scope: usize, tag: Option<&str>, class: Option<&str>) -> Vec<usize> {
    with_state(|st| {
        let doc = st.doc();
        doc.walk(scope).into_iter().filter(|&id| {
            if doc.nodes[id].kind != Kind::Element { return false; }
            if let Some(t) = tag {
                if t != "*" && !t.eq_ignore_ascii_case(&doc.nodes[id].tag) { return false; }
            }
            if let Some(c) = class {
                if !doc.nodes[id].class_list().contains(&c) { return false; }
            }
            true
        }).collect()
    })
}
unsafe extern "C" fn elem_get_elements_by_tag_name(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc < 1 { return make_array(ctx, &[]); }
    let tag = to_string(ctx, *argv);
    match node_opaque(ctx, this, argc, argv) {
        Some(id) => { let hits = tag_and_class_hits(id, Some(&tag), None); make_array(ctx, &hits) }
        None => make_array(ctx, &[]),
    }
}
unsafe extern "C" fn elem_get_elements_by_class_name(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc < 1 { return make_array(ctx, &[]); }
    let class = to_string(ctx, *argv);
    match node_opaque(ctx, this, argc, argv) {
        Some(id) => { let hits = tag_and_class_hits(id, None, Some(&class)); make_array(ctx, &hits) }
        None => make_array(ctx, &[]),
    }
}
unsafe extern "C" fn doc_get_elements_by_tag_name(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc < 1 { return make_array(ctx, &[]); }
    let tag = to_string(ctx, *argv);
    let root = with_state(|st| st.doc().root);
    let hits = tag_and_class_hits(root, Some(&tag), None);
    make_array(ctx, &hits)
}
unsafe extern "C" fn doc_get_elements_by_class_name(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc < 1 { return make_array(ctx, &[]); }
    let class = to_string(ctx, *argv);
    let root = with_state(|st| st.doc().root);
    let hits = tag_and_class_hits(root, None, Some(&class));
    make_array(ctx, &hits)
}
unsafe extern "C" fn doc_get_elements_by_name(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc < 1 { return make_array(ctx, &[]); }
    let name = to_string(ctx, *argv);
    let hits: Vec<usize> = with_state(|st| {
        let doc = st.doc();
        doc.walk(doc.root).into_iter().filter(|&id| doc.nodes[id].kind == Kind::Element && doc.nodes[id].attr("name") == Some(name.as_str())).collect()
    });
    make_array(ctx, &hits)
}
unsafe extern "C" fn elem_contains(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    let (Some(id), Some(other)) = (node_opaque(ctx, this, argc, argv), if argc >= 1 { node_opaque(ctx, *argv, argc, argv) } else { None }) else { return new_bool(false); };
    let inside = with_state(|st| {
        let doc = st.doc();
        let mut cur = Some(other);
        while let Some(c) = cur { if c == id { return true; } cur = doc.nodes[c].parent; }
        false
    });
    new_bool(inside)
}
unsafe extern "C" fn elem_matches(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc < 1 { return new_bool(false); }
    let sel = to_string(ctx, *argv);
    match node_opaque(ctx, this, argc, argv) {
        Some(id) => { let ok = with_state(|st| st.doc().query_all(&sel, id).contains(&id)); new_bool(ok) }
        None => new_bool(false),
    }
}
unsafe extern "C" fn elem_closest(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc < 1 { return new_null(); }
    let sel = to_string(ctx, *argv);
    let Some(start) = node_opaque(ctx, this, argc, argv) else { return new_null(); };
    let mut cur = Some(start);
    while let Some(id) = cur {
        if with_state(|st| st.doc().nodes[id].kind == Kind::Element && st.doc().query_all(&sel, id).contains(&id)) {
            return make_element(ctx, id);
        }
        cur = with_state(|st| st.doc().nodes[id].parent);
    }
    new_null()
}
unsafe extern "C" fn elem_get_bounding_rect(ctx: *mut JSContext, _this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    call_global(ctx, "__dixieMakeRect", &[])
}
unsafe extern "C" fn elem_focus(ctx: *mut JSContext, _this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue { let _ = ctx; UNDEFINED }
unsafe extern "C" fn elem_dispatch_event(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc >= 1 {
        let ev = *argv;
        let ty = {
            let cn = std::ffi::CString::new("type").unwrap();
            let v = JS_GetPropertyStr(ctx, ev, cn.as_ptr());
            let t = to_string(ctx, v);
            JS_FreeValue(ctx, v);
            t
        };
        if let Some(id) = node_opaque(ctx, this, argc, argv) {
            if ty == "click" { dispatch_click(ctx, id); }
        }
    }
    new_bool(true)
}
unsafe extern "C" fn elem_insert_before(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc >= 1 {
        let new_id = node_opaque(ctx, *argv, argc, argv);
        let ref_id = if argc >= 2 { node_opaque(ctx, *argv.add(1), argc, argv) } else { None };
        if let (Some(parent), Some(child)) = (node_opaque(ctx, this, argc, argv), new_id) {
            with_state(|st| {
                let doc = st.doc_mut();
                doc.detach(child);
                let pos = ref_id.and_then(|r| doc.nodes[parent].children.iter().position(|&c| c == r));
                match pos {
                    Some(p) => { doc.nodes[child].parent = Some(parent); doc.nodes[parent].children.insert(p, child); }
                    None => doc.append_child(child, parent),
                }
            });
        }
    }
    UNDEFINED
}
unsafe extern "C" fn elem_replace_child(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc >= 2 {
        let new_id = node_opaque(ctx, *argv, argc, argv);
        let old_id = node_opaque(ctx, *argv.add(1), argc, argv);
        if let (Some(parent), Some(child), Some(old)) = (node_opaque(ctx, this, argc, argv), new_id, old_id) {
            with_state(|st| {
                let doc = st.doc_mut();
                doc.detach(child);
                let pos = doc.nodes[parent].children.iter().position(|&c| c == old);
                doc.detach(old);
                match pos {
                    Some(p) => { doc.nodes[child].parent = Some(parent); let idx = p.min(doc.nodes[parent].children.len()); doc.nodes[parent].children.insert(idx, child); }
                    None => doc.append_child(child, parent),
                }
            });
        }
    }
    UNDEFINED
}
unsafe extern "C" fn get_style(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    let Some(id) = node_opaque(ctx, this, argc, argv) else { return new_null(); };
    if let Some(v) = with_state(|st| st.styles.get(&id).copied()) { return JS_DupValue(ctx, v); }
    let created = call_global(ctx, "__dixieMakeStyle", &[]);
    if tag_of(created) != -1 { return created; }
    with_state(|st| { st.styles.insert(id, JS_DupValue(ctx, created)); });
    created
}
unsafe extern "C" fn get_dataset(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    let Some(id) = node_opaque(ctx, this, argc, argv) else { return new_null(); };
    if let Some(v) = with_state(|st| st.datasets.get(&id).copied()) { return JS_DupValue(ctx, v); }
    let created = call_global(ctx, "__dixieMakeDataset", &[this]);
    if tag_of(created) != -1 { return created; }
    with_state(|st| { st.datasets.insert(id, JS_DupValue(ctx, created)); });
    created
}
unsafe extern "C" fn get_class_list(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc >= 0 && node_opaque(ctx, this, argc, argv).is_none() { return new_null(); }
    call_global(ctx, "__dixieMakeClassList", &[this])
}
unsafe extern "C" fn doc_create_comment(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    let text = if argc >= 1 { to_string(ctx, *argv) } else { String::new() };
    let id = with_state(|st| {
        let r = st.doc().root;
        let doc = st.doc_mut();
        let nid = doc.nodes.len();
        doc.push_pub(crate::dom::Node { kind: Kind::Comment, tag: String::new(), attrs: vec![], children: vec![], parent: None, data: text }, r);
        nid
    });
    make_element(ctx, id)
}
unsafe extern "C" fn doc_get_cookie(ctx: *mut JSContext, _this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    new_string(ctx, "")
}
unsafe extern "C" fn doc_get_ready_state(ctx: *mut JSContext, _this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue { new_string(ctx, "complete") }
unsafe extern "C" fn doc_get_default_view(ctx: *mut JSContext, _this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue { JS_GetGlobalObject(ctx) }
unsafe extern "C" fn doc_get_current_script(ctx: *mut JSContext, _this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue { let _ = ctx; new_null() }

unsafe fn make_element(ctx: *mut JSContext, node_id: usize) -> JSValue {
    let cached = STATE.try_with(|s| {
        s.try_borrow().ok().and_then(|b| b.as_ref().and_then(|st| st.elements.get(&node_id).copied()))
    }).ok().flatten();
    if let Some(v) = cached {
        return JS_DupValue(ctx, v);
    }
    let cid = STATE.with(|s| s.borrow().as_ref().map(|st| st.element_class).unwrap_or(0));
    let obj = JS_NewObjectClass(ctx, cid as c_int);
    JS_SetOpaque(obj, Box::into_raw(Box::new(node_id)) as *mut c_void);
    define_getset(ctx, obj, "tagName", get_tag_name, None);
    define_getset(ctx, obj, "nodeName", get_node_name, None);
    define_getset(ctx, obj, "nodeType", get_node_type, None);
    define_getset(ctx, obj, "nodeValue", get_node_value, Some(set_node_value));
    define_getset(ctx, obj, "textContent", get_text_content, Some(set_text_content));
    define_getset(ctx, obj, "innerText", get_inner_text, Some(set_inner_text));
    define_getset(ctx, obj, "innerHTML", get_inner_html, Some(set_inner_html));
    define_getset(ctx, obj, "outerHTML", get_outer_html, None);
    define_getset(ctx, obj, "className", get_class_name, Some(set_class_name));
    define_getset(ctx, obj, "id", get_id_prop, Some(set_id_prop));
    define_getset(ctx, obj, "style", get_style, None);
    define_getset(ctx, obj, "dataset", get_dataset, None);
    define_getset(ctx, obj, "classList", get_class_list, None);
    define_getset(ctx, obj, "parentNode", get_parent_node, None);
    define_getset(ctx, obj, "parentElement", get_parent_element, None);
    define_getset(ctx, obj, "firstChild", get_first_child, None);
    define_getset(ctx, obj, "lastChild", get_last_child, None);
    define_getset(ctx, obj, "nextSibling", get_next_sibling, None);
    define_getset(ctx, obj, "previousSibling", get_previous_sibling, None);
    define_getset(ctx, obj, "childNodes", get_child_nodes, None);
    // src/type as attribute-backed properties: injection-heavy pages do
    // `script.src = url` / `script.type = "module"` instead of setAttribute
    define_getset(ctx, obj, "src", get_src, Some(set_src));
    define_getset(ctx, obj, "type", get_type_attr, Some(set_type_attr));
    define_getset(ctx, obj, "children", get_children, None);
    set_fn(ctx, obj, "getAttribute", elem_get_attr, 1);
    set_fn(ctx, obj, "setAttribute", elem_set_attr, 2);
    set_fn(ctx, obj, "removeAttribute", remove_attribute, 1);
    set_fn(ctx, obj, "hasAttribute", has_attribute, 1);
    set_fn(ctx, obj, "__dixieAttrNames", elem_attr_names, 0);
    set_fn(ctx, obj, "appendChild", elem_append_child, 1);
    set_fn(ctx, obj, "removeChild", elem_remove_child, 1);
    set_fn(ctx, obj, "remove", elem_remove, 0);
    set_fn(ctx, obj, "insertBefore", elem_insert_before, 2);
    set_fn(ctx, obj, "replaceChild", elem_replace_child, 2);
    set_fn(ctx, obj, "querySelectorAll", elem_query_all, 1);
    set_fn(ctx, obj, "querySelector", elem_query_one, 1);
    set_fn(ctx, obj, "getElementsByTagName", elem_get_elements_by_tag_name, 1);
    set_fn(ctx, obj, "getElementsByClassName", elem_get_elements_by_class_name, 1);
    set_fn(ctx, obj, "addEventListener", elem_add_event, 2);
    set_fn(ctx, obj, "removeEventListener", elem_remove_event, 2);
    set_fn(ctx, obj, "click", elem_click, 0);
    set_fn(ctx, obj, "contains", elem_contains, 1);
    set_fn(ctx, obj, "matches", elem_matches, 1);
    set_fn(ctx, obj, "closest", elem_closest, 1);
    set_fn(ctx, obj, "getBoundingClientRect", elem_get_bounding_rect, 0);
    set_fn(ctx, obj, "focus", elem_focus, 0);
    set_fn(ctx, obj, "blur", elem_focus, 0);
    set_fn(ctx, obj, "dispatchEvent", elem_dispatch_event, 1);
    STATE.with(|s| {
        if let Ok(mut b) = s.try_borrow_mut() {
            if let Some(st) = b.as_mut() { st.elements.insert(node_id, JS_DupValue(ctx, obj)); }
        }
    });
    obj
}

unsafe fn make_array(ctx: *mut JSContext, ids: &[usize]) -> JSValue {
    // Real arrays (not plain objects) so page JS can call .forEach/.map/...
    // directly on querySelectorAll/getElementsByTagName results.
    let arr = JS_NewArray(ctx);
    for (i, &id) in ids.iter().enumerate() {
        let el = make_element(ctx, id);
        JS_SetPropertyUint32(ctx, arr, i as u32, el);
    }
    arr
}

unsafe extern "C" fn elem_get_attr(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc < 1 { return new_string(ctx, ""); }
    let name = to_string(ctx, *argv);
    match node_opaque(ctx, this, argc, argv) {
        Some(id) => {
            let v = with_state(|st| st.doc().nodes[id].attr(&name).map(|s| s.to_string()));
            match v { Some(s) => new_string(ctx, &s), None => new_null() }
        }
        None => UNDEFINED,
    }
}
unsafe extern "C" fn elem_set_attr(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc >= 2 {
        if let Some(id) = node_opaque(ctx, this, argc, argv) {
            let k = to_string(ctx, *argv);
            let v = to_string(ctx, *argv.add(1));
            with_state(|st| st.doc_mut().nodes[id].set_attr(&k, &v));
        }
    }
    UNDEFINED
}
unsafe extern "C" fn elem_append_child(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc >= 1 {
        if let (Some(parent), Some(child)) = (node_opaque(ctx, this, argc, argv), node_opaque(ctx, *argv, argc, argv)) {
            let carries_script = with_state(|st| {
                st.doc_mut().append_child(child, parent);
                // JS-driven insertion into a connected tree may carry scripts
                let doc = st.doc();
                chain_connected(doc, parent) && subtree_has_script(doc, child)
            });
            if carries_script { with_state(|st| st.pending_sweep = true); }
        }
    }
    UNDEFINED
}
unsafe extern "C" fn elem_remove(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if let Some(id) = node_opaque(ctx, this, argc, argv) { with_state(|st| st.doc_mut().detach(id)); }
    UNDEFINED
}
unsafe extern "C" fn elem_remove_child(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    // removeChild(child) detaches the argument; Element.remove() detaches this.
    if argc >= 1 {
        if let Some(child) = node_opaque(ctx, *argv, argc, argv) {
            with_state(|st| st.doc_mut().detach(child));
        }
    }
    UNDEFINED
}
unsafe extern "C" fn elem_query_all(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc < 1 { return make_array(ctx, &[]); }
    let sel = to_string(ctx, *argv);
    match node_opaque(ctx, this, argc, argv) {
        Some(id) => { let hits = with_state(|st| st.doc().query_all(&sel, id)); make_array(ctx, &hits) }
        None => make_array(ctx, &[]),
    }
}
unsafe extern "C" fn elem_query_one(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc < 1 { return UNDEFINED; }
    let sel = to_string(ctx, *argv);
    match node_opaque(ctx, this, argc, argv) {
        Some(id) => {
            let hits = with_state(|st| st.doc().query_all(&sel, id));
            match hits.first() { Some(&h) => make_element(ctx, h), None => new_null() }
        }
        None => UNDEFINED,
    }
}
unsafe extern "C" fn elem_add_event(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc >= 2 {
        if let Some(id) = node_opaque(ctx, this, argc, argv) {
            let ty = to_string(ctx, *argv);
            let _ = ty; // single bucket per node for the slice (click is the wired event)
            let f = JS_DupValue(ctx, *argv.add(1));
            with_state(|st| st.listeners.entry(id).or_default().push(f));
        }
    }
    UNDEFINED
}
unsafe extern "C" fn elem_remove_event(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc >= 2 {
        if let Some(id) = node_opaque(ctx, this, argc, argv) {
            let want = *argv.add(1);
            with_state(|st| {
                if let Some(v) = st.listeners.get_mut(&id) {
                    if let Some(pos) = v.iter().position(|&x| x == want) {
                        let removed = v.remove(pos);
                        JS_FreeValue(ctx, removed);
                    }
                }
            });
        }
    }
    UNDEFINED
}
unsafe extern "C" fn elem_click(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if let Some(id) = node_opaque(ctx, this, argc, argv) {
        dispatch_click(ctx, id);
    }
    UNDEFINED
}

fn dispatch_click(ctx: *mut JSContext, id: usize) {
    unsafe {
        // bubbling: target element listeners -> ancestor element listeners ->
        // document "click" listeners -> window "click" listeners, with
        // stopPropagation halting further levels.
        let ancestors: Vec<usize> = with_state(|st| {
            let doc = st.doc();
            let mut out = Vec::new();
            let mut cur = doc.nodes[id].parent;
            while let Some(a) = cur {
                if a == doc.root { break; }
                if doc.nodes[a].kind == Kind::Element { out.push(a); }
                cur = doc.nodes[a].parent;
            }
            out
        });
        let el = make_element(ctx, id);
        let ev = make_event(ctx, "click", el, None);
        let mut level_objs: Vec<JSValue> = vec![el];
        for a in &ancestors { level_objs.push(make_element(ctx, *a)); }
        let mut chain: Vec<usize> = vec![id];
        chain.extend(ancestors);
        let mut stopped = false;
        for (i, node_id) in chain.iter().enumerate() {
            let this_obj = level_objs[i];
            let fns: Vec<JSValue> = with_state(|st| st.listeners.get(node_id).cloned().unwrap_or_default());
            for f in fns {
                let r = JS_Call(ctx, f, this_obj, 1, &ev);
                if is_error(ctx, r) { let e = exception_string(ctx); with_state(|st| st.errors.push(e)); }
                JS_FreeValue(ctx, r);
            }
            if event_flag(ctx, ev, "__stopped") { stopped = true; break; }
        }
        if !stopped { dispatch_doc_win_level(ctx, "click", ev); }
        let prevented = event_flag(ctx, ev, "defaultPrevented");
        for o in level_objs { JS_FreeValue(ctx, o); }
        JS_FreeValue(ctx, ev);
        // anchor navigation recorded for the driver (unless defaultPrevented)
        if !prevented {
            let href = with_state(|st| {
                let n = &st.doc().nodes[id];
                if n.tag == "a" { n.attr("href").map(|s| s.to_string()) } else { None }
            });
            if let Some(h) = href {
                with_state(|st| {
                    let full = net::resolve(&st.base_url.clone(), &h);
                    st.nav = Some(full);
                });
            }
        }
    }
}

unsafe extern "C" fn doc_add_listener(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc >= 2 {
        let ty = to_string(ctx, *argv);
        let f = JS_DupValue(ctx, *argv.add(1));
        with_state(|st| st.doc_listeners.entry(ty).or_default().push(f));
    }
    UNDEFINED
}
unsafe extern "C" fn doc_remove_listener(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc >= 2 {
        let ty = to_string(ctx, *argv);
        let want = *argv.add(1);
        // removal matches by JSValue (tag+pointer) equality against the
        // dup'd stored ref: same listener object, one registration removed
        with_state(|st| {
            if let Some(v) = st.doc_listeners.get_mut(&ty) {
                if let Some(pos) = v.iter().position(|&x| x == want) {
                    let removed = v.remove(pos);
                    JS_FreeValue(ctx, removed);
                }
            }
        });
    }
    UNDEFINED
}
unsafe extern "C" fn win_add_listener(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc >= 2 {
        let ty = to_string(ctx, *argv);
        let f = JS_DupValue(ctx, *argv.add(1));
        with_state(|st| st.win_listeners.entry(ty).or_default().push(f));
    }
    UNDEFINED
}
unsafe extern "C" fn win_remove_listener(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc >= 2 {
        let ty = to_string(ctx, *argv);
        let want = *argv.add(1);
        // same JSValue-equality semantics as doc_remove_listener
        with_state(|st| {
            if let Some(v) = st.win_listeners.get_mut(&ty) {
                if let Some(pos) = v.iter().position(|&x| x == want) {
                    let removed = v.remove(pos);
                    JS_FreeValue(ctx, removed);
                }
            }
        });
    }
    UNDEFINED
}

// INIT_SCRIPT defines __dixieMakeEvent(type, target, key): a real JS event
// object {type, target, bubbles, cancelable, defaultPrevented, __stopped,
// key, preventDefault(), stopPropagation()}.
unsafe fn make_event(ctx: *mut JSContext, typ: &str, target: JSValue, key: Option<&str>) -> JSValue {
    let g = JS_GetGlobalObject(ctx);
    let fname = std::ffi::CString::new("__dixieMakeEvent").unwrap();
    let f = JS_GetPropertyStr(ctx, g, fname.as_ptr());
    JS_FreeValue(ctx, g);
    let argv = [new_string(ctx, typ), JS_DupValue(ctx, target), new_string(ctx, key.unwrap_or(""))];
    let ev = JS_Call(ctx, f, UNDEFINED, 3, argv.as_ptr());
    JS_FreeValue(ctx, f);
    JS_FreeValue(ctx, argv[0]);
    JS_FreeValue(ctx, argv[1]);
    JS_FreeValue(ctx, argv[2]);
    ev
}

unsafe fn event_flag(ctx: *mut JSContext, ev: JSValue, prop: &str) -> bool {
    let name = std::ffi::CString::new(prop).unwrap();
    let v = JS_GetPropertyStr(ctx, ev, name.as_ptr());
    let b = tag_of(v) == 1 && value_payload(v) != 0;
    JS_FreeValue(ctx, v);
    b
}

// document-then-window dispatch of an already-built event; listener
// exceptions are recorded, and stopPropagation halts before the window level.
unsafe fn dispatch_doc_win_level(ctx: *mut JSContext, typ: &str, ev: JSValue) {
    let doc_obj = with_state(|st| st.doc_obj);
    let doc_fns: Vec<JSValue> = with_state(|st| st.doc_listeners.get(typ).cloned().unwrap_or_default());
    for f in doc_fns {
        let r = JS_Call(ctx, f, doc_obj, 1, &ev);
        if is_error(ctx, r) { let e = exception_string(ctx); with_state(|st| st.errors.push(e)); }
        JS_FreeValue(ctx, r);
    }
    if event_flag(ctx, ev, "__stopped") { return; }
    let win_fns: Vec<JSValue> = with_state(|st| st.win_listeners.get(typ).cloned().unwrap_or_default());
    if win_fns.is_empty() { return; }
    let g = JS_GetGlobalObject(ctx);
    for f in win_fns {
        let r = JS_Call(ctx, f, g, 1, &ev);
        if is_error(ctx, r) { let e = exception_string(ctx); with_state(|st| st.errors.push(e)); }
        JS_FreeValue(ctx, r);
    }
    JS_FreeValue(ctx, g);
}

/// Fire DOMContentLoaded then window load after the collected page scripts
/// have run (before actions/timers), so frameworks that defer boot work to
/// those events are not left waiting forever.
unsafe fn fire_lifecycle_events(ctx: *mut JSContext) {
    let doc_obj = with_state(|st| st.doc_obj);
    let g = JS_GetGlobalObject(ctx);
    for (typ, target) in [("DOMContentLoaded", doc_obj), ("load", g)] {
        let ev = make_event(ctx, typ, target, None);
        dispatch_doc_win_level(ctx, typ, ev);
        JS_FreeValue(ctx, ev);
    }
    JS_FreeValue(ctx, g);
}

unsafe fn dispatch_scroll(ctx: *mut JSContext) {
    let doc_obj = with_state(|st| st.doc_obj);
    let ev = make_event(ctx, "scroll", doc_obj, None);
    dispatch_doc_win_level(ctx, "scroll", ev);
    JS_FreeValue(ctx, ev);
}

unsafe fn dispatch_keydown(ctx: *mut JSContext, key: &str) {
    // target = document.body if present, else the document object
    let (doc_obj, body) = with_state(|st| (st.doc_obj, st.doc().body()));
    let made_wrapper = body.is_some();
    let target = match body { Some(id) => make_element(ctx, id), None => doc_obj };
    let ev = make_event(ctx, "keydown", target, Some(key));
    dispatch_doc_win_level(ctx, "keydown", ev);
    JS_FreeValue(ctx, ev);
    if made_wrapper { JS_FreeValue(ctx, target); }
}
unsafe extern "C" fn doc_get_head(ctx: *mut JSContext, _this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    match with_state(|st| st.doc().find_first("head")) {
        Some(id) => make_element(ctx, id),
        None => new_null(),
    }
}
unsafe extern "C" fn console_log(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    let mut parts = Vec::new();
    for i in 0..argc {
        parts.push(to_string(ctx, *argv.add(i as usize)));
    }
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() { st.console.push(parts.join(" ")); }
    });
    UNDEFINED
}

unsafe extern "C" fn set_timeout_fn(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc >= 1 {
        let f = JS_DupValue(ctx, *argv);
        let mut args = Vec::new();
        if argc > 2 {
            for i in 2..argc { args.push(JS_DupValue(ctx, *argv.add(i as usize))); }
        }
        let delay_ms: u64 = if argc > 1 {
            to_string(ctx, *argv.add(1)).parse::<f64>().map(|v| if v > 0.0 { v as u64 } else { 0 }).unwrap_or(0)
        } else { 0 };
        let due = Instant::now() + Duration::from_millis(delay_ms.min(86_400_000));
        let id = with_state(|st| { st.timers.push((due, f, args)); st.timers.len() });
        return new_int(id as i32);
    }
    UNDEFINED
}

unsafe extern "C" fn doc_get_by_id(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc < 1 { return UNDEFINED; }
    let idv = to_string(ctx, *argv);
    match with_state(|st| st.doc().find_by_id(&idv)) {
        Some(id) => make_element(ctx, id),
        None => new_null(),
    }
}
unsafe extern "C" fn doc_query_all(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc < 1 { return make_array(ctx, &[]); }
    let sel = to_string(ctx, *argv);
    let hits = with_state(|st| st.doc().query_all(&sel, st.doc().root));
    make_array(ctx, &hits)
}
unsafe extern "C" fn doc_query_one(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc < 1 { return UNDEFINED; }
    let sel = to_string(ctx, *argv);
    let hits = with_state(|st| st.doc().query_all(&sel, st.doc().root));
    match hits.first() { Some(&h) => make_element(ctx, h), None => new_null() }
}
unsafe extern "C" fn doc_create_element(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc < 1 { return UNDEFINED; }
    let tag = to_string(ctx, *argv);
    let id = with_state(|st| {
        let root = st.doc().root;
        st.doc_mut().create_element(&tag, root)
    });
    make_element(ctx, id)
}
unsafe extern "C" fn doc_create_text(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    let t = if argc >= 1 { to_string(ctx, *argv) } else { String::new() };
    let id = with_state(|st| { let r = st.doc().root; st.doc_mut().create_text_node(&t, r) });
    make_element(ctx, id)
}
unsafe extern "C" fn doc_get_title(ctx: *mut JSContext, _this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    let t = with_state(|st| st.doc().title());
    new_string(ctx, &t)
}
unsafe extern "C" fn doc_set_title(ctx: *mut JSContext, _this: JSValue, val: JSValue) -> JSValue {
    { let t = to_string(ctx, val); with_state(|st| st.doc_mut().set_title(&t)); }
    UNDEFINED
}
unsafe extern "C" fn doc_get_body(ctx: *mut JSContext, _this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    match with_state(|st| st.doc().body()) {
        Some(id) => make_element(ctx, id),
        None => new_null(),
    }
}
unsafe extern "C" fn doc_get_root_el(ctx: *mut JSContext, _this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    match with_state(|st| st.doc().find_first("html").or(Some(st.doc().root))) {
        Some(id) => make_element(ctx, id),
        None => UNDEFINED,
    }
}
unsafe extern "C" fn store_get(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc < 1 { return UNDEFINED; }
    let k = to_string(ctx, *argv);
    match with_state(|st| st.store.get(&k).cloned()) {
        Some(v) => new_string(ctx, &v),
        None => UNDEFINED,
    }
}
unsafe extern "C" fn store_set(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc >= 2 {
        let k = to_string(ctx, *argv);
        let v = to_string(ctx, *argv.add(1));
        with_state(|st| { st.store.insert(k, v); });
    }
    UNDEFINED
}
unsafe extern "C" fn store_remove(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc >= 1 { let k = to_string(ctx, *argv); with_state(|st| { st.store.remove(&k); }); }
    UNDEFINED
}

/// Read OS entropy from /dev/urandom (macOS and Linux targets). Returns Err
/// when unavailable; callers must not silently fall back to Math.random.
fn os_random_bytes(len: usize) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let mut buf = vec![0u8; len];
    let mut f = std::fs::File::open("/dev/urandom").map_err(|e| format!("open /dev/urandom: {e}"))?;
    f.read_exact(&mut buf).map_err(|e| format!("read /dev/urandom: {e}"))?;
    Ok(buf)
}

/// Native backing for crypto.getRandomValues/randomUUID: returns a fresh
/// ArrayBuffer of `len` OS-random bytes (or null when entropy is unavailable
/// or the request is out of its internal 65536-byte cap). The JS wrapper
/// performs Web Crypto argument validation and converts null into
/// NotSupportedError.
unsafe extern "C" fn secure_random_bytes(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc < 1 { return new_null(); }
    let len = match to_string(ctx, *argv).trim().parse::<usize>() {
        Ok(v) if v <= 65536 => v,
        _ => return new_null(),
    };
    match os_random_bytes(len) {
        Ok(buf) => JS_NewArrayBufferCopy(ctx, buf.as_ptr(), buf.len()),
        Err(_) => new_null(),
    }
}
fn fetch_payload(url: &str, opts: &net::Options) -> String {
    let t_fetch = Instant::now();
    let result = net::fetch(url, opts);
    if std::env::var_os("DIXIE_FETCH_TIMING").is_some() {
        eprintln!("[fetch] {}ms {}", t_fetch.elapsed().as_millis(), loggable_url(url));
    }
    match result {
        Ok(resp) => {
            let body = resp.text_lossy();
            format!(
                "{{\"ok\":{},\"status\":{},\"url\":\"{}\",\"body\":{}}}",
                resp.status >= 200 && resp.status < 300,
                resp.status,
                json_escape(&resp.final_url),
                json_string(&body)
            )
        }
        Err(e) => format!("{{\"error\":{}}}", json_string(&e)),
    }
}

unsafe extern "C" fn fetch_sync(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc < 1 { return new_string(ctx, "{\"error\":\"fetch requires url\"}"); }
    let raw_url = to_string(ctx, *argv);
    let (base, allow_private) = with_state(|st| (st.base_url.clone(), st.allow_private));
    let url = net::resolve(&base, &raw_url);
    let (deadline, budget) = with_state(|st| (st.deadline, st.fetch_budget.clone()));
    let mut opts = net::Options { timeout_ms: deadline.saturating_duration_since(Instant::now()).as_millis() as u64, allow_private, deadline: Some(deadline), byte_budget: Some(budget), ..Default::default() };
    opts.headers = scoped_auth_headers(&url, &auth_from_state());
    new_string(ctx, &fetch_payload(&url, &opts))
}

/// Settle one fetch promise with a payload string (the JS shim turns
/// error payloads into rejections). Frees every ref exactly once.
unsafe fn settle_fetch(ctx: *mut JSContext, resolve: JSValue, reject: JSValue, payload: &str) {
    let a = new_string(ctx, payload);
    let r = JS_Call(ctx, resolve, UNDEFINED, 1, &a);
    JS_FreeValue(ctx, r);
    JS_FreeValue(ctx, a);
    JS_FreeValue(ctx, resolve);
    JS_FreeValue(ctx, reject);
}

fn fetch_error_payload(msg: &str) -> String {
    format!("{{\"error\":{}}}", json_string(msg))
}

/// Start one network fetch on a worker thread (dx2 V4 item 1: concurrent
/// fetch()). Admission is closed at expiry HERE (dispatch), and the
/// worker re-checks at entry before dialing; the absolute page deadline
/// and a shared byte budget travel in opts so net::fetch bounds the
/// whole operation. Spawn failure settles immediately through the same
/// VM path (no stranded job). Excess work is queued by the caller.
unsafe fn start_fetch_job(ctx: *mut JSContext, url: String, mut opts: net::Options, resolve: JSValue, reject: JSValue) {
    let deadline = with_state(|st| st.deadline);
    if Instant::now() > deadline {
        settle_fetch(ctx, resolve, reject, &fetch_error_payload("fetch deadline exceeded"));
        return;
    }
    opts.deadline = Some(deadline);
    opts.byte_budget = Some(with_state(|st| st.fetch_budget.clone()));
    opts.timeout_ms = deadline.saturating_duration_since(Instant::now()).as_millis() as u64;
    let (id, tx, alive) = with_state(|st| {
        let id = st.fetch_next_id;
        st.fetch_next_id += 1;
        if st.fetch_tx.is_none() {
            let (tx, rx) = std::sync::mpsc::channel::<(usize, String)>();
            st.fetch_tx = Some(tx);
            st.fetch_rx = Some(rx);
        }
        let tx = st.fetch_tx.clone().unwrap();
        st.fetch_jobs.insert(id, (resolve, reject));
        (id, tx, st.fetch_alive.clone())
    });
    alive.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let alive_t = alive.clone();
    let spawned: Result<std::thread::JoinHandle<()>, std::io::Error> = if FAIL_FETCH_SPAWNER.with(|f| f.get()) {
        Err(std::io::Error::new(std::io::ErrorKind::Other, "injected spawn failure"))
    } else {
        std::thread::Builder::new().spawn(move || {
            let alive = alive_t;
            if std::env::var_os("DIXIE_FETCH_TIMING").is_some() {
                eprintln!("[fetch-start] {}", loggable_url(&url));
            }
            // Worker-entry admission: recompute at dial time, never dial
            // on a stale budget after the caller has moved on.
            let payload = if Instant::now() > deadline {
                fetch_error_payload("fetch deadline exceeded")
            } else {
                fetch_payload(&url, &opts)
            };
            alive.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            let _ = tx.send((id, payload));
        })
    };
    if let Err(e) = spawned {
        alive.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        let job = with_state(|st| st.fetch_jobs.remove(&id));
        if let Some((resolve, reject)) = job {
            settle_fetch(ctx, resolve, reject, &fetch_error_payload(&format!("fetch spawn failed: {e}")));
        }
    }
}

/// Concurrent fetch() entry point: returns a pending promise immediately;
/// the network runs on a bounded worker (excess requests queue, capped).
/// Admission closes at the page deadline and at the pending cap — both
/// settle immediately with an error payload instead of enqueueing.
/// Promises settle exactly once at pump points in drain_fetch_jobs.
unsafe extern "C" fn fetch_async(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    let mut funcs = [UNDEFINED, UNDEFINED];
    let promise = JS_NewPromiseCapability(ctx, funcs.as_mut_ptr());
    if is_error(ctx, promise) { return promise; }
    let (resolve, reject) = (funcs[0], funcs[1]);
    if argc < 1 {
        settle_fetch(ctx, resolve, reject, "{\"error\":\"fetch requires url\"}");
        return promise;
    }
    let raw_url = to_string(ctx, *argv);
    let (base, allow_private, deadline) = with_state(|st| (st.base_url.clone(), st.allow_private, st.deadline));
    if Instant::now() > deadline {
        settle_fetch(ctx, resolve, reject, &fetch_error_payload("fetch deadline exceeded"));
        return promise;
    }
    if with_state(|st| st.fetch_closed) {
        settle_fetch(ctx, resolve, reject, &fetch_error_payload("fetch admission closed"));
        return promise;
    }
    let url = net::resolve(&base, &raw_url);
    let mut opts = net::Options { timeout_ms: deadline.saturating_duration_since(Instant::now()).as_millis() as u64, allow_private, ..Default::default() };
    opts.headers = scoped_auth_headers(&url, &auth_from_state());
    let pending = with_state(|st| st.fetch_jobs.len() + st.fetch_queue.len());
    if pending >= MAX_PENDING_FETCH {
        settle_fetch(ctx, resolve, reject, &fetch_error_payload("fetch queue full"));
        return promise;
    }
    if pending < MAX_CONCURRENT_FETCH {
        start_fetch_job(ctx, url, opts, resolve, reject);
    } else {
        with_state(|st| st.fetch_queue.push_back(QueuedFetch { url, opts, resolve, reject }));
    }
    promise
}

/// Drain microtasks AND any injected scripts they added, until neither
/// progresses (dx1: fetch continuations that append scripts must be
/// swept at the same checkpoint, before actions and before extraction).
fn past_deadline() -> bool {
    with_state(|st| Instant::now() > st.deadline)
}

/// Execute pending jobs with a deadline check BETWEEN jobs, so a long
/// chain of short microtasks cannot starve the page deadline (dx1).
/// Returns true if any job ran.
unsafe fn drain_jobs_bounded(ctx: *mut JSContext, rt: *mut JSRuntime) -> bool {
    let mut pctx: *mut JSContext = ctx;
    let mut any = false;
    while JS_ExecutePendingJob(rt, &mut pctx) > 0 {
        any = true;
        if past_deadline() { break; }
    }
    any
}

unsafe fn pump_microtasks_and_sweep(ctx: *mut JSContext, rt: *mut JSRuntime) {
    loop {
        if past_deadline() { break; }
        let mut progressed = drain_jobs_bounded(ctx, rt);
        if with_state(|st| st.pending_sweep) {
            flush_pending_sweep(ctx);
            progressed = true;
        }
        if !progressed { break; }
    }
}

/// Settle completed fetch promises. With wait=true, block for the NEXT
/// single completion, settle it, run its continuations (microtasks +
/// injected-script sweep), then RETURN to the outer scheduler — never
/// loop wait-for-all internally, so timers that become runnable during
/// a continuation are seen by the outer loops immediately (dx1
/// scheduler hold). Deadline expiry settles everything remaining.
/// due_bound bounds the wait by the earliest eligible timer due.
unsafe fn drain_fetch_jobs(ctx: *mut JSContext, rt: *mut JSRuntime, wait: bool, due_bound: Option<Instant>) {
    // Start queued fetches while slots are free; close dispatch at expiry.
    loop {
        let (expired, closed) = with_state(|st| (Instant::now() > st.deadline, st.fetch_closed));
        if expired || closed {
            let q = with_state(|st| st.fetch_queue.pop_front());
            match q {
                Some(q) => settle_fetch(ctx, q.resolve, q.reject, &fetch_error_payload(if closed { "fetch admission closed" } else { "fetch deadline exceeded" })),
                None => break,
            }
            continue;
        }
        let next = with_state(|st| {
            if st.fetch_jobs.len() < MAX_CONCURRENT_FETCH {
                st.fetch_queue.pop_front()
            } else { None }
        });
        match next {
            Some(q) => start_fetch_job(ctx, q.url, q.opts, q.resolve, q.reject),
            None => break,
        }
    }
    // Settle everything already completed.
    let mut settled_any = false;
    loop {
        let got = with_state(|st| match st.fetch_rx.as_ref() {
            Some(rx) => rx.try_recv().ok(),
            None => None,
        });
        match got {
            Some((id, payload)) => {
                let job = with_state(|st| st.fetch_jobs.remove(&id));
                if let Some((resolve, reject)) = job {
                    settle_fetch(ctx, resolve, reject, &payload);
                }
                settled_any = true;
            }
            None => break,
        }
    }
    if settled_any {
        pump_microtasks_and_sweep(ctx, rt);
        return;
    }
    if !wait { return; }
    let pending = with_state(|st| st.fetch_jobs.len() + st.fetch_queue.len());
    if pending == 0 { return; }
    if with_state(|st| Instant::now() > st.deadline) {
        settle_all_fetch_error(ctx, rt);
        return;
    }
    // Block briefly for the NEXT completion, settle exactly that one
    // (recv_timeout CONSUMES the message — never discard it), pump, and
    // return to the outer scheduler checkpoint.
    // Bound the wait by the page deadline AND the earliest pending
    // timer due time (dx1): a timer becoming due during the wait must
    // regain the scheduler at its due boundary, before any later
    // network completion is settled.
    // due_bound is the earliest ELIGIBLE timer due (dx1): callers pass
    // None when timers are capped or not dispatched in this loop
    // (finish_fetch_jobs), so an overdue-but-capped timer can never pin
    // the wait at zero and busy-poll the channel.
    let chunk = {
        let now_i = Instant::now();
        let deadline_left = with_state(|st| st.deadline.saturating_duration_since(now_i));
        let mut c = deadline_left.min(Duration::from_millis(25));
        if let Some(due) = due_bound {
            c = c.min(due.saturating_duration_since(now_i));
        }
        // 1ms floor: a 0ms re-arming timer must not turn the wait into
        // a pure poll; then clamp to the remaining deadline (dx1).
        if c > Duration::ZERO && c < Duration::from_millis(1) { c = Duration::from_millis(1); }
        c.min(deadline_left)
    };
    let t_chunk = Instant::now();
    let woke = with_state(|st| match st.fetch_rx.as_ref() {
        Some(rx) => rx.recv_timeout(chunk).ok(),
        None => None,
    });
    with_state(|st| st.fetch_wait_ms += t_chunk.elapsed().as_millis() as u64);
    if let Some((id, payload)) = woke {
        let job = with_state(|st| st.fetch_jobs.remove(&id));
        if let Some((resolve, reject)) = job {
            settle_fetch(ctx, resolve, reject, &payload);
            pump_microtasks_and_sweep(ctx, rt);
        }
    }
}

/// Deadline settle-all: every pending job/queued fetch resolves with an
/// error payload (the JS shim turns it into a rejection), exactly once.
unsafe fn settle_all_fetch_error(ctx: *mut JSContext, rt: *mut JSRuntime) {
    // Terminal admission closure BEFORE settling: rejection handlers
    // pumped below may attempt follow-up fetches; they must error-settle
    // without launching workers (dx1).
    with_state(|st| st.fetch_closed = true);
    if std::env::var_os("DIXIE_FETCH_TIMING").is_some() {
        eprintln!("[fetch-drain] deadline settle: jobs={:?} queued={}", with_state(|st| st.fetch_jobs.keys().cloned().collect::<Vec<_>>()), with_state(|st| st.fetch_queue.len()));
    }
    let jobs: Vec<(JSValue, JSValue)> = with_state(|st| {
        let mut v: Vec<(JSValue, JSValue)> = st.fetch_jobs.drain().map(|(_, v)| v).collect();
        while let Some(q) = st.fetch_queue.pop_front() { v.push((q.resolve, q.reject)); }
        v
    });
    for (resolve, reject) in jobs {
        settle_fetch(ctx, resolve, reject, &fetch_error_payload("fetch deadline exceeded"));
    }
    pump_microtasks_and_sweep(ctx, rt);
}

/// Bounded final cleanup, distinct from ordinary scheduling: drive
/// pending fetches to quiescence one checkpoint at a time (outer loops
/// still observe timers/deadline between checkpoints), ending with the
/// deadline settle-all when the page deadline passes.
unsafe fn finish_fetch_jobs(ctx: *mut JSContext, rt: *mut JSRuntime) {
    loop {
        drain_fetch_jobs(ctx, rt, false, None);
        pump_microtasks_and_sweep(ctx, rt);
        if !fetches_pending() { break; }
        if with_state(|st| Instant::now() > st.deadline) {
            settle_all_fetch_error(ctx, rt);
            break;
        }
        drain_fetch_jobs(ctx, rt, true, None);
        pump_microtasks_and_sweep(ctx, rt);
    }
}

/// Run timers whose due instant has arrived (or, when force_all, ONE
/// earliest-due group — the virtual-time jump used when no fetches are
/// outstanding; the caller re-evaluates between groups). Deadline is
/// checked between callbacks so
/// repeated short callbacks cannot starve it; unrun timers are freed
/// on expiry. Returns true if any timer ran.
unsafe fn run_due_timers(ctx: *mut JSContext, rt: *mut JSRuntime, force_all: bool) -> bool {
    let now = Instant::now();
    let mut all = with_state(|st| std::mem::take(&mut st.timers));
    if all.is_empty() { return false; }
    all.sort_by_key(|(due, _, _)| *due);
    let mut idx = 0;
    if force_all {
        // Virtual jump advances ONE earliest-due group, then the
        // caller re-evaluates timers/network: callbacks extracted here
        // must not leapfrog fetches or earlier timers that the group
        // itself admits (dx1).
        let first_due = all[0].0;
        while idx < all.len() && all[idx].0 <= first_due { idx += 1; }
    } else {
        while idx < all.len() && all[idx].0 <= now { idx += 1; }
    }
    let future = all.split_off(idx);
    if !future.is_empty() {
        with_state(|st| {
            let mut t = future;
            t.extend(st.timers.drain(..));
            st.timers = t;
        });
    }
    let mut ran = false;
    let mut iter = all.into_iter();
    for (_due, f, args) in iter.by_ref() {
        if with_state(|st| Instant::now() > st.deadline) {
            JS_FreeValue(ctx, f);
            for a in &args { JS_FreeValue(ctx, *a); }
            for (_d2, f2, args2) in iter { JS_FreeValue(ctx, f2); for a in &args2 { JS_FreeValue(ctx, *a); } }
            break;
        }
        let thisv = JS_NewObject(ctx);
        let r = JS_Call(ctx, f, thisv, args.len() as c_int, if args.is_empty() { std::ptr::null() } else { args.as_ptr() });
        if is_error(ctx, r) { let e = exception_string(ctx); with_state(|st| st.errors.push(e)); }
        JS_FreeValue(ctx, r);
        JS_FreeValue(ctx, thisv);
        JS_FreeValue(ctx, f);
        for a in &args { JS_FreeValue(ctx, *a); }
        ran = true;
        pump_microtasks_and_sweep(ctx, rt);
    }
    ran
}

fn earliest_timer_due() -> Option<Instant> {
    with_state(|st| st.timers.iter().map(|t| t.0).min())
}

fn fetches_pending() -> bool {
    with_state(|st| !st.fetch_jobs.is_empty() || !st.fetch_queue.is_empty())
}
unsafe extern "C" fn match_media_fn(ctx: *mut JSContext, _this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    eval_code(ctx, "({matches:false,media:'',addEventListener:function(){},addListener:function(){}})")
}
unsafe extern "C" fn computed_style_fn(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    // Slice: empty style object; layout does real computed style for paint.
    let _ = (argc, argv);
    eval_code(ctx, "({getPropertyValue:function(){return ''}})")
}

fn json_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}
fn json_string(s: &str) -> String {
    let mut out = String::from("\"");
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
    out.push('"');
    out
}

fn set_fn(ctx: *mut JSContext, obj: JSValue, name: &str, func: JSCFunction, len: c_int) {
    unsafe {
        let cn = std::ffi::CString::new(name).unwrap();
        let f = JS_NewCFunction2(ctx, func, cn.as_ptr(), len, 0, 0);
        JS_SetPropertyStr(ctx, obj, cn.as_ptr(), f);
    }
}

const INIT_SCRIPT: &str = include_str!("js_init.js");

#[derive(Clone, Debug)]
pub enum Action {
    Click(String),
    Scroll,
    KeyDown(String),
}

pub struct RunOpts {
    pub timeout_ms: u64,
    pub allow_private: bool,
    pub actions: Vec<Action>,
    /// Per-host bearer credentials (host-pattern, token) resolved by
    /// main.rs from auth.conf. Sent only on same-host-pattern requests;
    /// also seeded into localStorage under each app's known token key.
    pub auth: Vec<(String, String)>,
}

/// Authorization headers for a JS-initiated request URL: first auth entry
/// whose trusted origin matches — HTTPS scheme, default port 443, and
/// host exact-or-subdomain of the pattern (dx1 re-review finding 3).
fn scoped_auth_headers(url: &str, auth: &[(String, String)]) -> Vec<(String, String)> {
    let Ok(u) = net::parse_url(url) else { return vec![] };
    if u.scheme != "https" || u.port != 443 { return vec![]; }
    for (pat, tok) in auth {
        if u.host == *pat || u.host.ends_with(&format!(".{pat}")) {
            return vec![("Authorization".into(), format!("Bearer {tok}"))];
        }
    }
    vec![]
}

fn auth_from_state() -> Vec<(String, String)> {
    STATE.try_with(|s| s.borrow().as_ref().map(|st| st.auth.clone()).unwrap_or_default()).unwrap_or_default()
}

#[derive(Default)]
pub struct Outcome {
    pub console: Vec<String>,
    pub errors: Vec<String>,
    pub executed: usize,
    pub failed: usize,
    pub nav: Option<String>,
    pub fetch_wait_ms: u64,
}

static mut ELEMENT_CLASS_ID: u32 = 0;

pub fn execute(doc: &mut Doc, scripts: &[(String, String)], base_url: &str, opts: &RunOpts) -> Outcome {
    let mut out = Outcome::default();
    // Phase breakdown for DIXIE_TIMING (dx1 speed item 3): setup (runtime
    // + init script), eval loop (incl. loader network waits), actions,
    // timer pump. loader_ms (module/injected fetch time inside eval) is
    // accumulated in PageState.
    let phase_timing = std::env::var_os("DIXIE_TIMING").is_some();
    let t_phase0 = Instant::now();
    debug_assert!(check_jsvalue_abi(), "JSValue ABI mismatch between Rust and C QuickJS");
    unsafe {
        let rt = JS_NewRuntime();
        if rt.is_null() { out.errors.push("JS_NewRuntime failed".into()); return out; }
        let ctx = JS_NewContext(rt);
        if ctx.is_null() { JS_FreeRuntime(rt); out.errors.push("JS_NewContext failed".into()); return out; }

        // register Element class
        let mut cid: u32 = 0;
        let class_id = JS_NewClassID(&mut cid);
        let cname = std::ffi::CString::new("DixieElement").unwrap();
        let def = JSClassDef {
            class_name: cname.as_ptr(),
            finalizer: Some(elem_finalizer),
            gc_mark: None,
            call: None,
            exotic: None,
        };
        JS_NewClass(rt, class_id, &def);
        ELEMENT_CLASS_ID = class_id;

        let deadline = Instant::now() + Duration::from_millis(opts.timeout_ms.max(1));
        // scripts already in the document belong to main.rs's collection step;
        // the injection sweep must only ever run scripts JS creates afterwards
        let pre_scripts: HashSet<usize> = doc.query_all("script", doc.root).into_iter().collect();
        // Seed app token keys in localStorage so SPA boot guards that read
        // storage (instead of relying on the Authorization header) see the
        // session. Keys are the apps' documented storage names.
        let mut seed_store: HashMap<String, String> = HashMap::new();
        if let Ok(base) = net::parse_url(base_url) {
            for (pat, tok) in &opts.auth {
                if base.scheme == "https" && base.port == 443 && (base.host == *pat || base.host.ends_with(&format!(".{pat}"))) {
                    match pat.as_str() {
                        "jobsift.app" => { seed_store.insert("jobsift_token".into(), tok.clone()); }
                        "thriveos.pro" => { seed_store.insert("thriveos_client_token".into(), tok.clone()); }
                        _ => {}
                    }
                }
            }
        }
        STATE.with(|s| {
            *s.borrow_mut() = Some(Box::new(PageState {
                doc: doc as *mut Doc,
                base_url: base_url.to_string(),
                console: vec![],
                errors: vec![],
                listeners: HashMap::new(),
                styles: HashMap::new(),
                datasets: HashMap::new(),
                elements: HashMap::new(),
                timers: vec![],
                store: seed_store,
                auth: opts.auth.clone(),
                loader_ms: 0,
                nav: None,
                deadline,
                allow_private: opts.allow_private,
                element_class: class_id,
                pre_scripts,
                in_sweep: false,
                inj_executed: 0,
                inj_failed: 0,
                inj_label: 0,
                doc_listeners: HashMap::new(),
                win_listeners: HashMap::new(),
                doc_obj: UNDEFINED,
                pending_sweep: false,
                fetch_jobs: HashMap::new(),
                fetch_queue: std::collections::VecDeque::new(),
                fetch_tx: None,
                fetch_rx: None,
                fetch_next_id: 0,
                fetch_budget: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(64 << 20)),
                fetch_wait_ms: 0,
                fetch_closed: false,
                fetch_alive: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            }));
        });
        JS_SetInterruptHandler(rt, Some(interrupt), std::ptr::null_mut());

        let global = JS_GetGlobalObject(ctx);
        // console
        let console_obj = JS_NewObject(ctx);
        set_fn(ctx, console_obj, "log", console_log, 0);
        set_fn(ctx, console_obj, "warn", console_log, 0);
        set_fn(ctx, console_obj, "error", console_log, 0);
        set_fn(ctx, console_obj, "info", console_log, 0);
        {
            let n = std::ffi::CString::new("console").unwrap();
            JS_SetPropertyStr(ctx, global, n.as_ptr(), console_obj);
        }
        set_fn(ctx, global, "setTimeout", set_timeout_fn, 1);
        set_fn(ctx, global, "setInterval", set_timeout_fn, 1);
        set_fn(ctx, global, "__dixieFetch", fetch_sync, 1);
        set_fn(ctx, global, "__dixieFetchAsync", fetch_async, 1);
        set_fn(ctx, global, "__storeGet", store_get, 1);
        set_fn(ctx, global, "__storeSet", store_set, 2);
        set_fn(ctx, global, "__storeRemove", store_remove, 1);
        set_fn(ctx, global, "__dixieSecureRandom", secure_random_bytes, 1);
        set_fn(ctx, global, "matchMedia", match_media_fn, 1);
        set_fn(ctx, global, "addEventListener", win_add_listener, 2);
        set_fn(ctx, global, "removeEventListener", win_remove_listener, 2);
        set_fn(ctx, global, "getComputedStyle", computed_style_fn, 1);
        // navigator / location
        let nav = JS_NewObject(ctx);
        {
            let ua = std::ffi::CString::new("userAgent").unwrap();
            JS_SetPropertyStr(ctx, nav, ua.as_ptr(), new_string(ctx, "Dixie/1.0 (Rust; QuickJS)"));
            let n = std::ffi::CString::new("navigator").unwrap();
            JS_SetPropertyStr(ctx, global, n.as_ptr(), nav);
        }
        let loc = JS_NewObject(ctx);
        {
            let mut set = |k: &str, v: JSValue| {
                let n = std::ffi::CString::new(k).unwrap();
                JS_SetPropertyStr(ctx, loc, n.as_ptr(), v);
            };
            set("href", new_string(ctx, base_url));
            if let Ok(u) = net::parse_url(base_url) {
                let default_port = (u.scheme == "https" && u.port == 443) || (u.scheme == "http" && u.port == 80);
                let hostport = if u.explicit_port || !default_port { format!("{}:{}", u.host, u.port) } else { u.host.clone() };
                let origin = if u.explicit_port || !default_port { format!("{}://{}:{}", u.scheme, u.host, u.port) } else { format!("{}://{}", u.scheme, u.host) };
                let (pathname, search) = match u.path_query.split_once('?') { Some((p, q)) => (p.to_string(), format!("?{q}")), None => (u.path_query.clone(), String::new()) };
                let hash = base_url.find('#').map(|i| base_url[i..].to_string()).unwrap_or_default();
                set("origin", new_string(ctx, &origin));
                set("protocol", new_string(ctx, &format!("{}:", u.scheme)));
                set("host", new_string(ctx, &hostport));
                set("hostname", new_string(ctx, &u.host));
                let port_s = if u.explicit_port || !default_port { u.port.to_string() } else { String::new() };
                set("port", new_string(ctx, &port_s));
                set("pathname", new_string(ctx, &pathname));
                set("search", new_string(ctx, &search));
                set("hash", new_string(ctx, &hash));
                set("domain", new_string(ctx, &u.host));
            }
            let n = std::ffi::CString::new("location").unwrap();
            JS_SetPropertyStr(ctx, global, n.as_ptr(), JS_DupValue(ctx, loc));
        }
        // document
        let document = JS_NewObject(ctx);
        set_fn(ctx, document, "getElementById", doc_get_by_id, 1);
        set_fn(ctx, document, "addEventListener", doc_add_listener, 2);
        set_fn(ctx, document, "removeEventListener", doc_remove_listener, 2);
        define_getset(ctx, document, "head", doc_get_head, None);
        set_fn(ctx, document, "querySelectorAll", doc_query_all, 1);
        set_fn(ctx, document, "querySelector", doc_query_one, 1);
        set_fn(ctx, document, "getElementsByTagName", doc_get_elements_by_tag_name, 1);
        set_fn(ctx, document, "getElementsByClassName", doc_get_elements_by_class_name, 1);
        set_fn(ctx, document, "getElementsByName", doc_get_elements_by_name, 1);
        set_fn(ctx, document, "createElement", doc_create_element, 1);
        set_fn(ctx, document, "createTextNode", doc_create_text, 1);
        set_fn(ctx, document, "createComment", doc_create_comment, 1);
        set_fn(ctx, document, "appendChild", elem_append_child, 1);
        set_fn(ctx, document, "removeChild", elem_remove_child, 1);
        set_fn(ctx, document, "insertBefore", elem_insert_before, 2);
        set_fn(ctx, document, "replaceChild", elem_replace_child, 2);
        set_fn(ctx, document, "contains", elem_contains, 1);
        define_getset(ctx, document, "nodeType", get_node_type, None);
        define_getset(ctx, document, "nodeName", get_node_name, None);
        define_getset(ctx, document, "childNodes", get_child_nodes, None);
        define_getset(ctx, document, "children", get_children, None);
        define_getset(ctx, document, "firstChild", get_first_child, None);
        define_getset(ctx, document, "lastChild", get_last_child, None);
        define_getset(ctx, document, "title", doc_get_title, Some(doc_set_title));
        define_getset(ctx, document, "body", doc_get_body, None);
        define_getset(ctx, document, "documentElement", doc_get_root_el, None);
        define_getset(ctx, document, "cookie", doc_get_cookie, None);
        define_getset(ctx, document, "readyState", doc_get_ready_state, None);
        define_getset(ctx, document, "defaultView", doc_get_default_view, None);
        define_getset(ctx, document, "currentScript", doc_get_current_script, None);
        {
            let n = std::ffi::CString::new("location").unwrap();
            JS_SetPropertyStr(ctx, document, n.as_ptr(), loc);
        }
        {
            let n = std::ffi::CString::new("URL").unwrap();
            JS_SetPropertyStr(ctx, document, n.as_ptr(), new_string(ctx, base_url));
            let n = std::ffi::CString::new("documentURI").unwrap();
            JS_SetPropertyStr(ctx, document, n.as_ptr(), new_string(ctx, base_url));
            let n = std::ffi::CString::new("referrer").unwrap();
            JS_SetPropertyStr(ctx, document, n.as_ptr(), new_string(ctx, ""));
        }
        with_state(|st| st.doc_obj = JS_DupValue(ctx, document));
        {
            let n = std::ffi::CString::new("document").unwrap();
            JS_SetPropertyStr(ctx, global, n.as_ptr(), document);
        }
        JS_FreeValue(ctx, global);

        // element prototype-ish: define methods per instance in make_element via define on prototype object:
        // (Instances get methods through a shared prototype set by init script below.)
        let init_r = eval_code(ctx, INIT_SCRIPT);
        if is_error(ctx, init_r) { let e = exception_string(ctx); with_state(|st| st.errors.push(format!("init: {e}"))); }
        JS_FreeValue(ctx, init_r);
        // Wire the JS HTMLElement prototype onto our JSClass so wrapper objects
        // satisfy `instanceof HTMLElement/Element/Node` and inherit methods.
        {
            let g = JS_GetGlobalObject(ctx);
            let pn = std::ffi::CString::new("__dixieElementProto").unwrap();
            let proto = JS_GetPropertyStr(ctx, g, pn.as_ptr());
            JS_FreeValue(ctx, g);
            if !is_undefined(proto) && !is_null(proto) {
                JS_SetClassProto(ctx, class_id, proto);
            } else {
                JS_FreeValue(ctx, proto);
            }
        }
        let t_setup = t_phase0.elapsed().as_millis();
        let t_eval_start = Instant::now();

        // ES module support: the loader pair is registered only when a module
        // script is present, before any evaluation (classic pages untouched).
        let cache_primed = MODULE_CACHE.try_with(|c| !c.borrow().is_empty()).unwrap_or(false);
        if scripts.iter().any(|(_, l)| l.starts_with("module:")) || cache_primed {
            JS_SetModuleLoaderFunc(rt, Some(module_normalize), Some(module_loader), std::ptr::null_mut());
        }

        // script execution in document order
        for (src_text, label) in scripts {
            if std::env::var("DIXIE_DEBUG").is_ok() { eprintln!("[js] eval {} len={} code={:?}", label, src_text.len(), src_text); }
            // "module:<url>" labels an ES module entry; the remainder is the
            // module's own URL (filename and import base).
            let r = match label.strip_prefix("module:") {
                Some(url) => eval_module(ctx, src_text, url),
                None => eval_code(ctx, src_text),
            };
            if is_error(ctx, r) {
                let e = exception_string(ctx);
                out.failed += 1;
                with_state(|st| st.errors.push(format!("{label}: {e}")));
            } else {
                out.executed += 1;
            }
            JS_FreeValue(ctx, r);
            pump_microtasks_and_sweep(ctx, rt);
            drain_fetch_jobs(ctx, rt, false, None);
        }
        fire_lifecycle_events(ctx);
        pump_microtasks_and_sweep(ctx, rt);

        let t_eval = t_eval_start.elapsed().as_millis();
        let t_actions_start = Instant::now();
        // Pre-action quiescence (dx1): settle pending fetches before
        // actions, but run already-pending timers BEFORE any blocking
        // wait on fetches so a due timer is never delayed to the deadline.
        {
            let mut timer_rounds = 0u32;
            let mut timers_capped = false;
            loop {
                if Instant::now() > deadline { break; }
                drain_fetch_jobs(ctx, rt, false, None);
                pump_microtasks_and_sweep(ctx, rt);
                if !fetches_pending() { break; }
                if !timers_capped && run_due_timers(ctx, rt, false) {
                    timer_rounds += 1;
                    // Cap stops TIMERS, never the wait (dx2): actions must
                    // still run only after fetch quiescence/deadline.
                    if timer_rounds > 100 { timers_capped = true; }
                }
                drain_fetch_jobs(ctx, rt, true, if timers_capped { None } else { earliest_timer_due() });
                pump_microtasks_and_sweep(ctx, rt);
            }
        }

        // actions (click selectors)
        for action in &opts.actions {
            match action {
                Action::Click(sel) => {
                    let hits = with_state(|st| st.doc().query_all(sel, st.doc().root));
                    if let Some(&h) = hits.first() { dispatch_click(ctx, h); }
                    drain_jobs_bounded(ctx, rt);
                }
                Action::Scroll => {
                    dispatch_scroll(ctx);
                    drain_jobs_bounded(ctx, rt);
                }
                Action::KeyDown(k) => {
                    dispatch_keydown(ctx, k);
                    drain_jobs_bounded(ctx, rt);
                }
            }
        }

        flush_pending_sweep(ctx);
        let t_actions = t_actions_start.elapsed().as_millis();
        let t_pump_start = Instant::now();

        // timer pump (timeouts + one round of intervals), bounded by deadline & rounds.
        // Due timers run BEFORE any blocking wait on fetches (dx1 ordering).
        {
            let mut timer_rounds = 0u32;
            let mut timers_capped = false;
            loop {
                if Instant::now() > deadline { break; }
                drain_fetch_jobs(ctx, rt, false, None);
                pump_microtasks_and_sweep(ctx, rt);
                if !timers_capped && run_due_timers(ctx, rt, false) {
                    timer_rounds += 1;
                    if timer_rounds > 100 { timers_capped = true; }
                    if fetches_pending() {
                        // Block briefly between timer rounds while network
                        // work is outstanding: re-arming 0ms timers cannot
                        // busy-spin, and their count stays bounded by the
                        // wait slice, not the fetch duration (dx2).
                        drain_fetch_jobs(ctx, rt, true, if timers_capped { None } else { earliest_timer_due() });
                        pump_microtasks_and_sweep(ctx, rt);
                    }
                    continue;
                }
                if fetches_pending() {
                    drain_fetch_jobs(ctx, rt, true, if timers_capped { None } else { earliest_timer_due() });
                    pump_microtasks_and_sweep(ctx, rt);
                    continue;
                }
                if !timers_capped && !with_state(|st| st.timers.is_empty()) {
                    // Virtual-time jump: no fetches outstanding, advance
                    // ONE earliest-due timer group regardless of delay
                    // (pre-existing pump semantics), then re-evaluate.
                    run_due_timers(ctx, rt, true);
                    timer_rounds += 1;
                    if timer_rounds > 100 { timers_capped = true; }
                    continue;
                }
                break;
            }
        }

        // Final phase: alternate bounded fetch cleanup with
        // single-group timer runs until quiescent, so timers scheduled
        // by fetch continuations — and fetches those timers admit —
        // are always pumped before teardown (never run fresh callbacks
        // unconditionally after cleanup). If the round limit still
        // leaves admitted fetches unsettled, report truncation and
        // settle-close admission; unrun timers are dropped silently
        // (pre-existing semantics, freed at teardown).
        for _round in 0..100 {
            finish_fetch_jobs(ctx, rt);
            pump_microtasks_and_sweep(ctx, rt);
            if !with_state(|st| st.timers.is_empty()) {
                run_due_timers(ctx, rt, true);
                pump_microtasks_and_sweep(ctx, rt);
                continue;
            }
            if !fetches_pending() { break; }
        }
        if fetches_pending() {
            with_state(|st| st.errors.push("scheduler: round limit reached with admitted fetches unsettled; truncated".to_string()));
            settle_all_fetch_error(ctx, rt);
            drain_fetch_jobs(ctx, rt, false, None);
            pump_microtasks_and_sweep(ctx, rt);
            if fetches_pending() { settle_all_fetch_error(ctx, rt); }
        }

        if phase_timing {
            let loader_ms = with_state(|st| st.loader_ms);
            let fetch_wait_ms = with_state(|st| st.fetch_wait_ms);
            eprintln!("[timing] js phases setup={}ms eval={}ms (loader={}ms) fetch_wait={}ms actions={}ms pump={}ms", t_setup, t_eval, loader_ms, fetch_wait_ms, t_actions, t_pump_start.elapsed().as_millis());
        }
        // Account for fetch workers (dx1): wait - bounded - for detached
        // workers to actually finish; distinguish finished from a
        // wait that expired. Workers self-bound via opts.deadline, so
        // this normally exits immediately; a still-running worker is
        // recorded instead of silently abandoned past teardown.
        {
            let alive = with_state(|st| st.fetch_alive.clone());
            let grace_end = Instant::now() + Duration::from_millis(500);
            while alive.load(std::sync::atomic::Ordering::SeqCst) > 0 && Instant::now() < grace_end {
                std::thread::sleep(Duration::from_millis(5));
            }
            let left = alive.load(std::sync::atomic::Ordering::SeqCst);
            if left > 0 {
                with_state(|st| st.errors.push(format!("{left} fetch worker(s) still running at teardown")));
            }
        }
        let (console, errors, nav, inj_executed, inj_failed) = STATE.with(|s| {
            let b = s.borrow_mut();
            match b.as_ref() {
                Some(st) => (st.console.clone(), st.errors.iter().filter(|e| !e.is_empty()).cloned().collect::<Vec<_>>(), st.nav.clone(), st.inj_executed, st.inj_failed),
                None => (vec![], vec![], None, 0, 0),
            }
        });
        out.console = console;
        out.errors = errors;
        out.nav = nav;
        // injected-script execution counts toward the same totals as collected scripts
        out.executed += inj_executed;
        out.failed += inj_failed;
        out.fetch_wait_ms = with_state(|st| st.fetch_wait_ms);

        // release stored listener/timer refs before context teardown
        let stored: Vec<JSValue> = STATE.with(|s| {
            let mut b = s.borrow_mut();
            let mut vals: Vec<JSValue> = Vec::new();
            if let Some(st) = b.as_mut() {
                for (_, vec) in st.listeners.drain() { vals.extend(vec); }
                for (_, vec) in st.doc_listeners.drain() { vals.extend(vec); }
                for (_, vec) in st.win_listeners.drain() { vals.extend(vec); }
                for (_, v) in st.styles.drain() { vals.push(v); }
                for (_, v) in st.datasets.drain() { vals.push(v); }
                for (_, v) in st.elements.drain() { vals.push(v); }
                vals.push(st.doc_obj);
                for (_, (resolve, reject)) in st.fetch_jobs.drain() { vals.push(resolve); vals.push(reject); }
                for q in st.fetch_queue.drain(..) { vals.push(q.resolve); vals.push(q.reject); }
                let timers: Vec<(std::time::Instant, JSValue, Vec<JSValue>)> = std::mem::take(&mut st.timers);
                for (_due, f, args) in timers { vals.push(f); vals.extend(args); }
            }
            vals
        });
        for v in stored { JS_FreeValue(ctx, v); }

        STATE.with(|s| { *s.borrow_mut() = None; });
        MODULE_CACHE.with(|c| c.borrow_mut().clear());
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_specifiers() {
        assert!(is_bare_specifier("react"));
        assert!(is_bare_specifier("lodash/merge"));
        assert!(!is_bare_specifier("./util.js"));
        assert!(!is_bare_specifier("../up.js"));
        assert!(!is_bare_specifier("/root.js"));
        assert!(!is_bare_specifier("//cdn.example.com/x.js"));
        assert!(!is_bare_specifier("https://cdn.example.com/x.js"));
        assert!(!is_bare_specifier("data:text/plain,x"));
        assert!(!is_bare_specifier(""));
        assert!(!is_bare_specifier("  "));
    }

    #[test]
    fn module_specifier_resolution() {
        let base = "https://example.com/a/b.js";
        assert_eq!(resolve_module_specifier(base, "./c.js").unwrap(), "https://example.com/a/c.js");
        assert_eq!(resolve_module_specifier(base, "../d.js").unwrap(), "https://example.com/d.js");
        assert_eq!(resolve_module_specifier(base, "/e.js").unwrap(), "https://example.com/e.js");
        assert_eq!(resolve_module_specifier(base, "https://cdn.x.org/f.js").unwrap(), "https://cdn.x.org/f.js");
        let err = resolve_module_specifier(base, "react").unwrap_err();
        assert!(err.contains("react"), "err: {err}");
    }

    #[test]
    fn module_entry_executes() {
        // A module entry with no imports runs without any network access and
        // mutates the DOM like a classic script.
        let mut doc = crate::dom::parse_html("<html><body><div id=\"t\">x</div></body></html>");
        let scripts = vec![
            ("const el = document.getElementById('t'); el.textContent = 'mod ok'; export const a = 1;".to_string(),
             "module:https://example.com/m.js".to_string()),
        ];
        let out = execute(&mut doc, &scripts, "https://example.com/", &RunOpts { timeout_ms: 2000, allow_private: false, actions: vec![], auth: vec![] });
        assert_eq!(out.executed, 1);
        assert_eq!(out.failed, 0);
        assert!(doc.text_content(doc.root).contains("mod ok"), "module should run and mutate the DOM");
    }

    #[test]
    fn module_bare_import_fails_cleanly() {
        // "react" is a bare specifier: normalize fails before any fetch, so
        // this is network-free and must be recorded as a clean module error.
        let mut doc = crate::dom::parse_html("<html><body></body></html>");
        let scripts = vec![
            ("import R from \"react\";".to_string(), "module:https://example.com/m.js".to_string()),
        ];
        let out = execute(&mut doc, &scripts, "https://example.com/", &RunOpts { timeout_ms: 2000, allow_private: false, actions: vec![], auth: vec![] });
        assert_eq!(out.executed, 0);
        assert_eq!(out.failed, 1);
        assert!(out.errors.iter().any(|e| e.contains("react")), "errors: {:?}", out.errors);
    }

    #[test]
    fn module_relative_import_fetch_failure_is_clean() {
        // A loopback URL is SSRF-denied by default without touching the
        // network, so the loader's fetch failure path is exercised end to
        // end and recorded cleanly.
        let mut doc = crate::dom::parse_html("<html><body></body></html>");
        let scripts = vec![
            ("import { x } from \"./n.js\"; console.log(x);".to_string(), "module:https://127.0.0.1:9/m.js".to_string()),
        ];
        let out = execute(&mut doc, &scripts, "https://127.0.0.1:9/", &RunOpts { timeout_ms: 2000, allow_private: false, actions: vec![], auth: vec![] });
        assert_eq!(out.executed, 0);
        assert_eq!(out.failed, 1);
        assert!(out.errors.iter().any(|e| e.contains("could not load module")), "errors: {:?}", out.errors);
    }

    #[test]
    fn jsvalue_abi_matches_c_side() {
        assert_eq!(std::mem::size_of::<JSValue>(), unsafe { super::dixie_jsvalue_size });
        assert!(super::check_jsvalue_abi(), "JSValue size/encoding mismatch vs C QuickJS");
    }

    #[test]
    fn injected_append_child_executes() {
        // A script appended into the live tree by JS runs and mutates the DOM.
        let mut doc = crate::dom::parse_html("<html><body><div id=\"t\">x</div></body></html>");
        let code = "var s=document.createElement('script'); s.textContent=\"document.getElementById('t').textContent='injected ok';\"; document.body.appendChild(s);";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let out = execute(&mut doc, &scripts, "https://example.com/", &RunOpts { timeout_ms: 2000, allow_private: false, actions: vec![], auth: vec![] });
        assert_eq!(out.failed, 0);
        assert_eq!(out.executed, 2, "main script + injected script");
        assert!(doc.text_content(doc.root).contains("injected ok"), "injected script should mutate the DOM");
    }

    #[test]
    fn injected_inner_html_executes() {
        // innerHTML parsing a <script> into a connected node executes it.
        let mut doc = crate::dom::parse_html("<html><head><title>base</title></head><body></body></html>");
        let code = "var d=document.createElement('div'); document.body.appendChild(d); d.innerHTML=\"<script>document.title='inj ok';</script>\";";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let out = execute(&mut doc, &scripts, "https://example.com/", &RunOpts { timeout_ms: 2000, allow_private: false, actions: vec![], auth: vec![] });
        assert_eq!(out.failed, 0);
        assert_eq!(out.executed, 2, "main script + injected script");
        assert_eq!(doc.title(), "inj ok");
    }

    #[test]
    fn injected_external_src_ssrf_denied_cleanly() {
        // A loopback src is SSRF-denied before any connection: recorded as a
        // clean error, no crash, and the main script still counts.
        let mut doc = crate::dom::parse_html("<html><body></body></html>");
        let code = "var s=document.createElement('script'); s.src='https://127.0.0.1:9/x.js'; document.body.appendChild(s);";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let out = execute(&mut doc, &scripts, "https://example.com/", &RunOpts { timeout_ms: 2000, allow_private: false, actions: vec![], auth: vec![] });
        assert_eq!(out.executed, 1, "only the main script");
        assert_eq!(out.failed, 1, "injected fetch failure counted");
        assert!(out.errors.iter().any(|e| e.contains("injected script fetch") && e.contains("SSRF_BLOCKED")), "errors: {:?}", out.errors);
    }

    #[test]
    fn injected_ldjson_script_does_not_execute() {
        // Same filter rules as main.rs's collection step: ld+json never runs.
        let mut doc = crate::dom::parse_html("<html><body></body></html>");
        let code = "var s=document.createElement('script'); s.setAttribute('type','application/ld+json'); s.textContent='throw new Error(\"ldjson ran\")'; document.body.appendChild(s);";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let out = execute(&mut doc, &scripts, "https://example.com/", &RunOpts { timeout_ms: 2000, allow_private: false, actions: vec![], auth: vec![] });
        assert_eq!(out.executed, 1, "main script only");
        assert_eq!(out.failed, 0);
        assert!(out.errors.iter().all(|e| !e.contains("ldjson ran")), "errors: {:?}", out.errors);
    }

    #[test]
    fn injected_script_loop_hits_cap() {
        // Each injected script appends another: the sweep must terminate at
        // the 20-round cap and record an error entry instead of spinning.
        let mut doc = crate::dom::parse_html("<html><body></body></html>");
        let code = "globalThis.C = \"var s=document.createElement('script'); s.textContent=globalThis.C; document.body.appendChild(s);\"; var s=document.createElement('script'); s.textContent=globalThis.C; document.body.appendChild(s);";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let out = execute(&mut doc, &scripts, "https://example.com/", &RunOpts { timeout_ms: 2000, allow_private: false, actions: vec![], auth: vec![] });
        assert!(out.errors.iter().any(|e| e.contains("exceeded 20 rounds")), "errors: {:?}", out.errors);
    }

    #[test]
    fn click_bubbles_to_document_listener() {
        let mut doc = crate::dom::parse_html("<html><head><title>base</title></head><body><div id=\"l\">x</div></body></html>");
        let code = "document.addEventListener('click', function(){ document.title='bubbled'; }); document.getElementById('l').click();";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let out = execute(&mut doc, &scripts, "https://example.com/", &RunOpts { timeout_ms: 2000, allow_private: false, actions: vec![], auth: vec![] });
        assert_eq!(out.failed, 0, "errors: {:?}", out.errors);
        assert_eq!(doc.title(), "bubbled");
    }

    #[test]
    fn stop_propagation_blocks_document_listener() {
        let mut doc = crate::dom::parse_html("<html><head><title>base</title></head><body><div id=\"l\">x</div></body></html>");
        let code = "var el=document.getElementById('l'); el.addEventListener('click', function(e){ e.stopPropagation(); document.title='elem ran'; }); document.addEventListener('click', function(){ document.title='doc ran'; }); el.click();";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let out = execute(&mut doc, &scripts, "https://example.com/", &RunOpts { timeout_ms: 2000, allow_private: false, actions: vec![], auth: vec![] });
        assert_eq!(out.failed, 0, "errors: {:?}", out.errors);
        assert_eq!(doc.title(), "elem ran");
    }

    #[test]
    fn scroll_action_fires_doc_and_window() {
        let mut doc = crate::dom::parse_html("<html><head><title>base</title></head><body></body></html>");
        let code = "document.addEventListener('scroll', function(){ document.title='doc scrolled'; }); window.addEventListener('scroll', function(){ document.body.setAttribute('data-scrolled','1'); });";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let _out = execute(&mut doc, &scripts, "https://example.com/", &RunOpts { timeout_ms: 2000, allow_private: false, actions: vec![Action::Scroll], auth: vec![] });
        assert_eq!(doc.title(), "doc scrolled");
        let body = doc.find_first("body").expect("body");
        assert_eq!(doc.nodes[body].attr("data-scrolled"), Some("1"));
    }

    #[test]
    fn keydown_action_reaches_window_listener() {
        let mut doc = crate::dom::parse_html("<html><head><title>base</title></head><body></body></html>");
        let code = "window.addEventListener('keydown', function(e){ if(e.key==='Enter'){ document.title='enter hit'; } });";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let _out = execute(&mut doc, &scripts, "https://example.com/", &RunOpts { timeout_ms: 2000, allow_private: false, actions: vec![Action::KeyDown("Enter".to_string())], auth: vec![] });
        assert_eq!(doc.title(), "enter hit");
    }

    fn serve_local(delay_ms: u64) -> String {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            listener.set_nonblocking(true).ok();
            let end = Instant::now() + Duration::from_secs(10);
            while Instant::now() < end {
                match listener.accept() {
                    Ok((mut s, _)) => {
                        s.set_nonblocking(false).ok();
                        s.set_read_timeout(Some(Duration::from_secs(2))).ok();
                        if delay_ms > 0 { std::thread::sleep(Duration::from_millis(delay_ms)); }
                        let mut buf = [0u8; 2048];
                        let _ = s.read(&mut buf);
                        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(5)),
                    Err(_) => break,
                }
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    #[test]
    fn fetch_spawn_failure_rejects_and_recovers() {
        // dx1 finding 2: spawn refusal must settle immediately (no
        // stranded job) and release the slot for later fetches.
        FAIL_FETCH_SPAWNER.with(|f| f.set(true));
        let mut doc = crate::dom::parse_html("<html><body><div id=\"t\">x</div></body></html>");
        let code = "fetch('http://127.0.0.1:9/api').then(()=>{document.getElementById('t').textContent='OK'}).catch(e=>{document.getElementById('t').textContent='REJ:'+e.message})";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let _out = execute(&mut doc, &scripts, "http://127.0.0.1/", &RunOpts { timeout_ms: 3000, allow_private: true, actions: vec![], auth: vec![] });
        FAIL_FETCH_SPAWNER.with(|f| f.set(false));
        let txt = doc.text_content(doc.root);
        assert!(txt.contains("REJ:") && txt.contains("spawn"), "spawn failure must reject with spawn error, got: {txt}");
        // Slot released: a later fetch proceeds to real network attempt
        // (closed port -> connect error, NOT spawn error).
        let mut doc2 = crate::dom::parse_html("<html><body><div id=\"t\">x</div></body></html>");
        let _out2 = execute(&mut doc2, &scripts, "http://127.0.0.1/", &RunOpts { timeout_ms: 3000, allow_private: true, actions: vec![], auth: vec![] });
        let txt2 = doc2.text_content(doc2.root);
        assert!(txt2.contains("REJ:") && !txt2.contains("spawn"), "second fetch must reach network, got: {txt2}");
    }

    #[test]
    fn fetch_continuation_injected_script_is_swept() {
        // dx1 finding 3: a fetch continuation that appends a script must
        // have that script swept before actions/final extraction.
        let base = serve_local(0);
        let mut doc = crate::dom::parse_html("<html><head></head><body><div id=\"t\">before</div></body></html>");
        let code = "fetch('/api').then(()=>{ const s=document.createElement('script'); s.textContent=\"document.getElementById('t').textContent='SWEPT'\"; document.head.appendChild(s); });";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let _out = execute(&mut doc, &scripts, &format!("{base}/"), &RunOpts { timeout_ms: 5000, allow_private: true, actions: vec![], auth: vec![] });
        let txt = doc.text_content(doc.root);
        assert!(txt.contains("SWEPT"), "injected script from fetch continuation must execute, got: {txt}");
    }

    #[test]
    fn timer_runs_before_pending_fetch_settles() {
        // dx1 ordering: a due timer must not be delayed behind a
        // wait-for-all-fetches to the page deadline.
        let base = serve_local(400);
        let mut doc = crate::dom::parse_html("<html><body><div id=\"t\">x</div></body></html>");
        let code = "globalThis.__o=[]; fetch('/api').then(()=>{__o.push('fetch'); document.getElementById('t').textContent=__o.join(',');}); setTimeout(()=>{__o.push('timer'); document.getElementById('t').textContent=__o.join(',');},0);";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let _out = execute(&mut doc, &scripts, &format!("{base}/"), &RunOpts { timeout_ms: 5000, allow_private: true, actions: vec![], auth: vec![] });
        let txt = doc.text_content(doc.root);
        assert!(txt.contains("timer,fetch"), "timer must run before slow fetch settles, got: {txt}");
    }

    #[test]
    fn timer_runs_while_slow_fetch_pending_latched() {
        // dx1 deterministic case: /fast completes and its continuation
        // schedules a timer; /slow is held on a latch that ONLY the
        // timer releases (via /signal). The slow handler records that
        // it observed the signal before its failsafe expired, so a
        // scheduler that merely outlives the window cannot pass.
        use std::io::{Read as _, Write as _};
        use std::sync::{Arc, Condvar, Mutex};
        use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
        let latch = Arc::new((Mutex::new(false), Condvar::new()));
        let signal_seen = Arc::new(AtomicBool::new(false));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).ok();
        let latch2 = latch.clone();
        let seen2 = signal_seen.clone();
        std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(10);
            while Instant::now() < end {
                match listener.accept() {
                    Ok((mut s, _)) => {
                        let latch3 = latch2.clone();
                        let seen3 = seen2.clone();
                        std::thread::spawn(move || {
                        s.set_nonblocking(false).ok();
                        s.set_read_timeout(Some(Duration::from_secs(2))).ok();
                        let mut buf = [0u8; 4096];
                        let n = s.read(&mut buf).unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]).to_string();
                        if req.contains("/signal") {
                            let (m, c) = &*latch3;
                            *m.lock().unwrap() = true;
                            c.notify_all();
                        } else if req.contains("/slow") {
                            let (m, c) = &*latch3;
                            let mut g = m.lock().unwrap();
                            let dl = Instant::now() + Duration::from_secs(3);
                            while !*g && Instant::now() < dl {
                                g = c.wait_timeout(g, Duration::from_millis(100)).unwrap().0;
                            }
                            if *g { seen3.store(true, AtomicOrdering::SeqCst); }
                        }
                        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
                        });
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(5)),
                    Err(_) => break,
                }
            }
        });
        let mut doc = crate::dom::parse_html("<html><body><div id=\"t\">x</div></body></html>");
        let code = "globalThis.__o=[]; fetch('/fast').then(()=>{__o.push('fetch1'); setTimeout(()=>{__o.push('timer'); document.getElementById('t').textContent=__o.join(','); fetch('/signal');},0);}); fetch('/slow').then(()=>{__o.push('fetch2'); document.getElementById('t').textContent=__o.join(',');});";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let base = format!("http://127.0.0.1:{port}/");
        let _out = execute(&mut doc, &scripts, &base, &RunOpts { timeout_ms: 8000, allow_private: true, actions: vec![], auth: vec![] });
        let txt = doc.text_content(doc.root);
        assert!(txt.contains("fetch1,timer,fetch2"), "timer must run while /slow still pending, got: {txt}");
        assert!(signal_seen.load(AtomicOrdering::SeqCst), "/slow must have been released by /signal, not its failsafe timeout");
    }

    #[test]
    fn rearming_timer_count_bounded_while_fetch_pending() {
        // dx2 (i): self-re-arming 0ms timer during a slow fetch must
        // not busy-spin; callback count stays bounded by wait slices.
        let base = serve_local(400);
        let mut doc = crate::dom::parse_html("<html><body><div id=\"t\">x</div></body></html>");
        let code = "let n=0; const tick=()=>{ n++; document.getElementById('t').textContent='n='+n; setTimeout(tick,0); }; setTimeout(tick,0); fetch('/api').then(()=>{});";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let _out = execute(&mut doc, &scripts, &format!("{base}/"), &RunOpts { timeout_ms: 8000, allow_private: true, actions: vec![], auth: vec![] });
        let txt = doc.text_content(doc.root);
        let n: u64 = txt.trim().trim_start_matches("n=").parse().unwrap_or(0);
        // Bounded by the round caps (pre-action 100 + pump 100 + final
        // phase groups 100), not by fetch latency: once capped, timers
        // stop while the scheduler keeps waiting on the fetch.
        assert!(n > 0 && n < 350, "re-arming timer count must be bounded, got n={n} ({txt})");
    }

    #[test]
    fn long_timer_runs_after_fast_fetch() {
        // dx2 (iii): setTimeout(fn,1000) vs ~50ms fetch -> fetch first,
        // then the timer runs (virtual jump when nothing is pending).
        let base = serve_local(50);
        let mut doc = crate::dom::parse_html("<html><body><div id=\"t\">x</div></body></html>");
        let code = "globalThis.__o=[]; fetch('/api').then(()=>{__o.push('fetch'); document.getElementById('t').textContent=__o.join(',');}); setTimeout(()=>{__o.push('timer'); document.getElementById('t').textContent=__o.join(',');},1000);";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let t0 = Instant::now();
        let _out = execute(&mut doc, &scripts, &format!("{base}/"), &RunOpts { timeout_ms: 8000, allow_private: true, actions: vec![], auth: vec![] });
        let txt = doc.text_content(doc.root);
        assert!(txt.contains("fetch,timer"), "fetch must settle before the 1000ms timer, got: {txt}");
        assert!(t0.elapsed() < Duration::from_millis(900), "virtual jump must not wait real 1000ms, took {:?}", t0.elapsed());
    }

    #[test]
    fn virtual_jump_one_group_preserves_fetch_ordering() {
        // dx1 gap 3: both timers future-due while idle; the earlier
        // (500ms) starts a short fetch beside a later 1000ms timer.
        // Order must be t1 -> fetch -> t2. The pre-fix batch jump
        // extracted both timers and produced t1,t2,fetch.
        let base = serve_local(50);
        let mut doc = crate::dom::parse_html("<html><body><div id=\"t\">x</div></body></html>");
        let code = "globalThis.__o=[]; setTimeout(()=>{__o.push('t1'); document.getElementById('t').textContent=__o.join(','); fetch('/api').then(()=>{__o.push('fetch'); document.getElementById('t').textContent=__o.join(',');});},500); setTimeout(()=>{__o.push('t2'); document.getElementById('t').textContent=__o.join(',');},1000);";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let t0 = Instant::now();
        let _out = execute(&mut doc, &scripts, &format!("{base}/"), &RunOpts { timeout_ms: 8000, allow_private: true, actions: vec![], auth: vec![] });
        let txt = doc.text_content(doc.root);
        assert!(txt.contains("t1,fetch,t2"), "earlier timer -> fetch -> later timer expected, got: {txt}");
        assert!(t0.elapsed() < Duration::from_millis(800), "virtual jump must not wait real delays, took {:?}", t0.elapsed());
    }

    #[test]
    fn rearming_timer_cap_does_not_end_pre_action_wait() {
        // dx2 residual 1: timer round cap stops timers, not the wait.
        // A click action that depends on a 3s fetch result must still
        // dispatch after quiescence, past the ~2.5s cap point.
        let base = serve_local(3000);
        let mut doc = crate::dom::parse_html("<html><body><button id=\"t\">go</button><div id=\"o\">waiting</div></body></html>");
        let code = "let n=0; const tick=()=>{ n++; setTimeout(tick,0); }; setTimeout(tick,0); document.getElementById('t').addEventListener('click', ()=>{ document.getElementById('o').textContent='saw:'+document.getElementById('t').textContent; }); fetch('/api').then(()=>{ document.getElementById('t').textContent='ready'; });";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let _out = execute(&mut doc, &scripts, &format!("{base}/"), &RunOpts { timeout_ms: 9000, allow_private: true, actions: vec![Action::Click("#t".to_string())], auth: vec![] });
        let txt = doc.text_content(doc.root);
        assert!(txt.contains("saw:ready"), "click handler must observe the fetch-settled state, got: {txt}");
    }

    #[test]
    fn microtask_chain_cannot_starve_deadline() {
        // dx1 gap 1: deadline checked between pending jobs; a huge
        // chain of short microtasks must stop near the page deadline.
        let base = serve_local(0);
        let mut doc = crate::dom::parse_html("<html><body><div id=\"t\">x</div></body></html>");
        let code = "let n=0; const step=()=>{ n++; if(n%1000===0){ document.getElementById('t').textContent='n='+n; } Promise.resolve().then(step); }; Promise.resolve().then(step);";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let t0 = Instant::now();
        let _out = execute(&mut doc, &scripts, &format!("{base}/"), &RunOpts { timeout_ms: 400, allow_private: true, actions: vec![], auth: vec![] });
        let txt = doc.text_content(doc.root);
        assert!(txt.contains("n="), "jobs must actually have run before the deadline stop, got: {txt}");
        assert!(t0.elapsed() < Duration::from_millis(3000), "microtask chain must stop near deadline, took {:?}", t0.elapsed());
    }

    #[test]
    fn capped_timer_wait_accumulates_real_wait() {
        // dx1: once timers are capped, an overdue timer must not pin
        // the channel wait at zero (busy poll). Accumulated fetch wait
        // must track the real latency at 25ms slices, not ~0.
        let base = serve_local(1200);
        let mut doc = crate::dom::parse_html("<html><body><div id=\"t\">x</div></body></html>");
        let code = "let n=0; const tick=()=>{ n++; setTimeout(tick,0); }; setTimeout(tick,0); fetch('/api').then(()=>{ document.getElementById('t').textContent='ready'; });";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let t0 = Instant::now();
        let out = execute(&mut doc, &scripts, &format!("{base}/"), &RunOpts { timeout_ms: 8000, allow_private: true, actions: vec![], auth: vec![] });
        assert!(t0.elapsed() >= Duration::from_millis(1000), "must wait for the fetch, took {:?}", t0.elapsed());
        assert!(out.fetch_wait_ms >= 600, "capped wait must accumulate real slices, got {}ms", out.fetch_wait_ms);
    }

    #[test]
    fn truncation_closes_fetch_admission() {
        // dx1: drive the truncation path with the page deadline far in
        // the future. A perpetual tick admits a short fetch every
        // final-phase round; at the round limit a fetch is still
        // admitted-unsettled. Terminal settlement must run the
        // rejection continuation AND admit zero follow-up workers.
        use std::io::{Read as _, Write as _};
        use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
        let api_hits = std::sync::Arc::new(AtomicUsize::new(0));
        let follow_hits = std::sync::Arc::new(AtomicUsize::new(0));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).ok();
        let api2 = api_hits.clone();
        let follow2 = follow_hits.clone();
        std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(15);
            while Instant::now() < end {
                match listener.accept() {
                    Ok((mut s, _)) => {
                        let a = api2.clone();
                        let f = follow2.clone();
                        std::thread::spawn(move || {
                            s.set_nonblocking(false).ok();
                            s.set_read_timeout(Some(Duration::from_secs(2))).ok();
                            let mut buf = [0u8; 4096];
                            let n = s.read(&mut buf).unwrap_or(0);
                            let req = String::from_utf8_lossy(&buf[..n]).to_string();
                            if req.contains("/follow") { f.fetch_add(1, AtomicOrdering::SeqCst); } else { a.fetch_add(1, AtomicOrdering::SeqCst); }
                            std::thread::sleep(Duration::from_millis(2));
                            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
                        });
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(5)),
                    Err(_) => break,
                }
            }
        });
        let mut doc = crate::dom::parse_html("<html><body><div id=\"t\">x</div></body></html>");
        let code = "const tick=()=>{ fetch('/api').then(()=>{}, ()=>{ document.getElementById('t').textContent='rejected'; fetch('/follow').then(()=>{ document.getElementById('t').textContent='followed'; }); }); setTimeout(tick,0); }; setTimeout(tick,0);";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let base = format!("http://127.0.0.1:{port}/");
        let t0 = Instant::now();
        let out = execute(&mut doc, &scripts, &base, &RunOpts { timeout_ms: 20000, allow_private: true, actions: vec![], auth: vec![] });
        let txt = doc.text_content(doc.root);
        assert!(out.errors.iter().any(|e| e.contains("truncated")), "truncation path must have fired, errors: {:?}", out.errors);
        assert!(txt.contains("rejected"), "rejection continuation must have run, got: {txt}");
        assert!(!txt.contains("followed"), "follow-up fetch must not fulfill, got: {txt}");
        assert_eq!(follow_hits.load(AtomicOrdering::SeqCst), 0, "zero follow-up workers after terminal settlement");
        assert!(api_hits.load(AtomicOrdering::SeqCst) > 100, "tick fetches must have run during rounds, hits={}", api_hits.load(AtomicOrdering::SeqCst));
        // Guard: truncation must fire before the configured 20s page
        // deadline (+2s slack). The truncated-error assertion above is
        // the path distinguisher; with a 2ms server delay the 100
        // final-phase rounds complete well inside the budget even on
        // slow runners (a 20ms delay once let the deadline preempt).
        assert!(t0.elapsed() < Duration::from_millis(22000), "truncation must beat the 20s deadline (+2s slack), took {:?}", t0.elapsed());
    }

    #[test]
    fn removed_doc_listener_not_dispatched() {
        let mut doc = crate::dom::parse_html("<html><head><title>base</title></head><body><div id=\"l\">x</div></body></html>");
        let code = "function h(){ document.title='fired'; } document.addEventListener('click', h); document.removeEventListener('click', h); document.getElementById('l').click();";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let _out = execute(&mut doc, &scripts, "https://example.com/", &RunOpts { timeout_ms: 2000, allow_private: false, actions: vec![], auth: vec![] });
        assert_eq!(doc.title(), "base");
    }

    #[test]
    fn weakmap_primitive_lookup_is_safe() {
        // Castlery exit-139 regression: WeakMap.has/get(primitive) on a
        // non-empty WeakMap (bucket collision) dereferenced the raw number
        // as a JSObject pointer in vendored QuickJS. Must return false /
        // undefined and never crash.
        let mut doc = crate::dom::parse_html("<html><body><div id=\"out\">x</div></body></html>");
        let code = "var wm=new WeakMap(); var objs=[]; for(var i=0;i<200;i++){var o={}; objs.push(o); wm.set(o,i);} var ws=new WeakSet(); for(var j=0;j<200;j++){ws.add({});} document.getElementById('out').textContent=String(wm.has(123))+','+String(wm.get(123))+','+String(ws.has('x'));";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let out = execute(&mut doc, &scripts, "https://example.com/", &RunOpts { timeout_ms: 2000, allow_private: false, actions: vec![], auth: vec![] });
        assert_eq!(out.failed, 0, "errors: {:?}", out.errors);
        assert!(out.errors.is_empty(), "errors: {:?}", out.errors);
        assert_eq!(doc.text_content(doc.root).trim(), "false,undefined,false");
    }

    #[test]
    fn browser_globals_and_dom_compat() {
        let mut doc = crate::dom::parse_html("<html><head><title>t</title></head><body><div id=\"product\" data-sku=\"AS-1\"><span class=\"price\">$0</span></div></body></html>");
        let code = r#"
var results=[];
function ck(n,c){results.push(n+'='+(c?'1':'0'));}
ck('self', self === window && self === globalThis);
ck('performance', typeof performance.now() === 'number' && performance.now() >= 0);
ck('intl', new Intl.NumberFormat('en-US',{style:'currency',currency:'USD'}).format(1234.5) === '$1,234.50');
ck('btoa', btoa('hello') === 'aGVsbG8=' && atob('aGVsbG8=') === 'hello');
var el=document.getElementById('product');
ck('ctor', el instanceof HTMLElement && el instanceof Element && el instanceof Node && document.body instanceof HTMLElement);
ck('node', el.nodeType === Node.ELEMENT_NODE && el.tagName === 'DIV');
ck('identity', el.parentNode === document.body && document.getElementById('product') === el);
ck('style', (el.style.position='absolute', el.style.position === 'absolute'));
ck('classList', (el.classList.add('active'), el.classList.contains('active') && el.getAttribute('class').indexOf('active') >= 0));
ck('dataset', el.dataset.sku === 'AS-1');
ck('removeChild', (function(){var p=document.createElement('p');p.id='tmp';document.body.appendChild(p);var ok=document.getElementById('tmp')===p && p.parentNode===document.body;p.parentNode.removeChild(p);return ok && document.getElementById('tmp')===null;})());
ck('url', new URL('/a?b=1', location.href).searchParams.get('b') === '1');
ck('storage', (localStorage.setItem('k','v'), localStorage.getItem('k') === 'v'));
ck('raf', typeof requestAnimationFrame === 'function');
ck('segmenter', typeof Intl.Segmenter === 'function');
ck('jsonType', document.getElementById('data') !== null);
el.setAttribute('data-result', results.join(' '));
document.querySelector('span.price').textContent = new Intl.NumberFormat('en-US',{style:'currency',currency:'USD'}).format(1234.5);
"#;
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let out = execute(&mut doc, &scripts, "https://example.com/product", &RunOpts { timeout_ms: 2000, allow_private: false, actions: vec![], auth: vec![] });
        assert_eq!(out.failed, 0, "errors: {:?}", out.errors);
        assert!(out.errors.is_empty(), "errors: {:?}", out.errors);
        let product = doc.find_first("div").unwrap();
        let res = doc.nodes[product].attr("data-result").unwrap_or("").to_string();
        for token in ["self=1","performance=1","intl=1","btoa=1","ctor=1","node=1","identity=1","style=1","classList=1","dataset=1","removeChild=1","url=1","storage=1","raf=1","segmenter=1"] {
            assert!(res.contains(token), "missing {token} in {res}");
        }
        assert!(doc.text_content(doc.root).contains("$1,234.50"), "price not rendered: {}", doc.text_content(doc.root));
    }

    #[test]
    fn data_script_type_not_executed_by_sweep() {
        let mut doc = crate::dom::parse_html("<html><body><div id=\"out\">clean</div></body></html>");
        let code = "var s=document.createElement('script'); s.setAttribute('type','application/json'); s.textContent=\"document.getElementById('out').textContent='BAD'\"; document.body.appendChild(s);";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let out = execute(&mut doc, &scripts, "https://example.com/", &RunOpts { timeout_ms: 2000, allow_private: false, actions: vec![], auth: vec![] });
        assert!(out.errors.is_empty(), "errors: {:?}", out.errors);
        assert_eq!(doc.text_content(doc.root).trim(), "clean");
    }

    #[test]
    fn canceled_timer_skipped_raf_and_microtask_run() {
        let mut doc = crate::dom::parse_html("<html><body><div id=\"out\">x</div></body></html>");
        let code = "var hits=[]; var tid=setTimeout(function(){hits.push('bad');},0); clearTimeout(tid); requestAnimationFrame(function(ts){hits.push('raf:'+typeof ts);}); queueMicrotask(function(){hits.push('micro');}); setTimeout(function(){document.getElementById('out').textContent=hits.slice().sort().join(',');},100);";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let out = execute(&mut doc, &scripts, "https://example.com/", &RunOpts { timeout_ms: 2000, allow_private: false, actions: vec![], auth: vec![] });
        assert!(out.errors.is_empty(), "errors: {:?}", out.errors);
        let txt = doc.text_content(doc.root);
        assert!(txt.contains("micro") && txt.contains("raf:number"), "got: {txt}");
        assert!(!txt.contains("bad"), "cleared timer ran, got: {txt}");
    }

    #[test]
    fn lifecycle_events_fire_after_scripts() {
        let mut doc = crate::dom::parse_html("<html><head><title>base</title></head><body><div id=\"out\">x</div></body></html>");
        let code = "globalThis.__x='ok'; document.addEventListener('DOMContentLoaded', function(){ document.title='dcl:'+globalThis.__x; }); window.addEventListener('load', function(){ document.getElementById('out').textContent='loaded'; });";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let out = execute(&mut doc, &scripts, "https://example.com/", &RunOpts { timeout_ms: 2000, allow_private: false, actions: vec![], auth: vec![] });
        assert!(out.errors.is_empty(), "errors: {:?}", out.errors);
        assert_eq!(doc.title(), "dcl:ok");
        let out_id = doc.find_by_id("out").expect("out");
        assert_eq!(doc.text_content(out_id).trim(), "loaded");
    }

    #[test]
    fn crypto_get_random_values_and_uuid_use_os_entropy_with_spec_validation() {
        let mut doc = crate::dom::parse_html("<html><body><div id=\"out\">x</div></body></html>");
        let code = r#"
var u8 = new Uint8Array(32), r = crypto.getRandomValues(u8), nz = 0;
for (var i = 0; i < u8.length; i++) if (u8[i] !== 0) nz++;
var i32 = new Int32Array(8); crypto.getRandomValues(i32);
var nz32 = 0; for (var j = 0; j < i32.length; j++) if (i32[j] !== 0) nz32++;
var u16 = new Uint16Array(4); crypto.getRandomValues(u16);
var nz16 = 0; for (var k = 0; k < u16.length; k++) if (u16[k] !== 0) nz16++;
function errName(fn) { try { fn(); return 'none'; } catch (e) { return e.name || (e.constructor && e.constructor.name) || 'error'; } }
var floatErr = errName(function(){ crypto.getRandomValues(new Float32Array(4)); });
var abErr = errName(function(){ crypto.getRandomValues(new ArrayBuffer(4)); });
var plainErr = errName(function(){ crypto.getRandomValues([1,2,3]); });
var dvErr = errName(function(){ crypto.getRandomValues(new DataView(new ArrayBuffer(4))); });
var noArgErr = errName(function(){ crypto.getRandomValues(); });
var quotaErr = errName(function(){ crypto.getRandomValues(new Uint8Array(65537)); });
var edge = new Uint8Array(65536); crypto.getRandomValues(edge);
var zero = new Uint8Array(0); var zeroSame = crypto.getRandomValues(zero) === zero;
var id1 = crypto.randomUUID(), id2 = crypto.randomUUID();
var uuidRe = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
var bigOk = true;
if (typeof BigInt64Array !== 'undefined') { var bg = new BigInt64Array(2); crypto.getRandomValues(bg); bigOk = (bg[0] !== 0n || bg[1] !== 0n); }
var vals = [r === u8, nz > 0, nz32 > 0, nz16 > 0, floatErr, abErr, plainErr, dvErr, noArgErr, quotaErr, edge.length, zeroSame, uuidRe.test(id1), id1 !== id2, bigOk];
document.getElementById('out').textContent = vals.join('|');
"#;
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let out = execute(&mut doc, &scripts, "https://example.com/", &RunOpts { timeout_ms: 2500, allow_private: false, actions: vec![], auth: vec![] });
        assert_eq!(out.failed, 0, "errors: {:?}", out.errors);
        assert!(out.errors.is_empty(), "errors: {:?}", out.errors);
        let txt = doc.text_content(doc.root);
        assert_eq!(txt.trim(), "true|true|true|true|TypeError|TypeError|TypeError|TypeError|TypeError|QuotaExceededError|65536|true|true|true|true", "got: {txt}");
    }

    #[test]
    fn os_random_bytes_are_available_and_nonidentical() {
        let a = os_random_bytes(32).expect("/dev/urandom must be readable on this platform");
        let b = os_random_bytes(32).expect("/dev/urandom read 2");
        assert_eq!(a.len(), 32);
        assert_eq!(b.len(), 32);
        assert_ne!(a, b, "two OS random reads must not be identical");
        assert_eq!(os_random_bytes(0).unwrap().len(), 0);
    }
}
