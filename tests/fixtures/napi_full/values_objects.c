#include "common.h"

/* ---------- primitive values ---------- */

static napi_value TypeOf(napi_env env, napi_callback_info info) {
  ARGS(1);
  napi_valuetype t;
  CHECK(napi_typeof(env, argv[0], &t));
  static const char* names[] = {"undefined", "null",   "boolean", "number",   "string",
                                "symbol",    "object", "function", "external", "bigint"};
  return amber_make_str(env, names[t]);
}

static napi_value RoundInt32(napi_env env, napi_callback_info info) {
  ARGS(1);
  int32_t v;
  CHECK(napi_get_value_int32(env, argv[0], &v));
  napi_value out;
  CHECK(napi_create_int32(env, v, &out));
  return out;
}

static napi_value RoundUint32(napi_env env, napi_callback_info info) {
  ARGS(1);
  uint32_t v;
  CHECK(napi_get_value_uint32(env, argv[0], &v));
  napi_value out;
  CHECK(napi_create_uint32(env, v, &out));
  return out;
}

static napi_value RoundInt64(napi_env env, napi_callback_info info) {
  ARGS(1);
  int64_t v;
  CHECK(napi_get_value_int64(env, argv[0], &v));
  napi_value out;
  CHECK(napi_create_int64(env, v, &out));
  return out;
}

static napi_value RoundDouble(napi_env env, napi_callback_info info) {
  ARGS(1);
  double v;
  CHECK(napi_get_value_double(env, argv[0], &v));
  napi_value out;
  CHECK(napi_create_double(env, v, &out));
  return out;
}

/* Returns the napi_status of reading `argv[0]` as the requested kind. */
static napi_value StatusOfGet(napi_env env, napi_callback_info info) {
  ARGS(2);
  char kind[16];
  size_t n;
  CHECK(napi_get_value_string_utf8(env, argv[1], kind, sizeof kind, &n));
  napi_status st;
  if (strcmp(kind, "double") == 0) { double d; st = napi_get_value_double(env, argv[0], &d); }
  else if (strcmp(kind, "int32") == 0) { int32_t d; st = napi_get_value_int32(env, argv[0], &d); }
  else if (strcmp(kind, "bool") == 0) { bool d; st = napi_get_value_bool(env, argv[0], &d); }
  else if (strcmp(kind, "string") == 0) { char b[4]; size_t l; st = napi_get_value_string_utf8(env, argv[0], b, sizeof b, &l); }
  else if (strcmp(kind, "bigint") == 0) { int64_t d; bool l; st = napi_get_value_bigint_int64(env, argv[0], &d, &l); }
  else if (strcmp(kind, "date") == 0) { double d; st = napi_get_date_value(env, argv[0], &d); }
  else if (strcmp(kind, "array") == 0) { uint32_t d; st = napi_get_array_length(env, argv[0], &d); }
  else st = napi_generic_failure;
  return amber_make_int(env, st);
}

static napi_value NotBool(napi_env env, napi_callback_info info) {
  ARGS(1);
  bool b;
  CHECK(napi_get_value_bool(env, argv[0], &b));
  return amber_make_bool(env, !b);
}

static napi_value GetSingletons(napi_env env, napi_callback_info info) {
  napi_value arr, u, n, t, f, g;
  CHECK(napi_create_array(env, &arr));
  CHECK(napi_get_undefined(env, &u));
  CHECK(napi_get_null(env, &n));
  CHECK(napi_get_boolean(env, true, &t));
  CHECK(napi_get_boolean(env, false, &f));
  CHECK(napi_get_global(env, &g));
  CHECK(napi_set_element(env, arr, 0, u));
  CHECK(napi_set_element(env, arr, 1, n));
  CHECK(napi_set_element(env, arr, 2, t));
  CHECK(napi_set_element(env, arr, 3, f));
  CHECK(napi_set_element(env, arr, 4, g));
  return arr;
}

/* ---------- strings ---------- */

