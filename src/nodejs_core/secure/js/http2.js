// Node `http2` over the native `h2` engine (`__amberSecure.h2*`).
(function () {
  'use strict';
  const N = globalThis.__amberSecure;
  if (!N || !N.internal || N.internal.http2Installed) return;
  const I = N.internal;
  N.internal.http2Installed = true;
  const { EventEmitter, ReadableBase, DuplexBase, register, unregister, ensurePump, mkErr, nativeErr, unavailable, toBuffer } = I;
  const C = I.h2constants;

  const kSensitive = Symbol('nodejs.http2.sensitiveHeaders');
  const CONNECTION_HEADERS = new Set(['connection', 'upgrade', 'http2-settings', 'keep-alive', 'proxy-connection', 'transfer-encoding']);
  const SINGLE_VALUE = new Set([
    ':status', ':method', ':authority', ':scheme', ':path', ':protocol', 'access-control-allow-credentials',
    'access-control-max-age', 'access-control-request-method', 'age', 'authorization', 'content-encoding',
    'content-language', 'content-length', 'content-location', 'content-md5', 'content-range', 'content-type',
    'date', 'dnt', 'etag', 'expires', 'from', 'host', 'if-match', 'if-modified-since', 'if-none-match',
    'if-range', 'if-unmodified-since', 'last-modified', 'location', 'max-forwards', 'proxy-authorization',
    'range', 'referer', 'retry-after', 'tk', 'upgrade-insecure-requests', 'user-agent', 'x-content-type-options',
  ]);
  const NO_PAYLOAD = new Set(['DELETE', 'GET', 'HEAD']);
  const TOKEN = /^:?[!#$%&'*+\-.^_`|~0-9a-z]+$/;
  const BAD_VALUE = /[^\t\x20-\x7e\x80-\xff]/;

  const ERROR_NAMES = {};
  for (const k of [
    'NGHTTP2_NO_ERROR', 'NGHTTP2_PROTOCOL_ERROR', 'NGHTTP2_INTERNAL_ERROR', 'NGHTTP2_FLOW_CONTROL_ERROR',
    'NGHTTP2_SETTINGS_TIMEOUT', 'NGHTTP2_STREAM_CLOSED', 'NGHTTP2_FRAME_SIZE_ERROR', 'NGHTTP2_REFUSED_STREAM',
    'NGHTTP2_CANCEL', 'NGHTTP2_COMPRESSION_ERROR', 'NGHTTP2_CONNECT_ERROR', 'NGHTTP2_ENHANCE_YOUR_CALM',
    'NGHTTP2_INADEQUATE_SECURITY', 'NGHTTP2_HTTP_1_1_REQUIRED',
  ]) {
    ERROR_NAMES[C[k]] = k;
  }

  // ---- headers -------------------------------------------------------------
  function pairsToHeaders(pairs) {
    const headers = Object.create(null);
    const raw = [];
    for (const [name, value] of pairs) {
      raw.push(name, value);
      if (name === ':status') {
        if (headers[name] === undefined) headers[name] = Number(value);
      } else if (name === 'set-cookie') {
        (headers[name] = headers[name] || []).push(value);
      } else if (headers[name] === undefined) {
        headers[name] = value;
      } else if (name === 'cookie') {
        headers[name] += '; ' + value;
      } else if (!SINGLE_VALUE.has(name)) {
        headers[name] += ', ' + value;
      }
    }
    return { headers, raw };
  }

  // kind: 'request' | 'response' | 'trailers'
  function headersToPairs(input, kind) {
    const pseudo = [];
    const rest = [];
    const obj = input || {};
    for (const key of Object.keys(obj)) {
      const name = key.toLowerCase();
      let value = obj[key];
      if (value === undefined || name === '') continue;
      if (!TOKEN.test(name)) throw mkErr('ERR_INVALID_HTTP_TOKEN', `Header name must be a valid HTTP token ["${key}"]`);
      if (name.charCodeAt(0) === 58) {
        if (kind === 'trailers') throw mkErr('ERR_HTTP2_INVALID_PSEUDOHEADER', `"${name}" is an invalid pseudoheader or is used incorrectly`);
        const ok = kind === 'request' ? [':method', ':path', ':scheme', ':authority', ':protocol'] : [':status'];
        if (!ok.includes(name)) throw mkErr('ERR_HTTP2_INVALID_PSEUDOHEADER', `"${name}" is an invalid pseudoheader or is used incorrectly`);
      }
      if (value === null) throw mkErr('ERR_HTTP2_INVALID_HEADER_VALUE', `Invalid value "null" for header "${name}"`);
      if (CONNECTION_HEADERS.has(name) || (name === 'te' && String(value) !== 'trailers')) {
        throw mkErr('ERR_HTTP2_INVALID_CONNECTION_HEADERS', `HTTP/1 Connection specific headers are forbidden: "${name}"`);
      }
      const list = Array.isArray(value) ? value : [value];
      for (const v of list) {
        const s = String(v);
        if (BAD_VALUE.test(s)) throw mkErr('ERR_INVALID_CHAR', `Invalid character in header content ["${name}"]`);
        (name.charCodeAt(0) === 58 ? pseudo : rest).push([name, s]);
      }
    }
    return pseudo.concat(rest);
  }

  function statusOf(headers) {
    let status = headers[':status'];
    if (status === undefined) status = 200;
    status = Number(status);
    if (!Number.isInteger(status) || status < 100 || status > 999) {
      throw mkErr('ERR_HTTP2_STATUS_INVALID', `Invalid status code: ${String(headers[':status'])}`);
    }
    if (status === 101) throw mkErr('ERR_HTTP2_STATUS_101', 'HTTP status code 101 (Switching Protocols) is forbidden in HTTP/2');
    return status;
  }

  // ---- settings ------------------------------------------------------------
  function defaultSettings() {
    return {
      headerTableSize: 4096,
      enablePush: true,
      initialWindowSize: 65535,
      maxFrameSize: 16384,
      maxConcurrentStreams: 4294967295,
      maxHeaderSize: 65535,
      maxHeaderListSize: 65535,
      enableConnectProtocol: false,
    };
  }
  const SETTING_IDS = [
    ['headerTableSize', 1],
    ['enablePush', 2],
    ['maxConcurrentStreams', 3],
    ['initialWindowSize', 4],
    ['maxFrameSize', 5],
    ['maxHeaderListSize', 6],
    ['enableConnectProtocol', 8],
  ];
  function validateSettings(s) {
    if (s === undefined) return {};
    if (s === null || typeof s !== 'object') throw mkErr('ERR_INVALID_ARG_TYPE', 'The "settings" argument must be of type object.');
    const ranges = {
      headerTableSize: [0, 4294967295],
      initialWindowSize: [0, 2147483647],
      maxFrameSize: [16384, 16777215],
      maxConcurrentStreams: [0, 4294967295],
      maxHeaderListSize: [0, 4294967295],
      maxHeaderSize: [0, 4294967295],
    };
    for (const k of Object.keys(ranges)) {
      if (s[k] !== undefined) {
        const v = s[k];
        if (typeof v !== 'number' || !Number.isInteger(v) || v < ranges[k][0] || v > ranges[k][1]) {
          throw mkErr('ERR_HTTP2_INVALID_SETTING_VALUE', `Invalid value for setting "${k}": ${String(v)}`);
        }
      }
    }
    for (const k of ['enablePush', 'enableConnectProtocol']) {
      if (s[k] !== undefined && typeof s[k] !== 'boolean') {
        throw mkErr('ERR_HTTP2_INVALID_SETTING_VALUE', `Invalid value for setting "${k}": ${String(s[k])}`);
      }
    }
    return s;
  }
  function nativeSettings(s) {
    const out = {};
    if (s.initialWindowSize !== undefined) out.initialWindowSize = s.initialWindowSize;
    if (s.maxConcurrentStreams !== undefined) out.maxConcurrentStreams = s.maxConcurrentStreams;
    if (s.maxFrameSize !== undefined) out.maxFrameSize = s.maxFrameSize;
    const hl = s.maxHeaderListSize !== undefined ? s.maxHeaderListSize : s.maxHeaderSize;
    if (hl !== undefined) out.maxHeaderListSize = hl;
    return out;
  }
  function getPackedSettings(settings) {
    validateSettings(settings);
    const parts = [];
    for (const [name, id] of SETTING_IDS) {
      let v = settings && settings[name];
      if (name === 'maxHeaderListSize' && v === undefined && settings) v = settings.maxHeaderSize;
      if (v === undefined) continue;
      if (typeof v === 'boolean') v = v ? 1 : 0;
      const b = Buffer.alloc(6);
      const u = v >>> 0;
      b[0] = (id >>> 8) & 0xff;
      b[1] = id & 0xff;
      b[2] = (u >>> 24) & 0xff;
      b[3] = (u >>> 16) & 0xff;
      b[4] = (u >>> 8) & 0xff;
      b[5] = u & 0xff;
      parts.push(b);
    }
    return Buffer.concat(parts);
  }
  function getUnpackedSettings(buf) {
    if (!(buf instanceof Uint8Array)) {
      throw mkErr('ERR_INVALID_ARG_TYPE', 'The "buf" argument must be an instance of Buffer, TypedArray, or DataView.');
    }
    if (buf.length % 6 !== 0) throw mkErr('ERR_HTTP2_INVALID_PACKED_SETTINGS_LENGTH', 'Packed settings length must be a multiple of six');
    const b = Buffer.from(buf.buffer, buf.byteOffset, buf.byteLength);
    const out = {};
    for (let i = 0; i < b.length; i += 6) {
      const id = (b[i] << 8) | b[i + 1];
      const v = ((b[i + 2] << 24) | (b[i + 3] << 16) | (b[i + 4] << 8) | b[i + 5]) >>> 0;
      switch (id) {
        case 1: out.headerTableSize = v; break;
        case 2: out.enablePush = v !== 0; break;
        case 3: out.maxConcurrentStreams = v; break;
        case 4: out.initialWindowSize = v; break;
        case 5: out.maxFrameSize = v; break;
        case 6: out.maxHeaderListSize = v; out.maxHeaderSize = v; break;
        case 8: out.enableConnectProtocol = v !== 0; break;
        default: break;
      }
    }
    return out;
  }

  // ---- shared bits ---------------------------------------------------------
  function sessionError(ev, ctx) {
    const o = JSON.parse(ev.s);
    if (o.code === 'ERR_HTTP2_ERROR' && o.reason !== null && o.reason !== undefined && o.reason !== 0) {
      const name = ERROR_NAMES[o.reason] || String(o.reason);
      const e = mkErr('ERR_HTTP2_SESSION_ERROR', `Session closed with error code ${name}`);
      e.errorCode = o.reason;
      e.detail = o.message;
      return e;
    }
    return nativeErr(o, ctx);
  }

  function proxySocket(info, der, session) {
    const sock = {
      remoteAddress: info.remoteAddress,
      remotePort: info.remotePort,
      remoteFamily: info.family,
      localAddress: info.localAddress,
      localPort: info.localPort,
      encrypted: !!info.protocol,
      alpnProtocol: info.alpn || false,
      servername: info.servername,
      authorized: !!info.authorized,
      authorizationError: info.authorizationError || null,
      destroyed: false,
      getPeerCertificate: () => I.certObject(info.peerCert, der),
      getProtocol: () => info.protocol || null,
      getCipher: () =>
        info.cipher ? { name: I.opensslCipherName(info.cipher, info.protocol), standardName: info.cipher, version: info.protocol } : null,
      setTimeout: (ms, cb) => session.setTimeout(ms, cb),
      ref: () => session.ref(),
      unref: () => session.unref(),
      address: () => ({ port: info.localPort, address: info.localAddress, family: info.family }),
      destroy: (e) => session.destroy(e),
    };
    return sock;
  }

  // ---- streams -------------------------------------------------------------
  class Http2Stream extends DuplexBase {
    constructor(session, sid) {
      super();
      this.session = session;
      this._sid = sid;
      this.id = undefined;
      this.pending = true;
      this.closed = false;
      this.aborted = false;
      this.rstCode = undefined;
      this.headersSent = false;
      this.sentHeaders = undefined;
      this.sentInfoHeaders = undefined;
      this.sentTrailers = undefined;
      this.endAfterHeaders = false;
      this.state = {};
      this._rstSent = false;
      this._waitForTrailers = false;
      this._wantEmitted = false;
      this._refd = true;
      this._timeoutMs = 0;
      this._timeoutTimer = null;
      this._head = false;
      this._noClose = false;
      register(sid, this);
    }
    get bufferSize() {
      return this._pending;
    }
    get connecting() {
      return this.pending;
    }
    setTimeout(ms, cb) {
      this._timeoutMs = Number(ms) || 0;
      if (typeof cb === 'function') this.once('timeout', cb);
      if (this._timeoutTimer) clearTimeout(this._timeoutTimer);
      this._timeoutTimer = null;
      this._touch();
      return this;
    }
    _touch() {
      if (this._timeoutMs > 0 && !this.closed) {
        if (this._timeoutTimer) clearTimeout(this._timeoutTimer);
        this._timeoutTimer = setTimeout(() => this.emit('timeout'), this._timeoutMs);
        this._timeoutTimer.unref();
      }
    }
    priority() {}
    sendTrailers(headers) {
      if (this.destroyed || this.closed) throw mkErr('ERR_HTTP2_INVALID_STREAM', 'The stream has been destroyed');
      if (!this._waitForTrailers || !this._wantEmitted) {
        throw mkErr('ERR_HTTP2_TRAILERS_NOT_READY', 'Trailing headers cannot be sent until after the wantTrailers event is emitted');
      }
      if (this.sentTrailers) throw mkErr('ERR_HTTP2_TRAILERS_ALREADY_SENT', 'Trailing headers have already been sent');
      const pairs = headersToPairs(headers, 'trailers');
      this.sentTrailers = headers;
      if (pairs.length === 0) {
        N.h2Data(this._sid, Buffer.alloc(0), true);
        this._wq.push({ len: 0 });
      } else {
        N.h2Trailers(this._sid, JSON.stringify(pairs));
      }
      this._endAcked = pairs.length > 0;
      if (pairs.length > 0) this._checkFinish();
    }
    _checkFinish() {
      if (this._waitForTrailers && this._ending && !this._wantEmitted && this._wq.length === 0 && !this.closed) {
        this._wantEmitted = true;
        process.nextTick(() => {
          if (!this.closed && this.listenerCount('wantTrailers') > 0) this.emit('wantTrailers');
          else if (!this.closed && !this.sentTrailers) {
            N.h2Data(this._sid, Buffer.alloc(0), true);
            this._wq.push({ len: 0 });
            this._endAcked = true;
          }
        });
        return;
      }
      super._checkFinish();
    }
    close(code, callback) {
      if (code === undefined) code = 0;
      if (typeof code === 'function') {
        callback = code;
        code = 0;
      }
      if (!Number.isInteger(code) || code < 0 || code > 4294967295) {
        throw mkErr('ERR_OUT_OF_RANGE', `The value of "code" is out of range. It must be >= 0 && <= 4294967295. Received ${String(code)}`);
      }
      if (typeof callback === 'function') this.once('close', callback);
      if (this.closed) return;
      if (!this._rstSent) {
        this._rstSent = true;
        N.h2Rst(this._sid, code);
      }
      this.destroyed = true;
      this._rstCodeSent = code;
    }
    destroy(err) {
      if (this.closed) return this;
      const fresh = !this.destroyed;
      this.destroyed = true;
      if (!this._rstSent) {
        this._rstSent = true;
        const finished = this._rEnded && this._finished;
        this._rstCodeSent = err ? 2 : finished ? 0 : 8;
        N.h2Rst(this._sid, this._rstCodeSent);
      }
      if (err && fresh) {
        process.nextTick(() => {
          this._failWrites(err);
          this.emit('error', err);
        });
      }
      return this;
    }
    ref() {
      this._refd = true;
      ensurePump();
      return this;
    }
    unref() {
      this._refd = false;
      ensurePump();
      return this;
    }
    _nativeWrite(buf) {
      if (this._beforeWrite) this._beforeWrite();
      this._touch();
      N.h2Data(this._sid, buf, false);
    }
    _nativeEnd() {
      if (this._beforeWrite && this._beforeWrite(true)) return;
      if (this._waitForTrailers) {
        this._needEndAck = true;
        return;
      }
      this._wq.push({ len: 0 });
      N.h2Data(this._sid, Buffer.alloc(0), true);
    }
    _markEnded() {
      this._ending = true;
      this.writable = false;
      this.writableEnded = true;
    }
    _applyHeaders(info) {
      const { headers, raw } = pairsToHeaders(info.h);
      return { headers, raw, flags: info.end ? C.NGHTTP2_FLAG_END_STREAM : C.NGHTTP2_FLAG_NONE };
    }
    _onEvent(ev) {
      switch (ev.k) {
        case 'h2sent':
          this.id = ev.n;
          this.pending = false;
          this.emit('ready');
          break;
        case 'h2response': {
          const info = JSON.parse(ev.s);
          const h = this._applyHeaders(info);
          this.pending = false;
          this.emit('response', h.headers, h.flags, h.raw);
          break;
        }
        case 'h2headers': {
          const h = this._applyHeaders(JSON.parse(ev.s));
          this.emit('trailers', h.headers, h.flags, h.raw);
          break;
        }
        case 'h2data':
          this._touch();
          this._pushData(Buffer.from(ev.b.buffer, ev.b.byteOffset, ev.b.byteLength));
          break;
        case 'h2end':
          this._pushEnd();
          break;
        case 'h2drain':
          this._ack();
          break;
        case 'h2rst':
          this._peerRst = ev.n;
          break;
        case 'h2streamerror':
          this._nativeError = I.nativeErr(ev.s);
          break;
        case 'h2streamclose':
          this._finalize(ev.n);
          break;
        default:
          break;
      }
    }
    _finalize(code) {
      if (this.closed) return;
      this.closed = true;
      this.destroyed = true;
      this.pending = false;
      this.writable = false;
      this.rstCode = code;
      if (this._timeoutTimer) clearTimeout(this._timeoutTimer);
      unregister(this._sid);
      let err = this._nativeError;
      if (!err && code !== 0 && code !== 8) {
        const name = ERROR_NAMES[code] || String(code);
        err = mkErr('ERR_HTTP2_STREAM_ERROR', `Stream closed with error code ${name}`);
      }
      if (!this._rEnded && !err) this._pushEnd();
      if (!this._rEnded) {
        this.aborted = true;
        this.readable = false;
        process.nextTick(() => this.emit('aborted'));
      }
      this._failWrites(err || mkErr('ERR_STREAM_DESTROYED', 'Cannot call write after a stream was destroyed'));
      this.session && this.session._streamClosed(this);
      process.nextTick(() => {
        if (err) this.emit('error', err);
        this.emit('close');
      });
    }
  }

  class ClientHttp2Stream extends Http2Stream {}

  class ServerHttp2Stream extends Http2Stream {
    constructor(session, sid, h2id, requestHeaders) {
      super(session, sid);
      this.id = h2id;
      this.pending = false;
      this.pushAllowed = false;
      this._requestHeaders = requestHeaders;
      this._head = requestHeaders[':method'] === 'HEAD';
    }
    get headRequest() {
      return this._head;
    }
    _beforeWrite(ending) {
      if (!this.headersSent) {
        if (ending) {
          this.respond({ ':status': 200 }, { endStream: true });
          return true;
        }
        this.respond({ ':status': 200 });
      }
      return false;
    }
    respond(headers, options) {
      if (this.destroyed || this.closed) throw mkErr('ERR_HTTP2_INVALID_STREAM', 'The stream has been destroyed');
      if (this.headersSent) throw mkErr('ERR_HTTP2_HEADERS_SENT', 'Response has already been initiated.');
      options = Object.assign({}, options);
      headers = Object.assign({}, headers);
      headers[':status'] = statusOf(headers);
      const pairs = headersToPairs(headers, 'response');
      let endStream = !!options.endStream;
      if (this._head) endStream = true;
      this._waitForTrailers = !!options.waitForTrailers && !endStream;
      this.sentHeaders = headers;
      this.headersSent = true;
      N.h2Respond(this._sid, JSON.stringify(pairs), endStream);
      if (endStream) {
        this._markEnded();
        this._checkFinish();
      }
    }
    additionalHeaders() {
      throw unavailable('http2 `stream.additionalHeaders` (1xx informational responses)');
    }
    pushStream() {
      throw unavailable('http2 server push (`stream.pushStream`)');
    }
    respondWithFD() {
      throw unavailable('http2 `stream.respondWithFD` (use respondWithFile)');
    }
    respondWithFile(path, headers, options) {
      options = Object.assign({}, options);
      headers = Object.assign({}, headers);
      const fs = globalThis.fs || (typeof require === 'function' ? require('fs') : null);
      const fail = (err) => {
        if (typeof options.onError === 'function') {
          options.onError(err);
          return;
        }
        if (this.destroyed || this.closed) return;
        if (!this.headersSent) {
          const code = err && err.code === 'ENOENT' ? 404 : err && (err.code === 'EACCES' || err.code === 'EPERM') ? 403 : 500;
          this.respond({ ':status': code }, { endStream: true });
        } else {
          this.close(C.NGHTTP2_INTERNAL_ERROR);
        }
      };
      fs.readFile(String(path), (err, data) => {
        if (err) return fail(err);
        if (this.destroyed || this.closed) return;
        let buf = Buffer.isBuffer(data) ? data : Buffer.from(data);
        const offset = options.offset > 0 ? options.offset : 0;
        const length = options.length >= 0 ? options.length : buf.length - offset;
        buf = buf.subarray(offset, offset + length);
        let stat = null;
        const proceed = () => {
          if (typeof options.statCheck === 'function' && options.statCheck(stat || {}, headers, { offset, length }) === false) return;
          if (headers['content-length'] === undefined) headers['content-length'] = buf.length;
          if (stat && stat.mtime && headers['last-modified'] === undefined) headers['last-modified'] = stat.mtime.toUTCString();
          if (headers[':status'] === undefined) headers[':status'] = 200;
          this._waitForTrailers = !!options.waitForTrailers;
          if (this._head) {
            this.respond(headers, { endStream: true });
            return;
          }
          this.respond(headers, { waitForTrailers: options.waitForTrailers });
          this.end(buf);
        };
        if (typeof fs.stat === 'function' && typeof options.statCheck === 'function') {
          fs.stat(String(path), (e2, st) => {
            if (e2) return fail(e2);
            stat = st;
            proceed();
          });
        } else {
          proceed();
        }
      });
    }
  }

  // ---- sessions ------------------------------------------------------------
  class Http2Session extends EventEmitter {
    constructor(type, sid) {
      super();
      this.type = type;
      this._sid = sid;
      this._streams = new Set();
      this._nativeClosed = false;
      this._closeEmitted = false;
      this._refd = true;
      this._timeoutMs = 0;
      this._timeoutTimer = null;
      this._pings = new Map();
      this._pingSeq = 0;
      this.closed = false;
      this.destroyed = false;
      this.connecting = true;
      this.encrypted = false;
      this.alpnProtocol = undefined;
      this.pendingSettingsAck = false;
      this.originSet = undefined;
      this.localSettings = defaultSettings();
      this.remoteSettings = defaultSettings();
      this.socket = undefined;
      this._failure = null;
      register(sid, this);
    }
    get state() {
      return {};
    }
    setTimeout(ms, cb) {
      this._timeoutMs = Number(ms) || 0;
      if (typeof cb === 'function') this.once('timeout', cb);
      if (this._timeoutTimer) clearTimeout(this._timeoutTimer);
      this._timeoutTimer = null;
      if (this._timeoutMs > 0) {
        this._timeoutTimer = setTimeout(() => this.emit('timeout'), this._timeoutMs);
        this._timeoutTimer.unref();
      }
      return this;
    }
    ref() {
      this._refd = true;
      ensurePump();
      return this;
    }
    unref() {
      this._refd = false;
      ensurePump();
      return this;
    }
    settings() {
      throw unavailable('`session.settings()` after the handshake');
    }
    goaway() {
      throw unavailable('`session.goaway()` (use session.close())');
    }
    setLocalWindowSize() {
      throw unavailable('`session.setLocalWindowSize()`');
    }
    ping(payload, cb) {
      if (typeof payload === 'function') {
        cb = payload;
        payload = undefined;
      }
      if (typeof cb !== 'function') throw mkErr('ERR_INVALID_ARG_TYPE', 'The "callback" argument must be of type function.');
      if (payload !== undefined) {
        if (!(payload instanceof Uint8Array) || payload.length !== 8) {
          throw mkErr('ERR_HTTP2_PING_LENGTH', 'HTTP2 ping payload must be 8 bytes');
        }
        throw unavailable('a custom PING payload');
      }
      if (this.destroyed) throw mkErr('ERR_HTTP2_INVALID_SESSION', 'The session has been destroyed');
      const seq = ++this._pingSeq;
      this._pings.set(seq, { cb, start: Date.now() });
      if (!N.h2Ping(this._sid, seq)) {
        this._pings.delete(seq);
        process.nextTick(() => cb(mkErr('ERR_HTTP2_PING_CANCEL', 'HTTP2 ping cancelled')));
        return false;
      }
      return true;
    }
    close(cb) {
      if (typeof cb === 'function') this.once('close', cb);
      if (this.closed) return;
      this.closed = true;
      if (!this.destroyed) N.h2SessionClose(this._sid);
    }
    destroy(err, code) {
      if (this.destroyed) return;
      this.destroyed = true;
      this.closed = true;
      if (typeof err === 'number') {
        code = err;
        err = undefined;
      }
      if (code !== undefined && code !== 0 && !err) {
        err = mkErr('ERR_HTTP2_SESSION_ERROR', `Session closed with error code ${ERROR_NAMES[code] || code}`);
      }
      this._destroyErr = err;
      N.h2SessionDestroy(this._sid);
      for (const s of this._streams) s.destroy();
      if (err) process.nextTick(() => this.emit('error', err));
    }
    _streamClosed(stream) {
      this._streams.delete(stream);
      this._maybeClose();
    }
    _maybeClose() {
      if (this._nativeClosed && this._streams.size === 0 && !this._closeEmitted) {
        this._closeEmitted = true;
        this.destroyed = true;
        this.closed = true;
        unregister(this._sid);
        if (this._timeoutTimer) clearTimeout(this._timeoutTimer);
        for (const [, p] of this._pings) process.nextTick(() => p.cb(mkErr('ERR_HTTP2_PING_CANCEL', 'HTTP2 ping cancelled')));
        this._pings.clear();
        if (this.socket) this.socket.destroyed = true;
        process.nextTick(() => {
          this.emit('close');
          if (this._owner) this._owner._sessionClosed(this);
        });
      }
    }
    _commonEvent(ev) {
      switch (ev.k) {
        case 'h2sessionerror': {
          const o = JSON.parse(ev.s);
          const e = sessionError(ev, this._errCtx);
          if (o.goaway && o.reason === 0) break;
          if (o.goaway) {
            const code = o.reason || 0;
            this.emit('goaway', code, 0, Buffer.alloc(0));
          }
          if (!this._failure && !this._destroyErr) {
            this._failure = e;
            this.destroyed = true;
            this.closed = true;
            this.connecting = false;
            this.emit('error', e);
          }
          break;
        }
        case 'h2sessionclose':
          this._nativeClosed = true;
          this.connecting = false;
          this.destroyed = true;
          this.closed = true;
          for (const s of this._streams) {
            s._pendingFinalize = true;
          }
          if (this._streams.size > 0) {
            const t = setTimeout(() => {
              for (const s of Array.from(this._streams)) s._finalize(s._rstCodeSent !== undefined ? s._rstCodeSent : C.NGHTTP2_CANCEL);
            }, 1000);
            t.unref();
          }
          this._maybeClose();
          break;
        case 'h2pong': {
          const p = this._pings.get(ev.n);
          if (p) {
            this._pings.delete(ev.n);
            const dur = Date.now() - p.start;
            if (ev.s) p.cb(mkErr('ERR_HTTP2_PING_CANCEL', `HTTP2 ping failed: ${ev.s}`));
            else p.cb(null, dur, Buffer.alloc(8));
          }
          break;
        }
        default:
          break;
      }
    }
    _applyInfo(ev) {
      const info = JSON.parse(ev.s);
      this._info = info;
      this.encrypted = !!info.protocol;
      this.alpnProtocol = info.protocol ? info.alpn || undefined : 'h2c';
      this.socket = proxySocket(info, ev.b, this);
    }
  }

  class ServerHttp2Session extends Http2Session {
    constructor(server, sid, ev) {
      super('server', sid);
      this._owner = server;
      this.server = server;
      this.connecting = false;
      this.localSettings = Object.assign(defaultSettings(), server._settings);
      this._applyInfo(ev);
    }
    _onEvent(ev) {
      if (ev.k === 'h2stream') {
        const info = JSON.parse(ev.s);
        const { headers, raw } = pairsToHeaders(info.h);
        const stream = new ServerHttp2Stream(this, ev.id2, ev.n, headers);
        this._streams.add(stream);
        const flags = info.end ? C.NGHTTP2_FLAG_END_STREAM : C.NGHTTP2_FLAG_NONE;
        stream._touch();
        this.emit('stream', stream, headers, flags, raw);
        return;
      }
      this._commonEvent(ev);
    }
  }

  class ClientHttp2Session extends Http2Session {
    constructor(sid, ctx) {
      super('client', sid);
      this._errCtx = ctx.err;
      this._authority = ctx.authority;
      this._scheme = ctx.scheme;
      this._host = ctx.host;
      this.localSettings = Object.assign(defaultSettings(), ctx.settings, { enablePush: false });
    }
    request(headers, options) {
      if (this.destroyed || (this.closed && this._nativeClosed)) {
        throw mkErr('ERR_HTTP2_INVALID_SESSION', 'The session has been destroyed');
      }
      if (this.closed) throw mkErr('ERR_HTTP2_GOAWAY_SESSION', 'New streams cannot be created after receiving a GOAWAY');
      options = Object.assign({}, options);
      const h = Object.assign({}, headers);
      if (h[':method'] === undefined) h[':method'] = 'GET';
      if (h[':path'] === undefined) h[':path'] = '/';
      if (h[':scheme'] === undefined) h[':scheme'] = this._scheme;
      if (h[':authority'] === undefined && h.host === undefined) h[':authority'] = this._authority;
      const method = String(h[':method']).toUpperCase();
      h[':method'] = method;
      if (h.host !== undefined && h[':authority'] === undefined) {
        h[':authority'] = h.host;
      }
      delete h.host;
      let endStream = options.endStream;
      if (endStream === undefined) endStream = NO_PAYLOAD.has(method);
      const pairs = headersToPairs(h, 'request');
      let sid;
      sid = N.h2Request(this._sid, JSON.stringify(pairs), !!endStream);
      const stream = new ClientHttp2Stream(this, sid);
      stream.sentHeaders = h;
      stream._waitForTrailers = !!options.waitForTrailers && !endStream;
      stream._head = method === 'HEAD';
      this._streams.add(stream);
      if (endStream) {
        stream._markEnded();
        stream._checkFinish();
      }
      if (options.signal) {
        const sig = options.signal;
        const onAbort = () => {
          const e = mkErr('ABORT_ERR', 'The operation was aborted');
          e.name = 'AbortError';
          stream.destroy(e);
        };
        if (sig.aborted) process.nextTick(onAbort);
        else sig.addEventListener('abort', onAbort, { once: true });
      }
      return stream;
    }
    _onEvent(ev) {
      if (ev.k === 'h2connect') {
        this._applyInfo(ev);
        this.connecting = false;
        this.emit('connect', this, this.socket);
        return;
      }
      this._commonEvent(ev);
    }
  }

  // ---- connect -------------------------------------------------------------
  function connect(authority, options, listener) {
    if (typeof options === 'function') {
      listener = options;
      options = undefined;
    }
    options = Object.assign({}, options);
    let u;
    if (typeof authority === 'string') {
      try {
        u = new URL(authority);
      } catch (_) {
        throw mkErr('ERR_INVALID_URL', 'Invalid URL');
      }
    } else if (authority instanceof URL) {
      u = authority;
    } else {
      throw mkErr('ERR_INVALID_ARG_TYPE', 'The "authority" argument must be of type string or an instance of URL.');
    }
    if (options.createConnection || options.socket) throw unavailable('http2.connect with a custom socket / createConnection');
    const protocol = options.protocol || u.protocol;
    if (protocol !== 'http:' && protocol !== 'https:') {
      throw mkErr('ERR_HTTP2_UNSUPPORTED_PROTOCOL', `protocol "${protocol}" is unsupported.`);
    }
    const secure = protocol === 'https:';
    const host = u.hostname.startsWith('[') ? u.hostname.slice(1, -1) : u.hostname;
    const port = u.port ? Number(u.port) : secure ? 443 : 80;
    const settings = validateSettings(options.settings);
    const tlsOpts = secure ? I.tlsPayload(options, false) : { host: '', port: 0 };
    tlsOpts.host = host;
    tlsOpts.port = port;
    if (secure) {
      const sni = options.servername !== undefined ? String(options.servername) : I.isIP(host) ? undefined : host;
      if (sni) tlsOpts.servername = sni;
      if (!tlsOpts.alpn || tlsOpts.alpn.length === 0) tlsOpts.alpn = ['h2'];
    }
    const sid = N.h2Connect(JSON.stringify({ tls: tlsOpts, secure, settings: nativeSettings(settings) }));
    const session = new ClientHttp2Session(sid, {
      err: { host, port },
      authority: u.host,
      scheme: secure ? 'https' : 'http',
      host,
      settings,
    });
    if (typeof listener === 'function') session.once('connect', listener);
    return session;
  }

  // ---- compat API ----------------------------------------------------------
  class Http2ServerRequest extends ReadableBase {
    constructor(stream, headers, raw) {
      super();
      this.stream = stream;
      this.headers = headers;
      this.rawHeaders = raw;
      this.trailers = Object.create(null);
      this.rawTrailers = [];
      this.aborted = false;
      this.complete = false;
      this.httpVersion = '2.0';
      this.httpVersionMajor = 2;
      this.httpVersionMinor = 0;
      this.socket = stream.session.socket;
      this.connection = this.socket;
      stream.on('data', (c) => this._pushData(c));
      stream.on('end', () => {
        this.complete = true;
        this._pushEnd();
      });
      stream.on('trailers', (h, _f, r) => {
        this.trailers = h;
        this.rawTrailers = r;
      });
      stream.on('aborted', () => {
        this.aborted = true;
        this.emit('aborted');
      });
      stream.on('close', () => this.emit('close'));
      stream.on('error', (e) => {
        if (this.listenerCount('error') > 0) this.emit('error', e);
      });
    }
    get method() {
      return this.headers[':method'];
    }
    get url() {
      return this.headers[':path'];
    }
    get authority() {
      return this.headers[':authority'];
    }
    get scheme() {
      return this.headers[':scheme'];
    }
    setTimeout(ms, cb) {
      this.stream.setTimeout(ms, cb);
      return this;
    }
    destroy(err) {
      this.stream.destroy(err);
      return this;
    }
  }

  class Http2ServerResponse extends EventEmitter {
    constructor(stream, options) {
      super();
      this.stream = stream;
      this.req = null;
      this.statusCode = 200;
      this.statusMessage = '';
      this._h = new Map();
      this._trailers = null;
      this._sent = false;
      this._ended = false;
      this.finished = false;
      this.writableEnded = false;
      this.socket = stream.session.socket;
      this.connection = this.socket;
      stream.on('finish', () => {
        this.finished = true;
        this.emit('finish');
      });
      stream.on('close', () => this.emit('close'));
      stream.on('drain', () => this.emit('drain'));
      stream.on('error', (e) => {
        if (this.listenerCount('error') > 0) this.emit('error', e);
      });
      stream.on('wantTrailers', () => {
        stream.sendTrailers(this._trailers || {});
      });
      void options;
    }
    get headersSent() {
      return this._sent || this.stream.headersSent;
    }
    get writable() {
      return !this._ended;
    }
    setHeader(name, value) {
      if (this.headersSent) throw mkErr('ERR_HTTP2_HEADERS_SENT', 'Response has already been initiated.');
      const n = String(name).toLowerCase();
      if (!TOKEN.test(n)) throw mkErr('ERR_INVALID_HTTP_TOKEN', `Header name must be a valid HTTP token ["${name}"]`);
      if (value === undefined || value === null) throw mkErr('ERR_HTTP2_INVALID_HEADER_VALUE', `Invalid value "${String(value)}" for header "${n}"`);
      if (CONNECTION_HEADERS.has(n)) return this;
      this._h.set(n, value);
      return this;
    }
    appendHeader(name, value) {
      const n = String(name).toLowerCase();
      const cur = this._h.get(n);
      if (cur === undefined) return this.setHeader(name, value);
      const list = Array.isArray(cur) ? cur.slice() : [cur];
      this._h.set(n, list.concat(value));
      return this;
    }
    getHeader(name) {
      return this._h.get(String(name).toLowerCase());
    }
    getHeaders() {
      const o = Object.create(null);
      for (const [k, v] of this._h) o[k] = v;
      return o;
    }
    getHeaderNames() {
      return Array.from(this._h.keys());
    }
    hasHeader(name) {
      return this._h.has(String(name).toLowerCase());
    }
    removeHeader(name) {
      if (this.headersSent) throw mkErr('ERR_HTTP2_HEADERS_SENT', 'Response has already been initiated.');
      this._h.delete(String(name).toLowerCase());
    }
    addTrailers(headers) {
      this._trailers = Object.assign(this._trailers || {}, headers);
    }
    writeContinue() {
      throw unavailable('http2 `response.writeContinue()`');
    }
    writeEarlyHints() {
      throw unavailable('http2 `response.writeEarlyHints()`');
    }
    createPushResponse() {
      throw unavailable('http2 server push (`response.createPushResponse`)');
    }
    setTimeout(ms, cb) {
      this.stream.setTimeout(ms, cb);
      return this;
    }
    writeHead(status, msg, headers) {
      if (typeof msg !== 'string') {
        headers = msg;
        msg = undefined;
      }
      if (this.headersSent) throw mkErr('ERR_HTTP2_HEADERS_SENT', 'Response has already been initiated.');
      this.statusCode = status;
      if (headers) {
        if (Array.isArray(headers)) {
          for (let i = 0; i < headers.length; i += 2) this.setHeader(headers[i], headers[i + 1]);
        } else {
          for (const k of Object.keys(headers)) this.setHeader(k, headers[k]);
        }
      }
      return this;
    }
    flushHeaders() {
      this._sendHead(false);
    }
    _sendHead(endStream) {
      if (this._sent || this.stream.destroyed || this.stream.closed) return;
      this._sent = true;
      const h = { ':status': this.statusCode };
      for (const [k, v] of this._h) h[k] = v;
      this.stream.respond(h, { endStream, waitForTrailers: !endStream && !!this._trailers });
    }
    write(chunk, enc, cb) {
      if (typeof enc === 'function') {
        cb = enc;
        enc = undefined;
      }
      if (this._ended) {
        const e = mkErr('ERR_STREAM_WRITE_AFTER_END', 'write after end');
        process.nextTick(() => {
          if (typeof cb === 'function') cb(e);
          else this.emit('error', e);
        });
        return false;
      }
      this._sendHead(false);
      return this.stream.write(chunk, enc, cb);
    }
    end(chunk, enc, cb) {
      if (typeof chunk === 'function') {
        cb = chunk;
        chunk = undefined;
      } else if (typeof enc === 'function') {
        cb = enc;
        enc = undefined;
      }
      if (this._ended) {
        if (typeof cb === 'function') process.nextTick(cb);
        return this;
      }
      this._ended = true;
      this.writableEnded = true;
      const hasBody = chunk !== undefined && chunk !== null && toBuffer(chunk, enc).length > 0;
      if (typeof cb === 'function') this.once('finish', cb);
      if (!this._sent) {
        if (!hasBody && !this._trailers) {
          this._sendHead(true);
          return this;
        }
        if (hasBody && !this._h.has('content-length') && !this._trailers) this._h.set('content-length', String(toBuffer(chunk, enc).length));
        this._sendHead(false);
      }
      this.stream.end(hasBody ? chunk : undefined, enc);
      return this;
    }
    destroy(err) {
      this.stream.destroy(err);
    }
  }

  function onServerStream(server, stream, headers, flags, raw) {
    const req = new Http2ServerRequest(stream, headers, raw);
    const res = new Http2ServerResponse(stream, server._opts);
    res.req = req;
    if (flags & C.NGHTTP2_FLAG_END_STREAM) {
      req.complete = true;
    }
    if (headers.expect !== undefined && /100-continue/i.test(headers.expect)) {
      if (server.listenerCount('checkContinue') > 0) {
        server.emit('checkContinue', req, res);
        return;
      }
    }
    if (server.listenerCount('request') > 0) server.emit('request', req, res);
    else stream.close(C.NGHTTP2_REFUSED_STREAM);
  }

  // ---- servers -------------------------------------------------------------
  class Http2Server extends EventEmitter {
    constructor(secure, options, handler) {
      super();
      if (typeof options === 'function') {
        handler = options;
        options = {};
      }
      options = Object.assign({}, options);
      if (options.allowHTTP1) throw unavailable('`allowHTTP1` (HTTP/1.1 fallback on the http2 server)');
      if (typeof options.Http1IncomingMessage === 'function' || typeof options.Http2ServerRequest === 'function' || typeof options.Http2ServerResponse === 'function') {
        throw unavailable('custom Http2ServerRequest/Http2ServerResponse classes');
      }
      this._secure = secure;
      this._opts = options;
      this._settings = validateSettings(options.settings);
      this._sessions = new Set();
      this._id = 0;
      this._nativeClosed = true;
      this._closeEmitted = true;
      this._refd = true;
      this.listening = false;
      this._addr = null;
      this._timeout = 0;
      if (secure) {
        I.tlsPayload(options, true);
        if (!options.cert && !options.pfx && !(options.secureContext && options.secureContext.context)) {
          throw mkErr('ERR_MISSING_ARGS', 'createSecureServer requires `key` and `cert` (or `pfx`)');
        }
      }
      this.on('newListener', (ev) => {
        if (ev === 'request' && !this._compat) {
          this._compat = true;
          this.on('stream', (stream, headers, flags, raw) => onServerStream(this, stream, headers, flags, raw));
        }
      });
      if (typeof handler === 'function') this.on('request', handler);
    }
    get timeout() {
      return this._timeout;
    }
    setTimeout(ms, cb) {
      this._timeout = Number(ms) || 0;
      if (typeof cb === 'function') this.on('timeout', cb);
      return this;
    }
    updateSettings(settings) {
      this._settings = validateSettings(settings);
      return this;
    }
    addContext(hostname, context) {
      if (!this._ctxs) this._ctxs = [];
      const o = I.mergeSecureContext(context && context.context ? context.context : context || {});
      const ctx = { servername: String(hostname), cert: I.pemList(o.cert), key: I.pemList(o.key) };
      if (o.passphrase !== undefined) ctx.passphrase = String(o.passphrase);
      if (this.listening) N.tlsAddContext(this._id, JSON.stringify(ctx));
      else this._ctxs.push(ctx);
      return this;
    }
    listen() {
      const { o, cb } = I.normalizeListenArgs(arguments);
      if (typeof cb === 'function') this.once('listening', cb);
      if (this.listening) {
        process.nextTick(() => this.emit('error', mkErr('ERR_SERVER_ALREADY_LISTEN', 'Listen method has been called more than once without closing.')));
        return this;
      }
      let info;
      try {
        const tls = this._secure ? I.tlsPayload(this._opts, true) : {};
        if (this._secure) {
          if (!tls.alpn || tls.alpn.length === 0) tls.alpn = ['h2'];
          tls.contexts = this._ctxs || [];
        }
        const payload = {
          listen: {
            host: o.host === undefined ? '' : String(o.host),
            port: o.port === undefined ? 0 : Number(o.port),
            tls,
          },
          secure: this._secure,
          settings: nativeSettings(this._settings),
        };
        info = JSON.parse(N.h2Listen(JSON.stringify(payload)));
      } catch (e) {
        const err = e.code ? e : nativeErr(String(e.message));
        if (err.code === 'EADDRINUSE' || err.code === 'EADDRNOTAVAIL' || err.code === 'EACCES') {
          err.syscall = 'listen';
          err.address = o.host === undefined ? '::' : String(o.host);
          err.port = Number(o.port);
          err.message = `listen ${err.code} ${err.address}:${err.port}`;
        }
        process.nextTick(() => this.emit('error', err));
        return this;
      }
      this._id = info.id;
      this._addr = { port: info.port, family: info.family, address: info.address };
      this.listening = true;
      this._nativeClosed = false;
      this._closeEmitted = false;
      register(info.id, this);
      process.nextTick(() => this.emit('listening'));
      return this;
    }
    address() {
      return this.listening ? Object.assign({}, this._addr) : null;
    }
    ref() {
      this._refd = true;
      ensurePump();
      return this;
    }
    unref() {
      this._refd = false;
      ensurePump();
      return this;
    }
    close(cb) {
      if (typeof cb === 'function') {
        if (!this.listening && this._closeEmitted) {
          process.nextTick(() => cb(mkErr('ERR_SERVER_NOT_RUNNING', 'Server is not running.')));
          return this;
        }
        this.once('close', cb);
      }
      if (this.listening) {
        this.listening = false;
        N.serverClose(this._id);
      }
      return this;
    }
    _sessionClosed(session) {
      this._sessions.delete(session);
      this._maybeClosed();
    }
    _maybeClosed() {
      if (this._nativeClosed && this._sessions.size === 0 && !this._closeEmitted) {
        this._closeEmitted = true;
        process.nextTick(() => this.emit('close'));
      }
    }
    _onEvent(ev) {
      switch (ev.k) {
        case 'h2session': {
          const session = new ServerHttp2Session(this, ev.id2, ev);
          this._sessions.add(session);
          this.emit('session', session);
          if (this._secure) this.emit('secureConnection', session.socket);
          session.on('stream', (stream, headers, flags, raw) => this.emit('stream', stream, headers, flags, raw));
          session.on('error', (e) => {
            if (this.listenerCount('sessionError') > 0) this.emit('sessionError', e, session);
          });
          if (this._timeout) session.setTimeout(this._timeout, () => this.emit('timeout', session));
          break;
        }
        case 'tlserror':
          this.emit('tlsClientError', nativeErr(ev.s), { destroyed: true });
          break;
        case 'servererror':
          this.listening = false;
          this.emit('error', nativeErr(ev.s));
          break;
        case 'serverclosed':
          this.listening = false;
          this._nativeClosed = true;
          unregister(this._id);
          this._maybeClosed();
          break;
        default:
          break;
      }
    }
  }

  // ---- constants & exports -------------------------------------------------
  const constants = Object.assign({}, C);
  const http2Api = {
    connect,
    createServer: (options, handler) => new Http2Server(false, options, handler),
    createSecureServer: (options, handler) => new Http2Server(true, options, handler),
    getDefaultSettings: defaultSettings,
    getPackedSettings,
    getUnpackedSettings,
    performServerHandshake() {
      throw unavailable('http2.performServerHandshake');
    },
    constants,
    sensitiveHeaders: kSensitive,
    Http2ServerRequest,
    Http2ServerResponse,
    Http2Session,
    ServerHttp2Session,
    ClientHttp2Session,
    Http2Stream,
    ServerHttp2Stream,
    ClientHttp2Stream,
    Http2Server,
  };
  globalThis.http2 = http2Api;
})();
