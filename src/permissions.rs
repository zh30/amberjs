use once_cell::sync::Lazy;
use serde::Serialize;
use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::sync::RwLock;
use thiserror::Error;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum PermissionKind {
    FileSystem,
    Environment,
    Network,
    Process,
    /// Native code and raw memory: `amber:ffi`, N-API addons, `amber:wasm` pointers.
    Native,
}

impl PermissionKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::FileSystem => "FileSystem",
            Self::Environment => "Environment",
            Self::Network => "Network",
            Self::Process => "Process",
            Self::Native => "Native",
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum PermissionAction {
    Read,
    Write,
    Execute,
    Connect,
    Listen,
    /// Send a signal to a process this runtime did not create.
    Signal,
    /// Load a native library into this process.
    Load,
    /// Turn an address into readable or writable memory. No allow flag grants this.
    RawMemory,
}

impl PermissionAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Read => "Read",
            Self::Write => "Write",
            Self::Execute => "Execute",
            Self::Connect => "Connect",
            Self::Listen => "Listen",
            Self::Signal => "Signal",
            Self::Load => "Load",
            Self::RawMemory => "RawMemory",
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum ResourceId {
    Any,
    Path(PathBuf),
    Name(String),
    Url(String),
}

impl ResourceId {
    pub fn display_for_audit(&self) -> String {
        match self {
            Self::Any => "*".to_string(),
            Self::Path(path) => path.display().to_string(),
            Self::Name(name) => name.clone(),
            Self::Url(url) => url.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PermissionDecision {
    Allow,
    Deny,
}

impl PermissionDecision {
    pub fn is_allowed(self) -> bool {
        matches!(self, Self::Allow)
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "Allow",
            Self::Deny => "Deny",
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct PermissionRule {
    pub kind: PermissionKind,
    pub action: PermissionAction,
    pub resource: ResourceId,
}

impl PermissionRule {
    pub fn kind(&self) -> &PermissionKind {
        &self.kind
    }
    pub fn action(&self) -> &PermissionAction {
        &self.action
    }
    pub fn resource(&self) -> &ResourceId {
        &self.resource
    }
}

#[derive(Debug, Error)]
pub enum PermissionError {
    #[error("permission denied: {kind:?} {action:?} {resource:?}")]
    Denied {
        kind: PermissionKind,
        action: PermissionAction,
        resource: ResourceId,
    },
}

#[derive(Clone, Debug, Default)]
pub struct ResourceBroker {
    allow_rules: HashSet<PermissionRule>,
    deny_rules: HashSet<PermissionRule>,
}

impl ResourceBroker {
    pub fn allow_rules(&self) -> &HashSet<PermissionRule> {
        &self.allow_rules
    }

    pub fn deny_rules(&self) -> &HashSet<PermissionRule> {
        &self.deny_rules
    }

    pub fn allow(&mut self, kind: PermissionKind, action: PermissionAction, resource: ResourceId) {
        let rule = PermissionRule {
            kind,
            action,
            resource: normalize_resource(resource),
        };
        self.deny_rules.remove(&rule);
        self.allow_rules.insert(rule);
    }

    pub fn deny(&mut self, kind: PermissionKind, action: PermissionAction, resource: ResourceId) {
        let rule = PermissionRule {
            kind,
            action,
            resource: normalize_resource(resource),
        };
        self.allow_rules.remove(&rule);
        self.deny_rules.insert(rule);
        HAS_RESTRICTIONS.store(true, Ordering::SeqCst);
    }

    /// Deny every kind/action pair. Used by `--sandbox` before allow overlays.
    pub fn deny_all(&mut self) {
        self.deny(
            PermissionKind::FileSystem,
            PermissionAction::Read,
            ResourceId::Any,
        );
        self.deny(
            PermissionKind::FileSystem,
            PermissionAction::Write,
            ResourceId::Any,
        );
        self.deny(
            PermissionKind::Network,
            PermissionAction::Connect,
            ResourceId::Any,
        );
        self.deny(
            PermissionKind::Network,
            PermissionAction::Listen,
            ResourceId::Any,
        );
        self.deny(
            PermissionKind::Environment,
            PermissionAction::Read,
            ResourceId::Any,
        );
        self.deny_run();
    }

    /// Deny child processes and everything that could stand in for one: signals to
    /// other processes, native libraries, and raw memory. Used by `--deny-run`.
    pub fn deny_run(&mut self) {
        for (kind, action) in [
            (PermissionKind::Process, PermissionAction::Execute),
            (PermissionKind::Process, PermissionAction::Signal),
            (PermissionKind::Native, PermissionAction::Load),
            (PermissionKind::Native, PermissionAction::RawMemory),
        ] {
            self.deny(kind, action, ResourceId::Any);
        }
    }

    /// Allow one native library (`--allow-ffi`). A value with a path separator names a
    /// file or directory. A bare name is matched as the dynamic linker sees it, and also
    /// as a file when one exists in the working directory.
    pub fn allow_native_library(&mut self, library: &str) {
        if !has_path_separator(library) {
            self.allow(
                PermissionKind::Native,
                PermissionAction::Load,
                ResourceId::Name(library.to_string()),
            );
            if !Path::new(library).exists() {
                return;
            }
        }
        self.allow(
            PermissionKind::Native,
            PermissionAction::Load,
            ResourceId::Path(PathBuf::from(library)),
        );
    }

    pub fn check(
        &self,
        kind: PermissionKind,
        action: PermissionAction,
        resource: ResourceId,
    ) -> PermissionDecision {
        let normalized_resource = normalize_resource(resource);
        let decision = self.decide(kind.clone(), action.clone(), &normalized_resource);
        write_audit_record(&kind, &action, &normalized_resource, decision);
        decision
    }

    fn decide(
        &self,
        kind: PermissionKind,
        action: PermissionAction,
        normalized_resource: &ResourceId,
    ) -> PermissionDecision {
        let exact = PermissionRule {
            kind: kind.clone(),
            action: action.clone(),
            resource: normalized_resource.clone(),
        };
        let wildcard = PermissionRule {
            kind: kind.clone(),
            action: action.clone(),
            resource: ResourceId::Any,
        };

        if self.deny_rules.contains(&exact)
            || path_rule_matches(&self.deny_rules, &kind, &action, normalized_resource)
        {
            return PermissionDecision::Deny;
        }
        if self.allow_rules.contains(&exact) {
            return PermissionDecision::Allow;
        }

        if matches!(
            (&kind, &action, normalized_resource),
            (
                PermissionKind::Network,
                PermissionAction::Connect | PermissionAction::Listen,
                ResourceId::Url(_)
            )
        ) {
            // `host:port` is narrower than the bare host rule, so check it first.
            let scoped_rules = [
                network_host_port_rule(kind.clone(), action.clone(), normalized_resource),
                network_host_rule(kind.clone(), action.clone(), normalized_resource),
            ];
            for host_rule in scoped_rules.into_iter().flatten() {
                if self.deny_rules.contains(&host_rule) {
                    return PermissionDecision::Deny;
                }
                if self.allow_rules.contains(&host_rule) {
                    return PermissionDecision::Allow;
                }
            }
        }

        if path_rule_matches(&self.allow_rules, &kind, &action, normalized_resource) {
            return PermissionDecision::Allow;
        }

        if self.deny_rules.contains(&wildcard) {
            return PermissionDecision::Deny;
        }
        if self.allow_rules.contains(&wildcard) {
            return PermissionDecision::Allow;
        }

        PermissionDecision::Allow
    }

    pub fn check_result(
        &self,
        kind: PermissionKind,
        action: PermissionAction,
        resource: ResourceId,
    ) -> Result<(), PermissionError> {
        if self
            .check(kind.clone(), action.clone(), resource.clone())
            .is_allowed()
        {
            Ok(())
        } else {
            Err(PermissionError::Denied {
                kind,
                action,
                resource,
            })
        }
    }
}

fn path_rule_matches(
    rules: &HashSet<PermissionRule>,
    kind: &PermissionKind,
    action: &PermissionAction,
    resource: &ResourceId,
) -> bool {
    let ResourceId::Path(request) = resource else {
        return false;
    };
    rules.iter().any(|rule| {
        rule.kind == *kind
            && rule.action == *action
            && match &rule.resource {
                ResourceId::Path(allowed) => path_is_under(request, allowed),
                _ => false,
            }
    })
}

fn path_is_under(request: &Path, prefix: &Path) -> bool {
    request == prefix || request.starts_with(prefix)
}

fn network_host_rule(
    kind: PermissionKind,
    action: PermissionAction,
    resource: &ResourceId,
) -> Option<PermissionRule> {
    let ResourceId::Url(url) = resource else {
        return None;
    };
    let host = url::Url::parse(url).ok()?.host_str()?.to_string();
    Some(PermissionRule {
        kind,
        action,
        resource: ResourceId::Name(host),
    })
}

/// `--allow-net 127.0.0.1:8080` / `--allow-listen host:port` rules, matched
/// against URL resources by host plus (explicit or scheme-default) port.
/// `--sandbox=strict` derives Landlock TCP ports from the same spelling.
fn network_host_port_rule(
    kind: PermissionKind,
    action: PermissionAction,
    resource: &ResourceId,
) -> Option<PermissionRule> {
    let ResourceId::Url(url) = resource else {
        return None;
    };
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    let port = parsed.port_or_known_default()?;
    Some(PermissionRule {
        kind,
        action,
        resource: ResourceId::Name(format!("{host}:{port}")),
    })
}

fn normalize_resource(resource: ResourceId) -> ResourceId {
    match resource {
        ResourceId::Path(path) => ResourceId::Path(normalize_path(path)),
        other => other,
    }
}

fn normalize_path(path: PathBuf) -> PathBuf {
    let path = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(&path))
            .unwrap_or(path)
    };

    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }

    // Resolve symlinks up to the deepest directory that exists, then apply the rest
    // lexically. `..` after a missing directory must not survive into rule matching:
    // recursive mkdir creates that directory and then follows the `..`.
    let components: Vec<_> = path.components().collect();
    for split in (1..components.len()).rev() {
        let base: PathBuf = components[..split].iter().collect();
        let Ok(mut resolved) = base.canonicalize() else {
            continue;
        };
        for component in &components[split..] {
            match component {
                Component::ParentDir => {
                    resolved.pop();
                }
                Component::CurDir => {}
                other => resolved.push(other),
            }
        }
        return resolved;
    }
    path
}

fn has_path_separator(name: &str) -> bool {
    name.contains(std::path::is_separator)
}

/// Resource for a TCP endpoint. The host must read back unchanged from the URL, so a
/// host containing URL syntax cannot match a rule for a different host.
pub fn tcp_resource(host: &str, port: u16) -> ResourceId {
    let url = if host.contains(':') && !host.starts_with('[') {
        format!("tcp://[{host}]:{port}")
    } else {
        format!("tcp://{host}:{port}")
    };
    if is_plain_host(host) {
        ResourceId::Url(url)
    } else {
        ResourceId::Name(url)
    }
}

/// False when `host` carries URL delimiters that would change which host a URL names.
pub fn is_plain_host(host: &str) -> bool {
    !host.contains(|c: char| c.is_whitespace() || c.is_control() || "/\\?#@%".contains(c))
}

/// First token of a shell command (`ls -la` → `ls`). Used for `--allow-run`.
pub fn process_command_name(command: &str) -> String {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let first = match trimmed.as_bytes()[0] {
        b'"' => trimmed
            .split('"')
            .nth(1)
            .unwrap_or("")
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_string(),
        b'\'' => trimmed
            .split('\'')
            .nth(1)
            .unwrap_or("")
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_string(),
        _ => trimmed.split_whitespace().next().unwrap_or("").to_string(),
    };
    first
}

static SANDBOX_STRICT_ENV: AtomicBool = AtomicBool::new(false);

pub fn set_sandbox_strict_env(enabled: bool) {
    SANDBOX_STRICT_ENV.store(enabled, Ordering::SeqCst);
}

pub fn sandbox_strict_env() -> bool {
    SANDBOX_STRICT_ENV.load(Ordering::SeqCst)
}

#[derive(Serialize)]
struct AuditRecord<'a> {
    ts: String,
    kind: &'a str,
    action: &'a str,
    resource: String,
    decision: &'a str,
}

struct AuditSink {
    file: File,
}

static AUDIT_SINK: Lazy<Mutex<Option<AuditSink>>> = Lazy::new(|| Mutex::new(None));
static CURRENT_AUDIT_PATH: Lazy<RwLock<Option<PathBuf>>> = Lazy::new(|| RwLock::new(None));

pub fn get_audit_log_path() -> Option<PathBuf> {
    CURRENT_AUDIT_PATH.read().ok().and_then(|p| p.clone())
}

pub fn set_audit_log_path(path: Option<PathBuf>) -> Result<(), String> {
    let mut sink = AUDIT_SINK
        .lock()
        .map_err(|_| "audit log lock poisoned".to_string())?;
    if let Ok(mut lock) = CURRENT_AUDIT_PATH.write() {
        *lock = path.clone();
    }
    match path {
        Some(path) => {
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        format!(
                            "failed to create audit log directory {}: {e}",
                            parent.display()
                        )
                    })?;
                }
            }
            let file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .map_err(|e| format!("failed to open audit log {}: {e}", path.display()))?;
            *sink = Some(AuditSink { file });
        }
        None => {
            *sink = None;
        }
    }
    Ok(())
}