static napi_value EchoUtf8(napi_env env, napi_callback_info info) {
  ARGS(1);
  size_t len;
  CHECK(napi_get_value_string_utf8(env, argv[0], NULL, 0, &len));
  char* buf = malloc(len + 1);
  size_t copied;
  CHECK(napi_get_value_string_utf8(env, argv[0], buf, len + 1, &copied));
  napi_value out;
  napi_status st = napi_create_string_utf8(env, buf, copied, &out);
  free(buf);
  CHECK(st);
  return out;
}

static napi_value Utf8Length(napi_env env, napi_callback_info info) {
  ARGS(1);
  size_t len;
  CHECK(napi_get_value_string_utf8(env, argv[0], NULL, 0, &len));
  return amber_make_int(env, (int64_t)len);
}

/* Copies into a buffer of `argv[1]` bytes; returns [copiedBytes, text]. */
static napi_value Utf8Truncated(napi_env env, napi_callback_info info) {
  ARGS(2);
  uint32_t cap;
  CHECK(napi_get_value_uint32(env, argv[1], &cap));
  char* buf = calloc(cap + 1, 1);
  size_t copied;
  CHECK(napi_get_value_string_utf8(env, argv[0], buf, cap, &copied));
  napi_value arr, text;
  CHECK(napi_create_array(env, &arr));
  CHECK(napi_create_string_utf8(env, buf, copied, &text));
  free(buf);
  CHECK(napi_set_element(env, arr, 0, amber_make_int(env, (int64_t)copied)));
  CHECK(napi_set_element(env, arr, 1, text));
  return arr;
}

static napi_value EchoLatin1(napi_env env, napi_callback_info info) {
  ARGS(1);
  size_t len;
  CHECK(napi_get_value_string_latin1(env, argv[0], NULL, 0, &len));
  char* buf = malloc(len + 1);
  size_t copied;
  CHECK(napi_get_value_string_latin1(env, argv[0], buf, len + 1, &copied));
  napi_value out;
  napi_status st = napi_create_string_latin1(env, buf, copied, &out);
  free(buf);
  CHECK(st);
  return out;
}

static napi_value EchoUtf16(napi_env env, napi_callback_info info) {
  ARGS(1);
  size_t len;
  CHECK(napi_get_value_string_utf16(env, argv[0], NULL, 0, &len));
  char16_t* buf = malloc((len + 1) * sizeof(char16_t));
  size_t copied;
  CHECK(napi_get_value_string_utf16(env, argv[0], buf, len + 1, &copied));
  napi_value out;
  napi_status st = napi_create_string_utf16(env, buf, copied, &out);
  free(buf);
  CHECK(st);
  return out;
}

static napi_value PropertyKey(napi_env env, napi_callback_info info) {
  napi_value out;
  CHECK(node_api_create_property_key_utf8(env, "keyed", NAPI_AUTO_LENGTH, &out));
  return out;
}

/* ---------- bigint / date / symbol ---------- */

static napi_value BigintInt64(napi_env env, napi_callback_info info) {
  ARGS(1);
  int64_t v;
  bool lossless;
  CHECK(napi_get_value_bigint_int64(env, argv[0], &v, &lossless));
  napi_value obj, big;
  CHECK(napi_create_object(env, &obj));
  CHECK(napi_create_bigint_int64(env, v, &big));
  CHECK(napi_set_named_property(env, obj, "value", big));
  CHECK(napi_set_named_property(env, obj, "lossless", amber_make_bool(env, lossless)));
  return obj;
}

static napi_value BigintUint64(napi_env env, napi_callback_info info) {
  ARGS(1);
  uint64_t v;
  bool lossless;
  CHECK(napi_get_value_bigint_uint64(env, argv[0], &v, &lossless));
  napi_value obj, big;
  CHECK(napi_create_object(env, &obj));
  CHECK(napi_create_bigint_uint64(env, v, &big));
  CHECK(napi_set_named_property(env, obj, "value", big));
  CHECK(napi_set_named_property(env, obj, "lossless", amber_make_bool(env, lossless)));
  return obj;
}

