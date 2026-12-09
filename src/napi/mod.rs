//! Minimal N-API (napi) host for `process.dlopen`.
#![allow(non_camel_case_types)]
//!
//! Supports the hello loader plus a non-hello pattern: callbacks that read
//! numeric / UTF-8 string arguments via `napi_get_cb_info` and return numbers
//! or strings. This is still Experimental — not Node ABI parity, not
//! Prisma/sharp/better-sqlite3.

use rusty_v8 as v8;
use std::cell::Cell;
use std::ffi::{c_char, c_void, CStr};
use std::os::raw::c_int;

pub type napi_env = *mut NapiEnv;
pub type napi_value = *mut v8::Global<v8::Value>;
pub type napi_callback_info = *mut NapiCallbackInfo;
pub type napi_status = c_int;
#[allow(non_camel_case_types)]
pub type napi_callback = Option<unsafe extern "C" fn(napi_env, napi_callback_info) -> napi_value>;

pub const NAPI_OK: napi_status = 0;
pub const NAPI_GENERIC_FAILURE: napi_status = 1;
pub const NAPI_INVALID_ARG: napi_status = 2;
pub const NAPI_NUMBER_EXPECTED: napi_status = 3;
pub const NAPI_STRING_EXPECTED: napi_status = 4;

pub struct NapiEnv {
    _private: u8,
}

pub struct NapiCallbackInfo {
    #[allow(dead_code)]
    env: napi_env,
    this: napi_value,
    argv: Vec<napi_value>,
    data: *mut c_void,
}

thread_local! {
    static CURRENT_SCOPE: Cell<*mut ()> = const { Cell::new(std::ptr::null_mut()) };
    static CURRENT_ENV: Cell<napi_env> = const { Cell::new(std::ptr::null_mut()) };
}

fn set_current_scope(scope: &mut v8::PinScope) {
    let ptr = scope as *mut v8::PinScope as *mut ();
    CURRENT_SCOPE.with(|cell| cell.set(ptr));
}

fn clear_current_scope() {
    CURRENT_SCOPE.with(|cell| cell.set(std::ptr::null_mut()));
}

fn with_scope<F, R>(f: F) -> Option<R>
where
    F: FnOnce(&mut v8::PinScope) -> R,
{
    let ptr = CURRENT_SCOPE.with(|cell| cell.get());
    if ptr.is_null() {
        return None;
    }
    Some(f(unsafe { &mut *(ptr as *mut v8::PinScope) }))
}

fn box_value(scope: &mut v8::PinScope, local: v8::Local<v8::Value>) -> napi_value {
    Box::into_raw(Box::new(v8::Global::new(scope, local)))
}

fn unbox_value<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: napi_value,
) -> Option<v8::Local<'s, v8::Value>> {
    if value.is_null() {
        return None;
    }
    let global = unsafe { &*value };
    Some(v8::Local::new(scope, global))
}

fn retain_napi_c_abi() {
    // Keep symbols in the amber dynsym table for Linux dlopen of .node addons.
    let fns: &[*const ()] = &[
        napi_create_string_utf8 as *const (),
        napi_create_function as *const (),
        napi_set_named_property as *const (),
        napi_get_undefined as *const (),
        napi_get_cb_info as *const (),
        napi_create_object as *const (),
        napi_create_double as *const (),
        napi_get_value_double as *const (),
        napi_get_value_string_utf8 as *const (),
        napi_typeof as *const (),
    ];
    std::hint::black_box(fns);
}

/// Load `napi_register_module_v1` from `filename` and assign the result to `module.exports`.
pub fn load_napi_addon(scope: &mut v8::PinScope, module: v8::Local<v8::Object>, filename: &str) {
    retain_napi_c_abi();
    set_current_scope(scope);
    let env = Box::into_raw(Box::new(NapiEnv { _private: 0 }));
    CURRENT_ENV.with(|cell| cell.set(env));

    let exports_obj = v8::Object::new(scope);
    let exports = box_value(scope, exports_obj.into());

    let register = match resolve_register(filename) {
        Ok(ptr) => ptr,
        Err(msg) => {
            clear_current_scope();
            let s = v8::String::new(scope, &msg).unwrap();
            let err = v8::Exception::error(scope, s);
            scope.throw_exception(err);
            return;
        }
    };

    let result = unsafe { register(env, exports) };
    let result_local = unbox_value(scope, result).unwrap_or(exports_obj.into());

    let exports_key = v8::String::new(scope, "exports").unwrap();
    let _ = module.set(scope, exports_key.into(), result_local);

    clear_current_scope();
}

