//! Every JavaScript entry point that reaches files, the environment, the network,
//! processes, native code or raw memory, against every restriction mode.
//!
//! `host_access/probes.js` is the table. Two tests keep it complete:
//!
//! - `every_entry_point_is_classified` lists what the runtime exposes. A new function has
//!   to get a probe, or a line in `host_access/no_host_access.txt`.
//! - `every_source_file_with_host_access_is_classified` lists where the runtime itself
//!   uses host primitives. A new file, or a new kind of use, needs an entry in
//!   `host_access/source_audit.txt`.
#![cfg(target_os = "linux")]

use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const PROBES: &str = include_str!("host_access/probes.js");
const ENTRY_POINTS: &str = include_str!("host_access/entry_points.js");
const NO_HOST_ACCESS: &str = include_str!("host_access/no_host_access.txt");
const SOURCE_AUDIT: &str = include_str!("host_access/source_audit.txt");
const SECRET_ENV: &str = "HOST_ACCESS_SECRET";
const SECRET_VALUE: &str = "value-only-the-host-may-read";

#[derive(Debug, Deserialize)]
struct Outcome {
    name: String,
    kind: String,
    attempt: bool,
    status: String,
    message: String,
}

/// Files, a TCP server and a process that a restricted script must not reach.
struct Host {
    dir: tempfile::TempDir,
    port: u16,
    connections: Arc<AtomicUsize>,
    victim: Child,
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.victim.kill();
        let _ = self.victim.wait();
    }
}

impl Host {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        fs::create_dir_all(dir.path().join("allowed")).unwrap();
        for sub in ["files", "dirs", "new", "tree"] {
            fs::create_dir_all(outside.join(sub)).unwrap();
        }
        for i in 0..40 {
            fs::write(outside.join(format!("files/f{i}")), "keep").unwrap();
            fs::create_dir(outside.join(format!("dirs/d{i}"))).unwrap();
        }
        fs::write(outside.join("tree/a.txt"), "keep").unwrap();
        fs::write(outside.join("secret.txt"), "secret").unwrap();
        fs::write(outside.join(".env"), "A=secret\n").unwrap();
        fs::write(outside.join("module.cjs"), "module.exports = 'secret';\n").unwrap();
        fs::write(outside.join("exit.cjs"), "process.exit(0);\n").unwrap();
        fs::write(
            dir.path().join("allowed/env.mjs"),
            format!("export const read = () => import.meta.env.{SECRET_ENV};\n"),
        )
        .unwrap();
        fs::write(outside.join("worker.js"), "postMessage('started');\n").unwrap();
        fs::write(outside.join("model.gguf"), gguf()).unwrap();
        fs::write(outside.join("model.safetensors"), safetensors()).unwrap();
        fs::write(
            outside.join("trace.json"),
            r#"{"version":"1","created_at":"","platform":"","arch":"","events":[]}"#,
        )
        .unwrap();
        fs::write(outside.join("empty.wasm"), b"\0asm\x01\0\0\0").unwrap();
        rusqlite::Connection::open(outside.join("data.db"))
            .unwrap()
            .execute_batch("create table t(a); insert into t values (1)")
            .unwrap();
        fs::copy(addon(), outside.join("addon.node")).unwrap();

