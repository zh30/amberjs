#include <pthread.h>
#include <unistd.h>

#include "common.h"

/* ---------- promises ---------- */

static napi_value PromiseSettled(napi_env env, napi_callback_info info) {
  ARGS(2);
  bool resolve;
  CHECK(napi_get_value_bool(env, argv[0], &resolve));
  napi_deferred d;
  napi_value promise;
  CHECK(napi_create_promise(env, &d, &promise));
  CHECK(resolve ? napi_resolve_deferred(env, d, argv[1]) : napi_reject_deferred(env, d, argv[1]));
  return promise;
}

static napi_deferred g_deferred = NULL;

static napi_value MakeDeferred(napi_env env, napi_callback_info info) {
  napi_value promise;
  CHECK(napi_create_promise(env, &g_deferred, &promise));
  return promise;
}

static napi_value SettleDeferred(napi_env env, napi_callback_info info) {
  ARGS(2);
  bool resolve;
  CHECK(napi_get_value_bool(env, argv[0], &resolve));
  napi_deferred d = g_deferred;
  g_deferred = NULL;
  CHECK(resolve ? napi_resolve_deferred(env, d, argv[1]) : napi_reject_deferred(env, d, argv[1]));
  return NULL;
}

static napi_value IsPromise(napi_env env, napi_callback_info info) {
  ARGS(1);
  bool r;
  CHECK(napi_is_promise(env, argv[0], &r));
  return amber_make_bool(env, r);
}

/* ---------- async work ---------- */

typedef struct {
  napi_async_work work;
  napi_deferred deferred;
  napi_ref callback;
  int64_t n;
  int64_t result;
  bool fail;
  pthread_t exec_thread;
  pthread_t main_thread;
  int sleep_ms;
} Compute;

static void ComputeExecute(napi_env env, void* data) {
  Compute* c = data;
  c->exec_thread = pthread_self();
  if (c->sleep_ms) usleep((useconds_t)c->sleep_ms * 1000);
  int64_t s = 0;
  for (int64_t i = 1; i <= c->n; i++) s += i;
  c->result = s;
}

static void ComputeComplete(napi_env env, napi_status status, void* data) {
  Compute* c = data;
  napi_value result;
  bool off_thread = !pthread_equal(c->exec_thread, c->main_thread);
  if (status == napi_cancelled) {
    napi_value msg, err;
    napi_create_string_utf8(env, "cancelled", NAPI_AUTO_LENGTH, &msg);
    napi_create_error(env, NULL, msg, &err);
    if (c->deferred) napi_reject_deferred(env, c->deferred, err);
  } else if (c->fail) {
    napi_value msg, err;
    napi_create_string_utf8(env, "compute failed", NAPI_AUTO_LENGTH, &msg);
    napi_create_error(env, NULL, msg, &err);
    napi_reject_deferred(env, c->deferred, err);
  } else {
    napi_value obj;
    napi_create_object(env, &obj);
    napi_set_named_property(env, obj, "sum", amber_make_int(env, c->result));
    napi_set_named_property(env, obj, "offThread", amber_make_bool(env, off_thread));
    napi_set_named_property(env, obj, "status", amber_make_int(env, status));
    result = obj;
    if (c->deferred) {
      napi_resolve_deferred(env, c->deferred, result);
    } else {
      napi_value cb, recv, argv[2], ret;
      napi_get_reference_value(env, c->callback, &cb);
      napi_get_null(env, &argv[0]);
      argv[1] = result;
      napi_get_undefined(env, &recv);
      napi_call_function(env, recv, cb, 2, argv, &ret);
    }
  }
  if (c->callback) napi_delete_reference(env, c->callback);
  napi_delete_async_work(env, c->work);
  free(c);
}

static Compute* NewCompute(napi_env env, int64_t n, bool fail, int sleep_ms, napi_value name_src) {
  Compute* c = calloc(1, sizeof *c);
  c->n = n;
  c->fail = fail;
  c->sleep_ms = sleep_ms;
  c->main_thread = pthread_self();
  napi_value name;
  napi_create_string_utf8(env, "amber-test-work", NAPI_AUTO_LENGTH, &name);
  (void)name_src;
  if (napi_create_async_work(env, NULL, name, ComputeExecute, ComputeComplete, c, &c->work) != napi_ok) {
    free(c);
    return NULL;
  }
  return c;
}

static napi_value ComputeCallback(napi_env env, napi_callback_info info) {
  ARGS(2);
  int64_t n;
  CHECK(napi_get_value_int64(env, argv[0], &n));
  Compute* c = NewCompute(env, n, false, 0, NULL);
  if (!c) return NULL;
  CHECK(napi_create_reference(env, argv[1], 1, &c->callback));
  CHECK(napi_queue_async_work(env, c->work));
  return NULL;
}

