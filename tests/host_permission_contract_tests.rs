//! What `--allow-net`, `--allow-ffi` and path rules let through, and how `amber:wasm`
//! checks raw addresses. tests/host_access_matrix_tests.rs covers what is denied.
#![cfg(target_os = "linux")]

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

struct Workspace(tempfile::TempDir);

impl Workspace {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("allowed")).unwrap();
        fs::create_dir(dir.path().join("outside")).unwrap();
        Self(dir)
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.0.path().join(relative)
    }

    fn command(&self, flags: &[&str], script: &str) -> Command {
        let file = self.path("allowed/main.js");
        fs::write(&file, script).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_amber"));
        command
            .arg("run")
            .args(flags)
            .arg(file)
            .current_dir(self.path("allowed"))
            .stdin(Stdio::null());
        command
    }

    /// Run in the sandbox with read and write access to `allowed`.
    fn sandboxed(&self, flags: &[&str], script: &str) -> Command {
        let allowed = self.path("allowed");
        let allowed = allowed.to_str().unwrap();
        let mut all = vec![
            "--sandbox",
            "--allow-read",
            allowed,
            "--allow-write",
            allowed,
        ];
        all.extend(flags);
        self.command(&all, script)
    }

    /// Compile a shared library that also is a Node-API addon.
    fn library(&self, relative: &str) -> PathBuf {
        let source = self.path("library.c");
        let output = self.path(relative);
        fs::write(
            &source,
            "int answer(void) { return 42; }\n\
             void *napi_register_module_v1(void *env, void *exports) { return exports; }\n",
        )
        .unwrap();
        let status = Command::new("cc")
            .args(["-shared", "-fPIC", "-o"])
            .arg(&output)
            .arg(&source)
            .status()
            .expect("cc");
        assert!(status.success());
        output
    }
}

fn stdout(output: Output) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{:?}\n{stdout}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    stdout
}

fn run(mut command: Command) -> String {
    stdout(command.output().unwrap())
}

/// Prints `<label>: ok` or `<label>: <error message>`.
const ATTEMPT: &str = r#"
const attempt = (label, run) => {
  try {
    run();
    console.log(`${label}: ok`);
  } catch (error) {
    console.log(`${label}: ${error.message}`);
  }
};
"#;

fn has_line(output: &str, line: &str) -> bool {
    output.lines().any(|candidate| candidate == line)
}

fn assert_lines(output: &str, lines: &[&str]) {
    for line in lines {
        assert!(has_line(output, line), "missing {line:?} in:\n{output}");
    }
}

fn assert_denied(output: &str, label: &str) {
    assert!(
        output
            .lines()
            .any(|line| line.starts_with(&format!("{label}: "))
                && line.contains("permission denied")),
        "{label} was not denied in:\n{output}"
    );
}

#[test]
fn allow_net_lets_sockets_reach_only_the_listed_address() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut request = [0u8; 4];
            stream.read_exact(&mut request).unwrap();
            stream.write_all(b"pong").unwrap();
        }
    });
    let workspace = Workspace::new();
    let script = format!(
        r#"
const {{ connect }} = require('amber:sockets');
(async () => {{
  const socket = connect({{ hostname: '127.0.0.1', port: {port} }});
  await socket.opened;
  const writer = socket.writable.getWriter();
  await writer.write(new TextEncoder().encode('ping'));
  const {{ value }} = await socket.readable.getReader().read();
  console.log(new TextDecoder().decode(value));
  try {{
    await connect({{ hostname: '127.0.0.1', port: {port} === 1 ? 2 : 1 }}).opened;
    console.log('other: ok');
  }} catch (error) {{
    console.log(`other: ${{error.message}}`);
  }}
  process.exit(0);
}})();
"#
    );
    let output = run(workspace.sandboxed(&["--allow-net", &format!("127.0.0.1:{port}")], &script));
    assert_lines(&output, &["pong"]);
    assert_denied(&output, "other");
}

fn native_script(library: &Path, addon: &Path) -> String {
    format!(
        r#"{ATTEMPT}
const {{ dlopen }} = require('amber:ffi');
const symbols = {{ answer: {{ args: [], returns: 'i32' }} }};
attempt('ffi', () => {{
  if (dlopen('{}', {{ symbols }}).symbols.answer() !== 42) throw new Error('wrong answer');
}});
attempt('addon', () => process.dlopen({{ exports: {{}} }}, '{}'));
attempt('self', () => dlopen(null, {{ symbols: {{ getpid: {{ args: [], returns: 'i32' }} }} }}));
"#,
        library.display(),
        addon.display()
    )
}

