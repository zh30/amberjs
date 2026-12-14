//! Handle scopes, references, finalizers, instance data and version queries.

use super::functions::CallbackPair;
use super::*;
use rusty_v8 as v8;
use std::collections::HashMap;

pub struct NapiRef {
    #[allow(dead_code)]
    env: napi_env,
    strong: Option<v8::Global<v8::Value>>,
    weak: Option<v8::Weak<v8::Value>>,
    count: u32,
    object_like: bool,
}

thread_local! {
    static WEAKS: RefCell<HashMap<u64, v8::Weak<v8::Value>>> = RefCell::new(HashMap::new());
    static NEXT_WEAK_ID: Cell<u64> = const { Cell::new(1) };
    static CLEANUP_HOOKS: RefCell<Vec<(unsafe extern "C" fn(*mut c_void), *mut c_void)>> =
        const { RefCell::new(Vec::new()) };
}

#[repr(C)]
pub struct NapiNodeVersion {
    major: u32,
    minor: u32,
    patch: u32,
    release: *const c_char,
}
unsafe impl Sync for NapiNodeVersion {}

static NODE_VERSION: NapiNodeVersion = NapiNodeVersion {
    major: 20,
    minor: 11,
    patch: 0,
    release: b"node\0".as_ptr() as *const c_char,
};

pub(crate) type FreeFn = (unsafe fn(*mut c_void), *mut c_void);

unsafe fn free_callback_pair(ptr: *mut c_void) {
    drop(Box::from_raw(ptr as *mut CallbackPair));
}

/// Register a GC finalizer for `target`. The finalizer is queued, not run, from
/// the collector and executed on the JS thread by `pump_pending_napi_jobs`.
pub(crate) fn attach_weak_finalizer(
    scope: &mut v8::PinScope,
    target: v8::Local<v8::Value>,
    env: napi_env,
    cb: napi_finalize,
    data: *mut c_void,
    hint: *mut c_void,
    free: Option<FreeFn>,
) -> u64 {
    let id = NEXT_WEAK_ID.with(|c| {
        let v = c.get();
        c.set(v + 1);
        v
    });
    let fin = Box::new(move |_isolate: &mut v8::Isolate| {
        queue_finalizer(PendingFinalizer {
            env,
            cb,
            data,
            hint,
            weak_id: Some(id),
            free,
        });
    });
    let weak = v8::Weak::with_finalizer(scope, target, fin);
    WEAKS.with(|w| w.borrow_mut().insert(id, weak));
    id
}

pub(crate) fn attach_pair_cleanup(
    scope: &mut v8::PinScope,
    func: v8::Local<v8::Value>,
    pair: *mut CallbackPair,
) {
    attach_weak_finalizer(
        scope,
        func,
        std::ptr::null_mut(),
        None,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        Some((free_callback_pair, pair as *mut c_void)),
    );
}

pub(crate) fn cancel_weak(_scope: &mut v8::PinScope, id: u64) {
    WEAKS.with(|w| {
        w.borrow_mut().remove(&id);
    });
}

fn finish_finalizer_item(f: &PendingFinalizer) {
    if let Some(id) = f.weak_id {
        WEAKS.with(|w| {
            w.borrow_mut().remove(&id);
        });
    }
}

/// Run queued finalizers on the JS thread. Returns how many callbacks ran.
pub(crate) fn run_pending_finalizers(scope: &mut v8::PinScope) -> usize {
    let batch: Vec<PendingFinalizer> = match FINALIZER_QUEUE.lock() {
        Ok(mut q) => q.drain(..).collect(),
        Err(_) => return 0,
    };
    let n = batch.len();
    for f in batch {
        finish_finalizer_item(&f);
        if let Some(cb) = f.cb {
            if !f.env.is_null() {
                let prev = set_current_scope(scope);
                let mark = handle_mark();
                unsafe { cb(f.env, f.data, f.hint) };
                release_handles_to(mark);
                restore_current_scope(prev);
                let pending = unsafe { (*f.env).pending_exception.take() };
                if let Some(exc) = pending {
                    let local = v8::Local::new(scope, exc);
                    super::errors::report_uncaught(scope, local);
                }
            }
        }
        if let Some((free, ptr)) = f.free {
            unsafe { free(ptr) };
        }
    }
    n
}

