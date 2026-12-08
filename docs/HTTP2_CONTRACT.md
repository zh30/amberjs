# Node `http2` contract (Preview — stub)

This documents the **honest** Preview state of `require('http2')` / `require('node:http2')` in Amber.

## Surface today

`src/nodejs_core/http2.rs` installs constructor stubs (`Http2Server`, `Http2SecureServer`, `Http2Session`, `Http2Stream`, …), a `constants` table (NGHTTP2 / pseudo-header names), and no-op helpers (`getDefaultSettings`, `getPackedSettings`, `getUnpackedSettings`).

`createServer` / `createSecureServer` / `connect` return EventEmitter-shaped objects that **do not** listen, accept, frame, or speak HTTP/2 on the wire.

## Why still Preview

- No HPACK / framing / stream multiplexing.
- No ALPN `h2` server or client path.
- Conformance fixture `tests/conformance/fixtures/http2_basics.js` only asserts the stub bag exists.

## Non-goals (until a real carve lands)

- Promoting stubs to Stable Limits fiction.
- Silent graduation without a wire-hitting contract suite and CURRENT_SCOPE Graduation Rule.

## Related

- Preview HTTPS/TLS client: [`docs/HTTPS_CLIENT_CONTRACT.md`](HTTPS_CLIENT_CONTRACT.md), [`docs/TLS_CONNECT_CONTRACT.md`](TLS_CONNECT_CONTRACT.md).
- Stable cleartext HTTP client: [`docs/HTTP_CLIENT_CONTRACT.md`](HTTP_CLIENT_CONTRACT.md) (G72).