type RegisterFn = unsafe extern "C" fn(napi_env, napi_value) -> napi_value;

fn resolve_register(filename: &str) -> Result<RegisterFn, String> {
    #[cfg(unix)]
    unsafe {
        use std::ffi::CString;
        let c_path = CString::new(filename).map_err(|e| e.to_string())?;
        let handle = libc::dlopen(c_path.as_ptr(), libc::RTLD_LAZY | libc::RTLD_GLOBAL);
        if handle.is_null() {
            let err_ptr = libc::dlerror();
            let err_msg = if !err_ptr.is_null() {
                CStr::from_ptr(err_ptr).to_string_lossy().into_owned()
            } else {
                "unknown dlopen error".to_string()
            };
            return Err(format!(
                "Failed to load native module '{}': {}",
                filename, err_msg
            ));
        }
        let napi_sym = CString::new("napi_register_module_v1").unwrap();
        let ptr = libc::dlsym(handle, napi_sym.as_ptr());
        if ptr.is_null() {
            libc::dlclose(handle);
            return Err(format!(
                "Native module '{}' does not export napi_register_module_v1",
                filename
            ));
        }
        Ok(std::mem::transmute(ptr))
    }

    #[cfg(windows)]
    unsafe {
        use std::ffi::CString;
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};
        let c_path = CString::new(filename).map_err(|e| e.to_string())?;
        let handle = LoadLibraryA(c_path.as_ptr() as *const u8);
        // windows-sys 0.52: HMODULE is isize, not a pointer.
        if handle == 0 {
            return Err(format!("Failed to load native module '{}'", filename));
        }
        let proc = GetProcAddress(handle, b"napi_register_module_v1\0".as_ptr());
        let Some(proc) = proc else {
            return Err(format!(
                "Native module '{}' does not export napi_register_module_v1",
                filename
            ));
        };
        Ok(std::mem::transmute(proc))
    }
}

fn utf8_from_ptr_len(str_ptr: *const c_char, length: usize) -> String {
    if str_ptr.is_null() {
        return String::new();
    }
    if length == usize::MAX {
        unsafe { CStr::from_ptr(str_ptr).to_string_lossy().into_owned() }
    } else {
        let slice = unsafe { std::slice::from_raw_parts(str_ptr as *const u8, length) };
        String::from_utf8_lossy(slice).into_owned()
    }
}

#[no_mangle]
pub unsafe extern "C" fn napi_create_string_utf8(
    _env: napi_env,
    str_ptr: *const c_char,
    length: usize,
    result: *mut napi_value,
) -> napi_status {
    let Some(()) = with_scope(|scope| {
        let text = utf8_from_ptr_len(str_ptr, length);
        let local = v8::String::new(scope, &text).unwrap();
        if !result.is_null() {
            *result = box_value(scope, local.into());
        }
    }) else {
        return NAPI_GENERIC_FAILURE;
    };
    NAPI_OK
}

#[no_mangle]
pub unsafe extern "C" fn napi_get_undefined(
    _env: napi_env,
    result: *mut napi_value,
) -> napi_status {
    let Some(()) = with_scope(|scope| {
        let undef = v8::undefined(scope);
        if !result.is_null() {
            *result = box_value(scope, undef.into());
        }
    }) else {
        return NAPI_GENERIC_FAILURE;
    };
    NAPI_OK
}

#[no_mangle]
pub unsafe extern "C" fn napi_set_named_property(
    _env: napi_env,
    object: napi_value,
    utf8name: *const c_char,
    value: napi_value,
) -> napi_status {
    let Some(ok) = with_scope(|scope| {
        let Some(obj_val) = unbox_value(scope, object) else {
            return false;
        };
        let Ok(obj) = v8::Local::<v8::Object>::try_from(obj_val) else {
            return false;
        };
        let Some(prop_val) = unbox_value(scope, value) else {
            return false;
        };
        let name = if utf8name.is_null() {
            String::new()
        } else {
            CStr::from_ptr(utf8name).to_string_lossy().into_owned()
        };
        let key = v8::String::new(scope, &name).unwrap();
        obj.set(scope, key.into(), prop_val);
        true
    }) else {
        return NAPI_GENERIC_FAILURE;
    };
    if ok {
        NAPI_OK
    } else {
        NAPI_GENERIC_FAILURE
    }
}

