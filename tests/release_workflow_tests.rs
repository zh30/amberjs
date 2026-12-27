use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn release_assets_yaml() -> String {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/release-assets.yml");
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn ci_yaml() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/ci.yml");
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn docker_yaml() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/docker.yml");
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn dockerfile_text() -> String {
    fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Dockerfile")).unwrap()
}

fn dockerfile_has_amber_entrypoint() -> bool {
    let docker = dockerfile_text();
    docker.contains("ENTRYPOINT [\"amber\"]")
}

/// `action@vMAJOR.MINOR.PATCH` from a workflow step body.
///
/// Rejects floating refs (`@main`, `@v0`, `@v0.24`) so a pin stays exact,
/// while still accepting patch bumps without editing the assertion.
fn github_action_full_semver_pin(step: &str, action: &str) -> Option<String> {
    let marker = format!("{action}@v");
    let rest = step.split(&marker).nth(1)?;
    let token = rest
        .split(|c: char| c.is_whitespace() || c == '"' || c == '\'')
        .next()
        .unwrap_or("");
    let mut parts = token.split('.');
    let major = parts
        .next()
        .filter(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))?;
    let minor = parts
        .next()
        .filter(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))?;
    let patch = parts
        .next()
        .filter(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))?;
    if parts.next().is_some() {
        return None;
    }
    Some(format!("{major}.{minor}.{patch}"))
}

#[test]
fn tag_v_star_publishes_non_draft_release_with_five_amber_archives() {
    let yaml = release_assets_yaml();

    assert!(
        yaml.contains("tags: [\"v*\"]") || yaml.contains("tags: ['v*']"),
        "Release Assets must trigger on v* tags"
    );
    assert!(
        yaml.contains("startsWith(github.ref, 'refs/tags/v')"),
        "publish path must be gated on refs/tags/v"
    );
    assert!(
        yaml.contains("draft: false"),
        "GitHub Release must be non-draft"
    );
    assert!(
        yaml.contains("generate_release_notes.py") && yaml.contains("checksums.txt"),
        "release notes and SHA-256 checksums must be generated"
    );
    assert!(
        yaml.contains("cosign sign-blob") && yaml.contains("cdx.json"),
        "release must attach cosign signatures and a CycloneDX SBOM"
    );
    let sbom = yaml
        .split("Generate CycloneDX SBOM")
        .nth(1)
        .expect("SBOM step")
        .split("\n      - name:")
        .next()
        .expect("SBOM step body");
    assert!(
        sbom.contains("file: Cargo.lock"),
        "anchore/sbom-action path: is a directory; Cargo.lock must use file:: {sbom}"
    );
    assert!(
        !sbom.contains("path: Cargo.lock"),
        "path: Cargo.lock makes syft scan dir:Cargo.lock and fail: {sbom}"
    );
    assert!(
        sbom.contains("format: cyclonedx-json"),
        "SBOM must be CycloneDX JSON: {sbom}"
    );
    assert!(
        sbom.contains("upload-release-assets: false"),
        "SBOM action must not upload before action-gh-release creates the Release: {sbom}"
    );
    // Pin a full vMAJOR.MINOR.PATCH tag. A floating ref (`@main`, `@v0`,
    // `@v0.24`) would let the action's syft `file:` mapping drift, but a
    // Dependabot patch bump (0.24.2 -> 0.24.3) must not require editing this
    // assertion.
    let pinned = github_action_full_semver_pin(sbom, "anchore/sbom-action");
    assert!(
        pinned.is_some(),
        "SBOM action must stay pinned to anchore/sbom-action@vMAJOR.MINOR.PATCH: {sbom}"
    );
    assert!(
        yaml.contains("Verify CycloneDX SBOM"),
        "publish job must fail closed if the SBOM file is missing or not CycloneDX"
    );
    assert!(
        yaml.contains("x86_64-unknown-linux-gnu")
            && yaml.contains("aarch64-unknown-linux-gnu")
            && yaml.contains("aarch64-apple-darwin")
            && yaml.contains("x86_64-apple-darwin")
            && yaml.contains("x86_64-pc-windows-msvc"),
        "must ship linux gnu x64/arm64, macOS arm64/x64, and Windows x64"
    );
    assert!(
        yaml.contains("archive: zip") && yaml.contains("amber.exe"),
        "Windows asset must be a zip containing amber.exe"
    );
    assert!(
        !yaml.contains("continue-on-error: ${{ matrix.os == 'windows-latest' }}")
            && !yaml.contains("continue-on-error: ${{ matrix.os == \"windows-latest\" }}"),
        "Windows MSVC release job must not continue-on-error"
    );
    assert!(
        yaml.contains("Windows zip amber-*-x86_64-pc-windows-msvc.zip")
            || yaml.contains("x86_64-pc-windows-msvc.zip"),
        "publish job must require the Windows zip"
    );
    let require = yaml
        .split("Require Unix archives")
        .nth(1)
        .expect("require archives step")
        .split("\n      - name:")
        .next()
        .expect("require step body");
    assert!(
        require.contains("x86_64-apple-darwin.tar.gz"),
        "publish job must require the Intel mac archive for Homebrew: {require}"
    );
    assert!(
        yaml.contains("amber.exe"),
        "Windows zip must be checked for amber.exe"
    );
    assert!(
        yaml.contains("CARGO_REGISTRY_TOKEN is not set") || yaml.contains("skipping crates.io"),
        "missing crates.io token must be annotated, not silent success"
    );
    let matrix = yaml
        .split("matrix:")
        .nth(1)
        .expect("build matrix")
        .split("\n    steps:")
        .next()
        .expect("matrix block");
    assert!(
        !matrix.contains("macos-latest"),
        "Release Assets matrix must not schedule GitHub-hosted macos-latest: {matrix}"
    );
    for label in ["self-hosted", "macOS", "ARM64", "amber-macos"] {
        assert!(
            matrix.contains(label),
            "Darwin build matrix must reference runner label {label:?}: {matrix}"
        );
    }
    assert!(
        yaml.contains("runs-on: ${{ fromJSON(matrix.os) }}"),
        "matrix.os must use fromJSON for hosted vs self-hosted runner labels"
    );
    assert!(
        yaml.contains("name: macOS runner PATH"),
        "self-hosted macOS jobs must extend PATH for brew and rustup"
    );
}

