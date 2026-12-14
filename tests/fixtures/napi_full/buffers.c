#include "common.h"

static napi_value CreateArrayBuffer(napi_env env, napi_callback_info info) {
  ARGS(1);
  uint32_t n;
  CHECK(napi_get_value_uint32(env, argv[0], &n));
  void* data = NULL;
  napi_value ab;
  CHECK(napi_create_arraybuffer(env, n, &data, &ab));
  for (uint32_t i = 0; i < n; i++) ((uint8_t*)data)[i] = (uint8_t)(i + 1);
  return ab;
}

static napi_value ArrayBufferInfo(napi_env env, napi_callback_info info) {
  ARGS(1);
  void* data = NULL;
  size_t len = 0;
  CHECK(napi_get_arraybuffer_info(env, argv[0], &data, &len));
  uint32_t sum = 0;
  for (size_t i = 0; i < len; i++) sum += ((uint8_t*)data)[i];
  napi_value out;
  CHECK(napi_create_array(env, &out));
  CHECK(napi_set_element(env, out, 0, amber_make_int(env, (int64_t)len)));
  CHECK(napi_set_element(env, out, 1, amber_make_int(env, sum)));
  return out;
}

static napi_value FillArrayBuffer(napi_env env, napi_callback_info info) {
  ARGS(2);
  int32_t byte;
  void* data = NULL;
  size_t len = 0;
  CHECK(napi_get_value_int32(env, argv[1], &byte));
  CHECK(napi_get_arraybuffer_info(env, argv[0], &data, &len));
  memset(data, byte, len);
  return NULL;
}

static napi_value IsKind(napi_env env, napi_callback_info info) {
  ARGS(2);
  char kind[16];
  size_t n;
  CHECK(napi_get_value_string_utf8(env, argv[1], kind, sizeof kind, &n));
  bool r = false;
  if (strcmp(kind, "arraybuffer") == 0) CHECK(napi_is_arraybuffer(env, argv[0], &r));
  else if (strcmp(kind, "typedarray") == 0) CHECK(napi_is_typedarray(env, argv[0], &r));
  else if (strcmp(kind, "dataview") == 0) CHECK(napi_is_dataview(env, argv[0], &r));
  else if (strcmp(kind, "buffer") == 0) CHECK(napi_is_buffer(env, argv[0], &r));
  else if (strcmp(kind, "detached") == 0) CHECK(napi_is_detached_arraybuffer(env, argv[0], &r));
  return amber_make_bool(env, r);
}

static napi_value CreateTypedArray(napi_env env, napi_callback_info info) {
  ARGS(4);
  int32_t type;
  uint32_t length, offset;
  CHECK(napi_get_value_int32(env, argv[0], &type));
  CHECK(napi_get_value_uint32(env, argv[1], &length));
  CHECK(napi_get_value_uint32(env, argv[3], &offset));
  napi_value out;
  CHECK(napi_create_typedarray(env, (napi_typedarray_type)type, length, argv[2], offset, &out));
  return out;
}

static napi_value TypedArrayInfo(napi_env env, napi_callback_info info) {
  ARGS(1);
  napi_typedarray_type type;
  size_t length, offset;
  void* data;
  napi_value ab;
  CHECK(napi_get_typedarray_info(env, argv[0], &type, &length, &data, &ab, &offset));
  void* ab_data;
  size_t ab_len;
  CHECK(napi_get_arraybuffer_info(env, ab, &ab_data, &ab_len));
  napi_value obj;
  CHECK(napi_create_object(env, &obj));
  CHECK(napi_set_named_property(env, obj, "type", amber_make_int(env, type)));
  CHECK(napi_set_named_property(env, obj, "length", amber_make_int(env, (int64_t)length)));
  CHECK(napi_set_named_property(env, obj, "byteOffset", amber_make_int(env, (int64_t)offset)));
  CHECK(napi_set_named_property(env, obj, "buffer", ab));
  CHECK(napi_set_named_property(env, obj, "dataOffsetMatches",
                                amber_make_bool(env, (uint8_t*)data == (uint8_t*)ab_data + offset)));
  return obj;
}

static napi_value CreateDataView(napi_env env, napi_callback_info info) {
  ARGS(3);
  uint32_t length, offset;
  CHECK(napi_get_value_uint32(env, argv[0], &length));
  CHECK(napi_get_value_uint32(env, argv[2], &offset));
  napi_value out;
  CHECK(napi_create_dataview(env, length, argv[1], offset, &out));
  return out;
}

static napi_value DataViewInfo(napi_env env, napi_callback_info info) {
  ARGS(1);
  size_t length, offset;
  void* data;
  napi_value ab;
  CHECK(napi_get_dataview_info(env, argv[0], &length, &data, &ab, &offset));
  napi_value obj;
  CHECK(napi_create_object(env, &obj));
  CHECK(napi_set_named_property(env, obj, "byteLength", amber_make_int(env, (int64_t)length)));
  CHECK(napi_set_named_property(env, obj, "byteOffset", amber_make_int(env, (int64_t)offset)));
  CHECK(napi_set_named_property(env, obj, "buffer", ab));
  return obj;
}

static napi_value Detach(napi_env env, napi_callback_info info) {
  ARGS(1);
  CHECK(napi_detach_arraybuffer(env, argv[0]));
  return NULL;
}

