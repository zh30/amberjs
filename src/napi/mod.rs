//! N-API host for `process.dlopen` (Experimental).
//!
//! A V8-backed implementation of the commonly used Node-API surface: values of
//! every type, objects / arrays / functions / classes, strings, errors and
//! pending exceptions, handle scopes, references, wrap / external / type tags,
//! ArrayBuffer / TypedArray / DataView / Buffer, BigInt / Date / Symbol,
//! promises, async work, thread-safe functions and module registration.
//!
//! Enum values and struct layouts follow Node's `js_native_api_types.h` so
//! addons compiled against the real headers can link against the `amber`
//! executable. This is **not** a Node ABI compatibility commitment: see
//! `docs/CURRENT_SCOPE.md` for the exact list of implemented and unsupported
//! functions.
#![allow(non_camel_case_types)]
#![allow(clippy::missing_safety_doc)]

use rusty_v8 as v8;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::{c_char, c_void, CStr, CString};
use std::os::raw::c_int;
use std::sync::Mutex;

macro_rules! napi_fns {
    (
        $list:ident;
        $(
            fn $name:ident ( $($arg:ident : $ty:ty),* $(,)? ) $(-> $ret:ty)? $body:block
        )*
    ) => {
        $(
            #[no_mangle]
            pub unsafe extern "C" fn $name($($arg: $ty),*) $(-> $ret)? $body
        )*
        pub(crate) fn $list() -> Vec<(&'static str, *const ())> {
            vec![ $( (stringify!($name), $name as *const ()) ),* ]
        }
    };
}

mod async_work;
mod buffers;
mod errors;
mod functions;
mod objects;
mod refs;
mod values;

pub use async_work::{has_pending_napi_work, pump_pending_napi_jobs};
pub use refs::run_env_cleanup_hooks;

pub type napi_env = *mut NapiEnv;
pub type napi_value = *mut v8::Global<v8::Value>;
pub type napi_callback_info = *mut NapiCallbackInfo;
pub type napi_status = c_int;
pub type napi_callback = Option<unsafe extern "C" fn(napi_env, napi_callback_info) -> napi_value>;
pub type napi_finalize = Option<unsafe extern "C" fn(napi_env, *mut c_void, *mut c_void)>;
pub type napi_valuetype = c_int;

pub const NAPI_OK: napi_status = 0;
pub const NAPI_INVALID_ARG: napi_status = 1;
pub const NAPI_OBJECT_EXPECTED: napi_status = 2;
pub const NAPI_STRING_EXPECTED: napi_status = 3;
pub const NAPI_NAME_EXPECTED: napi_status = 4;
pub const NAPI_FUNCTION_EXPECTED: napi_status = 5;
pub const NAPI_NUMBER_EXPECTED: napi_status = 6;
pub const NAPI_BOOLEAN_EXPECTED: napi_status = 7;
pub const NAPI_ARRAY_EXPECTED: napi_status = 8;
pub const NAPI_GENERIC_FAILURE: napi_status = 9;
pub const NAPI_PENDING_EXCEPTION: napi_status = 10;
pub const NAPI_CANCELLED: napi_status = 11;
pub const NAPI_ESCAPE_CALLED_TWICE: napi_status = 12;
pub const NAPI_HANDLE_SCOPE_MISMATCH: napi_status = 13;
pub const NAPI_CALLBACK_SCOPE_MISMATCH: napi_status = 14;
pub const NAPI_QUEUE_FULL: napi_status = 15;
pub const NAPI_CLOSING: napi_status = 16;
pub const NAPI_BIGINT_EXPECTED: napi_status = 17;
pub const NAPI_DATE_EXPECTED: napi_status = 18;
pub const NAPI_ARRAYBUFFER_EXPECTED: napi_status = 19;
pub const NAPI_DETACHABLE_ARRAYBUFFER_EXPECTED: napi_status = 20;
pub const NAPI_WOULD_DEADLOCK: napi_status = 21;

