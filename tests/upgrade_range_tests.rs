use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

fn amber_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_amber"))
}

fn registry_reachable() -> bool {
    Command::new("curl")
        .args([
            "-sI",
            "-o",
            "/dev/null",
            "--max-time",
            "8",
            "https://registry.npmjs.org/ms",
        ])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn write_package_json(dir: &Path, name: &str, dep: &str, range: &str) {
    let package_json = format!(
        r#"{{
  "name": "{name}",
  "version": "1.0.0",
  "dependencies": {{
    "{dep}": "{range}"
  }}
}}"#
    );
    std::fs::write(dir.join("package.json"), package_json).expect("write package.json");
}

fn read_json(path: &Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(path).expect("read json")).expect("parse json")
}

fn installed_version(dir: &Path, name: &str) -> String {
    read_json(&dir.join("node_modules").join(name).join("package.json"))["version"]
        .as_str()
        .expect("installed package version")
        .to_string()
}

fn run_upgrade(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(amber_path())
        .current_dir(dir)
        .arg("upgrade")
        .args(args)
        .output()
        .expect("run amber upgrade")
}

fn combined(output: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn registry_latest(name: &str) -> String {
    let output = Command::new("curl")
        .args([
            "-sL",
            "--max-time",
            "15",
            &format!("https://registry.npmjs.org/{name}"),
        ])
        .output()
        .expect("fetch registry metadata");
    let info: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("parse registry metadata");
    info["dist-tags"]["latest"]
        .as_str()
        .expect("latest tag")
        .to_string()
}

#[test]
fn upgrade_help_documents_range_default_and_latest_flag() {
    let output = Command::new(amber_path())
        .args(["upgrade", "--help"])
        .output()
        .expect("amber upgrade --help");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "upgrade --help should succeed: {stdout}"
    );
    assert!(
        stdout.contains("--latest"),
        "upgrade help should mention --latest: {stdout}"
    );
    assert!(
        stdout.to_lowercase().contains("package.json"),
        "upgrade help should mention package.json ranges: {stdout}"
    );
}

#[test]
fn upgrade_keeps_exact_package_json_pin() {
    if !registry_reachable() {
        eprintln!("skipping registry e2e: npm registry unreachable");
        return;
    }

    let dir = TempDir::new().expect("tempdir");
    write_package_json(dir.path(), "upgrade-exact-pin", "ms", "2.0.0");

    let output = run_upgrade(dir.path(), &["ms"]);
    let text = combined(&output);
    assert!(
        output.status.success(),
        "exact pin upgrade should succeed: {text}"
    );

    let package_json = read_json(&dir.path().join("package.json"));
    assert_eq!(
        package_json["dependencies"]["ms"], "2.0.0",
        "exact package.json pin must stay 2.0.0: {text}"
    );
    assert_eq!(
        installed_version(dir.path(), "ms"),
        "2.0.0",
        "exact pin must install 2.0.0 rather than latest: {text}"
    );
}

#[test]
fn upgrade_caret_range_stays_on_same_major() {
    if !registry_reachable() {
        eprintln!("skipping registry e2e: npm registry unreachable");
        return;
    }

    let dir = TempDir::new().expect("tempdir");
    write_package_json(dir.path(), "upgrade-caret-range", "chalk", "^4.1.2");

    let output = run_upgrade(dir.path(), &["chalk"]);
    let text = combined(&output);
    assert!(
        output.status.success(),
        "caret upgrade should succeed: {text}"
    );

    let package_json = read_json(&dir.path().join("package.json"));
    assert_eq!(
        package_json["dependencies"]["chalk"], "^4.1.2",
        "caret range must be preserved: {text}"
    );

    let installed = installed_version(dir.path(), "chalk");
    assert!(
        installed.starts_with("4."),
        "caret ^4.1.2 must stay on chalk 4.x, got {installed}: {text}"
    );
}

#[test]
fn upgrade_latest_flag_crosses_major_and_rewrites_range() {
    if !registry_reachable() {
        eprintln!("skipping registry e2e: npm registry unreachable");
        return;
    }

    let dir = TempDir::new().expect("tempdir");
    write_package_json(dir.path(), "upgrade-latest-flag", "chalk", "4.1.2");
    let latest = registry_latest("chalk");
    assert!(
        !latest.starts_with("4."),
        "fixture assumes chalk latest is past 4.x, got {latest}"
    );

    let output = run_upgrade(dir.path(), &["--latest", "chalk"]);
    let text = combined(&output);
    assert!(
        output.status.success(),
        "upgrade --latest should succeed: {text}"
    );

    let package_json = read_json(&dir.path().join("package.json"));
    assert_eq!(
        package_json["dependencies"]["chalk"],
        format!("^{latest}"),
        "--latest should rewrite the package.json range: {text}"
    );
    assert_eq!(
        installed_version(dir.path(), "chalk"),
        latest,
        "--latest should install dist-tags.latest: {text}"
    );
}