#[test]
fn sbom_action_pin_accepts_patch_bumps_and_rejects_floating_refs() {
    assert_eq!(
        github_action_full_semver_pin("uses: anchore/sbom-action@v0.24.3\n", "anchore/sbom-action")
            .as_deref(),
        Some("0.24.3")
    );
    assert_eq!(
        github_action_full_semver_pin("uses: anchore/sbom-action@v0.24.2\n", "anchore/sbom-action")
            .as_deref(),
        Some("0.24.2")
    );
    for floating in [
        "uses: anchore/sbom-action@v0.24\n",
        "uses: anchore/sbom-action@v0\n",
        "uses: anchore/sbom-action@main\n",
    ] {
        assert!(
            github_action_full_semver_pin(floating, "anchore/sbom-action").is_none(),
            "floating ref must not count as a pin: {floating}"
        );
    }
}

fn first_package_version(toml: &str) -> &str {
    let package = toml
        .split("[package]")
        .nth(1)
        .expect("[package] table")
        .split('[')
        .next()
        .expect("package fields");
    package
        .lines()
        .find_map(|line| {
            let line = line.trim();
            line.strip_prefix("version = \"")
                .and_then(|rest| rest.strip_suffix('"'))
        })
        .expect("package version")
}

#[test]
fn workspace_path_deps_have_crates_io_versions_matching_members() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = fs::read_to_string(manifest.join("Cargo.toml")).unwrap();
    let transpile = fs::read_to_string(manifest.join("crates/amber_transpile/Cargo.toml")).unwrap();
    let sandbox = fs::read_to_string(manifest.join("crates/amber_sandbox/Cargo.toml")).unwrap();
    let zed = fs::read_to_string(manifest.join("extensions/zed/Cargo.toml")).unwrap();

    let root_ver = first_package_version(&root);
    let transpile_ver = first_package_version(&transpile);
    let sandbox_ver = first_package_version(&sandbox);
    assert_eq!(
        root_ver, transpile_ver,
        "amber_transpile version must match root"
    );
    assert_eq!(
        root_ver, sandbox_ver,
        "amber_sandbox version must match root"
    );
    assert!(
        root.contains(&format!(
            "amber_transpile = {{ path = \"crates/amber_transpile\", version = \"{root_ver}\" }}"
        )),
        "root must depend on amber_transpile with path + version for cargo publish: {root}"
    );
    assert!(
        root.contains(&format!(
            "amber_sandbox = {{ path = \"crates/amber_sandbox\", version = \"{root_ver}\" }}"
        )),
        "root must depend on amber_sandbox with path + version for cargo publish: {root}"
    );

    for (name, toml) in [("amber_transpile", &transpile), ("amber_sandbox", &sandbox)] {
        assert!(
            toml.contains("license = \"MIT\""),
            "{name} must declare MIT license"
        );
        assert!(
            toml.contains("repository = \"https://github.com/zh30/amberjs\""),
            "{name} must declare the GitHub repository for crates.io"
        );
        assert!(
            toml.contains("description = \""),
            "{name} must have a crates.io description"
        );
        assert!(
            !toml.contains("publish = false"),
            "{name} must be publishable"
        );
    }
    assert!(
        zed.contains("publish = false"),
        "Zed extension must not be published to crates.io"
    );
}

#[test]
fn cargo_package_include_covers_src_and_types_not_huge_trees() {
    let cargo =
        fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    let include = cargo
        .split("include = [")
        .nth(1)
        .and_then(|rest| rest.split(']').next())
        .expect("include list");
    assert!(
        include.contains("/src/**"),
        "include must ship the whole src tree so the published crate builds: {include}"
    );
    assert!(
        include.contains("/types/**") || include.contains("/types/*.d.ts"),
        "include must ship types/ for include_str!(amberjs.d.ts): {include}"
    );
    assert!(
        include.contains("/build.rs") && include.contains("/Cargo.lock"),
        "published package must include build.rs and Cargo.lock: {include}"
    );
    for banned in [
        "node_modules",
        "benchmarks/",
        "/apps/",
        "/target/",
        "/docs/STAGE_",
    ] {
        assert!(
            !include.contains(banned),
            "include must not whitelist {banned}: {include}"
        );
    }
}