pub const NAPI_UNDEFINED: napi_valuetype = 0;
pub const NAPI_NULL: napi_valuetype = 1;
pub const NAPI_BOOLEAN: napi_valuetype = 2;
pub const NAPI_NUMBER: napi_valuetype = 3;
pub const NAPI_STRING: napi_valuetype = 4;
pub const NAPI_SYMBOL: napi_valuetype = 5;
pub const NAPI_OBJECT: napi_valuetype = 6;
pub const NAPI_FUNCTION: napi_valuetype = 7;
pub const NAPI_EXTERNAL: napi_valuetype = 8;
pub const NAPI_BIGINT: napi_valuetype = 9;

pub const NAPI_AUTO_LENGTH: usize = usize::MAX;

/// Layout of Node's `napi_extended_error_info`.
#[repr(C)]
pub struct NapiExtendedErrorInfo {
    pub error_message: *const c_char,
    pub engine_reserved: *mut c_void,
    pub engine_error_code: u32,
    pub error_code: napi_status,
}

#[allow(dead_code)]
pub(crate) struct InstanceData {
    pub data: *mut c_void,
    pub finalize: napi_finalize,
    pub hint: *mut c_void,
}

pub struct NapiEnv {
    pub(crate) last_error: NapiExtendedErrorInfo,
    pub(crate) pending_exception: Option<v8::Global<v8::Value>>,
    pub(crate) instance_data: InstanceData,
    pub(crate) filename_url: CString,
    #[allow(dead_code)]
    pub(crate) module_api_version: i32,
}

pub struct NapiCallbackInfo {
    pub(crate) this: napi_value,
    pub(crate) argv: Vec<napi_value>,
    pub(crate) data: *mut c_void,
    pub(crate) new_target: napi_value,
}

pub(crate) struct HandleScopeRec {
    pub mark: usize,
    pub escape_slot: napi_value,
    pub escaped: bool,
    pub escapable: bool,
}

thread_local! {
    static CURRENT_SCOPE: Cell<*mut ()> = const { Cell::new(std::ptr::null_mut()) };
    static HANDLES: RefCell<Vec<napi_value>> = const { RefCell::new(Vec::new()) };
    static SCOPE_STACK: RefCell<Vec<*mut HandleScopeRec>> = const { RefCell::new(Vec::new()) };
    static PENDING_LEGACY_MODULE: Cell<*mut NapiModule> = const { Cell::new(std::ptr::null_mut()) };
    /// A legacy addon registers from a constructor that only runs on the first
    /// `dlopen`; later loads of the same file reuse its init function.
    static LEGACY_BY_PATH: RefCell<std::collections::HashMap<String, RegisterFn>> =
        RefCell::new(std::collections::HashMap::new());
}

/// Finalizers are queued here (possibly from GC / allocator threads) and run on
/// the JS thread by `pump_pending_napi_jobs`; napi calls are never made from GC.
pub(crate) struct PendingFinalizer {
    pub env: napi_env,
    pub cb: napi_finalize,
    pub data: *mut c_void,
    pub hint: *mut c_void,
    pub weak_id: Option<u64>,
    pub free: Option<refs::FreeFn>,
}
unsafe impl Send for PendingFinalizer {}

pub(crate) static FINALIZER_QUEUE: Mutex<VecDeque<PendingFinalizer>> = Mutex::new(VecDeque::new());

pub(crate) fn queue_finalizer(f: PendingFinalizer) {
    if let Ok(mut q) = FINALIZER_QUEUE.lock() {
        q.push_back(f);
    }
}

pub(crate) fn set_current_scope(scope: &mut v8::PinScope) -> *mut () {
    let ptr = scope as *mut v8::PinScope as *mut ();
    CURRENT_SCOPE.with(|cell| cell.replace(ptr))
}

pub(crate) fn restore_current_scope(prev: *mut ()) {
    CURRENT_SCOPE.with(|cell| cell.set(prev));
}