fn napi_function_trampoline(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    set_current_scope(scope);
    let env = CURRENT_ENV.with(|cell| cell.get());
    // RSI: single External decode for callback + optional user data pointer pair.
    let (callback, user_data): (napi_callback, *mut c_void) =
        v8::Local::<v8::External>::try_from(args.data())
            .ok()
            .map(|ext| {
                let packed = ext.value() as usize;
                // Low bit unused on function pointers; we store only the callback
                // in External and keep user data in a side External... simpler:
                // External holds callback; user data was ignored historically.
                // For create_function we now pack (cb, data) via a heap pair.
                if packed == 0 {
                    (None, std::ptr::null_mut())
                } else {
                    let pair = unsafe { &*(packed as *const CallbackPair) };
                    (Some(pair.cb), pair.data)
                }
            })
            .unwrap_or((None, std::ptr::null_mut()));

    let this = box_value(scope, args.this().into());
    let argc = args.length().max(0) as usize;
    let mut argv = Vec::with_capacity(argc);
    for i in 0..argc {
        argv.push(box_value(scope, args.get(i as i32)));
    }

    let info = Box::into_raw(Box::new(NapiCallbackInfo {
        env,
        this,
        argv,
        data: user_data,
    }));
    let ret = if let Some(callback) = callback {
        unsafe { callback(env, info) }
    } else {
        std::ptr::null_mut()
    };
    if let Some(local) = unbox_value(scope, ret) {
        rv.set(local);
    }
    // Leak info for now (same lifetime model as hello host); values stay Global.
    let _ = info;
    clear_current_scope();
}

struct CallbackPair {
    cb: unsafe extern "C" fn(napi_env, napi_callback_info) -> napi_value,
    data: *mut c_void,
}

#[no_mangle]
pub unsafe extern "C" fn napi_create_function(
    env: napi_env,
    utf8name: *const c_char,
    length: usize,
    cb: napi_callback,
    data: *mut c_void,
    result: *mut napi_value,
) -> napi_status {
    let name = utf8name_to_string(utf8name, length);
    CURRENT_ENV.with(|cell| cell.set(env));
    let Some(ok) = with_scope(|scope| {
        let Some(cb_fn) = cb else {
            return false;
        };
        let pair = Box::into_raw(Box::new(CallbackPair { cb: cb_fn, data }));
        let external = v8::External::new(scope, pair as *mut c_void);
        let func = v8::Function::builder(napi_function_trampoline)
            .data(external.into())
            .build(scope);
        let Some(func) = func else {
            return false;
        };
        let _ = name;
        if !result.is_null() {
            *result = box_value(scope, func.into());
        }
        true
    }) else {
        return NAPI_GENERIC_FAILURE;
    };
    if ok {
        NAPI_OK
    } else {
        NAPI_GENERIC_FAILURE
    }
}

fn utf8name_to_string(ptr: *const c_char, length: usize) -> String {
    if ptr.is_null() {
        return String::new();
    }
    utf8_from_ptr_len(ptr, length)
}

#[no_mangle]
pub unsafe extern "C" fn napi_get_cb_info(
    _env: napi_env,
    cbinfo: napi_callback_info,
    argc: *mut usize,
    argv: *mut napi_value,
    this_arg: *mut napi_value,
    data: *mut *mut c_void,
) -> napi_status {
    if cbinfo.is_null() {
        return NAPI_INVALID_ARG;
    }
    let info = &*cbinfo;
    let actual = info.argv.len();
    if !argc.is_null() {
        let want = *argc;
        if !argv.is_null() {
            let n = want.min(actual);
            for i in 0..n {
                *argv.add(i) = info.argv[i];
            }
        }
        *argc = actual;
    }
    if !this_arg.is_null() {
        *this_arg = info.this;
    }
    if !data.is_null() {
        *data = info.data;
    }
    NAPI_OK
}

