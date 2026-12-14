// Mutual TLS: requestCert with rejectUnauthorized true/false, trusted and untrusted client certs.
const assert = require('node:assert');
const fs = require('node:fs');
const path = require('node:path');
const tls = require('node:tls');

const dir = path.join(__dirname, 'tls');
const read = (n) => fs.readFileSync(path.join(dir, n));

setTimeout(() => {
  console.error('tls_mutual_auth: timeout');
  process.exit(1);
}, 25000).unref();

function startServer(extra) {
  const seen = [];
  const server = tls.createServer(
    { key: read('server.key'), cert: read('server.pem'), ca: read('ca.pem'), requestCert: true, ...extra },
    (s) => {
      const peer = s.getPeerCertificate();
      seen.push({ authorized: s.authorized, authorizationError: s.authorizationError, cn: peer && peer.subject && peer.subject.CN });
      s.on('error', () => {});
      s.end('hi');
    }
  );
  server.on('tlsClientError', () => {});
  return new Promise((resolve) => server.listen(0, '127.0.0.1', () => resolve({ server, port: server.address().port, seen })));
}

function connect(port, extra) {
  return new Promise((resolve) => {
    const c = tls.connect({ host: '127.0.0.1', port, ca: read('ca.pem'), servername: 'localhost', ...extra });
    let out = '';
    c.setEncoding('utf8');
    c.on('data', (d) => (out += d));
    c.on('end', () => resolve({ ok: true, out }));
    c.on('error', (e) => resolve({ ok: false, code: e.code }));
    c.on('close', () => resolve({ ok: out === 'hi', out }));
  });
}

(async () => {
  {
    const { server, port, seen } = await startServer({ rejectUnauthorized: true });
    const good = await connect(port, { key: read('client.key'), cert: read('client.pem') });
    assert.strictEqual(good.ok, true);
    assert.strictEqual(good.out, 'hi');
    assert.strictEqual(seen.length, 1);
    assert.strictEqual(seen[0].authorized, true);
    assert.strictEqual(seen[0].cn, 'amber-client');
    const none = await connect(port, {});
    assert.strictEqual(none.out === 'hi', false);
    const rogue = await connect(port, { key: read('rogue-client.key'), cert: read('rogue-client.pem') });
    assert.strictEqual(rogue.out === 'hi', false);
    assert.strictEqual(seen.length, 1, 'rejected clients must not reach the connection handler');
    await new Promise((r) => server.close(r));
  }
  {
    const { server, port, seen } = await startServer({ rejectUnauthorized: false });
    const none = await connect(port, {});
    assert.strictEqual(none.out, 'hi');
    assert.strictEqual(seen[0].authorized, false);
    assert.strictEqual(seen[0].authorizationError, 'UNABLE_TO_GET_ISSUER_CERT');
    const rogue = await connect(port, { key: read('rogue-client.key'), cert: read('rogue-client.pem') });
    assert.strictEqual(rogue.out, 'hi');
    assert.strictEqual(seen[1].authorizationError, 'UNABLE_TO_VERIFY_LEAF_SIGNATURE');
    assert.strictEqual(seen[1].authorized, false);
    assert.strictEqual(seen[1].cn, 'amber-rogue-client');
    const good = await connect(port, { key: read('client.key'), cert: read('client.pem') });
    assert.strictEqual(good.out, 'hi');
    assert.strictEqual(seen[2].authorized, true);
    await new Promise((r) => server.close(r));
  }
  console.log('CONFORMANCE_PASS');
})().catch((e) => {
  console.error(e);
  process.exit(1);
});
