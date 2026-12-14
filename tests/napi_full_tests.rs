//! Experimental N-API surface: real C addons compiled with `cc` against the vendored
//! Node 22 headers, loaded through `process.dlopen` by the `amber` binary.
//!
//! The JS side of each scenario lives in `tests/fixtures/napi_full/js/<name>.js` and is
//! prefixed with `prelude.js` (assertion helpers + addon loading); a run passes when the
//! script prints `PASS <n>`.

use serial_test::serial;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};
use tempfile::tempdir;

fn amber() -> &'static str {
    env!("CARGO_BIN_EXE_amber")
}

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/napi_full")
}

fn compile_addon(src: &str, out: &Path, defines: &[&str]) -> PathBuf {
    let fx = fixture();
    let mut cmd = Command::new("cc");
    cmd.arg("-shared")
        .arg("-fPIC")
        .arg("-Wall")
        .arg("-Wno-unused-function")
        .arg("-o")
        .arg(out)
        .arg(fx.join(src))
        .arg("-I")
        .arg(fx.join("include"))
        .arg("-I")
        .arg(&fx)
        .arg("-lpthread");
    for d in defines {
        cmd.arg(d);
    }
    if cfg!(target_os = "macos") {
        cmd.arg("-undefined").arg("dynamic_lookup");
    }
    let output = cmd.output().expect("cc");
    assert!(
        output.status.success(),
        "cc failed for {src}: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    out.to_path_buf()
}

fn script_for(js: &str, dir: &Path) -> PathBuf {
    let fx = fixture();
    let prelude = std::fs::read_to_string(fx.join("js/prelude.js")).unwrap();
    let body = std::fs::read_to_string(fx.join("js").join(js)).unwrap();
    let path = dir.join(js);
    std::fs::write(&path, format!("{prelude}\n{body}")).unwrap();
    path
}

fn run_script(script: &Path, addon: &Path, addon_dir: &Path, timeout: Duration) -> Output {
    let mut child = Command::new(amber())
        .arg("run")
        .arg(script)
        .env("NAPI_ADDON", addon)
        .env("NAPI_ADDON_DIR", addon_dir)
        .env("AMBER_V8_FLAGS", "--expose-gc")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn amber");
    let start = Instant::now();
    loop {
        if child.try_wait().unwrap().is_some() {
            return child.wait_with_output().unwrap();
        }
        if start.elapsed() > timeout {
            let _ = child.kill();
            let out = child.wait_with_output().unwrap();
            panic!(
                "amber timed out after {timeout:?}\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn assert_passes(name: &str, js: &str) {
    let dir = tempdir().unwrap();
    let addon = compile_addon(
        &format!("{name}.c"),
        &dir.path().join(format!("{name}.node")),
        &[],
    );
    let script = script_for(js, dir.path());
    let out = run_script(&script, &addon, dir.path(), Duration::from_secs(60));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PASS "),
        "{js} failed (status {:?})\nstdout: {stdout}\nstderr: {stderr}",
        out.status.code()
    );
}

#[test]
#[serial]
fn values_and_objects() {
    assert_passes("values_objects", "values_objects.js");
}

#[test]
#[serial]
fn functions_errors_scopes_references() {
    assert_passes("functions_errors", "functions_errors.js");
}

#[test]
#[serial]
fn arraybuffer_typedarray_dataview_buffer() {
    assert_passes("buffers", "buffers.js");
}

#[test]
#[serial]
fn promises_async_work_threadsafe_functions() {
    assert_passes("async", "async.js");
}

#[test]
#[serial]
fn unref_threadsafe_function_does_not_keep_loop_alive() {
    let dir = tempdir().unwrap();
    let addon = compile_addon("async.c", &dir.path().join("async.node"), &[]);
    let script = script_for("async_unref.js", dir.path());
    let out = run_script(&script, &addon, dir.path(), Duration::from_secs(20));
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("UNREF_DONE"));
}

#[test]
#[serial]
fn registration_variants() {
    let dir = tempdir().unwrap();
    let variants: [(&str, &[&str]); 5] = [
        ("modern.node", &[]),
        ("legacy.node", &["-DLEGACY"]),
        ("versioned.node", &["-DNAPI_VERSION=6"]),
        ("function.node", &["-DEXPORT_FUNCTION"]),
        ("noreg.node", &["-DNO_REGISTRATION"]),
    ];
    let mut first = PathBuf::new();
    for (name, defines) in variants {
        let out = compile_addon("modules.c", &dir.path().join(name), defines);
        if first.as_os_str().is_empty() {
            first = out;
        }
    }
    let script = script_for("modules.js", dir.path());
    let out = run_script(&script, &first, dir.path(), Duration::from_secs(60));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains("PASS "),
        "modules.js failed\nstdout: {stdout}\nstderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
#[serial]
fn napi_fatal_exception_terminates_with_exit_code_1() {
    let dir = tempdir().unwrap();
    let addon = compile_addon("functions_errors.c", &dir.path().join("fe.node"), &[]);
    let script = script_for("functions_errors_fatal_exception.js", dir.path());
    let out = run_script(&script, &addon, dir.path(), Duration::from_secs(30));
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("fatal-exc"), "stderr: {stderr}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("SHOULD_NOT_REACH"));
}

#[test]
#[serial]
fn napi_fatal_error_aborts_with_message() {
    let dir = tempdir().unwrap();
    let addon = compile_addon("functions_errors.c", &dir.path().join("fe.node"), &[]);
    let script = script_for("functions_errors_fatal_error.js", dir.path());
    let out = run_script(&script, &addon, dir.path(), Duration::from_secs(30));
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("FATAL ERROR") && stderr.contains("amber fatal message"),
        "stderr: {stderr}"
    );
    assert!(!String::from_utf8_lossy(&out.stdout).contains("SHOULD_NOT_REACH"));
}

#[test]
#[serial]
fn amber_dynsym_exports_every_implemented_napi_symbol() {
    // GNU nm has `-D --defined-only`; Mach-O nm exports external defined
    // symbols with `-gU` and prefixes every C symbol with `_`.
    let nm_args: &[&str] = if cfg!(target_os = "macos") {
        &["-gU"]
    } else {
        &["-D", "--defined-only"]
    };
    let output = Command::new("nm")
        .args(nm_args)
        .arg(amber())
        .output()
        .expect("nm");
    assert!(
        output.status.success(),
        "nm failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let table = String::from_utf8_lossy(&output.stdout);
    let exported: std::collections::HashSet<&str> = table
        .lines()
        .filter_map(|l| l.split_whitespace().last())
        .map(|n| {
            n.strip_prefix('_')
                .filter(|_| cfg!(target_os = "macos"))
                .unwrap_or(n)
        })
        .collect();
    let names = amberjs::napi::exported_symbol_names();
    assert!(
        names.len() > 150,
        "unexpectedly small N-API surface: {}",
        names.len()
    );
    let missing: Vec<_> = names.iter().filter(|n| !exported.contains(**n)).collect();
    assert!(missing.is_empty(), "missing from amber dynsym: {missing:?}");
}
