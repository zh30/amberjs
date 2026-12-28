# Web `fetch` contract

This is the user-facing contract for Stable Web `fetch` in the default Amber runtime. It is derived from `src/web_api/fetch.rs`, `src/web_api/abort.rs`, and `tests/fetch_contract_tests.rs`. Historical `docs/STAGE_*` reports are not part of this contract.

`fetch` is reachable from `amber run` / `amber eval` as `globalThis.fetch`, together with `Request`, `Response`, and `Headers`. The rest of `src/web_api/` stays Preview. This is not the Fetch standard, and it is not Node or browser compatibility.

## Promise

`fetch(input, init)` always returns a `Promise`. It resolves to a `Response` once the response headers have arrived.

- The request runs on a background I/O runtime and does not block the isolate. Timers, other requests, and a server in the same process keep running while it is pending, so a script can fetch from its own `http.createServer`.
- `fetch` does not throw synchronously. A missing or invalid URL, an invalid option, a getter that throws, a permission denial, and a network failure all reject.
- Network and argument failures reject with `TypeError` (message prefix `Fetch error: `). An abort rejects with `signal.reason`.
- A pending request or body read keeps the process (or worker) alive until it settles.
- Connecting, and each wait for more data, time out after 30 seconds. There is no limit on the whole transfer.
- There is no limit on concurrent requests. Each one uses its own connection until its body has been read, and up to 256 idle connections per host are kept for reuse.
- When the process has no free file descriptor, a new request waits up to 30 seconds for another one to finish, then rejects with `too many open files`. Read large bodies as they arrive: a large body that is left unread keeps its connection. `amber` raises its soft descriptor limit to the hard limit at startup.
- `HTTP_PROXY` / `HTTPS_PROXY` / `NO_PROXY` apply, except that loopback hosts (`localhost`, `127.0.0.0/8`, `::1`) always connect directly.

Through 1.17.0 this contract returned a `Response` synchronously. Code that used `fetch(url).status` must now `await` the call.

`response.body` is a pull reader, not a string of the whole payload.

- `response.body.getReader()` returns a reader. A second call throws `body stream is locked`. Calling `getReader()` sets `bodyUsed`.
- `reader.read()` returns a `Promise` of `{ done, value }`. `value` is a `Uint8Array` of the next bytes received. It does not wait for `Content-Length` to finish. Overlapping `read()` calls settle in call order.
- `text()`, `json()`, `arrayBuffer()`, and `blob()` return Promises. They read and buffer the unread remainder. `bodyUsed` becomes `true` when they are called, and a second consume rejects with `TypeError` (`Response body already consumed`).
- `json()` resolves to the parsed value and rejects with `SyntaxError` when the body is not JSON. `blob()` resolves to a `Blob` whose `type` is the response `Content-Type`.
- A connection that fails before the body is complete rejects the read with `TypeError`.
- `clone()` and `getReader()` still throw synchronously when the body is used or locked.
- `fetch()` resolves after response headers. Bytes that happened to arrive in the same packet as the headers are kept. The rest stays on the connection until a read.
- `response.body` is not `instanceof ReadableStream`. It has no `pipeTo` or `pipeThrough`.

An empty `integrity` leaves the final body unread. A non-empty `integrity` reads that hop's body completely so the digest can be checked before `fetch` resolves.

## Headers

Response headers keep repeated names. Two `Set-Cookie` fields stay two fields.

- `headers.getSetCookie()` returns each `Set-Cookie` value, in order.
- `headers.get(name)` joins every value for that name with `", "`.
- `headers.append` is how a fetched response is filled. `headers.set` still replaces one name.

Request headers are a single map. Sending two request headers with the same name is not part of this contract.

## Redirect

`redirect` is `follow` (default), `manual`, or `error`. Anything else rejects with `TypeError` (`Invalid redirect mode`) before connect.

| Mode | Result |
| :--- | :--- |
| `follow` | `301`, `302`, `303`, `307`, and `308` with a `Location` are followed, up to 20 hops. `301`/`302` rewrite a non-GET/HEAD method to GET and drop the body. `303` rewrites everything except HEAD to GET and drops the body. `307`/`308` keep the method and body. The final response has `redirected === true` after at least one hop. The next URL is resolved against the current URL. |
| `manual` | The 3xx is returned. `status` is the redirect status, `redirected` is false, and `Location` is readable. The redirect target is not requested. This is not a browser opaque-redirect (`status` is not forced to 0). |
| `error` | A redirect status rejects with `redirect not allowed`. |

A loop past 20 hops rejects with `Too many redirects`. A cross-origin hop drops `Authorization`, `Cookie`, `Cookie2`, and `Proxy-Authorization` from the next request.

## `AbortSignal` and `integrity` on every hop

Both are read from `fetch(input, init)` and, when present, from a `Request`. They are applied again on every redirect hop, not only the first request.

- An abort rejects the pending `fetch` with `signal.reason`: an `AbortError` by default, a `TimeoutError` from `AbortSignal.timeout()`, or the value passed to `abort(reason)`. A signal that is already aborted prevents the first connection.
- An abort while a request is in flight drops it, including while it is still connecting, and no later redirect hop is requested.
- The signal also covers the body. An abort after `fetch` has resolved rejects a pending or later `read()` / `text()` / `json()` / `arrayBuffer()` / `blob()` whose bytes have not all arrived. A body that has fully arrived stays readable.
- `integrity` is Subresource Integrity metadata: whitespace-separated `sha256-`, `sha384-`, or `sha512-` tokens, base64 (standard alphabet). One matching token succeeds. A supported token that does not match rejects with `integrity mismatch`. No supported token rejects with `Unsupported integrity algorithm`.
- The digest is the body of that hop. A redirect body that does not match rejects before the next request. The final body is checked the same way. Empty `integrity` skips the check.

## CORS

Amber has no document origin.

| `mode` | Behavior |
| :--- | :--- |
| omitted | Not filtered. Custom response headers and every `Set-Cookie` stay visible. `Request` defaults its `mode` property to `"cors"` but that default is not treated as an explicit mode. |
| `"cors"` | Response headers are filtered to the CORS-safelisted names (`cache-control`, `content-language`, `content-length`, `content-type`, `expires`, `last-modified`, `pragma`), `access-control-*`, and names listed in `Access-Control-Expose-Headers` (`*` exposes the rest). `Set-Cookie` and `Set-Cookie2` are always removed. `response.type` is `"cors"`. The request still succeeds when `Access-Control-Allow-Origin` is absent. There is no preflight. |
| `"no-cors"` | Opaque result: `type` is `"opaque"`, `status` is 0, headers are empty, the body is empty, and `url` is empty. |
| `"same-origin"` | Allowed, and not filtered. It does not reject a cross-origin URL. |
| anything else | Rejects with `TypeError` (`Invalid request mode`) before connect. |

## Non-goals

- Cookie jar, credentialed CORS, or CORS preflight.
- HTTP cache (`cache` is stored on `Request` and not implemented here).
- Upload streaming. Request bodies are buffered.
- `ReadableStream` piping on `response.body`.
- Browser `opaqueredirect`.
- `data:` and `blob:` URLs. Those schemes are Preview `fetch` behavior and are not part of this Stable contract.

## Tests

```bash
cargo test --test fetch_contract_tests -- --test-threads=1
```

CI runs that command as `web fetch Stable contract`, next to the other Stable contract steps.
