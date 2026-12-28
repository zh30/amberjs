//! `process` `'beforeExit'` and `'exit'` fire on CLI shutdown, compared with Node 22.
use std::fs;
use std::process::{Command, Output};
use tempfile::TempDir;

fn run_file(name: &str, source: &str) -> Output {
    let dir = TempDir::new().expect("temp dir");
    let file = dir.path().join(name);
    fs::write(&file, source).expect("write script");
    Command::new(env!("CARGO_BIN_EXE_amber"))
        .arg("run")
        .arg(&file)
        .output()
        .expect("run amber")
}

fn stdout_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn natural_exit_fires_before_exit_then_exit() {
    let output = run_file(
        "natural.js",
        r#"
        process.on('beforeExit', (code) => console.log('beforeExit', code));
        process.on('exit', (code) => console.log('exit', code));
        console.log('start');
        "#,
    );
    let stdout = stdout_of(&output);
    let stderr = stderr_of(&output);
    assert_eq!(output.status.code(), Some(0), "{stdout}{stderr}");
    assert_eq!(
        stdout.replace("\r\n", "\n").trim(),
        "start\nbeforeExit 0\nexit 0",
        "{stdout}{stderr}"
    );
}

#[test]
fn process_exit_fires_exit_without_before_exit() {
    let output = run_file(
        "explicit.js",
        r#"
        process.on('beforeExit', (code) => console.log('beforeExit', code));
        process.on('exit', (code) => console.log('exit', code));
        process.exit(4);
        console.log('AFTER');
        "#,
    );
    let stdout = stdout_of(&output);
    let stderr = stderr_of(&output);
    assert_eq!(output.status.code(), Some(4), "{stdout}{stderr}");
    assert!(stdout.contains("exit 4"), "{stdout}{stderr}");
    assert!(!stdout.contains("beforeExit"), "{stdout}{stderr}");
    assert!(!stdout.contains("AFTER"), "{stdout}{stderr}");
}

#[test]
fn before_exit_can_schedule_more_work() {
    let output = run_file(
        "reschedule.js",
        r#"
        let n = 0;
        process.on('beforeExit', (code) => {
          console.log('beforeExit', code, n);
          if (n++ === 0) setTimeout(() => console.log('later'), 5);
        });
        process.on('exit', (code) => console.log('exit', code));
        "#,
    );
    let stdout = stdout_of(&output);
    let stderr = stderr_of(&output);
    assert_eq!(output.status.code(), Some(0), "{stdout}{stderr}");
    assert_eq!(
        stdout.replace("\r\n", "\n").trim(),
        "beforeExit 0 0\nlater\nbeforeExit 0 1\nexit 0",
        "{stdout}{stderr}"
    );
}

#[test]
fn exit_code_is_passed_to_both_events() {
    let output = run_file(
        "code.js",
        r#"
        process.exitCode = 7;
        process.on('beforeExit', (code) => console.log('beforeExit', code));
        process.on('exit', (code) => console.log('exit', code));
        "#,
    );
    let stdout = stdout_of(&output);
    let stderr = stderr_of(&output);
    assert_eq!(output.status.code(), Some(7), "{stdout}{stderr}");
    assert_eq!(
        stdout.replace("\r\n", "\n").trim(),
        "beforeExit 7\nexit 7",
        "{stdout}{stderr}"
    );
}

#[test]
fn uncaught_exception_fires_exit_without_before_exit() {
    let output = run_file(
        "uncaught.js",
        r#"
        process.on('beforeExit', (code) => console.log('beforeExit', code));
        process.on('exit', (code) => console.log('exit', code));
        throw new Error('boom');
        "#,
    );
    let stdout = stdout_of(&output);
    let stderr = stderr_of(&output);
    assert_eq!(output.status.code(), Some(1), "{stdout}{stderr}");
    assert!(stdout.contains("exit 1"), "{stdout}{stderr}");
    assert!(!stdout.contains("beforeExit"), "{stdout}{stderr}");
    assert!(stderr.contains("boom"), "{stderr}");
}

#[test]
fn exit_listener_work_is_abandoned() {
    let output = run_file(
        "abandon.js",
        r#"
        process.on('exit', (code) => {
          console.log('exit', code);
          setTimeout(() => console.log('should-not'), 1);
        });
        console.log('ok');
        "#,
    );
    let stdout = stdout_of(&output);
    let stderr = stderr_of(&output);
    assert_eq!(output.status.code(), Some(0), "{stdout}{stderr}");
    assert!(stdout.contains("ok"), "{stdout}{stderr}");
    assert!(stdout.contains("exit 0"), "{stdout}{stderr}");
    assert!(!stdout.contains("should-not"), "{stdout}{stderr}");
}

#[test]
fn eval_fires_before_exit_and_exit() {
    let output = Command::new(env!("CARGO_BIN_EXE_amber"))
        .args([
            "eval",
            "process.on('beforeExit', (c) => console.log('beforeExit', c)); process.on('exit', (c) => console.log('exit', c));",
        ])
        .output()
        .expect("eval");
    let stdout = stdout_of(&output);
    let stderr = stderr_of(&output);
    assert_eq!(output.status.code(), Some(0), "{stdout}{stderr}");
    assert!(stdout.contains("beforeExit 0"), "{stdout}{stderr}");
    assert!(stdout.contains("exit 0"), "{stdout}{stderr}");
}
