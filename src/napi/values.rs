//! Primitive values: numbers, strings, booleans, BigInt, Date, Symbol and
//! type inspection / coercion.

use super::*;
use rusty_v8 as v8;

fn string_from_utf8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: &[u8],
) -> Option<v8::Local<'s, v8::String>> {
    v8::String::new_from_utf8(scope, bytes, v8::NewStringType::Normal)
}

unsafe fn create_string(
    env: napi_env,
    str_ptr: *const c_char,
    length: usize,
    result: *mut napi_value,
    kind: StringKind,
) -> napi_status {
    api(env, |scope, _| {
        check_arg!(result);
        if length != NAPI_AUTO_LENGTH && length > i32::MAX as usize {
            return NAPI_INVALID_ARG;
        }
        if str_ptr.is_null() && length != 0 {
            return NAPI_INVALID_ARG;
        }
        let local = match kind {
            StringKind::Utf8 => {
                let bytes = utf8_from_ptr_len(str_ptr, length);
                string_from_utf8(scope, &bytes)
            }
            StringKind::Latin1 => {
                let bytes = utf8_from_ptr_len(str_ptr, length);
                v8::String::new_from_one_byte(scope, &bytes, v8::NewStringType::Normal)
            }
            StringKind::Utf16 => {
                let units: &[u16] = if str_ptr.is_null() {
                    &[]
                } else if length == NAPI_AUTO_LENGTH {
                    let p = str_ptr as *const u16;
                    let mut n = 0usize;
                    while *p.add(n) != 0 {
                        n += 1;
                    }
                    std::slice::from_raw_parts(p, n)
                } else {
                    std::slice::from_raw_parts(str_ptr as *const u16, length)
                };
                v8::String::new_from_two_byte(scope, units, v8::NewStringType::Normal)
            }
        };
        match local {
            Some(s) => write_result(scope, result, s.into()),
            None => NAPI_GENERIC_FAILURE,
        }
    })
}

#[derive(Clone, Copy)]
enum StringKind {
    Utf8,
    Latin1,
    Utf16,
}

fn local_as_string<'s>(local: v8::Local<'s, v8::Value>) -> Option<v8::Local<'s, v8::String>> {
    v8::Local::<v8::String>::try_from(local).ok()
}

