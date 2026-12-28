//! api-01: public performance helpers must not fake success.

use amberjs::Runtime;
use std::path::PathBuf;

fn runtime() -> Runtime {
    Runtime::new(1, 64 * 1024 * 1024, false, false)
}

#[test]
fn run_performance_suite_returns_disabled_error() {
    let err = amberjs::run_performance_suite()
        .expect_err("run_performance_suite must not return Ok while the suite is disabled");
    let message = err.to_string();
    assert!(
        message.contains("disabled"),
        "disabled suite should be detectable from the error, got: {message}"
    );
}

#[test]
fn generate_performance_report_returns_error_and_writes_no_stub() {
    let stub_path = PathBuf::from("performance_reports").join("report.json.txt");
    let existed_before = stub_path.exists();

    let err = amberjs::generate_performance_report(&[], "json")
        .expect_err("generate_performance_report must not return a stub path while disabled");
    let message = err.to_string();
    assert!(
        message.contains("disabled"),
        "disabled report generation should be detectable from the error, got: {message}"
    );

    if !existed_before {
        assert!(
            !stub_path.exists(),
            "disabled report generation must not write {}",
            stub_path.display()
        );
    }
}

#[test]
fn runtime_run_benchmarks_returns_disabled_error() {
    let err = runtime()
        .run_benchmarks()
        .expect_err("Runtime::run_benchmarks must not return an empty success list while disabled");
    let message = err.to_string();
    assert!(
        message.contains("disabled"),
        "disabled benchmarks should be detectable from the error, got: {message}"
    );
}
