//! Every shipped manifest must carry the root crate version, so a release bump
//! that misses one fails CI instead of publishing mixed versions.
//!
//! `tools/vscode_extension` (0.1.0) is a separate legacy package that is not
//! released with Amber, so it is not covered.

use std::fs;
use std::path::PathBuf;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(rel: &str) -> String {
    let path = root().join(rel);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn read_json(rel: &str) -> serde_json::Value {
    serde_json::from_str(&read(rel)).unwrap_or_else(|e| panic!("parse {rel}: {e}"))
}

/// Text between the first `prefix` and the next `suffix` after it.
fn between(text: &str, prefix: &str, suffix: &str) -> Option<String> {
    let start = text.find(prefix)? + prefix.len();
    let len = text[start..].find(suffix)?;
    Some(text[start..start + len].to_string())
}

/// `<parent>/*/<file>` for each child that has the file, so a new package is
/// covered without editing this test.
fn manifests_under(parent: &str, file: &str) -> Vec<String> {
    let dir = root().join(parent);
    let mut found: Vec<String> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .map(|child| format!("{parent}/{child}/{file}"))
        .filter(|rel| root().join(rel).is_file())
        .collect();
    found.sort();
    found
}

#[test]
fn all_manifests_match_the_root_crate_version() {
    let mut found: Vec<(String, Option<String>)> = Vec::new();

    let mut package_jsons = vec!["package.json".to_string()];
    for parent in ["apps", "packages", "extensions"] {
        package_jsons.extend(manifests_under(parent, "package.json"));
    }
    for rel in package_jsons {
        let version = read_json(&rel)["version"].as_str().map(str::to_string);
        found.push((rel, version));
    }

    let mut cargo_tomls = manifests_under("crates", "Cargo.toml");
    cargo_tomls.extend(manifests_under("extensions", "Cargo.toml"));
    for rel in &cargo_tomls {
        let toml = read(rel);
        let name = between(&toml, "\nname = \"", "\"").unwrap_or_else(|| panic!("{rel}: no name"));
        found.push((rel.clone(), between(&toml, "\nversion = \"", "\"")));

        let entry = format!("name = \"{name}\"\nversion = \"");
        let own_lock = rel.replace("Cargo.toml", "Cargo.lock");
        for lock in ["Cargo.lock", own_lock.as_str()] {
            // Git may check these out with CRLF on Windows.
            let text = read(lock).replace("\r\n", "\n");
            found.push((format!("{lock} ({name})"), between(&text, &entry, "\"")));
        }
    }

    for rel in manifests_under("extensions", "extension.toml") {
        let version = between(&read(&rel), "\nversion = \"", "\"");
        found.push((rel, version));
    }

    let lock = "extensions/vscode/package-lock.json";
    let json = read_json(lock);
    for (label, value) in [
        ("version", &json["version"]),
        ("packages[\"\"].version", &json["packages"][""]["version"]),
    ] {
        found.push((
            format!("{lock} ({label})"),
            value.as_str().map(str::to_string),
        ));
    }

    let index = "packages/amberjs/index.js";
    found.push((index.into(), between(&read(index), "version: '", "'")));

    // Formula/amber.rb tracks the GitHub release tag (release-assets.yml / manual
    // chore), which may differ from CARGO_PKG_VERSION until the next crate bump.

    let winget = "manifests/winget/zh30.amber.yaml";
    let yaml: serde_yaml::Value = serde_yaml::from_str(&read(winget)).expect("parse winget yaml");
    found.push((
        winget.into(),
        yaml["PackageVersion"].as_str().map(str::to_string),
    ));
    let url = yaml["Installers"][0]["InstallerUrl"].as_str().unwrap();
    assert!(
        url.ends_with(&format!(
            "/v{VERSION}/amber-v{VERSION}-x86_64-pc-windows-msvc.zip"
        )),
        "{winget}: InstallerUrl must point at v{VERSION}: {url}"
    );

    let mismatched: Vec<String> = found
        .iter()
        .filter(|(_, version)| version.as_deref() != Some(VERSION))
        .map(|(file, version)| format!("  {file}: {}", version.as_deref().unwrap_or("missing")))
        .collect();
    assert!(
        mismatched.is_empty(),
        "these manifests must be {VERSION}, the version in Cargo.toml:\n{}",
        mismatched.join("\n")
    );
}
