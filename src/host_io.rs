//! Async host I/O for JavaScript APIs that settle a Promise.
//!
//! [`spawn`] runs a future on a shared Tokio runtime and hands its result to a
//! callback on the isolate's own thread. The future is `Send` and never sees
//! V8. The callback stays on the isolate, so it may own `v8::Global` handles
//! such as a `PromiseResolver`.
//!
//! Operations live in an isolate slot. Two isolates on one thread therefore
//! cannot settle each other's Promises, and disposing an isolate drops its
//! callbacks and aborts its futures while the handles are still valid.
//!
//! The owner of the isolate drives completions: call [`pump`] each event-loop
//! turn and stay alive while [`has_pending`] is true.

use std::collections::HashMap;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::Result;
use futures::FutureExt as _;
use rusty_v8 as v8;
use tokio::runtime::Runtime;

type Settle = Box<dyn for<'s, 'i> FnOnce(&mut v8::PinScope<'s, 'i>)>;
type Waker = Arc<dyn Fn() + Send + Sync>;

struct PendingOp {
    settle: Settle,
    task: tokio::task::AbortHandle,
}

struct HostIo {
    next_id: u64,
    pending: HashMap<u64, PendingOp>,
    completed_tx: Sender<u64>,
    completed_rx: Receiver<u64>,
    waker: Option<Waker>,
}

impl HostIo {
    fn new() -> Self {
        let (completed_tx, completed_rx) = mpsc::channel();
        Self {
            next_id: 0,
            pending: HashMap::new(),
            completed_tx,
            completed_rx,
            waker: None,
        }
    }
}

impl Drop for HostIo {
    fn drop(&mut self) {
        for op in self.pending.values() {
            op.task.abort();
        }
    }
}

fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("amberjs-host-io")
            .build()
            .expect("Failed to initialize the host I/O runtime")
    })
}

fn slot(isolate: &mut v8::Isolate) -> &mut HostIo {
    if isolate.get_slot::<HostIo>().is_none() {
        isolate.set_slot(HostIo::new());
    }
    isolate
        .get_slot_mut::<HostIo>()
        .expect("host I/O slot was just installed")
}

/// Let the process hold many sockets at once. Call this before any thread starts.
///
/// The soft descriptor limit is often 1024, or 256 on macOS, so it is raised to
/// the hard limit, as Node does. The kernel's descriptor table is also grown up
/// front: growing it in a multithreaded process waits for an RCU grace period
/// each time, which cost the first burst of 500 connections 50 to 90 ms.
#[cfg(unix)]
pub fn prepare_file_descriptors() {
    const TABLE_SIZE: libc::rlim_t = 1024;
    // macOS rejects a soft limit above OPEN_MAX.
    const MAX_SOFT_LIMIT: libc::rlim_t = if cfg!(target_os = "macos") {
        10_240
    } else {
        libc::RLIM_INFINITY
    };

    // SAFETY: plain syscalls on a local struct, and `probe` is a descriptor that
    // this function just created.
    unsafe {
        let mut limit: libc::rlimit = std::mem::zeroed();
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) != 0 {
            return;
        }
        let target = limit.rlim_max.min(MAX_SOFT_LIMIT);
        if limit.rlim_cur < target {
            let raised = libc::rlimit {
                rlim_cur: target,
                rlim_max: limit.rlim_max,
            };
            if libc::setrlimit(libc::RLIMIT_NOFILE, &raised) == 0 {
                limit = raised;
            }
        }
        let highest = limit.rlim_cur.min(TABLE_SIZE).saturating_sub(1);
        let probe = libc::fcntl(
            libc::STDERR_FILENO,
            libc::F_DUPFD_CLOEXEC,
            highest as libc::c_int,
        );
        if probe >= 0 {
            libc::close(probe);
        }
    }
}

#[cfg(not(unix))]
pub fn prepare_file_descriptors() {}

/// Wake the thread that is running a [`MinimalRuntime`] event loop. It sleeps on
/// the timer condvar in the main loop and in `park` while a server listens.
///
/// [`MinimalRuntime`]: crate::runtime_minimal::MinimalRuntime
fn event_loop_waker() -> Waker {
    let thread = std::thread::current();
    // Start the timer manager now. Once requests have used every descriptor it
    // could not start, and timers would never fire.
    let timers = crate::event_loop::get_async_timer_manager();
    Arc::new(move || {
        timers.wake();
        thread.unpark();
    })
}

/// Replace how a completion wakes this isolate's thread. Threads that block on
/// something other than the runtime event loop need this.
pub fn set_waker(isolate: &mut v8::Isolate, waker: impl Fn() + Send + Sync + 'static) {
    slot(isolate).waker = Some(Arc::new(waker));
}

