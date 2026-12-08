//! Linux Landlock LSM helpers for fail-closed filesystem isolation.
//!
//! This module applies an OS-level deny-by-default filesystem ruleset. It is
//! Linux-only. Network / env / process isolation remain the caller's
//! responsibility (Amber's permission broker today). Seatbelt and eBPF are
//! out of scope here.

use std::path::{Path, PathBuf};

/// Access requested for a path hierarchy beneath `path`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LandlockFsAccess {
    /// Read file / directory (+ execute, so `.so` / `.node` under the path can load).
    Read,
    /// Read + write / create / truncate / remove file under the path.
    Write,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LandlockPathRule {
    pub path: PathBuf,
    pub access: LandlockFsAccess,
    /// Runtime essentials may be skipped if the kernel rejects the path.
    pub optional: bool,
}

#[derive(Clone, Debug, Default)]
pub struct LandlockPolicy {
    pub paths: Vec<LandlockPathRule>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LandlockStatus {
    /// Ruleset installed; further opens outside the allowlist fail with EACCES.
    Applied { abi: i64, rule_count: usize },
    /// Not Linux, or kernel / container lacks Landlock.
    Unsupported { reason: String },
    /// Caller asked not to enforce (for example `AMBER_LANDLOCK=0`).
    Skipped { reason: String },
}

#[derive(Debug, thiserror::Error)]
pub enum LandlockError {
    #[error("landlock: {0}")]
    Message(String),
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::fs::OpenOptions;
    use std::io;
    use std::os::unix::io::IntoRawFd;

    // x86_64 / aarch64 share these numbers on current Linux ABIs used by Amber CI.
    const SYS_LANDLOCK_CREATE_RULESET: libc::c_long = 444;
    const SYS_LANDLOCK_ADD_RULE: libc::c_long = 445;
    const SYS_LANDLOCK_RESTRICT_SELF: libc::c_long = 446;
    const LANDLOCK_CREATE_RULESET_VERSION: libc::c_uint = 1 << 0;
    const LANDLOCK_RULE_PATH_BENEATH: libc::c_uint = 1;
    const PR_SET_NO_NEW_PRIVS: libc::c_int = 38;

    const ACCESS_FS_EXECUTE: u64 = 1 << 0;
    const ACCESS_FS_WRITE_FILE: u64 = 1 << 1;
    const ACCESS_FS_READ_FILE: u64 = 1 << 2;
    const ACCESS_FS_READ_DIR: u64 = 1 << 3;
    const ACCESS_FS_REMOVE_DIR: u64 = 1 << 4;
    const ACCESS_FS_REMOVE_FILE: u64 = 1 << 5;
    const ACCESS_FS_MAKE_CHAR: u64 = 1 << 6;
    const ACCESS_FS_MAKE_DIR: u64 = 1 << 7;
    const ACCESS_FS_MAKE_REG: u64 = 1 << 8;
    const ACCESS_FS_MAKE_SOCK: u64 = 1 << 9;
    const ACCESS_FS_MAKE_FIFO: u64 = 1 << 10;
    const ACCESS_FS_MAKE_BLOCK: u64 = 1 << 11;
    const ACCESS_FS_MAKE_SYM: u64 = 1 << 12;
    const ACCESS_FS_REFER: u64 = 1 << 13;
    const ACCESS_FS_TRUNCATE: u64 = 1 << 14;

    /// Filesystem rights this ruleset handles (deny-by-default for these).
    /// ABI 1 subset keeps older kernels usable; TRUNCATE is ABI 3+.
    fn handled_access_fs(abi: i64) -> u64 {
        let mut access = ACCESS_FS_EXECUTE
            | ACCESS_FS_WRITE_FILE
            | ACCESS_FS_READ_FILE
            | ACCESS_FS_READ_DIR
            | ACCESS_FS_REMOVE_DIR
            | ACCESS_FS_REMOVE_FILE
            | ACCESS_FS_MAKE_CHAR
            | ACCESS_FS_MAKE_DIR
            | ACCESS_FS_MAKE_REG
            | ACCESS_FS_MAKE_SOCK
            | ACCESS_FS_MAKE_FIFO
            | ACCESS_FS_MAKE_BLOCK
            | ACCESS_FS_MAKE_SYM;
        if abi >= 2 {
            access |= ACCESS_FS_REFER;
        }
        if abi >= 3 {
            access |= ACCESS_FS_TRUNCATE;
        }
        access
    }