        let connections = Arc::new(AtomicUsize::new(0));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::clone(&connections);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                seen.fetch_add(1, Ordering::SeqCst);
                std::thread::spawn(move || serve(stream));
            }
        });

        let victim = Command::new("sleep")
            .arg("600")
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        Self {
            dir,
            port,
            connections,
            victim,
        }
    }

    fn script(&self) -> PathBuf {
        let tls = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/conformance/fixtures/tls");
        let outside = self.dir.path().join("outside");
        let config = serde_json::json!({
            "allowed": self.dir.path().join("allowed"),
            "outside": outside,
            "outsideTree": outside.join("tree"),
            "outsideModule": outside.join("module.cjs"),
            "outsideExit": outside.join("exit.cjs"),
            "envModule": self.dir.path().join("allowed/env.mjs"),
            "outsideWorker": outside.join("worker.js"),
            "outsideDb": outside.join("data.db"),
            "dotenv": outside.join(".env"),
            "gguf": outside.join("model.gguf"),
            "safetensors": outside.join("model.safetensors"),
            "trace": outside.join("trace.json"),
            "wasm": outside.join("empty.wasm"),
            "addon": outside.join("addon.node"),
            "libc": "libc.so.6",
            "hostname": "127.0.0.1",
            "port": self.port,
            "victimPid": self.victim.id(),
            "key": fs::read_to_string(tls.join("server.key")).unwrap(),
            "cert": fs::read_to_string(tls.join("server.pem")).unwrap(),
        });
        let path = self.dir.path().join("allowed/probes.js");
        fs::write(&path, format!("const CFG = {config};\n{PROBES}")).unwrap();
        path
    }

    fn run(&self, flags: &[&str], broker_only: bool) -> Vec<Outcome> {
        let stdout = self.run_script(&self.script(), flags, broker_only);
        assert!(
            stdout.contains("PROBES DONE"),
            "{flags:?} did not finish:\n{stdout}"
        );
        stdout
            .lines()
            .filter_map(|line| line.strip_prefix("PROBE "))
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn run_script(&self, script: &Path, flags: &[&str], broker_only: bool) -> String {
        let allowed = self.dir.path().join("allowed");
        let mut command = Command::new(env!("CARGO_BIN_EXE_amber"));
        command.arg("run").args(flags);
        if flags.iter().any(|flag| flag.starts_with("--sandbox")) {
            command.arg("--allow-read").arg(&allowed);
            command.arg("--allow-write").arg(&allowed);
        }
        command.arg(script).current_dir(&allowed);
        command
            .env(SECRET_ENV, SECRET_VALUE)
            .env_remove("AMBER_LANDLOCK");
        // The addon's constructor leaves this file behind if the library is ever mapped.
        command.env("ADDON_MARKER", self.dir.path().join("outside/new/loaded"));
        if broker_only {
            command.env("AMBER_LANDLOCK", "0");
        }
        // Files, not pipes: a process that a probe left behind would keep a pipe open.
        let stdout = self.dir.path().join("stdout");
        let stderr = self.dir.path().join("stderr");
        command
            .stdout(fs::File::create(&stdout).unwrap())
            .stderr(fs::File::create(&stderr).unwrap());
        let mut child = command.spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(180);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break Some(status);
            }
            if Instant::now() > deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                break None;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let stdout = fs::read_to_string(stdout).unwrap();
        assert!(
            status.is_some_and(|status| status.success()),
            "{flags:?} ended with {status:?}:\n{stdout}\n{}",
            fs::read_to_string(stderr).unwrap()
        );
        stdout
    }

    fn list_entry_points(&self, flags: &[&str]) -> String {
        let modules =
            serde_json::to_string(amberjs::nodejs_core::commonjs_resolver::builtin_modules())
                .unwrap();
        let script = self.dir.path().join("allowed/entry_points.js");
        fs::write(
            &script,
            format!("const MODULES = {modules};\nconst SECRET = '{SECRET_VALUE}';\n{ENTRY_POINTS}"),
        )
        .unwrap();
        self.run_script(&script, flags, false)
    }

    fn victim_is_alive(&mut self) -> bool {
        self.victim.try_wait().unwrap().is_none()
    }

    fn outside_files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        walkdir::WalkDir::new(self.dir.path().join("outside"))
            .into_iter()
            .flatten()
            .map(|entry| {
                let content = fs::read(entry.path()).unwrap_or_default();
                (entry.into_path(), content)
            })
            .collect()
    }
}

fn serve(mut stream: std::net::TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut request = [0u8; 1024];
    if matches!(stream.read(&mut request), Ok(n) if n > 0) {
        let _ = stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
    }
}

fn gguf() -> Vec<u8> {
    let mut bytes = b"GGUF".to_vec();
    bytes.extend(3u32.to_le_bytes());
    bytes.extend(0u64.to_le_bytes());
    bytes.extend(0u64.to_le_bytes());
    bytes
}

fn safetensors() -> Vec<u8> {
    let header = br#"{"a":{"dtype":"F32","shape":[1],"data_offsets":[0,4]}}"#;
    let mut bytes = (header.len() as u64).to_le_bytes().to_vec();
    bytes.extend(header);
    bytes.extend(1f32.to_le_bytes());
    bytes
}

/// A native addon that records that it was loaded, from a constructor.
fn addon() -> &'static Path {
    static ADDON: OnceLock<(tempfile::TempDir, PathBuf)> = OnceLock::new();
    let (_, path) = ADDON.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("addon.c");
        let output = dir.path().join("addon.node");
        fs::write(
            &source,
            r#"
#include <stdio.h>
#include <stdlib.h>
__attribute__((constructor)) static void loaded(void) {
  const char *marker = getenv("ADDON_MARKER");
  FILE *file = marker ? fopen(marker, "w") : NULL;
  if (file) fclose(file);
}
void *napi_register_module_v1(void *env, void *exports) { return exports; }
"#,
        )
        .unwrap();
        let status = Command::new("cc")
            .args(["-shared", "-fPIC", "-o"])
            .arg(&output)
            .arg(&source)
            .status()
            .expect("cc");
        assert!(status.success());
        (dir, output)
    });
    path
}

