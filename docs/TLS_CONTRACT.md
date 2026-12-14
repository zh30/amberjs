# Node `tls` contract (Stable, G78)

User-facing contract for Node `tls` (`require('tls')` / `require('node:tls')`, `globalThis.tls`): an asynchronous `TLSSocket`, `tls.connect`, `tls.createServer`, certificate verification, mutual TLS, SNI and ALPN, backed by rustls (ring) on the Amber tokio runtime. It is derived from `src/nodejs_core/tls.rs`, `src/nodejs_core/secure/` (`tls_engine.rs`, `js/tls.js`) and the tests listed at the end. Error codes and `authorized` / `authorizationError` semantics were validated against real Node 22 with the same fixtures.

The https client/server is [`docs/HTTPS_CLIENT_CONTRACT.md`](HTTPS_CLIENT_CONTRACT.md) (G79); `http2` is [`docs/HTTP2_CONTRACT.md`](HTTP2_CONTRACT.md) (G80). [`docs/TLS_CONNECT_CONTRACT.md`](TLS_CONNECT_CONTRACT.md) is the superseded Preview page and only points here.

## Surface

| API | Behavior |
| :--- | :--- |
| `tls.connect(options[, secureConnectListener])`, `tls.connect(port[, host][, options][, listener])` | Real async TCP connect + TLS handshake. Returns a `TLSSocket` immediately (`connecting === true`); `'secureConnect'` fires after the handshake (`'connect'` fires just before it). Options: `host` / `hostname`, `port`, `servername` (SNI + identity check; IP literals send no SNI), `ca` (string / Buffer / array — **replaces** the default webpki roots, like Node), `cert` + `key` (client certificate; PEM string or Buffer, PKCS#12 `pfx` + `passphrase`), `rejectUnauthorized` (default `true`), `checkServerIdentity`, `ALPNProtocols` (array or Buffer), `minVersion` / `maxVersion` (`TLSv1.2` / `TLSv1.3`), `secureContext`, `timeout`, `allowHalfOpen`. |
| `TLSSocket` | EventEmitter-based duplex: `write`, `end`, `destroy`, `setEncoding`, `pause` / `resume`, `pipe`, `'data'`, `'end'`, `'close'`, `'error'`, `'secure'` / `'secureConnect'`. Properties: `encrypted`, `authorized`, `authorizationError`, `alpnProtocol` (`false` when none), `servername`, `remoteAddress` / `remotePort` / `localPort`, `getProtocol()` (`TLSv1.2` / `TLSv1.3`), `getCipher()`, `getPeerCertificate([detailed])`, certificate fields (`subject`, `issuer`, `subjectaltname`, `valid_from`, `valid_to`, `fingerprint256`, `raw`), `getSession()`, `isSessionReused()`. |
| `tls.createServer([options][, secureConnectionListener])` | Real listen / accept. Options: `key` + `cert` (PEM; arrays and PKCS#12 `pfx`), `ca`, `requestCert`, `rejectUnauthorized`, `ALPNProtocols`, `minVersion` / `maxVersion`, `allowHalfOpen`. Methods: `listen(port[, host][, backlog][, cb])` / `listen(options)`, `address()`, `close([cb])`, `addContext(hostname, context)` (SNI contexts), `getConnections`. Events: `'secureConnection'` (`TLSSocket` with `authorized`, `servername`, `alpnProtocol`, `getPeerCertificate()`), `'tlsClientError'`, `'listening'`, `'close'`, `'error'`. |
| `tls.createSecureContext(options)` | Parses and validates `key` / `cert` / `ca` / `pfx`; usable as `secureContext` for `tls.connect` (client side) and as a source for `addContext`. |
| `tls.checkServerIdentity(host, cert)` | Node-shaped hostname check (SAN DNS / IP, wildcard, CN fallback only when no SAN). Returns `undefined` or an `ERR_TLS_CERT_ALTNAME_INVALID` error. A user `checkServerIdentity` replaces the built-in check (it runs after the handshake, before `'secureConnect'`). |
| Constants | `DEFAULT_MIN_VERSION` (`TLSv1.2`), `DEFAULT_MAX_VERSION` (`TLSv1.3`), `DEFAULT_CIPHERS`, `getCiphers()`. `tls.rootCertificates`, `getPeerX509Certificate()` / `getX509Certificate()`, `getEphemeralKeyInfo()` and `server.setSecureContext()` are not implemented. |

### Verification semantics (match Node 22)

- Default roots are the bundled webpki roots; passing `ca` replaces them. A leaf that is itself listed in `ca` is trusted even if it is `CA:TRUE`.
- Failures reject the connection with `'error'` and Node codes: `UNABLE_TO_VERIFY_LEAF_SIGNATURE` (unknown issuer / wrong CA), `DEPTH_ZERO_SELF_SIGNED_CERT`, `CERT_HAS_EXPIRED`, `ERR_TLS_CERT_ALTNAME_INVALID` (hostname mismatch), `ECONNREFUSED`, `ETIMEDOUT`. (`CERT_NOT_YET_VALID` is mapped by the engine but not pinned by a test.)
- `rejectUnauthorized: false` completes the handshake but keeps `authorized === false` and `authorizationError` set (for example `CERT_HAS_EXPIRED`).
- Server `requestCert: true` + `rejectUnauthorized: true`: a client without a certificate fails with `ERR_SSL_PEER_DID_NOT_RETURN_A_CERTIFICATE` (surfaced on `'tlsClientError'`); a certificate not issued by `ca` fails with `UNABLE_TO_VERIFY_LEAF_SIGNATURE`. With `rejectUnauthorized: false` the connection is accepted with `authorized === false`. Without `requestCert`, server-side `authorized` is `false` (as in Node).
- ALPN: the server picks by **its own** preference among the client's offers (rustls); no overlap → `alpnProtocol === false` and the handshake still succeeds.
- Protocols: TLS 1.3 by default, TLS 1.2 when the peer requires it; `minVersion` / `maxVersion` are enforced on both sides. TLS 1.0 / 1.1 are not supported.

## Limits

- `SNICallback`, `ALPNCallback`, the `socket` option (TLS over an existing `net.Socket`), `new TLSSocket(socket)` and UNIX socket paths throw `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM` instead of being ignored. Use `server.addContext` for SNI.
- Server-side `secureContext` objects are not part of the contract (pass `key` / `cert` directly); client-side `secureContext` is supported.
- Cipher suites are fixed by rustls (`ciphers` / `honorCipherOrder` are accepted and ignored); no renegotiation, no session tickets API beyond `getSession()`, no OCSP stapling, no CRL checks, no encrypted private keys other than PKCS#12.
- `'connect'` fires immediately before `'secureConnect'`; the TLS server does not expose a raw `net` `'connection'` event.
- No read back-pressure: `pause()` stops `'data'` delivery but the native engine keeps buffering.
- `EventEmitter`-based classes (not `stream.Duplex` subclasses).

## Non-goals

- OpenSSL-specific behavior (`secureOptions`, `ecdhCurve` selection, `sigalgs`, engine / FIPS APIs), `tls.TLSSocket` renegotiation, DTLS.

## Tests

```bash
cargo test --test tls_connect_contract_tests --test tls_server_contract_tests -- --test-threads=1
cargo test --test tls_http2_conformance_fixtures_tests -- --test-threads=1
```

Conformance fixtures (run on real Node and on Amber): `tests/conformance/fixtures/tls_client_server.js`, `tls_cert_verification.js`, `tls_mutual_auth.js`. Static certificates live in `tests/conformance/fixtures/tls/` (`generate.sh` rotates them).
