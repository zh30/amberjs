//! pbkdf2, scrypt, hkdf and createDiffieHellman against published vectors
//! (RFC 5114, 5869, 6070, 7914) and values recorded from Node 22.
//!
//! `check.js` also runs under Node, which is how the recorded values are verified.

use std::path::Path;
use std::process::Command;

#[test]
fn kdf_and_diffie_hellman_match_published_and_node_vectors() {
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/crypto_kdf_dh/check.js");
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
