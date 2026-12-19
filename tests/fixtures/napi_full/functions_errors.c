#include "common.h"

/* Experimental in the vendored headers; declared directly to keep stable finalizer types. */
NAPI_EXTERN napi_status NAPI_CDECL node_api_post_finalizer(napi_env env, napi_finalize finalize_cb,
                                                           void* finalize_data, void* finalize_hint);

/* ---------- functions / callbacks ---------- */

/* callFunction(fn, ...args): napi_call_function with undefined receiver. */
static napi_value CallFunction(napi_env env, napi_callback_info info) {
  size_t argc = 8;
  napi_value argv[8];
  CHECK(napi_get_cb_info(env, info, &argc, argv, NULL, NULL));
  napi_value undef, out;
  CHECK(napi_get_undefined(env, &undef));
  CHECK(napi_call_function(env, undef, argv[0], argc - 1, argv + 1, &out));
  return out;
}

static napi_value CallWithThis(napi_env env, napi_callback_info info) {
  ARGS(3);
  napi_value out;
  CHECK(napi_call_function(env, argv[1], argv[0], 1, &argv[2], &out));
  return out;
}

/* tryCall(fn) -> {ok: true, value} | {ok: false, error} using exception-pending APIs. */
static napi_value TryCall(napi_env env, napi_callback_info info) {
  ARGS(1);
  napi_value undef, result = NULL, obj;
  CHECK(napi_get_undefined(env, &undef));
  CHECK(napi_create_object(env, &obj));
  napi_status st = napi_call_function(env, undef, argv[0], 0, NULL, &result);
  if (st == napi_pending_exception) {
    napi_value exc;
    CHECK(napi_get_and_clear_last_exception(env, &exc));
    CHECK(napi_set_named_property(env, obj, "ok", amber_make_bool(env, false)));
    CHECK(napi_set_named_property(env, obj, "error", exc));
  } else {
    CHECK(st);
    CHECK(napi_set_named_property(env, obj, "ok", amber_make_bool(env, true)));
    CHECK(napi_set_named_property(env, obj, "value", result));
  }
  return obj;
}

static napi_value NewInstance(napi_env env, napi_callback_info info) {
  size_t argc = 8;
  napi_value argv[8];
  CHECK(napi_get_cb_info(env, info, &argc, argv, NULL, NULL));
  napi_value out;
  CHECK(napi_new_instance(env, argv[0], argc - 1, argv + 1, &out));
  return out;
}

static napi_value AdderBody(napi_env env, napi_callback_info info) {
  ARGS(1);
  int32_t base = (int32_t)(intptr_t)cb_data, v;
  CHECK(napi_get_value_int32(env, argv[0], &v));
  napi_value out;
  CHECK(napi_create_int32(env, base + v, &out));
  return out;
}

static napi_value MakeAdder(napi_env env, napi_callback_info info) {
  ARGS(1);
  int32_t n;
  CHECK(napi_get_value_int32(env, argv[0], &n));
  napi_value fn;
  CHECK(napi_create_function(env, "adder", NAPI_AUTO_LENGTH, AdderBody, (void*)(intptr_t)n, &fn));
  return fn;
}

/* argInfo(a, b, c, ...) with capacity 2: [argc, argv[1], this === undefined-or-global] */
static napi_value ArgInfo(napi_env env, napi_callback_info info) {
  size_t argc = 2;
  napi_value argv[2];
  napi_value this_arg;
  CHECK(napi_get_cb_info(env, info, &argc, argv, &this_arg, NULL));
  napi_value out;
  CHECK(napi_create_array(env, &out));
  CHECK(napi_set_element(env, out, 0, amber_make_int(env, (int64_t)argc)));
  CHECK(napi_set_element(env, out, 1, argv[1]));
  return out;
}

static napi_value IsConstructCall(napi_env env, napi_callback_info info) {
  napi_value nt;
  CHECK(napi_get_new_target(env, info, &nt));
  return amber_make_bool(env, nt != NULL);
}