/* bigintToWords(b) -> [sign, wordCount, word0, word1, ...] as numbers/bigints */
static napi_value BigintToWords(napi_env env, napi_callback_info info) {
  ARGS(1);
  size_t count = 0;
  CHECK(napi_get_value_bigint_words(env, argv[0], NULL, &count, NULL));
  uint64_t* words = calloc(count ? count : 1, sizeof(uint64_t));
  int sign = 0;
  size_t cap = count;
  CHECK(napi_get_value_bigint_words(env, argv[0], &sign, &cap, words));
  napi_value arr;
  CHECK(napi_create_array(env, &arr));
  CHECK(napi_set_element(env, arr, 0, amber_make_int(env, sign)));
  CHECK(napi_set_element(env, arr, 1, amber_make_int(env, (int64_t)cap)));
  for (size_t i = 0; i < cap; i++) {
    napi_value w;
    CHECK(napi_create_bigint_uint64(env, words[i], &w));
    CHECK(napi_set_element(env, arr, (uint32_t)(2 + i), w));
  }
  free(words);
  return arr;
}

static napi_value BigintFromWords(napi_env env, napi_callback_info info) {
  ARGS(3);
  int32_t sign;
  uint64_t w0, w1;
  bool lossless;
  CHECK(napi_get_value_int32(env, argv[0], &sign));
  CHECK(napi_get_value_bigint_uint64(env, argv[1], &w0, &lossless));
  CHECK(napi_get_value_bigint_uint64(env, argv[2], &w1, &lossless));
  uint64_t words[2] = {w0, w1};
  napi_value out;
  CHECK(napi_create_bigint_words(env, sign, 2, words, &out));
  return out;
}

static napi_value MakeDate(napi_env env, napi_callback_info info) {
  ARGS(1);
  double ms;
  CHECK(napi_get_value_double(env, argv[0], &ms));
  napi_value out;
  CHECK(napi_create_date(env, ms, &out));
  return out;
}

static napi_value DateValue(napi_env env, napi_callback_info info) {
  ARGS(1);
  double ms;
  CHECK(napi_get_date_value(env, argv[0], &ms));
  napi_value out;
  CHECK(napi_create_double(env, ms, &out));
  return out;
}

static napi_value IsDate(napi_env env, napi_callback_info info) {
  ARGS(1);
  bool r;
  CHECK(napi_is_date(env, argv[0], &r));
  return amber_make_bool(env, r);
}

static napi_value MakeSymbol(napi_env env, napi_callback_info info) {
  ARGS(1);
  napi_value out;
  CHECK(napi_create_symbol(env, argc > 0 ? argv[0] : NULL, &out));
  return out;
}

static napi_value SymbolFor(napi_env env, napi_callback_info info) {
  napi_value out;
  CHECK(node_api_symbol_for(env, "amber.shared", NAPI_AUTO_LENGTH, &out));
  return out;
}

/* ---------- coercion / comparison ---------- */

static napi_value Coerce(napi_env env, napi_callback_info info) {
  ARGS(2);
  char kind[16];
  size_t n;
  CHECK(napi_get_value_string_utf8(env, argv[1], kind, sizeof kind, &n));
  napi_value out;
  if (strcmp(kind, "bool") == 0) CHECK(napi_coerce_to_bool(env, argv[0], &out));
  else if (strcmp(kind, "number") == 0) CHECK(napi_coerce_to_number(env, argv[0], &out));
  else if (strcmp(kind, "string") == 0) CHECK(napi_coerce_to_string(env, argv[0], &out));
  else CHECK(napi_coerce_to_object(env, argv[0], &out));
  return out;
}

static napi_value StrictEquals(napi_env env, napi_callback_info info) {
  ARGS(2);
  bool r;
  CHECK(napi_strict_equals(env, argv[0], argv[1], &r));
  return amber_make_bool(env, r);
}

/* ---------- objects / arrays / properties ---------- */

