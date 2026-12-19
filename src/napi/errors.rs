//! Errors, exceptions and `napi_get_last_error_info`.

use super::*;
use rusty_v8 as v8;

#[derive(Clone, Copy)]
pub(crate) enum ErrorKind {
    Error,
    Type,
    Range,
    Syntax,
}

const ERROR_MESSAGES: [&[u8]; 22] = [
    b"\0",
    b"Invalid argument\0",
    b"An object was expected\0",
    b"A string was expected\0",
    b"A string or symbol was expected\0",
    b"A function was expected\0",
    b"A number was expected\0",
    b"A boolean was expected\0",
    b"An array was expected\0",
    b"Unknown failure\0",
    b"An exception is pending\0",
    b"The async work item was cancelled\0",
    b"napi_escape_handle already called on scope\0",
    b"Invalid handle scope usage\0",
    b"Invalid callback scope usage\0",
    b"Thread-safe function queue is full\0",
    b"Thread-safe function handle is closing\0",
    b"A bigint was expected\0",
    b"A date was expected\0",
    b"An arraybuffer was expected\0",
    b"A detachable arraybuffer was expected\0",
    b"Main thread would deadlock\0",
];

pub(crate) fn make_error<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    kind: ErrorKind,
    code: Option<v8::Local<'s, v8::Value>>,
    msg: v8::Local<'s, v8::String>,
) -> v8::Local<'s, v8::Value> {
    let err = match kind {
        ErrorKind::Error => v8::Exception::error(scope, msg),
        ErrorKind::Type => v8::Exception::type_error(scope, msg),
        ErrorKind::Range => v8::Exception::range_error(scope, msg),
        ErrorKind::Syntax => v8::Exception::syntax_error(scope, msg),
    };
    if let (Some(code), Ok(obj)) = (code, v8::Local::<v8::Object>::try_from(err)) {
        let key = v8::String::new(scope, "code").unwrap();
        obj.set(scope, key.into(), code);
    }
    err
}

/// Throw (set as pending) a new error and return `status`.
pub(crate) fn throw_with_code(
    scope: &mut v8::PinScope,
    env: &mut NapiEnv,
    kind: ErrorKind,
    code: Option<&str>,
    msg: &str,
    status: napi_status,
) -> napi_status {
    let Some(m) = v8::String::new(scope, msg) else {
        return NAPI_GENERIC_FAILURE;
    };
    let code_val = code.and_then(|c| v8::String::new(scope, c)).map(Into::into);
    let err = make_error(scope, kind, code_val, m);
    env.pending_exception = Some(v8::Global::new(scope, err));
    status
}

unsafe fn throw_c(
    env: napi_env,
    code: *const c_char,
    msg: *const c_char,
    kind: ErrorKind,
) -> napi_status {
    api_js(env, |scope, env_ref| {
        let code_s = if code.is_null() {
            None
        } else {
            Some(cstr_to_string(code))
        };
        let msg_s = cstr_to_string(msg);
        throw_with_code(scope, env_ref, kind, code_s.as_deref(), &msg_s, NAPI_OK)
    })
}

unsafe fn create_error(
    env: napi_env,
    code: napi_value,
    msg: napi_value,
    result: *mut napi_value,
    kind: ErrorKind,
) -> napi_status {
    api(env, |scope, _| {
        check_arg!(msg);
        check_arg!(result);
        let m = get_val!(scope, msg);
        let Ok(m) = v8::Local::<v8::String>::try_from(m) else {
            return NAPI_STRING_EXPECTED;
        };
        let code_val = if code.is_null() {
            None
        } else {
            let c = get_val!(scope, code);
            if !c.is_string() {
                return NAPI_STRING_EXPECTED;
            }
            Some(c)
        };
        let err = make_error(scope, kind, code_val, m);
        write_result(scope, result, err)
    })
}

/// Report an exception that has no JS caller to propagate to (async complete
/// callbacks, finalizers, `napi_fatal_exception`). Like Node, an uncaught
/// exception terminates the process with exit code 1; registered
/// `uncaughtException` handlers are notified first.
pub(crate) fn report_uncaught(scope: &mut v8::PinScope, exc: v8::Local<v8::Value>) -> ! {
    let text = exc
        .to_object(scope)
        .and_then(|o| {
            let key = v8::String::new(scope, "stack")?;
            o.get(scope, key.into())
        })
        .filter(|v| v.is_string())
        .or(Some(exc))
        .and_then(|v| v.to_detail_string(scope))
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_else(|| "<exception>".to_string());
    eprintln!("Uncaught exception from native addon: {}", text);
    crate::nodejs_core::process::emit_uncaught_exception(scope, &exc);
    std::process::exit(1)
}

