# amber_sandbox

Capability sandbox helpers for the [Amber](https://github.com/zh30/amberjs) runtime:

- Permission / policy types used with `amber run --sandbox`
- In-memory virtual filesystem (deterministic VFS)
- Linux **Landlock** filesystem ruleset helpers (`landlock` module) for OS fail-closed FS isolation

Landlock covers filesystem opens only. It is not Deno-equivalent isolation: no Seatbelt, no eBPF socket filter, and env/net/process still rely on Amber's JS permission broker.

Published as a workspace crate so `amberjs` can be released to crates.io. The CLI users want is:

```sh
cargo install amberjs
```
