// HTTP/2 over TLS (ALPN h2): secure server/session, headers, streaming, trailers, flow control,
// certificate failures.
const assert = require('node:assert');
const crypto = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const http2 = require('node:http2');

const dir = path.join(__dirname, 'tls');
const read = (n) => fs.readFileSync(path.join(dir, n));
const ca = read('ca.pem');
const { HTTP2_HEADER_STATUS, HTTP2_HEADER_PATH, HTTP2_HEADER_METHOD } = http2.constants;

setTimeout(() => {
  console.error('http2_tls_alpn: timeout');
  process.exit(1);
}, 25000).unref();

const closed = (emitter) => new Promise((r) => emitter.once('close', r));

(async () => {
  const sessionInfo = {};
  const server = http2.createSecureServer({ key: read('server.key'), cert: read('server.pem') });
  server.on('session', (s) => {
    sessionInfo.alpn = s.alpnProtocol;
    sessionInfo.encrypted = s.encrypted;
  });
  server.on('stream', (stream, headers) => {
    const p = headers[HTTP2_HEADER_PATH];
    if (p === '/echo') {
      const chunks = [];
      stream.on('data', (c) => chunks.push(c));
      stream.on('end', () => {
        const body = Buffer.concat(chunks);
        stream.respond(
          { [HTTP2_HEADER_STATUS]: 200, 'content-type': 'application/octet-stream', 'x-len': String(body.length), 'x-method': headers[HTTP2_HEADER_METHOD] },
          { waitForTrailers: true }
        );
        stream.on('wantTrailers', () => stream.sendTrailers({ 'x-sha256': crypto.createHash('sha256').update(body).digest('hex') }));
        stream.end(body);
      });
    } else if (p === '/stream') {
      stream.respond({ [HTTP2_HEADER_STATUS]: 200 });
      let n = 0;
      const t = setInterval(() => {
        stream.write(`chunk${n}\n`);
        if (++n === 3) {
          clearInterval(t);
          stream.end('done\n');
        }
      }, 5);
    } else if (p === '/status') {
      stream.respond({ [HTTP2_HEADER_STATUS]: 418, 'set-cookie': ['a=1', 'b=2'] });
      stream.end();
    } else {
      stream.respond({ [HTTP2_HEADER_STATUS]: 404 });
      stream.end('missing');
    }
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const port = server.address().port;

  const client = http2.connect(`https://localhost:${port}`, { ca });
  await new Promise((resolve, reject) => {
    client.once('connect', resolve);
    client.once('error', reject);
  });
  assert.strictEqual(client.alpnProtocol, 'h2');
  assert.strictEqual(client.encrypted, true);
  assert.strictEqual(client.connecting, false);

  async function call(headers, body) {
    const req = client.request(headers);
    const result = { chunks: [] };
    req.on('response', (h) => (result.headers = h));
    req.on('trailers', (t) => (result.trailers = t));
    req.on('data', (c) => result.chunks.push(c));
    const end = new Promise((r) => req.on('end', r));
    if (body !== undefined) req.end(body);
    else req.end();
    await end;
    result.body = Buffer.concat(result.chunks);
    return result;
  }

  const small = await call({ [HTTP2_HEADER_METHOD]: 'POST', [HTTP2_HEADER_PATH]: '/echo' }, 'hello h2');
  assert.strictEqual(small.headers[HTTP2_HEADER_STATUS], 200);
  assert.strictEqual(small.headers['x-method'], 'POST');
  assert.strictEqual(small.headers['x-len'], '8');
  assert.strictEqual(small.body.toString(), 'hello h2');
  assert.strictEqual(small.trailers['x-sha256'], crypto.createHash('sha256').update('hello h2').digest('hex'));

  const big = crypto.randomBytes(1024 * 1024 + 123);
  const large = await call({ [HTTP2_HEADER_METHOD]: 'POST', [HTTP2_HEADER_PATH]: '/echo' }, big);
  assert.strictEqual(large.body.length, big.length);
  const sha = (b) => crypto.createHash('sha256').update(b).digest('hex');
  assert.strictEqual(sha(large.body), sha(big), 'large body round trip must be byte identical');
  assert.strictEqual(large.trailers['x-sha256'], crypto.createHash('sha256').update(big).digest('hex'));

  const streamed = await call({ [HTTP2_HEADER_PATH]: '/stream' });
  assert.strictEqual(streamed.body.toString(), 'chunk0\nchunk1\nchunk2\ndone\n');

  const status = await call({ [HTTP2_HEADER_PATH]: '/status' });
  assert.strictEqual(status.headers[HTTP2_HEADER_STATUS], 418);
  assert.deepStrictEqual(status.headers['set-cookie'], ['a=1', 'b=2']);

  const missing = await call({ [HTTP2_HEADER_PATH]: '/nope' });
  assert.strictEqual(missing.headers[HTTP2_HEADER_STATUS], 404);
  assert.strictEqual(missing.body.toString(), 'missing');

  const parallel = await Promise.all(
    Array.from({ length: 8 }, (_, i) => call({ [HTTP2_HEADER_METHOD]: 'POST', [HTTP2_HEADER_PATH]: '/echo' }, `req-${i}`))
  );
  assert.deepStrictEqual(parallel.map((r) => r.body.toString()), Array.from({ length: 8 }, (_, i) => `req-${i}`));

  assert.strictEqual(sessionInfo.alpn, 'h2');
  assert.strictEqual(sessionInfo.encrypted, true);

  const clientClosed = closed(client);
  client.close();
  await clientClosed;
  assert.strictEqual(client.closed, true);
  assert.strictEqual(client.destroyed, true);

  const untrusted = http2.connect(`https://localhost:${port}`);
  const code = await new Promise((resolve) => {
    untrusted.on('error', (e) => resolve(e.code));
    untrusted.on('connect', () => resolve('connected'));
  });
  assert.strictEqual(code, 'UNABLE_TO_VERIFY_LEAF_SIGNATURE');
  untrusted.destroy();

  const wrongHost = http2.connect(`https://127.0.0.1:${port}`, { ca, servername: 'wrong.example' });
  const code2 = await new Promise((resolve) => {
    wrongHost.on('error', (e) => resolve(e.code));
    wrongHost.on('connect', () => resolve('connected'));
  });
  assert.strictEqual(code2, 'ERR_TLS_CERT_ALTNAME_INVALID');
  wrongHost.destroy();

  await new Promise((r) => server.close(r));
  console.log('CONFORMANCE_PASS');
})().catch((e) => {
  console.error(e);
  process.exit(1);
});
