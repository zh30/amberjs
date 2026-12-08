//! OS fail-closed enforcement layered under `--sandbox`.
//!
//! Today: Linux Landlock filesystem ruleset via `amber_sandbox::landlock`.
//! Non-goals still: macOS Seatbelt, eBPF net filters, Deno-equivalent jail.

use amber_sandbox::{
    apply_landlock, LandlockFsAccess, LandlockPathRule, LandlockPolicy, LandlockStatus,
};
use anyhow::{anyhow, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static OS_FS_ENFORCED: AtomicBool = AtomicBool::new(false);

/// Snapshot of how OS sandboxing was applied for this process.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OsSandboxStatus {
    /// Landlock FS ruleset is active (Linux).
    LandlockFs { abi: i64, rule_count: usize },
    /// `--sandbox` is on but OS FS layer was not installed.
    BrokerOnly { reason: String },
    /// `--sandbox` was not requested.
    NotRequested,
}

#[derive(Clone, Debug, Default)]
pub struct OsSandboxRequest {
    pub sandbox: bool,
    pub allow_read: Vec<PathBuf>,
    pub allow_write: Vec<PathBuf>,
    pub extra_read: Vec<PathBuf>,
    pub audit_log: Option<PathBuf>,
}

/// True after a successful Landlock restrict in this process.
#[inline(always)]
pub fn os_fs_enforced() -> bool {
    OS_FS_ENFORCED.load(Ordering::Relaxed)
}

fn push_unique(paths: &mut Vec<LandlockPathRule>, path: PathBuf, access: LandlockFsAccess) {
    if path.as_os_str().is_empty() {
        return;
    }
    if let Some(existing) = paths.iter_mut().find(|r| r.path == path) {
        if matches!(access, LandlockFsAccess::Write) {
            existing.access = LandlockFsAccess::Write;
        }
        return;
    }
    paths.push(LandlockPathRule {
        path,
        access,
        optional: false,
    });
}

fn normalize_existing(path: &Path) -> Option<PathBuf> {
    if path.exists() {
        return Some(path.to_path_buf());
    }
    if let Some(parent) = path.parent() {
        if parent.as_os_str().is_empty() {
            return None;
        }
        if parent.exists() {
            return Some(parent.to_path_buf());
        }
    }
    None
}

/// Apply Linux Landlock FS isolation when `--sandbox` is set.
///
/// Permission-broker rules still apply for net/env/process and for audit JSONL.
/// Landlock is fail-closed for filesystem *opens* outside the allowlist (+ a
/// small documented runtime-essentials set inside `amber_sandbox`).
///
/// Escape hatch: `AMBER_LANDLOCK=0` keeps broker-only behavior.
pub fn apply_os_sandbox(request: &OsSandboxRequest) -> Result<OsSandboxStatus> {
    OS_FS_ENFORCED.store(false, Ordering::SeqCst);
    if !request.sandbox {
        return Ok(OsSandboxStatus::NotRequested);
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = request;
        return Ok(OsSandboxStatus::BrokerOnly {
            reason: "OS FS fail-closed (Landlock) is Linux-only; Seatbelt/eBPF not shipped"
                .to_string(),
        });
    }

    #[cfg(target_os = "linux")]
    {
        let mut rules = Vec::new();
        for path in request
            .allow_read
            .iter()
            .chain(request.extra_read.iter())
            .filter_map(|p| normalize_existing(p))
        {
            push_unique(&mut rules, path, LandlockFsAccess::Read);
        }
        for path in request
            .allow_write
            .iter()
            .filter_map(|p| normalize_existing(p))
        {
            push_unique(&mut rules, path, LandlockFsAccess::Write);
        }
        if let Some(audit) = &request.audit_log {
            if let Some(parent) = audit.parent() {
                if let Some(p) = normalize_existing(parent) {
                    push_unique(&mut rules, p, LandlockFsAccess::Write);
                }
            }
            if let Some(p) = normalize_existing(audit) {
                push_unique(&mut rules, p, LandlockFsAccess::Write);
            }
        }
        // Amber executable + its directory (self reads / adjacent runtime files).
        if let Ok(exe) = std::env::current_exe() {
            if let Some(p) = normalize_existing(&exe) {
                push_unique(&mut rules, p, LandlockFsAccess::Read);
            }
            if let Some(dir) = exe.parent() {
                if let Some(p) = normalize_existing(dir) {
                    push_unique(&mut rules, p, LandlockFsAccess::Read);
                }
            }
        }

        let policy = LandlockPolicy { paths: rules };
        match apply_landlock(&policy) {
            Ok(LandlockStatus::Applied { abi, rule_count }) => {
                OS_FS_ENFORCED.store(true, Ordering::SeqCst);
                Ok(OsSandboxStatus::LandlockFs { abi, rule_count })
            }
            Ok(LandlockStatus::Unsupported { reason }) | Ok(LandlockStatus::Skipped { reason }) => {
                Ok(OsSandboxStatus::BrokerOnly { reason })
            }
            Err(e) => Err(anyhow!(e)),
        }
    }
}