#[test]
fn crates_io_publish_is_ordered_and_idempotent_after_github_release() {
    let yaml = release_assets_yaml();
    let release_at = yaml
        .find("uses: softprops/action-gh-release")
        .expect("GitHub Release step");
    let publish_at = yaml
        .find("Publish to crates.io")
        .expect("crates.io publish step");
    assert!(
        publish_at > release_at,
        "crates.io publish must run after action-gh-release"
    );
    let publish = &yaml[publish_at..];
    let transpile = publish
        .find("amber_transpile")
        .expect("publish amber_transpile");
    let sandbox = publish
        .find("amber_sandbox")
        .expect("publish amber_sandbox");
    let root = publish
        .find("publish_one amberjs")
        .or_else(|| publish.find("-p amberjs"))
        .expect("publish amberjs");
    assert!(
        transpile < sandbox && sandbox < root,
        "publish order must be amber_transpile, amber_sandbox, amberjs"
    );
    assert!(
        publish.contains("already exists") && publish.contains("already uploaded"),
        "re-running a tag must skip versions already on crates.io"
    );
    assert!(
        publish.contains("--locked") && publish.contains("--token"),
        "cargo publish must use --locked and CARGO_REGISTRY_TOKEN"
    );
    assert!(
        publish.contains("CARGO_REGISTRY_TOKEN"),
        "publish must use the existing CARGO_REGISTRY_TOKEN secret"
    );
    assert!(
        !publish.contains("zed-amberjs"),
        "Zed extension crate must not be published"
    );
    let publish_step = yaml.split("Publish to crates.io").nth(1).unwrap_or("");
    let publish_step = publish_step
        .split("\n      - name:")
        .next()
        .unwrap_or(publish_step);
    assert!(
        !publish_step.contains("continue-on-error"),
        "crates.io publish must fail the job when the registry is down"
    );
}

#[test]
fn homebrew_formula_push_must_not_block_github_release() {
    let yaml = release_assets_yaml();
    let release_at = yaml
        .find("uses: softprops/action-gh-release")
        .expect("GitHub Release step");
    let commit_at = yaml
        .find("git push origin \"HEAD:${default_branch}\"")
        .expect("Homebrew formula push");
    assert!(
        commit_at > release_at,
        "Homebrew git push must run after action-gh-release so a ruleset block cannot drop the Release"
    );
}

#[test]
fn dockerfile_has_curl_for_rusty_v8_static_lib_download() {
    let docker =
        fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Dockerfile")).unwrap();
    assert!(
        docker.contains("curl") && docker.contains("python3"),
        "rusty_v8 0.22 build.rs downloads librusty_v8 with python then curl"
    );
    let ignore =
        fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".dockerignore"))
            .unwrap();
    assert!(
        ignore.contains("!build.rs"),
        "Docker context must include build.rs"
    );
}

/// Paths `include_str!` / `include_bytes!` load from outside `src/` must be in
/// the Docker build context. GHCR failed with:
/// `couldn't read src/../types/amberjs.d.ts`.
fn rust_include_assets_outside_src() -> Vec<PathBuf> {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let src = manifest.join("src");
    let mut files = Vec::new();
    collect_rs(&src, &mut files);
    let mut assets = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        for needle in ["include_str!(\"", "include_bytes!(\""] {
            let mut rest = text.as_str();
            while let Some(idx) = rest.find(needle) {
                let after = &rest[idx + needle.len()..];
                let end = after.find('"').expect("closing quote");
                let rel = &after[..end];
                let resolved = normalize_path(&file.parent().unwrap().join(rel));
                let src_norm = normalize_path(&src);
                if !resolved.starts_with(&src_norm) {
                    let stripped = resolved
                        .strip_prefix(normalize_path(&manifest).as_path())
                        .unwrap_or(&resolved)
                        .to_path_buf();
                    if !assets.contains(&stripped) {
                        assets.push(stripped);
                    }
                }
                rest = &after[end + 1..];
            }
        }
    }
    assets
}

fn normalize_path(path: &std::path::Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn collect_rs(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

#[test]
fn docker_context_includes_compile_time_assets() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let ignore = fs::read_to_string(manifest.join(".dockerignore")).unwrap();
    let dockerfile = fs::read_to_string(manifest.join("Dockerfile")).unwrap();
    let assets = rust_include_assets_outside_src();
    assert!(
        !assets.is_empty(),
        "expected at least types/amberjs.d.ts via include_str!"
    );
    for asset in &assets {
        let top = asset
            .components()
            .next()
            .unwrap()
            .as_os_str()
            .to_string_lossy();
        assert!(
            ignore.contains(&format!("!{top}/"))
                || ignore.contains(&format!("!{}", asset.display())),
            ".dockerignore must allow {asset:?}: {ignore}"
        );
        assert!(
            dockerfile.contains(&format!("COPY {top}"))
                || dockerfile.contains(&format!("COPY {}", asset.display())),
            "Dockerfile must COPY {top} so rustc can read {asset:?}: {dockerfile}"
        );
    }
    assert!(
        assets.iter().any(|p| p.ends_with("types/amberjs.d.ts")),
        "scanner missed types/amberjs.d.ts: {assets:?}"
    );
}

#[test]
fn dependabot_ignores_windows_sys_past_0_52() {
    let yaml = fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".github/dependabot.yml"),
    )
    .unwrap();
    assert!(
        yaml.contains("dependency-name: windows-sys") && yaml.contains(">=0.53.0"),
        "windows-sys 0.61 breaks HMODULE/Win32 module layout locked to 0.52: {yaml}"
    );
}

#[test]
fn macos_x86_64_asset_job_cross_compiles_on_self_hosted_arm() {
    let yaml = release_assets_yaml();

    assert!(
        !yaml.contains("macos-13"),
        "macos-13 was retired 2025-12-04; the Intel macOS asset job would never start"
    );

    let intel_block = yaml
        .split("include:")
        .nth(1)
        .expect("matrix include")
        .split("steps:")
        .next()
        .expect("steps");

    // x86_64 macOS is cross-compiled on the self-hosted Apple Silicon runner.
    // macos-15-intel was dropped to avoid the retired / scarce Intel runner.
    assert!(
        intel_block.contains("amber-macos")
            && intel_block.contains("target: x86_64-apple-darwin")
            && !intel_block.contains("os: macos-latest")
            && !intel_block.contains("macos-15-intel"),
        "x86_64-apple-darwin must be built on the self-hosted ARM runner, not macos-15-intel: {intel_block}"
    );
}

