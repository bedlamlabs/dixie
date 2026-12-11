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

pub type JSValue = u64;
const SHIFT: u32 = if cfg!(all(target_pointer_width = "64", any(target_arch = "x86_64", all(target_arch = "aarch64", target_os = "macos")))) { 47 } else { 32 };
const fn mkval(tag: u64, val: u64) -> JSValue { (tag << SHIFT) | (val & 0xFFFF_FFFF) }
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
    fn JS_GetRuntime(ctx: *mut JSContext) -> *mut JSRuntime;
    fn JS_NewArray(ctx: *mut JSContext) -> JSValue;
    fn JS_SetModuleLoaderFunc(rt: *mut JSRuntime, module_normalize: Option<JSModuleNormalizeFunc>, module_loader: Option<JSModuleLoaderFunc>, opaque: *mut c_void);
    fn JS_ThrowReferenceError(ctx: *mut JSContext, fmt: *const c_char, ...) -> JSValue;
    fn js_malloc(ctx: *mut JSContext, size: usize) -> *mut c_void;
    fn js_free(ctx: *mut JSContext, ptr: *mut c_void);
}

fn new_int(v: i32) -> JSValue { mkval(0, v as u32 as u64) }
fn new_bool(b: bool) -> JSValue { mkval(1, if b { 1 } else { 0 }) }
fn tag_of(v: JSValue) -> i64 { (v as i64) >> SHIFT }

// Real JS_DupValue/JS_FreeValue semantics via the C shim (they are
// header inlines upstream and __JS_FreeValue is not exported).
extern "C" {
    fn dixie_js_dup(ctx: *mut JSContext, v: JSValue) -> JSValue;
    fn dixie_js_free(ctx: *mut JSContext, v: JSValue);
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
    // same filter rules as main.rs's collection step
    !(typ == "application/ld+json" || typ.contains("template") || typ.contains("json"))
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
        let (base, allow_private, remaining_ms) = with_state(|st| {
            (st.base_url.clone(), st.allow_private, st.deadline.saturating_duration_since(Instant::now()).as_millis() as u64)
        });
        let full = net::resolve(&base, src.as_deref().unwrap_or(""));
        let mut opts = net::Options { timeout_ms: remaining_ms.clamp(1, 15_000), allow_private, ..Default::default() };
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
    let mut pctx: *mut JSContext = ctx;
    while JS_ExecutePendingJob(rt, &mut pctx) > 0 {}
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
            let (allow_private, remaining_ms) = STATE.try_with(|s| {
                let b = s.borrow();
                b.as_ref().map(|st| (st.allow_private, st.deadline.saturating_duration_since(Instant::now()).as_millis() as u64)).unwrap_or((false, 0))
            }).unwrap_or((false, 0));
            let mut opts = net::Options { timeout_ms: remaining_ms.clamp(1, 15_000), allow_private, ..Default::default() };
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
    let m = (val & ((1u64 << SHIFT) - 1)) as *mut JSModuleDef;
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
        JS_FreeValue(ctx, e);
        s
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
    timers: Vec<(JSValue, Vec<JSValue>)>,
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
unsafe extern "C" fn get_children(ctx: *mut JSContext, this: JSValue, _argc: c_int, _argv: *const JSValue) -> JSValue {
    match node_opaque(ctx, this, 0, std::ptr::null()) {
        Some(id) => {
            let kids = with_state(|st| st.doc().nodes[id].children.clone());
            make_array(ctx, &kids)
        }
        None => UNDEFINED,
    }
}

unsafe fn make_element(ctx: *mut JSContext, node_id: usize) -> JSValue {
    let cid = STATE.with(|s| s.borrow().as_ref().map(|st| st.element_class).unwrap_or(0));
    let obj = JS_NewObjectClass(ctx, cid as c_int);
    JS_SetOpaque(obj, Box::into_raw(Box::new(node_id)) as *mut c_void);
    define_getset(ctx, obj, "tagName", get_tag_name, None);
    define_getset(ctx, obj, "textContent", get_text_content, Some(set_text_content));
    define_getset(ctx, obj, "innerHTML", get_inner_html, Some(set_inner_html));
    define_getset(ctx, obj, "className", get_class_name, Some(set_class_name));
    define_getset(ctx, obj, "id", get_id_prop, Some(set_id_prop));
    // src/type as attribute-backed properties: injection-heavy pages do
    // `script.src = url` / `script.type = "module"` instead of setAttribute
    define_getset(ctx, obj, "src", get_src, Some(set_src));
    define_getset(ctx, obj, "type", get_type_attr, Some(set_type_attr));
    define_getset(ctx, obj, "children", get_children, None);
    set_fn(ctx, obj, "getAttribute", elem_get_attr, 1);
    set_fn(ctx, obj, "setAttribute", elem_set_attr, 2);
    set_fn(ctx, obj, "appendChild", elem_append_child, 1);
    set_fn(ctx, obj, "removeChild", elem_remove, 1);
    set_fn(ctx, obj, "remove", elem_remove, 0);
    set_fn(ctx, obj, "querySelectorAll", elem_query_all, 1);
    set_fn(ctx, obj, "querySelector", elem_query_one, 1);
    set_fn(ctx, obj, "addEventListener", elem_add_event, 2);
    set_fn(ctx, obj, "click", elem_click, 0);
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
            match v { Some(s) => new_string(ctx, &s), None => UNDEFINED }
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
            match hits.first() { Some(&h) => make_element(ctx, h), None => UNDEFINED }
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
    let b = tag_of(v) == 1 && (v & 0xFFFF_FFFF) != 0;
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
        None => UNDEFINED,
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
        let id = with_state(|st| { st.timers.push((f, args)); st.timers.len() });
        return new_int(id as i32);
    }
    UNDEFINED
}

