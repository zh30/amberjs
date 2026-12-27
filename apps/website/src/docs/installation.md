---
title: "Installation"
nav: "Installation"
subtitle: "Install the amber binary from a release archive, or build it from source with Cargo."
status: "stable"
id: "installation"
---

## Recommended: shell installer

### macOS and Linux

```bash
curl -fsSL https://get.amberjs.com/install.sh | sh
```

The script downloads the release archive for your OS and CPU from GitHub Releases and installs it as `~/.amber/bin/amber`. Add that directory to your `PATH` if the script asks you to.

You can change what it installs with environment variables:

| Variable | Default | Purpose |
| :--- | :--- | :--- |
| `AMBER_VERSION` | latest release | Tag to install, for example `v1.17.0` |
| `AMBER_INSTALL_DIR` | `~/.amber/bin` | Where the `amber` binary goes |
| `AMBER_REPO` | `zh30/amberjs` | GitHub repository to download from |

```bash
AMBER_VERSION=v1.17.0 AMBER_INSTALL_DIR=~/.local/bin sh -c "$(curl -fsSL https://get.amberjs.com/install.sh)"
```

### Windows

```powershell
irm https://get.amberjs.com/install.ps1 | iex
```

The PowerShell script installs `amber.exe` under `%LOCALAPPDATA%\amber\bin`. It honors the same `AMBER_VERSION`, `AMBER_INSTALL_DIR`, and `AMBER_REPO` variables.

## npm registry (`@amber-runtime`)

On every `v*` release, CI publishes two public npm packages under the **`@amber-runtime`** scope (Trusted Publishing + provenance):

| Package | Purpose |
| :--- | :--- |
| `@amber-runtime/types` | TypeScript declarations (`amberjs.d.ts`) for tooling and editors |
| `@amber-runtime/cli` | Scoped registry name for the project (version tracks the release tag) |

```bash
npm install @amber-runtime/types --save-dev
```

**Important:** `@amber-runtime/cli` does **not** currently expose an `amber` binary through `npm install` or `npx`. Install the **`amber` executable** with the shell installers above or from a GitHub Release archive. The runtime command is always **`amber`**, not legacy `bee` / `beejs` names.

Project dependencies for your own JS/TS code still use normal `npm install` in your app; Amber’s **`amber install`** command (Stable G3) installs direct `package.json` dependencies into `node_modules` — that is separate from installing the Amber binary.

## Homebrew

The repository ships [`Formula/amber.rb`](https://github.com/zh30/amberjs/blob/main/Formula/amber.rb), aligned with GitHub Release assets (`amber-v<version>-<target>.tar.gz`).

### Linux (Homebrew on Linux)

Linux **x86_64** and **aarch64** gnu SHA256 values in the formula track published releases. If you already use [Homebrew on Linux](https://docs.brew.sh/Homebrew-on-Linux), you can install from a git checkout:

```bash
git clone https://github.com/zh30/amberjs
cd amberjs
brew install ./Formula/amber.rb
```

A dedicated third-party tap (`zh30/homebrew-tap`) is **not** published yet. When it ships, this page will document a one-line `brew install` recipe.

### macOS

The same formula defines separate **Apple Silicon** and **Intel** Darwin URLs. macOS SHA256 lines are rewritten when a tag release builds both Darwin archives on the project’s **self-hosted** `amber-macos` runner (see [AMB-63 / #388](https://github.com/zh30/amberjs/pull/388)). Until the formula carries non-zero Darwin hashes for your target version, use the **curl installer** above.

## Build from source

Building from source is the most direct path and is part of the Stable scope.

```bash
git clone https://github.com/zh30/amberjs
cd amberjs
cargo build --release
./target/release/amber --version
```

The repository pins its Rust toolchain in `rust-toolchain.toml`. The first build downloads a prebuilt V8 library through the `v8` crate, so it needs network access.

## Release assets

Each GitHub release is defined to publish archives for Linux, macOS, and Windows, plus checksums, an SBOM, and cosign signatures. macOS archives are built on a self-hosted Apple Silicon runner, so a tag publish includes them when that machine is online. The archives are named `amber-v<version>-<target>`.

## Other channels

- **winget:** an in-repository manifest exists; it is not submitted to [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs) yet.
- **GHCR:** `ghcr.io/zh30/amberjs` (linux/amd64 only) is an **Experimental** container channel — not recommended for general installs in this manual.

## Compatibility signals (not install steps)

- **Node conformance** (`tests/conformance/`, scorecard on `main`) is the release gate for built-in Node/Web behavior (currently **64/64 PASS**; CI fails below PASS ≥ 55 or any FAIL/SKIP).
- **npm ecosystem smoke** (`tests/npm_smoke/`, **39** pinned third-party packages) compares Amber to Node on small scripts and records results in `failure_table.md`. It is CI infrastructure (**npm-01**) and **does not** replace the conformance gate.

## Verify the install

```bash
amber --version
amber eval "1 + 1"
```