# npm ecosystem smoke (39 packages)

Pinned third-party npm packages exercised with tiny scripts and compared against **Node 22**
stdout + exit code. This is the V1 wave 3 **npm-01** baseline (decision D4); it does **not**
replace the Node conformance scorecard (`tests/conformance/`, gate PASS ≥ 55, 0 FAIL, 0 SKIP).

## Layout

| Path | Role |
| --- | --- |
| `manifest.json` | 39 package names, pinned versions, smoke script, compare mode |
| `scripts/` | Smoke entry files (`require` / `import` from `workspace/node_modules`) |
| `install_deps.sh` | Writes `workspace/package.json` and `npm install` |
| `run_npm_smoke.sh` | Run comparison; `--write` / `--check` refresh `failure_table.md` |
| `failure_table.md` | Committed PASS/FAIL/EXEMPT table (CI `--check` mode) |
| `workspace/` | Ephemeral install root (gitignored `node_modules`) |

Compare modes:

- `strict` — stdout and exit code must match Node.
- `sorted_lines` — stdout lines sorted (`pino`).
- `exempt_node_fail` — skip when Node reference already fails (`typescript`).

## Local run

```bash
cargo build
./tests/npm_smoke/run_npm_smoke.sh --write   # refresh failure_table.md
./tests/npm_smoke/run_npm_smoke.sh --check     # verify table matches current run
```

CI job `npm ecosystem smoke (39 packages)` in `.github/workflows/ci.yml` runs `--check` after
`cargo build`. Harness/install failures fail the job; documented package FAIL rows do not
lower the conformance gate.