static napi_value DetachStatus(napi_env env, napi_callback_info info) {
  ARGS(1);
  return amber_make_int(env, napi_detach_arraybuffer(env, argv[0]));
}

/* ---------- external memory ---------- */

static uint8_t g_external_bytes[8] = {10, 20, 30, 40, 50, 60, 70, 80};
static int g_external_ab_finalized = 0;
static int g_external_buf_finalized = 0;

static void ExternalAbFinalize(napi_env env, void* data, void* hint) {
  (void)env; (void)hint;
  if (data == g_external_bytes) g_external_ab_finalized++;
}

static void ExternalBufFinalize(napi_env env, void* data, void* hint) {
  (void)env; (void)hint;
  free(data);
  g_external_buf_finalized++;
}

static napi_value ExternalArrayBuffer(napi_env env, napi_callback_info info) {
  napi_value out;
  CHECK(napi_create_external_arraybuffer(env, g_external_bytes, sizeof g_external_bytes,
                                         ExternalAbFinalize, NULL, &out));
  return out;
}

static napi_value ExternalBuffer(napi_env env, napi_callback_info info) {
  char* mem = strdup("external-buffer");
  napi_value out;
  CHECK(napi_create_external_buffer(env, strlen(mem), mem, ExternalBufFinalize, NULL, &out));
  return out;
}

static napi_value ExternalCounts(napi_env env, napi_callback_info info) {
  napi_value out;
  CHECK(napi_create_array(env, &out));
  CHECK(napi_set_element(env, out, 0, amber_make_int(env, g_external_ab_finalized)));
  CHECK(napi_set_element(env, out, 1, amber_make_int(env, g_external_buf_finalized)));
  return out;
}

static napi_value SetExternalByte(napi_env env, napi_callback_info info) {
  ARGS(2);
  uint32_t idx, v;
  CHECK(napi_get_value_uint32(env, argv[0], &idx));
  CHECK(napi_get_value_uint32(env, argv[1], &v));
  g_external_bytes[idx] = (uint8_t)v;
  return NULL;
}

/* ---------- Buffer ---------- */

static napi_value CreateBuffer(napi_env env, napi_callback_info info) {
  ARGS(1);
  uint32_t n;
  CHECK(napi_get_value_uint32(env, argv[0], &n));
  void* data = NULL;
  napi_value out;
  CHECK(napi_create_buffer(env, n, &data, &out));
  for (uint32_t i = 0; i < n; i++) ((char*)data)[i] = (char)('a' + (i % 26));
  return out;
}

static napi_value CreateBufferCopy(napi_env env, napi_callback_info info) {
  ARGS(0);
  const char* text = "copied buffer";
  void* data = NULL;
  napi_value out;
  CHECK(napi_create_buffer_copy(env, strlen(text), text, &data, &out));
  ((char*)data)[0] = 'C';
  return out;
}

static napi_value BufferInfo(napi_env env, napi_callback_info info) {
  ARGS(1);
  void* data = NULL;
  size_t len = 0;
  CHECK(napi_get_buffer_info(env, argv[0], &data, &len));
  uint32_t sum = 0;
  for (size_t i = 0; i < len; i++) sum += ((uint8_t*)data)[i];
  napi_value out;
  CHECK(napi_create_array(env, &out));
  CHECK(napi_set_element(env, out, 0, amber_make_int(env, (int64_t)len)));
  CHECK(napi_set_element(env, out, 1, amber_make_int(env, sum)));
  return out;
}

/* Uppercases bytes in place: proves JS and native see the same memory. */
static napi_value UppercaseInPlace(napi_env env, napi_callback_info info) {
  ARGS(1);
  void* data = NULL;
  size_t len = 0;
  CHECK(napi_get_buffer_info(env, argv[0], &data, &len));
  for (size_t i = 0; i < len; i++) {
    char c = ((char*)data)[i];
    if (c >= 'a' && c <= 'z') ((char*)data)[i] = (char)(c - 32);
  }
  return argv[0];
}

static napi_value Init(napi_env env, napi_value exports) {
  napi_property_descriptor fns[] = {
      FN("createArrayBuffer", CreateArrayBuffer), FN("arrayBufferInfo", ArrayBufferInfo),
      FN("fillArrayBuffer", FillArrayBuffer), FN("isKind", IsKind),
      FN("createTypedArray", CreateTypedArray), FN("typedArrayInfo", TypedArrayInfo),
      FN("createDataView", CreateDataView), FN("dataViewInfo", DataViewInfo),
      FN("detach", Detach), FN("detachStatus", DetachStatus),
      FN("externalArrayBuffer", ExternalArrayBuffer), FN("externalBuffer", ExternalBuffer),
      FN("externalCounts", ExternalCounts), FN("setExternalByte", SetExternalByte),
      FN("createBuffer", CreateBuffer), FN("createBufferCopy", CreateBufferCopy),
      FN("bufferInfo", BufferInfo), FN("uppercaseInPlace", UppercaseInPlace),
  };
  if (napi_define_properties(env, exports, sizeof fns / sizeof fns[0], fns) != napi_ok) return NULL;
  return exports;
}

NAPI_MODULE(addon, Init)
