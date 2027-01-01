//! api-02: default-build library surface must not silently fake success.

#![allow(deprecated)]

use amberjs::{run_performance_suite, Runtime, Server};

#[test]
fn deprecated_server_is_inert_placeholder() {
    let server = Server::new(8080);
    assert_eq!(server.port(), 8080);
}

#[test]
fn performance_helpers_remain_fail_closed_after_api_01() {
    let err = run_performance_suite().expect_err("suite disabled");
    assert!(
        err.to_string().contains("disabled"),
        "expected disabled error, got: {err}"
    );

    let err = Runtime::new_default()
        .run_benchmarks()
        .expect_err("benchmarks disabled");
    assert!(
        err.to_string().contains("disabled"),
        "expected disabled error, got: {err}"
    );
}
