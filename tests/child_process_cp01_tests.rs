//! cp-01: cwd/env/input, stdio streams, execFileSync, promisify(exec).
use serial_test::serial;
use std::process::Command;
use tempfile::TempDir;

fn amber() -> &'static str {
    env!("CARGO_BIN_EXE_amber")
}

fn run_eval(script: &str) -> (bool, String, String) {
    let output = Command::new(amber())
        .args(["eval", script])
        .output()
        .expect("amber eval");
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).trim().to_string(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
    )
}

#[test]
#[serial]
fn spawn_sync_honors_cwd() {
    let dir = TempDir::new().expect("tempdir");
    let marker = dir.path().join("marker.txt");
    std::fs::write(&marker, "cwd_ok").expect("write marker");
    let cwd = dir.path().to_string_lossy();
    let (ok, stdout, combined) = run_eval(&format!(
        r#"
        const cp = require('child_process');
        const res = cp.spawnSync('/bin/cat', ['marker.txt'], {{
          cwd: {cwd:?},
          encoding: 'utf8'
        }});
        console.log(res.stdout.trim());
        "#,
        cwd = cwd
    ));
    assert!(ok, "spawnSync cwd failed: {combined}");
    assert_eq!(stdout, "cwd_ok");
}

#[test]
#[serial]
fn spawn_sync_honors_input() {
    let (ok, stdout, combined) = run_eval(
        r#"
        const cp = require('child_process');
        const res = cp.spawnSync('/bin/cat', [], {
          input: 'stdin_payload',
          encoding: 'utf8'
        });
        console.log(res.stdout.trim());
        "#,
    );
    assert!(ok, "spawnSync input failed: {combined}");
    assert_eq!(stdout, "stdin_payload");
}

#[test]
#[serial]
fn spawn_sync_with_input_returns_buffer_stdout_without_encoding() {
    let (ok, stdout, combined) = run_eval(
        r#"
        const cp = require('child_process');
        const res = cp.spawnSync('/bin/bash', ['-c', 'printf ok'], { input: Buffer.alloc(0) });
        console.log([Buffer.isBuffer(res.stdout), res.stdout.toString()].join('|'));
        "#,
    );
    assert!(ok, "spawnSync input buffer stdout failed: {combined}");
    assert_eq!(stdout, "true|ok");
}

#[test]
#[serial]
fn exec_file_sync_runs_with_options() {
    let (ok, stdout, combined) = run_eval(
        r#"
        const cp = require('child_process');
        const out = cp.execFileSync('/bin/echo', ['exec_file_sync_ok'], { encoding: 'utf8' });
        console.log(String(out).trim());
        "#,
    );
    assert!(ok, "execFileSync failed: {combined}");
    assert_eq!(stdout, "exec_file_sync_ok");
}

#[test]
#[serial]
fn promisify_exec_resolves_stdout_stderr_object() {
    let (ok, stdout, combined) = run_eval(
        r#"
        const cp = require('child_process');
        const util = require('util');
        const execAsync = util.promisify(cp.exec);
        execAsync("printf 'hello_out'").then(res => {
          console.log([
            typeof res,
            typeof res.stdout,
            typeof res.stderr,
            res.stdout.includes('hello_out')
          ].join('|'));
        });
        "#,
    );
    assert!(ok, "promisify exec failed: {combined}");
    assert_eq!(stdout, "object|string|string|true");
}

#[test]
#[serial]
fn spawn_stdout_emits_data_events() {
    let (ok, stdout, combined) = run_eval(
        r#"
        const cp = require('child_process');
        const chunks = [];
        const child = cp.spawn('/bin/echo', ['stream_data_ok']);
        child.stdout.on('data', (c) => chunks.push(String(c).trim()));
        setTimeout(() => console.log(chunks.join('|') || 'empty'), 120);
        "#,
    );
    assert!(ok, "spawn stream failed: {combined}");
    assert!(
        stdout.lines().any(|l| l.contains("stream_data_ok")),
        "missing stream data line: {combined}"
    );
}
