#include "napi.h"

#include <string.h>

/* Non-hello pattern: read two number args and return their sum. */
static napi_value Add(napi_env env, napi_callback_info info) {
  size_t argc = 2;
  napi_value argv[2];
  napi_get_cb_info(env, info, &argc, argv, 0, 0);
  if (argc < 2) {
    napi_value zero;
    napi_create_double(env, 0.0, &zero);
    return zero;
  }

  napi_valuetype t0 = napi_undefined;
  napi_valuetype t1 = napi_undefined;
  napi_typeof(env, argv[0], &t0);
  napi_typeof(env, argv[1], &t1);
  if (t0 != napi_number || t1 != napi_number) {
    napi_value zero;
    napi_create_double(env, 0.0, &zero);
    return zero;
  }

  double a = 0.0;
  double b = 0.0;
  napi_get_value_double(env, argv[0], &a);
  napi_get_value_double(env, argv[1], &b);

  napi_value result;
  napi_create_double(env, a + b, &result);
  return result;
}

/* Second non-hello pattern: read one UTF-8 string and echo a prefixed copy. */
static napi_value Echo(napi_env env, napi_callback_info info) {
  size_t argc = 1;
  napi_value argv[1];
  napi_get_cb_info(env, info, &argc, argv, 0, 0);
  if (argc < 1) {
    napi_value empty;
    napi_create_string_utf8(env, "", 0, &empty);
    return empty;
  }

  char buf[256];
  size_t copied = 0;
  if (napi_get_value_string_utf8(env, argv[0], buf, sizeof(buf), &copied) != napi_ok) {
    napi_value empty;
    napi_create_string_utf8(env, "", 0, &empty);
    return empty;
  }

  char out[300];
  const char *prefix = "echo:";
  size_t plen = strlen(prefix);
  if (plen + copied >= sizeof(out)) {
    copied = sizeof(out) - plen - 1;
  }
  memcpy(out, prefix, plen);
  memcpy(out + plen, buf, copied);
  out[plen + copied] = '\0';

  napi_value result;
  napi_create_string_utf8(env, out, plen + copied, &result);
  return result;
}

napi_value napi_register_module_v1(napi_env env, napi_value exports) {
  napi_value add_fn;
  napi_create_function(env, "add", 3, Add, 0, &add_fn);
  napi_set_named_property(env, exports, "add", add_fn);

  napi_value echo_fn;
  napi_create_function(env, "echo", 4, Echo, 0, &echo_fn);
  napi_set_named_property(env, exports, "echo", echo_fn);
  return exports;
}