#[no_mangle]
pub unsafe extern "C" fn napi_create_object(
    _env: napi_env,
    result: *mut napi_value,
) -> napi_status {
    let Some(()) = with_scope(|scope| {
        let obj = v8::Object::new(scope);
        if !result.is_null() {
            *result = box_value(scope, obj.into());
        }
    }) else {
        return NAPI_GENERIC_FAILURE;
    };
    NAPI_OK
}

#[no_mangle]
pub unsafe extern "C" fn napi_create_double(
    _env: napi_env,
    value: f64,
    result: *mut napi_value,
) -> napi_status {
    let Some(()) = with_scope(|scope| {
        let local = v8::Number::new(scope, value);
        if !result.is_null() {
            *result = box_value(scope, local.into());
        }
    }) else {
        return NAPI_GENERIC_FAILURE;
    };
    NAPI_OK
}

#[no_mangle]
pub unsafe extern "C" fn napi_get_value_double(
    _env: napi_env,
    value: napi_value,
    result: *mut f64,
) -> napi_status {
    let Some(status) = with_scope(|scope| {
        let Some(local) = unbox_value(scope, value) else {
            return NAPI_INVALID_ARG;
        };
        if !local.is_number() {
            return NAPI_NUMBER_EXPECTED;
        }
        if !result.is_null() {
            *result = local.number_value(scope).unwrap_or(f64::NAN);
        }
        NAPI_OK
    }) else {
        return NAPI_GENERIC_FAILURE;
    };
    status
}

#[no_mangle]
pub unsafe extern "C" fn napi_get_value_string_utf8(
    _env: napi_env,
    value: napi_value,
    buf: *mut c_char,
    bufsize: usize,
    result: *mut usize,
) -> napi_status {
    let Some(status) = with_scope(|scope| {
        let Some(local) = unbox_value(scope, value) else {
            return NAPI_INVALID_ARG;
        };
        let Ok(s) = v8::Local::<v8::String>::try_from(local) else {
            return NAPI_STRING_EXPECTED;
        };
        let text = s.to_rust_string_lossy(scope);
        let bytes = text.as_bytes();
        if buf.is_null() {
            if !result.is_null() {
                *result = bytes.len();
            }
            return NAPI_OK;
        }
        if bufsize == 0 {
            if !result.is_null() {
                *result = 0;
            }
            return NAPI_OK;
        }
        let copy_len = bytes.len().min(bufsize.saturating_sub(1));
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf as *mut u8, copy_len);
        *buf.add(copy_len) = 0;
        if !result.is_null() {
            *result = copy_len;
        }
        NAPI_OK
    }) else {
        return NAPI_GENERIC_FAILURE;
    };
    status
}

/// Minimal `napi_valuetype` subset used by the add/echo fixtures.
pub type napi_valuetype = c_int;
pub const NAPI_UNDEFINED: napi_valuetype = 0;
pub const NAPI_NULL: napi_valuetype = 1;
pub const NAPI_BOOLEAN: napi_valuetype = 2;
pub const NAPI_NUMBER: napi_valuetype = 3;
pub const NAPI_STRING: napi_valuetype = 4;
pub const NAPI_OBJECT: napi_valuetype = 6;
pub const NAPI_FUNCTION: napi_valuetype = 7;

#[no_mangle]
pub unsafe extern "C" fn napi_typeof(
    _env: napi_env,
    value: napi_value,
    result: *mut napi_valuetype,
) -> napi_status {
    let Some(status) = with_scope(|scope| {
        let Some(local) = unbox_value(scope, value) else {
            return NAPI_INVALID_ARG;
        };
        if result.is_null() {
            return NAPI_INVALID_ARG;
        }
        *result = if local.is_undefined() {
            NAPI_UNDEFINED
        } else if local.is_null() {
            NAPI_NULL
        } else if local.is_boolean() {
            NAPI_BOOLEAN
        } else if local.is_number() {
            NAPI_NUMBER
        } else if local.is_string() {
            NAPI_STRING
        } else if local.is_function() {
            NAPI_FUNCTION
        } else if local.is_object() {
            NAPI_OBJECT
        } else {
            NAPI_OBJECT
        };
        NAPI_OK
    }) else {
        return NAPI_GENERIC_FAILURE;
    };
    status
}
