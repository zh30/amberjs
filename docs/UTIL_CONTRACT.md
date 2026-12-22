# Node `util` contract

This is the user-facing contract for the Stable basics subset of Node `util` in Amber. It is derived from `src/nodejs_core/util.rs` (Rust install plus the JS overlay that runs at the end of `setup_util_api`), `src/runtime_minimal.rs` (`require('util')` / `require('node:util')` return `globalThis.util`), and `tests/util_contract_tests.rs`. Historical `docs/STAGE_*` reports are not part of this contract.

`require('util')` and `require('node:util')` reach the same object as `globalThis.util`.

This is not full Node `util`. Methods that are not listed here are outside the contract. Additive **G59** pins real V8 `util.types.isArrayBuffer` and `util.types.isRegExp` (the previous always-`false` Rust stubs are gone).

The rest of `src/nodejs_core/` stays Preview except surfaces with their own Stable contracts (for example the Node `fs` contract and the tiny `process` basics contract).

## Stable surface

| Call | Behavior |
| :--- | :--- |
| `format(fmt, ...args)` | Node 22 `util.format`. `%s`, `%d`, `%i`, `%f`, `%j`, `%o`, `%O`, `%c` (consumes its argument, prints nothing), and `%%`. A specifier without an argument stays in the text. Remaining arguments are appended, separated by spaces: strings as they are, everything else through `inspect`. |
| `formatWithOptions(options, fmt, ...args)` | `format` with `inspect` options. A non-object `options` throws `ERR_INVALID_ARG_TYPE`. |
| `inspect(value[, options])` | Node 22 `util.inspect`, including the legacy `(value, showHidden, depth, colors)` form. Expands objects, arrays, `Map`, `Set`, typed arrays, class instances, boxed primitives, errors (with `cause`), promises, and proxies; marks cycles with `<ref *1>` / `[Circular *1]`; prints `-0` and symbols as Node does. Options: `depth`, `colors`, `showHidden`, `customInspect`, `showProxy`, `maxArrayLength`, `maxStringLength`, `breakLength`, `compact`, `sorted`, `getters`, `numericSeparator`. |
| `inspect.custom` / `inspect.defaultOptions` | `Symbol.for('nodejs.util.inspect.custom')`, and the defaults that `inspect` and `console` use. |
| `promisify(fn)` | Returns a function that returns a `Promise`. The wrapped call appends a Node-style `(err, ...values)` callback. Rejection uses `err`. Resolution uses `values[0]` when there is at most one value, otherwise the `values` array. A non-function throws `TypeError` whose message contains `must be of type function`. |
| `promisify.custom` | The symbol `Symbol.for('nodejs.util.promisify.custom')`. When `fn[promisify.custom]` is set, `promisify(fn)` returns that value. |
| `callbackify(asyncFn)` | Returns a function whose last argument must be a callback `(err, value)`. Settling the promise calls `cb(null, ret)` or `cb(rej)`. A non-function original, or a call whose last argument is not a function, throws `TypeError`. |
| `inherits(ctor, superCtor)` | Sets `ctor.super_ = superCtor` and links `ctor.prototype` to `superCtor.prototype` (`Object.create` when `ctor.prototype` is missing, otherwise `Object.setPrototypeOf`). Empty or missing constructors, or a super without `prototype`, throw `TypeError`. |
| `stripVTControlCharacters(str)` | Returns `str` without ANSI escape sequences (colors, cursor movement, OSC links), using Node's expression. A non-string throws `TypeError` with `code` `ERR_INVALID_ARG_TYPE`. |
| `isArray` / `isBoolean` / `isNull` / `isNumber` / `isString` / `isUndefined` / `isObject` / `isFunction` | Legacy predicates. `isObject` is true for objects that are not `null`. `isUndefined` is the camelCase helper from the JS overlay. |

### `util.types` (Stable members only)

| Call | Behavior |
| :--- | :--- |
| `isDate` | `true` for `Date` instances. |
| `isMap` / `isSet` / `isWeakMap` / `isWeakSet` | `instanceof` those constructors. |
| `isPromise` | `instanceof Promise`, or a thenable with a `then` function. |
| `isTypedArray` | `ArrayBuffer.isView(v) && !(v instanceof DataView)`. |
| `isAnyArrayBuffer` | `ArrayBuffer` or `SharedArrayBuffer` when that global exists. |
| `isArrayBuffer` | `true` when the value is a V8 `ArrayBuffer` (`Value::is_array_buffer`). `false` for `SharedArrayBuffer`, TypedArray / `DataView` views, plain objects, and primitives. Omitted argument is `false`. |
| `isRegExp` | `true` when the value is a V8 `RegExp` (`Value::is_reg_exp`). `false` for RegExp-like plain objects, strings, and other types. Omitted argument is `false`. |
| `isDataView` | `instanceof DataView`. |
| `isNativeError` | `instanceof Error`. |
| `isArgumentsObject` | `Object.prototype.toString` is `[object Arguments]`. |
| `isBooleanObject` / `isNumberObject` / `isStringObject` / `isSymbolObject` | Boxed primitives via `toString` tag / `instanceof` as implemented in the overlay. |
| `isBoxedPrimitive` | Boxed `Number` / `String` / `Boolean` / `Symbol` / `BigInt`. |
| `isAsyncFunction` / `isGeneratorFunction` | Constructor name `AsyncFunction` / `GeneratorFunction`. |

## Limits

These are real behaviors of the Stable surface, not cover for missing APIs:

- `isArrayBuffer` does **not** treat `SharedArrayBuffer` as an `ArrayBuffer` (use `isAnyArrayBuffer`).
- `isArrayBuffer` / `isRegExp` use V8 type tags, not duck-typing (`{ buffer: … }` / `{ test() {} }` stay `false`).
- `inspect.colors` and `inspect.styles` are not provided; `colors: true` uses Node's default palette.
- Coloured or very long error stacks print every frame: Node greys out internal frames and collapses repeated ones.
- Amber's own classes (`Headers`, `Response`, `URL`, `Blob`, crypto and socket objects, …) print the fields Amber gives them, which are not Node's. Key material held by crypto objects is left out, even with `showHidden`.
- Nesting deeper than the native stack budget prints `[Object: Inspection interrupted prematurely. Maximum call stack size exceeded.]`, as Node does, at a different depth.

## Non-goals

- Full Node `util` (`parseArgs`, `styleText`, `transferableAbortController`, `TextEncoder` / `TextDecoder` re-exports, and the rest).
- `deprecate` and `debuglog` (present for experiments; not pinned here).
- Every other `util.types.*` helper beyond the Stable members table above.

## Console

`console.log`, `info`, `debug`, `warn`, `error`, `trace`, `assert`, and `dir` format their arguments with this same implementation, on the main thread and in workers. `console` never colors its output. `console.table`, `time*`, `count*`, and `group*` keep Amber's own text.

## Reachability

The CLI `amber` binary installs `globalThis.util` from `src/runtime_minimal.rs` via `nodejs_core::util::setup_util_api`. Library users reach the same setup through `amberjs::nodejs_core` (`src/lib.rs` exports `nodejs_core`). The contract is not feature-gated.

## Tests

```bash
cargo test --test util_contract_tests -- --test-threads=1
cargo test --test console_format_tests
```

CI runs the first command as `node util Stable contract`. `console_format_tests` compares CLI output with output recorded from Node 22 (`tests/fixtures/console_format/`).
