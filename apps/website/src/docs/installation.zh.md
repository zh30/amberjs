---
title: "安装"
nav: "安装"
subtitle: "从发布包安装 amber，或用 Cargo 从源码构建。"
status: "stable"
id: "installation"
---

## 推荐：脚本安装

### macOS 与 Linux

```bash
curl -fsSL https://get.amberjs.com/install.sh | sh
```

脚本会从 GitHub Releases 下载适合当前系统和 CPU 的发布包，并安装为 `~/.amber/bin/amber`。如果脚本提示，请把该目录加入 `PATH`。

可以用环境变量调整安装行为：

| 变量 | 默认值 | 作用 |
| :--- | :--- | :--- |
| `AMBER_VERSION` | 最新版本 | 要安装的标签，例如 `v1.17.0` |
| `AMBER_INSTALL_DIR` | `~/.amber/bin` | `amber` 的安装目录 |
| `AMBER_REPO` | `zh30/amberjs` | 下载所用的 GitHub 仓库 |

```bash
AMBER_VERSION=v1.17.0 AMBER_INSTALL_DIR=~/.local/bin sh -c "$(curl -fsSL https://get.amberjs.com/install.sh)"
```

### Windows

```powershell
irm https://get.amberjs.com/install.ps1 | iex
```

PowerShell 脚本会把 `amber.exe` 安装到 `%LOCALAPPDATA%\amber\bin`，同样支持 `AMBER_VERSION`、`AMBER_INSTALL_DIR` 和 `AMBER_REPO`。

## npm 注册表（`@amber-runtime`）

每个 `v*` 标签发布时，CI 会向 npm 发布 **`@amber-runtime`** 作用域下的两个公开包（Trusted Publishing + provenance）：

| 包 | 用途 |
| :--- | :--- |
| `@amber-runtime/types` | 运行时的 TypeScript 声明（`amberjs.d.ts`） |
| `@amber-runtime/cli` | 项目的作用域注册表名称（版本与 release 标签同步） |

```bash
npm install @amber-runtime/types --save-dev
```

**说明：** `@amber-runtime/cli` **目前不会**通过 `npm install` 或 `npx` 提供 `amber` 可执行文件。请用上方脚本安装器或 GitHub Release 压缩包安装 **`amber` 二进制**。命令名始终是 **`amber`**，不是历史的 `bee` / `beejs`。

你自己项目里的 npm 依赖仍用常规 `npm install`；运行时的 **`amber install`**（Stable G3）用于从 `package.json` 安装直接依赖到 `node_modules`，与安装 Amber 二进制是两回事。

## Homebrew

仓库提供 [`Formula/amber.rb`](https://github.com/zh30/amberjs/blob/main/Formula/amber.rb)，与 GitHub Release 资产（`amber-v<version>-<target>.tar.gz`）一致。

### Linux（Linux 上的 Homebrew）

公式中 **x86_64** 与 **aarch64** gnu 的 SHA256 与已发布版本对齐。若已安装 [Homebrew on Linux](https://docs.brew.sh/Homebrew-on-Linux)，可在克隆仓库后执行：

```bash
git clone https://github.com/zh30/amberjs
cd amberjs
brew install ./Formula/amber.rb
```

专用 tap（`zh30/homebrew-tap`）**尚未发布**；发布后此处会补充一行 `brew install` 说明。

### macOS

同一公式包含 Apple Silicon 与 Intel 的 Darwin 下载地址。当 tag 发布在自建 **`amber-macos`**  runner 上产出两份 Darwin 压缩包后，CI 会回写 macOS SHA256（参见 [AMB-63 / #388](https://github.com/zh30/amberjs/pull/388)）。在目标版本的 Darwin 哈希仍为占位零值前，请用上方 **curl 安装脚本**。

## 从源码构建

从源码构建是最直接的方式，也属于 Stable 范围。

```bash
git clone https://github.com/zh30/amberjs
cd amberjs
cargo build --release
./target/release/amber --version
```

仓库在 `rust-toolchain.toml` 中固定了 Rust 工具链。首次构建会通过 `v8` crate 下载预编译的 V8 库，因此需要联网。

## 发布产物

每个 GitHub Release 都会发布 Linux、macOS、Windows 的压缩包，以及校验和、SBOM 和 cosign 签名。macOS 包在自建 Apple Silicon runner 上构建；机器在线时 tag 发布会包含它们。压缩包命名为 `amber-v<version>-<target>`。

## 其他渠道

- **winget：** 仓库内有清单文件，尚未提交到 [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs)。
- **GHCR：** `ghcr.io/zh30/amberjs`（仅 linux/amd64）为 **Experimental** 容器渠道，本手册不作常规安装推荐。

## 兼容性信号（非安装步骤）

- **Node 一致性**（`tests/conformance/`，`main` 上的 scorecard）是内置 Node/Web 行为的发布闸门（当前 **64/64 PASS**；CI 在 PASS < 55 或存在 FAIL/SKIP 时失败）。
- **npm 生态冒烟**（`tests/npm_smoke/`，**39** 个固定第三方包）用小脚本对比 Amber 与 Node，结果记在 `failure_table.md`。这是 CI 基础设施（**npm-01**），**不能**替代 conformance 闸门。

## 验证安装

```bash
amber --version
amber eval "1 + 1"
```