static napi_value ReturnThis(napi_env env, napi_callback_info info) {
  ARGS(0);
  return this_arg;
}

/* recurse(fn, n): calls fn(n); fn may call back into recurse. */
static napi_value Recurse(napi_env env, napi_callback_info info) {
  ARGS(2);
  int32_t n;
  CHECK(napi_get_value_int32(env, argv[1], &n));
  napi_value undef, arg, out;
  CHECK(napi_get_undefined(env, &undef));
  CHECK(napi_create_int32(env, n, &arg));
  CHECK(napi_call_function(env, undef, argv[0], 1, &arg, &out));
  return out;
}

static napi_value RunScript(napi_env env, napi_callback_info info) {
  ARGS(1);
  napi_value out;
  CHECK(napi_run_script(env, argv[0], &out));
  return out;
}

static napi_value RunScriptStatus(napi_env env, napi_callback_info info) {
  ARGS(1);
  napi_value out;
  napi_status st = napi_run_script(env, argv[0], &out);
  if (st == napi_pending_exception) {
    napi_value exc;
    napi_get_and_clear_last_exception(env, &exc);
  }
  return amber_make_int(env, st);
}

/* ---------- errors / exceptions ---------- */

static napi_value ThrowError(napi_env env, napi_callback_info info) {
  napi_throw_error(env, "ERR_AMBER_TEST", "native error");
  return NULL;
}
static napi_value ThrowErrorNoCode(napi_env env, napi_callback_info info) {
  napi_throw_error(env, NULL, "no code");
  return NULL;
}
static napi_value ThrowTypeError(napi_env env, napi_callback_info info) {
  napi_throw_type_error(env, "ERR_AMBER_TYPE", "native type error");
  return NULL;
}
static napi_value ThrowRangeError(napi_env env, napi_callback_info info) {
  napi_throw_range_error(env, "ERR_AMBER_RANGE", "native range error");
  return NULL;
}
static napi_value ThrowSyntaxError(napi_env env, napi_callback_info info) {
  node_api_throw_syntax_error(env, "ERR_AMBER_SYNTAX", "native syntax error");
  return NULL;
}
static napi_value ThrowValue(napi_env env, napi_callback_info info) {
  ARGS(1);
  CHECK(napi_throw(env, argv[0]));
  return NULL;
}

static napi_value CreateErrorKind(napi_env env, napi_callback_info info) {
  ARGS(3);
  int32_t kind;
  CHECK(napi_get_value_int32(env, argv[0], &kind));
  napi_value code = (argc > 1) ? argv[1] : NULL;
  napi_valuetype t;
  CHECK(napi_typeof(env, code, &t));
  if (t == napi_undefined) code = NULL;
  napi_value out;
  switch (kind) {
    case 0: CHECK(napi_create_error(env, code, argv[2], &out)); break;
    case 1: CHECK(napi_create_type_error(env, code, argv[2], &out)); break;
    case 2: CHECK(napi_create_range_error(env, code, argv[2], &out)); break;
    default: CHECK(node_api_create_syntax_error(env, code, argv[2], &out)); break;
  }
  return out;
}

static napi_value IsError(napi_env env, napi_callback_info info) {
  ARGS(1);
  bool r;
  CHECK(napi_is_error(env, argv[0], &r));
  return amber_make_bool(env, r);
}

/* throw, then inspect/clear the pending exception: [pending, message, pendingAfter] */
static napi_value PendingLifecycle(napi_env env, napi_callback_info info) {
  napi_throw_error(env, NULL, "pending-one");
  bool before = false, after = true;
  CHECK(napi_is_exception_pending(env, &before));
  napi_value exc, msg;
  CHECK(napi_get_and_clear_last_exception(env, &exc));
  CHECK(napi_get_named_property(env, exc, "message", &msg));
  CHECK(napi_is_exception_pending(env, &after));
  napi_value out;
  CHECK(napi_create_array(env, &out));
  CHECK(napi_set_element(env, out, 0, amber_make_bool(env, before)));
  CHECK(napi_set_element(env, out, 1, msg));
  CHECK(napi_set_element(env, out, 2, amber_make_bool(env, after)));
  return out;
}

