# `--max-memory`

`--max-memory <MB>` limits the JavaScript heap of each V8 isolate in the `amber` process. The flag is **Preview** ([`CURRENT_SCOPE.md`](CURRENT_SCOPE.md)). This page describes `src/heap_limit.rs` and `tests/max_memory_tests.rs`.

```bash
amber run --max-memory 64 script.js
```

When an isolate reaches the limit and garbage collection cannot free enough memory, the process prints this line to stderr and exits with code `1`:

```text
Error: JavaScript heap out of memory: reached the --max-memory limit of 64 MB
```

The exit is immediate. `try` / `catch`, `finally`, `process.on('exit')`, and the test summary do not run. Without the flag nothing changes: the old generation is limited to 4096 MB and V8 crashes the process there.

## What the limit covers

The limit applies to every isolate that the process creates:

- The main isolate of each command that accepts the flag and runs JavaScript, such as `run`, `eval`, `test`, `serve`, `session`, `mcp`, and `record`. This includes `run --workers`, `run --watch`, and `test --watch`.
- Each `amber test --parallel` isolate.
- `Worker`, `worker_threads`, and service worker isolates.
- `amber:pool` isolates.

The limit is per isolate, not a total. A process with four Workers can use up to five times the limit. One isolate that reaches the limit ends the whole process, also when it is a Worker or a single test.

V8 splits the limit between its young and old generations. The value takes precedence over heap sizes in `V8_FLAGS` and `AMBER_V8_FLAGS`.

## What the limit does not cover

- **Memory outside the V8 heap.** `ArrayBuffer`, typed array, and `Buffer` contents, `WebAssembly.Memory`, SQLite, and other native allocations are not counted. A script can hold 256 MB in `ArrayBuffer`s under `--max-memory 64`.
- **The process itself.** Resident memory is higher than the limit, because it includes the binary, compiled code, and thread stacks. Use a cgroup or container limit to cap total memory.
- **Child processes.** `child_process` (including `fork`), `amber run <package.json script>`, and `amber x` start processes without the limit.
- **One large allocation.** V8 checks the limit during garbage collection. A single large array can pass the limit briefly, until the next collection ends the process.

## Values

The value is a whole number of megabytes. `0` and values too large to express in bytes are rejected before the script runs. A limit of 1 MB is too small for the runtime to start, and it fails with the error above. V8 may cap very large values.

## Library use

`MinimalRuntime::with_memory_limit(mb)` and `heap_limit::set_max_heap_mb(mb)` set the same process-wide limit. V8 reads it once at startup, so both return an error if V8 already runs with a different limit. The maximum passed to `MinimalRuntime::with_heap_limits` has no effect, because the V8 flags that Amber sets take precedence.