fn write_audit_record(
    kind: &PermissionKind,
    action: &PermissionAction,
    resource: &ResourceId,
    decision: PermissionDecision,
) {
    let Ok(mut sink) = AUDIT_SINK.lock() else {
        return;
    };
    let Some(sink) = sink.as_mut() else {
        return;
    };
    let record = AuditRecord {
        ts: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        kind: kind.as_str(),
        action: action.as_str(),
        resource: resource.display_for_audit(),
        decision: decision.as_str(),
    };
    if let Ok(line) = serde_json::to_string(&record) {
        let _ = writeln!(sink.file, "{line}");
        let _ = sink.file.flush();
    }
}

pub fn record_tool_call_audit(tool_name: &str, is_allowed: bool) {
    let kind = PermissionKind::Process;
    let action = PermissionAction::Execute;
    let resource = ResourceId::Name(format!("tool:{tool_name}"));
    let decision = if is_allowed {
        PermissionDecision::Allow
    } else {
        PermissionDecision::Deny
    };
    write_audit_record(&kind, &action, &resource, decision);
}

static DETERMINISTIC_SEED: Lazy<RwLock<Option<u64>>> = Lazy::new(|| RwLock::new(None));
static FROZEN_TIME_MS: Lazy<RwLock<Option<i64>>> = Lazy::new(|| RwLock::new(None));

