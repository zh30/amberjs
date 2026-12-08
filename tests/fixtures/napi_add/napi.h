#ifndef AMBER_NAPI_ADD_H
#define AMBER_NAPI_ADD_H

#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct napi_env__ *napi_env;
typedef struct napi_value__ *napi_value;
typedef struct napi_callback_info__ *napi_callback_info;
typedef napi_value (*napi_callback)(napi_env env, napi_callback_info info);
typedef int napi_status;
typedef int napi_valuetype;

#define napi_ok 0
#define napi_generic_failure 1
#define napi_number_expected 3
#define napi_string_expected 4

#define napi_undefined 0
#define napi_null 1
#define napi_boolean 2
#define napi_number 3
#define napi_string 4
#define napi_object 6
#define napi_function 7

napi_status napi_create_string_utf8(napi_env env, const char *str, size_t length,
                                    napi_value *result);
napi_status napi_create_function(napi_env env, const char *utf8name, size_t length,
                                 napi_callback cb, void *data, napi_value *result);
napi_status napi_set_named_property(napi_env env, napi_value object, const char *utf8name,
                                    napi_value value);
napi_status napi_get_cb_info(napi_env env, napi_callback_info cbinfo, size_t *argc,
                             napi_value *argv, napi_value *this_arg, void **data);
napi_status napi_create_double(napi_env env, double value, napi_value *result);
napi_status napi_get_value_double(napi_env env, napi_value value, double *result);
napi_status napi_get_value_string_utf8(napi_env env, napi_value value, char *buf,
                                       size_t bufsize, size_t *result);
napi_status napi_typeof(napi_env env, napi_value value, napi_valuetype *result);

#ifdef __cplusplus
}
#endif

#endif
