//! N-API suite beyond hello: numeric args + UTF-8 string echo.
//!
//! Numeric args + UTF-8 string echo. The wider surface (objects, errors, Buffers,
//! async work, ...) is covered by `napi_full_tests.rs`; remaining gaps and popular
//! addons (better-sqlite3 / sharp / canvas) are listed in CURRENT_SCOPE + #101.

use serial_test::serial;
use std::path::PathBuf;
use std::process::Command;
use tempfile::tempdir;

fn amber() -> &'static str {
    env!("CARGO_BIN_EXE_amber")
}

fn compile_addon(src_name: &str, out_name: &str, out_dir: &std::path::Path) -> PathBuf {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixture = manifest.join("tests/fixtures/napi_add");
    let src = fixture.join(src_name);
    let dest = out_dir.join(out_name);
    let mut cmd = Command::new("cc");
    cmd.arg("-shared")
        .arg("-fPIC")
        .arg("-o")
        .arg(&dest)
        .arg(&src)
        .arg("-I")
        .arg(&fixture);
    if cfg!(target_os = "macos") {
        cmd.arg("-undefined").arg("dynamic_lookup");
    }
    let output = cmd.output().expect("cc");
    assert!(
        output.status.success(),
        "cc failed: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    dest
}

#[test]
#[serial]
fn process_dlopen_add_and_echo_addon() {
    let dir = tempdir().unwrap();
    let addon = compile_addon("add.c", "add.node", dir.path());
    let script = dir.path().join("load.js");
    let script_body = format!(
        r#"
const path = {};
const module = {{ exports: {{}} }};
process.dlopen(module, path);
if (typeof module.exports.add !== 'function') {{
  throw new Error('add export missing: ' + JSON.stringify(Object.keys(module.exports)));
}}
if (typeof module.exports.echo !== 'function') {{
  throw new Error('echo export missing');
}}
const sum = module.exports.add(2, 40);
if (sum !== 42) {{
  throw new Error('expected 42, got ' + JSON.stringify(sum));
}}
const echoed = module.exports.echo('amber');
if (echoed !== 'echo:amber') {{
  throw new Error('expected echo:amber, got ' + JSON.stringify(echoed));
}}
console.log([sum, echoed].join('|'));
"#,
        serde_json::to_string(&addon.to_string_lossy().as_ref()).unwrap()
    );
    std::fs::write(&script, script_body).unwrap();

    let output = Command::new(amber())
        .arg("run")
        .arg(&script)
        .output()
        .expect("amber run napi add");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "napi add/echo failed: stdout={stdout} stderr={stderr}"
    );
    assert!(
        stdout.trim().contains("42|echo:amber"),
        "unexpected stdout: {stdout} {stderr}"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn amber_dynsym_exports_napi_get_value_double() {
    let output = Command::new("nm")
        .args(["-D", "--defined-only", amber()])
        .output()
        .expect("nm -D");
    assert!(
        output.status.success(),
        "nm -D failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    for sym in [
        "napi_get_cb_info",
        "napi_create_double",
        "napi_get_value_double",
        "napi_get_value_string_utf8",
        "napi_typeof",
    ] {
        assert!(
            stdout.contains(sym),
            "Linux dlopen needs {sym} in amber dynsym"
        );
    }
}