pub(crate) fn with_scope<F, R>(f: F) -> Option<R>
where
    F: FnOnce(&mut v8::PinScope) -> R,
{
    let ptr = CURRENT_SCOPE.with(|cell| cell.get());
    if ptr.is_null() {
        return None;
    }
    Some(f(unsafe { &mut *(ptr as *mut v8::PinScope) }))
}

pub(crate) fn handle_mark() -> usize {
    HANDLES.with(|h| h.borrow().len())
}

pub(crate) fn release_handles_to(mark: usize) {
    let dropped: Vec<napi_value> = HANDLES.with(|h| {
        let mut h = h.borrow_mut();
        if mark < h.len() {
            h.split_off(mark)
        } else {
            Vec::new()
        }
    });
    for ptr in dropped {
        unsafe { drop(Box::from_raw(ptr)) };
    }
}

pub(crate) fn box_value(scope: &mut v8::PinScope, local: v8::Local<v8::Value>) -> napi_value {
    let ptr = Box::into_raw(Box::new(v8::Global::new(scope, local)));
    HANDLES.with(|h| h.borrow_mut().push(ptr));
    ptr
}

pub(crate) fn unbox_value<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: napi_value,
) -> Option<v8::Local<'s, v8::Value>> {
    if value.is_null() {
        return None;
    }
    let global = unsafe { &*value };
    Some(v8::Local::new(scope, global))
}

pub(crate) fn set_last_error(env: &mut NapiEnv, status: napi_status) -> napi_status {
    env.last_error.error_code = status;
    env.last_error.engine_error_code = 0;
    env.last_error.engine_reserved = std::ptr::null_mut();
    status
}

/// Entry point for calls that cannot run JavaScript.
pub(crate) unsafe fn api<F>(env: napi_env, f: F) -> napi_status
where
    F: FnOnce(&mut v8::PinScope, &mut NapiEnv) -> napi_status,
{
    if env.is_null() {
        return NAPI_INVALID_ARG;
    }
    let env_ref = &mut *env;
    let status = with_scope(|scope| f(scope, env_ref)).unwrap_or(NAPI_GENERIC_FAILURE);
    set_last_error(&mut *env, status)
}

/// Entry point for calls that may run JavaScript (Node's `NAPI_PREAMBLE`):
/// refuses to run while an exception is pending and converts a thrown
/// exception into the env's pending exception.
pub(crate) unsafe fn api_js<F>(env: napi_env, f: F) -> napi_status
where
    F: FnOnce(&mut v8::PinScope, &mut NapiEnv) -> napi_status,
{
    if env.is_null() {
        return NAPI_INVALID_ARG;
    }
    let env_ref = &mut *env;
    if env_ref.pending_exception.is_some() {
        return set_last_error(env_ref, NAPI_PENDING_EXCEPTION);
    }
    let status = with_scope(|scope| {
        v8::tc_scope!(let tc, scope);
        let st = f(tc, env_ref);
        if tc.has_caught() {
            if let Some(exc) = tc.exception() {
                env_ref.pending_exception = Some(v8::Global::new(tc, exc));
            }
            NAPI_PENDING_EXCEPTION
        } else {
            st
        }
    })
    .unwrap_or(NAPI_GENERIC_FAILURE);
    set_last_error(&mut *env, status)
}

macro_rules! check_arg {
    ($e:expr) => {
        if $e.is_null() {
            return $crate::napi::NAPI_INVALID_ARG;
        }
    };
}

macro_rules! get_val {
    ($scope:expr, $v:expr) => {
        match $crate::napi::unbox_value($scope, $v) {
            Some(x) => x,
            None => return $crate::napi::NAPI_INVALID_ARG,
        }
    };
}

pub(crate) use {check_arg, get_val};

pub(crate) unsafe fn write_result(
    scope: &mut v8::PinScope,
    result: *mut napi_value,
    local: v8::Local<v8::Value>,
) -> napi_status {
    if result.is_null() {
        return NAPI_INVALID_ARG;
    }
    *result = box_value(scope, local);
    NAPI_OK
}

