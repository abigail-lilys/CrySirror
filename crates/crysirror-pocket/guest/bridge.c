// SPDX-License-Identifier: MPL-2.0
// Wasm guest only. No native pointers ever leave the sandbox.
#include "pocket/worker_quickjs.h"
#include "pocket/worker_ui.h"
#include "pocket_quickjs_abi.h"
#include "quickjs.h"
#include <stdlib.h>
#include <string.h>

#define EXPORT(name) __attribute__((export_name(name)))
#define IMPORT(name)                                                           \
  __attribute__((import_module("overlay"), import_name(name)))
typedef struct {
  double value;
  uint32_t kind;
  size_t length;
} Arg;
_Static_assert(sizeof(Arg) == 16, "overlay argument layout");
IMPORT("dispatch")
int dispatch(uint32_t op, uint32_t count, Arg *args, double *out);
IMPORT("bytes") int copy_result(uint8_t *dst, size_t size);
static JSContext *ui;
static pocket_worker_quickjs *worker;
static pocket_worker_ui *channels;
static uint64_t frames;
static uint64_t now(void *unused) { return frames * 1000000 / 60; }

static JSValue call(JSContext *c, JSValueConst self, int argc,
                    JSValueConst *argv) {
  Arg args[8] = {0};
  uint32_t op;
  if (argc < 1 || argc > 17 || !(argc & 1) || JS_ToUint32(c, &op, argv[0]))
    goto invalid;
  for (int i = 0; i < argc / 2; ++i) {
    if (JS_ToUint32(c, &args[i].kind, argv[1 + i * 2]))
      goto invalid;
    JSValue v = argv[2 + i * 2];
    if (args[i].kind == 2) {
      uint8_t *ptr = JS_GetUint8Array(c, &args[i].length, v);
      if (!ptr && (args[i].length || JS_HasException(c)))
        goto invalid;
      args[i].value = (uintptr_t)ptr;
    } else if (!JS_IsNumber(v) || JS_ToFloat64(c, &args[i].value, v))
      goto invalid;
  }
  double value = 0;
  int kind = dispatch(op, argc / 2, args, &value);
  if (kind == 0)
    return JS_UNDEFINED;
  if (kind == 1)
    return JS_NewFloat64(c, value);
  if (kind == 2 && value >= 0 && value <= 16777216) {
    size_t n = (size_t)value;
    uint8_t *p = js_malloc(c, n ? n : 1);
    if (!p)
      return JS_EXCEPTION;
    int ok = copy_result(p, n);
    JSValue v = ok ? JS_NewUint8ArrayCopy(c, p, n) : JS_EXCEPTION;
    js_free(c, p);
    if (ok)
      return v;
  }
invalid:
  return JS_ThrowTypeError(c, "invalid Pocket operation");
}
static int property(const char *key, JSValue val) {
  JSValue global = JS_GetGlobalObject(ui);
  int ok = !JS_IsException(val) && JS_SetPropertyStr(ui, global, key, val) > 0;
  JS_FreeValue(ui, global);
  return ok;
}
EXPORT("boot") int boot(void) {
  JSRuntime *rt = JS_NewRuntime();
  if (!rt)
    return 0;
  JS_SetMemoryLimit(rt, 24 << 20);
  JS_SetMaxStackSize(rt, 512 << 10);
  ui = JS_NewContext(rt);
  return ui &&
         property("__dispatch", JS_NewCFunction(ui, call, "__dispatch", 1));
}
EXPORT("reserve") uint8_t *reserve(size_t length) {
  return calloc(length + 1, 1);
}
EXPORT("run") int run(int kind, uint8_t *data, size_t length) {
  int ok = 0;
  if (kind == 1) {
    ok = property("__assets", JS_NewUint8ArrayCopy(ui, data, length));
  } else if (kind == 2 || kind == 3) {
    pocket_worker_config config = {
        .struct_size = sizeof config, .generation = 1, .now_micros = now};
    pocket_worker *w = pocket_worker_create(&config);
    if (!w)
      goto done;
    pocket_worker_quickjs_config q = {.struct_size = sizeof q,
                                      .worker = w,
                                      .heap_limit = 8 << 20,
                                      .stack_limit = 512 << 10,
                                      .now_micros = now};
    worker = pocket_worker_quickjs_create(&q);
    if (!worker)
      goto done;
    int status = kind == 2
                     ? pocket_worker_quickjs_eval_bytecode(
                           worker, data, length,
                           POCKET_QUICKJS_ENGINE_ABI_ESP_IDF_QUICKJS_NG_0_14_0)
                     : pocket_worker_quickjs_eval(worker, (char *)data, length,
                                                  "worker.js");
    if (status == 0)
      channels = pocket_worker_ui_attach(ui, w);
    ok = channels != NULL;
  } else {
    if (kind == 5 && worker) {
      frames++;
      pocket_worker_context ctx = {.struct_size = sizeof ctx,
                                   .now_micros = now(NULL)};
      if (pocket_worker_quickjs_step(worker, &ctx) < 0 ||
          pocket_worker_ui_latch(channels) < 0)
        goto done;
    }
    JSValue result;
    if (kind == 4) {
      JSValue obj = JS_ReadObject(ui, data, length, JS_READ_OBJ_BYTECODE);
      if (JS_VALUE_GET_TAG(obj) != JS_TAG_FUNCTION_BYTECODE) {
        JS_FreeValue(ui, obj);
        goto done;
      }
      result = JS_EvalFunction(ui, obj);
    } else {
      result = JS_Eval(ui, (char *)data, length, "app.js", JS_EVAL_TYPE_GLOBAL);
    }
    ok = !JS_IsException(result);
    JS_FreeValue(ui, result);
    for (int i = 0; ok && i < 64; i++) {
      JSContext *ctx = NULL;
      int rc = JS_ExecutePendingJob(JS_GetRuntime(ui), &ctx);
      if (rc <= 0) {
        ok = rc == 0;
        break;
      }
    }
  }
done:
  free(data);
  return ok;
}
