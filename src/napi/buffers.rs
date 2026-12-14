//! ArrayBuffer / TypedArray / DataView / Buffer functions.

use super::errors::{throw_with_code, ErrorKind};
use super::*;
use rusty_v8 as v8;

const TYPE_NAMES: [&str; 11] = [
    "Int8Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "Int16Array",
    "Uint16Array",
    "Int32Array",
    "Uint32Array",
    "Float32Array",
    "Float64Array",
    "BigInt64Array",
    "BigUint64Array",
];
const ELEMENT_SIZES: [usize; 11] = [1, 1, 1, 2, 2, 4, 4, 4, 8, 8, 8];

struct ExternalRelease {
    env: napi_env,
    cb: napi_finalize,
    hint: *mut c_void,
}

/// V8 may release a backing store from any thread, so the addon's finalizer is
/// only queued here and run later on the JS thread.
unsafe extern "C" fn external_store_deleter(
    data: *mut c_void,
    _len: usize,
    deleter_data: *mut c_void,
) {
    let rel = Box::from_raw(deleter_data as *mut ExternalRelease);
    if rel.cb.is_some() {
        queue_finalizer(PendingFinalizer {
            env: rel.env,
            cb: rel.cb,
            data,
            hint: rel.hint,
            weak_id: None,
            free: None,
        });
    }
}

unsafe fn external_arraybuffer<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    env: napi_env,
    data: *mut c_void,
    len: usize,
    cb: napi_finalize,
    hint: *mut c_void,
) -> v8::Local<'s, v8::ArrayBuffer> {
    let rel = Box::into_raw(Box::new(ExternalRelease { env, cb, hint }));
    let store = v8::ArrayBuffer::new_backing_store_from_ptr(
        data,
        len,
        external_store_deleter,
        rel as *mut c_void,
    )
    .make_shared();
    v8::ArrayBuffer::with_backing_store(scope, &store)
}

fn data_ptr(ab: v8::Local<v8::ArrayBuffer>) -> *mut c_void {
    ab.data()
        .map(|p| p.as_ptr())
        .unwrap_or(std::ptr::null_mut())
}

/// A Node `Buffer` is a Uint8Array whose prototype is Amber's Buffer prototype.
fn make_buffer_view<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    ab: v8::Local<'s, v8::ArrayBuffer>,
    offset: usize,
    len: usize,
) -> Option<v8::Local<'s, v8::Uint8Array>> {
    let view = v8::Uint8Array::new(scope, ab, offset, len)?;
    let global = scope.get_current_context().global(scope);
    let key = v8::String::new(scope, "Buffer")?;
    if let Some(buf_ctor) = global
        .get(scope, key.into())
        .and_then(|v| v.to_object(scope))
    {
        let alloc_key = v8::String::new(scope, "alloc")?;
        if let Some(alloc) = buf_ctor
            .get(scope, alloc_key.into())
            .and_then(|v| v8::Local::<v8::Function>::try_from(v).ok())
        {
            let zero = v8::Integer::new(scope, 0);
            if let Some(sample) = alloc.call(scope, buf_ctor.into(), &[zero.into()]) {
                if let Some(proto_src) = sample.to_object(scope) {
                    if let Some(proto) = proto_src.get_prototype(scope) {
                        view.set_prototype(scope, proto);
                    }
                }
            }
        }
    }
    Some(view)
}

fn typed_array_kind(v: v8::Local<v8::Value>) -> Option<i32> {
    Some(if v.is_int8_array() {
        0
    } else if v.is_uint8_array() {
        1
    } else if v.is_uint8_clamped_array() {
        2
    } else if v.is_int16_array() {
        3
    } else if v.is_uint16_array() {
        4
    } else if v.is_int32_array() {
        5
    } else if v.is_uint32_array() {
        6
    } else if v.is_float32_array() {
        7
    } else if v.is_float64_array() {
        8
    } else if v.is_big_int64_array() {
        9
    } else if v.is_big_uint64_array() {
        10
    } else {
        return None;
    })
}