#[test]
fn allow_ffi_loads_only_the_listed_library() {
    let workspace = Workspace::new();
    let library = workspace.library("outside/first.so");
    let addon = workspace.library("allowed/second.node");
    let script = native_script(&library, &addon);

    let output = run(workspace.sandboxed(&["--allow-ffi", library.to_str().unwrap()], &script));
    assert_lines(&output, &["ffi: ok"]);
    assert_denied(&output, "addon");
    assert_denied(&output, "self");

    let output = run(workspace.sandboxed(&["--allow-ffi", addon.to_str().unwrap()], &script));
    assert_lines(&output, &["addon: ok"]);
    assert_denied(&output, "ffi");

    let output = run(workspace.sandboxed(&["--allow-ffi", "self"], &script));
    assert_lines(&output, &["self: ok"]);
    assert_denied(&output, "ffi");
    assert_denied(&output, "addon");
}

#[test]
fn allow_ffi_overrides_deny_run_for_the_listed_library() {
    let workspace = Workspace::new();
    let library = workspace.library("outside/first.so");
    let addon = workspace.library("allowed/second.node");
    let script = native_script(&library, &addon);
    let flags = ["--deny-run", "--allow-ffi", library.to_str().unwrap()];
    let output = run(workspace.command(&flags, &script));
    assert_lines(&output, &["ffi: ok"]);
    assert_denied(&output, "addon");
}

#[test]
fn policy_file_allows_libraries_relative_to_itself() {
    let workspace = Workspace::new();
    let library = workspace.library("outside/first.so");
    let addon = workspace.library("allowed/second.node");
    let policy = workspace.path("outside/policy.json");
    fs::write(
        &policy,
        r#"{ "permissions": { "allow_ffi": ["./first.so"] } }"#,
    )
    .unwrap();
    let output = run(workspace.sandboxed(
        &["--policy", policy.to_str().unwrap()],
        &native_script(&library, &addon),
    ));
    assert_lines(&output, &["ffi: ok"]);
    assert_denied(&output, "addon");
}

#[test]
fn raw_pointers_stay_denied_when_a_library_is_allowed() {
    let workspace = Workspace::new();
    let script = format!(
        "{ATTEMPT}
attempt('ffi', () => require('amber:ffi').ptr(new Uint8Array(8)));
attempt('wasm', () => require('amber:wasm').ptr(new Uint8Array(8)));
"
    );
    let output = run(workspace.sandboxed(&["--allow-ffi", "self"], &script));
    assert_denied(&output, "ffi");
    assert_denied(&output, "wasm");
}

#[test]
fn sandbox_can_signal_itself_and_its_own_children() {
    let workspace = Workspace::new();
    fs::write(
        workspace.path("allowed/child.js"),
        "setInterval(() => {}, 1000);\n",
    )
    .unwrap();
    let script = format!(
        "{ATTEMPT}
const child = require('child_process').fork('./child.js');
attempt('self', () => process.kill(process.pid, 0));
attempt('child', () => process.kill(child.pid, 'SIGTERM'));
attempt('parent', () => process.kill({}, 0));
child.on('exit', () => {{
  attempt('reaped', () => process.kill(child.pid, 0));
  process.exit(0);
}});
",
        std::process::id()
    );
    let output = run(workspace.sandboxed(&["--allow-run", "./child.js"], &script));
    assert_lines(&output, &["self: ok", "child: ok"]);
    assert_denied(&output, "parent");
    assert!(!has_line(&output, "reaped: ok"), "{output}");
}

