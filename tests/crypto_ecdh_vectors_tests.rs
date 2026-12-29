//! Node crypto.createECDH shared secrets against recorded vectors.

use std::path::Path;
use std::process::Command;

#[test]
fn create_ecdh_matches_node_recorded_vectors() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/crypto_ecdh/check.js");
    let output = Command::new(env!("CARGO_BIN_EXE_amber"))
        .arg("run")
        .arg(script)
        .output()
        .expect("run amber");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.lines().any(|line| line.starts_with("OK ")),
        "stdout:\n{stdout}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