    fn read_access_for(path: &Path, abi: i64) -> u64 {
        let _ = abi;
        if path.is_dir() {
            ACCESS_FS_EXECUTE | ACCESS_FS_READ_FILE | ACCESS_FS_READ_DIR
        } else {
            // Device nodes / plain files reject directory-only rights (EINVAL).
            ACCESS_FS_READ_FILE | ACCESS_FS_EXECUTE
        }
    }

    fn write_access_for(path: &Path, abi: i64) -> u64 {
        let mut access = read_access_for(path, abi) | ACCESS_FS_WRITE_FILE;
        if path.is_dir() {
            access |= ACCESS_FS_REMOVE_FILE
                | ACCESS_FS_REMOVE_DIR
                | ACCESS_FS_MAKE_REG
                | ACCESS_FS_MAKE_DIR
                | ACCESS_FS_MAKE_SYM;
        }
        if abi >= 3 {
            access |= ACCESS_FS_TRUNCATE;
        }
        access
    }

    #[repr(C)]
    struct LandlockRulesetAttr {
        handled_access_fs: u64,
        handled_access_net: u64,
    }

    #[repr(C, packed)]
    struct LandlockPathBeneathAttr {
        allowed_access: u64,
        parent_fd: i32,
    }

    unsafe fn syscall3(
        n: libc::c_long,
        a1: libc::c_ulong,
        a2: libc::c_ulong,
        a3: libc::c_ulong,
    ) -> libc::c_long {
        libc::syscall(n, a1, a2, a3)
    }

    unsafe fn syscall4(
        n: libc::c_long,
        a1: libc::c_ulong,
        a2: libc::c_ulong,
        a3: libc::c_ulong,
        a4: libc::c_ulong,
    ) -> libc::c_long {
        libc::syscall(n, a1, a2, a3, a4)
    }

    pub fn probe_abi() -> Result<i64, String> {
        let ret = unsafe {
            syscall3(
                SYS_LANDLOCK_CREATE_RULESET,
                0,
                0,
                LANDLOCK_CREATE_RULESET_VERSION as libc::c_ulong,
            )
        };
        if ret >= 0 {
            return Ok(ret as i64);
        }
        let err = io::Error::from_raw_os_error(-ret as i32);
        Err(format!("landlock ABI probe failed: {err}"))
    }

    fn open_path_fd(path: &Path) -> Result<i32, String> {
        // Prefer O_PATH so we can reference dirs/files without full open rights.
        let fd = unsafe {
            libc::open(
                std::ffi::CString::new(path.to_string_lossy().as_bytes())
                    .map_err(|e| e.to_string())?
                    .as_ptr(),
                libc::O_PATH | libc::O_CLOEXEC,
            )
        };
        if fd >= 0 {
            return Ok(fd);
        }
        // Fallback for kernels/files that reject O_PATH combinations.
        let file = OpenOptions::new()
            .read(true)
            .open(path)
            .map_err(|e| format!("open {}: {e}", path.display()))?;
        Ok(file.into_raw_fd())
    }