unsafe extern "C" fn doc_get_by_id(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc < 1 { return UNDEFINED; }
    let idv = to_string(ctx, *argv);
    match with_state(|st| st.doc().find_by_id(&idv)) {
        Some(id) => make_element(ctx, id),
        None => UNDEFINED,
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
    match hits.first() { Some(&h) => make_element(ctx, h), None => UNDEFINED }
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
        None => UNDEFINED,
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
unsafe extern "C" fn fetch_sync(ctx: *mut JSContext, _this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue {
    if argc < 1 { return new_string(ctx, "{\"error\":\"fetch requires url\"}"); }
    let raw_url = to_string(ctx, *argv);
    let (base, allow_private) = with_state(|st| (st.base_url.clone(), st.allow_private));
    let url = net::resolve(&base, &raw_url);
    let mut opts = net::Options { timeout_ms: 10_000, allow_private, ..Default::default() };
    opts.headers = scoped_auth_headers(&url, &auth_from_state());
    match net::fetch(&url, &opts) {
        Ok(resp) => {
            let body = resp.text_lossy();
            let payload = format!(
                "{{\"ok\":{},\"status\":{},\"url\":\"{}\",\"body\":{}}}",
                resp.status >= 200 && resp.status < 300,
                resp.status,
                json_escape(&resp.final_url),
                json_string(&body)
            );
            new_string(ctx, &payload)
        }
        Err(e) => new_string(ctx, &format!("{{\"error\":{}}}", json_string(&e))),
    }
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

const INIT_SCRIPT: &str = r#"
globalThis.window = globalThis;
globalThis.__dixieTimers = [];
class __Resp { constructor(j){ this.ok=j.ok; this.status=j.status; this.url=j.url; this._body=j.body||''; }
  async text(){ return this._body; } async json(){ return JSON.parse(this._body); } }
globalThis.fetch = async function(u, o){ const raw = globalThis.__dixieFetch(String(u), o||{});
  const j = JSON.parse(raw); if (j.error) throw new Error(j.error); return new __Resp(j); };
globalThis.localStorage = { getItem:k=>globalThis.__storeGet(String(k)) ?? null,
  setItem:(k,v)=>{globalThis.__storeSet(String(k),String(v));}, removeItem:k=>globalThis.__storeRemove(String(k)), clear:()=>{} };
globalThis.sessionStorage = globalThis.localStorage;
globalThis.XMLHttpRequest = class { open(m,u){this._u=u;} setRequestHeader(){} send(){ this.status=200; this.responseText=''; if(this.onreadystatechange) this.onreadystatechange(); if(this.onload) this.onload(); } };
globalThis.MessageChannel = class { constructor(){ const ch={}; this.port1={postMessage:(m)=>{ setTimeout(()=>{ if(ch.onmessage) ch.onmessage({data:m}); },0); }}; this.port2={postMessage:(m)=>{ setTimeout(()=>{ if(this.port1.onmessage) this.port1.onmessage({data:m}); },0); }}; this.port1._ch=ch; } };
globalThis.ResizeObserver = class { observe(){} unobserve(){} disconnect(){} };
globalThis.IntersectionObserver = class { constructor(cb){ this._cb=cb; } observe(el){ if(this._cb) this._cb([{isIntersecting:true,target:el,intersectionRatio:1}], this); } unobserve(){} disconnect(){} };
globalThis.__dixieMakeEvent = function(type, target, key){ return { type, target, bubbles:true, cancelable:true, defaultPrevented:false, __stopped:false, key, preventDefault(){ this.defaultPrevented=true; }, stopPropagation(){ this.__stopped=true; } }; };
"#;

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
        set_fn(ctx, global, "__storeGet", store_get, 1);
        set_fn(ctx, global, "__storeSet", store_set, 2);
        set_fn(ctx, global, "__storeRemove", store_remove, 1);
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
            let href = std::ffi::CString::new("href").unwrap();
            JS_SetPropertyStr(ctx, loc, href.as_ptr(), new_string(ctx, base_url));
            let n = std::ffi::CString::new("location").unwrap();
            JS_SetPropertyStr(ctx, global, n.as_ptr(), loc);
        }
        // document
        let document = JS_NewObject(ctx);
        set_fn(ctx, document, "getElementById", doc_get_by_id, 1);
        set_fn(ctx, document, "addEventListener", doc_add_listener, 2);
        set_fn(ctx, document, "removeEventListener", doc_remove_listener, 2);
        define_getset(ctx, document, "head", doc_get_head, None);
        set_fn(ctx, document, "querySelectorAll", doc_query_all, 1);
        set_fn(ctx, document, "querySelector", doc_query_one, 1);
        set_fn(ctx, document, "createElement", doc_create_element, 1);
        set_fn(ctx, document, "createTextNode", doc_create_text, 1);
        define_getset(ctx, document, "title", doc_get_title, Some(doc_set_title));
        define_getset(ctx, document, "body", doc_get_body, None);
        define_getset(ctx, document, "documentElement", doc_get_root_el, None);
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
            let mut pctx: *mut JSContext = ctx;
            while JS_ExecutePendingJob(rt, &mut pctx) > 0 {}
            flush_pending_sweep(ctx);
        }

        let t_eval = t_eval_start.elapsed().as_millis();
        let t_actions_start = Instant::now();
        // actions (click selectors)
        for action in &opts.actions {
            match action {
                Action::Click(sel) => {
                    let hits = with_state(|st| st.doc().query_all(sel, st.doc().root));
                    if let Some(&h) = hits.first() { dispatch_click(ctx, h); }
                    let mut pctx: *mut JSContext = ctx;
                    while JS_ExecutePendingJob(rt, &mut pctx) > 0 {}
                }
                Action::Scroll => {
                    dispatch_scroll(ctx);
                    let mut pctx: *mut JSContext = ctx;
                    while JS_ExecutePendingJob(rt, &mut pctx) > 0 {}
                }
                Action::KeyDown(k) => {
                    dispatch_keydown(ctx, k);
                    let mut pctx: *mut JSContext = ctx;
                    while JS_ExecutePendingJob(rt, &mut pctx) > 0 {}
                }
            }
        }

        flush_pending_sweep(ctx);
        let t_actions = t_actions_start.elapsed().as_millis();
        let t_pump_start = Instant::now();

        // timer pump (timeouts + one round of intervals), bounded by deadline & rounds
        for _round in 0..100 {
            let timers: Vec<(JSValue, Vec<JSValue>)> = with_state(|st| {
                let t = std::mem::take(&mut st.timers);
                t
            });
            if timers.is_empty() { break; }
            if Instant::now() > deadline { break; }
            for (f, args) in timers {
                let thisv = JS_NewObject(ctx);
                let r = JS_Call(ctx, f, thisv, args.len() as c_int, if args.is_empty() { std::ptr::null() } else { args.as_ptr() });
                if is_error(ctx, r) { let e = exception_string(ctx); with_state(|st| st.errors.push(e)); }
                JS_FreeValue(ctx, r);
                JS_FreeValue(ctx, thisv);
                JS_FreeValue(ctx, f);
                for a in &args { JS_FreeValue(ctx, *a); }
                let mut pctx: *mut JSContext = ctx;
                while JS_ExecutePendingJob(rt, &mut pctx) > 0 {}
                flush_pending_sweep(ctx);
            }
        }

        if phase_timing {
            let loader_ms = with_state(|st| st.loader_ms);
            eprintln!("[timing] js phases setup={}ms eval={}ms (loader={}ms) actions={}ms pump={}ms", t_setup, t_eval, loader_ms, t_actions, t_pump_start.elapsed().as_millis());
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

        // release stored listener/timer refs before context teardown
        let stored: Vec<JSValue> = STATE.with(|s| {
            let mut b = s.borrow_mut();
            let mut vals: Vec<JSValue> = Vec::new();
            if let Some(st) = b.as_mut() {
                for (_, vec) in st.listeners.drain() { vals.extend(vec); }
                for (_, vec) in st.doc_listeners.drain() { vals.extend(vec); }
                for (_, vec) in st.win_listeners.drain() { vals.extend(vec); }
                vals.push(st.doc_obj);
                let timers: Vec<(JSValue, Vec<JSValue>)> = std::mem::take(&mut st.timers);
                for (f, args) in timers { vals.push(f); vals.extend(args); }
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

    #[test]
    fn removed_doc_listener_not_dispatched() {
        let mut doc = crate::dom::parse_html("<html><head><title>base</title></head><body><div id=\"l\">x</div></body></html>");
        let code = "function h(){ document.title='fired'; } document.addEventListener('click', h); document.removeEventListener('click', h); document.getElementById('l').click();";
        let scripts = vec![(code.to_string(), "<inline>".to_string())];
        let _out = execute(&mut doc, &scripts, "https://example.com/", &RunOpts { timeout_ms: 2000, allow_private: false, actions: vec![], auth: vec![] });
        assert_eq!(doc.title(), "base");
    }
}
