# Node.js conformance scorecard

This directory is the north-star metric for Amber Node compatibility work.

## Layout

- `fixtures/` — small JS scripts (`.js`, or `.mjs` for ES modules) asserting Node-like behavior
- `scorecard.md` — latest pass/fail summary (update when you run the suite)
- `run_conformance.sh` — runner that executes fixtures with `amber` (or `cargo run`)

## How to run

```bash
./tests/conformance/run_conformance.sh
# or after release build:
AMBER_BIN=./target/release/amber ./tests/conformance/run_conformance.sh
```

Exit code is non-zero if any fixture fails, if any fixture prints `CONFORMANCE_SKIP`, or if PASS is below **55**. A larger suite that is still 0 FAIL and 0 SKIP stays green. CI job `Format, Lint, Test, Package` (required on `main`) runs this script in the `Node conformance scorecard` step; that step has no `continue-on-error`, so a failed gate fails the job and blocks merge.

`express_smoke.js`, `fastify_smoke.js`, `hono_smoke.js`, `commander_smoke.mjs`, and `yargs_smoke.mjs` load Express, Fastify, Hono, commander, and yargs from `benchmarks/idle_memory/node_modules` (gitignored). If those directories are missing they print `CONFORMANCE_SKIP`. `run_conformance.sh` first calls `install_framework_deps.sh`, which holds the pinned versions, installs them with npm, and does nothing when they already match. CI runs the same script. If the install fails (no npm or no network), the runner prints the command below, the fixtures SKIP, and the gate fails. `cjs_nested_require.js` loads a 12-file CommonJS chain and locks the require-stack fix those frameworks need. To install the packages ahead of an offline run:

```bash
./tests/conformance/install_framework_deps.sh
```

```bash
./tests/conformance/run_conformance.sh --self-test
```

## Scope policy

Start with pure-logic / sync modules (`path`, `buffer`, `events`, `assert`, `url`,
`util`, `querystring`). Agent sandbox fixtures (`fs_read_denied`,
`fs_jail_allows_prefix`, `env_denied`, `run_denied`, `fetch_allowlist`) use a
sidecar `.flags` file for `--sandbox` / `--allow-*`.

Optional `.policy.json` next to a fixture is passed as `--permission-policy`.