    fn add_path_rule(ruleset_fd: i32, path: &Path, access: u64) -> Result<(), String> {
        let parent_fd = open_path_fd(path)?;
        let attr = LandlockPathBeneathAttr {
            allowed_access: access,
            parent_fd,
        };
        let ret = unsafe {
            syscall4(
                SYS_LANDLOCK_ADD_RULE,
                ruleset_fd as libc::c_ulong,
                LANDLOCK_RULE_PATH_BENEATH as libc::c_ulong,
                &attr as *const _ as libc::c_ulong,
                0,
            )
        };
        unsafe {
            libc::close(parent_fd);
        }
        if ret != 0 {
            let err = io::Error::from_raw_os_error(-ret as i32);
            return Err(format!(
                "landlock_add_rule({}) failed: {err}",
                path.display()
            ));
        }
        Ok(())
    }

    /// Paths Amber may still need after `--sandbox` even when the JS broker
    /// denies user FS. Keep this list small and documented — not a `/` allow.
    pub fn runtime_essential_paths() -> Vec<PathBuf> {
        [
            "/dev/null",
            "/dev/zero",
            "/dev/urandom",
            "/dev/random",
            "/proc/self",
            "/proc/thread-self",
            // Dynamic linker / libc for late dlopen of allowed native addons.
            "/lib",
            "/lib64",
            "/usr/lib",
            "/usr/lib64",
            "/etc/ld.so.cache",
        ]
        .into_iter()
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .collect()
    }