#[test]
fn macos_release_jobs_install_and_export_openssl() {
    let yaml = release_assets_yaml();
    assert!(
        yaml.contains("brew install openssl@3") && yaml.contains("pkg-config"),
        "macOS release jobs must brew install openssl@3 and pkg-config"
    );
    assert!(
        yaml.contains("OPENSSL_DIR") && yaml.contains("PKG_CONFIG_PATH"),
        "macOS release jobs must export OPENSSL_DIR and PKG_CONFIG_PATH for openssl-sys"
    );
    assert!(
        yaml.contains("darwin64-x86_64-cc") && yaml.contains("lipo -info"),
        "x86_64-apple-darwin must build/verify an x86_64 OpenSSL, not ARM Homebrew libs"
    );
    assert!(
        yaml.contains("a8f84a39918ec6415ce765d9b429d313ba97b8143169c172e734b9514464f5b2"),
        "x86_64 OpenSSL tarball SHA-256 must stay pinned"
    );
    assert!(
        yaml.contains("Install OpenSSL (macOS)") && yaml.contains("Configure OpenSSL env (macOS)"),
        "macOS OpenSSL install/env steps must be named in the workflow (inline, not a new tag script)"
    );
    assert!(
        !yaml.contains("./scripts/macos_openssl_env"),
        "do not call a repo script for macOS OpenSSL; workflow_dispatch checks out the tag"
    );
}

#[test]
fn windows_smoke_openssl_does_not_use_chocolatey() {
    let yaml = ci_yaml();
    assert!(
        !yaml.contains("macos-latest"),
        "CI must use the self-hosted macOS job, not GitHub-hosted macos-latest"
    );
    assert!(
        yaml.contains("release-build-macos:") && yaml.contains("amber-macos"),
        "CI must have exactly one macOS release job on the self-hosted runner"
    );

    let smoke = yaml
        .split("windows-smoke:")
        .nth(1)
        .expect("windows-smoke job")
        .split("\n  audit:")
        .next()
        .expect("audit job follows windows-smoke");
    assert!(
        smoke.contains("runs-on: windows-latest"),
        "Windows Smoke must stay on windows-latest: {smoke}"
    );
    assert!(
        !smoke.lines().any(|line| {
            let trimmed = line.trim();
            trimmed.starts_with("run:") && trimmed.contains("choco")
        }),
        "Windows Smoke must not install OpenSSL with Chocolatey: {smoke}"
    );
    assert!(
        !smoke.lines().any(|line| {
            let trimmed = line.trim();
            !trimmed.starts_with('#')
                && (trimmed.contains("slproweb.com") || trimmed.contains("Win64OpenSSL-"))
        }),
        "Windows Smoke run steps must not download a Shining Light installer: {smoke}"
    );
    assert!(
        smoke.contains("./scripts/windows_openssl_env.ps1 -Mode install"),
        "Windows Smoke must install OpenSSL through the shared script"
    );
    assert!(
        smoke.contains("./scripts/windows_openssl_env.ps1 -Mode configure"),
        "Windows Smoke must still export OPENSSL_* before the release build"
    );
    assert!(
        smoke.contains("cargo build --release"),
        "Windows Smoke must still build the release binary"
    );
    assert!(
        smoke.contains("CARGO_PROFILE_RELEASE_LTO: thin")
            && smoke.contains("CARGO_PROFILE_RELEASE_CODEGEN_UNITS: 8"),
        "Windows Smoke must override fat LTO for CI speed without changing Cargo.toml"
    );
    assert!(
        smoke.contains("Swatinem/rust-cache@v2"),
        "Windows Smoke must use rust-cache for registry/target restores"
    );

    let script = fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/windows_openssl_env.ps1"),
    )
    .unwrap();
    assert!(
        script.contains("openssl:x64-windows-static-md"),
        "missing vcpkg fallback triplet"
    );
    assert!(
        script.contains("[string]$Mode = \"configure\""),
        "Release Assets calls the script with no args and must keep configuring"
    );
    assert!(
        !script.contains("choco install") && !script.contains("slproweb.com"),
        "the OpenSSL script must not call Chocolatey or a Shining Light URL"
    );
    for part in ["lib", "VC", "x64", "MD", "libcrypto.lib"] {
        assert!(
            script.contains(part),
            "script must select the MSVC x64 MD import lib ({part})"
        );
    }

    let release = release_assets_yaml();
    assert!(
        release.contains("Cache vcpkg OpenSSL (Windows)"),
        "Release Assets must cache vcpkg OpenSSL on Windows"
    );
    assert!(
        release.contains("./scripts/windows_openssl_env.ps1 -Mode install"),
        "Release Assets must install Windows OpenSSL through the shared script (vcpkg fallback inside)"
    );
    assert!(
        release.contains("Configure OpenSSL env (Windows)")
            && release.lines().any(|line| {
                line.contains("./scripts/windows_openssl_env.ps1")
                    && !line.contains("-Mode install")
            }),
        "Release Assets must still run the default configure step after install"
    );
    assert!(
        release.contains("tags: [\"v*\"]") && release.contains("workflow_dispatch:"),
        "macOS signing/release jobs must stay on v* tags or workflow_dispatch"
    );
}

