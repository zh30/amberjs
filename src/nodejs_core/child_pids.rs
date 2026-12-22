//! Child processes whose pid JavaScript has seen, so `process.kill` can tell them apart
//! from the rest of the system.

use std::collections::HashSet;
use std::process::{Child, ExitStatus};
use std::sync::{Mutex, MutexGuard};

use once_cell::sync::Lazy;

static CHILD_PIDS: Lazy<Mutex<HashSet<i32>>> = Lazy::new(|| Mutex::new(HashSet::new()));

fn child_pids() -> MutexGuard<'static, HashSet<i32>> {
    CHILD_PIDS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(super) fn register(child: &Child) {
    child_pids().insert(child.id() as i32);
}

/// Wait for a registered child. Its pid is forgotten before it is reaped, because the
/// kernel can give a reaped pid to an unrelated process.
pub(super) fn wait(child: &mut Child) -> std::io::Result<ExitStatus> {
    let pid = child.id();
    #[cfg(unix)]
    loop {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let rc = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOWAIT,
            )
        };
        if rc == 0 || std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            break;
        }
    }
    child_pids().remove(&(pid as i32));
    child.wait()
}

/// Signal `pid`. Any pid other than a live child needs the `Process Signal` permission.
#[cfg(unix)]
pub(super) fn send_signal(
    pid: libc::pid_t,
    signal: libc::c_int,
) -> Result<bool, crate::permissions::PermissionError> {
    // Held across the syscall so the child cannot be reaped in between.
    let children = child_pids();
    if !children.contains(&pid) {
        crate::permissions::check_global_permission(
            crate::permissions::PermissionKind::Process,
            crate::permissions::PermissionAction::Signal,
            crate::permissions::ResourceId::Name(pid.to_string()),
        )?;
    }
    Ok(unsafe { libc::kill(pid, signal) == 0 })
}