pub fn set_deterministic_seed(seed: Option<u64>) {
    if let Ok(mut lock) = DETERMINISTIC_SEED.write() {
        *lock = seed;
    }
}

pub fn get_deterministic_seed() -> Option<u64> {
    DETERMINISTIC_SEED.read().ok().and_then(|lock| *lock)
}

pub fn set_frozen_time_ms(time_ms: Option<i64>) {
    if let Ok(mut lock) = FROZEN_TIME_MS.write() {
        *lock = time_ms;
    }
}

pub fn get_frozen_time_ms() -> Option<i64> {
    FROZEN_TIME_MS.read().ok().and_then(|lock| *lock)
}

pub fn parse_time_spec(spec: &str) -> Result<i64, String> {
    let trimmed = spec.trim();
    if let Ok(ts) = trimmed.parse::<i64>() {
        return Ok(ts);
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed) {
        return Ok(dt.timestamp_millis());
    }
    if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S") {
        return Ok(dt.and_utc().timestamp_millis());
    }
    if let Ok(d) = chrono::NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        return Ok(d.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp_millis());
    }
    Err(format!(
        "invalid time specification '{spec}', expected integer millis or RFC3339/ISO string"
    ))
}

pub fn reset_runtime_permission_state() {
    set_sandbox_strict_env(false);
    let _ = set_audit_log_path(None);
    set_deterministic_seed(None);
    set_frozen_time_ms(None);
    HAS_RESTRICTIONS.store(false, Ordering::SeqCst);
}