pub(crate) fn utf8_from_ptr_len(str_ptr: *const c_char, length: usize) -> Vec<u8> {
    if str_ptr.is_null() {
        return Vec::new();
    }
    unsafe {
        if length == NAPI_AUTO_LENGTH {
            CStr::from_ptr(str_ptr).to_bytes().to_vec()
        } else {
            std::slice::from_raw_parts(str_ptr as *const u8, length).to_vec()
        }
    }
}

pub(crate) fn cstr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(ptr).to_string_lossy().into_owned() }
    }
}

pub(crate) fn new_env(filename: &str, module_api_version: i32) -> napi_env {
    let url = if filename.starts_with("file://") {
        filename.to_string()
    } else {
        format!("file://{}", filename)
    };
    Box::into_raw(Box::new(NapiEnv {
        last_error: NapiExtendedErrorInfo {
            error_message: std::ptr::null(),
            engine_reserved: std::ptr::null_mut(),
            engine_error_code: 0,
            error_code: NAPI_OK,
        },
        pending_exception: None,
        instance_data: InstanceData {
            data: std::ptr::null_mut(),
            finalize: None,
            hint: std::ptr::null_mut(),
        },
        filename_url: CString::new(url).unwrap_or_default(),
        module_api_version,
    }))
}

/// Layout of Node's `napi_module` (legacy `napi_module_register` path).
#[repr(C)]
pub struct NapiModule {
    pub nm_version: c_int,
    pub nm_flags: u32,
    pub nm_filename: *const c_char,
    pub nm_register_func: Option<unsafe extern "C" fn(napi_env, napi_value) -> napi_value>,
    pub nm_modname: *const c_char,
    pub nm_priv: *mut c_void,
    pub reserved: [*mut c_void; 4],
}

type RegisterFn = unsafe extern "C" fn(napi_env, napi_value) -> napi_value;

enum Registration {
    Modern(RegisterFn, i32),
    Legacy(RegisterFn),
}

napi_fns! { module_exports;
    fn napi_module_register(module: *mut NapiModule) {
        PENDING_LEGACY_MODULE.with(|cell| cell.set(module));
    }
}

fn all_exports() -> Vec<(&'static str, *const ())> {
    let mut v = module_exports();
    v.extend(values::values_exports());
    v.extend(objects::objects_exports());
    v.extend(functions::functions_exports());
    v.extend(errors::errors_exports());
    v.extend(refs::refs_exports());
    v.extend(buffers::buffers_exports());
    v.extend(async_work::async_exports());
    v
}

/// Names of every `napi_*` / `node_api_*` symbol this host defines.
pub fn exported_symbol_names() -> Vec<&'static str> {
    all_exports().into_iter().map(|(n, _)| n).collect()
}

fn retain_napi_c_abi() {
    // Keep symbols in the amber dynsym table for dlopen of .node addons: the
    // linker would otherwise drop `#[no_mangle]` functions nothing references.
    std::hint::black_box(all_exports());
}

fn dlopen_error(filename: &str) -> String {
    #[cfg(unix)]
    unsafe {
        let err_ptr = libc::dlerror();
        let err_msg = if !err_ptr.is_null() {
            CStr::from_ptr(err_ptr).to_string_lossy().into_owned()
        } else {
            "unknown dlopen error".to_string()
        };
        format!("Failed to load native module '{}': {}", filename, err_msg)
    }
    #[cfg(not(unix))]
    {
        format!("Failed to load native module '{}'", filename)
    }
}

