# Disabled integration tests (D10 archive policy)

Decision **D10** (V1 closeout plan): after tag **`v1.18.1`**, stage-era `.disabled` Rust tests are **removed from `main`** instead of lingering uncompiled.

## Recovery

- Historical `.disabled` files live on git tag **`v1.18.1`** (and earlier) under `tests/` and `examples/`.
- To restore a file for porting: `git show v1.18.1:tests/<name>.rs.disabled > tests/<name>.rs` and wire it into `Cargo.toml` `[[test]]` as usual.

## Policy on `main`

- **Do not** add new `*.rs.disabled` files; use feature gates, `#[ignore]` with an honest reason, or delete obsolete stage suites.
- Prefer merging valuable cases into active `tests/*_tests.rs` targets before dropping history.