static napi_value MakeObject(napi_env env, napi_callback_info info) {
  napi_value out;
  CHECK(napi_create_object(env, &out));
  return out;
}

static napi_value MakeArray(napi_env env, napi_callback_info info) {
  ARGS(1);
  napi_value out;
  if (argc > 0) {
    uint32_t n;
    CHECK(napi_get_value_uint32(env, argv[0], &n));
    CHECK(napi_create_array_with_length(env, n, &out));
  } else {
    CHECK(napi_create_array(env, &out));
  }
  return out;
}

static napi_value ArrayLength(napi_env env, napi_callback_info info) {
  ARGS(1);
  uint32_t n;
  CHECK(napi_get_array_length(env, argv[0], &n));
  return amber_make_int(env, n);
}

static napi_value IsArray(napi_env env, napi_callback_info info) {
  ARGS(1);
  bool r;
  CHECK(napi_is_array(env, argv[0], &r));
  return amber_make_bool(env, r);
}

static napi_value SetProp(napi_env env, napi_callback_info info) {
  ARGS(3);
  CHECK(napi_set_property(env, argv[0], argv[1], argv[2]));
  return argv[0];
}

static napi_value GetProp(napi_env env, napi_callback_info info) {
  ARGS(2);
  napi_value out;
  CHECK(napi_get_property(env, argv[0], argv[1], &out));
  return out;
}

static napi_value HasProp(napi_env env, napi_callback_info info) {
  ARGS(2);
  bool r;
  CHECK(napi_has_property(env, argv[0], argv[1], &r));
  return amber_make_bool(env, r);
}

static napi_value HasOwn(napi_env env, napi_callback_info info) {
  ARGS(2);
  bool r;
  CHECK(napi_has_own_property(env, argv[0], argv[1], &r));
  return amber_make_bool(env, r);
}

static napi_value DeleteProp(napi_env env, napi_callback_info info) {
  ARGS(2);
  bool r;
  CHECK(napi_delete_property(env, argv[0], argv[1], &r));
  return amber_make_bool(env, r);
}

static napi_value NamedRoundtrip(napi_env env, napi_callback_info info) {
  ARGS(1);
  napi_value v;
  CHECK(napi_create_int32(env, 7, &v));
  CHECK(napi_set_named_property(env, argv[0], "answer", v));
  bool has;
  CHECK(napi_has_named_property(env, argv[0], "answer", &has));
  napi_value got;
  CHECK(napi_get_named_property(env, argv[0], "answer", &got));
  napi_value arr;
  CHECK(napi_create_array(env, &arr));
  CHECK(napi_set_element(env, arr, 0, amber_make_bool(env, has)));
  CHECK(napi_set_element(env, arr, 1, got));
  return arr;
}

static napi_value ElementOps(napi_env env, napi_callback_info info) {
  ARGS(1);
  napi_value v;
  CHECK(napi_create_string_utf8(env, "x", 1, &v));
  CHECK(napi_set_element(env, argv[0], 2, v));
  bool has2, has0;
  CHECK(napi_has_element(env, argv[0], 2, &has2));
  CHECK(napi_has_element(env, argv[0], 0, &has0));
  napi_value got;
  CHECK(napi_get_element(env, argv[0], 2, &got));
  bool deleted;
  CHECK(napi_delete_element(env, argv[0], 2, &deleted));
  bool after;
  CHECK(napi_has_element(env, argv[0], 2, &after));
  napi_value out;
  CHECK(napi_create_array(env, &out));
  CHECK(napi_set_element(env, out, 0, amber_make_bool(env, has2)));
  CHECK(napi_set_element(env, out, 1, amber_make_bool(env, has0)));
  CHECK(napi_set_element(env, out, 2, got));
  CHECK(napi_set_element(env, out, 3, amber_make_bool(env, deleted)));
  CHECK(napi_set_element(env, out, 4, amber_make_bool(env, after)));
  return out;
}

static napi_value PropertyNames(napi_env env, napi_callback_info info) {
  ARGS(1);
  napi_value out;
  CHECK(napi_get_property_names(env, argv[0], &out));
  return out;
}

