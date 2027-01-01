// Node `https` client: HTTP/1.1 over `tls.connect`, fully asynchronous.
// `https.createServer` stays the native http server with TLS (see http.rs).
(function () {
  'use strict';
  const N = globalThis.__amberSecure;
  if (!N || !N.internal || N.internal.httpsInstalled) return;
  const I = N.internal;
  const { EventEmitter, ReadableBase, mkErr, connect: tlsConnect } = I;
  const https = globalThis.https;
  const http = globalThis.http;
  if (!https) return;
  I.httpsInstalled = true;

  const STATUS_CODES = (http && http.STATUS_CODES) || {};
  const METHODS = (http && http.METHODS) || [];
  const TOKEN = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;
  const BAD_VALUE = /[^\t\x20-\x7e\x80-\xff]/;
  const NO_BODY_METHODS = new Set(['GET', 'HEAD', 'DELETE', 'OPTIONS', 'TRACE', 'CONNECT']);
  const FIRST_WINS = new Set([
    'age', 'authorization', 'content-length', 'content-type', 'etag', 'expires', 'from', 'host',
    'if-modified-since', 'if-unmodified-since', 'last-modified', 'location', 'max-forwards',
    'proxy-authorization', 'referer', 'retry-after', 'server', 'user-agent',
  ]);

  // ---- response parsing ----------------------------------------------------
  function buildHeaders(raw) {
    const headers = {};
    for (let i = 0; i < raw.length; i += 2) {
      const k = raw[i].toLowerCase();
      const v = raw[i + 1];
      if (k === 'set-cookie') {
        (headers[k] = headers[k] || []).push(v);
      } else if (headers[k] === undefined) {
        headers[k] = v;
      } else if (!FIRST_WINS.has(k)) {
        headers[k] += (k === 'cookie' ? '; ' : ', ') + v;
      }
    }
    return headers;
  }

  class ParseError extends Error {
    constructor(code, message) {
      super(message);
      this.code = code;
    }
  }

  class ResponseParser {
    constructor(method, handlers) {
      this.method = method;
      this.h = handlers;
      this.buf = Buffer.alloc(0);
      this.state = 'head';
      this.remaining = 0;
      this.eofBody = false;
    }
    feed(chunk) {
      this.buf = this.buf.length ? Buffer.concat([this.buf, chunk]) : chunk;
      this._run();
    }
    _run() {
      for (;;) {
        if (this.state === 'done') return;
        if (this.state === 'head') {
          const end = this.buf.indexOf('\r\n\r\n');
          if (end < 0) {
            if (this.buf.length > 64 * 1024) throw new ParseError('HPE_HEADER_OVERFLOW', 'Parse Error: Header overflow');
            return;
          }
          const head = this.buf.subarray(0, end).toString('latin1');
          this.buf = this.buf.subarray(end + 4);
          this._head(head);
        } else if (this.state === 'body-len') {
          if (this.buf.length === 0) return;
          const n = Math.min(this.remaining, this.buf.length);
          this.h.onData(this.buf.subarray(0, n));
          this.buf = this.buf.subarray(n);
          this.remaining -= n;
          if (this.remaining === 0) this._complete();
        } else if (this.state === 'body-eof') {
          if (this.buf.length) {
            this.h.onData(this.buf);
            this.buf = Buffer.alloc(0);
          }
          return;
        } else if (this.state === 'chunk-size') {
          const i = this.buf.indexOf('\r\n');
          if (i < 0) {
            if (this.buf.length > 1024) throw new ParseError('HPE_INVALID_CHUNK_SIZE', 'Parse Error: Invalid chunk size');
            return;
          }
          const line = this.buf.subarray(0, i).toString('latin1').split(';')[0].trim();
          if (!/^[0-9a-fA-F]+$/.test(line)) throw new ParseError('HPE_INVALID_CHUNK_SIZE', 'Parse Error: Invalid character in chunk size');
          this.buf = this.buf.subarray(i + 2);
          this.remaining = parseInt(line, 16);
          this.state = this.remaining === 0 ? 'trailers' : 'chunk-data';
        } else if (this.state === 'chunk-data') {
          if (this.buf.length === 0) return;
          const n = Math.min(this.remaining, this.buf.length);
          this.h.onData(this.buf.subarray(0, n));
          this.buf = this.buf.subarray(n);
          this.remaining -= n;
          if (this.remaining === 0) this.state = 'chunk-crlf';
        } else if (this.state === 'chunk-crlf') {
          if (this.buf.length < 2) return;
          if (this.buf[0] !== 13 || this.buf[1] !== 10) throw new ParseError('HPE_STRICT', 'Parse Error: Missing expected CR after chunk data');
          this.buf = this.buf.subarray(2);
          this.state = 'chunk-size';
        } else if (this.state === 'trailers') {
          const i = this.buf.indexOf('\r\n');
          if (i < 0) return;
          if (i === 0) {
            this.buf = this.buf.subarray(2);
            this._complete();
            continue;
          }
          const end = this.buf.indexOf('\r\n\r\n');
          if (end < 0) return;
          const block = this.buf.subarray(0, end).toString('latin1');
          this.buf = this.buf.subarray(end + 4);
          this.h.onTrailers(this._pairs(block.split('\r\n')));
          this._complete();
        }
      }
    }
    _pairs(lines) {
      const raw = [];
      for (const line of lines) {
        const c = line.indexOf(':');
        if (c <= 0 || !TOKEN.test(line.slice(0, c))) throw new ParseError('HPE_INVALID_HEADER_TOKEN', 'Parse Error: Invalid header value char');
        raw.push(line.slice(0, c), line.slice(c + 1).trim());
      }
      return raw;
    }
    _head(text) {
      const lines = text.split('\r\n');
      const m = /^HTTP\/(\d)\.(\d) (\d{3})(?: (.*))?$/.exec(lines[0]);
      if (!m) throw new ParseError('HPE_INVALID_CONSTANT', 'Parse Error: Expected HTTP/');
      const status = Number(m[3]);
      const rawHeaders = this._pairs(lines.slice(1));
      const headers = buildHeaders(rawHeaders);
      const info = {
        major: Number(m[1]),
        minor: Number(m[2]),
        status,
        message: m[4] === undefined ? '' : m[4],
        rawHeaders,
        headers,
      };
      if (status >= 100 && status < 200 && status !== 101) {
        this.h.onInformation && this.h.onInformation(info);
        return;
      }
      let bodyless = this.method === 'HEAD' || status === 204 || status === 304 || status === 101;
      const te = headers['transfer-encoding'];
      let framed = true;
      if (bodyless) {
        this.state = 'done';
      } else if (te && /chunked/i.test(te)) {
        this.state = 'chunk-size';
      } else if (headers['content-length'] !== undefined) {
        if (!/^\d+$/.test(headers['content-length'])) throw new ParseError('HPE_INVALID_CONTENT_LENGTH', 'Parse Error: Invalid character in Content-Length');
        this.remaining = Number(headers['content-length']);
        this.state = this.remaining === 0 ? 'done' : 'body-len';
      } else {
        this.state = 'body-eof';
        framed = false;
        this.eofBody = true;
      }
      info.framed = framed;
      this.h.onHead(info);
      if (this.state === 'done' && !this._completed) this._complete();
    }
    _complete() {
      this._completed = true;
      this.state = 'done';
      this.h.onComplete();
    }
    finishEof() {
      if (this.state === 'body-eof') {
        this._complete();
        return true;
      }
      return this.state === 'done';
    }
  }

  // ---- IncomingMessage -----------------------------------------------------
  class IncomingMessage extends ReadableBase {
    constructor(socket) {
      super();
      this.socket = socket;
      this.connection = socket;
      this.httpVersion = '1.1';
      this.httpVersionMajor = 1;
      this.httpVersionMinor = 1;
      this.complete = false;
      this.aborted = false;
      this.headers = {};
      this.rawHeaders = [];
      this.trailers = {};
      this.rawTrailers = [];
      this.statusCode = null;
      this.statusMessage = null;
      this.url = '';
      this.method = null;
      this.req = null;
      this.destroyed = false;
    }
    setTimeout(ms, cb) {
      if (this.socket) this.socket.setTimeout(ms, cb);
      return this;
    }
    destroy(err) {
      if (this.destroyed) return this;
      this.destroyed = true;
      if (this.socket) this.socket.destroy(err);
      return this;
    }
    _afterReadableEnd() {
      process.nextTick(() => this.emit('close'));
    }
  }

  // ---- Agent ---------------------------------------------------------------
  const TLS_KEYS = ['ca', 'cert', 'key', 'pfx', 'passphrase', 'rejectUnauthorized', 'servername', 'minVersion', 'maxVersion', 'ALPNProtocols'];

  class Agent extends EventEmitter {
    constructor(options) {
      super();
      this.options = Object.assign({}, options);
      this.defaultPort = 443;
      this.protocol = 'https:';
      this.keepAlive = !!this.options.keepAlive;
      this.keepAliveMsecs = this.options.keepAliveMsecs || 1000;
      this.maxSockets = this.options.maxSockets || Infinity;
      this.maxFreeSockets = this.options.maxFreeSockets === undefined ? 256 : this.options.maxFreeSockets;
      this.maxTotalSockets = this.options.maxTotalSockets || Infinity;
      this.scheduling = this.options.scheduling || 'lifo';
      this.sockets = {};
      this.freeSockets = {};
      this.requests = {};
      this.totalSocketCount = 0;
    }
    getName(options) {
      options = options || {};
      const parts = [options.host || 'localhost', options.port || 443, options.localAddress || '', options.family || ''];
      const tls = {};
      for (const k of TLS_KEYS) {
        if (options[k] !== undefined) tls[k] = typeof options[k] === 'string' || typeof options[k] === 'boolean' ? options[k] : I.pemList(options[k]);
      }
      return parts.join(':') + ':' + JSON.stringify(tls);
    }
    _take(name) {
      const free = this.freeSockets[name];
      while (free && free.length) {
        const s = this.scheduling === 'fifo' ? free.shift() : free.pop();
        if (!free.length) delete this.freeSockets[name];
        if (!s.destroyed && !s._closed) return s;
      }
      return null;
    }
    _track(name, socket) {
      (this.sockets[name] = this.sockets[name] || []).push(socket);
      this.totalSocketCount++;
      socket.once('close', () => {
        this._untrack(name, socket);
        this._pump(name);
      });
    }
    _untrack(name, socket) {
      const list = this.sockets[name];
      if (list) {
        const i = list.indexOf(socket);
        if (i >= 0) {
          list.splice(i, 1);
          this.totalSocketCount--;
        }
        if (!list.length) delete this.sockets[name];
      }
      const free = this.freeSockets[name];
      if (free) {
        const j = free.indexOf(socket);
        if (j >= 0) free.splice(j, 1);
        if (!free.length) delete this.freeSockets[name];
      }
    }
    _activeCount(name) {
      return (this.sockets[name] || []).length - (this.freeSockets[name] || []).length;
    }
    // Hands a connection to `req`, reusing an idle one or opening a new one within maxSockets.
    _acquire(name, options, req, cb) {
      const reused = this._take(name);
      if (reused) {
        reused.ref();
        reused.removeAllListeners('data');
        reused.removeAllListeners('end');
        cb(null, reused, true);
        return;
      }
      if (this._activeCount(name) >= this.maxSockets || this.totalSocketCount >= this.maxTotalSockets) {
        (this.requests[name] = this.requests[name] || []).push({ options, req, cb });
        return;
      }
      let socket;
      try {
        socket = this.createConnection(options);
      } catch (e) {
        cb(e);
        return;
      }
      this._track(name, socket);
      cb(null, socket, false);
    }
    _pump(name) {
      const q = this.requests[name];
      if (!q || !q.length) return;
      const next = q.shift();
      if (!q.length) delete this.requests[name];
      this._acquire(name, next.options, next.req, next.cb);
    }
    createConnection(options) {
      return tlsConnect(options);
    }
    // Called when a response finished cleanly and the connection may be kept.
    _release(name, socket, keep) {
      if (!keep || !this.keepAlive || socket.destroyed) {
        this._untrack(name, socket);
        socket.end();
        socket.once('finish', () => socket.destroy());
        this._pump(name);
        return;
      }
      const free = (this.freeSockets[name] = this.freeSockets[name] || []);
      if (free.length >= this.maxFreeSockets) {
        this._untrack(name, socket);
        socket.destroy();
        this._pump(name);
        return;
      }
      socket.unref();
      socket.setTimeout(0);
      socket.on('end', () => this._untrack(name, socket));
      socket.on('data', () => socket.destroy());
      free.push(socket);
      this._pump(name);
    }
    destroy() {
      for (const list of Object.values(this.sockets)) for (const s of list.slice()) s.destroy();
      for (const list of Object.values(this.freeSockets)) for (const s of list.slice()) s.destroy();
      this.sockets = {};
      this.freeSockets = {};
      this.requests = {};
      this.totalSocketCount = 0;
    }
  }

  const globalAgent = new Agent();

  // ---- argument normalisation ---------------------------------------------
  function urlToOptions(u) {
    const o = {
      protocol: u.protocol,
      hostname: u.hostname.startsWith('[') ? u.hostname.slice(1, -1) : u.hostname,
      path: `${u.pathname || '/'}${u.search || ''}`,
    };
    if (u.port !== '') o.port = Number(u.port);
    if (u.username || u.password) o.auth = `${decodeURIComponent(u.username)}:${decodeURIComponent(u.password)}`;
    return o;
  }

  function normalizeArgs(args) {
    let input = args[0];
    let options = args[1];
    let cb = args[2];
    if (typeof options === 'function') {
      cb = options;
      options = undefined;
    }
    if (typeof input === 'function') {
      cb = input;
      input = {};
      options = undefined;
    }
    let base = {};
    if (typeof input === 'string') {
      let u;
      try {
        u = new URL(input);
      } catch (_) {
        throw mkErr('ERR_INVALID_URL', 'Invalid URL');
      }
      base = urlToOptions(u);
    } else if (input instanceof URL) {
      base = urlToOptions(input);
    } else if (input && typeof input === 'object') {
      options = Object.assign({}, input, options);
      input = undefined;
    }
    return { options: Object.assign(base, options || {}), cb };
  }

  // ---- ClientRequest -------------------------------------------------------
  function validateHeader(name, value) {
    if (typeof name !== 'string' || !TOKEN.test(name)) {
      throw mkErr('ERR_INVALID_HTTP_TOKEN', `Header name must be a valid HTTP token ["${String(name)}"]`);
    }
    if (value === undefined) throw mkErr('ERR_HTTP_INVALID_HEADER_VALUE', `Invalid value "undefined" for header "${name}"`);
    const vals = Array.isArray(value) ? value : [value];
    for (const v of vals) {
      if (BAD_VALUE.test(String(v))) throw mkErr('ERR_INVALID_CHAR', `Invalid character in header content ["${name}"]`);
    }
  }

  function hostHeader(hostname, port) {
    const h = hostname.includes(':') && !hostname.startsWith('[') ? `[${hostname}]` : hostname;
    return port === 443 ? h : `${h}:${port}`;
  }

  class ClientRequest extends EventEmitter {
    constructor(args) {
      super();
      const { options, cb } = normalizeArgs(args);
      const protocol = options.protocol || 'https:';
      if (protocol !== 'https:') {
        throw mkErr('ERR_INVALID_PROTOCOL', `Protocol "${protocol}" not supported. Expected "https:"`);
      }
      const method = String(options.method || 'GET').toUpperCase();
      if (!TOKEN.test(method)) throw mkErr('ERR_INVALID_HTTP_TOKEN', `Method must be a valid HTTP token ["${method}"]`);
      const path = options.path === undefined || options.path === null ? '/' : String(options.path);
      if (/[\u0000-\u0020]/.test(path)) throw mkErr('ERR_UNESCAPED_CHARACTERS', 'Request path contains unescaped characters');
      this.method = method;
      this.path = path;
      this.protocol = 'https:';
      this.host = String(options.hostname || options.host || 'localhost');
      if (this.host.startsWith('[')) this.host = this.host.slice(1, -1);
      this.port = options.port === undefined || options.port === null ? 443 : Number(options.port);
      this._opts = options;
      this._headers = new Map();
      this._out = [];
      this._socket = null;
      this._headSent = false;
      this._chunked = false;
      this._ended = false;
      this._finished = false;
      this._res = null;
      this._parser = null;
      this._reused = false;
      this._timeout = options.timeout === undefined ? undefined : Number(options.timeout);
      this.aborted = false;
      this.destroyed = false;
      this.finished = false;
      this.writableEnded = false;
      this.reusedSocket = false;
      this.socket = null;
      this.connection = null;
      this.agent =
        options.agent === false
          ? new Agent()
          : options.agent instanceof Agent || (options.agent && typeof options.agent === 'object')
            ? options.agent
            : globalAgent;
      if (options.headers) {
        if (Array.isArray(options.headers)) {
          for (let i = 0; i < options.headers.length; i += 2) this.setHeader(options.headers[i], options.headers[i + 1]);
        } else {
          for (const k of Object.keys(options.headers)) this.setHeader(k, options.headers[k]);
        }
      }
      if (options.auth && !this.hasHeader('authorization')) {
        this.setHeader('Authorization', 'Basic ' + Buffer.from(String(options.auth)).toString('base64'));
      }
      if (typeof cb === 'function') this.once('response', cb);
      if (options.signal) {
        const sig = options.signal;
        const onAbort = () => {
          const e = mkErr('ABORT_ERR', 'The operation was aborted');
          e.name = 'AbortError';
          if (sig.reason) e.cause = sig.reason;
          this.destroy(e);
        };
        if (sig.aborted) process.nextTick(onAbort);
        else sig.addEventListener('abort', onAbort, { once: true });
      }
      process.nextTick(() => this._begin());
    }
    // -- headers
    setHeader(name, value) {
      if (this._headSent) throw mkErr('ERR_HTTP_HEADERS_SENT', 'Cannot set headers after they are sent to the client');
      validateHeader(name, value);
      this._headers.set(String(name).toLowerCase(), [String(name), value]);
      return this;
    }
    getHeader(name) {
      const e = this._headers.get(String(name).toLowerCase());
      return e ? e[1] : undefined;
    }
    hasHeader(name) {
      return this._headers.has(String(name).toLowerCase());
    }
    removeHeader(name) {
      if (this._headSent) throw mkErr('ERR_HTTP_HEADERS_SENT', 'Cannot remove headers after they are sent to the client');
      this._headers.delete(String(name).toLowerCase());
    }
    getHeaders() {
      const o = {};
      for (const [k, v] of this._headers) o[k] = v[1];
      return o;
    }
    getHeaderNames() {
      return Array.from(this._headers.keys());
    }
    getRawHeaderNames() {
      return Array.from(this._headers.values()).map((v) => v[0]);
    }
    get headersSent() {
      return this._headSent;
    }
    // -- connection
    _agentName() {
      const o = this._opts;
      return this.agent.getName({
        host: this.host,
        port: this.port,
        localAddress: o.localAddress,
        family: o.family,
        ca: o.ca,
        cert: o.cert,
        key: o.key,
        pfx: o.pfx,
        passphrase: o.passphrase,
        rejectUnauthorized: o.rejectUnauthorized,
        servername: o.servername,
        minVersion: o.minVersion,
        maxVersion: o.maxVersion,
      });
    }
    _connectOptions() {
      const o = this._opts;
      const out = Object.assign({}, this.agent.options, {
        host: this.host,
        port: this.port,
        ALPNProtocols: ['http/1.1'],
      });
      for (const k of ['ca', 'cert', 'key', 'pfx', 'passphrase', 'rejectUnauthorized', 'servername', 'minVersion', 'maxVersion', 'secureContext', 'checkServerIdentity']) {
        if (o[k] !== undefined) out[k] = o[k];
      }
      if (out.servername === undefined && !I.isIP(this.host)) out.servername = o.setHost === false ? undefined : this.host;
      return out;
    }
    _begin() {
      if (this.destroyed) return;
      this._name = this._agentName();
      this.agent._acquire(this._name, this._connectOptions(), this, (err, socket, reused) => {
        if (err) return this._fail(err);
        if (this.destroyed) {
          this.agent._release(this._name, socket, false);
          return;
        }
        this._attach(socket, reused);
      });
    }
    _attach(socket, reused) {
      this._socket = socket;
      this.socket = socket;
      this.connection = socket;
      this.reusedSocket = reused;
      this._reused = reused;
      this._onSockError = (e) => {
        if (this._socketErrored) return;
        this._socketErrored = true;
        this._fail(e);
      };
      this._onSockClose = () => this._socketClosed();
      this._onSockData = (c) => this._data(c);
      this._onSockEnd = () => this._socketEnded();
      this._onSockTimeout = () => this.emit('timeout');
      socket.on('error', this._onSockError);
      socket.on('close', this._onSockClose);
      socket.on('data', this._onSockData);
      socket.on('end', this._onSockEnd);
      socket.on('timeout', this._onSockTimeout);
      if (this._timeout) socket.setTimeout(this._timeout);
      this.emit('socket', socket);
      if (this.destroyed) return;
      const flush = () => {
        const out = this._out;
        this._out = [];
        for (const w of out) socket.write(w.buf, w.cb);
        if (this._ended) this._afterEnd();
      };
      if (socket.connecting) socket.once('secureConnect', flush);
      else flush();
    }
    _detach() {
      const s = this._socket;
      if (!s) return;
      s.removeListener('error', this._onSockError);
      s.removeListener('close', this._onSockClose);
      s.removeListener('data', this._onSockData);
      s.removeListener('end', this._onSockEnd);
      s.removeListener('timeout', this._onSockTimeout);
      s.on('error', () => {});
    }
    // -- body
    _buildHead(bodyLen) {
      const h = new Map(this._headers);
      if (!h.has('host')) h.set('host', ['Host', hostHeader(this.host, this.port)]);
      const hasCL = h.has('content-length');
      const hasTE = h.has('transfer-encoding');
      if (hasTE) {
        this._chunked = /chunked/i.test(String(h.get('transfer-encoding')[1]));
      } else if (!hasCL) {
        if (bodyLen !== undefined) {
          if (bodyLen > 0 || !NO_BODY_METHODS.has(this.method)) h.set('content-length', ['Content-Length', String(bodyLen)]);
        } else {
          this._chunked = true;
          h.set('transfer-encoding', ['Transfer-Encoding', 'chunked']);
        }
      }
      if (!h.has('connection')) h.set('connection', ['Connection', this.agent.keepAlive ? 'keep-alive' : 'close']);
      let head = `${this.method} ${this.path} HTTP/1.1\r\n`;
      for (const [, [name, value]] of h) {
        if (Array.isArray(value)) for (const v of value) head += `${name}: ${v}\r\n`;
        else head += `${name}: ${value}\r\n`;
      }
      return Buffer.from(head + '\r\n', 'latin1');
    }
    _emit(buf, cb) {
      if (this._socket && !this._socket.connecting) this._socket.write(buf, cb);
      else this._out.push({ buf, cb });
    }
    flushHeaders() {
      if (!this._headSent) {
        this._headSent = true;
        this._emit(this._buildHead(undefined));
      }
    }
    write(chunk, enc, cb) {
      if (typeof enc === 'function') {
        cb = enc;
        enc = undefined;
      }
      if (this._ended) {
        const e = mkErr('ERR_STREAM_WRITE_AFTER_END', 'write after end');
        process.nextTick(() => this.emit('error', e));
        return false;
      }
      if (this.destroyed) return false;
      const buf = I.toBuffer(chunk, enc);
      let head = null;
      if (!this._headSent) {
        this._headSent = true;
        head = this._buildHead(undefined);
      }
      if (buf.length === 0) {
        if (head) this._emit(head);
        if (typeof cb === 'function') process.nextTick(cb);
        return true;
      }
      const body = this._chunked
        ? Buffer.concat([Buffer.from(buf.length.toString(16) + '\r\n', 'latin1'), buf, Buffer.from('\r\n')])
        : buf;
      this._emit(head ? Buffer.concat([head, body]) : body, cb);
      return true;
    }
    end(chunk, enc, cb) {
      if (typeof chunk === 'function') {
        cb = chunk;
        chunk = undefined;
      } else if (typeof enc === 'function') {
        cb = enc;
        enc = undefined;
      }
      if (this._ended) return this;
      let buf = null;
      if (chunk !== undefined && chunk !== null) buf = I.toBuffer(chunk, enc);
      if (!this._headSent) {
        this._headSent = true;
        const head = this._buildHead(buf ? buf.length : 0);
        this._emit(buf && buf.length ? Buffer.concat([head, buf]) : head);
      } else if (buf && buf.length) {
        this.write(buf);
      }
      this._ended = true;
      this.writableEnded = true;
      this.writableFinished = true;
      if (this._chunked) this._emit(Buffer.from('0\r\n\r\n'));
      if (typeof cb === 'function') this.once('finish', cb);
      if (this._socket && !this._socket.connecting) this._afterEnd();
      return this;
    }
    _afterEnd() {
      if (this._finished) return;
      this._finished = true;
      this.finished = true;
      process.nextTick(() => {
        this.emit('upload-complete');
        this.emit('finish');
      });
    }
    setTimeout(ms, cb) {
      this._timeout = Number(ms) || 0;
      if (typeof cb === 'function') this.once('timeout', cb);
      if (this._socket) this._socket.setTimeout(this._timeout);
      return this;
    }
    setNoDelay() {}
    setSocketKeepAlive() {}
    // -- response
    _data(chunk) {
      if (!this._parser) {
        this._parser = new ResponseParser(this.method, {
          onHead: (info) => this._onHead(info),
          onData: (b) => this._res && this._res._pushData(b),
          onTrailers: (raw) => {
            if (!this._res) return;
            this._res.rawTrailers = raw;
            this._res.trailers = buildHeaders(raw);
          },
          onComplete: () => this._onComplete(),
          onInformation: (info) => this.emit('information', { statusCode: info.status, statusMessage: info.message, httpVersion: `${info.major}.${info.minor}`, headers: info.headers, rawHeaders: info.rawHeaders }),
        });
      }
      try {
        this._parser.feed(chunk);
      } catch (e) {
        this._fail(e);
      }
    }
    _onHead(info) {
      const res = new IncomingMessage(this._socket);
      res.httpVersionMajor = info.major;
      res.httpVersionMinor = info.minor;
      res.httpVersion = `${info.major}.${info.minor}`;
      res.statusCode = info.status;
      res.statusMessage = info.message || STATUS_CODES[info.status] || '';
      res.headers = info.headers;
      res.rawHeaders = info.rawHeaders;
      res.req = this;
      this._res = res;
      this.res = res;
      this._info = info;
      if (info.status === 101) {
        this._detach();
        const rest = this._parser.buf;
        this._parser.state = 'done';
        if (this.listenerCount('upgrade') > 0) {
          this.emit('upgrade', res, this._socket, rest);
        } else {
          this._socket.destroy();
        }
        return;
      }
      if (this.listenerCount('response') === 0) res.resume();
      this.emit('response', res);
    }
    _onComplete() {
      const res = this._res;
      if (!res) return;
      res.complete = true;
      const info = this._info;
      const conn = String(info.headers.connection || '').toLowerCase();
      const keep =
        info.framed &&
        this.agent.keepAlive &&
        !conn.includes('close') &&
        (info.major > 1 || info.minor >= 1 || conn.includes('keep-alive')) &&
        !this.destroyed;
      this._detach();
      const socket = this._socket;
      this._socket = null;
      this._released = true;
      res._pushEnd();
      res.once('close', () => this.emit('close'));
      this.agent._release(this._name, socket, keep);
    }
    _socketEnded() {
      if (this._parser && this._parser.state === 'body-eof') {
        this._parser.finishEof();
      }
    }
    _socketClosed() {
      if (this._released || this._failed) return;
      this._detach();
      if (this._parser && this._parser.state === 'body-eof' && this._res && !this._res.complete) {
        this._parser.finishEof();
        return;
      }
      if (this._res && !this._res.complete) {
        const res = this._res;
        res.aborted = true;
        res.emit('aborted');
        const e = mkErr('ECONNRESET', 'aborted');
        if (res.listenerCount('error') > 0) res.emit('error', e);
        res._pushEnd();
        this.emit('close');
        return;
      }
      if (!this._res) {
        const e = mkErr('ECONNRESET', 'socket hang up');
        this._fail(e);
      }
    }
    _fail(err) {
      if (this._failed) return;
      this._failed = true;
      if (this._socket) {
        this._detach();
        this._socket.destroy();
        this.agent._untrack(this._name, this._socket);
        this.agent._pump(this._name);
        this._socket = null;
      }
      this.destroyed = true;
      this.emit('error', err);
      process.nextTick(() => this.emit('close'));
    }
    destroy(err) {
      if (this.destroyed) return this;
      this.destroyed = true;
      if (!err && !this._res) {
        err = mkErr('ECONNRESET', 'socket hang up');
      }
      this._failed = true;
      const s = this._socket;
      if (s) {
        this._detach();
        s.destroy();
        this.agent._untrack(this._name, s);
        this.agent._pump(this._name);
      }
      this._socket = null;
      if (this._res && !this._res.complete) {
        this._res.aborted = true;
        this._res.emit('aborted');
        this._res._pushEnd();
      }
      process.nextTick(() => {
        if (err) this.emit('error', err);
        this.emit('close');
      });
      return this;
    }
    abort() {
      if (this.aborted) return;
      this.aborted = true;
      process.nextTick(() => this.emit('abort'));
      this.destroy();
    }
  }

  function request() {
    return new ClientRequest(arguments);
  }
  function get() {
    const req = new ClientRequest(arguments);
    req.method = 'GET';
    req.end();
    return req;
  }

  https.Agent = Agent;
  https.globalAgent = globalAgent;
  https.request = request;
  https.get = get;
  https.ClientRequest = ClientRequest;
  https.IncomingMessage = IncomingMessage;
  I.ClientRequest = ClientRequest;
  I.HttpIncomingMessage = IncomingMessage;
  I.parseHeaders = buildHeaders;
  void METHODS;

  // The native https server object has no EventEmitter surface; give it the http.Server one so
  // `listen(cb)`, `on('request')` and `close(cb)` behave like `http.createServer`.
  const nativeCreateServer = https.createServer;
  if (typeof nativeCreateServer === 'function' && !nativeCreateServer._amberWrapped) {
    const markEncrypted = (listener) =>
      function (req) {
        const socket = req && req.socket;
        if (socket && !socket.encrypted) socket.encrypted = true;
        return listener.apply(this, arguments);
      };
    const wrapped = function createServer(options, requestListener) {
      const args = Array.prototype.slice.call(arguments);
      const handlerIndex = typeof options === 'function' ? 0 : 1;
      const listener = args[handlerIndex];
      if (typeof listener === 'function') args[handlerIndex] = markEncrypted(listener);
      const server = nativeCreateServer.apply(https, args);
      if (http && typeof http.Server === 'function') {
        Object.setPrototypeOf(server, http.Server.prototype);
        server._events = Object.create(null);
        server._eventsCount = 0;
        if (typeof listener === 'function') server.on('request', args[handlerIndex]);
      }
      return server;
    };
    wrapped._amberWrapped = true;
    https.createServer = wrapped;
  }
  https.Server = http && http.Server;

  // `http.request('https://…')` historically routed to the TLS client; keep it working.
  if (http && !http._amberHttpsDelegate) {
    const origRequest = http.request;
    const origGet = http.get;
    const wantsHttps = (a) => {
      if (typeof a === 'string') return a.startsWith('https:');
      if (a instanceof URL) return a.protocol === 'https:';
      return !!(a && typeof a === 'object' && a.protocol === 'https:');
    };
    http.request = function () {
      return wantsHttps(arguments[0]) ? request.apply(this, arguments) : origRequest.apply(this, arguments);
    };
    http.get = function () {
      return wantsHttps(arguments[0]) ? get.apply(this, arguments) : origGet.apply(this, arguments);
    };
    http._amberHttpsDelegate = true;
  }
})();
