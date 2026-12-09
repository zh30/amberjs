# amber_sandbox

Capability sandbox and in-memory virtual filesystem extracted as a workspace crate for the [Amber](https://github.com/zh30/amberjs) monorepo (`--sandbox`, permission policy, deterministic VFS).

## Status (honest)

- Published so crates.io can resolve `amberjs` (Release Assets publish order: `amber_transpile` → `amber_sandbox` → `amberjs`).
- The default `amber` CLI does **not** `use amber_sandbox::` today. Live permission-broker sandbox / VFS for the binary lives in the root crate at `src/sandbox/` (and related permissions wiring).
- Do not treat this crate as the wired product API until the root crate imports it (or docs graduate that wiring under `docs/CURRENT_SCOPE.md`). Do not stub OS fail-closed Landlock/Seatbelt here to claim parity — that remains Year-2 / Explicit Non-goal on the scope page.

The CLI users want is:

```sh
cargo install amberjs
```