#[test]
fn ci_gates_are_fail_closed_and_cover_oses() {
    let yaml = ci_yaml();
    assert!(
        !yaml.contains("continue-on-error: true"),
        "cargo-audit must fail closed"
    );
    assert!(
        !yaml.contains("::warning::feature"),
        "feature matrix must not swallow compile failures"
    );
    assert!(
        yaml.contains("for feat in benchmarks observability"),
        "feature matrix must list only features that currently compile (not empty ai)"
    );
    let scope =
        fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("docs/CURRENT_SCOPE.md"))
            .unwrap();
    assert!(
        scope.contains("`benchmarks` and `observability` are in the CI compile matrix")
            || scope.contains("benchmarks") && scope.contains("observability"),
        "CURRENT_SCOPE must describe the CI feature matrix"
    );
    assert!(
        yaml.contains("cargo-deny") || yaml.contains("deny-action"),
        "CI must run cargo-deny"
    );
    assert!(
        yaml.contains("wintertc_compliance_tests"),
        "CI must run WinterTC tests as a named step"
    );
    assert!(yaml.contains("windows-latest"), "CI must smoke Windows");
    assert!(
        yaml.contains("Library tests on macOS") || yaml.contains("cargo test --lib --tests"),
        "macOS must run tests, not only --version"
    );
    assert!(
        yaml.contains("run: cargo audit")
            || yaml.contains("audit-check")
            || yaml.contains("cargo deny"),
        "CI must run cargo-audit or cargo-deny"
    );
    assert!(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(".cargo/audit.toml")
            .is_file(),
        "pre-existing advisories must be listed in .cargo/audit.toml so new IDs still fail CI"
    );
}

#[test]
fn contract_steps_run_in_the_required_checks_job() {
    let yaml = ci_yaml();
    assert!(
        yaml.contains("name: Format, Lint, Test, Package")
            && yaml.contains("name: Release Build (ubuntu-latest)"),
        "the main ruleset requires these exact check names"
    );
    assert!(
        yaml.contains("name: Release Build (macos-self-hosted)")
            && yaml.contains("release-build-macos:"),
        "macOS release smoke is a separate self-hosted job (not a required matrix leg)"
    );

    let (checks, other_jobs) = yaml
        .split_once("\n  release-build:")
        .expect("release-build job follows checks");
    assert!(
        checks.contains("cargo test --test vm_newcontext_contract_tests"),
        "the vm runInNewContext contract must run in the required checks job"
    );
    assert!(
        !other_jobs.contains("_contract_tests"),
        "contract tests outside the checks job do not block merges"
    );
    assert!(
        !yaml.contains("Preview contract"),
        "every contract pinned in ci.yml is Stable in docs/CURRENT_SCOPE.md"
    );
}

#[test]
fn docker_workflow_publishes_ghcr_on_v_tags() {
    let yaml = docker_yaml();
    assert!(
        yaml.contains("ghcr.io/zh30/amberjs"),
        "image must target ghcr.io/zh30/amberjs"
    );
    assert!(
        yaml.contains("tags: [\"v*\"]") || yaml.contains("tags: ['v*']"),
        "GHCR workflow must trigger on v* tags"
    );
    assert!(
        yaml.contains("push: true"),
        "GHCR workflow must push, not only load: true"
    );
    assert!(
        yaml.contains("docker run --rm") && yaml.contains("--version"),
        "image job must smoke amber --version"
    );
    assert!(
        !yaml.contains("docker run --rm ${{ env.IMAGE }}:ci --version")
            || dockerfile_has_amber_entrypoint(),
        "docker run IMAGE --version requires ENTRYPOINT [\"amber\"]; otherwise --version replaces CMD"
    );
    assert!(
        yaml.contains("amd64-only") || yaml.contains("linux/amd64 only"),
        "GHCR must document amd64-only rather than a fake dual-arch tag"
    );
    assert!(
        !yaml.contains("linux/arm64"),
        "do not advertise linux/arm64 unless a real arm64 build exists"
    );
}

#[test]
fn dockerfile_entrypoint_is_amber_so_docker_run_version_works() {
    let docker = dockerfile_text();
    assert!(
        docker.contains("ENTRYPOINT [\"amber\"]"),
        "GHCR smoke is `docker run IMAGE --version`; that only works with ENTRYPOINT amber: {docker}"
    );
    assert!(
        docker.contains("CMD [\"serve\""),
        "default container args must be serve host/port, not a second amber executable: {docker}"
    );
    assert!(
        !docker.contains("CMD [\"amber\", \"serve\""),
        "CMD must not start with amber once ENTRYPOINT is amber (would become `amber amber serve`)"
    );
}

#[test]
fn dependabot_covers_cargo_and_github_actions() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".github/dependabot.yml");
    let yaml = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    assert!(yaml.contains("package-ecosystem: cargo"));
    assert!(yaml.contains("package-ecosystem: github-actions"));
}

#[test]
fn homebrew_formula_points_at_github_release_assets() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Formula/amber.rb");
    let formula =
        fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    for asset in [
        "amber-v#{version}-aarch64-apple-darwin.tar.gz",
        "amber-v#{version}-x86_64-apple-darwin.tar.gz",
        "amber-v#{version}-aarch64-unknown-linux-gnu.tar.gz",
        "amber-v#{version}-x86_64-unknown-linux-gnu.tar.gz",
    ] {
        assert!(
            formula.contains(asset),
            "Homebrew formula missing asset {asset}"
        );
    }
    assert!(formula.contains("https://github.com/zh30/amberjs/releases/download/"));
    assert!(
        formula.contains("on_macos do"),
        "formula must keep separate Darwin URLs for arm64 vs Intel Homebrew"
    );
}

