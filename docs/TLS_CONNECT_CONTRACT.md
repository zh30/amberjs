# Node `tls.connect` contract (Preview)

This is the user-facing contract for a **narrow Preview** carve of Node `tls.connect`: a real rustls client handshake that reports success or failure. It is derived from `src/nodejs_core/tls.rs`, `src/nodejs_core/tcp_async.rs` (`sync_tls_handshake`), and `tests/tls_connect_contract_tests.rs`.

This is **not** Stable. This is **not** a full `TLSSocket` duplex stream.

## Preview surface

| Call / field | Behavior |
| :--- | :--- |
| `tls.connect(options[, secureConnectListener])` | Options: `{ host`/`hostname`, `port` (default 443), `servername`, `rejectUnauthorized` (default true), `ca` (optional PEM) }. Performs a blocking rustls handshake. |
| `tls.connect(port[, host][, listener])` | Narrow positional form; `rejectUnauthorized` defaults to true. |
| Returned object | `{ destroyed: false, encrypted: true, authorized: boolean, authorizationError?: string }`. On success, `authorized === true` and `secureConnectListener` (if a function) is called synchronously with `this` = the socket object. On failure, `authorized === false` and `authorizationError` holds the message; the listener is **not** called. |
| `tls.DEFAULT_MIN_VERSION` | `"TLSv1.2"`. |
| `tls.createServer` | Present as an empty object factory stub — **no** listen/accept (Non-goal). |

## Limits

- The socket object does **not** implement `read` / `write` / `'data'` / `.pipe()`. The TCP+TLS session is closed after the handshake probe.
- Handshake timeout is 10 s (connect + I/O timeouts).

## Non-goals

- Full duplex `TLSSocket`, `tls.createServer` accept loop, `tls.createSecureContext` bag parity.
- Graduating to Stable without Graduation Rule + CI soak.
- HTTP/2 ALPN / `http2` session layering.

## Tests

```bash
cargo test --test tls_connect_contract_tests -- --test-threads=1
```