fn resolve_registration(filename: &str) -> Result<Registration, String> {
    PENDING_LEGACY_MODULE.with(|cell| cell.set(std::ptr::null_mut()));
    #[cfg(unix)]
    unsafe {
        let c_path = CString::new(filename).map_err(|e| e.to_string())?;
        let handle = libc::dlopen(c_path.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
        if handle.is_null() {
            return Err(dlopen_error(filename));
        }
        let version_sym = CString::new("node_api_module_get_api_version_v1").unwrap();
        let version_ptr = libc::dlsym(handle, version_sym.as_ptr());
        let api_version = if version_ptr.is_null() {
            8
        } else {
            let f: unsafe extern "C" fn() -> i32 = std::mem::transmute(version_ptr);
            f()
        };
        let napi_sym = CString::new("napi_register_module_v1").unwrap();
        let ptr = libc::dlsym(handle, napi_sym.as_ptr());
        if !ptr.is_null() {
            return Ok(Registration::Modern(std::mem::transmute(ptr), api_version));
        }
        let legacy = PENDING_LEGACY_MODULE.with(|cell| cell.replace(std::ptr::null_mut()));
        if !legacy.is_null() {
            if let Some(f) = (*legacy).nm_register_func {
                LEGACY_BY_PATH.with(|m| m.borrow_mut().insert(filename.to_string(), f));
                return Ok(Registration::Legacy(f));
            }
        }
        if let Some(f) = LEGACY_BY_PATH.with(|m| m.borrow().get(filename).copied()) {
            return Ok(Registration::Legacy(f));
        }
        libc::dlclose(handle);
        Err(format!(
            "Native module '{}' does not export napi_register_module_v1 or call napi_module_register",
            filename
        ))
    }

    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};
        let c_path = CString::new(filename).map_err(|e| e.to_string())?;
        let handle = LoadLibraryA(c_path.as_ptr() as *const u8);
        if handle == 0 {
            return Err(dlopen_error(filename));
        }
        let proc = GetProcAddress(handle, b"napi_register_module_v1\0".as_ptr());
        let Some(proc) = proc else {
            return Err(format!(
                "Native module '{}' does not export napi_register_module_v1",
                filename
            ));
        };
        Ok(Registration::Modern(std::mem::transmute(proc), 8))
    }
}

fn throw_error_message(scope: &mut v8::PinScope, msg: &str) {
    let s = v8::String::new(scope, msg).unwrap();
    let err = v8::Exception::error(scope, s);
    scope.throw_exception(err);
}

/// Load an addon from `filename` and assign its exports to `module.exports`
/// (Node `process.dlopen` semantics: the addon receives the existing
/// `module.exports` object and may replace it by returning another value).
pub fn load_napi_addon(scope: &mut v8::PinScope, module: v8::Local<v8::Object>, filename: &str) {
    retain_napi_c_abi();

    let registration = match resolve_registration(filename) {
        Ok(r) => r,
        Err(msg) => {
            throw_error_message(scope, &msg);
            return;
        }
    };
    let (register, api_version) = match registration {
        Registration::Modern(f, v) => (f, v),
        Registration::Legacy(f) => (f, 8),
    };

    let exports_key = v8::String::new(scope, "exports").unwrap();
    let existing = module
        .get(scope, exports_key.into())
        .filter(|v| v.is_object());
    let exports_val: v8::Local<v8::Value> = match existing {
        Some(v) => v,
        None => v8::Object::new(scope).into(),
    };

    let env = new_env(filename, api_version);
    let prev_scope = set_current_scope(scope);
    let mark = handle_mark();
    let exports = box_value(scope, exports_val);

    let result = unsafe { register(env, exports) };
    let result_local = unbox_value(scope, result);

    let pending = unsafe { (*env).pending_exception.take() };
    release_handles_to(mark);
    restore_current_scope(prev_scope);

    if let Some(exc) = pending {
        let local = v8::Local::new(scope, exc);
        scope.throw_exception(local);
        return;
    }
    if let Some(result_local) = result_local {
        if !result_local.is_undefined() && !result_local.strict_equals(exports_val) {
            let _ = module.set(scope, exports_key.into(), result_local);
            return;
        }
    }
    let _ = module.set(scope, exports_key.into(), exports_val);
}
