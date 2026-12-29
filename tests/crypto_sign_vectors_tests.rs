//! createSign, createVerify, and crypto.sign against Node-recorded vectors.
//!
//! Regenerate `tests/fixtures/crypto_sign/vectors.json` with Node when adding cases:
//!   node tests/fixtures/crypto_sign/generate_vectors.js

use std::path::Path;
use std::process::Command;

#[test]
fn sign_paths_match_node_recorded_vectors() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/crypto_sign/check.js");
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