napi_fns! { buffers_exports;
    fn napi_create_arraybuffer(
        env: napi_env,
        byte_length: usize,
        data: *mut *mut c_void,
        result: *mut napi_value,
    ) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            let ab = v8::ArrayBuffer::new(scope, byte_length);
            if !data.is_null() {
                *data = data_ptr(ab);
            }
            write_result(scope, result, ab.into())
        })
    }

    fn napi_create_external_arraybuffer(
        env: napi_env,
        external_data: *mut c_void,
        byte_length: usize,
        finalize_cb: napi_finalize,
        finalize_hint: *mut c_void,
        result: *mut napi_value,
    ) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            let ab = external_arraybuffer(scope, env, external_data, byte_length, finalize_cb, finalize_hint);
            write_result(scope, result, ab.into())
        })
    }

    fn napi_is_arraybuffer(env: napi_env, value: napi_value, result: *mut bool) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let v = get_val!(scope, value);
            *result = v.is_array_buffer();
            NAPI_OK
        })
    }

    fn napi_get_arraybuffer_info(
        env: napi_env,
        arraybuffer: napi_value,
        data: *mut *mut c_void,
        byte_length: *mut usize,
    ) -> napi_status {
        api(env, |scope, _| {
            let v = get_val!(scope, arraybuffer);
            let Ok(ab) = v8::Local::<v8::ArrayBuffer>::try_from(v) else {
                return NAPI_INVALID_ARG;
            };
            if !data.is_null() {
                *data = data_ptr(ab);
            }
            if !byte_length.is_null() {
                *byte_length = ab.byte_length();
            }
            NAPI_OK
        })
    }

    fn napi_detach_arraybuffer(env: napi_env, arraybuffer: napi_value) -> napi_status {
        api(env, |scope, _| {
            let v = get_val!(scope, arraybuffer);
            let Ok(ab) = v8::Local::<v8::ArrayBuffer>::try_from(v) else {
                return NAPI_ARRAYBUFFER_EXPECTED;
            };
            if !ab.is_detachable() {
                return NAPI_DETACHABLE_ARRAYBUFFER_EXPECTED;
            }
            ab.detach(None);
            NAPI_OK
        })
    }

    fn napi_is_detached_arraybuffer(env: napi_env, value: napi_value, result: *mut bool) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let v = get_val!(scope, value);
            *result = match v8::Local::<v8::ArrayBuffer>::try_from(v) {
                Ok(ab) => ab.was_detached(),
                Err(_) => false,
            };
            NAPI_OK
        })
    }

    fn napi_is_typedarray(env: napi_env, value: napi_value, result: *mut bool) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let v = get_val!(scope, value);
            *result = v.is_typed_array();
            NAPI_OK
        })
    }

    fn napi_create_typedarray(
        env: napi_env,
        ty: c_int,
        length: usize,
        arraybuffer: napi_value,
        byte_offset: usize,
        result: *mut napi_value,
    ) -> napi_status {
        api_js(env, |scope, env_ref| {
            check_arg!(result);
            let v = get_val!(scope, arraybuffer);
            let Ok(ab) = v8::Local::<v8::ArrayBuffer>::try_from(v) else {
                return NAPI_INVALID_ARG;
            };
            if !(0..=10).contains(&ty) {
                return NAPI_INVALID_ARG;
            }
            let size = ELEMENT_SIZES[ty as usize];
            if size > 1 && byte_offset % size != 0 {
                let msg = format!(
                    "start offset of {} should be a multiple of {}",
                    TYPE_NAMES[ty as usize], size
                );
                return throw_with_code(
                    scope,
                    env_ref,
                    ErrorKind::Range,
                    Some("ERR_NAPI_INVALID_TYPEDARRAY_ALIGNMENT"),
                    &msg,
                    NAPI_INVALID_ARG,
                );
            }
            let fits = length
                .checked_mul(size)
                .and_then(|n| n.checked_add(byte_offset))
                .is_some_and(|end| end <= ab.byte_length());
            if !fits {
                return throw_with_code(
                    scope,
                    env_ref,
                    ErrorKind::Range,
                    Some("ERR_NAPI_INVALID_TYPEDARRAY_LENGTH"),
                    "Invalid typed array length",
                    NAPI_INVALID_ARG,
                );
            }
            macro_rules! mk {
                ($t:ident) => {
                    v8::$t::new(scope, ab, byte_offset, length).map(|x| -> v8::Local<v8::Value> { x.into() })
                };
            }
            let created = match ty {
                0 => mk!(Int8Array),
                1 => mk!(Uint8Array),
                2 => mk!(Uint8ClampedArray),
                3 => mk!(Int16Array),
                4 => mk!(Uint16Array),
                5 => mk!(Int32Array),
                6 => mk!(Uint32Array),
                7 => mk!(Float32Array),
                8 => mk!(Float64Array),
                9 => mk!(BigInt64Array),
                _ => mk!(BigUint64Array),
            };
            match created {
                Some(ta) => write_result(scope, result, ta),
                None => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_get_typedarray_info(
        env: napi_env,
        typedarray: napi_value,
        ty: *mut c_int,
        length: *mut usize,
        data: *mut *mut c_void,
        arraybuffer: *mut napi_value,
        byte_offset: *mut usize,
    ) -> napi_status {
        api(env, |scope, _| {
            let v = get_val!(scope, typedarray);
            let Ok(ta) = v8::Local::<v8::TypedArray>::try_from(v) else {
                return NAPI_INVALID_ARG;
            };
            if !ty.is_null() {
                match typed_array_kind(v) {
                    Some(k) => *ty = k,
                    None => return NAPI_INVALID_ARG,
                }
            }
            if !length.is_null() {
                *length = ta.length();
            }
            if !data.is_null() {
                *data = if ta.has_buffer() { ta.data() } else { std::ptr::null_mut() };
            }
            if !arraybuffer.is_null() {
                if let Some(ab) = ta.buffer(scope) {
                    *arraybuffer = box_value(scope, ab.into());
                }
            }
            if !byte_offset.is_null() {
                *byte_offset = ta.byte_offset();
            }
            NAPI_OK
        })
    }

    fn napi_create_dataview(
        env: napi_env,
        byte_length: usize,
        arraybuffer: napi_value,
        byte_offset: usize,
        result: *mut napi_value,
    ) -> napi_status {
        api_js(env, |scope, env_ref| {
            check_arg!(result);
            let v = get_val!(scope, arraybuffer);
            let Ok(ab) = v8::Local::<v8::ArrayBuffer>::try_from(v) else {
                return NAPI_INVALID_ARG;
            };
            let fits = byte_length
                .checked_add(byte_offset)
                .is_some_and(|end| end <= ab.byte_length());
            if !fits {
                return throw_with_code(
                    scope,
                    env_ref,
                    ErrorKind::Range,
                    Some("ERR_NAPI_INVALID_DATAVIEW_ARGS"),
                    "byte_offset + byte_length should be less than or equal to the size in bytes of the array passed in",
                    NAPI_PENDING_EXCEPTION,
                );
            }
            let dv = v8::DataView::new(scope, ab, byte_offset, byte_length);
            write_result(scope, result, dv.into())
        })
    }

    fn napi_is_dataview(env: napi_env, value: napi_value, result: *mut bool) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let v = get_val!(scope, value);
            *result = v.is_data_view();
            NAPI_OK
        })
    }

    fn napi_get_dataview_info(
        env: napi_env,
        dataview: napi_value,
        bytelength: *mut usize,
        data: *mut *mut c_void,
        arraybuffer: *mut napi_value,
        byte_offset: *mut usize,
    ) -> napi_status {
        api(env, |scope, _| {
            let v = get_val!(scope, dataview);
            let Ok(dv) = v8::Local::<v8::DataView>::try_from(v) else {
                return NAPI_INVALID_ARG;
            };
            if !bytelength.is_null() {
                *bytelength = dv.byte_length();
            }
            if !data.is_null() {
                *data = dv.data();
            }
            if !arraybuffer.is_null() {
                if let Some(ab) = dv.buffer(scope) {
                    *arraybuffer = box_value(scope, ab.into());
                }
            }
            if !byte_offset.is_null() {
                *byte_offset = dv.byte_offset();
            }
            NAPI_OK
        })
    }

    fn napi_create_buffer(
        env: napi_env,
        size: usize,
        data: *mut *mut c_void,
        result: *mut napi_value,
    ) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            let ab = v8::ArrayBuffer::new(scope, size);
            let Some(view) = make_buffer_view(scope, ab, 0, size) else {
                return NAPI_GENERIC_FAILURE;
            };
            if !data.is_null() {
                *data = data_ptr(ab);
            }
            write_result(scope, result, view.into())
        })
    }

    fn napi_create_buffer_copy(
        env: napi_env,
        length: usize,
        data: *const c_void,
        result_data: *mut *mut c_void,
        result: *mut napi_value,
    ) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            let ab = v8::ArrayBuffer::new(scope, length);
            let dst = data_ptr(ab);
            if length > 0 && !data.is_null() && !dst.is_null() {
                std::ptr::copy_nonoverlapping(data as *const u8, dst as *mut u8, length);
            }
            let Some(view) = make_buffer_view(scope, ab, 0, length) else {
                return NAPI_GENERIC_FAILURE;
            };
            if !result_data.is_null() {
                *result_data = dst;
            }
            write_result(scope, result, view.into())
        })
    }

    fn napi_create_external_buffer(
        env: napi_env,
        length: usize,
        data: *mut c_void,
        finalize_cb: napi_finalize,
        finalize_hint: *mut c_void,
        result: *mut napi_value,
    ) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            let ab = external_arraybuffer(scope, env, data, length, finalize_cb, finalize_hint);
            let Some(view) = make_buffer_view(scope, ab, 0, length) else {
                return NAPI_GENERIC_FAILURE;
            };
            write_result(scope, result, view.into())
        })
    }

    fn napi_is_buffer(env: napi_env, value: napi_value, result: *mut bool) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let v = get_val!(scope, value);
            *result = v.is_array_buffer_view();
            NAPI_OK
        })
    }

    fn napi_get_buffer_info(
        env: napi_env,
        value: napi_value,
        data: *mut *mut c_void,
        length: *mut usize,
    ) -> napi_status {
        api(env, |scope, _| {
            let v = get_val!(scope, value);
            let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(v) else {
                return NAPI_INVALID_ARG;
            };
            if !data.is_null() {
                *data = if view.has_buffer() { view.data() } else { std::ptr::null_mut() };
            }
            if !length.is_null() {
                *length = view.byte_length();
            }
            NAPI_OK
        })
    }
}