/* While an exception is pending, JS-running calls must fail with napi_pending_exception. */
static napi_value CallWhilePending(napi_env env, napi_callback_info info) {
  ARGS(1);
  napi_throw_error(env, NULL, "ignored");
  napi_value undef, out;
  napi_get_undefined(env, &undef);
  napi_status st = napi_call_function(env, undef, argv[0], 0, NULL, &out);
  napi_value exc;
  napi_get_and_clear_last_exception(env, &exc);
  return amber_make_int(env, st);
}

/* A bad call followed by napi_get_last_error_info: [error_code, message] */
static napi_value LastErrorInfo(napi_env env, napi_callback_info info) {
  ARGS(1);
  int32_t v;
  napi_status st = napi_get_value_int32(env, argv[0], &v);
  const napi_extended_error_info* ei = NULL;
  napi_get_last_error_info(env, &ei);
  napi_value out, undef;
  const char* message = ei->error_message;
  napi_status code = ei->error_code;
  CHECK(napi_get_undefined(env, &undef));
  CHECK(napi_create_array(env, &out));
  CHECK(napi_set_element(env, out, 0, amber_make_int(env, st)));
  CHECK(napi_set_element(env, out, 1, message ? amber_make_str(env, message) : undef));
  CHECK(napi_set_element(env, out, 2, amber_make_int(env, code)));
  return out;
}

static napi_value FatalException(napi_env env, napi_callback_info info) {
  ARGS(1);
  CHECK(napi_fatal_exception(env, argv[0]));
  return NULL;
}

static napi_value Fatal(napi_env env, napi_callback_info info) {
  napi_fatal_error("amber_test_location", NAPI_AUTO_LENGTH, "amber fatal message", NAPI_AUTO_LENGTH);
  return NULL;
}

/* ---------- handle scopes ---------- */

static napi_value ManyHandles(napi_env env, napi_callback_info info) {
  ARGS(1);
  uint32_t n;
  CHECK(napi_get_value_uint32(env, argv[0], &n));
  double total = 0;
  for (uint32_t i = 0; i < n; i++) {
    napi_handle_scope scope;
    CHECK(napi_open_handle_scope(env, &scope));
    napi_value obj, v;
    CHECK(napi_create_object(env, &obj));
    CHECK(napi_create_uint32(env, i, &v));
    CHECK(napi_set_named_property(env, obj, "i", v));
    CHECK(napi_get_named_property(env, obj, "i", &v));
    uint32_t got;
    CHECK(napi_get_value_uint32(env, v, &got));
    total += got;
    CHECK(napi_close_handle_scope(env, scope));
  }
  napi_value out;
  CHECK(napi_create_double(env, total, &out));
  return out;
}

static napi_value EscapeObject(napi_env env, napi_callback_info info) {
  napi_escapable_handle_scope scope;
  CHECK(napi_open_escapable_handle_scope(env, &scope));
  napi_value obj, tag, escaped;
  CHECK(napi_create_object(env, &obj));
  CHECK(napi_create_string_utf8(env, "escaped", NAPI_AUTO_LENGTH, &tag));
  CHECK(napi_set_named_property(env, obj, "tag", tag));
  CHECK(napi_escape_handle(env, scope, obj, &escaped));
  CHECK(napi_close_escapable_handle_scope(env, scope));
  return escaped;
}

static napi_value EscapeTwice(napi_env env, napi_callback_info info) {
  napi_escapable_handle_scope scope;
  CHECK(napi_open_escapable_handle_scope(env, &scope));
  napi_value obj, escaped;
  CHECK(napi_create_object(env, &obj));
  CHECK(napi_escape_handle(env, scope, obj, &escaped));
  napi_status second = napi_escape_handle(env, scope, obj, &escaped);
  CHECK(napi_close_escapable_handle_scope(env, scope));
  return amber_make_int(env, second);
}

