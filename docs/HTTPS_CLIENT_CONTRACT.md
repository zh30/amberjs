# Node `https` client contract (Preview)

This is the user-facing contract for the **Preview** Node `https` **client** carve in Amber: real rustls TLS + the same buffered HTTP/1.1 response model as G72. It is derived from `src/nodejs_core/https.rs`, `src/nodejs_core/http.rs` (`build_client_request_object`, `http_req_end_callback`), `src/nodejs_core/tcp_async.rs` (`sync_https_request`), and `tests/https_client_contract_tests.rs`.

This is **not** Stable. Do **not** graduate under [`docs/CURRENT_SCOPE.md`](CURRENT_SCOPE.md) Graduation Rule until soak + a named CI step land. This is **not** full Node `https`, **not** `http2`, and **not** CLI `amber serve --https` (G7).

**Honesty:** before this carve, `https.request` / `https.get` were thin copies of the cleartext `http` client and `https://` URLs failed closed with `"TLS client not implemented"`. That lie is gone for the surface below.

## Preview surface

| Call / field | Behavior |
| :--- | :--- |
| `https.request(options[, cb])` / `https.request(url[, cb])` | Builds a `ClientRequest`. Object form defaults `port` to **443** and always marks TLS. URL form accepts `'https://host[:port][/path]'`. Request is not sent until `req.end()`. |
| `https.get(options[, cb])` / `https.get(url[, cb])` | Same as `request` with `method` fixed to `GET` and auto-`end()` (Node semantics; sync buffered delivery inside `get()`). |
| `options.rejectUnauthorized` | Default `true` (webpki roots). `false` accepts any server certificate (self-signed / lab). |
| `options.ca` | Optional PEM string of extra trusted CA certificate(s), added on top of webpki roots when `rejectUnauthorized` is true. |
| `options.servername` | Optional SNI override (defaults to `hostname`). |
| `req.write` / `req.end` / `'response'` / `'error'` / `res.statusCode` / `res.headers` / `'data'` / `'end'` / `res.pipe` | Same ordering and buffered semantics as [`docs/HTTP_CLIENT_CONTRACT.md`](HTTP_CLIENT_CONTRACT.md) (G72), over TLS. |

`http.request('https://…')` / `http.get('https://…')` also take this Preview TLS path (they are **not** part of G72 Stable). Cleartext `http://` stays G72.

## Limits

- Synchronous buffered model (10 s timeout), single `'data'` chunk, `Connection: close`, 64 MiB response cap, CR/LF header rejection — same as G72.
- ALPN advertises `http/1.1` only.
- Client certificates (`key` / `cert` on the request), session reuse, and `checkServerIdentity` hooks are outside this page.
- Same-runtime `https` client → `https.createServer` deadlock risk matches G72 (sync read blocks the dispatcher).

## Non-goals

- Graduating this page to Stable without Graduation Rule + CI soak.
- `https.Agent` keep-alive pooling as a real pooled TLS socket contract.
- HTTP/2 (`http2`) framing — see [`docs/HTTP2_CONTRACT.md`](HTTP2_CONTRACT.md).
- Full duplex `tls.TLSSocket` streaming beyond [`docs/TLS_CONNECT_CONTRACT.md`](TLS_CONNECT_CONTRACT.md).
- Mutual TLS, OCSP stapling, custom cipher suites.

## Tests

```bash
cargo test --test https_client_contract_tests -- --test-threads=1
cargo test --test tls_connect_contract_tests -- --test-threads=1
```
