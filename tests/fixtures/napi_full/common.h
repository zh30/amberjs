#ifndef AMBER_NAPI_FULL_COMMON_H
#define AMBER_NAPI_FULL_COMMON_H

#ifndef NAPI_VERSION
#define NAPI_VERSION 10
#endif
#include <node_api.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void amber_fail(napi_env env, const char* expr, napi_status status) {
  const napi_extended_error_info* info = NULL;
  napi_get_last_error_info(env, &info);
  char msg[128];
  snprintf(msg, sizeof msg, "%s", (info && info->error_message) ? info->error_message : "?");
  bool pending = false;
  napi_is_exception_pending(env, &pending);
  if (pending) return;
  char buf[320];
  snprintf(buf, sizeof buf, "napi call failed: %s (status %d: %s)", expr, (int)status, msg);
  napi_throw_error(env, "ERR_TEST_NAPI", buf);
}

#define CHECK(call)                      \
  do {                                   \
    napi_status status_ = (call);        \
    if (status_ != napi_ok) {            \
      amber_fail(env, #call, status_);   \
      return NULL;                       \
    }                                    \
  } while (0)

#define ARGS(n)                                                              \
  size_t argc = (n);                                                         \
  napi_value argv[(n) > 0 ? (n) : 1];                                        \
  napi_value this_arg;                                                       \
  void* cb_data;                                                             \
  CHECK(napi_get_cb_info(env, info, &argc, argv, &this_arg, &cb_data))

#define FN(js_name, cfn) \
  { js_name, NULL, cfn, NULL, NULL, NULL, napi_default, NULL }

static napi_value amber_make_int(napi_env env, int64_t v) {
  napi_value out = NULL;
  napi_create_int64(env, v, &out);
  return out;
}

static napi_value amber_make_bool(napi_env env, bool v) {
  napi_value out = NULL;
  napi_get_boolean(env, v, &out);
  return out;
}

static napi_value amber_make_str(napi_env env, const char* s) {
  napi_value out = NULL;
  napi_create_string_utf8(env, s, NAPI_AUTO_LENGTH, &out);
  return out;
}

#endif
