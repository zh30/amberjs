# Node `http2` contract (Stable, G80)

User-facing contract for Node `http2` (`require('http2')` / `require('node:http2')`, `globalThis.http2`): real HTTP/2 over TLS (ALPN `h2`) and cleartext prior-knowledge (h2c), implemented on the `h2` crate with rustls. Derived from `src/nodejs_core/http2.rs`, `src/nodejs_core/secure/` (`h2_engine.rs`, `js/http2.js`, `js/http2_constants.js` generated from Node 22) and the tests below. Interoperability is pinned against the independent `h2` crate in both directions.

## Surface

| API | Behavior |
| :--- | :--- |
| `http2.createServer([options][, onRequest])`, `http2.createSecureServer(options[, onRequest])` | Real listen / accept. h2c (prior knowledge) and TLS with ALPN `h2` (`key` + `cert`, optional `ca` / `requestCert`). Events `'session'`, `'stream'`, `'request'`, `'listening'`, `'close'`, `'error'`; `listen` / `address` / `close`. |
| `http2.connect(authority[, options][, listener])` | `http://` → h2c; `https://` → TLS with ALPN `h2` and the `tls.connect` verification rules (`ca`, `rejectUnauthorized`, `servername`, ...). `'connect'`, `'remoteSettings'`, `'error'`, `'close'`; `session.alpnProtocol`, `encrypted`, `connecting`, `request(headers[, options])`, `close([cb])`, `destroy([err][, code])`, `ping([cb])`, `settings` / `localSettings`, `setTimeout`, `ref` / `unref`. |
| Streams | `ClientHttp2Stream` / `ServerHttp2Stream` as EventEmitter duplexes: `'response'`, `'headers'`, `'trailers'`, `'data'`, `'end'`, `'close'`, `'error'`, `respond(headers[, options])`, `end`, `write`, `sendTrailers` with `waitForTrailers`, `respondWithFile`, `close(code)` (RST_STREAM), `rstCode`, `pending`, `destroyed`, flow control with real WINDOW_UPDATE back-pressure for multi-hundred-KB bodies, many concurrent streams per session. |
| Compatibility API | `Http2ServerRequest` / `Http2ServerResponse` (`createServer(handler)`): `method`, `url`, `headers`, `statusCode`, `setHeader`, `writeHead`, `write`, `end`, `trailers`. |
| Helpers | `http2.constants` (generated from Node 22), `getDefaultSettings`, `getPackedSettings` / `getUnpackedSettings`, `sensitiveHeaders`. |
| Validation | Node error codes: `ERR_HTTP2_INVALID_PSEUDOHEADER`, `ERR_HTTP2_INVALID_CONNECTION_HEADERS`, `ERR_HTTP2_INVALID_SETTING_VALUE`, `ERR_HTTP2_STATUS_INVALID`, `ERR_HTTP2_STATUS_101`, `ERR_HTTP2_STREAM_ERROR`. A stream reset with a non-zero / non-CANCEL code surfaces as an error with `rstCode`. |

## Limits (each throws `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM` instead of being ignored)

- Server push (`stream.pushStream`, `response.createPushResponse`), `stream.additionalHeaders` / `response.writeContinue` / `writeEarlyHints`, `respondWithFD`, `allowHTTP1`, `http2.performServerHandshake`, `session.settings()` after the handshake, `session.goaway()`, `session.setLocalWindowSize()`, custom PING payloads, `http2.connect` with a custom `socket` / `createConnection`, custom `Http2ServerRequest` / `Http2ServerResponse` classes.
- Only `headerTableSize`, `enablePush`, `initialWindowSize`, `maxConcurrentStreams` (plus the defaults reported by `getDefaultSettings`) are mapped to the engine; `session.remoteSettings` is not updated after the first SETTINGS frame; `session.state` is empty; GOAWAY `lastStreamID` is reported as 0.
- `respondWithFile` buffers the file. `http2.Server.close()` does not close existing sessions. Custom `checkServerIdentity` is not wired for `http2.connect` (the built-in hostname check applies).

## Non-goals

- Extended CONNECT / WebSocket over HTTP/2, priority trees, HTTP/2 over a user-supplied transport.

## Tests

```bash
cargo test --test http2_contract_tests --test tls_http2_conformance_fixtures_tests -- --test-threads=1
```

Conformance fixtures (real Node and Amber): `tests/conformance/fixtures/http2_basics.js`, `http2_tls_alpn.js`, `http2_h2c_compat.js`.
