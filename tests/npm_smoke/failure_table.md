# npm ecosystem smoke (39 packages)

V1 wave 3 sample (**npm-01** / decision D4): pinned third-party packages installed under
`tests/npm_smoke/workspace/`, smoke scripts in `tests/npm_smoke/scripts/`, compared with
Node 22 reference output. This table is **not** the Node conformance scorecard gate
(`tests/conformance/` remains PASS ≥ 55, 0 FAIL, 0 SKIP).

Generated: 2026-12-27T13:36:23Z (UTC) · git `e2b689a8348f` · runner `tests/npm_smoke/run_npm_smoke.sh`

Summary: **24 PASS**, **15 FAIL**, **0 EXEMPT**, **0 ERROR** (total 39).

| Package | Version | Status | Notes |
| --- | --- | --- | --- |
| lodash | 4.18.1 | PASS |  |
| chalk | 6.0.1 | PASS |  |
| cheerio | 1.2.0 | FAIL | exit node=0 amber=1 |
| dayjs | 1.11.23 | PASS |  |
| debug | 4.4.3 | PASS |  |
| dotenv | 18.0.10 | PASS |  |
| eslint | 10.17.0 | FAIL | exit node=0 amber=1 |
| iconv-lite | 0.7.3 | PASS |  |
| inquirer | 16.0.3 | FAIL | exit node=0 amber=1 |
| js-yaml | 5.6.1 | PASS |  |
| marked | 18.4.4 | PASS |  |
| mongodb | 8.0.0 | FAIL | exit node=0 amber=1 |
| mysql2 | 3.27.0 | PASS |  |
| nanoid | 6.0.2 | PASS |  |
| pg | 8.23.1 | FAIL | exit node=0 amber=1 |
| redis | 6.4.0 | FAIL | exit node=0 amber=1 |
| socket.io | 4.8.4 | PASS |  |
| uuid | 14.0.3 | PASS |  |
| winston | 3.19.0 | PASS |  |
| ws | 8.23.4 | PASS |  |
| zod | 4.6.7 | PASS |  |
| ajv | 8.21.0 | PASS |  |
| bcryptjs | 3.0.3 | PASS |  |
| semver | 7.8.6 | PASS |  |
| jsonwebtoken | 9.0.3 | PASS |  |
| koa | 3.3.1 | FAIL | exit node=0 amber=1 |
| undici | 8.14.1 | FAIL | exit node=0 amber=1 |
| axios | 1.23.0 | FAIL | exit node=0 amber=1 |
| commander | 15.1.0 | PASS |  |
| yargs | 18.2.1 | PASS |  |
| prettier | 3.10.3 | FAIL | exit node=0 amber=1 |
| fs-extra | 11.4.1 | FAIL | exit node=0 amber=1 |
| glob | 15.0.16 | PASS |  |
| node-fetch | 3.3.2 | FAIL | exit node=0 amber=1 |
| got | 16.3.2 | FAIL | exit node=0 amber=1 |
| esbuild | 0.28.2 | FAIL | exit node=0 amber=124 |
| rxjs | 7.8.2 | PASS |  |
| typescript | 7.1.2 | PASS |  |
| pino | 10.4.0 | FAIL | exit node=0 amber=1 |