    pub fn apply(policy: &LandlockPolicy) -> Result<LandlockStatus, LandlockError> {
        if std::env::var_os("AMBER_LANDLOCK")
            .map(|v| v == "0" || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("off"))
            .unwrap_or(false)
        {
            return Ok(LandlockStatus::Skipped {
                reason: "AMBER_LANDLOCK=0".to_string(),
            });
        }

        let abi = match probe_abi() {
            Ok(v) => v,
            Err(reason) => {
                return Ok(LandlockStatus::Unsupported { reason });
            }
        };

        let handled = handled_access_fs(abi);
        let attr = LandlockRulesetAttr {
            handled_access_fs: handled,
            handled_access_net: 0,
        };
        let ruleset_fd = unsafe {
            syscall3(
                SYS_LANDLOCK_CREATE_RULESET,
                &attr as *const _ as libc::c_ulong,
                std::mem::size_of_val(&attr) as libc::c_ulong,
                0,
            )
        };
        if ruleset_fd < 0 {
            let err = io::Error::from_raw_os_error(-ruleset_fd as i32);
            return Ok(LandlockStatus::Unsupported {
                reason: format!("landlock_create_ruleset: {err}"),
            });
        }
        let ruleset_fd = ruleset_fd as i32;

        let mut rule_count = 0usize;
        let mut paths: Vec<LandlockPathRule> = policy
            .paths
            .iter()
            .cloned()
            .map(|mut r| {
                r.optional = false;
                r
            })
            .collect();
        for p in runtime_essential_paths() {
            paths.push(LandlockPathRule {
                path: p,
                access: LandlockFsAccess::Read,
                optional: true,
            });
        }

        // De-duplicate by path + strongest access (required wins over optional).
        paths.sort_by(|a, b| a.path.cmp(&b.path));
        let mut merged: Vec<LandlockPathRule> = Vec::new();
        for rule in paths {
            if !rule.path.exists() {
                continue;
            }
            if let Some(last) = merged.last_mut() {
                if last.path == rule.path {
                    if matches!(rule.access, LandlockFsAccess::Write) {
                        last.access = LandlockFsAccess::Write;
                    }
                    last.optional = last.optional && rule.optional;
                    continue;
                }
            }
            merged.push(rule);
        }

        for rule in &merged {
            let access = match rule.access {
                LandlockFsAccess::Read => read_access_for(&rule.path, abi) & handled,
                LandlockFsAccess::Write => write_access_for(&rule.path, abi) & handled,
            };
            match add_path_rule(ruleset_fd, &rule.path, access) {
                Ok(()) => rule_count += 1,
                Err(_) if rule.optional => continue,
                Err(e) => {
                    unsafe {
                        libc::close(ruleset_fd);
                    }
                    return Err(LandlockError::Message(e));
                }
            }
        }

        let nnp = unsafe { libc::prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };
        if nnp != 0 {
            let err = io::Error::last_os_error();
            unsafe {
                libc::close(ruleset_fd);
            }
            return Err(LandlockError::Message(format!(
                "PR_SET_NO_NEW_PRIVS failed: {err}"
            )));
        }

        let ret = unsafe {
            syscall3(
                SYS_LANDLOCK_RESTRICT_SELF,
                ruleset_fd as libc::c_ulong,
                0,
                0,
            )
        };
        unsafe {
            libc::close(ruleset_fd);
        }
        if ret != 0 {
            let err = io::Error::from_raw_os_error(-ret as i32);
            return Err(LandlockError::Message(format!(
                "landlock_restrict_self failed: {err}"
            )));
        }

        Ok(LandlockStatus::Applied { abi, rule_count })
    }
}

/// Highest Landlock ABI supported by this kernel, if any.
pub fn probe_abi() -> Result<i64, String> {
    #[cfg(target_os = "linux")]
    {
        linux::probe_abi()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err("Landlock is Linux-only".to_string())
    }
}

/// Install a Landlock filesystem ruleset for the current thread/process.
///
/// On non-Linux hosts this returns [`LandlockStatus::Unsupported`] without
/// error. A successful [`LandlockStatus::Applied`] is fail-closed for FS opens
/// outside the policy (+ documented runtime essentials).
pub fn apply(policy: &LandlockPolicy) -> Result<LandlockStatus, LandlockError> {
    #[cfg(target_os = "linux")]
    {
        linux::apply(policy)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = policy;
        Ok(LandlockStatus::Unsupported {
            reason: "Landlock is Linux-only; macOS Seatbelt / eBPF not shipped".to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Read;
    use tempfile::tempdir;

    #[cfg(target_os = "linux")]
    #[test]
    fn landlock_denies_path_outside_allowlist() {
        let abi = match probe_abi() {
            Ok(v) => v,
            Err(reason) => {
                eprintln!("skip: {reason}");
                return;
            }
        };
        assert!(abi >= 1, "expected Landlock ABI >= 1, got {abi}");

        let dir = tempdir().unwrap();
        let allowed = dir.path().join("allowed");
        let denied = dir.path().join("denied");
        fs::create_dir_all(&allowed).unwrap();
        fs::create_dir_all(&denied).unwrap();
        let ok_file = allowed.join("ok.txt");
        let bad_file = denied.join("bad.txt");
        fs::write(&ok_file, b"ok").unwrap();
        fs::write(&bad_file, b"secret").unwrap();

        // Fork so the test process itself is not permanently restricted.
        let child = unsafe { libc::fork() };
        assert!(child >= 0, "fork failed");
        if child == 0 {
            let policy = LandlockPolicy {
                paths: vec![LandlockPathRule {
                    path: allowed.clone(),
                    access: LandlockFsAccess::Read,
                    optional: false,
                }],
            };
            match apply(&policy) {
                Ok(LandlockStatus::Applied { .. }) => {}
                other => {
                    eprintln!("apply failed: {other:?}");
                    unsafe { libc::_exit(2) };
                }
            }
            let mut buf = String::new();
            if fs::File::open(&ok_file)
                .and_then(|mut f| f.read_to_string(&mut buf))
                .is_err()
            {
                unsafe { libc::_exit(3) };
            }
            if buf != "ok" {
                unsafe { libc::_exit(4) };
            }
            match fs::File::open(&bad_file) {
                Err(e) if e.raw_os_error() == Some(libc::EACCES) => unsafe { libc::_exit(0) },
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => unsafe {
                    libc::_exit(0)
                },
                Ok(_) => unsafe { libc::_exit(5) },
                Err(_) => unsafe { libc::_exit(6) },
            }
        }
        let mut status = 0;
        let waited = unsafe { libc::waitpid(child, &mut status, 0) };
        assert_eq!(waited, child);
        let code = libc::WEXITSTATUS(status);
        assert_eq!(code, 0, "child exit {code}");
    }
}