static napi_value AllPropertyNames(napi_env env, napi_callback_info info) {
  ARGS(4);
  int32_t mode, filter, conv;
  CHECK(napi_get_value_int32(env, argv[1], &mode));
  CHECK(napi_get_value_int32(env, argv[2], &filter));
  CHECK(napi_get_value_int32(env, argv[3], &conv));
  napi_value out;
  CHECK(napi_get_all_property_names(env, argv[0], (napi_key_collection_mode)mode,
                                    (napi_key_filter)filter, (napi_key_conversion)conv, &out));
  return out;
}

static napi_value GetPrototype(napi_env env, napi_callback_info info) {
  ARGS(1);
  napi_value out;
  CHECK(napi_get_prototype(env, argv[0], &out));
  return out;
}

static napi_value Freeze(napi_env env, napi_callback_info info) {
  ARGS(1);
  CHECK(napi_object_freeze(env, argv[0]));
  return argv[0];
}

static napi_value Seal(napi_env env, napi_callback_info info) {
  ARGS(1);
  CHECK(napi_object_seal(env, argv[0]));
  return argv[0];
}

static napi_value InstanceOf(napi_env env, napi_callback_info info) {
  ARGS(2);
  bool r;
  CHECK(napi_instanceof(env, argv[0], argv[1], &r));
  return amber_make_bool(env, r);
}

static napi_value Triple(napi_env env, napi_callback_info info) {
  ARGS(1);
  int32_t v;
  CHECK(napi_get_value_int32(env, argv[0], &v));
  napi_value out;
  CHECK(napi_create_int32(env, v * 3, &out));
  return out;
}

static int32_t g_accessor_store = 5;

static napi_value AccessorGet(napi_env env, napi_callback_info info) {
  napi_value out;
  CHECK(napi_create_int32(env, g_accessor_store, &out));
  return out;
}

static napi_value AccessorSet(napi_env env, napi_callback_info info) {
  ARGS(1);
  CHECK(napi_get_value_int32(env, argv[0], &g_accessor_store));
  return NULL;
}

static napi_value DefineProps(napi_env env, napi_callback_info info) {
  ARGS(1);
  napi_value fixed;
  CHECK(napi_create_string_utf8(env, "fixed", NAPI_AUTO_LENGTH, &fixed));
  napi_value hidden;
  CHECK(napi_create_int32(env, 99, &hidden));
  napi_property_descriptor props[] = {
      {"fixed", NULL, NULL, NULL, NULL, fixed, napi_enumerable, NULL},
      {"hidden", NULL, NULL, NULL, NULL, hidden, napi_writable, NULL},
      {"triple", NULL, Triple, NULL, NULL, NULL, napi_default, NULL},
      {"store", NULL, NULL, AccessorGet, AccessorSet, NULL, napi_enumerable | napi_configurable, NULL},
  };
  CHECK(napi_define_properties(env, argv[0], sizeof props / sizeof props[0], props));
  return argv[0];
}

/* ---------- externals / type tags ---------- */

static int g_external_value = 1234;
static int g_external_finalized = 0;

static void ExternalFinalize(napi_env env, void* data, void* hint) {
  (void)env; (void)data; (void)hint;
  g_external_finalized++;
}

static napi_value MakeExternal(napi_env env, napi_callback_info info) {
  napi_value out;
  CHECK(napi_create_external(env, &g_external_value, ExternalFinalize, NULL, &out));
  return out;
}

static napi_value ExternalValue(napi_env env, napi_callback_info info) {
  ARGS(1);
  void* data;
  CHECK(napi_get_value_external(env, argv[0], &data));
  return amber_make_int(env, *(int*)data);
}

static napi_value ExternalFinalizedCount(napi_env env, napi_callback_info info) {
  return amber_make_int(env, g_external_finalized);
}

static const napi_type_tag TAG_A = {0x1111111111111111ULL, 0x2222222222222222ULL};
static const napi_type_tag TAG_B = {0x3333333333333333ULL, 0x4444444444444444ULL};

