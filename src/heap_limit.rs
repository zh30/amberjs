//! Process-wide V8 heap limit behind `--max-memory`.
//!
//! `initialize_v8` sets V8's size flags, and V8 lets those flags override the
//! `ResourceConstraints` of every isolate. A limit passed through
//! `CreateParams::heap_limits` is therefore ignored, so the limit has to be a
//! flag too. That also makes it apply to isolates created outside
//! `MinimalRuntime` (Worker threads, `amber:pool`, the test runner).
//!
//! Coverage and gaps: `docs/MAX_MEMORY.md`.

use anyhow::{anyhow, Result};
use rusty_v8 as v8;
use std::ffi::{c_char, c_void};
use std::io::Write;
use std::sync::OnceLock;

static MAX_HEAP_MB: OnceLock<usize> = OnceLock::new();

/// Limit the JavaScript heap of every isolate in this process to `megabytes`.
///
/// V8 reads the limit once, at initialization. Fails when `megabytes` is out of
/// range, or when V8 is already running with a different limit.
pub fn set_max_heap_mb(megabytes: usize) -> Result<()> {
    if megabytes == 0 || megabytes.checked_mul(1024 * 1024).is_none() {
        return Err(anyhow!(
            "invalid memory limit: {megabytes} MB (must be a positive number of megabytes)"
        ));
    }
    if MAX_HEAP_MB.get() == Some(&megabytes) {
        return Ok(());
    }
    if crate::is_v8_initialized() || MAX_HEAP_MB.set(megabytes).is_err() {
        return Err(anyhow!(
            "cannot limit the heap to {megabytes} MB: the process heap limit is already fixed"
        ));
    }
    Ok(())
}

/// Flags to append after every other V8 flag, so an explicit limit wins.
/// `0` unsets the per-generation sizes; V8 then splits `max-heap-size` itself.
pub(crate) fn v8_flags() -> Option<String> {
    MAX_HEAP_MB.get().map(|megabytes| {
        format!("--max-old-space-size=0 --max-semi-space-size=0 --max-heap-size={megabytes}")
    })
}

/// Replace V8's crash with a readable error when `isolate` reaches the limit.
/// No-op without `--max-memory`.
pub(crate) fn install_handlers(isolate: &mut v8::OwnedIsolate) {
    if MAX_HEAP_MB.get().is_some() {
        isolate.add_near_heap_limit_callback(near_heap_limit, std::ptr::null_mut());
        // Some GC failures (for example promotion during a scavenge) are fatal
        // without going through the near-limit callback.
        isolate.set_oom_error_handler(out_of_memory);
    }
}

unsafe extern "C" fn near_heap_limit(
    _data: *mut c_void,
    _current: usize,
    _initial: usize,
) -> usize {
    exit_out_of_memory()
}

unsafe extern "C" fn out_of_memory(_location: *const c_char, _details: &v8::OomDetails) {
    exit_out_of_memory()
}

/// V8 calls this in the middle of a garbage collection, possibly on a helper
/// thread, so no JavaScript, unwinding or `atexit` handler can run from here.
fn exit_out_of_memory() -> ! {
    let _ = std::io::stdout().flush();
    let _ = writeln!(
        std::io::stderr(),
        "Error: JavaScript heap out of memory: reached the --max-memory limit of {} MB",
        MAX_HEAP_MB.get().copied().unwrap_or_default()
    );
    unsafe { libc::_exit(1) }
}
