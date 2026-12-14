//! Promises, async work, thread-safe functions and event-loop integration.
//!
//! Work runs on a small native thread pool (4 threads, like libuv's default).
//! Completion callbacks, thread-safe function callbacks and finalizers are
//! delivered on the JS thread by `pump_pending_napi_jobs`, which the runtime's
//! event loop calls through the child-process pump hook.

use super::errors::report_uncaught;
use super::*;
use rusty_v8 as v8;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Condvar, OnceLock};

pub type napi_async_execute_callback = Option<unsafe extern "C" fn(napi_env, *mut c_void)>;
pub type napi_async_complete_callback =
    Option<unsafe extern "C" fn(napi_env, napi_status, *mut c_void)>;
pub type napi_threadsafe_function_call_js =
    Option<unsafe extern "C" fn(napi_env, napi_value, *mut c_void, *mut c_void)>;

const WORK_IDLE: u8 = 0;
const WORK_QUEUED: u8 = 1;
const WORK_RUNNING: u8 = 2;
const WORK_CANCELLED: u8 = 3;
const POOL_SIZE: usize = 4;

pub struct AsyncWork {
    env: napi_env,
    execute: napi_async_execute_callback,
    complete: napi_async_complete_callback,
    data: *mut c_void,
    state: AtomicU8,
}

struct Pool {
    queue: Mutex<VecDeque<usize>>,
    cv: Condvar,
    workers: AtomicUsize,
    idle: AtomicUsize,
}

static POOL: OnceLock<Pool> = OnceLock::new();
static COMPLETED: Mutex<VecDeque<(usize, napi_status)>> = Mutex::new(VecDeque::new());
static WORK_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

fn pool() -> &'static Pool {
    POOL.get_or_init(|| Pool {
        queue: Mutex::new(VecDeque::new()),
        cv: Condvar::new(),
        workers: AtomicUsize::new(0),
        idle: AtomicUsize::new(0),
    })
}

