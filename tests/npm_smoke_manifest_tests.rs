//! npm-01 manifest sanity (does not run the full npm install suite).

use std::path::PathBuf;

#[test]
fn npm_smoke_manifest_lists_39_packages() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root.join("tests/npm_smoke/manifest.json"))
            .expect("manifest.json"),
    )
    .expect("json");
    let packages = manifest["packages"].as_array().expect("packages array");
    assert_eq!(packages.len(), 39, "npm-01 sample size");
}

#[test]
fn failure_table_exists_and_lists_39_rows() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let table = std::fs::read_to_string(root.join("tests/npm_smoke/failure_table.md"))
        .expect("failure_table");
    let rows = table
        .lines()
        .filter(|line| line.starts_with('|') && !line.contains("---") && !line.contains("Package"))
        .count();
    assert_eq!(rows, 39, "committed failure table rows");
}