static napi_value TagObject(napi_env env, napi_callback_info info) {
  ARGS(2);
  int32_t which;
  CHECK(napi_get_value_int32(env, argv[1], &which));
  CHECK(napi_type_tag_object(env, argv[0], which == 0 ? &TAG_A : &TAG_B));
  return argv[0];
}

static napi_value CheckTag(napi_env env, napi_callback_info info) {
  ARGS(2);
  int32_t which;
  CHECK(napi_get_value_int32(env, argv[1], &which));
  bool r;
  CHECK(napi_check_object_type_tag(env, argv[0], which == 0 ? &TAG_A : &TAG_B, &r));
  return amber_make_bool(env, r);
}

/* Returns the status of tagging twice (second call must be invalid_arg). */
static napi_value TagTwiceStatus(napi_env env, napi_callback_info info) {
  ARGS(1);
  CHECK(napi_type_tag_object(env, argv[0], &TAG_A));
  napi_status st = napi_type_tag_object(env, argv[0], &TAG_B);
  return amber_make_int(env, st);
}

/* ---------- class + wrap ---------- */

typedef struct {
  int32_t value;
} Counter;

static int g_counter_finalized = 0;
static int g_counter_live = 0;

static void CounterFinalize(napi_env env, void* data, void* hint) {
  (void)env; (void)hint;
  free(data);
  g_counter_finalized++;
  g_counter_live--;
}

static napi_value CounterCtor(napi_env env, napi_callback_info info) {
  ARGS(1);
  napi_value new_target;
  CHECK(napi_get_new_target(env, info, &new_target));
  if (new_target == NULL) {
    napi_throw_type_error(env, "ERR_CLASS_CTOR", "Class constructor Counter cannot be invoked without 'new'");
    return NULL;
  }
  Counter* c = malloc(sizeof(Counter));
  c->value = 0;
  if (argc > 0) {
    napi_valuetype t;
    CHECK(napi_typeof(env, argv[0], &t));
    if (t == napi_number) CHECK(napi_get_value_int32(env, argv[0], &c->value));
  }
  g_counter_live++;
  CHECK(napi_wrap(env, this_arg, c, CounterFinalize, NULL, NULL));
  return this_arg;
}

static Counter* UnwrapCounter(napi_env env, napi_value self) {
  void* data = NULL;
  napi_status st = napi_unwrap(env, self, &data);
  if (st != napi_ok) {
    amber_fail(env, "napi_unwrap", st);
    return NULL;
  }
  return (Counter*)data;
}

static napi_value CounterIncrement(napi_env env, napi_callback_info info) {
  ARGS(1);
  Counter* c = UnwrapCounter(env, this_arg);
  if (!c) return NULL;
  int32_t by = 1;
  if (argc > 0) CHECK(napi_get_value_int32(env, argv[0], &by));
  c->value += by;
  return this_arg;
}

static napi_value CounterValueGet(napi_env env, napi_callback_info info) {
  ARGS(0);
  Counter* c = UnwrapCounter(env, this_arg);
  if (!c) return NULL;
  napi_value out;
  CHECK(napi_create_int32(env, c->value, &out));
  return out;
}

static napi_value CounterValueSet(napi_env env, napi_callback_info info) {
  ARGS(1);
  Counter* c = UnwrapCounter(env, this_arg);
  if (!c) return NULL;
  CHECK(napi_get_value_int32(env, argv[0], &c->value));
  return NULL;
}

static napi_value CounterStats(napi_env env, napi_callback_info info) {
  napi_value obj;
  CHECK(napi_create_object(env, &obj));
  CHECK(napi_set_named_property(env, obj, "finalized", amber_make_int(env, g_counter_finalized)));
  CHECK(napi_set_named_property(env, obj, "live", amber_make_int(env, g_counter_live)));
  return obj;
}

