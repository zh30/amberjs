//! OS fail-closed enforcement layered under `--sandbox`.
//!
//! Linux Landlock via `amber_sandbox::landlock`: filesystem opens always, and
//! TCP `bind` / `connect` by port under `--sandbox=strict` (Landlock ABI >= 4).
//! `--sandbox=strict` fails closed instead of degrading to broker-only.
//! Non-goals still: macOS Seatbelt (see `docs/CURRENT_SCOPE.md`), eBPF filters,
//! Deno-equivalent jail.

use amber_sandbox::{
    apply_landlock, probe_landlock_abi, LandlockFsAccess, LandlockNetPolicy, LandlockPathRule,
    LandlockPolicy, LandlockStatus, LANDLOCK_NET_MIN_ABI,
};
use anyhow::{anyhow, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static OS_FS_ENFORCED: AtomicBool = AtomicBool::new(false);

/// Snapshot of how OS sandboxing was applied for this process.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OsSandboxStatus {
    /// Landlock FS ruleset is active (Linux).
    LandlockFs {
        abi: i64,
        rule_count: usize,
        /// TCP bind/connect ruleset installed (`--sandbox=strict`, ABI >= 4).
        net: Option<LandlockNetSummary>,
    },
    /// `--sandbox` is on but OS FS layer was not installed.
    BrokerOnly { reason: String },
    /// `--sandbox` was not requested.
    NotRequested,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LandlockNetSummary {
    pub connect_ports: Vec<u16>,
    pub bind_ports: Vec<u16>,
}

#[derive(Clone, Debug, Default)]
pub struct OsSandboxRequest {
    pub sandbox: bool,
    /// `--sandbox=strict`: require Landlock FS + TCP net or return an error.
    pub strict: bool,
    /// `--allow-net` targets (broker host/URL strings). Strict mode maps them to
    /// TCP connect ports; an entry without a derivable port is an error.
    pub allow_net: Vec<String>,
    /// `--allow-listen` targets, mapped to TCP bind ports in strict mode.
    pub allow_listen: Vec<String>,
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

/// Map broker-style network targets (`host:port`, `scheme://host[:port]/..`) to
/// the TCP ports Landlock can allow. Landlock has no host dimension, so a target
/// that names no port cannot be expressed and is rejected (fail closed).
pub fn tcp_ports_from_targets(flag: &str, targets: &[String]) -> Result<Vec<u16>> {
    let mut ports: Vec<u16> = Vec::new();
    for target in targets {
        let trimmed = target.trim();
        let candidate = if trimmed.contains("://") {
            trimmed.to_string()
        } else {
            format!("tcp://{trimmed}")
        };
        let port = url::Url::parse(&candidate)
            .ok()
            .and_then(|u| u.port_or_known_default());
        match port {
            Some(p) => {
                if !ports.contains(&p) {
                    ports.push(p);
                }
            }
            None => {
                return Err(anyhow!(
                    "--sandbox=strict: {flag} '{target}' has no TCP port; Landlock restricts \
                     bind/connect by port only. Use host:port (for example 127.0.0.1:8080), tcp://host:port, or \
                     an http(s)/ws(s) URL"
                ));
            }
        }
    }
    ports.sort_unstable();
    Ok(ports)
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
        if request.strict {
            return Err(anyhow!(
                "--sandbox=strict requires Linux Landlock (FS + TCP, ABI >= {LANDLOCK_NET_MIN_ABI}); \
                 this platform has no shipped OS sandbox (macOS Seatbelt is not implemented, see \
                 docs/CURRENT_SCOPE.md). Refusing to run with broker-only isolation"
            ));
        }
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

        let net = if request.strict {
            if std::env::var_os("AMBER_LANDLOCK").is_some_and(|v| {
                v == "0" || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("off")
            }) {
                return Err(anyhow!(
                    "--sandbox=strict: AMBER_LANDLOCK=0 disables the OS layer; unset it or use \
                     plain --sandbox (broker-only fallback)"
                ));
            }
            match probe_landlock_abi() {
                Ok(abi) if abi >= LANDLOCK_NET_MIN_ABI => {}
                Ok(abi) => {
                    return Err(anyhow!(
                        "--sandbox=strict: kernel Landlock ABI {abi} cannot restrict TCP \
                         bind/connect (need ABI >= {LANDLOCK_NET_MIN_ABI}, Linux 6.7+). \
                         Refusing to run without network enforcement"
                    ));
                }
                Err(reason) => {
                    return Err(anyhow!(
                        "--sandbox=strict: Landlock unavailable ({reason}). Refusing to run \
                         without OS filesystem/network enforcement"
                    ));
                }
            }
            Some(LandlockNetPolicy {
                connect_ports: tcp_ports_from_targets("--allow-net", &request.allow_net)?,
                bind_ports: tcp_ports_from_targets("--allow-listen", &request.allow_listen)?,
            })
        } else {
            None
        };

        let policy = LandlockPolicy {
            paths: rules,
            net: net.clone(),
        };
        match apply_landlock(&policy) {
            Ok(LandlockStatus::Applied {
                abi,
                rule_count,
                net_enforced,
            }) => {
                if request.strict && !net_enforced {
                    return Err(anyhow!(
                        "--sandbox=strict: Landlock applied without TCP enforcement"
                    ));
                }
                OS_FS_ENFORCED.store(true, Ordering::SeqCst);
                Ok(OsSandboxStatus::LandlockFs {
                    abi,
                    rule_count,
                    net: net.map(|n| LandlockNetSummary {
                        connect_ports: n.connect_ports,
                        bind_ports: n.bind_ports,
                    }),
                })
            }
            Ok(LandlockStatus::Unsupported { reason }) | Ok(LandlockStatus::Skipped { reason }) => {
                if request.strict {
                    Err(anyhow!(
                        "--sandbox=strict: OS sandbox not applied ({reason}). Refusing to run \
                         with broker-only isolation"
                    ))
                } else {
                    Ok(OsSandboxStatus::BrokerOnly { reason })
                }
            }
            Err(e) if request.strict => Err(anyhow!("--sandbox=strict: {e}")),
            Err(e) => Err(anyhow!(e)),
        }
    }
}
