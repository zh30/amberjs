//! Objects, arrays, properties, classes, wrap / external / type tags.

use super::functions::{make_class, make_function};
use super::*;
use rusty_v8 as v8;

#[repr(C)]
pub struct NapiPropertyDescriptor {
    pub utf8name: *const c_char,
    pub name: napi_value,
    pub method: napi_callback,
    pub getter: napi_callback,
    pub setter: napi_callback,
    pub value: napi_value,
    pub attributes: c_int,
    pub data: *mut c_void,
}

const ATTR_WRITABLE: c_int = 1;
const ATTR_ENUMERABLE: c_int = 1 << 1;
const ATTR_CONFIGURABLE: c_int = 1 << 2;
const ATTR_STATIC: c_int = 1 << 10;

pub(crate) struct WrapInfo {
    native: *mut c_void,
    weak_id: u64,
}

unsafe fn free_wrap_info(ptr: *mut c_void) {
    drop(Box::from_raw(ptr as *mut WrapInfo));
}

fn private_key<'s>(scope: &mut v8::PinScope<'s, '_>, name: &str) -> v8::Local<'s, v8::Private> {
    let n = v8::String::new(scope, name).unwrap();
    v8::Private::for_api(scope, Some(n))
}

/// Node coerces the receiver of property operations with `ToObject`.
fn to_object<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    local: v8::Local<'s, v8::Value>,
) -> Option<v8::Local<'s, v8::Object>> {
    if let Ok(o) = v8::Local::<v8::Object>::try_from(local) {
        return Some(o);
    }
    local.to_object(scope)
}

macro_rules! get_obj {
    ($scope:expr, $v:expr) => {{
        let local = get_val!($scope, $v);
        match to_object($scope, local) {
            Some(o) => o,
            None => return NAPI_OBJECT_EXPECTED,
        }
    }};
}

fn is_name(local: v8::Local<v8::Value>) -> bool {
    local.is_string() || local.is_symbol()
}

unsafe fn property_key<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    d: &NapiPropertyDescriptor,
) -> Result<v8::Local<'s, v8::Value>, napi_status> {
    if !d.utf8name.is_null() {
        let bytes = utf8_from_ptr_len(d.utf8name, NAPI_AUTO_LENGTH);
        v8::String::new_from_utf8(scope, &bytes, v8::NewStringType::Normal)
            .map(Into::into)
            .ok_or(NAPI_GENERIC_FAILURE)
    } else {
        let key = unbox_value(scope, d.name).ok_or(NAPI_NAME_EXPECTED)?;
        if is_name(key) {
            Ok(key)
        } else {
            Err(NAPI_NAME_EXPECTED)
        }
    }
}

unsafe fn define_one<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    env: napi_env,
    target: v8::Local<'s, v8::Object>,
    d: &NapiPropertyDescriptor,
) -> napi_status {
    let key = match property_key(scope, d) {
        Ok(k) => k,
        Err(s) => return s,
    };
    let key_name: Option<String> = if !d.utf8name.is_null() {
        Some(cstr_to_string(d.utf8name))
    } else {
        None
    };
    let mut desc = if d.getter.is_some() || d.setter.is_some() {
        let get: v8::Local<v8::Value> = match d.getter {
            Some(cb) => match make_function(scope, env, key_name.as_deref(), cb, d.data) {
                Some(f) => f.into(),
                None => return NAPI_GENERIC_FAILURE,
            },
            None => v8::undefined(scope).into(),
        };
        let set: v8::Local<v8::Value> = match d.setter {
            Some(cb) => match make_function(scope, env, key_name.as_deref(), cb, d.data) {
                Some(f) => f.into(),
                None => return NAPI_GENERIC_FAILURE,
            },
            None => v8::undefined(scope).into(),
        };
        v8::PropertyDescriptor::new_from_get_set(get, set)
    } else if let Some(cb) = d.method {
        let Some(f) = make_function(scope, env, key_name.as_deref(), cb, d.data) else {
            return NAPI_GENERIC_FAILURE;
        };
        v8::PropertyDescriptor::new_from_value_writable(f.into(), d.attributes & ATTR_WRITABLE != 0)
    } else {
        let Some(v) = unbox_value(scope, d.value) else {
            return NAPI_INVALID_ARG;
        };
        v8::PropertyDescriptor::new_from_value_writable(v, d.attributes & ATTR_WRITABLE != 0)
    };
    desc.set_enumerable(d.attributes & ATTR_ENUMERABLE != 0);
    desc.set_configurable(d.attributes & ATTR_CONFIGURABLE != 0);
    match target.define_property(scope, key.try_into().unwrap(), &desc) {
        Some(true) => NAPI_OK,
        _ => NAPI_INVALID_ARG,
    }
}