static napi_value CounterDetach(napi_env env, napi_callback_info info) {
  ARGS(1);
  void* data = NULL;
  CHECK(napi_remove_wrap(env, argv[0], &data));
  free(data);
  g_counter_live--;
  return NULL;
}

static napi_value CounterUnwrapStatus(napi_env env, napi_callback_info info) {
  ARGS(1);
  void* data = NULL;
  napi_status st = napi_unwrap(env, argv[0], &data);
  return amber_make_int(env, st);
}

static napi_value InitClass(napi_env env, napi_value exports) {
  napi_property_descriptor props[] = {
      {"increment", NULL, CounterIncrement, NULL, NULL, NULL, napi_default, NULL},
      {"value", NULL, NULL, CounterValueGet, CounterValueSet, NULL, napi_enumerable, NULL},
      {"stats", NULL, CounterStats, NULL, NULL, NULL, napi_static, NULL},
      {"detach", NULL, CounterDetach, NULL, NULL, NULL, napi_static, NULL},
      {"unwrapStatus", NULL, CounterUnwrapStatus, NULL, NULL, NULL, napi_static, NULL},
      {"KIND", NULL, NULL, NULL, NULL, NULL, napi_static, NULL},
  };
  napi_value kind;
  if (napi_create_string_utf8(env, "counter", NAPI_AUTO_LENGTH, &kind) != napi_ok) return NULL;
  props[5].value = kind;
  napi_value cls;
  if (napi_define_class(env, "Counter", NAPI_AUTO_LENGTH, CounterCtor, NULL,
                        sizeof props / sizeof props[0], props, &cls) != napi_ok) {
    return NULL;
  }
  napi_set_named_property(env, exports, "Counter", cls);
  return exports;
}

static napi_value Init(napi_env env, napi_value exports) {
  napi_property_descriptor fns[] = {
      FN("typeOf", TypeOf), FN("roundInt32", RoundInt32), FN("roundUint32", RoundUint32),
      FN("roundInt64", RoundInt64), FN("roundDouble", RoundDouble), FN("statusOfGet", StatusOfGet),
      FN("notBool", NotBool), FN("getSingletons", GetSingletons),
      FN("echoUtf8", EchoUtf8), FN("utf8Length", Utf8Length), FN("utf8Truncated", Utf8Truncated),
      FN("echoLatin1", EchoLatin1), FN("echoUtf16", EchoUtf16), FN("propertyKey", PropertyKey),
      FN("bigintInt64", BigintInt64), FN("bigintUint64", BigintUint64),
      FN("bigintToWords", BigintToWords), FN("bigintFromWords", BigintFromWords),
      FN("makeDate", MakeDate), FN("dateValue", DateValue), FN("isDate", IsDate),
      FN("makeSymbol", MakeSymbol), FN("symbolFor", SymbolFor),
      FN("coerce", Coerce), FN("strictEquals", StrictEquals),
      FN("makeObject", MakeObject), FN("makeArray", MakeArray), FN("arrayLength", ArrayLength),
      FN("isArray", IsArray), FN("setProp", SetProp), FN("getProp", GetProp), FN("hasProp", HasProp),
      FN("hasOwn", HasOwn), FN("deleteProp", DeleteProp), FN("namedRoundtrip", NamedRoundtrip),
      FN("elementOps", ElementOps), FN("propertyNames", PropertyNames),
      FN("allPropertyNames", AllPropertyNames), FN("getPrototype", GetPrototype),
      FN("freeze", Freeze), FN("seal", Seal), FN("instanceOf", InstanceOf), FN("defineProps", DefineProps),
      FN("makeExternal", MakeExternal), FN("externalValue", ExternalValue),
      FN("externalFinalizedCount", ExternalFinalizedCount),
      FN("tagObject", TagObject), FN("checkTag", CheckTag), FN("tagTwiceStatus", TagTwiceStatus),
  };
  if (napi_define_properties(env, exports, sizeof fns / sizeof fns[0], fns) != napi_ok) return NULL;
  return InitClass(env, exports);
}

NAPI_MODULE(addon, Init)