#[test]
fn generate_release_notes_detects_aarch64_linux_before_generic_linux() {
    let script =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/generate_release_notes.py");
    let output = Command::new("python3")
        .arg("-c")
        .arg(format!(
            r#"
import importlib.util
spec = importlib.util.spec_from_file_location("grn", r"{script}")
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)
assert mod.detect_target_platform("amber-v1.8.0-aarch64-unknown-linux-gnu.tar.gz") == "Linux (aarch64)", mod.detect_target_platform("amber-v1.8.0-aarch64-unknown-linux-gnu.tar.gz")
assert mod.detect_target_platform("amber-v1.8.0-x86_64-unknown-linux-gnu.tar.gz") == "Linux (x86_64)"
print("ok")
"#,
            script = script.display()
        ))
        .output()
        .expect("python detect_target_platform");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "detect_target_platform: {stderr}{stdout}"
    );
}

#[test]
fn install_sh_maps_unix_platforms_to_release_targets() {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("install.sh");
    let cases = [
        ("Darwin", "arm64", "aarch64-apple-darwin"),
        ("Darwin", "x86_64", "x86_64-apple-darwin"),
        ("Linux", "x86_64", "x86_64-unknown-linux-gnu"),
        ("Linux", "aarch64", "aarch64-unknown-linux-gnu"),
    ];
    for (os, arch, expected) in cases {
        let output = Command::new("sh")
            .arg(&script)
            .arg("--print-platform")
            .env("AMBER_UNAME_S", os)
            .env("AMBER_UNAME_M", arch)
            .output()
            .expect("run install.sh --print-platform");
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "install.sh --print-platform {os}/{arch} failed: {stderr}"
        );
        assert_eq!(stdout, expected, "platform mapping for {os}/{arch}");
        assert!(
            !stderr.contains("prebuilt Linux arm64 archive is not available yet"),
            "Linux aarch64 must be supported"
        );
    }

    let ps1 = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("install.ps1");
    let ps1_text = fs::read_to_string(&ps1).expect("install.ps1");
    assert!(ps1_text.contains("x86_64-pc-windows-msvc.zip"));
    assert!(ps1_text.contains("amber.exe"));
    assert!(
        ps1_text.contains("bee-$Version-$Target.zip") && ps1_text.contains("bee.exe"),
        "install.ps1 must fall back to legacy bee- zip / bee.exe"
    );
}

#[test]
fn windows_sys_imports_match_v0_52_modules() {
    let cpu = fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/nodejs_core/process.rs"),
    )
    .unwrap();
    assert!(
        cpu.contains("use windows_sys::Win32::System::Threading::GetCurrentProcess"),
        "GetCurrentProcess must come from Threading on windows-sys 0.52"
    );
    assert!(
        cpu.contains("use windows_sys::Win32::System::ProcessStatus::{")
            && cpu.contains("GetProcessMemoryInfo")
            && cpu.contains("PROCESS_MEMORY_COUNTERS"),
        "GetProcessMemoryInfo/PROCESS_MEMORY_COUNTERS must come from ProcessStatus"
    );
    assert!(
        !cpu.contains("Win32::Foundation::GetCurrentProcess"),
        "GetCurrentProcess is not in Foundation in windows-sys 0.52"
    );
    assert!(
        !cpu.contains("Diagnostics::Debug::{\n            GetProcessMemoryInfo"),
        "GetProcessMemoryInfo is not in Diagnostics::Debug in windows-sys 0.52"
    );
    assert!(
        !cpu.contains("Diagnostics::Process::GetProcessTimes"),
        "Win32::System::Diagnostics::Process does not exist"
    );
}

fn snippet_after(src: &str, needle: &str, len: usize) -> String {
    let idx = src
        .find(needle)
        .unwrap_or_else(|| panic!("missing `{needle}`"));
    src[idx..src.len().min(idx + len)].to_string()
}

#[test]
fn windows_hmodule_is_isize_not_pointer() {
    let napi =
        fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/napi/mod.rs"))
            .unwrap();
    let napi_load = snippet_after(&napi, "LoadLibraryA", 280);
    assert!(
        napi_load.contains("if handle == 0"),
        "LoadLibraryA HMODULE must be compared to 0: {napi_load}"
    );
    assert!(
        !napi_load.contains("is_null()"),
        "HMODULE (isize) has no is_null(): {napi_load}"
    );

    let ffi = fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/ffi/mod.rs"))
        .unwrap();
    assert!(
        ffi.contains("handle: windows_sys::Win32::Foundation::HMODULE"),
        "ffi DynamicLibrary stores HMODULE"
    );
    let ffi_load = snippet_after(&ffi, "LoadLibraryA", 420);
    assert!(
        ffi_load.contains("if handle == 0"),
        "ffi LoadLibraryA HMODULE must be compared to 0: {ffi_load}"
    );
    assert!(
        !ffi_load.contains("is_null()") && !ffi_load.contains("null_mut()"),
        "ffi LoadLibraryA must not treat HMODULE as a pointer: {ffi_load}"
    );
    let ffi_free = snippet_after(&ffi, "FreeLibrary", 220);
    assert!(
        ffi.contains("use windows_sys::Win32::Foundation::FreeLibrary"),
        "windows-sys 0.52 FreeLibrary is in Foundation, not LibraryLoader: {ffi_free}"
    );
    assert!(
        !ffi.contains("LibraryLoader::FreeLibrary"),
        "LibraryLoader has FreeLibraryAndExitThread, not FreeLibrary: {ffi_free}"
    );
    assert!(
        ffi.contains("if self.handle != 0") && ffi.contains("self.handle = 0"),
        "ffi FreeLibrary path must use integer 0 for HMODULE"
    );
    assert!(
        !ffi_free.contains("is_null()") && !ffi_free.contains("null_mut()"),
        "ffi FreeLibrary must not treat HMODULE as a pointer: {ffi_free}"
    );
}