pub static HAS_RESTRICTIONS: AtomicBool = AtomicBool::new(false);

/// Fast path for permission checks (RSI): skip broker lock when unrestricted.
#[inline(always)]
pub fn has_restrictions() -> bool {
    HAS_RESTRICTIONS.load(Ordering::Relaxed)
}

pub static GLOBAL_RESOURCE_BROKER: Lazy<RwLock<ResourceBroker>> =
    Lazy::new(|| RwLock::new(ResourceBroker::default()));

pub fn global_resource_broker() -> &'static RwLock<ResourceBroker> {
    &GLOBAL_RESOURCE_BROKER
}

pub fn check_global_permission(
    kind: PermissionKind,
    action: PermissionAction,
    resource: ResourceId,
) -> Result<(), PermissionError> {
    if !has_restrictions() {
        return Ok(());
    }
    let broker = GLOBAL_RESOURCE_BROKER
        .read()
        .expect("resource broker lock poisoned");
    if kind == PermissionKind::FileSystem && names_process_environment(&resource) {
        broker.check_result(
            PermissionKind::Environment,
            PermissionAction::Read,
            ResourceId::Any,
        )?;
    }
    broker.check_result(kind, action, resource)
}

/// `/proc/<pid>/environ` holds every environment variable, so reading it needs access to
/// all of them on top of access to the file.
fn names_process_environment(resource: &ResourceId) -> bool {
    let ResourceId::Path(path) = resource else {
        return false;
    };
    // Resolving the path is only worth it when it can end up there.
    path.file_name().is_some_and(|name| name == "environ")
        && normalize_path(path.clone()).starts_with("/proc")
}