fn worker_loop() {
    let p = pool();
    loop {
        let item = {
            let mut q = p.queue.lock().unwrap();
            p.idle.fetch_add(1, Ordering::SeqCst);
            loop {
                if let Some(i) = q.pop_front() {
                    p.idle.fetch_sub(1, Ordering::SeqCst);
                    break i;
                }
                q = p.cv.wait(q).unwrap();
            }
        };
        let work = unsafe { &*(item as *const AsyncWork) };
        if work
            .state
            .compare_exchange(
                WORK_QUEUED,
                WORK_RUNNING,
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_err()
        {
            // Cancelled before it started; the canceller already queued completion.
            continue;
        }
        if let Some(exec) = work.execute {
            unsafe { exec(work.env, work.data) };
        }
        work.state.store(WORK_IDLE, Ordering::SeqCst);
        if let Ok(mut c) = COMPLETED.lock() {
            c.push_back((item, NAPI_OK));
        }
    }
}

/// Run native code that calls back into napi on the JS thread, with a fresh
/// handle frame, and report any exception it leaves pending.
pub(crate) fn run_native<F: FnOnce(&mut v8::PinScope)>(
    scope: &mut v8::PinScope,
    env: napi_env,
    f: F,
) {
    let prev = set_current_scope(scope);
    let mark = handle_mark();
    f(scope);
    release_handles_to(mark);
    restore_current_scope(prev);
    if env.is_null() {
        return;
    }
    let pending = unsafe { (*env).pending_exception.take() };
    if let Some(exc) = pending {
        let local = v8::Local::new(scope, exc);
        report_uncaught(scope, local);
    }
}

pub struct Tsfn {
    env: napi_env,
    func: Option<v8::Global<v8::Function>>,
    call_js: napi_threadsafe_function_call_js,
    context: *mut c_void,
    fin_cb: napi_finalize,
    fin_data: *mut c_void,
    max_queue: usize,
    state: Mutex<TsfnState>,
    cv: Condvar,
    refed: AtomicBool,
}

struct TsfnState {
    queue: VecDeque<usize>,
    threads: usize,
    closing: bool,
    aborted: bool,
}

thread_local! {
    static TSFNS: RefCell<Vec<*mut Tsfn>> = const { RefCell::new(Vec::new()) };
}

fn pump_tsfn(scope: &mut v8::PinScope, ptr: *mut Tsfn) -> usize {
    let t = unsafe { &*ptr };
    let mut ran = 0;
    for _ in 0..1024 {
        let item = {
            let mut st = t.state.lock().unwrap();
            if st.aborted {
                None
            } else {
                let i = st.queue.pop_front();
                if i.is_some() {
                    t.cv.notify_all();
                }
                i
            }
        };
        let Some(data) = item else { break };
        ran += 1;
        let data = data as *mut c_void;
        run_native(scope, t.env, |scope| unsafe {
            let func_local = t.func.as_ref().map(|g| v8::Local::new(scope, g));
            match t.call_js {
                Some(cb) => {
                    let js = match func_local {
                        Some(f) => box_value(scope, f.into()),
                        None => std::ptr::null_mut(),
                    };
                    cb(t.env, js, t.context, data);
                }
                None => {
                    if let Some(f) = func_local {
                        let recv = v8::undefined(scope);
                        v8::tc_scope!(let tc, scope);
                        f.call(tc, recv.into(), &[]);
                        if tc.has_caught() {
                            if let Some(exc) = tc.exception() {
                                (*t.env).pending_exception = Some(v8::Global::new(tc, exc));
                            }
                        }
                    }
                }
            }
        });
    }

    let finalize = {
        let mut st = t.state.lock().unwrap();
        let ready = st.closing && (st.aborted || st.queue.is_empty());
        if ready {
            let leftovers: Vec<usize> = st.queue.drain(..).collect();
            t.cv.notify_all();
            Some(leftovers)
        } else {
            None
        }
    };
    if let Some(leftovers) = finalize {
        if let Some(cb) = t.call_js {
            for data in leftovers {
                unsafe {
                    cb(
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        t.context,
                        data as *mut c_void,
                    )
                };
            }
        }
        TSFNS.with(|v| v.borrow_mut().retain(|p| *p != ptr));
        if let Some(fin) = t.fin_cb {
            run_native(scope, t.env, |_| unsafe {
                fin(t.env, t.fin_data, t.context)
            });
        }
        unsafe { drop(Box::from_raw(ptr)) };
        ran += 1;
    }
    ran
}

/// Deliver finalizers, async-work completions and thread-safe function calls
/// to JS (V8 thread only). Returns the number of native callbacks run.
pub fn pump_pending_napi_jobs(scope: &mut v8::PinScope) -> usize {
    let mut n = refs::run_pending_finalizers(scope);

    let completed: Vec<(usize, napi_status)> = match COMPLETED.lock() {
        Ok(mut c) => c.drain(..).collect(),
        Err(_) => Vec::new(),
    };
    for (item, status) in completed {
        WORK_IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
        let (env, cb, data) = unsafe {
            let w = &*(item as *const AsyncWork);
            (w.env, w.complete, w.data)
        };
        if status == NAPI_CANCELLED {
            unsafe {
                (*(item as *const AsyncWork))
                    .state
                    .store(WORK_IDLE, Ordering::SeqCst)
            };
        }
        n += 1;
        if let Some(cb) = cb {
            run_native(scope, env, |_| unsafe { cb(env, status, data) });
        }
    }

    let tsfns: Vec<*mut Tsfn> = TSFNS.with(|v| v.borrow().clone());
    for t in tsfns {
        n += pump_tsfn(scope, t);
    }
    n
}

/// True while queued/running async work, completions, live ref'd thread-safe
/// functions or queued finalizers still need the event loop.
pub fn has_pending_napi_work() -> bool {
    if WORK_IN_FLIGHT.load(Ordering::SeqCst) > 0 {
        return true;
    }
    if FINALIZER_QUEUE
        .lock()
        .map(|q| !q.is_empty())
        .unwrap_or(false)
    {
        return true;
    }
    TSFNS.with(|v| {
        v.borrow().iter().any(|p| {
            let t = unsafe { &**p };
            t.refed.load(Ordering::SeqCst)
        })
    })
}

napi_fns! { async_exports;
    fn napi_create_promise(env: napi_env, deferred: *mut *mut v8::Global<v8::PromiseResolver>, promise: *mut napi_value) -> napi_status {
        api_js(env, |scope, _| {
            check_arg!(deferred);
            check_arg!(promise);
            let Some(resolver) = v8::PromiseResolver::new(scope) else {
                return NAPI_GENERIC_FAILURE;
            };
            *deferred = Box::into_raw(Box::new(v8::Global::new(scope, resolver)));
            let p = resolver.get_promise(scope);
            write_result(scope, promise, p.into())
        })
    }

    fn napi_resolve_deferred(env: napi_env, deferred: *mut v8::Global<v8::PromiseResolver>, resolution: napi_value) -> napi_status {
        conclude_deferred(env, deferred, resolution, true)
    }

    fn napi_reject_deferred(env: napi_env, deferred: *mut v8::Global<v8::PromiseResolver>, rejection: napi_value) -> napi_status {
        conclude_deferred(env, deferred, rejection, false)
    }

    fn napi_is_promise(env: napi_env, value: napi_value, is_promise: *mut bool) -> napi_status {
        api(env, |scope, _| {
            check_arg!(is_promise);
            let v = get_val!(scope, value);
            *is_promise = v.is_promise();
            NAPI_OK
        })
    }

    fn napi_create_async_work(
        env: napi_env,
        async_resource: napi_value,
        async_resource_name: napi_value,
        execute: napi_async_execute_callback,
        complete: napi_async_complete_callback,
        data: *mut c_void,
        result: *mut *mut AsyncWork,
    ) -> napi_status {
        let _ = async_resource;
        api(env, |scope, _| {
            if execute.is_none() {
                return NAPI_INVALID_ARG;
            }
            check_arg!(result);
            let name = get_val!(scope, async_resource_name);
            if !name.is_string() {
                return NAPI_STRING_EXPECTED;
            }
            *result = Box::into_raw(Box::new(AsyncWork {
                env,
                execute,
                complete,
                data,
                state: AtomicU8::new(WORK_IDLE),
            }));
            NAPI_OK
        })
    }

    fn napi_delete_async_work(env: napi_env, work: *mut AsyncWork) -> napi_status {
        api(env, |_, _| {
            check_arg!(work);
            drop(Box::from_raw(work));
            NAPI_OK
        })
    }

    fn napi_queue_async_work(env: napi_env, work: *mut AsyncWork) -> napi_status {
        api(env, |_, _| {
            check_arg!(work);
            let w = &*work;
            if w.state
                .compare_exchange(WORK_IDLE, WORK_QUEUED, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return NAPI_GENERIC_FAILURE;
            }
            WORK_IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
            let p = pool();
            {
                let mut q = p.queue.lock().unwrap();
                q.push_back(work as usize);
                if p.idle.load(Ordering::SeqCst) == 0 && p.workers.load(Ordering::SeqCst) < POOL_SIZE {
                    p.workers.fetch_add(1, Ordering::SeqCst);
                    std::thread::spawn(worker_loop);
                }
            }
            p.cv.notify_one();
            NAPI_OK
        })
    }

    fn napi_cancel_async_work(env: napi_env, work: *mut AsyncWork) -> napi_status {
        api(env, |_, _| {
            check_arg!(work);
            let w = &*work;
            if w.state
                .compare_exchange(WORK_QUEUED, WORK_CANCELLED, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return NAPI_GENERIC_FAILURE;
            }
            if let Ok(mut c) = COMPLETED.lock() {
                c.push_back((work as usize, NAPI_CANCELLED));
            }
            NAPI_OK
        })
    }

    fn napi_create_threadsafe_function(
        env: napi_env,
        func: napi_value,
        async_resource: napi_value,
        async_resource_name: napi_value,
        max_queue_size: usize,
        initial_thread_count: usize,
        thread_finalize_data: *mut c_void,
        thread_finalize_cb: napi_finalize,
        context: *mut c_void,
        call_js_cb: napi_threadsafe_function_call_js,
        result: *mut *mut Tsfn,
    ) -> napi_status {
        let _ = async_resource;
        api(env, |scope, _| {
            check_arg!(async_resource_name);
            check_arg!(result);
            if initial_thread_count == 0 {
                return NAPI_INVALID_ARG;
            }
            let name = get_val!(scope, async_resource_name);
            if !name.is_string() {
                return NAPI_STRING_EXPECTED;
            }
            let func_global = if func.is_null() {
                if call_js_cb.is_none() {
                    return NAPI_INVALID_ARG;
                }
                None
            } else {
                let fv = get_val!(scope, func);
                let Ok(f) = v8::Local::<v8::Function>::try_from(fv) else {
                    return NAPI_FUNCTION_EXPECTED;
                };
                Some(v8::Global::new(scope, f))
            };
            let t = Box::into_raw(Box::new(Tsfn {
                env,
                func: func_global,
                call_js: call_js_cb,
                context,
                fin_cb: thread_finalize_cb,
                fin_data: thread_finalize_data,
                max_queue: max_queue_size,
                state: Mutex::new(TsfnState {
                    queue: VecDeque::new(),
                    threads: initial_thread_count,
                    closing: false,
                    aborted: false,
                }),
                cv: Condvar::new(),
                refed: AtomicBool::new(true),
            }));
            TSFNS.with(|v| v.borrow_mut().push(t));
            *result = t;
            NAPI_OK
        })
    }

    fn napi_get_threadsafe_function_context(func: *mut Tsfn, result: *mut *mut c_void) -> napi_status {
        if func.is_null() || result.is_null() {
            return NAPI_INVALID_ARG;
        }
        *result = (*func).context;
        NAPI_OK
    }

    fn napi_call_threadsafe_function(func: *mut Tsfn, data: *mut c_void, is_blocking: c_int) -> napi_status {
        if func.is_null() {
            return NAPI_INVALID_ARG;
        }
        let t = &*func;
        let mut st = t.state.lock().unwrap();
        while t.max_queue > 0 && st.queue.len() >= t.max_queue && !st.closing {
            if is_blocking == 0 {
                return NAPI_QUEUE_FULL;
            }
            st = t.cv.wait(st).unwrap();
        }
        if st.closing {
            if st.threads == 0 {
                return NAPI_INVALID_ARG;
            }
            st.threads -= 1;
            return NAPI_CLOSING;
        }
        st.queue.push_back(data as usize);
        NAPI_OK
    }

    fn napi_acquire_threadsafe_function(func: *mut Tsfn) -> napi_status {
        if func.is_null() {
            return NAPI_INVALID_ARG;
        }
        let mut st = (*func).state.lock().unwrap();
        if st.closing {
            return NAPI_CLOSING;
        }
        st.threads += 1;
        NAPI_OK
    }

    fn napi_release_threadsafe_function(func: *mut Tsfn, mode: c_int) -> napi_status {
        if func.is_null() {
            return NAPI_INVALID_ARG;
        }
        let t = &*func;
        let mut st = t.state.lock().unwrap();
        if st.threads == 0 {
            return NAPI_INVALID_ARG;
        }
        st.threads -= 1;
        if st.threads == 0 || mode == 1 {
            st.closing = true;
            if mode == 1 {
                st.aborted = true;
            }
            t.cv.notify_all();
        }
        NAPI_OK
    }

    fn napi_unref_threadsafe_function(env: napi_env, func: *mut Tsfn) -> napi_status {
        api(env, |_, _| {
            check_arg!(func);
            (*func).refed.store(false, Ordering::SeqCst);
            NAPI_OK
        })
    }

    fn napi_ref_threadsafe_function(env: napi_env, func: *mut Tsfn) -> napi_status {
        api(env, |_, _| {
            check_arg!(func);
            (*func).refed.store(true, Ordering::SeqCst);
            NAPI_OK
        })
    }
}

unsafe fn conclude_deferred(
    env: napi_env,
    deferred: *mut v8::Global<v8::PromiseResolver>,
    value: napi_value,
    resolve: bool,
) -> napi_status {
    api_js(env, |scope, _| {
        check_arg!(deferred);
        let v = get_val!(scope, value);
        let g = Box::from_raw(deferred);
        let resolver = v8::Local::new(scope, &*g);
        let ok = if resolve {
            resolver.resolve(scope, v)
        } else {
            resolver.reject(scope, v)
        };
        match ok {
            Some(_) => NAPI_OK,
            None => NAPI_GENERIC_FAILURE,
        }
    })
}