#[test]
fn windows_os_uptime_uses_gettickcount64_not_sys_info_boottime() {
    let os =
        fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/nodejs_core/os.rs"))
            .unwrap();
    let uptime = snippet_after(&os, "fn os_uptime_callback", 900);
    assert!(
        uptime.contains("GetTickCount64"),
        "Windows os.uptime must use GetTickCount64: {uptime}"
    );
    assert!(
        uptime.contains("cfg(windows)") && uptime.contains("sys_info::boottime"),
        "sys_info::boottime is cfg(not(windows)) and must stay off the Windows path: {uptime}"
    );
    let cargo =
        fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    assert!(
        cargo.contains("Win32_System_SystemInformation"),
        "GetTickCount64 needs windows-sys feature Win32_System_SystemInformation"
    );
}

/// windows-sys 0.52 does not export `GetComputerNameW` from SystemInformation
/// or `gai_strerrorA` from WinSock. `ws2_32.lib` also lacks `gai_strerrorA`
/// (`LNK2019`), so the Windows error text uses `FormatMessageA`.
#[test]
fn windows_hostname_and_dns_match_windows_sys_0_52() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let os = fs::read_to_string(root.join("src/nodejs_core/os.rs")).unwrap();
    let dns = fs::read_to_string(root.join("src/nodejs_core/dns.rs")).unwrap();
    let cargo = fs::read_to_string(root.join("Cargo.toml")).unwrap();

    let host = snippet_after(&os, "fn host_hostname", 1200);
    assert!(
        host.contains("Win32::System::WindowsProgramming::GetComputerNameW"),
        "GetComputerNameW is in WindowsProgramming on windows-sys 0.52: {host}"
    );
    assert!(
        !host.contains("SystemInformation::GetComputerNameW"),
        "SystemInformation has GetComputerNameExW, not GetComputerNameW: {host}"
    );
    assert!(
        cargo.contains("Win32_System_WindowsProgramming"),
        "GetComputerNameW needs windows-sys feature Win32_System_WindowsProgramming"
    );

    let reverse = snippet_after(&dns, "#[cfg(windows)]\nfn reverse_lookup_addr", 2200);
    assert!(
        reverse.contains("getnameinfo"),
        "dns.reverse must stay a real getnameinfo PTR lookup: {reverse}"
    );
    assert!(
        !reverse.contains("*mut i8"),
        "windows-sys 0.52 PSTR is *mut u8: {reverse}"
    );
    assert!(
        !dns.contains("fn gai_strerrorA") && !dns.contains("#[link(name = \"ws2_32\")]"),
        "do not link gai_strerrorA; Windows Smoke fails with LNK2019 __imp_gai_strerrorA"
    );
    assert!(
        dns.contains("fn windows_gai_strerror") && dns.contains("FormatMessageA"),
        "Windows getnameinfo errors use FormatMessageA, the SDK inline gai_strerror"
    );

    let servers = snippet_after(&dns, "fn read_windows_dns_servers", 1400);
    assert!(
        servers.contains("*const IP_ADDR_STRING"),
        "DnsServerList cursor must name IP_ADDR_STRING (Next is *mut): {servers}"
    );
}

#[test]
fn linux_amber_exports_napi_symbols_via_per_binary_flag() {
    let build = fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("build.rs"))
        .expect("build.rs");
    assert!(
        build.contains("cargo:rustc-link-arg-bin=amber=-Wl,--export-dynamic"),
        "Linux N-API addons resolve napi_* from amber dynsym; flag must be per-binary: {build}"
    );
    assert!(
        build.contains("linux"),
        "export-dynamic is an ELF requirement, not a global rustflag: {build}"
    );
    let cargo_config =
        fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".cargo/config.toml"))
            .unwrap_or_default();
    assert!(
        !cargo_config.contains("rdynamic") && !cargo_config.contains("export-dynamic"),
        "do not put -rdynamic in .cargo/config.toml (breaks rust-crypto): {cargo_config}"
    );
}

#[test]
fn debugger_docs_describe_inspect_not_stage59_debug() {
    let debugger = fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("docs/DEBUGGER_USAGE.md"),
    )
    .unwrap();
    assert!(debugger.contains("amber run --inspect"));
    assert!(debugger.contains("amber run --inspect-brk"));
    assert!(debugger.contains("9229"));
    assert!(
        !debugger.contains("当前 public CLI 仅暴露 `amber debug"),
        "DEBUGGER_USAGE.md must not claim amber debug is the public inspector"
    );
    assert!(
        !debugger.contains("v0.1.0 Stage 59"),
        "DEBUGGER_USAGE.md must not describe Stage 59 as current"
    );

    let cli = fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("docs/CLI_USAGE_GUIDE.md"),
    )
    .unwrap();
    assert!(cli.contains("--inspect-brk"));
    assert!(cli.contains("--https"));
    assert!(
        cli.contains("--parallel"),
        "CLI guide must document --parallel"
    );
    assert!(
        cli.contains("isolate") || cli.contains("并行") || cli.contains("parallel"),
        "CLI guide must describe file-level parallel test workers"
    );
}

