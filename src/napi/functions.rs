//! Functions, callbacks, class construction, calls and script evaluation.

use super::*;
use rusty_v8 as v8;

pub(crate) struct CallbackPair {
    pub env: napi_env,
    pub cb: unsafe extern "C" fn(napi_env, napi_callback_info) -> napi_value,
    pub data: *mut c_void,
}

fn napi_function_trampoline(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let packed = v8::Local::<v8::External>::try_from(args.data())
        .ok()
        .map(|ext| ext.value() as usize)
        .unwrap_or(0);
    if packed == 0 {
        return;
    }
    let pair = unsafe { &*(packed as *const CallbackPair) };
    let env = pair.env;

    let prev_scope = set_current_scope(scope);
    let mark = handle_mark();

    let this = box_value(scope, args.this().into());
    let argc = args.length().max(0) as usize;
    let mut argv = Vec::with_capacity(argc);
    for i in 0..argc {
        argv.push(box_value(scope, args.get(i as i32)));
    }
    let new_target = if args.is_construct_call() {
        box_value(scope, args.new_target())
    } else {
        std::ptr::null_mut()
    };

    let mut info = NapiCallbackInfo {
        this,
        argv,
        data: pair.data,
        new_target,
    };
    let ret = unsafe { (pair.cb)(env, &mut info) };
    let ret_local = unbox_value(scope, ret);

    release_handles_to(mark);
    restore_current_scope(prev_scope);

    let pending = unsafe { (*env).pending_exception.take() };
    if let Some(exc) = pending {
        let local = v8::Local::new(scope, exc);
        scope.throw_exception(local);
    } else if let Some(local) = ret_local {
        rv.set(local);
    }
}

pub(crate) fn make_function<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    env: napi_env,
    name: Option<&str>,
    cb: unsafe extern "C" fn(napi_env, napi_callback_info) -> napi_value,
    data: *mut c_void,
) -> Option<v8::Local<'s, v8::Function>> {
    let pair = Box::into_raw(Box::new(CallbackPair { env, cb, data }));
    let external = v8::External::new(scope, pair as *mut c_void);
    let func = v8::Function::builder(napi_function_trampoline)
        .data(external.into())
        .build(scope)?;
    if let Some(name) = name {
        if let Some(s) = v8::String::new(scope, name) {
            func.set_name(s);
        }
    }
    super::refs::attach_pair_cleanup(scope, func.into(), pair);
    Some(func)
}

pub(crate) fn make_class<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    env: napi_env,
    name: &str,
    cb: unsafe extern "C" fn(napi_env, napi_callback_info) -> napi_value,
    data: *mut c_void,
) -> Option<v8::Local<'s, v8::Function>> {
    let pair = Box::into_raw(Box::new(CallbackPair { env, cb, data }));
    let external = v8::External::new(scope, pair as *mut c_void);
    let tmpl = v8::FunctionTemplate::builder(napi_function_trampoline)
        .data(external.into())
        .build(scope);
    let class_name = v8::String::new(scope, name)?;
    tmpl.set_class_name(class_name);
    let func = tmpl.get_function(scope)?;
    super::refs::attach_pair_cleanup(scope, func.into(), pair);
    Some(func)
}

