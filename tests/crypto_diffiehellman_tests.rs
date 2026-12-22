//! crypto.createDiffieHellman: the Node API shape and live exchanges with Node.
//! Fixed vectors live in `crypto_kdf_dh_vectors_tests.rs`.

use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const AMBER: &[&str] = &[env!("CARGO_BIN_EXE_amber"), "run"];
const NODE: &[&str] = &["node"];

fn run_step(runtime: &[&str], step: &str, state: &Path) {
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/crypto_kdf_dh/exchange.js");
    let output = Command::new(runtime[0])
        .args(&runtime[1..])
        .arg(script)
        .env("EXCHANGE_STEP", step)
        .env("EXCHANGE_FILE", state)
        .output()
        .expect("run exchange step");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains(&format!("{step} done")),
        "{runtime:?} {step}\nstdout:\n{stdout}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn exchange(initiator: &[&str], responder: &[&str]) {
    let temp = TempDir::new().unwrap();
    let state = temp.path().join("state.json");
    run_step(initiator, "start", &state);
    run_step(responder, "respond", &state);
    run_step(initiator, "finish", &state);
}

/// CI must have Node, so a missing binary there is a failure and not a skip.
fn node_available() -> bool {
    let available = Command::new("node").arg("--version").output().is_ok();
    assert!(
        available || std::env::var_os("CI").is_none(),
        "node is required in CI for the interop tests"
    );
    if !available {
        eprintln!("node not found; skipping the live interop exchange");
    }
    available
}

#[test]
fn amber_exchanges_with_amber() {
    exchange(AMBER, AMBER);
}

#[test]
fn node_starts_and_amber_responds() {
    if node_available() {
        exchange(NODE, AMBER);
    }
}

#[test]
fn amber_starts_and_node_responds() {
    if node_available() {
        exchange(AMBER, NODE);
    }
}

#[test]
fn has_node_api_shape() {
    let temp = TempDir::new().unwrap();
    let script = temp.path().join("shape.mjs");
    std::fs::write(
        &script,
        r#"
import { createDiffieHellman } from 'node:crypto';
const dh = createDiffieHellman(Buffer.from([23]), 5);
console.log(Object.keys(dh).sort().join());
console.log(dh.getPrime('hex'), dh.getGenerator('hex'));
console.log(dh.setPrivateKey('06', 'hex') === dh, dh.privateKey, JSON.stringify(dh));
try { (0, dh.getPrime)(); } catch (error) { console.log(error.code); }
try { dh.getPrime('nope'); } catch (error) { console.log(error.code); }
"#,
    )
    .unwrap();
    let output = Command::new(AMBER[0])
        .arg("run")
        .arg(&script)
        .output()
        .expect("run amber");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines,
        [
            "computeSecret,generateKeys,getGenerator,getPrime,getPrivateKey,getPublicKey,setPrivateKey,setPublicKey",
            "17 05",
            "true undefined {}",
            "ERR_INVALID_THIS",
            "ERR_UNKNOWN_ENCODING",
        ],
        "stderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
