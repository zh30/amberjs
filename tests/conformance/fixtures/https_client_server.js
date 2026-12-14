// https client against https.createServer and against a hand-written TLS HTTP/1.1 server
// (chunked, content-length, EOF-delimited bodies), plus certificate failures.
const assert = require('node:assert');
const fs = require('node:fs');
const path = require('node:path');
const https = require('node:https');
const tls = require('node:tls');

const dir = path.join(__dirname, 'tls');
const read = (n) => fs.readFileSync(path.join(dir, n));
const ca = read('ca.pem');

setTimeout(() => {
  console.error('https_client_server: timeout');
  process.exit(1);
}, 25000).unref();

function collect(res) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    res.on('data', (c) => chunks.push(Buffer.from(c)));
    res.on('end', () => resolve(Buffer.concat(chunks).toString('utf8')));
    res.on('error', reject);
  });
}

function request(options, body) {
  return new Promise((resolve, reject) => {
    const req = https.request(options, (res) => {
      collect(res).then((text) => resolve({ res, text }), reject);
    });
    req.on('error', reject);
    req.end(body);
  });
}

async function againstHttpsServer() {
  const server = https.createServer({ key: read('server.key'), cert: read('server.pem') }, (req, res) => {
    const parts = [];
    req.on('data', (c) => parts.push(Buffer.from(c)));
    req.on('end', () => {
      if (req.url === '/missing') {
        res.statusCode = 404;
        res.setHeader('content-type', 'text/plain');
        res.end('nope');
        return;
      }
      res.statusCode = 200;
      res.setHeader('content-type', 'application/json');
      res.setHeader('x-seen-method', req.method);
      res.end(JSON.stringify({ method: req.method, url: req.url, body: Buffer.concat(parts).toString('utf8'), ct: req.headers['content-type'] || null }));
    });
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const port = server.address().port;
  const base = { host: '127.0.0.1', port, ca, servername: 'localhost' };

  const get = await request({ ...base, path: '/hello?x=1', method: 'GET' });
  assert.strictEqual(get.res.statusCode, 200);
  assert.strictEqual(get.res.headers['content-type'], 'application/json');
  assert.strictEqual(get.res.headers['x-seen-method'], 'GET');
  assert.deepStrictEqual(JSON.parse(get.text), { method: 'GET', url: '/hello?x=1', body: '', ct: null });

  const post = await request({ ...base, path: '/p', method: 'POST', headers: { 'content-type': 'text/plain' } }, 'payload-é');
  assert.strictEqual(JSON.parse(post.text).body, 'payload-é');
  assert.strictEqual(JSON.parse(post.text).ct, 'text/plain');

  const large = 'abcdefghij'.repeat(30000);
  const chunkedUpload = await new Promise((resolve, reject) => {
    const req = https.request({ ...base, path: '/upload', method: 'POST' }, (res) => collect(res).then(resolve, reject));
    req.on('error', reject);
    req.write(large.slice(0, 1000));
    req.write(large.slice(1000));
    req.end();
  });
  assert.strictEqual(JSON.parse(chunkedUpload).body.length, large.length);
  assert.strictEqual(JSON.parse(chunkedUpload).body, large);

  const missing = await request({ ...base, path: '/missing' });
  assert.strictEqual(missing.res.statusCode, 404);
  assert.strictEqual(missing.text, 'nope');

  const viaGet = await new Promise((resolve, reject) => {
    https.get(`https://localhost:${port}/url-form`, { ca }, (res) => collect(res).then(resolve, reject)).on('error', reject);
  });
  assert.strictEqual(JSON.parse(viaGet).url, '/url-form');

  const failure = await new Promise((resolve) => {
    https.get({ host: '127.0.0.1', port, servername: 'localhost', path: '/' }, () => resolve('unexpected')).on('error', (e) => resolve(e.code));
  });
  assert.strictEqual(failure, 'UNABLE_TO_VERIFY_LEAF_SIGNATURE');

  const insecure = await request({ host: '127.0.0.1', port, servername: 'localhost', path: '/', rejectUnauthorized: false });
  assert.strictEqual(insecure.res.statusCode, 200);

  await new Promise((r) => server.close(r));
}

function rawServer(handler) {
  const server = tls.createServer({ key: read('server.key'), cert: read('server.pem') }, (socket) => {
    socket.on('error', () => {});
    let buf = '';
    socket.on('data', (d) => {
      buf += d.toString('latin1');
      const i = buf.indexOf('\r\n\r\n');
      if (i >= 0) {
        const head = buf.slice(0, i);
        buf = '';
        handler(socket, head);
      }
    });
  });
  return new Promise((r) => server.listen(0, '127.0.0.1', () => r({ server, port: server.address().port })));
}

async function againstRawServer() {
  const { server, port } = await rawServer((socket, head) => {
    const url = head.split(' ')[1];
    if (url === '/chunked') {
      socket.write('HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nTrailer: x-sum\r\n\r\n');
      socket.write('5\r\nhello\r\n');
      setTimeout(() => {
        socket.write('6\r\n world\r\n0\r\nx-sum: 11\r\n\r\n');
      }, 20);
    } else if (url === '/length') {
      socket.write('HTTP/1.1 201 Created\r\nContent-Length: 4\r\nX-Custom: a\r\nX-Custom: b\r\nConnection: close\r\n\r\nabcd');
      socket.end();
    } else if (url === '/eof') {
      socket.write('HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nuntil-eof');
      socket.end();
    } else if (url === '/early') {
      socket.write('HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nshort');
      socket.end();
    }
  });
  const base = { host: '127.0.0.1', port, ca, servername: 'localhost' };

  const chunked = await request({ ...base, path: '/chunked' });
  assert.strictEqual(chunked.text, 'hello world');
  assert.strictEqual(chunked.res.headers['transfer-encoding'], 'chunked');
  assert.strictEqual(chunked.res.trailers['x-sum'], '11');

  const len = await request({ ...base, path: '/length' });
  assert.strictEqual(len.res.statusCode, 201);
  assert.strictEqual(len.res.statusMessage, 'Created');
  assert.strictEqual(len.text, 'abcd');
  assert.strictEqual(len.res.headers['x-custom'], 'a, b');
  assert.ok(Array.isArray(len.res.rawHeaders) && len.res.rawHeaders.includes('X-Custom'));

  const eof = await request({ ...base, path: '/eof' });
  assert.strictEqual(eof.text, 'until-eof');

  const early = await request({ ...base, path: '/early' }).then(
    () => 'resolved',
    (e) => e.code
  );
  assert.ok(early === 'ECONNRESET' || early === 'resolved', String(early));
  await new Promise((r) => server.close(r));
}

async function keepAlive() {
  let connections = 0;
  const server = tls.createServer({ key: read('server.key'), cert: read('server.pem') }, (socket) => {
    connections += 1;
    socket.on('error', () => {});
    let buf = '';
    socket.on('data', (d) => {
      buf += d.toString('latin1');
      let i;
      while ((i = buf.indexOf('\r\n\r\n')) >= 0) {
        buf = buf.slice(i + 4);
        socket.write('HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\nok');
      }
    });
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const agent = new https.Agent({ keepAlive: true, maxSockets: 1, ca });
  const opts = { host: '127.0.0.1', port: server.address().port, servername: 'localhost', agent, path: '/' };
  for (let i = 0; i < 3; i++) {
    const r = await request(opts);
    assert.strictEqual(r.text, 'ok');
  }
  assert.strictEqual(connections, 1, 'keep-alive agent should reuse one TLS connection');
  agent.destroy();
  await new Promise((r) => server.close(r));
}

(async () => {
  assert.strictEqual(typeof https.request, 'function');
  assert.strictEqual(typeof https.get, 'function');
  assert.ok(https.globalAgent);
  assert.strictEqual(typeof https.Agent, 'function');
  await againstHttpsServer();
  await againstRawServer();
  await keepAlive();
  console.log('CONFORMANCE_PASS');
})().catch((e) => {
  console.error(e);
  process.exit(1);
});
