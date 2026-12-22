---
title: "Agent sandbox"
nav: "Sandbox & permissions"
subtitle: "Run tool code with file, network, environment, and process access denied unless you allow it."
status: "stable"
id: "agent-sandbox"
---

The permission sandbox, the JSONL audit log, and deterministic time and randomness are **Stable**. They are the safety layer for running code that an agent or model wrote.

## Deny by default

```bash
amber run --sandbox tool.js
```

Under `--sandbox`, JavaScript cannot read or write files, open network connections or listeners, read environment variables, start child processes, signal other processes, load native code, or use raw memory addresses. A denied call fails with an error that contains `permission denied` before the operation runs. The exception is `dns.resolve*` and `dns.reverse`, which return the error text. The entry file itself can still be read.

The rules cover the Node.js modules, the Web APIs, and the `amber:*` modules. `tests/host_access_matrix_tests.rs` runs every one of these entry points in each mode, and fails when a new one is not covered.

## Allow exactly what you need

```bash
amber run --sandbox \
  --allow-read ./data/input.txt \
  --allow-write ./out/result.json \
  --allow-net api.example.com \
  --allow-env API_TOKEN \
  --allow-run git \
  tool.js
```

Each `--allow-*` flag is repeatable. `--allow-read` and `--allow-write` match a file, or a directory and everything below it. The others match an exact host or URL, variable name, or command name. `--allow-listen` does the same as `--allow-net` for servers.

To deny one capability without the full sandbox, use `--deny-fs`, `--deny-net`, `--deny-env`, or `--deny-run`. `--deny-run` also denies signals to other processes, native code, and raw memory addresses.

## Native code

`amber:ffi` and native addons (`process.dlopen`) are denied under `--sandbox` and `--deny-run`. Name each library that you trust:

```bash
amber run --sandbox --allow-ffi ./native/image.node tool.js
```

`--allow-ffi` takes a file, a directory, a name that the system loader looks up such as `libm.so.6`, or `self` for the running executable. In a policy file the key is `allow_ffi`. Native code runs outside the permission checks, so an allowed library can do whatever the process can do.

Raw memory addresses, such as `ptr` and `read` in `amber:ffi` and `amber:wasm`, have no allow flag.

## Policy files

Put the same rules in JSON and pass `--permission-policy` (alias `--policy`):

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

## Audit log

```bash
amber run --sandbox --allow-read ./data --audit-log audit.jsonl tool.js
```

Each permission decision is appended as one JSON line with its kind, action, resource, and decision. Nothing else from your program is written to the log.

## Deterministic runs

```bash
amber run --seed 42 --freeze-time 2026-01-01T00:00:00Z agent.js
```

- `--seed` makes `Math.random()`, `crypto.getRandomValues()`, and `crypto.randomBytes()` reproducible.
- `--freeze-time` pins `Date.now()`, `new Date()`, and `performance.now()` to a fixed timestamp or ISO 8601 string.

## Resource limits

```bash
amber run --timeout 5000 --max-memory 256 tool.js
```

`--timeout` stops a script after that many milliseconds. `--max-memory` caps the JavaScript heap of each isolate in megabytes, and the process exits with an error at the limit. It does not count memory outside the V8 heap, such as `ArrayBuffer` contents, and child processes do not inherit it.

## What this is not

The sandbox is a permission broker inside one process. On Linux, an Experimental Landlock layer also limits file access, and `--sandbox=strict` limits TCP ports. It is not a container or a seccomp profile. An allowed command or native library is not restricted by the broker, and an allowed command inherits all environment variables. Run untrusted code in a container or VM as well if the threat model needs it.

The `--virtual-fs` flag and the `amber:security` module exist in the binary but are not in the Stable scope. See [Experimental](/docs/experimental).
