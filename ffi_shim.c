/* Dixie FFI shim: JS_DupValue/JS_FreeValue are header inlines in QuickJS
   and the underlying __JS_FreeValue entry is not exported, so Rust cannot
   link them directly. These two wrappers call the inline versions. */
#include "vendor/quickjs/quickjs.h"

/* JSValue ABI guards. Rust (src/js.rs) mirrors the C layout per target:
   NaN-boxed u64 where JS_NAN_BOXING is on, the 16-byte struct elsewhere
   (Linux aarch64 — 48-bit user VA makes the 47-bit NaN-boxing assumption
   false there). Export the size and two canonical values so Rust can
   verify size AND encoding agree, which a sizeof assert alone cannot. */
#ifdef JS_NAN_BOXING
_Static_assert(sizeof(JSValue) == 8, "NaN-boxed JSValue must be 8 bytes (js.rs u64)");
#endif
const size_t dixie_jsvalue_size = sizeof(JSValue);
JSValue dixie_js_undefined(void) { return JS_UNDEFINED; }
JSValue dixie_js_mkint(int32_t v) { return JS_MKVAL(JS_TAG_INT, (int64_t)v); }

JSValue dixie_js_dup(JSContext *ctx, JSValue v) { return JS_DupValue(ctx, v); }
void dixie_js_free(JSContext *ctx, JSValue v) { JS_FreeValue(ctx, v); }
