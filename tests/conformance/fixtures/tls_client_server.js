// TLS server/client roundtrip: echo, ALPN, protocol/cipher info, peer certificate, SNI contexts.
const assert = require('node:assert');
const fs = require('node:fs');
const path = require('node:path');
const tls = require('node:tls');

const dir = path.join(__dirname, 'tls');
const read = (n) => fs.readFileSync(path.join(dir, n));
const ca = read('ca.pem');

setTimeout(() => {
  console.error('tls_client_server: timeout');
  process.exit(1);
}, 25000).unref();

function listen(server) {
  return new Promise((resolve) => server.listen(0, '127.0.0.1', () => resolve(server.address().port)));
}

async function echoAndAlpn() {
  const seen = {};
  const server = tls.createServer(
    { key: read('server.key'), cert: read('server.pem'), ALPNProtocols: ['amber-b', 'amber-a'] },
    (socket) => {
      seen.alpn = socket.alpnProtocol;
      seen.authorized = socket.authorized;
      seen.encrypted = socket.encrypted;
      socket.setEncoding('utf8');
      let buf = '';
      socket.on('data', (d) => {
        buf += d;
        if (buf.endsWith('\n')) socket.end('echo:' + buf);
      });
    }
  );
  const port = await listen(server);
  const result = await new Promise((resolve, reject) => {
    const client = tls.connect(
      { host: '127.0.0.1', port, ca, servername: 'localhost', ALPNProtocols: ['amber-a', 'amber-c'] },
      () => {
        const info = {
          authorized: client.authorized,
          authorizationError: client.authorizationError,
          alpn: client.alpnProtocol,
          protocol: client.getProtocol(),
          cipher: client.getCipher().name,
          encrypted: client.encrypted,
          cert: client.getPeerCertificate(),
        };
        client.write('hello\n');
        let out = '';
        client.setEncoding('utf8');
        client.on('data', (d) => (out += d));
        client.on('end', () => resolve({ info, out }));
      }
    );
    client.on('error', reject);
  });
  assert.strictEqual(result.out, 'echo:hello\n');
  assert.strictEqual(result.info.authorized, true);
  assert.strictEqual(result.info.authorizationError, null);
  assert.strictEqual(result.info.alpn, 'amber-a');
  assert.strictEqual(seen.alpn, 'amber-a');
  assert.ok(/^TLSv1\.[23]$/.test(result.info.protocol), result.info.protocol);
  assert.ok(typeof result.info.cipher === 'string' && result.info.cipher.length > 0);
  assert.strictEqual(result.info.encrypted, true);
  assert.strictEqual(seen.encrypted, true);
  assert.strictEqual(result.info.cert.subject.CN, 'localhost');
  assert.strictEqual(result.info.cert.issuer.CN, 'Amber Test CA');
  assert.ok(/DNS:localhost/.test(result.info.cert.subjectaltname));
  assert.ok(/IP Address:127\.0\.0\.1/.test(result.info.cert.subjectaltname));
  assert.strictEqual(typeof result.info.cert.fingerprint256, 'string');
  await new Promise((r) => server.close(r));
}

async function noAlpnOverlap() {
  const server = tls.createServer({ key: read('server.key'), cert: read('server.pem'), ALPNProtocols: ['x'] }, (s) => s.end());
  const port = await listen(server);
  const alpn = await new Promise((resolve) => {
    const c = tls.connect({ host: '127.0.0.1', port, ca, servername: 'localhost', ALPNProtocols: ['y'] });
    c.on('secureConnect', () => {
      resolve(c.alpnProtocol);
      c.destroy();
    });
    c.on('error', () => resolve('error'));
  });
  assert.ok(alpn === false || alpn === 'error', 'unexpected alpn ' + alpn);
  await new Promise((r) => server.close(r));
}

async function sniContexts() {
  const server = tls.createServer({ key: read('server.key'), cert: read('server.pem') }, (s) => s.end('default'));
  server.addContext('other.example', { key: read('other.key'), cert: read('other.pem') });
  const port = await listen(server);
  const cnFor = (servername) =>
    new Promise((resolve, reject) => {
      const c = tls.connect({ host: '127.0.0.1', port, ca, servername, rejectUnauthorized: false }, () => {
        const cn = c.getPeerCertificate().subject.CN;
        c.destroy();
        resolve(cn);
      });
      c.on('error', reject);
    });
  assert.strictEqual(await cnFor('other.example'), 'other.example');
  assert.strictEqual(await cnFor('localhost'), 'localhost');
  await new Promise((r) => server.close(r));
}

async function clientSecureContext() {
  const ctx = tls.createSecureContext({ ca });
  assert.ok(ctx);
  const server = tls.createServer({ key: read('server.key'), cert: read('server.pem') }, (s) => s.end('ctx-ok'));
  const port = await listen(server);
  const body = await new Promise((resolve, reject) => {
    const c = tls.connect({ host: '127.0.0.1', port, secureContext: ctx, servername: 'localhost' });
    let out = '';
    c.setEncoding('utf8');
    c.on('data', (d) => (out += d));
    c.on('end', () => resolve(out));
    c.on('error', reject);
  });
  assert.strictEqual(body, 'ctx-ok');
  await new Promise((r) => server.close(r));
}

(async () => {
  assert.strictEqual(typeof tls.connect, 'function');
  assert.strictEqual(typeof tls.createServer, 'function');
  assert.strictEqual(typeof tls.checkServerIdentity, 'function');
  await echoAndAlpn();
  await noAlpnOverlap();
  await sniContexts();
  await clientSecureContext();
  console.log('CONFORMANCE_PASS');
})().catch((e) => {
  console.error(e);
  process.exit(1);
});
