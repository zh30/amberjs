//! CLI tests for `amber create` argument parsing.

use std::path::PathBuf;
use std::process::Command;
use tempfile::tempdir;

fn amber_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_amber"))
}

#[test]
fn create_react_app1_uses_second_arg_as_project_name() {
    let parent = tempdir().expect("tempdir");
    let output = Command::new(amber_bin())
        .args(["create", "react", "app1"])
        .current_dir(parent.path())
        .output()
        .expect("spawn amber create");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let project = parent.path().join("app1");
    assert!(project.is_dir(), "expected project directory app1/");
    assert!(project.join("index.js").is_file(), "default js template");
}