/// Check a filesystem path and report denials as the text JavaScript sees.
pub fn check_path(action: PermissionAction, path: &Path) -> Result<(), String> {
    check_global_permission(
        PermissionKind::FileSystem,
        action,
        ResourceId::Path(path.to_path_buf()),
    )
    .map_err(|error| error.to_string())
}

/// `amber:wasm` addresses and `amber:ffi` memory access.
pub fn check_raw_memory() -> Result<(), PermissionError> {
    check_global_permission(
        PermissionKind::Native,
        PermissionAction::RawMemory,
        ResourceId::Any,
    )
}

/// How a library argument is matched: files by path, bare names as the linker sees them.
pub fn native_library_resource(library: &str) -> ResourceId {
    if has_path_separator(library) {
        ResourceId::Path(PathBuf::from(library))
    } else {
        ResourceId::Name(library.to_string())
    }
}

/// Name that `--allow-ffi` uses for `dlopen(null)`, the running executable.
pub const FFI_SELF: &str = "self";

/// Check a library before it is loaded and return what to pass to the loader. Path
/// arguments come back resolved, so the file that was checked is the file that loads.
pub fn authorize_ffi_library(library: Option<&str>) -> Result<Option<String>, PermissionError> {
    match library {
        Some(library) if has_path_separator(library) => authorize_native_addon(library).map(Some),
        name => {
            check_global_permission(
                PermissionKind::Native,
                PermissionAction::Load,
                ResourceId::Name(name.unwrap_or(FFI_SELF).to_string()),
            )?;
            Ok(name.map(str::to_string))
        }
    }
}

