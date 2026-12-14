# Node `https` contract (Stable, G79)

User-facing contract for Node `https` (`require('https')` / `require('node:https')`, `globalThis.https`): an asynchronous HTTP/1.1-over-TLS client built on [`docs/TLS_CONTRACT.md`](TLS_CONTRACT.md) and `https.createServer` on the native rustls HTTP/1.1 server. Derived from `src/nodejs_core/https.rs`, `src/nodejs_core/secure/js/https.js`, `src/nodejs_core/http.rs` and the tests below. Cleartext `http` stays [`docs/HTTP_CLIENT_CONTRACT.md`](HTTP_CLIENT_CONTRACT.md) (G72) and [`docs/HTTP_SERVER_CONTRACT.md`](HTTP_SERVER_CONTRACT.md) (G37).

## Client surface

| API | Behavior |
| :--- | :--- |
| `https.request(options \| url[, options][, callback])`, `https.get(...)` | Real async TLS connect, certificate verification with Node error codes, request line + headers (`Host`, `Connection`, `Content-Length` or `Transfer-Encoding: chunked` when the body length is unknown), streaming `req.write` / `req.end([chunk][, cb])`, `req.setHeader`, `req.destroy`, `req.setTimeout`, `req.on('response' \| 'error' \| 'socket' \| 'timeout')`. TLS options are the `tls.connect` options (`ca`, `cert`, `key`, `rejectUnauthorized`, `servername`, `checkServerIdentity`, `ALPNProtocols`, ...). |
| Response (`IncomingMessage`) | `statusCode`, `statusMessage`, lowercased `headers` (repeated headers joined per Node, `set-cookie` as an array), `rawHeaders`, `httpVersion`, `socket` (a `TLSSocket`), `on('data')` / `on('end')`, `setEncoding`, `pipe`. Content-Length, chunked and read-until-close bodies are decoded; non-2xx statuses are delivered, not thrown. |
| `https.Agent`, `https.globalAgent` | `https.globalAgent` uses one connection per request (`keepAlive: false`). `new https.Agent({ keepAlive: true, maxSockets, maxFreeSockets, ca, ... })` reuses idle TLS connections (pinned by a test); `agent: false` and `agent.destroy()` are accepted. |
| `http.request('https://…')` / `http.get('https://…')` | Delegates to the https client (Node would throw `ERR_INVALID_PROTOCOL`; Amber keeps this historical convenience). |
| Errors | `'error'` codes: `UNABLE_TO_VERIFY_LEAF_SIGNATURE`, `DEPTH_ZERO_SELF_SIGNED_CERT`, `CERT_HAS_EXPIRED`, `ERR_TLS_CERT_ALTNAME_INVALID`, `ECONNREFUSED`, `ENOTFOUND`, `ETIMEDOUT`. |

## Server surface

`https.createServer(options, requestListener)` accepts `key` + `cert` (PEM strings, or file paths). It is the same native HTTP/1.1 server as G37 wrapped in rustls: `listen([port][, host][, cb])`, `address()`, `close([cb])` (callback and `'close'` fire asynchronously), `on('request')`, `(req, res)` with `method` / `url` / `headers` / `'data'` / `'end'`, `req.socket.encrypted === true`, `res.writeHead` / `setHeader` / `write` / `end`. Request bodies are read to the end (Content-Length and chunked, up to 128 MiB) before the handler runs; `Expect: 100-continue` is answered. ALPN advertises **only** `http/1.1`; an `h2` client falls back to HTTP/1.1. HTTP/2 over TLS is [`docs/HTTP2_CONTRACT.md`](HTTP2_CONTRACT.md).

## Limits

- Server request bodies are delivered to `'data'` as UTF-8 **strings** (same as G37); non-UTF-8 binary uploads are not byte-exact. Responses are fully buffered until `end`.
- The server accepts only `key` / `cert` TLS options (no `ca` / `requestCert` / `pfx` / `SNICallback`); use `tls.createServer` for mutual TLS. A client that sends fewer bytes than its `Content-Length` keeps the connection waiting (as Node does).
- Client: no automatic redirects, no proxy support, no `Upgrade` / `CONNECT`; `req.socket` is the per-request `TLSSocket`.
- `fetch('https://…')` uses its own implementation (G9) and is not this module.

## Non-goals

- HTTP/2 through `https.request`, `https.Server` as a `tls.Server` subclass, session resumption tuning, `server.setSecureContext`, `server.closeIdleConnections`.

## Tests

```bash
cargo test --test https_client_contract_tests --test https_server_contract_tests -- --test-threads=1
```

Conformance fixture (real Node and Amber): `tests/conformance/fixtures/https_client_server.js`. Peers are independent rustls servers / clients (`tests/secure_peer/mod.rs`) plus the static certificates in `tests/conformance/fixtures/tls/`.
