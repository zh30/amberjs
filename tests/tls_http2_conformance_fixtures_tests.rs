//! Runs the tls / https / http2 conformance fixtures through the `amber` CLI so that
//! `cargo test` fails with the same signal as the Node conformance scorecard.

mod secure_peer;

use secure_peer::*;
use std::path::Path;

fn run_fixture(name: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/conformance/fixtures")
        .join(name);
    let output = std::process::Command::new(amber_bin())
        .arg("run")
        .arg(&path)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap_or_else(|e| panic!("run {name}: {e}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("CONFORMANCE_PASS"),
        "{name} did not report CONFORMANCE_PASS\nstdout:\n{stdout}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

macro_rules! fixture_test {
    ($test:ident, $file:literal) => {
        #[test]
        fn $test() {
            run_fixture($file);
        }
    };
}

fixture_test!(tls_client_server, "tls_client_server.js");
fixture_test!(tls_cert_verification, "tls_cert_verification.js");
fixture_test!(tls_mutual_auth, "tls_mutual_auth.js");
fixture_test!(https_client_server, "https_client_server.js");
fixture_test!(http2_basics, "http2_basics.js");
fixture_test!(http2_tls_alpn, "http2_tls_alpn.js");
fixture_test!(http2_h2c_compat, "http2_h2c_compat.js");

#[test]
fn fixture_certificates_are_present() {
    for name in [
        "ca.pem",
        "server.pem",
        "server.key",
        "client.pem",
        "client.key",
    ] {
        assert!(
            fixture(name).exists(),
            "{name} missing; run tests/conformance/fixtures/tls/generate.sh"
        );
    }
}