static napi_value ScopeMismatch(napi_env env, napi_callback_info info) {
  napi_handle_scope outer, inner;
  CHECK(napi_open_handle_scope(env, &outer));
  CHECK(napi_open_handle_scope(env, &inner));
  napi_status wrong = napi_close_handle_scope(env, outer);
  CHECK(napi_close_handle_scope(env, inner));
  CHECK(napi_close_handle_scope(env, outer));
  return amber_make_int(env, wrong);
}

/* ---------- references ---------- */

static napi_ref g_ref = NULL;

static napi_value RefCreate(napi_env env, napi_callback_info info) {
  ARGS(2);
  uint32_t count;
  CHECK(napi_get_value_uint32(env, argv[1], &count));
  if (g_ref) CHECK(napi_delete_reference(env, g_ref));
  CHECK(napi_create_reference(env, argv[0], count, &g_ref));
  return NULL;
}

static napi_value RefValue(napi_env env, napi_callback_info info) {
  napi_value out = NULL;
  CHECK(napi_get_reference_value(env, g_ref, &out));
  return out;
}

static napi_value RefRef(napi_env env, napi_callback_info info) {
  uint32_t n;
  CHECK(napi_reference_ref(env, g_ref, &n));
  return amber_make_int(env, n);
}

static napi_value RefUnref(napi_env env, napi_callback_info info) {
  uint32_t n;
  CHECK(napi_reference_unref(env, g_ref, &n));
  return amber_make_int(env, n);
}

static napi_value RefUnrefStatus(napi_env env, napi_callback_info info) {
  uint32_t n;
  return amber_make_int(env, napi_reference_unref(env, g_ref, &n));
}

static napi_value RefDelete(napi_env env, napi_callback_info info) {
  CHECK(napi_delete_reference(env, g_ref));
  g_ref = NULL;
  return NULL;
}

static napi_value RefPrimitiveStatus(napi_env env, napi_callback_info info) {
  ARGS(1);
  napi_ref r;
  napi_status st = napi_create_reference(env, argv[0], 0, &r);
  if (st == napi_ok) napi_delete_reference(env, r);
  return amber_make_int(env, st);
}

/* ---------- finalizers / instance data / misc ---------- */

static int g_finalizer_count = 0;
static int g_post_finalizer_count = 0;

static void CountFinalizer(napi_env env, void* data, void* hint) {
  (void)env; (void)data; (void)hint;
  g_finalizer_count++;
}

static void PostFinalizerCb(napi_env env, void* data, void* hint) {
  (void)env; (void)hint;
  g_post_finalizer_count += (int)(intptr_t)data;
}

static napi_value AddFinalizer(napi_env env, napi_callback_info info) {
  ARGS(1);
  CHECK(napi_add_finalizer(env, argv[0], NULL, CountFinalizer, NULL, NULL));
  return NULL;
}

static napi_value PostFinalizer(napi_env env, napi_callback_info info) {
  CHECK(node_api_post_finalizer(env, PostFinalizerCb, (void*)(intptr_t)5, NULL));
  return NULL;
}

static napi_value FinalizerCounts(napi_env env, napi_callback_info info) {
  napi_value out;
  CHECK(napi_create_array(env, &out));
  CHECK(napi_set_element(env, out, 0, amber_make_int(env, g_finalizer_count)));
  CHECK(napi_set_element(env, out, 1, amber_make_int(env, g_post_finalizer_count)));
  return out;
}

typedef struct { int counter; } Instance;

static napi_value NextInstanceCounter(napi_env env, napi_callback_info info) {
  Instance* inst;
  CHECK(napi_get_instance_data(env, (void**)&inst));
  inst->counter++;
  return amber_make_int(env, inst->counter);
}

