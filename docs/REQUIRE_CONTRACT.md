# CommonJS `require` contract

This is the user-facing contract for Stable CommonJS `require` and Node-compatible module resolution in the default Amber runtime. It is derived from `src/runtime_minimal.rs` (`setup_module_system`, `cjs_require_builtin_module`, `cjs_require_user_module`), `src/nodejs_core/commonjs_resolver.rs`, and `tests/require_contract_tests.rs`. Historical `docs/STAGE_*` reports are not part of this contract.

The CLI path is `runtime_minimal`. The older helper in `src/nodejs_core/require.rs` is not what `amber run` / `amber eval` install.

This is not the full Node.js Module loader. Builtin module **APIs** stay on their own Stable or Preview contracts (for example `fs` is G8, `path` is G17, Node `events` / EventEmitter is G18, `buffer` is G19, `os` is G20, `zlib` sync is G21, `util`/`process` basics are G22, Node `crypto` is G23, stream is G24, `child_process` sync is G25, Node `url` fileURL helpers are G26, and `dns` getaddrinfo is G27; HTTP, networking, readline, and other `src/nodejs_core/` surfaces stay Preview unless another Stable contract names them). This page graduates the loader and resolution surface only (**G28**). G24 is stream, never require.

## Reachability

`amber run` and `amber eval` install:

| Binding | Behavior |
| :--- | :--- |
| `require` | Function. Loads a builtin or a file module. |
| `module` | Object for the current entry. `module.exports` starts as the same object as `exports`. |
| `exports` | The initial exports object for the entry. |
| `__dirname` / `__filename` | Strings for the entry directory and path. Nested file modules get their own values inside the wrapper; sibling `require("./…")` uses the requiring module's directory even if script code mutates the global `__dirname`. |
| `require.main` | The entry `module` object. |
| `require.resolve` | Resolves a specifier from the current `__dirname` and returns a string (absolute file path, or the builtin name). |
| `module.createRequire` / `require('module').createRequire` | Same function. Given a filename string, a `file:` URL string such as `import.meta.url`, or a `{ href }` file URL, returns a require that resolves relative to that file's directory. The returned function has no `.resolve` and no `.main`. |

The contract is not feature-gated. Library users that construct `MinimalRuntime` get the same installer.

## Builtin loading

`require('fs')`, `require('node:fs')`, and the other names in the resolver builtin list return the object already installed on the runtime (or throw when that object is missing). `require.resolve('fs')` and `require.resolve('node:path')` return the bare names `"fs"` and `"path"`.

An unknown `node:…` or `amber:…` specifier throws `Error` whose message is `Cannot find module '…'` and whose `code` is `ERR_UNKNOWN_BUILTIN_MODULE`. `require.resolve` of the same name throws `MODULE_NOT_FOUND`, as in Node.

Loading a builtin through `require` does **not** promote that module's API to Stable. Callers must use the module's own contract (or treat it as Preview).

## File loading

After resolution, a file module is loaded as follows:

| Kind | How it is chosen | What `require` returns |
| :--- | :--- | :--- |
| CommonJS | `.cjs`, or `.js` when the nearest `package.json` `"type"` is not `"module"` | `module.exports` after the wrapper runs |
| JSON | `.json` | The parsed JSON value |
| TypeScript | `.ts` | `module.exports` after oxc transpile |
| TSX / JSX | `.tsx` / `.jsx` | `module.exports` after oxc transpile |
| ES module | `.mjs`, or `.js` when nearest `"type"` is `"module"` | The ESM namespace object (named exports as properties). If the module has an export named `"module.exports"` (`export { x as 'module.exports' }`), `require` returns that value instead, as in Node |

CommonJS wrappers receive `(module, exports, __dirname, __filename, require)`, where `require` / `require.resolve` are bound to that module directory. Assigning `module.exports = value` replaces what later `require` calls receive. Property writes on `exports` work when `module.exports` was not replaced.

The cache holds the `module` object of each absolute path, and every `require` returns its current `module.exports`. Later `require` calls therefore return the same exports object. `require.cache` is not defined.

In a circular CommonJS graph, `require` of a module that is still evaluating returns its `module.exports` at that moment, as in Node. If the module already reassigned `module.exports`, the requirer gets the new value; otherwise it gets the partial `exports` object. Two-way `require` between file modules completes without throwing.

### Load failures

An error raised while a module loads reaches the caller of `require` unchanged, through any number of nested `require` calls:

