//! npm-02 regression: got + esbuild npm smoke scripts (requires workspace deps).

use std::path::PathBuf;
use std::process::Command;

fn amber_bin() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let release = root.join("target/release/amber");
    if release.exists() {
        return release;
    }
    root.join("target/debug/amber")
}

fn workspace_ready() -> bool {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/npm_smoke/workspace/node_modules/esbuild/package.json")
        .is_file()
}

#[test]
fn npm_02_esbuild_transform_sync_matches_node() {
    if !workspace_ready() {
        eprintln!("skip npm_02_esbuild: run tests/npm_smoke/install_deps.sh");
        return;
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace = root.join("tests/npm_smoke/workspace");
    let smoke = workspace.join("_smoke");
    std::fs::create_dir_all(&smoke).expect("smoke dir");
    let script = smoke.join("esbuild.cjs");
    std::fs::copy(root.join("tests/npm_smoke/scripts/esbuild.cjs"), &script)
        .expect("copy esbuild smoke script");
    let amber = amber_bin();
    assert!(
        amber.is_file(),
        "amber binary missing at {}",
        amber.display()
    );

    let node_out = Command::new("node")
        .arg(&script)
        .current_dir(&workspace)
        .output()
        .expect("node esbuild smoke");
    assert_eq!(
        node_out.status.code(),
        Some(0),
        "node stderr: {:?}",
        node_out.stderr
    );

    let amber_out = Command::new(&amber)
        .args(["run", script.to_str().unwrap()])
        .current_dir(&workspace)
        .output()
        .expect("amber esbuild smoke");
    assert_eq!(
        amber_out.status.code(),
        Some(0),
        "amber stderr: {:?}",
        String::from_utf8_lossy(&amber_out.stderr)
    );
    assert_eq!(
        node_out.stdout, amber_out.stdout,
        "stdout mismatch node vs amber"
    );
}

/// got still overflows the stack during `got()` request setup on current main
/// (after ESM/runtime fixes); tracked in npm-02 findings. Re-enable when fixed.
#[test]
#[ignore = "got() HTTPS still times out after Duplex/end fixes; see npm-02 PR"]
fn npm_02_got_https_smoke_matches_node() {
    if !workspace_ready() {
        eprintln!("skip npm_02_got: run tests/npm_smoke/install_deps.sh");
        return;
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace = root.join("tests/npm_smoke/workspace");
    let smoke = workspace.join("_smoke");
    std::fs::create_dir_all(&smoke).expect("smoke dir");
    let script = smoke.join("got.mjs");
    std::fs::copy(root.join("tests/npm_smoke/scripts/got.mjs"), &script).expect("copy got smoke");
    let amber = amber_bin();

    let node_out = Command::new("node")
        .arg(&script)
        .current_dir(&workspace)
        .output()
        .expect("node got smoke");

    let amber_out = Command::new(&amber)
        .args(["run", script.to_str().unwrap()])
        .current_dir(&workspace)
        .output()
        .expect("amber got smoke");
    assert_eq!(
        amber_out.status.code(),
        Some(0),
        "amber stderr: {}",
        String::from_utf8_lossy(&amber_out.stderr)
    );
    assert_eq!(
        node_out.stdout, amber_out.stdout,
        "stdout mismatch node vs amber"
    );
}