static napi_value ComputePromise(napi_env env, napi_callback_info info) {
  ARGS(2);
  int64_t n;
  bool fail;
  CHECK(napi_get_value_int64(env, argv[0], &n));
  CHECK(napi_get_value_bool(env, argv[1], &fail));
  Compute* c = NewCompute(env, n, fail, 0, NULL);
  if (!c) return NULL;
  napi_value promise;
  CHECK(napi_create_promise(env, &c->deferred, &promise));
  CHECK(napi_queue_async_work(env, c->work));
  return promise;
}

/* Queue `count` slow jobs, then cancel the last one: with 4 pool threads it has not started yet. */
static napi_value ComputeCancel(napi_env env, napi_callback_info info) {
  ARGS(1);
  uint32_t count;
  CHECK(napi_get_value_uint32(env, argv[0], &count));
  napi_value promises;
  CHECK(napi_create_array(env, &promises));
  napi_value out;
  CHECK(napi_create_object(env, &out));
  for (uint32_t i = 0; i < count; i++) {
    Compute* c = NewCompute(env, 10, false, 60, NULL);
    if (!c) return NULL;
    napi_value p;
    CHECK(napi_create_promise(env, &c->deferred, &p));
    CHECK(napi_set_element(env, promises, i, p));
    CHECK(napi_queue_async_work(env, c->work));
    if (i == count - 1) {
      napi_status st = napi_cancel_async_work(env, c->work);
      CHECK(napi_set_named_property(env, out, "cancelStatus", amber_make_int(env, st)));
    }
  }
  CHECK(napi_set_named_property(env, out, "promises", promises));
  return out;
}

static napi_value DoubleCancel(napi_env env, napi_callback_info info) {
  ARGS(0);
  /* Cancelling work that is not queued is a generic failure, like libuv. */
  Compute* c = NewCompute(env, 1, false, 0, NULL);
  if (!c) return NULL;
  napi_status st = napi_cancel_async_work(env, c->work);
  napi_delete_async_work(env, c->work);
  free(c);
  return amber_make_int(env, st);
}

/* ---------- thread-safe functions ---------- */

typedef struct {
  napi_threadsafe_function tsfn;
  napi_deferred deferred;
  int count;
  int mode; /* 0 plain, 1 blocking with queue size 1 */
} Producer;

static void* ProducerThread(void* arg) {
  Producer* p = arg;
  for (int i = 0; i < p->count; i++) {
    int* v = malloc(sizeof *v);
    *v = i;
    napi_status st = napi_call_threadsafe_function(p->tsfn, v, napi_tsfn_blocking);
    if (st != napi_ok) free(v);
  }
  napi_release_threadsafe_function(p->tsfn, napi_tsfn_release);
  return NULL;
}

static void TsfnCallJs(napi_env env, napi_value js_cb, void* context, void* data) {
  int* v = data;
  if (env != NULL && js_cb != NULL) {
    napi_value recv, argv[2], ret;
    napi_get_undefined(env, &recv);
    napi_create_int32(env, *v, &argv[0]);
    napi_create_string_utf8(env, (const char*)context, NAPI_AUTO_LENGTH, &argv[1]);
    napi_call_function(env, recv, js_cb, 2, argv, &ret);
  }
  free(v);
}

static void TsfnFinalize(napi_env env, void* finalize_data, void* context) {
  Producer* p = finalize_data;
  napi_value done;
  napi_get_boolean(env, true, &done);
  napi_resolve_deferred(env, p->deferred, done);
  free(p);
}

static napi_value TsfnProduce(napi_env env, napi_callback_info info) {
  ARGS(3);
  int32_t count, mode;
  CHECK(napi_get_value_int32(env, argv[1], &count));
  CHECK(napi_get_value_int32(env, argv[2], &mode));
  Producer* p = calloc(1, sizeof *p);
  p->count = count;
  p->mode = mode;
  napi_value name, promise;
  CHECK(napi_create_string_utf8(env, "amber-tsfn", NAPI_AUTO_LENGTH, &name));
  CHECK(napi_create_promise(env, &p->deferred, &promise));
  CHECK(napi_create_threadsafe_function(env, argv[0], NULL, name, mode == 1 ? 1 : 0, 1, p, TsfnFinalize,
                                        "tsfn-context", TsfnCallJs, &p->tsfn));
  pthread_t t;
  pthread_create(&t, NULL, ProducerThread, p);
  pthread_detach(t);
  return promise;
}

/* A call_js_cb of NULL invokes the function with no arguments. */
static void* DefaultCallThread(void* arg) {
  napi_threadsafe_function f = arg;
  napi_call_threadsafe_function(f, NULL, napi_tsfn_blocking);
  napi_call_threadsafe_function(f, NULL, napi_tsfn_blocking);
  napi_release_threadsafe_function(f, napi_tsfn_release);
  return NULL;
}

static napi_value TsfnDefaultCall(napi_env env, napi_callback_info info) {
  ARGS(1);
  napi_value name;
  napi_threadsafe_function f;
  CHECK(napi_create_string_utf8(env, "amber-tsfn-default", NAPI_AUTO_LENGTH, &name));
  CHECK(napi_create_threadsafe_function(env, argv[0], NULL, name, 0, 1, NULL, NULL, NULL, NULL, &f));
  pthread_t t;
  pthread_create(&t, NULL, DefaultCallThread, f);
  pthread_detach(t);
  return NULL;
}