- A thrown value keeps its identity, including values that are not `Error` objects.
- A missing dependency throws the resolution error described under [Failure messages](#failure-messages), from the module that asked for it.
- A CommonJS file that does not parse throws `SyntaxError`. Its `stack` names the file, line, and column.
- An ES module that throws during evaluation, or fails to compile, throws that error. So does an `import` of a CommonJS file that throws.

A CommonJS module that fails to load is removed from the cache, so a later `require` runs it again. Modules that finished loading before the failure stay cached. An error that no one catches ends `amber run` with exit code 1.

Stack frames use the module's own file name and line numbers.

`module.children` exists as an array on the entry module and stays empty. It is not a Node-compatible children list.

## Resolution

`resolve_commonjs_module(specifier, parentDir)` (and therefore `require` / `require.resolve`) applies these rules:

1. **Builtins** — bare names and `node:` / `amber:` / `wintertc:` forms that match the builtin list resolve to `Builtin(name)` without reading the filesystem.
2. **`#` imports** — package `"imports"` from the nearest enclosing `package.json`, including exact keys and `*` patterns, with the CommonJS condition set.
3. **Relative / absolute** — `./`, `../`, `/…`, and `.` / `..` as package directories. Extension probes try, in order: as written, then `.js`, `.json`, `.ts`, `.mjs`, `.cjs`, `.tsx`. A directory uses `"exports"` / `"main"` / `index.*` (not `"module"`).
4. **Bare packages** — walk parent directories for `node_modules/<name>`, including scoped names. Self-reference by package `"name"` uses that package's `"exports"`.
5. **`package.json` `"exports"`** — preferred over `"main"`. CommonJS conditions, in order: `require`, `wintercg`, `wintertc`, `node`, `amber`, `amberjs`, `default`. Arrays try targets until one resolves; a `null` entry blocks later targets. Subpath keys, `*` patterns, and blocked unexported paths use the Node-shaped reason strings below. `"module"` is ignored for `require`.
6. **Invalid / blocked targets** — export or import targets must stay inside the package. Targets without `./`, with a `node_modules` segment, or with a `.` / `..` segment after the package prefix are rejected. Mixed subpath keys and condition keys in one `"exports"` object is `ERR_INVALID_PACKAGE_CONFIG`.

### Failure messages

Unresolved relative or package paths throw `Error` whose message is `Cannot find module '<specifier>' from '<parentDir>'`, from `require`, `require.resolve`, and `createRequire(…)`. The error has:

- `code`: `'MODULE_NOT_FOUND'`, so `if (error.code !== 'MODULE_NOT_FOUND') throw error` works around optional dependencies.
- `requireStack`: an array of file paths. The first is the file that made the request, followed by the file that first required it, up to the entry.

A dependency that is missing inside an existing module has the same `code`; `requireStack[0]` tells the two cases apart.

Package configuration failures put the Node-shaped token in the message string and in `error.code`. They have no `requireStack`:

| `error.code`, also in `error.message` | Meaning |
| :--- | :--- |
| `ERR_PACKAGE_PATH_NOT_EXPORTED` | Subpath not listed in `"exports"` (or blocked by `null`) |
| `ERR_PACKAGE_IMPORT_NOT_DEFINED` | `#` import missing from `"imports"` |
| `ERR_INVALID_PACKAGE_TARGET` | Illegal export/import target |
| `ERR_INVALID_MODULE_SPECIFIER` | Illegal specifier (pattern capture with `..` / `node_modules`, bare `#`, …) |
| `ERR_INVALID_PACKAGE_CONFIG` | Malformed or mixed `"exports"` / unreadable `package.json` |

Under `amber run --sandbox` (and any other permission-broker deny of filesystem read), requiring a file that is not an allowed path throws `TypeError` whose message contains `permission denied` before the module body runs. The entry file itself remains readable because the CLI allows that path; a sibling `require('./…')` is denied unless `--allow-read` covers it.

## Non-goals

- Full Node `Module` class, `Module._load`, `Module._resolveFilename`, `Module.createRequire` from a separate class instance, or `require.extensions`.
- `require.cache` as a user-visible map (the runtime cache is internal).
- Populated `module.children` / `module.parent` graphs for nested loads (`module.parent` on the entry is `null`).
- Node's `Require stack:` lines in `error.message`. The paths are in `error.requireStack`.
- `createRequire(…).resolve` and `createRequire(…).main`.
- npm lifecycle, Yarn/pnpm resolution, or reading lockfiles during `require`.
- Promoting builtin module method tables to Stable by naming them here.
- Claiming webpack/Node ESM interop parity beyond “`require` of an ESM file returns that namespace object or its `"module.exports"` export”. Dynamic `import()` and `require` of the same absolute ES module path share one evaluation when both run in the same isolate turn (including CJS files with `import()`).

## Tests

```bash
cargo test --test require_contract_tests -- --test-threads=1
```

CI runs that command as `node require Stable contract`, next to the other Stable contract steps.
