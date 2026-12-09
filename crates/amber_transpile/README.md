# amber_transpile

TypeScript/TSX transpile engine extracted as a workspace crate for the [Amber](https://github.com/zh30/amberjs) monorepo. It uses [oxc](https://oxc.rs/) and is transpile-only (no `tsc` typecheck).

## Status (honest)

- Published so crates.io can resolve `amberjs` (Release Assets publish order: `amber_transpile` → `amber_sandbox` → `amberjs`).
- The default `amber` CLI does **not** `use amber_transpile::` today. Live TypeScript / TSX transpile for `amber run` lives in the root crate at `src/typescript/`.
- Do not treat this crate as the wired product API until the root crate imports it (or docs graduate that wiring under `docs/CURRENT_SCOPE.md`).

The CLI users want is:

```sh
cargo install amberjs
```