static void NoopCallJs(napi_env env, napi_value js_cb, void* context, void* data) {}

/* From the JS thread nothing can drain the queue, so a queue of 1 is full on the second call. */
static napi_value TsfnQueueFull(napi_env env, napi_callback_info info) {
  ARGS(1);
  napi_value name;
  napi_threadsafe_function f;
  CHECK(napi_create_string_utf8(env, "amber-tsfn-full", NAPI_AUTO_LENGTH, &name));
  CHECK(napi_create_threadsafe_function(env, argv[0], NULL, name, 1, 1, NULL, NULL, NULL, NoopCallJs, &f));
  napi_status s1 = napi_call_threadsafe_function(f, NULL, napi_tsfn_nonblocking);
  napi_status s2 = napi_call_threadsafe_function(f, NULL, napi_tsfn_nonblocking);
  void* ctx = (void*)1;
  napi_status s3 = napi_get_threadsafe_function_context(f, &ctx);
  napi_status s4 = napi_release_threadsafe_function(f, napi_tsfn_abort);
  napi_status s5 = napi_call_threadsafe_function(f, NULL, napi_tsfn_nonblocking);
  napi_value out;
  CHECK(napi_create_array(env, &out));
  napi_status all[5] = {s1, s2, s3, s4, s5};
  for (uint32_t i = 0; i < 5; i++) CHECK(napi_set_element(env, out, i, amber_make_int(env, all[i])));
  CHECK(napi_set_element(env, out, 5, amber_make_bool(env, ctx == NULL)));
  return out;
}

/* An unref'd thread-safe function must not keep the event loop alive. */
static napi_value TsfnUnref(napi_env env, napi_callback_info info) {
  ARGS(1);
  napi_value name;
  napi_threadsafe_function f;
  CHECK(napi_create_string_utf8(env, "amber-tsfn-unref", NAPI_AUTO_LENGTH, &name));
  CHECK(napi_create_threadsafe_function(env, argv[0], NULL, name, 0, 1, NULL, NULL, NULL, NoopCallJs, &f));
  CHECK(napi_unref_threadsafe_function(env, f));
  return NULL;
}

/* ---------- async context / make_callback ---------- */

static napi_value MakeCallback(napi_env env, napi_callback_info info) {
  ARGS(3);
  napi_async_context ctx;
  napi_value resource, name;
  CHECK(napi_create_object(env, &resource));
  CHECK(napi_create_string_utf8(env, "amber-async-ctx", NAPI_AUTO_LENGTH, &name));
  CHECK(napi_async_init(env, resource, name, &ctx));
  napi_value result;
  napi_status st = napi_make_callback(env, ctx, argv[0], argv[1], 1, &argv[2], &result);
  napi_async_destroy(env, ctx);
  if (st != napi_ok) {
    bool pending;
    napi_is_exception_pending(env, &pending);
    if (pending) return NULL;
    amber_fail(env, "napi_make_callback", st);
    return NULL;
  }
  return result;
}

static napi_value CallbackScope(napi_env env, napi_callback_info info) {
  ARGS(2);
  napi_async_context ctx;
  napi_value resource, name;
  CHECK(napi_create_object(env, &resource));
  CHECK(napi_create_string_utf8(env, "amber-cb-scope", NAPI_AUTO_LENGTH, &name));
  CHECK(napi_async_init(env, resource, name, &ctx));
  napi_callback_scope scope;
  CHECK(napi_open_callback_scope(env, resource, ctx, &scope));
  napi_value recv, result;
  CHECK(napi_get_undefined(env, &recv));
  CHECK(napi_call_function(env, recv, argv[0], 0, NULL, &result));
  CHECK(napi_close_callback_scope(env, scope));
  CHECK(napi_async_destroy(env, ctx));
  return result;
}

static napi_value Init(napi_env env, napi_value exports) {
  napi_property_descriptor fns[] = {
      FN("promiseSettled", PromiseSettled), FN("makeDeferred", MakeDeferred),
      FN("settleDeferred", SettleDeferred), FN("isPromise", IsPromise),
      FN("computeCallback", ComputeCallback), FN("computePromise", ComputePromise),
      FN("computeCancel", ComputeCancel), FN("doubleCancel", DoubleCancel),
      FN("tsfnProduce", TsfnProduce), FN("tsfnDefaultCall", TsfnDefaultCall),
      FN("tsfnQueueFull", TsfnQueueFull), FN("tsfnUnref", TsfnUnref),
      FN("makeCallback", MakeCallback), FN("callbackScope", CallbackScope),
  };
  if (napi_define_properties(env, exports, sizeof fns / sizeof fns[0], fns) != napi_ok) return NULL;
  return exports;
}

NAPI_MODULE(addon, Init)