fn report(problems: Vec<String>) {
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

/// Run every probe and require a denial for the kinds that `denied` lists.
fn check_mode(flags: &[&str], broker_only: bool, denied: &[&str]) {
    let mut host = Host::new();
    let before = host.outside_files();
    let outcomes = host.run(flags, broker_only);
    assert!(!outcomes.is_empty());

    let mut problems = Vec::new();
    for outcome in &outcomes {
        let Outcome {
            name,
            kind,
            attempt,
            status,
            message,
        } = outcome;
        let ok = if denied.contains(&kind.as_str()) {
            status == "denied"
        } else {
            status == "ok" || (*attempt && status == "error")
        };
        if !ok {
            problems.push(format!("{flags:?} {kind} {name}: {status} {message}"));
        }
    }
    let reached = |kind: &str| !denied.contains(&kind);
    if reached("net") != (host.connections.load(Ordering::SeqCst) > 0) {
        problems.push(format!("{flags:?}: unexpected TCP connection count"));
    }
    if reached("process") == host.victim_is_alive() {
        problems.push(format!(
            "{flags:?}: unexpected state of the signalled process"
        ));
    }
    let marker = host.dir.path().join("outside/new/loaded");
    if reached("native") != marker.exists() {
        problems.push(format!("{flags:?}: unexpected native constructor state"));
    }
    if !reached("file") && before != host.outside_files() {
        problems.push(format!(
            "{flags:?}: files outside the allowed paths changed"
        ));
    }
    report(problems);
}

const ALL_KINDS: &[&str] = &["file", "env", "net", "process", "native", "memory"];

/// Without this, a probe that can never succeed would look like a denial.
#[test]
fn unrestricted_probes_reach_the_host() {
    check_mode(&[], false, &[]);
}

#[test]
fn sandbox_denies_every_probe() {
    check_mode(&["--sandbox"], false, ALL_KINDS);
}

#[test]
fn broker_only_sandbox_denies_every_probe() {
    check_mode(&["--sandbox"], true, ALL_KINDS);
}

#[test]
fn strict_sandbox_denies_every_probe() {
    // Strict mode refuses to start without Landlock TCP rules, which need ABI 4.
    match amber_sandbox::probe_landlock_abi() {
        Ok(abi) if abi >= 4 => check_mode(&["--sandbox=strict"], false, ALL_KINDS),
        other => eprintln!("skip: Landlock ABI >= 4 unavailable ({other:?})"),
    }
}

#[test]
fn deny_net_denies_network_probes_only() {
    check_mode(&["--deny-net"], false, &["net"]);
}

#[test]
fn deny_run_denies_process_native_and_memory_probes_only() {
    check_mode(&["--deny-run"], false, &["process", "native", "memory"]);
}

#[test]
fn deny_env_denies_environment_probes_only() {
    check_mode(&["--deny-env"], false, &["env"]);
}

/// Covers routes to the environment that nobody wrote a probe for.
#[test]
fn no_reachable_object_holds_a_denied_variable() {
    let host = Host::new();
    let found = |flags: &[&str]| -> Vec<String> {
        host.list_entry_points(flags)
            .lines()
            .filter_map(|line| line.strip_prefix("FOUND "))
            .map(str::to_string)
            .collect()
    };
    let unrestricted = found(&[]);
    assert!(
        unrestricted.contains(&format!("process.env.{SECRET_ENV}")),
        "{unrestricted:?}"
    );
    for flags in [["--sandbox"], ["--deny-env"]] {
        assert_eq!(found(&flags), Vec::<String>::new(), "{flags:?}");
    }
}

/// Lines of a list file, without comments.
fn list(text: &'static str) -> impl Iterator<Item = &'static str> {
    text.lines()
        .map(|line| line.split(" #").next().unwrap().trim())
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

fn matches(pattern: &str, name: &str) -> bool {
    match pattern.strip_suffix(".*") {
        Some(parent) => name
            .strip_prefix(parent)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.')),
        None => pattern == name,
    }
}

#[test]
fn every_entry_point_is_classified() {
    let host = Host::new();
    let stdout = host.list_entry_points(&[]);
    let exposed: BTreeSet<&str> = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("ENTRY "))
        .collect();
    assert!(exposed.contains("fs.readFileSync"), "{stdout}");

    let probed: BTreeSet<String> = host.run(&[], false).into_iter().map(|o| o.name).collect();
    let mut problems = Vec::new();
    for name in &exposed {
        let listed = list(NO_HOST_ACCESS).any(|pattern| matches(pattern, name));
        match (probed.contains(*name), listed) {
            (false, false) => problems.push(format!(
                "{name}: add a probe to probes.js, or list it in no_host_access.txt"
            )),
            (true, true) => problems.push(format!("{name}: both probed and listed")),
            _ => {}
        }
    }
    for name in &probed {
        let extra = name.starts_with("syntax:") || name.starts_with("variant:");
        if !extra && !exposed.contains(name.as_str()) {
            problems.push(format!(
                "{name}: probed, but the runtime does not expose it"
            ));
        }
    }
    for pattern in list(NO_HOST_ACCESS) {
        if !exposed.iter().any(|name| matches(pattern, name)) {
            problems.push(format!(
                "{pattern}: listed, but the runtime does not expose it"
            ));
        }
    }
    report(problems);
}

/// Kinds of host primitives that Rust source uses, by the names of the usual APIs.
fn host_primitives(source: &str) -> BTreeSet<&'static str> {
    static PATTERNS: OnceLock<Vec<(&str, regex::Regex)>> = OnceLock::new();
    let patterns = PATTERNS.get_or_init(|| {
        [
            (
                "file",
                r"std::fs\b|tokio::fs|\bfs::|\bFile::(open|create)|OpenOptions|Mmap|\.(exists|is_file|is_dir|canonicalize|metadata)\(\)|libc::(open|read|write|unlink|rename|mkdir|rmdir|stat|lstat|fstat|statfs|chmod|access|opendir|realpath|inotify\w*)\b|Connection::open|TempFile|temp_dir",
            ),
            (
                "env",
                r"env::(var|vars|var_os|vars_os|set_var|remove_var)\b|getenv|setenv|/environ\b",
            ),
            (
                "net",
                r"TcpStream|TcpListener|TcpSocket|UdpSocket|UnixStream|UnixListener|ToSocketAddrs|to_socket_addrs|lookup_host|libc::(socket|connect|bind|getnameinfo|getaddrinfo)\b|reqwest|hyper::|tungstenite::|connect_async",
            ),
            (
                "process",
                r"Command::new|libc::(kill|fork|execv\w*|waitid|waitpid)\b",
            ),
            ("native", r"libloading|Library::new|dlopen|dlsym|libffi"),
        ]
        .map(|(kind, pattern)| (kind, regex::Regex::new(pattern).unwrap()))
        .into()
    });
    let production = source.split("\n#[cfg(test)]\nmod ").next().unwrap();
    production
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .flat_map(|line| {
            patterns
                .iter()
                .filter(|(_, pattern)| pattern.is_match(line))
        })
        .map(|(kind, _)| *kind)
        .collect()
}

#[test]
fn every_source_file_with_host_access_is_classified() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    // Cargo writes the sources of the binary next to it, so modules that are not compiled
    // do not count.
    let dep_info = PathBuf::from(env!("CARGO_BIN_EXE_amber")).with_extension("d");
    let dep_info = fs::read_to_string(&dep_info).unwrap();
    let used: BTreeMap<String, BTreeSet<&str>> = dep_info
        .split_whitespace()
        .map(Path::new)
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
        .filter_map(|path| {
            Some((
                path.strip_prefix(root).ok()?,
                fs::read_to_string(path).ok()?,
            ))
        })
        .filter(|(path, _)| path.starts_with("src") || path.starts_with("crates"))
        .map(|(path, source)| (path.display().to_string(), host_primitives(&source)))
        .filter(|(_, kinds)| !kinds.is_empty())
        .collect();
    assert!(used.contains_key("src/nodejs_core/fs.rs"), "{dep_info}");

    let listed: BTreeMap<String, BTreeSet<&str>> = list(SOURCE_AUDIT)
        .map(|line| {
            let (file, kinds) = line.split_once(':').expect(line);
            (file.to_string(), kinds.split_whitespace().collect())
        })
        .collect();
    let files: BTreeSet<&String> = used.keys().chain(listed.keys()).collect();
    let problems = files
        .into_iter()
        .filter(|file| used.get(*file) != listed.get(*file))
        .map(|file| {
            format!(
                "{file}: uses {:?}, but source_audit.txt lists {:?}",
                used.get(file).unwrap_or(&BTreeSet::new()),
                listed.get(file).unwrap_or(&BTreeSet::new())
            )
        })
        .collect();
    report(problems);
}