#[test]
fn homebrew_updater_writes_nonzero_sha256_and_refuses_zeros() {
    let script =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/update_homebrew_formula.py");
    let formula_src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Formula/amber.rb");
    let dir = tempfile::tempdir().unwrap();
    let release = dir.path().join("release");
    fs::create_dir_all(&release).unwrap();
    let formula = dir.path().join("amber.rb");
    fs::copy(&formula_src, &formula).unwrap();

    let version = "1.11.0";
    for target in [
        "aarch64-apple-darwin",
        "x86_64-apple-darwin",
        "aarch64-unknown-linux-gnu",
        "x86_64-unknown-linux-gnu",
    ] {
        fs::write(
            release.join(format!("amber-v{version}-{target}.tar.gz")),
            format!("dummy-{target}-payload"),
        )
        .unwrap();
    }

    let output = Command::new("python3")
        .args([
            script.to_str().unwrap(),
            "--formula",
            formula.to_str().unwrap(),
            "--release-dir",
            release.to_str().unwrap(),
            "--version",
            version,
            "--write",
        ])
        .output()
        .expect("update_homebrew_formula.py");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "homebrew updater failed: {stderr}");
    let text = fs::read_to_string(&formula).unwrap();
    assert!(text.contains("version \"1.11.0\""));
    assert!(!text.contains("0000000000000000000000000000000000000000000000000000000000000000"));
    assert!(text.contains("sha256 \""));
    for line in text.lines() {
        if line.trim().starts_with("sha256") {
            assert!(
                !line.contains("\"0000"),
                "sha256 must not be all zeros: {line}"
            );
        }
    }
}

#[test]
fn homebrew_updater_requires_darwin_archives_with_macos_release_ci_enabled() {
    let script =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/update_homebrew_formula.py");
    let formula_src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Formula/amber.rb");
    let dir = tempfile::tempdir().unwrap();
    let release = dir.path().join("release");
    fs::create_dir_all(&release).unwrap();
    let formula = dir.path().join("amber.rb");
    fs::copy(&formula_src, &formula).unwrap();

    let version = "1.11.0";
    for target in [
        "aarch64-unknown-linux-gnu",
        "x86_64-unknown-linux-gnu",
        "aarch64-apple-darwin",
        "x86_64-apple-darwin",
    ] {
        fs::write(
            release.join(format!("amber-v{version}-{target}.tar.gz")),
            format!("dummy-{target}-payload"),
        )
        .unwrap();
    }
    let run = |release: &PathBuf| {
        Command::new("python3")
            .args([
                script.to_str().unwrap(),
                "--formula",
                formula.to_str().unwrap(),
                "--release-dir",
                release.to_str().unwrap(),
                "--version",
                version,
                "--write",
            ])
            .output()
            .expect("update_homebrew_formula.py")
    };
    let output = run(&release);
    assert!(
        output.status.success(),
        "five-archive release must update every formula platform: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let linux_only = dir.path().join("linux-only");
    fs::create_dir_all(&linux_only).unwrap();
    for target in ["aarch64-unknown-linux-gnu", "x86_64-unknown-linux-gnu"] {
        fs::write(
            linux_only.join(format!("amber-v{version}-{target}.tar.gz")),
            format!("dummy-{target}-payload"),
        )
        .unwrap();
    }
    assert!(
        !run(&linux_only).status.success(),
        "missing Darwin archives must fail closed now that release-assets builds them"
    );

    let missing_linux = dir.path().join("empty");
    fs::create_dir_all(&missing_linux).unwrap();
    assert!(
        !run(&missing_linux).status.success(),
        "missing Linux archives must still fail closed"
    );
}

#[test]
fn npm_trusted_publishing_uses_npm_11_and_oidc_not_npm_token() {
    let yaml = release_assets_yaml();
    let npm = yaml
        .split("Publish to npm")
        .nth(1)
        .expect("npm publish step")
        .split("\n  republish-npm:")
        .next()
        .expect("publish-release npm block");
    assert!(
        yaml.contains("package-manager-cache: false"),
        "setup-node must disable package-manager-cache per npm Trusted Publishing docs"
    );
    assert!(
        yaml.contains("actions/setup-node@v7"),
        "npm publish must use setup-node v7"
    );
    assert!(
        yaml.contains("Upgrade npm for Trusted Publishing")
            && yaml.contains("npm install -g npm@11.5.1")
            && yaml.contains("npm --version"),
        "release must upgrade npm and log npm --version before publish"
    );
    assert!(
        yaml.contains("id-token: write"),
        "workflow/job must grant id-token: write for OIDC"
    );
    assert!(
        npm.contains("unset NODE_AUTH_TOKEN NPM_TOKEN"),
        "publish must drop token env so OIDC is used, not a stale NPM_TOKEN secret"
    );
    assert!(
        !yaml.contains("secrets.NPM_TOKEN"),
        "release-assets must not reference secrets.NPM_TOKEN"
    );
    assert!(
        npm.contains("(cd \"$dir\" && npm publish)"),
        "provenance comes from publishConfig; do not require redundant CLI flags"
    );
    let types = fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("packages/types/package.json"),
    )
    .unwrap();
    let cli = fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("packages/amberjs/package.json"),
    )
    .unwrap();
    for pkg in [&types, &cli] {
        assert!(
            pkg.contains("\"url\": \"https://github.com/zh30/amberjs.git\""),
            "npm repository.url must match the GitHub repo"
        );
        assert!(
            pkg.contains("\"provenance\": true"),
            "publishConfig.provenance must be set"
        );
    }
}

#[test]
fn workflow_dispatch_can_republish_npm_only() {
    let yaml = release_assets_yaml();
    assert!(
        yaml.contains("republish_npm_only:"),
        "workflow_dispatch must expose npm-only republish"
    );
    assert!(
        yaml.contains("name: Republish npm only"),
        "dedicated job must run npm publish without full release"
    );
}

#[test]
fn winget_manifest_installer_url_uses_windows_zip() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("manifests/winget/zh30.amber.yaml");
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    assert!(
        text.contains("x86_64-pc-windows-msvc.zip"),
        "winget InstallerUrl must use the Windows zip name"
    );
    assert!(text.contains("amber-v"));
}
