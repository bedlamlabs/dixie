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
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void};
use std::time::{Duration, Instant};

pub type JSValue = u64;
const SHIFT: u32 = if cfg!(all(target_pointer_width = "64", any(target_arch = "x86_64", all(target_arch = "aarch64", target_os = "macos")))) { 47 } else { 32 };
const fn mkval(tag: u64, val: u64) -> JSValue { (tag << SHIFT) | (val & 0xFFFF_FFFF) }
pub const UNDEFINED: JSValue = mkval(3, 0);
const JS_EVAL_TYPE_GLOBAL: c_int = 0;
const JS_PROP_C_W_E: c_int = 1 | 2 | 4;
const JS_PROP_CONFIGURABLE_ENUMERABLE: c_int = 1 | 4;

type JSRuntime = c_void;
type JSContext = c_void;
type JSCFunction = unsafe extern "C" fn(*mut JSContext, JSValue, c_int, *const JSValue) -> JSValue;
type JCSetterFunction = unsafe extern "C" fn(*mut JSContext, JSValue, JSValue) -> JSValue;
type JSClassFinalizer = unsafe extern "C" fn(*mut JSRuntime, JSValue);
type JSInterruptHandler = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;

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
    nav: Option<String>,
    deadline: Instant,
    allow_private: bool,
    element_class: u32,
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
    if let Some(p) = STATE.try_with(|s| {
        let b = s.borrow();
        b.as_ref().map(|st| (st.element_class, val))
    }).ok().flatten() {
        let (cid, v) = p;
        let opaque = JS_GetOpaque(v, cid);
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
    let arr = JS_NewObject(ctx);
    for (i, &id) in ids.iter().enumerate() {
        let el = make_element(ctx, id);
        JS_SetPropertyUint32(ctx, arr, i as u32, el);
    }
    let len_name = std::ffi::CString::new("length").unwrap();
    JS_SetPropertyStr(ctx, arr, len_name.as_ptr(), new_int(ids.len() as i32));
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
            with_state(|st| st.doc_mut().append_child(child, parent));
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
        let listeners: Vec<JSValue> = STATE.with(|s| {
            let b = s.borrow();
            b.as_ref().and_then(|st| st.listeners.get(&id)).cloned().unwrap_or_default()
        });
        let el = make_element(ctx, id);
        for f in listeners {
            let r = JS_Call(ctx, f, el, 0, std::ptr::null());
            if is_error(ctx, r) { let e = exception_string(ctx); with_state(|st| st.errors.push(e)); }
            JS_FreeValue(ctx, r);
        }
        JS_FreeValue(ctx, el);
        // anchor navigation recorded for the driver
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
    let opts = net::Options { timeout_ms: 10_000, allow_private, ..Default::default() };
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
"#;

#[derive(Clone, Debug)]
pub enum Action {
    Click(String),
}

pub struct RunOpts {
    pub timeout_ms: u64,
    pub allow_private: bool,
    pub actions: Vec<Action>,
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
        STATE.with(|s| {
            *s.borrow_mut() = Some(Box::new(PageState {
                doc: doc as *mut Doc,
                base_url: base_url.to_string(),
                console: vec![],
                errors: vec![],
                listeners: HashMap::new(),
                timers: vec![],
                store: HashMap::new(),
                nav: None,
                deadline,
                allow_private: opts.allow_private,
                element_class: class_id,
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
        set_fn(ctx, document, "querySelectorAll", doc_query_all, 1);
        set_fn(ctx, document, "querySelector", doc_query_one, 1);
        set_fn(ctx, document, "createElement", doc_create_element, 1);
        set_fn(ctx, document, "createTextNode", doc_create_text, 1);
        define_getset(ctx, document, "title", doc_get_title, Some(doc_set_title));
        define_getset(ctx, document, "body", doc_get_body, None);
        define_getset(ctx, document, "documentElement", doc_get_root_el, None);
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

        // script execution in document order
        for (src_text, label) in scripts {
            if std::env::var("DIXIE_DEBUG").is_ok() { eprintln!("[js] eval {} len={} code={:?}", label, src_text.len(), src_text); }
            let r = eval_code(ctx, src_text);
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
        }

        // actions (click selectors)
        for action in &opts.actions {
            match action {
                Action::Click(sel) => {
                    let hits = with_state(|st| st.doc().query_all(sel, st.doc().root));
                    if let Some(&h) = hits.first() { dispatch_click(ctx, h); }
                    let mut pctx: *mut JSContext = ctx;
                    while JS_ExecutePendingJob(rt, &mut pctx) > 0 {}
                }
            }
        }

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
            }
        }

        let (console, errors, nav) = STATE.with(|s| {
            let b = s.borrow_mut();
            match b.as_ref() {
                Some(st) => (st.console.clone(), st.errors.iter().filter(|e| !e.is_empty()).cloned().collect::<Vec<_>>(), st.nav.clone()),
                None => (vec![], vec![], None),
            }
        });
        out.console = console;
        out.errors = errors;
        out.nav = nav;

        // release stored listener/timer refs before context teardown
        let stored: Vec<JSValue> = STATE.with(|s| {
            let mut b = s.borrow_mut();
            let mut vals: Vec<JSValue> = Vec::new();
            if let Some(st) = b.as_mut() {
                for (_, vec) in st.listeners.drain() { vals.extend(vec); }
                let timers: Vec<(JSValue, Vec<JSValue>)> = std::mem::take(&mut st.timers);
                for (f, args) in timers { vals.push(f); vals.extend(args); }
            }
            vals
        });
        for v in stored { JS_FreeValue(ctx, v); }

        STATE.with(|s| { *s.borrow_mut() = None; });
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
    out
}
