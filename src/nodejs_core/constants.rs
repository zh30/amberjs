//! Node.js `constants` builtin (`require('constants')` / `require('node:constants')`).
//!
//! Deprecated in Node, but packages such as graceful-fs still load it. The
//! export is a flat bag of values Amber already publishes on `fs.constants` and
//! `os.constants`, plus host errno numbers from libc. Crypto, zlib, OpenSSL,
//! and uv-specific keys that those modules do not expose are omitted.

use anyhow::Result;
use rusty_v8 as v8;

const CONSTANTS_READY_KEY: &str = "__amberConstantsReady";

/// Install `globalThis.constants` after `fs` and `os` exist.
pub fn setup_constants_api(
    scope: &mut v8::ContextScope<v8::HandleScope>,
    context: &v8::Local<v8::Context>,
) -> Result<()> {
    let constants = v8::Object::new(scope);
    copy_fs_constants(scope, context, constants);
    copy_os_constants(scope, context, constants);
    set_errno_constants(scope, constants);

    let global = context.global(scope);
    let key = v8::String::new(scope, "constants").unwrap();
    global.set(scope, key.into(), constants.into());
    let ready = v8::String::new(scope, CONSTANTS_READY_KEY).unwrap();
    global.set(scope, ready.into(), v8::Boolean::new(scope, true).into());
    Ok(())
}

/// Idempotent install for `require('constants')` without paying cold-start cost on every process.
pub fn ensure_constants_api(
    scope: &mut v8::ContextScope<v8::HandleScope>,
    context: &v8::Local<v8::Context>,
) -> Result<()> {
    let global = context.global(scope);
    let ready = v8::String::new(scope, CONSTANTS_READY_KEY).unwrap();
    if global
        .get(scope, ready.into())
        .map(|v| v.is_true())
        .unwrap_or(false)
    {
        return Ok(());
    }
    setup_constants_api(scope, context)
}

fn copy_fs_constants(
    scope: &mut v8::PinScope,
    context: &v8::Local<v8::Context>,
    dest: v8::Local<v8::Object>,
) {
    let global = context.global(scope);
    let Some(fs_val) = get_named(scope, global, "fs") else {
        return;
    };
    let Ok(fs_obj) = v8::Local::<v8::Object>::try_from(fs_val) else {
        return;
    };
    let Some(fs_constants) = get_named(scope, fs_obj, "constants") else {
        return;
    };
    let Ok(src) = v8::Local::<v8::Object>::try_from(fs_constants) else {
        return;
    };
    copy_numeric_own_properties(scope, src, dest);
}

fn copy_os_constants(
    scope: &mut v8::PinScope,
    context: &v8::Local<v8::Context>,
    dest: v8::Local<v8::Object>,
) {
    let global = context.global(scope);
    let Some(os_val) = get_named(scope, global, "os") else {
        return;
    };
    let Ok(os_obj) = v8::Local::<v8::Object>::try_from(os_val) else {
        return;
    };
    let Some(os_constants) = get_named(scope, os_obj, "constants") else {
        return;
    };
    let Ok(src) = v8::Local::<v8::Object>::try_from(os_constants) else {
        return;
    };
    if let Some(reuse) = get_named(scope, src, "UV_UDP_REUSEADDR") {
        if reuse.is_number() {
            set_value(scope, dest, "UV_UDP_REUSEADDR", reuse);
        }
    }
    let Some(signals_val) = get_named(scope, src, "signals") else {
        return;
    };
    let Ok(signals) = v8::Local::<v8::Object>::try_from(signals_val) else {
        return;
    };
    copy_numeric_own_properties(scope, signals, dest);
}

fn copy_numeric_own_properties(
    scope: &mut v8::PinScope,
    src: v8::Local<v8::Object>,
    dest: v8::Local<v8::Object>,
) {
    let Some(names) = src.get_own_property_names(scope, Default::default()) else {
        return;
    };
    for i in 0..names.length() {
        let Some(key) = names.get_index(scope, i) else {
            continue;
        };
        let Some(value) = src.get(scope, key) else {
            continue;
        };
        if value.is_number() {
            dest.set(scope, key, value);
        }
    }
}

fn set_errno_constants(scope: &mut v8::PinScope, dest: v8::Local<v8::Object>) {
    for (name, value) in ERRNO_CONSTANTS {
        set_i32(scope, dest, name, *value);
    }
}

fn get_named<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<v8::Object>,
    name: &str,
) -> Option<v8::Local<'s, v8::Value>> {
    let key = v8::String::new(scope, name)?;
    obj.get(scope, key.into())
        .filter(|value| !value.is_undefined() && !value.is_null())
}

fn set_value(
    scope: &mut v8::PinScope,
    dest: v8::Local<v8::Object>,
    name: &str,
    value: v8::Local<v8::Value>,
) {
    let key = v8::String::new(scope, name).unwrap();
    dest.set(scope, key.into(), value);
}

fn set_i32(scope: &mut v8::PinScope, dest: v8::Local<v8::Object>, name: &str, value: i32) {
    let key = v8::String::new(scope, name).unwrap();
    let val = v8::Integer::new(scope, value);
    dest.set(scope, key.into(), val.into());
}