#[test]
fn storage_works_inside_the_allowed_paths() {
    let workspace = Workspace::new();
    let script = format!(
        r#"{ATTEMPT}
const {{ Database }} = require('amber:db');
const {{ KVStore }} = require('amber:kv');
const db = new Database('./main.db');
attempt('write', () => db.exec("create table t(a); insert into t values (1)"));
attempt('attach', () => db.exec("attach './other.db' as other; create table other.t(a)"));
attempt('attach memory', () => db.exec("attach ':memory:' as scratch"));
attempt('detach', () => db.exec('detach other; detach scratch'));
attempt('vacuum', () => db.exec('vacuum'));
attempt('vacuum into', () => db.exec("vacuum into './copy.db'"));
attempt('sort', () => db.query('select a from t order by a desc'));
attempt('kv', () => {{
  const store = KVStore.open('./data.kv');
  store.set('a', 1);
  store.flush();
  store.close();
}});
"#
    );
    let output = run(workspace.sandboxed(&[], &script));
    assert_lines(
        &output,
        &[
            "write: ok",
            "attach: ok",
            "attach memory: ok",
            "detach: ok",
            "vacuum: ok",
            "vacuum into: ok",
            "sort: ok",
            "kv: ok",
        ],
    );
    for file in ["main.db", "other.db", "copy.db", "data.kv"] {
        assert!(workspace.path("allowed").join(file).exists(), "{file}");
    }
}

#[test]
fn virtual_file_system_does_not_widen_access() {
    let workspace = Workspace::new();
    let secret = workspace.path("outside/secret.txt");
    fs::write(&secret, "secret").unwrap();
    let script = format!(
        "{ATTEMPT}
require('amber:sandbox').enable({{ cow: true }});
attempt('read', () => require('fs').readFileSync('{}', 'utf8'));
",
        secret.display()
    );
    let mut command = workspace.sandboxed(&[], &script);
    command.env("AMBER_LANDLOCK", "0");
    assert_denied(&run(command), "read");
}

#[test]
fn environ_file_needs_access_to_every_variable() {
    let workspace = Workspace::new();
    let script = format!(
        "{ATTEMPT}
const fs = require('fs');
for (const path of ['/proc/self/environ', `/proc/${{process.pid}}/environ`, '/proc/../proc/self/environ']) {{
  attempt(path, () => fs.readFileSync(path));
}}
attempt('other', () => fs.readFileSync('/proc/self/stat'));
"
    );
    let output = run(workspace.sandboxed(&["--allow-read", "/proc"], &script));
    assert_denied(&output, "/proc/self/environ");
    assert_denied(&output, "/proc/../proc/self/environ");
    assert_eq!(output.matches("permission denied").count(), 3, "{output}");
    assert_lines(&output, &["other: ok"]);
}

/// Each line of the script must throw instead of touching memory that no buffer owns.
#[test]
fn wasm_addresses_must_lie_inside_a_known_buffer() {
    let workspace = Workspace::new();
    let script = r#"
const assert = require('assert');
const wasm = require('amber:wasm');
const bytes = new Uint8Array(64).fill(7);
const base = BigInt(wasm.ptr(bytes));

wasm.copyMemory(base + 32n, base, 32);
assert.strictEqual(wasm.read(base + 63n, 'u8'), 7);
wasm.write(base, 9, 'u8');
assert.strictEqual(bytes[0], 9);

for (const run of [
  () => wasm.read(1n, 'u8'),
  () => wasm.read(base + 64n, 'u8'),
  () => wasm.read(base + 61n, 'u32'),
  () => wasm.read(base - 1n, 'u8'),
  () => wasm.copyMemory(1n, base, 8),
  () => wasm.copyMemory(base, 1n, 8),
  () => wasm.copyMemory(base, base + 60n, 8),
  () => wasm.fillMemory(base + 60n, 0, 8),
  () => wasm.compareMemory(base, 1n, 8),
  () => wasm.createBufferFromPointer(base, 65),
  () => wasm.wrapPointer(1n, 8)[0],
  () => wasm.readString(base + 60n, 8),
  () => wasm.writeString(base + 60n, 'too long'),
  () => wasm.read(2n ** 64n - 1n, 'u64'),
]) {
  assert.throws(run, undefined, run.toString());
}
assert.strictEqual(bytes[1], 7);

// An alias outlives a detach of its source.
const source = new Uint8Array(16).fill(3);
const alias = new Uint8Array(wasm.createBufferFromPointer(wasm.ptr(source), 16));
source.buffer.transfer(32);
assert.strictEqual(alias[15], 3);

// A buffer that can shrink has no stable address range to alias.
const resizable = new Uint8Array(new ArrayBuffer(16, { maxByteLength: 64 }));
assert.throws(() => wasm.createZeroCopyBuffer(resizable, 0, 16));
console.log('done');
"#;
    assert_lines(&run(workspace.command(&[], script)), &["done"]);
}