/// Like [`authorize_ffi_library`], for `process.dlopen`, whose argument is always a file.
pub fn authorize_native_addon(filename: &str) -> Result<String, PermissionError> {
    if !has_restrictions() {
        return Ok(filename.to_string());
    }
    let path = normalize_path(PathBuf::from(filename));
    let resource = ResourceId::Path(path.clone());
    check_global_permission(
        PermissionKind::Native,
        PermissionAction::Load,
        resource.clone(),
    )?;
    path.into_os_string()
        .into_string()
        .map_err(|_| PermissionError::Denied {
            kind: PermissionKind::Native,
            action: PermissionAction::Load,
            resource,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_components_after_a_missing_directory_are_resolved() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("allowed")).unwrap();
        let mut broker = ResourceBroker::default();
        broker.deny_all();
        broker.allow(
            PermissionKind::FileSystem,
            PermissionAction::Write,
            ResourceId::Path(root.join("allowed")),
        );
        let decide = |path: &str| {
            broker.decide(
                PermissionKind::FileSystem,
                PermissionAction::Write,
                &normalize_resource(ResourceId::Path(root.join(path))),
            )
        };
        assert_eq!(decide("allowed/new/deep/file"), PermissionDecision::Allow);
        assert_eq!(decide("allowed/new/../file"), PermissionDecision::Allow);
        assert_eq!(decide("allowed/new/../../file"), PermissionDecision::Deny);
    }

    #[test]
    fn deny_run_covers_signals_and_native_code() {
        let mut broker = ResourceBroker::default();
        broker.deny_run();
        for (kind, action) in [
            (PermissionKind::Process, PermissionAction::Execute),
            (PermissionKind::Process, PermissionAction::Signal),
            (PermissionKind::Native, PermissionAction::Load),
            (PermissionKind::Native, PermissionAction::RawMemory),
        ] {
            assert_eq!(
                broker.decide(kind, action, &ResourceId::Any),
                PermissionDecision::Deny
            );
        }
        assert_eq!(
            broker.decide(
                PermissionKind::FileSystem,
                PermissionAction::Read,
                &ResourceId::Any
            ),
            PermissionDecision::Allow
        );
    }

    #[test]
    fn tcp_resource_does_not_match_a_rule_for_another_host() {
        let mut broker = ResourceBroker::default();
        broker.deny_all();
        for host in ["allowed.test", "[::1]"] {
            broker.allow(
                PermissionKind::Network,
                PermissionAction::Connect,
                ResourceId::Name(host.to_string()),
            );
        }
        let decide = |host: &str| {
            broker.decide(
                PermissionKind::Network,
                PermissionAction::Connect,
                &tcp_resource(host, 80),
            )
        };
        assert_eq!(decide("allowed.test"), PermissionDecision::Allow);
        assert_eq!(decide("::1"), PermissionDecision::Allow);
        assert_eq!(decide("other.test"), PermissionDecision::Deny);
        assert_eq!(decide("allowed.test#.other.test"), PermissionDecision::Deny);
        assert_eq!(decide("allowed.test/other"), PermissionDecision::Deny);
        assert_eq!(decide("x@allowed.test"), PermissionDecision::Deny);
    }

    #[test]
    fn process_command_name_uses_argv0() {
        assert_eq!(process_command_name("ls -la"), "ls");
        assert_eq!(process_command_name("  /usr/bin/echo hi"), "/usr/bin/echo");
        assert_eq!(process_command_name(r#""ls" -la"#), "ls");
    }

    #[test]
    fn path_prefix_allow_beats_wildcard_deny() {
        let mut broker = ResourceBroker::default();
        broker.deny_all();
        let root = std::env::temp_dir().join("amberjs-jail-prefix");
        let _ = std::fs::create_dir_all(root.join("child"));
        broker.allow(
            PermissionKind::FileSystem,
            PermissionAction::Read,
            ResourceId::Path(root.clone()),
        );

        assert_eq!(
            broker.decide(
                PermissionKind::FileSystem,
                PermissionAction::Read,
                &normalize_resource(ResourceId::Path(root.join("child/file.txt"))),
            ),
            PermissionDecision::Allow
        );
        assert_eq!(
            broker.decide(
                PermissionKind::FileSystem,
                PermissionAction::Read,
                &normalize_resource(ResourceId::Path(std::env::temp_dir().join("outside.txt"))),
            ),
            PermissionDecision::Deny
        );
    }

    #[test]
    fn host_port_allow_matches_url_with_that_port_only() {
        let mut broker = ResourceBroker::default();
        broker.deny_all();
        broker.allow(
            PermissionKind::Network,
            PermissionAction::Connect,
            ResourceId::Name("127.0.0.1:8080".to_string()),
        );
        broker.allow(
            PermissionKind::Network,
            PermissionAction::Connect,
            ResourceId::Name("example.com:443".to_string()),
        );
        let decide = |url: &str| {
            broker.decide(
                PermissionKind::Network,
                PermissionAction::Connect,
                &ResourceId::Url(url.to_string()),
            )
        };
        assert_eq!(decide("tcp://127.0.0.1:8080"), PermissionDecision::Allow);
        assert_eq!(decide("tcp://127.0.0.1:9090"), PermissionDecision::Deny);
        assert_eq!(
            decide("https://example.com/path"),
            PermissionDecision::Allow
        );
        assert_eq!(decide("http://example.com/path"), PermissionDecision::Deny);
    }
}
