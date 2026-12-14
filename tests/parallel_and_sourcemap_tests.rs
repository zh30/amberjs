use serial_test::serial;
use std::process::Command;
use tempfile::tempdir;

fn amber() -> &'static str {
    env!("CARGO_BIN_EXE_amber")
}

#[test]
#[serial]
fn amber_test_parallel_runs_discovered_files() {
    let output = Command::new(amber())
        .args(["test", "--parallel", "examples/testing"])
        .output()
        .expect("amber test --parallel");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let combined = format!("{stdout}{stderr}");
    assert!(
        output.status.success(),
        "amber test --parallel must succeed (stdout={stdout} stderr={stderr})"
    );
    assert!(
        combined.contains("worker") || combined.contains("passed"),
        "should run parallel workers or report passed files: {combined}"
    );
    assert!(
        !combined.contains("not supported"),
        "must not claim --parallel is unsupported: {combined}"
    );
}

#[test]
#[serial]
fn amber_test_coverage_writes_real_execution_lcov() {
    let dir = tempdir().unwrap();
    let test_js = dir.path().join("cov.test.js");
    std::fs::write(
        dir.path().join("helpers.js"),
        r#"
function liveHelper() {
  return 1 + 1;
}

function uncoveredHelper() {
  return 42;
}

module.exports = { liveHelper, uncoveredHelper };
"#,
    )
    .unwrap();
    std::fs::write(
        &test_js,
        r#"
const { liveHelper } = require("./helpers.js");

describe("coverage", () => {
  test("hits live branch", () => {
    expect(liveHelper()).toBe(2);
  });
});
"#,
    )
    .unwrap();

    let output = Command::new(amber())
        .args(["test", "--coverage"])
        .arg(&test_js)
        .current_dir(dir.path())
        .output()
        .expect("amber test --coverage");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "amber test --coverage must succeed (stdout={stdout} stderr={stderr})"
    );

    let lcov_path = dir.path().join("coverage").join("lcov.info");
    assert!(
        lcov_path.exists(),
        "expected coverage/lcov.info under {}",
        dir.path().display()
    );
    let lcov = std::fs::read_to_string(&lcov_path).expect("read lcov");
    assert!(
        lcov.contains("helpers.js"),
        "loaded module must be reported: {lcov}"
    );
    assert!(
        !lcov.contains("cov.test.js"),
        "test files themselves are excluded from coverage: {lcov}"
    );
    assert!(lcov.contains("DA:"), "lcov must contain DA entries: {lcov}");
    assert!(
        lcov.contains(",0"),
        "unexecuted instrumented lines must remain DA:line,0 (no fake hit=1): {lcov}"
    );
    assert!(
        lcov.lines()
            .any(|line| line.starts_with("DA:") && !line.ends_with(",0")),
        "at least one executed line must have hits > 0: {lcov}"
    );
    assert!(
        stdout.contains("Coverage Report") && stdout.contains("% Branch"),
        "terminal summary should list line/branch/function columns: {stdout}"
    );
}

#[test]
fn typescript_throw_stack_names_original_file_and_line() {
    let dir = tempdir().unwrap();
    let ts = dir.path().join("foo.ts");
    std::fs::write(
        &ts,
        r#"function fail(): never {
    throw new Error("mapped-boom");
}
fail();
"#,
    )
    .unwrap();

    let output = Command::new(amber())
        .arg("run")
        .arg(&ts)
        .output()
        .expect("amber run foo.ts");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!output.status.success(), "foo.ts should throw: {combined}");
    assert!(
        combined.contains("foo.ts:2") || combined.contains("foo.ts:2:"),
        "stack must name foo.ts:2 (throw line), got: {combined}"
    );
}