/// Host errno numbers. Values come from libc so they match the running OS.
const ERRNO_CONSTANTS: &[(&str, i32)] = &[
    ("EPERM", libc::EPERM),
    ("ENOENT", libc::ENOENT),
    ("ESRCH", libc::ESRCH),
    ("EINTR", libc::EINTR),
    ("EIO", libc::EIO),
    ("ENXIO", libc::ENXIO),
    ("E2BIG", libc::E2BIG),
    ("ENOEXEC", libc::ENOEXEC),
    ("EBADF", libc::EBADF),
    ("ECHILD", libc::ECHILD),
    ("EAGAIN", libc::EAGAIN),
    ("ENOMEM", libc::ENOMEM),
    ("EACCES", libc::EACCES),
    ("EFAULT", libc::EFAULT),
    ("EBUSY", libc::EBUSY),
    ("EEXIST", libc::EEXIST),
    ("EXDEV", libc::EXDEV),
    ("ENODEV", libc::ENODEV),
    ("ENOTDIR", libc::ENOTDIR),
    ("EISDIR", libc::EISDIR),
    ("EINVAL", libc::EINVAL),
    ("ENFILE", libc::ENFILE),
    ("EMFILE", libc::EMFILE),
    ("ENOTTY", libc::ENOTTY),
    ("EFBIG", libc::EFBIG),
    ("ENOSPC", libc::ENOSPC),
    ("ESPIPE", libc::ESPIPE),
    ("EROFS", libc::EROFS),
    ("EMLINK", libc::EMLINK),
    ("EPIPE", libc::EPIPE),
    ("EDOM", libc::EDOM),
    ("ERANGE", libc::ERANGE),
    ("EDEADLK", libc::EDEADLK),
    ("ENAMETOOLONG", libc::ENAMETOOLONG),
    ("ENOLCK", libc::ENOLCK),
    ("ENOSYS", libc::ENOSYS),
    ("ENOTEMPTY", libc::ENOTEMPTY),
    ("ELOOP", libc::ELOOP),
    #[cfg(unix)]
    ("ETXTBSY", libc::ETXTBSY),
    #[cfg(unix)]
    ("EWOULDBLOCK", libc::EWOULDBLOCK),
    #[cfg(unix)]
    ("ENOMSG", libc::ENOMSG),
    #[cfg(unix)]
    ("EIDRM", libc::EIDRM),
    #[cfg(unix)]
    ("EPROTO", libc::EPROTO),
    #[cfg(unix)]
    ("EBADMSG", libc::EBADMSG),
    #[cfg(unix)]
    ("EOVERFLOW", libc::EOVERFLOW),
    #[cfg(unix)]
    ("EILSEQ", libc::EILSEQ),
    #[cfg(unix)]
    ("ENOTSOCK", libc::ENOTSOCK),
    #[cfg(unix)]
    ("EDESTADDRREQ", libc::EDESTADDRREQ),
    #[cfg(unix)]
    ("EMSGSIZE", libc::EMSGSIZE),
    #[cfg(unix)]
    ("EPROTOTYPE", libc::EPROTOTYPE),
    #[cfg(unix)]
    ("ENOPROTOOPT", libc::ENOPROTOOPT),
    #[cfg(unix)]
    ("EPROTONOSUPPORT", libc::EPROTONOSUPPORT),
    #[cfg(unix)]
    ("EOPNOTSUPP", libc::EOPNOTSUPP),
    #[cfg(unix)]
    ("EAFNOSUPPORT", libc::EAFNOSUPPORT),
    #[cfg(unix)]
    ("EADDRINUSE", libc::EADDRINUSE),
    #[cfg(unix)]
    ("EADDRNOTAVAIL", libc::EADDRNOTAVAIL),
    #[cfg(unix)]
    ("ENETDOWN", libc::ENETDOWN),
    #[cfg(unix)]
    ("ENETUNREACH", libc::ENETUNREACH),
    #[cfg(unix)]
    ("ENETRESET", libc::ENETRESET),
    #[cfg(unix)]
    ("ECONNABORTED", libc::ECONNABORTED),
    #[cfg(unix)]
    ("ECONNRESET", libc::ECONNRESET),
    #[cfg(unix)]
    ("ENOBUFS", libc::ENOBUFS),
    #[cfg(unix)]
    ("EISCONN", libc::EISCONN),
    #[cfg(unix)]
    ("ENOTCONN", libc::ENOTCONN),
    #[cfg(unix)]
    ("ETIMEDOUT", libc::ETIMEDOUT),
    #[cfg(unix)]
    ("ECONNREFUSED", libc::ECONNREFUSED),
    #[cfg(unix)]
    ("EHOSTUNREACH", libc::EHOSTUNREACH),
    #[cfg(unix)]
    ("EALREADY", libc::EALREADY),
    #[cfg(unix)]
    ("EINPROGRESS", libc::EINPROGRESS),
    #[cfg(unix)]
    ("ESTALE", libc::ESTALE),
    #[cfg(unix)]
    ("EDQUOT", libc::EDQUOT),
    #[cfg(unix)]
    ("ECANCELED", libc::ECANCELED),
];
