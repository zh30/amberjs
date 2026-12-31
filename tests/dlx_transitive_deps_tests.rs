//! `amber x` must install transitive runtime dependencies (E-13 / cli-03).

use serial_test::serial;
use std::fs;
use std::process::Command;

fn amber_exe() -> String {
    std::env::var("AMBER_BIN")
        .unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/target/debug/amber").to_string())
}

#[test]
#[serial]
fn dlx_installs_transitive_dependencies_for_cowsay() {
    let home = tempfile::tempdir().expect("temp home");
    let x_cache = home.path().join(".amberjs").join("x_cache");
    fs::create_dir_all(&x_cache).expect("create x cache");

    let output = Command::new(amber_exe())
        .args(["x", "cowsay", "hi"])
        .env("HOME", home.path())
        .output()
        .expect("spawn amber x");

    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "amber x cowsay hi should succeed (stdout={stdout}, stderr={stderr})"
    );
    assert!(
        stdout.contains("< hi >") || stdout.contains("hi"),
        "expected cowsay banner in output: {stdout}"
    );

    let cowsay_cache = fs::read_dir(&x_cache)
        .expect("read x cache")
        .filter_map(|e| e.ok())
        .find(|e| e.file_name().to_string_lossy().starts_with("cowsay@"))
        .expect("cowsay cache folder");
    let yargs_path = cowsay_cache.path().join("node_modules").join("yargs");
    assert!(
        yargs_path.exists(),
        "yargs transitive dependency should be installed at {}",
        yargs_path.display()
    );
}
