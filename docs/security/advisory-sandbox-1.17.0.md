# Security advisory: sandbox permission bypasses (≤1.17.0)

| Field | Value |
| --- | --- |
| **Affected** | Amber `amber` binary **≤1.17.0** (including the published **v1.17.0** release) |
| **Fixed in** | **1.18.0** |
| **CVE** | *Pending assignment* |
| **Severity** | High when untrusted code runs with `--sandbox` / deny flags and operators assume network, filesystem, process, or native-code isolation |
| **Reported** | Internal V1 closeout audit (2026-12-22) |

## Summary

Several host APIs did not consult the same permission layer as `fetch`, `fs`, `child_process`, and other guarded entry points. Scripts running with `--sandbox`, `--sandbox=strict`, or `--deny-net` / `--deny-run` could still reach the network, execute native code, read memory, signal arbitrary processes, or access files outside allowed paths in broker-only environments.

**1.18.0** routes these APIs through unified permission checks and adds explicit opt-in for native libraries (`--allow-ffi`). See the [1.18.0 changelog](../../CHANGELOG.md#1180---2026-12-22).

## Affected behaviors (verified on main and v1.17.0 unless noted)

| API / surface | Risk |
| --- | --- |
| `amber:sockets` `connect` | TCP connect and HTTP over the socket succeeded under `--sandbox` and `--deny-net` |
| `amber:ffi` `dlopen` / foreign calls | Native library loads and calls ran without `--allow-run` / sandbox denial |
| `process.dlopen` | Native addon constructors could run before load failed; no permission gate |
| `amber:wasm` `createBufferFromPointer` | Arbitrary addresses readable; invalid addresses could crash the process (exit 139) |
| `process.kill` | Could terminate processes that were not created by the sandboxed script |
| `amber:db`, `amber:kv`, Workers (broker only) | Could create or load paths outside broker allowlists when Landlock was unavailable |

Correctly guarded surfaces (for comparison) included filesystem, `require` / import of external files, `fetch`, Node `http` / `net` / `dns`, WebSocket, listen, `exec` / `spawn`, and environment reads under policy.

## Mitigations

1. **Upgrade to Amber 1.18.0 or later** before running untrusted code with sandbox flags.
2. On **≤1.17.0**, do **not** treat `--sandbox`, `--deny-net`, or `--deny-run` as sufficient isolation; use OS-level containment (containers, VMs, separate users) for untrusted workloads.
3. After upgrading, use **`--allow-ffi <library>`** only when a script legitimately needs a named native library via `amber:ffi` or `process.dlopen`.
4. Prefer **`--sandbox=strict`** on Linux with Landlock enabled when testing agent tools; review [agent sandbox documentation](../agent-sandbox.md) for remaining limits.

## References

- Evidence: Project audit **E-01** (`internal/v1-closeout-evidence.md` in the Amberjs V1 closeout store).
- Fixes: [#369](https://github.com/zh30/amberjs/pull/369) (unified permission coverage), related P0 work in waves 1–2.