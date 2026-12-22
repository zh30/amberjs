//! `--max-memory`: heap limit behavior documented in `docs/MAX_MEMORY.md`.

use std::process::{Command, Output};
use tempfile::tempdir;

const LIMIT_ERROR: &str =
    "Error: JavaScript heap out of memory: reached the --max-memory limit of 64 MB";

/// Retains well over 64 MB of heap, but finishes when no limit applies.
const HOG: &str = "const k = []; for (let i = 0; i < 4e6; i++) k.push({ i });";

fn amber(args: &[&str], source: &str) -> Output {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("script.test.js");
    std::fs::write(&file, source).expect("write script");
    Command::new(env!("CARGO_BIN_EXE_amber"))
        .args(args)
        .arg(&file)
        .env_remove("V8_FLAGS")
        .env_remove("AMBER_V8_FLAGS")
        .output()
        .expect("run amber")
}

fn assert_limit_error(output: &Output) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert!(stderr.contains(LIMIT_ERROR), "stderr: {stderr}");
}

fn assert_prints(output: &Output, expected: &str) {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(stdout.contains(expected), "stdout: {stdout}");
}

#[test]
fn run_exits_with_an_error_at_the_limit() {
    let source = format!("process.stdout.write('started'); {HOG} console.log('finished');");
    let output = amber(&["run", "--max-memory", "64"], &source);
    assert_limit_error(&output);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "started");
}

#[test]
fn scripts_below_the_limit_and_without_a_limit_finish() {
    let small =
        "const k = []; for (let i = 0; i < 5e5; i++) k.push({ i }); console.log('finished');";
    assert_prints(&amber(&["run", "--max-memory", "64"], small), "finished");
    let hog = format!("{HOG} console.log('finished');");
    assert_prints(&amber(&["run"], &hog), "finished");
}

#[test]
fn eval_is_limited() {
    let output = Command::new(env!("CARGO_BIN_EXE_amber"))
        .args(["eval", "--max-memory", "64", HOG])
        .output()
        .expect("run amber");
    assert_limit_error(&output);
}

#[test]
fn worker_isolates_are_limited() {
    let source = format!(
        "const {{ Worker }} = require('worker_threads'); new Worker({HOG:?}, {{ eval: true }});"
    );
    assert_limit_error(&amber(&["run", "--max-memory", "64"], &source));
}

#[test]
fn test_runner_isolates_are_limited() {
    let source = format!("test('hog', () => {{ {HOG} }});");
    assert_limit_error(&amber(&["test", "--max-memory", "64"], &source));
    assert_limit_error(&amber(
        &["test", "--parallel", "--max-memory", "64"],
        &source,
    ));
}

#[test]
fn pool_isolates_are_limited() {
    let source = format!(
        "const {{ createPool }} = require('amber:pool'); createPool({{ maxIsolates: 1 }}).run({HOG:?});"
    );
    assert_limit_error(&amber(&["run", "--max-memory", "64"], &source));
}

#[test]
fn the_flag_wins_over_v8_flags_from_the_environment() {
    let output = Command::new(env!("CARGO_BIN_EXE_amber"))
        .args(["eval", "--max-memory", "64", HOG])
        .env("AMBER_V8_FLAGS", "--max-old-space-size=2048")
        .output()
        .expect("run amber");
    assert_limit_error(&output);
}

#[test]
fn array_buffer_memory_is_not_limited() {
    let source = "const k = []; for (let i = 0; i < 16; i++) k.push(new Uint8Array(8 << 20)); \
                  console.log('external', k.length);";
    assert_prints(
        &amber(&["run", "--max-memory", "64"], source),
        "external 16",
    );
}

#[test]
fn zero_is_rejected() {
    let output = amber(&["run", "--max-memory", "0"], "console.log('ran');");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert!(
        stderr.contains("invalid memory limit: 0 MB"),
        "stderr: {stderr}"
    );
    assert!(output.stdout.is_empty());
}

#[test]
fn library_limit_fails_once_v8_runs_without_it() {
    let _runtime = amberjs::runtime_minimal::MinimalRuntime::new().expect("runtime");
    let error = amberjs::runtime_minimal::MinimalRuntime::with_memory_limit(64)
        .err()
        .expect("the limit cannot apply after V8 started");
    assert!(error.to_string().contains("already fixed"), "{error}");
}
