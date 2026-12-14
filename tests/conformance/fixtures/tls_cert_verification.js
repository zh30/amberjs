// TLS certificate verification: trusted CA, unknown issuer, self-signed, expired, hostname mismatch,
// rejectUnauthorized:false reporting, checkServerIdentity.
const assert = require('node:assert');
const fs = require('node:fs');
const path = require('node:path');
const tls = require('node:tls');

const dir = path.join(__dirname, 'tls');
const read = (n) => fs.readFileSync(path.join(dir, n));

setTimeout(() => {
  console.error('tls_cert_verification: timeout');
  process.exit(1);
}, 25000).unref();

function serve(name) {
  const server = tls.createServer({ key: read(name + '.key'), cert: read(name + '.pem') }, (s) => {
    s.on('error', () => {});
    s.end('ok');
  });
  server.on('tlsClientError', () => {});
  return new Promise((resolve) => server.listen(0, '127.0.0.1', () => resolve({ server, port: server.address().port })));
}

function attempt(port, opts) {
  return new Promise((resolve) => {
    const c = tls.connect({ host: '127.0.0.1', port, servername: 'localhost', ...opts }, () => {
      const r = { ok: true, authorized: c.authorized, authorizationError: c.authorizationError };
      c.destroy();
      resolve(r);
    });
    c.on('error', (e) => resolve({ ok: false, code: e.code, message: e.message }));
  });
}

async function check(serverName, clientOpts, expectation, label) {
  const { server, port } = await serve(serverName);
  try {
    const r = await attempt(port, clientOpts);
    expectation(r);
  } catch (e) {
    e.message = label + ': ' + e.message;
    throw e;
  } finally {
    await new Promise((res) => server.close(res));
  }
}

(async () => {
  await check('server', { ca: read('ca.pem') }, (r) => {
    assert.strictEqual(r.ok, true);
    assert.strictEqual(r.authorized, true);
    assert.strictEqual(r.authorizationError, null);
  }, 'trusted ca');

  await check('server', {}, (r) => {
    assert.strictEqual(r.ok, false);
    assert.strictEqual(r.code, 'UNABLE_TO_VERIFY_LEAF_SIGNATURE');
  }, 'default roots do not include the test CA');

  await check('server', { ca: read('rogue-ca.pem') }, (r) => {
    assert.strictEqual(r.ok, false);
    assert.strictEqual(r.code, 'UNABLE_TO_VERIFY_LEAF_SIGNATURE');
  }, 'wrong ca');

  await check('selfsigned', {}, (r) => {
    assert.strictEqual(r.ok, false);
    assert.strictEqual(r.code, 'DEPTH_ZERO_SELF_SIGNED_CERT');
  }, 'self-signed untrusted');

  await check('selfsigned', { ca: read('selfsigned.pem') }, (r) => {
    assert.strictEqual(r.ok, true);
    assert.strictEqual(r.authorized, true);
  }, 'self-signed pinned via ca');

  await check('expired', { ca: read('ca.pem') }, (r) => {
    assert.strictEqual(r.ok, false);
    assert.strictEqual(r.code, 'CERT_HAS_EXPIRED');
  }, 'expired');

  await check('other', { ca: read('ca.pem') }, (r) => {
    assert.strictEqual(r.ok, false);
    assert.strictEqual(r.code, 'ERR_TLS_CERT_ALTNAME_INVALID');
    assert.ok(/altnames|Hostname/.test(r.message), r.message);
  }, 'hostname mismatch');

  await check('server', { ca: read('ca.pem'), servername: 'wrong.example' }, (r) => {
    assert.strictEqual(r.ok, false);
    assert.strictEqual(r.code, 'ERR_TLS_CERT_ALTNAME_INVALID');
  }, 'servername mismatch');

  await check('expired', { rejectUnauthorized: false }, (r) => {
    assert.strictEqual(r.ok, true);
    assert.strictEqual(r.authorized, false);
    assert.strictEqual(r.authorizationError, 'CERT_HAS_EXPIRED');
  }, 'rejectUnauthorized false keeps authorizationError');

  await check('server', { ca: read('ca.pem'), servername: 'wrong.example', rejectUnauthorized: false }, (r) => {
    assert.strictEqual(r.ok, true);
  }, 'rejectUnauthorized false ignores hostname');

  const cert = {
    subject: { CN: 'localhost' },
    subjectaltname: 'DNS:localhost, IP Address:127.0.0.1',
  };
  assert.strictEqual(tls.checkServerIdentity('localhost', cert), undefined);
  assert.strictEqual(tls.checkServerIdentity('127.0.0.1', cert), undefined);
  const mismatch = tls.checkServerIdentity('example.com', cert);
  assert.ok(mismatch instanceof Error);
  assert.strictEqual(mismatch.code, 'ERR_TLS_CERT_ALTNAME_INVALID');
  assert.strictEqual(mismatch.host, 'example.com');
  const wildcard = { subject: { CN: 'x' }, subjectaltname: 'DNS:*.example.com' };
  assert.strictEqual(tls.checkServerIdentity('a.example.com', wildcard), undefined);
  assert.ok(tls.checkServerIdentity('a.b.example.com', wildcard) instanceof Error);

  let seenHost;
  await check('other', {
    ca: read('ca.pem'),
    checkServerIdentity: (host, c) => {
      seenHost = [host, c.subject.CN];
      return undefined;
    },
  }, (r) => {
    assert.strictEqual(r.ok, true);
    assert.strictEqual(r.authorized, true);
    assert.deepStrictEqual(seenHost, ['localhost', 'other.example']);
  }, 'custom checkServerIdentity accepting');

  await check('server', {
    ca: read('ca.pem'),
    checkServerIdentity: () => Object.assign(new Error('pinned mismatch'), { code: 'EPINNED' }),
  }, (r) => {
    assert.strictEqual(r.ok, false);
    assert.strictEqual(r.code, 'EPINNED');
  }, 'custom checkServerIdentity rejecting');

  await check('server', {
    ca: read('ca.pem'),
    rejectUnauthorized: false,
    checkServerIdentity: () => Object.assign(new Error('pinned mismatch'), { code: 'EPINNED' }),
  }, (r) => {
    assert.strictEqual(r.ok, true);
    assert.strictEqual(r.authorized, false);
    assert.strictEqual(r.authorizationError, 'EPINNED');
  }, 'custom checkServerIdentity with rejectUnauthorized false');

  console.log('CONFORMANCE_PASS');
})().catch((e) => {
  console.error(e);
  process.exit(1);
});