napi_fns! { objects_exports;
    fn napi_create_object(env: napi_env, result: *mut napi_value) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let o = v8::Object::new(scope);
            write_result(scope, result, o.into())
        })
    }

    fn napi_create_array(env: napi_env, result: *mut napi_value) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let a = v8::Array::new(scope, 0);
            write_result(scope, result, a.into())
        })
    }

    fn napi_create_array_with_length(env: napi_env, length: usize, result: *mut napi_value) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let a = v8::Array::new(scope, length.min(i32::MAX as usize) as i32);
            write_result(scope, result, a.into())
        })
    }

    fn napi_is_array(env: napi_env, value: napi_value, result: *mut bool) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let local = get_val!(scope, value);
            *result = local.is_array();
            NAPI_OK
        })
    }

    fn napi_get_array_length(env: napi_env, value: napi_value, result: *mut u32) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let local = get_val!(scope, value);
            let Ok(a) = v8::Local::<v8::Array>::try_from(local) else {
                return NAPI_ARRAY_EXPECTED;
            };
            *result = a.length();
            NAPI_OK
        })
    }

    fn napi_get_prototype(env: napi_env, object: napi_value, result: *mut napi_value) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            let obj = get_obj!(scope, object);
            match obj.get_prototype(scope) {
                Some(p) => write_result(scope, result, p),
                None => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_set_property(env: napi_env, object: napi_value, key: napi_value, value: napi_value) -> napi_status {
        api_js(env, |scope, _| {
            let k = get_val!(scope, key);
            let v = get_val!(scope, value);
            let obj = get_obj!(scope, object);
            match obj.set(scope, k, v) {
                Some(true) => NAPI_OK,
                _ => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_get_property(env: napi_env, object: napi_value, key: napi_value, result: *mut napi_value) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            let k = get_val!(scope, key);
            let obj = get_obj!(scope, object);
            match obj.get(scope, k) {
                Some(v) => write_result(scope, result, v),
                None => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_has_property(env: napi_env, object: napi_value, key: napi_value, result: *mut bool) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            let k = get_val!(scope, key);
            let obj = get_obj!(scope, object);
            match obj.has(scope, k) {
                Some(b) => {
                    *result = b;
                    NAPI_OK
                }
                None => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_delete_property(env: napi_env, object: napi_value, key: napi_value, result: *mut bool) -> napi_status {
        api_js(env, |scope, _| {
            let k = get_val!(scope, key);
            let obj = get_obj!(scope, object);
            match obj.delete(scope, k) {
                Some(b) => {
                    if !result.is_null() {
                        *result = b;
                    }
                    NAPI_OK
                }
                None => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_has_own_property(env: napi_env, object: napi_value, key: napi_value, result: *mut bool) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            let k = get_val!(scope, key);
            if !is_name(k) {
                return NAPI_NAME_EXPECTED;
            }
            let obj = get_obj!(scope, object);
            let name: v8::Local<v8::Name> = k.try_into().unwrap();
            match obj.has_own_property(scope, name) {
                Some(b) => {
                    *result = b;
                    NAPI_OK
                }
                None => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_set_named_property(
        env: napi_env,
        object: napi_value,
        utf8name: *const c_char,
        value: napi_value,
    ) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(utf8name);
            let v = get_val!(scope, value);
            let obj = get_obj!(scope, object);
            let bytes = utf8_from_ptr_len(utf8name, NAPI_AUTO_LENGTH);
            let Some(key) = v8::String::new_from_utf8(scope, &bytes, v8::NewStringType::Normal) else {
                return NAPI_GENERIC_FAILURE;
            };
            match obj.set(scope, key.into(), v) {
                Some(true) => NAPI_OK,
                _ => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_get_named_property(
        env: napi_env,
        object: napi_value,
        utf8name: *const c_char,
        result: *mut napi_value,
    ) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            check_arg!(utf8name);
            let obj = get_obj!(scope, object);
            let bytes = utf8_from_ptr_len(utf8name, NAPI_AUTO_LENGTH);
            let Some(key) = v8::String::new_from_utf8(scope, &bytes, v8::NewStringType::Normal) else {
                return NAPI_GENERIC_FAILURE;
            };
            match obj.get(scope, key.into()) {
                Some(v) => write_result(scope, result, v),
                None => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_has_named_property(
        env: napi_env,
        object: napi_value,
        utf8name: *const c_char,
        result: *mut bool,
    ) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            check_arg!(utf8name);
            let obj = get_obj!(scope, object);
            let bytes = utf8_from_ptr_len(utf8name, NAPI_AUTO_LENGTH);
            let Some(key) = v8::String::new_from_utf8(scope, &bytes, v8::NewStringType::Normal) else {
                return NAPI_GENERIC_FAILURE;
            };
            match obj.has(scope, key.into()) {
                Some(b) => {
                    *result = b;
                    NAPI_OK
                }
                None => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_set_element(env: napi_env, object: napi_value, index: u32, value: napi_value) -> napi_status {
        api_js(env, |scope, _| {
            let v = get_val!(scope, value);
            let obj = get_obj!(scope, object);
            match obj.set_index(scope, index, v) {
                Some(true) => NAPI_OK,
                _ => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_get_element(env: napi_env, object: napi_value, index: u32, result: *mut napi_value) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            let obj = get_obj!(scope, object);
            match obj.get_index(scope, index) {
                Some(v) => write_result(scope, result, v),
                None => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_has_element(env: napi_env, object: napi_value, index: u32, result: *mut bool) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            let obj = get_obj!(scope, object);
            match obj.has_index(scope, index) {
                Some(b) => {
                    *result = b;
                    NAPI_OK
                }
                None => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_delete_element(env: napi_env, object: napi_value, index: u32, result: *mut bool) -> napi_status {
        api_js(env, |scope, _| {
            let obj = get_obj!(scope, object);
            match obj.delete_index(scope, index) {
                Some(b) => {
                    if !result.is_null() {
                        *result = b;
                    }
                    NAPI_OK
                }
                None => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_get_property_names(env: napi_env, object: napi_value, result: *mut napi_value) -> napi_status {
        napi_get_all_property_names(env, object, 0, 2 | 16, 1, result)
    }

    fn napi_get_all_property_names(
        env: napi_env,
        object: napi_value,
        key_mode: c_int,
        key_filter: c_int,
        key_conversion: c_int,
        result: *mut napi_value,
    ) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            let obj = get_obj!(scope, object);
            let mode = match key_mode {
                0 => v8::KeyCollectionMode::IncludePrototypes,
                1 => v8::KeyCollectionMode::OwnOnly,
                _ => return NAPI_INVALID_ARG,
            };
            let mut filter = v8::PropertyFilter::ALL_PROPERTIES;
            if key_filter & 1 != 0 {
                filter = filter | v8::PropertyFilter::ONLY_WRITABLE;
            }
            if key_filter & 2 != 0 {
                filter = filter | v8::PropertyFilter::ONLY_ENUMERABLE;
            }
            if key_filter & 4 != 0 {
                filter = filter | v8::PropertyFilter::ONLY_CONFIGURABLE;
            }
            if key_filter & 8 != 0 {
                filter = filter | v8::PropertyFilter::SKIP_STRINGS;
            }
            if key_filter & 16 != 0 {
                filter = filter | v8::PropertyFilter::SKIP_SYMBOLS;
            }
            let conversion = match key_conversion {
                0 => v8::KeyConversionMode::KeepNumbers,
                1 => v8::KeyConversionMode::ConvertToString,
                _ => return NAPI_INVALID_ARG,
            };
            let args = v8::GetPropertyNamesArgsBuilder::new()
                .mode(mode)
                .property_filter(filter)
                .index_filter(v8::IndexFilter::IncludeIndices)
                .key_conversion(conversion)
                .build();
            match obj.get_property_names(scope, args) {
                Some(names) => write_result(scope, result, names.into()),
                None => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_define_properties(
        env: napi_env,
        object: napi_value,
        property_count: usize,
        properties: *const NapiPropertyDescriptor,
    ) -> napi_status {
        api_js(env, |scope, _| {
            if property_count > 0 {
                check_arg!(properties);
            }
            let local = get_val!(scope, object);
            let Ok(obj) = v8::Local::<v8::Object>::try_from(local) else {
                return NAPI_OBJECT_EXPECTED;
            };
            for i in 0..property_count {
                let d = &*properties.add(i);
                let st = define_one(scope, env, obj, d);
                if st != NAPI_OK {
                    return st;
                }
            }
            NAPI_OK
        })
    }

    fn napi_define_class(
        env: napi_env,
        utf8name: *const c_char,
        length: usize,
        constructor: napi_callback,
        data: *mut c_void,
        property_count: usize,
        properties: *const NapiPropertyDescriptor,
        result: *mut napi_value,
    ) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            check_arg!(utf8name);
            let Some(ctor_cb) = constructor else { return NAPI_INVALID_ARG };
            if property_count > 0 {
                check_arg!(properties);
            }
            let name = String::from_utf8_lossy(&utf8_from_ptr_len(utf8name, length)).into_owned();
            let Some(ctor) = make_class(scope, env, &name, ctor_cb, data) else {
                return NAPI_GENERIC_FAILURE;
            };
            let proto_key = v8::String::new(scope, "prototype").unwrap();
            let Some(proto_val) = ctor.get(scope, proto_key.into()) else {
                return NAPI_GENERIC_FAILURE;
            };
            let Ok(proto) = v8::Local::<v8::Object>::try_from(proto_val) else {
                return NAPI_GENERIC_FAILURE;
            };
            for i in 0..property_count {
                let d = &*properties.add(i);
                let target: v8::Local<v8::Object> = if d.attributes & ATTR_STATIC != 0 {
                    ctor.into()
                } else {
                    proto
                };
                let st = define_one(scope, env, target, d);
                if st != NAPI_OK {
                    return st;
                }
            }
            write_result(scope, result, ctor.into())
        })
    }

    fn napi_instanceof(env: napi_env, object: napi_value, constructor: napi_value, result: *mut bool) -> napi_status {
        api_js(env, |scope, env_ref| {
            check_arg!(result);
            *result = false;
            let obj = get_val!(scope, object);
            let ctor = get_val!(scope, constructor);
            let Ok(ctor_obj) = v8::Local::<v8::Object>::try_from(ctor) else {
                return super::errors::throw_with_code(
                    scope,
                    env_ref,
                    super::errors::ErrorKind::Type,
                    Some("ERR_NAPI_CONS_FUNCTION"),
                    "Constructor must be a function",
                    NAPI_FUNCTION_EXPECTED,
                );
            };
            if !ctor.is_function() {
                return super::errors::throw_with_code(
                    scope,
                    env_ref,
                    super::errors::ErrorKind::Type,
                    Some("ERR_NAPI_CONS_FUNCTION"),
                    "Constructor must be a function",
                    NAPI_FUNCTION_EXPECTED,
                );
            }
            match obj.instance_of(scope, ctor_obj) {
                Some(b) => {
                    *result = b;
                    NAPI_OK
                }
                None => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_object_freeze(env: napi_env, object: napi_value) -> napi_status {
        api_js(env, |scope, _| {
            let obj = get_obj!(scope, object);
            match obj.set_integrity_level(scope, v8::IntegrityLevel::Frozen) {
                Some(true) => NAPI_OK,
                _ => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_object_seal(env: napi_env, object: napi_value) -> napi_status {
        api_js(env, |scope, _| {
            let obj = get_obj!(scope, object);
            match obj.set_integrity_level(scope, v8::IntegrityLevel::Sealed) {
                Some(true) => NAPI_OK,
                _ => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_create_external(
        env: napi_env,
        data: *mut c_void,
        finalize_cb: napi_finalize,
        finalize_hint: *mut c_void,
        result: *mut napi_value,
    ) -> napi_status {
        api(env, |scope, env_ref| {
            check_arg!(result);
            let ext = v8::External::new(scope, data);
            if finalize_cb.is_some() {
                super::refs::attach_weak_finalizer(
                    scope,
                    ext.into(),
                    env_ref as *mut NapiEnv,
                    finalize_cb,
                    data,
                    finalize_hint,
                    None,
                );
            }
            write_result(scope, result, ext.into())
        })
    }

    fn napi_get_value_external(env: napi_env, value: napi_value, result: *mut *mut c_void) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let local = get_val!(scope, value);
            let Ok(ext) = v8::Local::<v8::External>::try_from(local) else {
                return NAPI_INVALID_ARG;
            };
            *result = ext.value();
            NAPI_OK
        })
    }

    fn napi_wrap(
        env: napi_env,
        js_object: napi_value,
        native_object: *mut c_void,
        finalize_cb: napi_finalize,
        finalize_hint: *mut c_void,
        result: *mut napi_ref_ptr,
    ) -> napi_status {
        api_js(env, |scope, env_ref| {
            let local = get_val!(scope, js_object);
            let Ok(obj) = v8::Local::<v8::Object>::try_from(local) else {
                return NAPI_OBJECT_EXPECTED;
            };
            let key = private_key(scope, "napi_wrap");
            if obj.has_private(scope, key).unwrap_or(false) {
                return NAPI_INVALID_ARG;
            }
            let info = Box::into_raw(Box::new(WrapInfo {
                native: native_object,
                weak_id: 0,
            }));
            let weak_id = super::refs::attach_weak_finalizer(
                scope,
                obj.into(),
                env_ref as *mut NapiEnv,
                finalize_cb,
                native_object,
                finalize_hint,
                Some((free_wrap_info, info as *mut c_void)),
            );
            (*info).weak_id = weak_id;
            let ext = v8::External::new(scope, info as *mut c_void);
            obj.set_private(scope, key, ext.into());
            if !result.is_null() {
                return super::refs::create_ref(scope, env_ref as *mut NapiEnv, obj.into(), 0, result);
            }
            NAPI_OK
        })
    }

    fn napi_unwrap(env: napi_env, js_object: napi_value, result: *mut *mut c_void) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            let local = get_val!(scope, js_object);
            let Ok(obj) = v8::Local::<v8::Object>::try_from(local) else {
                return NAPI_OBJECT_EXPECTED;
            };
            let key = private_key(scope, "napi_wrap");
            let Some(v) = obj.get_private(scope, key) else {
                return NAPI_INVALID_ARG;
            };
            let Ok(ext) = v8::Local::<v8::External>::try_from(v) else {
                return NAPI_INVALID_ARG;
            };
            let info = &*(ext.value() as *const WrapInfo);
            *result = info.native;
            NAPI_OK
        })
    }

    fn napi_remove_wrap(env: napi_env, js_object: napi_value, result: *mut *mut c_void) -> napi_status {
        api_js(env, |scope, _| {
            let local = get_val!(scope, js_object);
            let Ok(obj) = v8::Local::<v8::Object>::try_from(local) else {
                return NAPI_OBJECT_EXPECTED;
            };
            let key = private_key(scope, "napi_wrap");
            let Some(v) = obj.get_private(scope, key) else {
                return NAPI_INVALID_ARG;
            };
            let Ok(ext) = v8::Local::<v8::External>::try_from(v) else {
                return NAPI_INVALID_ARG;
            };
            let info_ptr = ext.value() as *mut WrapInfo;
            let native = (*info_ptr).native;
            super::refs::cancel_weak(scope, (*info_ptr).weak_id);
            free_wrap_info(info_ptr as *mut c_void);
            obj.delete_private(scope, key);
            if !result.is_null() {
                *result = native;
            }
            NAPI_OK
        })
    }

    fn napi_type_tag_object(env: napi_env, value: napi_value, type_tag: *const [u64; 2]) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(type_tag);
            let local = get_val!(scope, value);
            let Ok(obj) = v8::Local::<v8::Object>::try_from(local) else {
                return NAPI_OBJECT_EXPECTED;
            };
            let key = private_key(scope, "napi_type_tag");
            if obj.has_private(scope, key).unwrap_or(false) {
                return NAPI_INVALID_ARG;
            }
            let lower = v8::BigInt::new_from_u64(scope, (*type_tag)[0]);
            let upper = v8::BigInt::new_from_u64(scope, (*type_tag)[1]);
            let arr = v8::Array::new_with_elements(scope, &[lower.into(), upper.into()]);
            obj.set_private(scope, key, arr.into());
            NAPI_OK
        })
    }

    fn napi_check_object_type_tag(
        env: napi_env,
        value: napi_value,
        type_tag: *const [u64; 2],
        result: *mut bool,
    ) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(type_tag);
            check_arg!(result);
            let local = get_val!(scope, value);
            let Ok(obj) = v8::Local::<v8::Object>::try_from(local) else {
                return NAPI_OBJECT_EXPECTED;
            };
            let key = private_key(scope, "napi_type_tag");
            *result = false;
            if let Some(v) = obj.get_private(scope, key) {
                if let Ok(arr) = v8::Local::<v8::Array>::try_from(v) {
                    let a = arr.get_index(scope, 0);
                    let b = arr.get_index(scope, 1);
                    if let (Some(a), Some(b)) = (a, b) {
                        if let (Ok(a), Ok(b)) = (
                            v8::Local::<v8::BigInt>::try_from(a),
                            v8::Local::<v8::BigInt>::try_from(b),
                        ) {
                            *result = a.u64_value().0 == (*type_tag)[0]
                                && b.u64_value().0 == (*type_tag)[1];
                        }
                    }
                }
            }
            NAPI_OK
        })
    }
}

pub(crate) type napi_ref_ptr = *mut super::refs::NapiRef;