napi_fns! { values_exports;
    fn napi_get_undefined(env: napi_env, result: *mut napi_value) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let v = v8::undefined(scope);
            write_result(scope, result, v.into())
        })
    }

    fn napi_get_null(env: napi_env, result: *mut napi_value) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let v = v8::null(scope);
            write_result(scope, result, v.into())
        })
    }

    fn napi_get_global(env: napi_env, result: *mut napi_value) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let g = scope.get_current_context().global(scope);
            write_result(scope, result, g.into())
        })
    }

    fn napi_get_boolean(env: napi_env, value: bool, result: *mut napi_value) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let v = v8::Boolean::new(scope, value);
            write_result(scope, result, v.into())
        })
    }

    fn napi_create_double(env: napi_env, value: f64, result: *mut napi_value) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let v = v8::Number::new(scope, value);
            write_result(scope, result, v.into())
        })
    }

    fn napi_create_int32(env: napi_env, value: i32, result: *mut napi_value) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let v = v8::Integer::new(scope, value);
            write_result(scope, result, v.into())
        })
    }

    fn napi_create_uint32(env: napi_env, value: u32, result: *mut napi_value) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let v = v8::Integer::new_from_unsigned(scope, value);
            write_result(scope, result, v.into())
        })
    }

    fn napi_create_int64(env: napi_env, value: i64, result: *mut napi_value) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let v = v8::Number::new(scope, value as f64);
            write_result(scope, result, v.into())
        })
    }

    fn napi_get_value_double(env: napi_env, value: napi_value, result: *mut f64) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let local = get_val!(scope, value);
            if !local.is_number() {
                return NAPI_NUMBER_EXPECTED;
            }
            *result = local.number_value(scope).unwrap_or(f64::NAN);
            NAPI_OK
        })
    }

    fn napi_get_value_int32(env: napi_env, value: napi_value, result: *mut i32) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let local = get_val!(scope, value);
            if !local.is_number() {
                return NAPI_NUMBER_EXPECTED;
            }
            *result = local.int32_value(scope).unwrap_or(0);
            NAPI_OK
        })
    }

    fn napi_get_value_uint32(env: napi_env, value: napi_value, result: *mut u32) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let local = get_val!(scope, value);
            if !local.is_number() {
                return NAPI_NUMBER_EXPECTED;
            }
            *result = local.uint32_value(scope).unwrap_or(0);
            NAPI_OK
        })
    }

    fn napi_get_value_int64(env: napi_env, value: napi_value, result: *mut i64) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let local = get_val!(scope, value);
            if !local.is_number() {
                return NAPI_NUMBER_EXPECTED;
            }
            let n = local.number_value(scope).unwrap_or(f64::NAN);
            *result = if n.is_finite() { n as i64 } else { 0 };
            NAPI_OK
        })
    }

    fn napi_get_value_bool(env: napi_env, value: napi_value, result: *mut bool) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let local = get_val!(scope, value);
            if !local.is_boolean() {
                return NAPI_BOOLEAN_EXPECTED;
            }
            *result = local.boolean_value(scope);
            NAPI_OK
        })
    }

    fn napi_create_string_utf8(
        env: napi_env,
        str_ptr: *const c_char,
        length: usize,
        result: *mut napi_value,
    ) -> napi_status {
        create_string(env, str_ptr, length, result, StringKind::Utf8)
    }

    fn napi_create_string_latin1(
        env: napi_env,
        str_ptr: *const c_char,
        length: usize,
        result: *mut napi_value,
    ) -> napi_status {
        create_string(env, str_ptr, length, result, StringKind::Latin1)
    }

    fn napi_create_string_utf16(
        env: napi_env,
        str_ptr: *const u16,
        length: usize,
        result: *mut napi_value,
    ) -> napi_status {
        create_string(env, str_ptr as *const c_char, length, result, StringKind::Utf16)
    }

    fn node_api_create_property_key_utf8(
        env: napi_env,
        str_ptr: *const c_char,
        length: usize,
        result: *mut napi_value,
    ) -> napi_status {
        create_string(env, str_ptr, length, result, StringKind::Utf8)
    }

    fn node_api_create_property_key_latin1(
        env: napi_env,
        str_ptr: *const c_char,
        length: usize,
        result: *mut napi_value,
    ) -> napi_status {
        create_string(env, str_ptr, length, result, StringKind::Latin1)
    }

    fn node_api_create_property_key_utf16(
        env: napi_env,
        str_ptr: *const u16,
        length: usize,
        result: *mut napi_value,
    ) -> napi_status {
        create_string(env, str_ptr as *const c_char, length, result, StringKind::Utf16)
    }

    fn node_api_create_external_string_latin1(
        env: napi_env,
        str_ptr: *mut c_char,
        length: usize,
        finalize_callback: napi_finalize,
        finalize_hint: *mut c_void,
        result: *mut napi_value,
        copied: *mut bool,
    ) -> napi_status {
        let status = create_string(env, str_ptr, length, result, StringKind::Latin1);
        if status == NAPI_OK {
            if !copied.is_null() {
                *copied = true;
            }
            if let Some(cb) = finalize_callback {
                cb(env, str_ptr as *mut c_void, finalize_hint);
            }
        }
        status
    }

    fn node_api_create_external_string_utf16(
        env: napi_env,
        str_ptr: *mut u16,
        length: usize,
        finalize_callback: napi_finalize,
        finalize_hint: *mut c_void,
        result: *mut napi_value,
        copied: *mut bool,
    ) -> napi_status {
        let status = create_string(env, str_ptr as *const c_char, length, result, StringKind::Utf16);
        if status == NAPI_OK {
            if !copied.is_null() {
                *copied = true;
            }
            if let Some(cb) = finalize_callback {
                cb(env, str_ptr as *mut c_void, finalize_hint);
            }
        }
        status
    }

    fn napi_get_value_string_utf8(
        env: napi_env,
        value: napi_value,
        buf: *mut c_char,
        bufsize: usize,
        result: *mut usize,
    ) -> napi_status {
        api(env, |scope, _| {
            let local = get_val!(scope, value);
            let Some(s) = local_as_string(local) else {
                return NAPI_STRING_EXPECTED;
            };
            if buf.is_null() {
                check_arg!(result);
                *result = s.utf8_length(scope);
                return NAPI_OK;
            }
            if bufsize == 0 {
                if !result.is_null() {
                    *result = 0;
                }
                return NAPI_OK;
            }
            let text = s.to_rust_string_lossy(scope);
            let bytes = text.as_bytes();
            let mut copy_len = bytes.len().min(bufsize - 1);
            while copy_len > 0 && copy_len < bytes.len() && !text.is_char_boundary(copy_len) {
                copy_len -= 1;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf as *mut u8, copy_len);
            *buf.add(copy_len) = 0;
            if !result.is_null() {
                *result = copy_len;
            }
            NAPI_OK
        })
    }

    fn napi_get_value_string_latin1(
        env: napi_env,
        value: napi_value,
        buf: *mut c_char,
        bufsize: usize,
        result: *mut usize,
    ) -> napi_status {
        api(env, |scope, _| {
            let local = get_val!(scope, value);
            let Some(s) = local_as_string(local) else {
                return NAPI_STRING_EXPECTED;
            };
            if buf.is_null() {
                check_arg!(result);
                *result = s.length();
                return NAPI_OK;
            }
            if bufsize == 0 {
                if !result.is_null() {
                    *result = 0;
                }
                return NAPI_OK;
            }
            let n = s.length().min(bufsize - 1);
            let slice = std::slice::from_raw_parts_mut(buf as *mut u8, n);
            s.write_one_byte_v2(scope, 0, slice, v8::WriteFlags::default());
            *buf.add(n) = 0;
            if !result.is_null() {
                *result = n;
            }
            NAPI_OK
        })
    }

    fn napi_get_value_string_utf16(
        env: napi_env,
        value: napi_value,
        buf: *mut u16,
        bufsize: usize,
        result: *mut usize,
    ) -> napi_status {
        api(env, |scope, _| {
            let local = get_val!(scope, value);
            let Some(s) = local_as_string(local) else {
                return NAPI_STRING_EXPECTED;
            };
            if buf.is_null() {
                check_arg!(result);
                *result = s.length();
                return NAPI_OK;
            }
            if bufsize == 0 {
                if !result.is_null() {
                    *result = 0;
                }
                return NAPI_OK;
            }
            let n = s.length().min(bufsize - 1);
            let slice = std::slice::from_raw_parts_mut(buf, n);
            s.write_v2(scope, 0, slice, v8::WriteFlags::default());
            *buf.add(n) = 0;
            if !result.is_null() {
                *result = n;
            }
            NAPI_OK
        })
    }

    fn napi_typeof(env: napi_env, value: napi_value, result: *mut napi_valuetype) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let local = get_val!(scope, value);
            *result = if local.is_number() {
                NAPI_NUMBER
            } else if local.is_big_int() {
                NAPI_BIGINT
            } else if local.is_string() {
                NAPI_STRING
            } else if local.is_function() {
                NAPI_FUNCTION
            } else if local.is_external() {
                NAPI_EXTERNAL
            } else if local.is_object() {
                NAPI_OBJECT
            } else if local.is_boolean() {
                NAPI_BOOLEAN
            } else if local.is_undefined() {
                NAPI_UNDEFINED
            } else if local.is_symbol() {
                NAPI_SYMBOL
            } else if local.is_null() {
                NAPI_NULL
            } else {
                return NAPI_INVALID_ARG;
            };
            NAPI_OK
        })
    }

    fn napi_coerce_to_bool(env: napi_env, value: napi_value, result: *mut napi_value) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            let local = get_val!(scope, value);
            let b = v8::Boolean::new(scope, local.boolean_value(scope));
            write_result(scope, result, b.into())
        })
    }

    fn napi_coerce_to_number(env: napi_env, value: napi_value, result: *mut napi_value) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            let local = get_val!(scope, value);
            match local.to_number(scope) {
                Some(n) => write_result(scope, result, n.into()),
                None => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_coerce_to_object(env: napi_env, value: napi_value, result: *mut napi_value) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            let local = get_val!(scope, value);
            match local.to_object(scope) {
                Some(o) => write_result(scope, result, o.into()),
                None => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_coerce_to_string(env: napi_env, value: napi_value, result: *mut napi_value) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            let local = get_val!(scope, value);
            match local.to_string(scope) {
                Some(s) => write_result(scope, result, s.into()),
                None => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_strict_equals(
        env: napi_env,
        lhs: napi_value,
        rhs: napi_value,
        result: *mut bool,
    ) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let a = get_val!(scope, lhs);
            let b = get_val!(scope, rhs);
            *result = a.strict_equals(b);
            NAPI_OK
        })
    }

    fn napi_create_bigint_int64(env: napi_env, value: i64, result: *mut napi_value) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let b = v8::BigInt::new_from_i64(scope, value);
            write_result(scope, result, b.into())
        })
    }

    fn napi_create_bigint_uint64(env: napi_env, value: u64, result: *mut napi_value) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let b = v8::BigInt::new_from_u64(scope, value);
            write_result(scope, result, b.into())
        })
    }

    fn napi_create_bigint_words(
        env: napi_env,
        sign_bit: c_int,
        word_count: usize,
        words: *const u64,
        result: *mut napi_value,
    ) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(words);
            check_arg!(result);
            if word_count > i32::MAX as usize {
                return NAPI_INVALID_ARG;
            }
            let slice = std::slice::from_raw_parts(words, word_count);
            match v8::BigInt::new_from_words(scope, sign_bit != 0, slice) {
                Some(b) => write_result(scope, result, b.into()),
                None => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_get_value_bigint_int64(
        env: napi_env,
        value: napi_value,
        result: *mut i64,
        lossless: *mut bool,
    ) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            check_arg!(lossless);
            let local = get_val!(scope, value);
            let Ok(b) = v8::Local::<v8::BigInt>::try_from(local) else {
                return NAPI_BIGINT_EXPECTED;
            };
            let (v, l) = b.i64_value();
            *result = v;
            *lossless = l;
            NAPI_OK
        })
    }

    fn napi_get_value_bigint_uint64(
        env: napi_env,
        value: napi_value,
        result: *mut u64,
        lossless: *mut bool,
    ) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            check_arg!(lossless);
            let local = get_val!(scope, value);
            let Ok(b) = v8::Local::<v8::BigInt>::try_from(local) else {
                return NAPI_BIGINT_EXPECTED;
            };
            let (v, l) = b.u64_value();
            *result = v;
            *lossless = l;
            NAPI_OK
        })
    }

    fn napi_get_value_bigint_words(
        env: napi_env,
        value: napi_value,
        sign_bit: *mut c_int,
        word_count: *mut usize,
        words: *mut u64,
    ) -> napi_status {
        api(env, |scope, _| {
            check_arg!(word_count);
            let local = get_val!(scope, value);
            let Ok(b) = v8::Local::<v8::BigInt>::try_from(local) else {
                return NAPI_BIGINT_EXPECTED;
            };
            let needed = b.word_count();
            if sign_bit.is_null() && words.is_null() {
                *word_count = needed;
                return NAPI_OK;
            }
            check_arg!(sign_bit);
            check_arg!(words);
            let capacity = *word_count;
            let slice = std::slice::from_raw_parts_mut(words, capacity);
            let (neg, _) = b.to_words_array(slice);
            *sign_bit = neg as c_int;
            *word_count = needed;
            NAPI_OK
        })
    }

    fn napi_create_date(env: napi_env, time: f64, result: *mut napi_value) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            match v8::Date::new(scope, time) {
                Some(d) => write_result(scope, result, d.into()),
                None => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_is_date(env: napi_env, value: napi_value, result: *mut bool) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let local = get_val!(scope, value);
            *result = local.is_date();
            NAPI_OK
        })
    }

    fn napi_get_date_value(env: napi_env, value: napi_value, result: *mut f64) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let local = get_val!(scope, value);
            let Ok(d) = v8::Local::<v8::Date>::try_from(local) else {
                return NAPI_DATE_EXPECTED;
            };
            *result = d.value_of();
            NAPI_OK
        })
    }

    fn napi_create_symbol(env: napi_env, description: napi_value, result: *mut napi_value) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let desc = if description.is_null() {
                None
            } else {
                let d = get_val!(scope, description);
                let Some(s) = local_as_string(d) else {
                    return NAPI_STRING_EXPECTED;
                };
                Some(s)
            };
            let sym = v8::Symbol::new(scope, desc);
            write_result(scope, result, sym.into())
        })
    }

    fn node_api_symbol_for(
        env: napi_env,
        utf8description: *const c_char,
        length: usize,
        result: *mut napi_value,
    ) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let bytes = utf8_from_ptr_len(utf8description, length);
            let Some(key) = string_from_utf8(scope, &bytes) else {
                return NAPI_GENERIC_FAILURE;
            };
            let sym = v8::Symbol::for_key(scope, key);
            write_result(scope, result, sym.into())
        })
    }
}
