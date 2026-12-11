/* Dixie FFI shim: JS_DupValue/JS_FreeValue are header inlines in QuickJS
   and the underlying __JS_FreeValue entry is not exported, so Rust cannot
   link them directly. These two wrappers call the inline versions. */
#include "vendor/quickjs/quickjs.h"

JSValue dixie_js_dup(JSContext *ctx, JSValue v) { return JS_DupValue(ctx, v); }
void dixie_js_free(JSContext *ctx, JSValue v) { JS_FreeValue(ctx, v); }
