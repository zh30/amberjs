/*
 * Registration variants, selected at compile time:
 *   (default)         NAPI_MODULE_INIT (NAPI_VERSION 10) with per-env instance data
 *   -DLEGACY          napi_module_register from a constructor
 *   -DEXPORT_FUNCTION init returns a function that replaces module.exports
 *   -DNO_REGISTRATION no init symbol and no registration call
 *   -DNAPI_VERSION=N  changes the node_api_module_get_api_version_v1 value
 */
#include "common.h"

#ifdef NO_REGISTRATION
int amber_unregistered_symbol(void) { return 1; }
#else

typedef struct {
  int counter;
} Instance;

static napi_value Next(napi_env env, napi_callback_info info) {
  ARGS(0);
  Instance* inst;
  CHECK(napi_get_instance_data(env, (void**)&inst));
  return amber_make_int(env, ++inst->counter);
}

static napi_value Hello(napi_env env, napi_callback_info info) {
  napi_value out;
  CHECK(napi_create_string_utf8(env, "hello", NAPI_AUTO_LENGTH, &out));
  return out;
}

static void FreeInstance(napi_env env, void* data, void* hint) { free(data); }

static napi_value Setup(napi_env env, napi_value exports) {
  Instance* inst = calloc(1, sizeof *inst);
  if (napi_set_instance_data(env, inst, FreeInstance, NULL) != napi_ok) return NULL;
#ifdef EXPORT_FUNCTION
  napi_value fn;
  if (napi_create_function(env, "replaced", NAPI_AUTO_LENGTH, Hello, NULL, &fn) != napi_ok) return NULL;
  napi_value prop;
  napi_create_int32(env, 7, &prop);
  napi_set_named_property(env, fn, "marker", prop);
  return fn;
#else
  napi_property_descriptor props[] = {FN("next", Next), FN("hello", Hello)};
  if (napi_define_properties(env, exports, 2, props) != napi_ok) return NULL;
  napi_value pre;
  bool has;
  napi_has_named_property(env, exports, "preexisting", &has);
  napi_get_boolean(env, has, &pre);
  napi_set_named_property(env, exports, "sawPreexisting", pre);
  return exports;
#endif
}

#ifdef LEGACY
static napi_module g_module = {1, 0, __FILE__, Setup, "legacy_addon", NULL, {0}};
#if defined(__GNUC__)
__attribute__((constructor)) static void RegisterLegacy(void) { napi_module_register(&g_module); }
#endif
#else
NAPI_MODULE_INIT() { return Setup(env, exports); }
#endif

#endif