napi_fns! { functions_exports;
    fn napi_create_function(
        env: napi_env,
        utf8name: *const c_char,
        length: usize,
        cb: napi_callback,
        data: *mut c_void,
        result: *mut napi_value,
    ) -> napi_status {
        api(env, |scope, env_ref| {
            check_arg!(result);
            let Some(cb_fn) = cb else { return NAPI_INVALID_ARG };
            let name = if utf8name.is_null() {
                None
            } else {
                Some(String::from_utf8_lossy(&utf8_from_ptr_len(utf8name, length)).into_owned())
            };
            let Some(func) = make_function(scope, env_ref as *mut NapiEnv, name.as_deref(), cb_fn, data) else {
                return NAPI_GENERIC_FAILURE;
            };
            write_result(scope, result, func.into())
        })
    }

    fn napi_get_cb_info(
        env: napi_env,
        cbinfo: napi_callback_info,
        argc: *mut usize,
        argv: *mut napi_value,
        this_arg: *mut napi_value,
        data: *mut *mut c_void,
    ) -> napi_status {
        api(env, |scope, _| {
            check_arg!(cbinfo);
            let info = &*cbinfo;
            if !argv.is_null() {
                check_arg!(argc);
                let want = *argc;
                let undef: napi_value = if want > info.argv.len() {
                    let u = v8::undefined(scope);
                    box_value(scope, u.into())
                } else {
                    std::ptr::null_mut()
                };
                for i in 0..want {
                    *argv.add(i) = if i < info.argv.len() { info.argv[i] } else { undef };
                }
            }
            if !argc.is_null() {
                *argc = info.argv.len();
            }
            if !this_arg.is_null() {
                *this_arg = info.this;
            }
            if !data.is_null() {
                *data = info.data;
            }
            NAPI_OK
        })
    }

    fn napi_get_new_target(
        env: napi_env,
        cbinfo: napi_callback_info,
        result: *mut napi_value,
    ) -> napi_status {
        api(env, |_, _| {
            check_arg!(cbinfo);
            check_arg!(result);
            *result = (*cbinfo).new_target;
            NAPI_OK
        })
    }

    fn napi_call_function(
        env: napi_env,
        recv: napi_value,
        func: napi_value,
        argc: usize,
        argv: *const napi_value,
        result: *mut napi_value,
    ) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(recv);
            if argc > 0 {
                check_arg!(argv);
            }
            let recv = get_val!(scope, recv);
            let f = get_val!(scope, func);
            let Ok(f) = v8::Local::<v8::Function>::try_from(f) else {
                return NAPI_INVALID_ARG;
            };
            let mut args = Vec::with_capacity(argc);
            for i in 0..argc {
                args.push(get_val!(scope, *argv.add(i)));
            }
            match f.call(scope, recv, &args) {
                Some(r) => {
                    if !result.is_null() {
                        write_result(scope, result, r)
                    } else {
                        NAPI_OK
                    }
                }
                None => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_new_instance(
        env: napi_env,
        constructor: napi_value,
        argc: usize,
        argv: *const napi_value,
        result: *mut napi_value,
    ) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            if argc > 0 {
                check_arg!(argv);
            }
            let c = get_val!(scope, constructor);
            let Ok(c) = v8::Local::<v8::Function>::try_from(c) else {
                return NAPI_INVALID_ARG;
            };
            let mut args = Vec::with_capacity(argc);
            for i in 0..argc {
                args.push(get_val!(scope, *argv.add(i)));
            }
            match c.new_instance(scope, &args) {
                Some(o) => write_result(scope, result, o.into()),
                None => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_run_script(env: napi_env, script: napi_value, result: *mut napi_value) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(result);
            let s = get_val!(scope, script);
            let Ok(src) = v8::Local::<v8::String>::try_from(s) else {
                return NAPI_STRING_EXPECTED;
            };
            let Some(compiled) = v8::Script::compile(scope, src, None) else {
                return NAPI_GENERIC_FAILURE;
            };
            match compiled.run(scope) {
                Some(v) => write_result(scope, result, v),
                None => NAPI_GENERIC_FAILURE,
            }
        })
    }

    fn napi_make_callback(
        env: napi_env,
        async_context: *mut c_void,
        recv: napi_value,
        func: napi_value,
        argc: usize,
        argv: *const napi_value,
        result: *mut napi_value,
    ) -> napi_status {
        let _ = async_context;
        napi_call_function(env, recv, func, argc, argv, result)
    }

    fn napi_async_init(
        env: napi_env,
        async_resource: napi_value,
        async_resource_name: napi_value,
        result: *mut *mut c_void,
    ) -> napi_status {
        let _ = (async_resource, async_resource_name);
        api(env, |_, _| {
            check_arg!(result);
            *result = Box::into_raw(Box::new(0u8)) as *mut c_void;
            NAPI_OK
        })
    }

    fn napi_async_destroy(env: napi_env, async_context: *mut c_void) -> napi_status {
        api(env, |_, _| {
            check_arg!(async_context);
            drop(Box::from_raw(async_context as *mut u8));
            NAPI_OK
        })
    }

    fn napi_open_callback_scope(
        env: napi_env,
        resource_object: napi_value,
        context: *mut c_void,
        result: *mut *mut c_void,
    ) -> napi_status {
        let _ = (resource_object, context);
        api(env, |_, _| {
            check_arg!(result);
            *result = Box::into_raw(Box::new(0u8)) as *mut c_void;
            NAPI_OK
        })
    }

    fn napi_close_callback_scope(env: napi_env, scope_ptr: *mut c_void) -> napi_status {
        api(env, |_, _| {
            check_arg!(scope_ptr);
            drop(Box::from_raw(scope_ptr as *mut u8));
            NAPI_OK
        })
    }
}