static napi_value Versions(napi_env env, napi_callback_info info) {
  uint32_t v;
  const napi_node_version* nv;
  CHECK(napi_get_version(env, &v));
  CHECK(napi_get_node_version(env, &nv));
  napi_value out;
  CHECK(napi_create_array(env, &out));
  CHECK(napi_set_element(env, out, 0, amber_make_int(env, v)));
  CHECK(napi_set_element(env, out, 1, amber_make_int(env, nv->major)));
  CHECK(napi_set_element(env, out, 2, amber_make_str(env, nv->release)));
  return out;
}

static napi_value ModuleFile(napi_env env, napi_callback_info info) {
  const char* file;
  CHECK(node_api_get_module_file_name(env, &file));
  return amber_make_str(env, file);
}

static napi_value AdjustMemory(napi_env env, napi_callback_info info) {
  int64_t adjusted;
  CHECK(napi_adjust_external_memory(env, 1024, &adjusted));
  return amber_make_bool(env, adjusted > 0);
}

static void CleanupHook(void* arg) { (void)arg; }

static napi_value CleanupHookStatuses(napi_env env, napi_callback_info info) {
  napi_status add = napi_add_env_cleanup_hook(env, CleanupHook, NULL);
  napi_status remove = napi_remove_env_cleanup_hook(env, CleanupHook, NULL);
  napi_value out;
  CHECK(napi_create_array(env, &out));
  CHECK(napi_set_element(env, out, 0, amber_make_int(env, add)));
  CHECK(napi_set_element(env, out, 1, amber_make_int(env, remove)));
  return out;
}

static napi_value UvLoopStatus(napi_env env, napi_callback_info info) {
  struct uv_loop_s* loop = NULL;
  napi_status st = napi_get_uv_event_loop(env, &loop);
  return amber_make_int(env, st);
}

static napi_value Init(napi_env env, napi_value exports) {
  Instance* inst = calloc(1, sizeof(Instance));
  if (napi_set_instance_data(env, inst, NULL, NULL) != napi_ok) return NULL;
  napi_property_descriptor fns[] = {
      FN("callFunction", CallFunction), FN("callWithThis", CallWithThis), FN("tryCall", TryCall),
      FN("newInstance", NewInstance), FN("makeAdder", MakeAdder), FN("argInfo", ArgInfo),
      FN("isConstructCall", IsConstructCall), FN("returnThis", ReturnThis), FN("recurse", Recurse),
      FN("runScript", RunScript), FN("runScriptStatus", RunScriptStatus),
      FN("throwError", ThrowError), FN("throwErrorNoCode", ThrowErrorNoCode),
      FN("throwTypeError", ThrowTypeError), FN("throwRangeError", ThrowRangeError),
      FN("throwSyntaxError", ThrowSyntaxError), FN("throwValue", ThrowValue),
      FN("createErrorKind", CreateErrorKind), FN("isError", IsError),
      FN("pendingLifecycle", PendingLifecycle), FN("callWhilePending", CallWhilePending),
      FN("lastErrorInfo", LastErrorInfo), FN("fatalException", FatalException), FN("fatal", Fatal),
      FN("manyHandles", ManyHandles), FN("escapeObject", EscapeObject), FN("escapeTwice", EscapeTwice),
      FN("scopeMismatch", ScopeMismatch),
      FN("refCreate", RefCreate), FN("refValue", RefValue), FN("refRef", RefRef), FN("refUnref", RefUnref),
      FN("refUnrefStatus", RefUnrefStatus), FN("refDelete", RefDelete),
      FN("refPrimitiveStatus", RefPrimitiveStatus),
      FN("addFinalizer", AddFinalizer), FN("postFinalizer", PostFinalizer),
      FN("finalizerCounts", FinalizerCounts), FN("nextInstanceCounter", NextInstanceCounter),
      FN("versions", Versions), FN("moduleFile", ModuleFile), FN("adjustMemory", AdjustMemory),
      FN("cleanupHookStatuses", CleanupHookStatuses), FN("uvLoopStatus", UvLoopStatus),
  };
  if (napi_define_properties(env, exports, sizeof fns / sizeof fns[0], fns) != napi_ok) return NULL;
  return exports;
}

NAPI_MODULE(addon, Init)