napi_fns! { errors_exports;
    fn napi_get_last_error_info(env: napi_env, result: *mut *const NapiExtendedErrorInfo) -> napi_status {
        if env.is_null() || result.is_null() {
            return NAPI_INVALID_ARG;
        }
        let env_ref = &mut *env;
        let code = env_ref.last_error.error_code;
        let msg: &[u8] = if code >= 0 && (code as usize) < ERROR_MESSAGES.len() {
            ERROR_MESSAGES[code as usize]
        } else {
            b"\0"
        };
        env_ref.last_error.error_message = if code == NAPI_OK {
            std::ptr::null()
        } else {
            msg.as_ptr() as *const c_char
        };
        *result = &env_ref.last_error;
        NAPI_OK
    }

    fn napi_throw(env: napi_env, error: napi_value) -> napi_status {
        api_js(env, |scope, env_ref| {
            let e = get_val!(scope, error);
            env_ref.pending_exception = Some(v8::Global::new(scope, e));
            NAPI_OK
        })
    }

    fn napi_throw_error(env: napi_env, code: *const c_char, msg: *const c_char) -> napi_status {
        throw_c(env, code, msg, ErrorKind::Error)
    }

    fn napi_throw_type_error(env: napi_env, code: *const c_char, msg: *const c_char) -> napi_status {
        throw_c(env, code, msg, ErrorKind::Type)
    }

    fn napi_throw_range_error(env: napi_env, code: *const c_char, msg: *const c_char) -> napi_status {
        throw_c(env, code, msg, ErrorKind::Range)
    }

    fn node_api_throw_syntax_error(env: napi_env, code: *const c_char, msg: *const c_char) -> napi_status {
        throw_c(env, code, msg, ErrorKind::Syntax)
    }

    fn napi_create_error(env: napi_env, code: napi_value, msg: napi_value, result: *mut napi_value) -> napi_status {
        create_error(env, code, msg, result, ErrorKind::Error)
    }

    fn napi_create_type_error(env: napi_env, code: napi_value, msg: napi_value, result: *mut napi_value) -> napi_status {
        create_error(env, code, msg, result, ErrorKind::Type)
    }

    fn napi_create_range_error(env: napi_env, code: napi_value, msg: napi_value, result: *mut napi_value) -> napi_status {
        create_error(env, code, msg, result, ErrorKind::Range)
    }

    fn node_api_create_syntax_error(env: napi_env, code: napi_value, msg: napi_value, result: *mut napi_value) -> napi_status {
        create_error(env, code, msg, result, ErrorKind::Syntax)
    }

    fn napi_is_error(env: napi_env, value: napi_value, result: *mut bool) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let local = get_val!(scope, value);
            *result = local.is_native_error();
            NAPI_OK
        })
    }

    fn napi_is_exception_pending(env: napi_env, result: *mut bool) -> napi_status {
        api(env, |_, env_ref| {
            check_arg!(result);
            *result = env_ref.pending_exception.is_some();
            NAPI_OK
        })
    }

    fn napi_get_and_clear_last_exception(env: napi_env, result: *mut napi_value) -> napi_status {
        api(env, |scope, env_ref| {
            check_arg!(result);
            match env_ref.pending_exception.take() {
                Some(g) => {
                    let local = v8::Local::new(scope, g);
                    write_result(scope, result, local)
                }
                None => {
                    let u = v8::undefined(scope);
                    write_result(scope, result, u.into())
                }
            }
        })
    }

    fn napi_fatal_exception(env: napi_env, err: napi_value) -> napi_status {
        api(env, |scope, _| {
            let e = get_val!(scope, err);
            report_uncaught(scope, e)
        })
    }

    fn napi_fatal_error(
        location: *const c_char,
        location_len: usize,
        message: *const c_char,
        message_len: usize,
    ) -> ! {
        let loc = String::from_utf8_lossy(&utf8_from_ptr_len(location, location_len)).into_owned();
        let msg = String::from_utf8_lossy(&utf8_from_ptr_len(message, message_len)).into_owned();
        if loc.is_empty() {
            eprintln!("FATAL ERROR: {}", msg);
        } else {
            eprintln!("FATAL ERROR: {} {}", loc, msg);
        }
        std::process::abort()
    }
}
