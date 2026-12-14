// Cleartext HTTP/2 (h2c) with the compatibility API, stream resets, ping, respondWithFile,
// session lifecycle and connection errors.
const assert = require('node:assert');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const http2 = require('node:http2');

const { NGHTTP2_CANCEL, NGHTTP2_REFUSED_STREAM, NGHTTP2_INTERNAL_ERROR } = http2.constants;

setTimeout(() => {
  console.error('http2_h2c_compat: timeout');
  process.exit(1);
}, 25000).unref();

const listen = (server) => new Promise((r) => server.listen(0, '127.0.0.1', () => r(server.address().port)));
const once = (em, ev) => new Promise((r) => em.once(ev, r));

async function compat() {
  const server = http2.createServer((req, res) => {
    const chunks = [];
    req.on('data', (c) => chunks.push(c));
    req.on('end', () => {
      if (req.url === '/head') {
        res.writeHead(200, { 'x-head': 'yes' });
        res.end();
        return;
      }
      if (req.url === '/streamed') {
        res.setHeader('content-type', 'text/plain');
        res.write('a');
        res.write('b');
        res.end('c');
        return;
      }
      res.statusCode = 201;
      res.setHeader('x-compat', 'yes');
      res.end(
        JSON.stringify({
          method: req.method,
          url: req.url,
          httpVersion: req.httpVersion,
          body: Buffer.concat(chunks).toString(),
          custom: req.headers['x-in'],
          authority: typeof req.authority,
        })
      );
    });
  });
  const port = await listen(server);
  const client = http2.connect(`http://127.0.0.1:${port}`);
  const run = (headers, body, expectEnd) =>
    new Promise((resolve) => {
      const req = client.request(headers);
      let h;
      const chunks = [];
      req.on('response', (x) => (h = x));
      req.on('data', (c) => chunks.push(c));
      req.on('close', () => resolve({ h, body: Buffer.concat(chunks).toString(), req }));
      if (body !== undefined) req.end(body);
      else req.end();
    });

  const r = await run({ ':method': 'POST', ':path': '/c?x=1', 'x-in': 'abc' }, 'body!');
  assert.strictEqual(r.h[':status'], 201);
  assert.strictEqual(r.h['x-compat'], 'yes');
  assert.deepStrictEqual(JSON.parse(r.body), {
    method: 'POST',
    url: '/c?x=1',
    httpVersion: '2.0',
    body: 'body!',
    custom: 'abc',
    authority: 'string',
  });
  assert.strictEqual(r.req.rstCode, 0);
  assert.strictEqual(r.req.closed, true);

  const head = await run({ ':method': 'HEAD', ':path': '/head' });
  assert.strictEqual(head.h[':status'], 200);
  assert.strictEqual(head.h['x-head'], 'yes');
  assert.strictEqual(head.body, '');

  const streamed = await run({ ':path': '/streamed' });
  assert.strictEqual(streamed.body, 'abc');
  assert.strictEqual(streamed.h['content-type'], 'text/plain');

  const pings = await new Promise((resolve) => {
    client.ping((err, duration, payload) => resolve({ err, duration, len: payload && payload.length }));
  });
  assert.strictEqual(pings.err, null);
  assert.strictEqual(typeof pings.duration, 'number');
  assert.strictEqual(pings.len, 8);

  const urls = await Promise.all(
    [0, 1, 2, 3, 4].map((i) => run({ ':path': `/n${i}` }).then((x) => JSON.parse(x.body).url))
  );
  assert.deepStrictEqual(urls, ['/n0', '/n1', '/n2', '/n3', '/n4']);

  const closed = once(client, 'close');
  client.close();
  await closed;
  assert.strictEqual(client.closed, true);
  assert.strictEqual(client.destroyed, true);
  await new Promise((r) => server.close(r));
}

async function resets() {
  const server = http2.createServer();
  server.on('stream', (stream, headers) => {
    stream.on('error', () => {});
    stream.close(Number(headers[':path'].slice(1)));
  });
  const port = await listen(server);
  const client = http2.connect(`http://127.0.0.1:${port}`);
  for (const [code, expectError] of [
    [0, false],
    [NGHTTP2_CANCEL, false],
    [NGHTTP2_REFUSED_STREAM, true],
    [NGHTTP2_INTERNAL_ERROR, true],
  ]) {
    const req = client.request({ ':path': `/${code}` });
    let err = null;
    req.on('error', (e) => (err = e));
    req.resume();
    await once(req, 'close');
    assert.strictEqual(req.rstCode, code, `rstCode for ${code}`);
    assert.strictEqual(!!err, expectError, `error for ${code}`);
    if (expectError) assert.strictEqual(err.code, 'ERR_HTTP2_STREAM_ERROR');
  }
  const own = client.request({ ':path': '/0' });
  own.on('error', () => {});
  own.close(NGHTTP2_CANCEL);
  await once(own, 'close');
  assert.strictEqual(own.rstCode, NGHTTP2_CANCEL);
  client.close();
  await once(client, 'close');
  await new Promise((r) => server.close(r));
}

async function respondWithFile() {
  const file = path.join(os.tmpdir(), `amber-h2-${process.pid}-${Date.now()}.txt`);
  fs.writeFileSync(file, 'file-body-' + 'x'.repeat(2000));
  const server = http2.createServer();
  server.on('stream', (stream) => {
    stream.respondWithFile(file, { 'content-type': 'text/plain' });
  });
  const port = await listen(server);
  const client = http2.connect(`http://127.0.0.1:${port}`);
  const req = client.request({ ':path': '/' });
  let headers;
  let body = '';
  req.setEncoding('utf8');
  req.on('response', (h) => (headers = h));
  req.on('data', (c) => (body += c));
  await once(req, 'end');
  assert.strictEqual(headers[':status'], 200);
  assert.strictEqual(headers['content-type'], 'text/plain');
  assert.strictEqual(body, 'file-body-' + 'x'.repeat(2000));
  assert.strictEqual(headers['content-length'], String(body.length));
  client.close();
  await once(client, 'close');
  await new Promise((r) => server.close(r));
  fs.unlinkSync(file);
}

async function errorsAndApi() {
  const refused = http2.connect('http://127.0.0.1:1');
  const code = await new Promise((resolve) => refused.on('error', (e) => resolve(e.code)));
  assert.strictEqual(code, 'ECONNREFUSED');

  assert.strictEqual(http2.constants.HTTP2_HEADER_STATUS, ':status');
  assert.strictEqual(http2.constants.NGHTTP2_CANCEL, 8);
  const defaults = http2.getDefaultSettings();
  assert.strictEqual(typeof defaults.initialWindowSize, 'number');
  assert.strictEqual(typeof http2.sensitiveHeaders, 'symbol');
  const packed = http2.getPackedSettings({ enablePush: false });
  assert.ok(Buffer.isBuffer(packed) || packed instanceof Uint8Array);
  assert.strictEqual(http2.getUnpackedSettings(packed).enablePush, false);
}

(async () => {
  await compat();
  await resets();
  await respondWithFile();
  await errorsAndApi();
  console.log('CONFORMANCE_PASS');
})().catch((e) => {
  console.error(e);
  process.exit(1);
});
