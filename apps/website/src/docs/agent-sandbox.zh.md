---
title: "Agent 沙箱"
nav: "沙箱与权限"
subtitle: "运行工具代码时默认拒绝文件、网络、环境变量和进程访问，除非你显式放行。"
status: "stable"
id: "agent-sandbox"
---

权限沙箱、JSONL 审计日志，以及确定性时间与随机数都是 **Stable**。它们是运行 Agent 或模型生成代码时的安全层。

## 默认拒绝

```bash
amber run --sandbox tool.js
```

在 `--sandbox` 下，JavaScript 无法读写文件、建立网络连接或监听端口、读取环境变量、启动子进程、向其他进程发送信号、加载原生代码，也无法使用原始内存地址。被拒绝的调用会在操作执行前失败，错误信息包含 `permission denied`。例外是 `dns.resolve*` 和 `dns.reverse`，它们返回错误文本。入口文件本身仍可读取。

这些规则覆盖 Node.js 模块、Web API 和 `amber:*` 模块。`tests/host_access_matrix_tests.rs` 会在每种模式下运行所有这类入口，新增入口没有覆盖时测试会失败。

## 只放行需要的内容

```bash
amber run --sandbox \
  --allow-read ./data/input.txt \
  --allow-write ./out/result.json \
  --allow-net api.example.com \
  --allow-env API_TOKEN \
  --allow-run git \
  tool.js
```

每个 `--allow-*` 参数都可重复。`--allow-read` 和 `--allow-write` 匹配一个文件，或一个目录及其下的全部内容；其余参数精确匹配主机或 URL、变量名或命令名。`--allow-listen` 与 `--allow-net` 相同，但用于服务端监听。

如果不想开启完整沙箱、只拒绝某一类能力，可以用 `--deny-fs`、`--deny-net`、`--deny-env` 或 `--deny-run`。`--deny-run` 同时拒绝向其他进程发送信号、原生代码和原始内存地址。

## 原生代码

在 `--sandbox` 和 `--deny-run` 下，`amber:ffi` 和原生扩展（`process.dlopen`）会被拒绝。请逐个写明你信任的库：

```bash
amber run --sandbox --allow-ffi ./native/image.node tool.js
```

`--allow-ffi` 接受文件、目录、由系统加载器查找的名称（如 `libm.so.6`），或代表当前可执行文件的 `self`。策略文件中对应的键是 `allow_ffi`。原生代码不受权限检查约束，被放行的库能做当前进程能做的任何事。

原始内存地址（例如 `amber:ffi` 和 `amber:wasm` 的 `ptr`、`read`）没有放行参数。

## 策略文件

把同样的规则写成 JSON，并通过 `--permission-policy`（别名 `--policy`）传入：

```json
{
  "permissions": {
    "deny_fs": true,
    "deny_net": true,
    "allow_read": ["./data/input.txt"],
    "allow_net": ["api.example.com"]
  }
}
```

```bash
amber run --permission-policy policy.json tool.js
```

## 审计日志

```bash
amber run --sandbox --allow-read ./data --audit-log audit.jsonl tool.js
```

每次权限判定会以一行 JSON 追加写入，包含类别、动作、资源和判定结果。程序的其他内容不会写入日志。

## 确定性运行

```bash
amber run --seed 42 --freeze-time 2026-01-01T00:00:00Z agent.js
```

- `--seed` 让 `Math.random()`、`crypto.getRandomValues()` 和 `crypto.randomBytes()` 可复现。
- `--freeze-time` 把 `Date.now()`、`new Date()` 和 `performance.now()` 固定在一个时间戳或 ISO 8601 字符串。

## 资源限制

```bash
amber run --timeout 5000 --max-memory 256 tool.js
```

`--timeout` 在指定毫秒数后终止脚本，`--max-memory` 以 MB 为单位限制每个 isolate 的 JavaScript 堆大小，达到上限时进程报错退出。V8 堆以外的内存（如 `ArrayBuffer` 的内容）不计入，子进程也不继承该限制。

## 它不是什么

这个沙箱是进程内的权限代理。在 Linux 上，Experimental 的 Landlock 层还会限制文件访问，`--sandbox=strict` 会限制 TCP 端口。它不是容器，也不是 seccomp 配置。被放行的命令和原生库不受权限代理约束，被放行的命令还会继承全部环境变量。如果威胁模型需要，请同时在容器或虚拟机中运行不受信任的代码。

`--virtual-fs` 参数和 `amber:security` 模块存在于二进制中，但不在 Stable 范围内。详见 [Experimental](/docs/experimental)。