/// Run `future` off the isolate thread, then call `settle` with its result from
/// [`pump`]. A panic inside `future` arrives as an `Err`, so a Promise that
/// `settle` owns always settles.
pub fn spawn<T, F, C>(isolate: &mut v8::Isolate, future: F, settle: C)
where
    T: Send + 'static,
    F: Future<Output = Result<T>> + Send + 'static,
    C: for<'s, 'i> FnOnce(&mut v8::PinScope<'s, 'i>, Result<T>) + 'static,
{
    let host = slot(isolate);
    let id = host.next_id;
    host.next_id += 1;

    let output = Arc::new(Mutex::new(None));
    let task_output = Arc::clone(&output);
    let completed = host.completed_tx.clone();
    let waker = host.waker.clone().unwrap_or_else(event_loop_waker);
    let task = runtime().spawn(async move {
        let result = AssertUnwindSafe(future)
            .catch_unwind()
            .await
            .unwrap_or_else(|_| Err(anyhow::anyhow!("host I/O task panicked")));
        *task_output.lock().unwrap() = Some(result);
        // The receiver is gone once the isolate is disposed.
        if completed.send(id).is_ok() {
            waker();
        }
    });

    let settle: Settle = Box::new(move |scope| {
        let result = output.lock().unwrap().take();
        settle(
            scope,
            result.unwrap_or_else(|| Err(anyhow::anyhow!("host I/O task has no result"))),
        );
    });
    host.pending.insert(
        id,
        PendingOp {
            settle,
            task: task.abort_handle(),
        },
    );
}

/// True while an operation has not been settled, including one whose future is
/// done and is waiting for [`pump`].
pub fn has_pending(isolate: &v8::Isolate) -> bool {
    isolate
        .get_slot::<HostIo>()
        .is_some_and(|host| !host.pending.is_empty())
}

/// Settle finished operations in completion order, with a microtask checkpoint
/// after each one. Returns how many were settled.
pub fn pump(scope: &mut v8::PinScope) -> usize {
    let mut settled = 0;
    while let Some(op) = next_completed(scope) {
        {
            v8::scope!(let scope, scope);
            (op.settle)(scope);
        }
        scope.perform_microtask_checkpoint();
        settled += 1;
    }
    settled
}

fn next_completed(isolate: &mut v8::Isolate) -> Option<PendingOp> {
    let host = isolate.get_slot_mut::<HostIo>()?;
    let id = host.completed_rx.try_recv().ok()?;
    host.pending.remove(&id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    fn with_scope(test: impl for<'s, 'i> FnOnce(&mut v8::PinScope<'s, 'i>)) {
        crate::initialize_v8().unwrap();
        let mut isolate = v8::Isolate::new(Default::default());
        v8::scope!(let scope, &mut isolate);
        let context = v8::Context::new(scope, Default::default());
        let scope = &mut v8::ContextScope::new(scope, context);
        test(scope);
    }

    fn pump_until_idle(scope: &mut v8::PinScope) {
        let started = Instant::now();
        while has_pending(scope) {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "host I/O did not settle"
            );
            if pump(scope) == 0 {
                std::thread::park_timeout(Duration::from_millis(5));
            }
        }
    }

    #[test]
    fn settles_in_completion_order_without_blocking_the_spawner() {
        with_scope(|scope| {
            let seen = Rc::new(RefCell::new(Vec::new()));
            let started = Instant::now();
            // Slow delay must stay well above the spawn-return budget so a blocking spawner fails.
            for (name, delay) in [("slow", 2_000), ("fast", 5)] {
                let seen = Rc::clone(&seen);
                spawn(
                    scope,
                    async move {
                        tokio::time::sleep(Duration::from_millis(delay)).await;
                        Ok(name)
                    },
                    move |_, result| seen.borrow_mut().push(result.unwrap()),
                );
            }
            assert!(
                started.elapsed() < Duration::from_millis(500),
                "spawn blocked the isolate for {:?}",
                started.elapsed()
            );
            assert!(has_pending(scope));
            pump_until_idle(scope);
            assert_eq!(*seen.borrow(), ["fast", "slow"]);
        });
    }

    #[test]
    fn a_panicking_future_settles_as_an_error() {
        with_scope(|scope| {
            let seen = Rc::new(RefCell::new(String::new()));
            let out = Rc::clone(&seen);
            spawn::<(), _, _>(scope, async { panic!("boom") }, move |_, result| {
                *out.borrow_mut() = result.unwrap_err().to_string()
            });
            pump_until_idle(scope);
            assert_eq!(*seen.borrow(), "host I/O task panicked");
        });
    }

    #[test]
    fn disposing_the_isolate_cancels_its_futures() {
        struct OnDrop(Sender<()>);
        impl Drop for OnDrop {
            fn drop(&mut self) {
                let _ = self.0.send(());
            }
        }

        let (dropped_tx, dropped_rx) = mpsc::channel();
        with_scope(|scope| {
            let guard = OnDrop(dropped_tx);
            let resolver = v8::PromiseResolver::new(scope).unwrap();
            let resolver = v8::Global::new(scope, resolver);
            spawn(
                scope,
                async move {
                    let _guard = guard;
                    std::future::pending::<()>().await;
                    Ok(())
                },
                move |_, _| drop(resolver),
            );
        });
        dropped_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the future outlived its isolate");
    }

    #[test]
    fn a_custom_waker_replaces_the_default() {
        with_scope(|scope| {
            let (woken_tx, woken_rx) = mpsc::channel();
            set_waker(scope, move || {
                let _ = woken_tx.send(());
            });
            spawn(scope, async { Ok(()) }, |_, result| result.unwrap());
            woken_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("completion must use the installed waker");
            assert_eq!(pump(scope), 1);
            assert!(!has_pending(scope));
        });
    }
}
