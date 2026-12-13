/* Dixie FFI shim: JS_DupValue/JS_FreeValue are header inlines in QuickJS
   and the underlying __JS_FreeValue entry is not exported, so Rust cannot
   link them directly. These two wrappers call the inline versions. */
#include "vendor/quickjs/quickjs.h"

/* Permanent guard: Rust (src/js.rs) declares JSValue as u64 and passes it
   by value through every QuickJS FFI call. If a target ever builds
   without JS_NAN_BOXING, sizeof(JSValue) becomes 16 and those calls read
   or write a second register / stride arrays wrongly — memory corruption
   with no panic. Fail at compile time instead. */
_Static_assert(sizeof(JSValue) == 8, "dixie js.rs assumes NaN-boxed JSValue (u64)");

JSValue dixie_js_dup(JSContext *ctx, JSValue v) { return JS_DupValue(ctx, v); }
void dixie_js_free(JSContext *ctx, JSValue v) { JS_FreeValue(ctx, v); }