pub(crate) unsafe fn create_ref(
    scope: &mut v8::PinScope,
    env: napi_env,
    value: v8::Local<v8::Value>,
    initial: u32,
    result: *mut *mut NapiRef,
) -> napi_status {
    let object_like = value.is_object() || value.is_function() || value.is_symbol();
    if !object_like && initial == 0 {
        return NAPI_INVALID_ARG;
    }
    let mut r = NapiRef {
        env,
        strong: None,
        weak: None,
        count: initial,
        object_like,
    };
    if initial > 0 {
        r.strong = Some(v8::Global::new(scope, value));
    } else {
        r.weak = Some(v8::Weak::new(scope, value));
    }
    *result = Box::into_raw(Box::new(r));
    NAPI_OK
}

napi_fns! { refs_exports;
    fn napi_open_handle_scope(env: napi_env, result: *mut *mut HandleScopeRec) -> napi_status {
        api(env, |_, _| {
            check_arg!(result);
            let rec = Box::into_raw(Box::new(HandleScopeRec {
                mark: handle_mark(),
                escape_slot: std::ptr::null_mut(),
                escaped: false,
                escapable: false,
            }));
            SCOPE_STACK.with(|s| s.borrow_mut().push(rec));
            *result = rec;
            NAPI_OK
        })
    }

    fn napi_close_handle_scope(env: napi_env, scope_rec: *mut HandleScopeRec) -> napi_status {
        api(env, |_, _| close_scope(scope_rec, false))
    }

    fn napi_open_escapable_handle_scope(env: napi_env, result: *mut *mut HandleScopeRec) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let undef = v8::undefined(scope);
            let slot = box_value(scope, undef.into());
            let rec = Box::into_raw(Box::new(HandleScopeRec {
                mark: handle_mark(),
                escape_slot: slot,
                escaped: false,
                escapable: true,
            }));
            SCOPE_STACK.with(|s| s.borrow_mut().push(rec));
            *result = rec;
            NAPI_OK
        })
    }

    fn napi_close_escapable_handle_scope(env: napi_env, scope_rec: *mut HandleScopeRec) -> napi_status {
        api(env, |_, _| close_scope(scope_rec, true))
    }

    fn napi_escape_handle(
        env: napi_env,
        scope_rec: *mut HandleScopeRec,
        escapee: napi_value,
        result: *mut napi_value,
    ) -> napi_status {
        api(env, |scope, _| {
            check_arg!(scope_rec);
            check_arg!(result);
            let rec = &mut *scope_rec;
            if !rec.escapable {
                return NAPI_INVALID_ARG;
            }
            if rec.escaped {
                return NAPI_ESCAPE_CALLED_TWICE;
            }
            let local = get_val!(scope, escapee);
            *rec.escape_slot = v8::Global::new(scope, local);
            rec.escaped = true;
            *result = rec.escape_slot;
            NAPI_OK
        })
    }

    fn napi_create_reference(
        env: napi_env,
        value: napi_value,
        initial_refcount: u32,
        result: *mut *mut NapiRef,
    ) -> napi_status {
        api(env, |scope, _| {
            check_arg!(result);
            let local = get_val!(scope, value);
            create_ref(scope, env, local, initial_refcount, result)
        })
    }

    fn napi_delete_reference(env: napi_env, reference: *mut NapiRef) -> napi_status {
        api(env, |_, _| {
            check_arg!(reference);
            drop(Box::from_raw(reference));
            NAPI_OK
        })
    }

    fn napi_reference_ref(env: napi_env, reference: *mut NapiRef, result: *mut u32) -> napi_status {
        api(env, |scope, _| {
            check_arg!(reference);
            let r = &mut *reference;
            if r.count == 0 {
                let revived = r.weak.as_ref().and_then(|w| w.to_global(scope));
                match revived {
                    Some(g) => {
                        r.strong = Some(g);
                        r.weak = None;
                    }
                    None => {
                        if !result.is_null() {
                            *result = 0;
                        }
                        return NAPI_OK;
                    }
                }
            }
            r.count += 1;
            if !result.is_null() {
                *result = r.count;
            }
            NAPI_OK
        })
    }

    fn napi_reference_unref(env: napi_env, reference: *mut NapiRef, result: *mut u32) -> napi_status {
        api(env, |scope, _| {
            check_arg!(reference);
            let r = &mut *reference;
            if r.count == 0 {
                return NAPI_GENERIC_FAILURE;
            }
            r.count -= 1;
            if r.count == 0 && r.object_like {
                if let Some(g) = r.strong.take() {
                    let local = v8::Local::new(scope, &g);
                    r.weak = Some(v8::Weak::new(scope, local));
                }
            }
            if !result.is_null() {
                *result = r.count;
            }
            NAPI_OK
        })
    }

    fn napi_get_reference_value(env: napi_env, reference: *mut NapiRef, result: *mut napi_value) -> napi_status {
        api(env, |scope, _| {
            check_arg!(reference);
            check_arg!(result);
            let r = &*reference;
            let local = if let Some(g) = &r.strong {
                Some(v8::Local::new(scope, g))
            } else {
                r.weak.as_ref().and_then(|w| w.to_local(scope))
            };
            match local {
                Some(l) => write_result(scope, result, l),
                None => {
                    *result = std::ptr::null_mut();
                    NAPI_OK
                }
            }
        })
    }

    fn napi_add_finalizer(
        env: napi_env,
        js_object: napi_value,
        finalize_data: *mut c_void,
        finalize_cb: napi_finalize,
        finalize_hint: *mut c_void,
        result: *mut *mut NapiRef,
    ) -> napi_status {
        api(env, |scope, _| {
            if finalize_cb.is_none() {
                return NAPI_INVALID_ARG;
            }
            let local = get_val!(scope, js_object);
            if !local.is_object() && !local.is_function() {
                return NAPI_INVALID_ARG;
            }
            attach_weak_finalizer(scope, local, env, finalize_cb, finalize_data, finalize_hint, None);
            if !result.is_null() {
                return create_ref(scope, env, local, 0, result);
            }
            NAPI_OK
        })
    }

    fn node_api_post_finalizer(
        env: napi_env,
        finalize_cb: napi_finalize,
        finalize_data: *mut c_void,
        finalize_hint: *mut c_void,
    ) -> napi_status {
        api(env, |_, _| {
            if finalize_cb.is_none() {
                return NAPI_INVALID_ARG;
            }
            queue_finalizer(PendingFinalizer {
                env,
                cb: finalize_cb,
                data: finalize_data,
                hint: finalize_hint,
                weak_id: None,
                free: None,
            });
            NAPI_OK
        })
    }

    fn napi_set_instance_data(
        env: napi_env,
        data: *mut c_void,
        finalize_cb: napi_finalize,
        finalize_hint: *mut c_void,
    ) -> napi_status {
        api(env, |_, env_ref| {
            env_ref.instance_data = InstanceData {
                data,
                finalize: finalize_cb,
                hint: finalize_hint,
            };
            NAPI_OK
        })
    }

    fn napi_get_instance_data(env: napi_env, data: *mut *mut c_void) -> napi_status {
        api(env, |_, env_ref| {
            check_arg!(data);
            *data = env_ref.instance_data.data;
            NAPI_OK
        })
    }

    fn napi_adjust_external_memory(env: napi_env, change: i64, adjusted: *mut i64) -> napi_status {
        api(env, |scope, _| {
            check_arg!(adjusted);
            *adjusted = scope.adjust_amount_of_external_allocated_memory(change);
            NAPI_OK
        })
    }

    fn napi_get_version(env: napi_env, result: *mut u32) -> napi_status {
        api(env, |_, _| {
            check_arg!(result);
            *result = 8;
            NAPI_OK
        })
    }

    fn napi_get_node_version(env: napi_env, result: *mut *const NapiNodeVersion) -> napi_status {
        api(env, |_, _| {
            check_arg!(result);
            *result = &NODE_VERSION;
            NAPI_OK
        })
    }

    fn node_api_get_module_file_name(env: napi_env, result: *mut *const c_char) -> napi_status {
        api(env, |_, env_ref| {
            check_arg!(result);
            *result = env_ref.filename_url.as_ptr();
            NAPI_OK
        })
    }

    fn napi_add_env_cleanup_hook(
        env: napi_env,
        fun: Option<unsafe extern "C" fn(*mut c_void)>,
        arg: *mut c_void,
    ) -> napi_status {
        api(env, |_, _| {
            let Some(f) = fun else { return NAPI_INVALID_ARG };
            CLEANUP_HOOKS.with(|h| h.borrow_mut().push((f, arg)));
            NAPI_OK
        })
    }

    fn napi_remove_env_cleanup_hook(
        env: napi_env,
        fun: Option<unsafe extern "C" fn(*mut c_void)>,
        arg: *mut c_void,
    ) -> napi_status {
        api(env, |_, _| {
            let Some(f) = fun else { return NAPI_INVALID_ARG };
            CLEANUP_HOOKS.with(|h| {
                let mut h = h.borrow_mut();
                if let Some(pos) = h
                    .iter()
                    .rposition(|(hf, ha)| *hf as usize == f as usize && *ha == arg)
                {
                    h.remove(pos);
                }
            });
            NAPI_OK
        })
    }

    fn napi_get_uv_event_loop(env: napi_env, uv_loop: *mut *mut c_void) -> napi_status {
        api(env, |_, _| {
            if !uv_loop.is_null() {
                *uv_loop = std::ptr::null_mut();
            }
            NAPI_GENERIC_FAILURE
        })
    }

    fn napi_add_async_cleanup_hook(
        env: napi_env,
        hook: *mut c_void,
        arg: *mut c_void,
        remove_handle: *mut *mut c_void,
    ) -> napi_status {
        let _ = (hook, arg, remove_handle);
        api(env, |_, _| NAPI_GENERIC_FAILURE)
    }

    fn napi_remove_async_cleanup_hook(remove_handle: *mut c_void) -> napi_status {
        let _ = remove_handle;
        NAPI_GENERIC_FAILURE
    }
}

fn close_scope(scope_rec: *mut HandleScopeRec, escapable: bool) -> napi_status {
    if scope_rec.is_null() {
        return NAPI_INVALID_ARG;
    }
    let ok = SCOPE_STACK.with(|s| {
        let mut s = s.borrow_mut();
        if s.last().copied() == Some(scope_rec) {
            s.pop();
            true
        } else {
            false
        }
    });
    if !ok {
        return NAPI_HANDLE_SCOPE_MISMATCH;
    }
    let rec = unsafe { Box::from_raw(scope_rec) };
    if rec.escapable != escapable {
        return NAPI_INVALID_ARG;
    }
    release_handles_to(rec.mark);
    NAPI_OK
}

/// Run the registered `napi_add_env_cleanup_hook` callbacks (LIFO).
pub fn run_env_cleanup_hooks() {
    let hooks: Vec<_> = CLEANUP_HOOKS.with(|h| std::mem::take(&mut *h.borrow_mut()));
    for (f, arg) in hooks.into_iter().rev() {
        unsafe { f(arg) };
    }
}
