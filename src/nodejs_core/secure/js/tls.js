// Node `tls` over the native rustls engine (`__amberSecure`).
// Also hosts the shared internals used by the https client and http2 bootstraps.
(function () {
  'use strict';
  const N = globalThis.__amberSecure;
  if (!N || N.internal) return;
  const EventEmitter = globalThis.EventEmitter;
  const INTERNAL = Symbol('amber.tls.internal');

  // ---- errors --------------------------------------------------------------
  function mkErr(code, message, extra) {
    const e = new Error(message);
    e.code = code;
    if (extra) Object.assign(e, extra);
    return e;
  }
  function parseNative(s) {
    try {
      return JSON.parse(s);
    } catch (_) {
      return { code: 'ERR_TLS', message: String(s) };
    }
  }
  function nativeErr(s, ctx) {
    const o = typeof s === 'string' ? parseNative(s) : s;
    const e = new Error(o.message);
    e.code = o.code;
    if (ctx && ctx.host !== undefined) {
      const c = o.code;
      if (c === 'ECONNREFUSED' || c === 'ETIMEDOUT') {
        e.message = `connect ${c} ${ctx.host}:${ctx.port}`;
        e.syscall = 'connect';
        e.address = ctx.host;
        e.port = ctx.port;
      } else if (c === 'ENOTFOUND') {
        e.message = `getaddrinfo ENOTFOUND ${ctx.host}`;
        e.syscall = 'getaddrinfo';
        e.hostname = ctx.host;
      } else if (c === 'ERR_TLS_CERT_ALTNAME_INVALID') {
        e.reason = o.message;
        e.host = ctx.host;
      }
    }
    return e;
  }
  function unavailable(what) {
    return mkErr('ERR_FEATURE_UNAVAILABLE_ON_PLATFORM', `${what} is not supported by Amber's tls implementation`);
  }

  // ---- native event pump ---------------------------------------------------
  const handles = new Map();
  let timer = null;
  let idleTicks = 0;

  function anyRef() {
    for (const h of handles.values()) if (h._refd !== false) return true;
    return false;
  }
  function schedule(delay) {
    timer = setTimeout(tick, delay);
    if (anyRef()) timer.ref();
    else timer.unref();
  }
  function ensurePump() {
    if (timer === null) schedule(0);
    else if (anyRef()) timer.ref();
    else timer.unref();
  }
  function register(id, h) {
    handles.set(id, h);
    ensurePump();
  }
  function unregister(id) {
    handles.delete(id);
  }
  function tick() {
    timer = null;
    const evs = N.poll(512);
    let first;
    for (let i = 0; i < evs.length; i++) {
      const ev = evs[i];
      const h = handles.get(ev.id);
      if (!h) continue;
      try {
        h._onEvent(ev);
      } catch (e) {
        if (first === undefined) first = e;
      }
    }
    idleTicks = evs.length ? 0 : Math.min(idleTicks + 1, 8);
    if (handles.size > 0 || N.hasPending()) {
      schedule(evs.length >= 512 ? 0 : idleTicks < 3 ? 1 : idleTicks < 8 ? 2 : 4);
    }
    if (first !== undefined) throw first;
  }

  // ---- readable / duplex building blocks ----------------------------------
  class ReadableBase extends EventEmitter {
    constructor() {
      super();
      this._rq = [];
      this._flowing = null;
      this._rEnded = false;
      this._rEndEmitted = false;
      this._enc = null;
      this._decoder = null;
      this._flushing = false;
      this._pipes = [];
      this.readable = true;
      this.readableEnded = false;
      this.on('newListener', (ev) => {
        if (ev === 'data' && this._flowing !== false) this.resume();
        else if (ev === 'readable') process.nextTick(() => this._flush());
      });
    }
    get readableFlowing() {
      return this._flowing;
    }
    isPaused() {
      return this._flowing === false;
    }
    setEncoding(enc) {
      this._enc = enc || 'utf8';
      const e = String(this._enc).toLowerCase();
      this._decoder = e === 'utf8' || e === 'utf-8' ? new TextDecoder('utf-8') : null;
      return this;
    }
    resume() {
      this._flowing = true;
      process.nextTick(() => this._flush());
      return this;
    }
    pause() {
      this._flowing = false;
      return this;
    }
    _convert(buf) {
      if (!this._enc) return buf;
      if (this._decoder) return this._decoder.decode(buf, { stream: true });
      return buf.toString(this._enc);
    }
    async toArray() {
      const chunks = [];
      return new Promise((resolve, reject) => {
        const onData = (c) => chunks.push(c);
        const onEnd = () => {
          cleanup();
          resolve(chunks);
        };
        const onError = (e) => {
          cleanup();
          reject(e);
        };
        const cleanup = () => {
          this.off('data', onData);
          this.off('end', onEnd);
          this.off('error', onError);
        };
        this.on('data', onData);
        this.on('end', onEnd);
        this.on('error', onError);
        this.resume();
      });
    }
    read(n) {
      if (this._rq.length === 0) {
        if (this._rEnded) this._flush();
        return null;
      }
      let buf = this._rq.length === 1 ? this._rq[0] : Buffer.concat(this._rq);
      if (n !== undefined && n !== null && n < buf.length) {
        this._rq = [buf.subarray(n)];
        buf = buf.subarray(0, n);
      } else {
        this._rq = [];
      }
      if (this._rq.length === 0 && this._rEnded) process.nextTick(() => this._flush());
      return this._convert(buf);
    }
    _pushData(buf) {
      if (this._rEnded) return;
      this._rq.push(buf);
      this._flush();
    }
    _pushEnd() {
      if (this._rEnded) return;
      this._rEnded = true;
      this._flush();
    }
    _flush() {
      if (this._flushing) return;
      this._flushing = true;
      try {
        if (this._flowing === true) {
          while (this._flowing === true && this._rq.length > 0) {
            const b = this._rq.shift();
            this.emit('data', this._convert(b));
          }
        } else if (this._rq.length > 0 && this.listenerCount('readable') > 0) {
          this.emit('readable');
        }
        if (this._rEnded && this._rq.length === 0 && !this._rEndEmitted) {
          if (this._flowing === true || this._flowing === null || this.listenerCount('readable') > 0) {
            if (this._decoder) {
              const tail = this._decoder.decode();
              if (tail) this.emit('data', tail);
            }
            if (this.listenerCount('readable') > 0 && this._flowing !== true) this.emit('readable');
            this._rEndEmitted = true;
            this.readable = false;
            this.readableEnded = true;
            this.emit('end');
            if (typeof this._afterReadableEnd === 'function') this._afterReadableEnd();
          }
        }
      } finally {
        this._flushing = false;
      }
    }
    pipe(dest, opts) {
      const end = !opts || opts.end !== false;
      const onData = (c) => {
        if (dest.write(c) === false && typeof dest.once === 'function') {
          this.pause();
          dest.once('drain', () => this.resume());
        }
      };
      const onEnd = () => {
        if (end) dest.end();
      };
      this.on('data', onData);
      this.once('end', onEnd);
      this._pipes.push({ dest, onData, onEnd });
      if (typeof dest.emit === 'function') dest.emit('pipe', this);
      // Start flowing mode so buffered TLS body bytes reach `dest` (got pipes here).
      this.resume();
      return dest;
    }
    unpipe(dest) {
      this._pipes = this._pipes.filter((p) => {
        if (dest && p.dest !== dest) return true;
        this.removeListener('data', p.onData);
        this.removeListener('end', p.onEnd);
        return false;
      });
      return this;
    }
    [Symbol.asyncIterator]() {
      const self = this;
      return (async function* () {
        const q = [];
        let done = false;
        let err = null;
        let wake = null;
        const poke = () => {
          if (wake) {
            const w = wake;
            wake = null;
            w();
          }
        };
        const onData = (c) => {
          q.push(c);
          poke();
        };
        const onEnd = () => {
          done = true;
          poke();
        };
        const onErr = (e) => {
          err = e;
          poke();
        };
        const onClose = () => {
          done = true;
          poke();
        };
        self.on('data', onData);
        self.once('end', onEnd);
        self.once('error', onErr);
        self.once('close', onClose);
        try {
          for (;;) {
            if (q.length) {
              yield q.shift();
              continue;
            }
            if (err) throw err;
            if (done) return;
            await new Promise((r) => {
              wake = r;
            });
          }
        } finally {
          self.removeListener('data', onData);
          self.removeListener('end', onEnd);
          self.removeListener('error', onErr);
          self.removeListener('close', onClose);
        }
      })();
    }
  }

  function toBuffer(chunk, enc) {
    if (Buffer.isBuffer(chunk)) return chunk;
    if (typeof chunk === 'string') return Buffer.from(chunk, enc && enc !== 'buffer' ? enc : 'utf8');
    if (chunk instanceof Uint8Array) return Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength);
    if (chunk instanceof ArrayBuffer) return Buffer.from(chunk);
    throw mkErr(
      'ERR_INVALID_ARG_TYPE',
      'The "chunk" argument must be of type string or an instance of Buffer, TypedArray, or DataView.'
    );
  }

  const HWM = 16 * 1024;

  // Writable half driven by acknowledgements from native code (one ack per queued command).
  class DuplexBase extends ReadableBase {
    constructor() {
      super();
      this._wq = [];
      this._pending = 0;
      this._needDrain = false;
      this._needEndAck = false;
      this._endAcked = false;
      this._ending = false;
      this._finished = false;
      this.writable = true;
      this.writableEnded = false;
      this.writableFinished = false;
      this.destroyed = false;
    }
    get writableLength() {
      return this._pending;
    }
    get writableHighWaterMark() {
      return HWM;
    }
    write(chunk, enc, cb) {
      if (typeof enc === 'function') {
        cb = enc;
        enc = undefined;
      }
      if (this._ending) {
        const e = mkErr('ERR_STREAM_WRITE_AFTER_END', 'write after end');
        process.nextTick(() => {
          if (typeof cb === 'function') cb(e);
          this.emit('error', e);
        });
        return false;
      }
      if (this.destroyed) {
        const e = mkErr('ERR_STREAM_DESTROYED', 'Cannot call write after a stream was destroyed');
        process.nextTick(() => typeof cb === 'function' && cb(e));
        return false;
      }
      const buf = toBuffer(chunk, enc);
      this._wq.push({ len: buf.length, cb });
      this._pending += buf.length;
      this._nativeWrite(buf);
      this._touch && this._touch();
      if (this._pending >= HWM) {
        this._needDrain = true;
        return false;
      }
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
      if (chunk !== undefined && chunk !== null) this.write(chunk, enc);
      if (typeof cb === 'function') this.once('finish', cb);
      if (this._ending) return this;
      this._ending = true;
      this.writable = false;
      this.writableEnded = true;
      this._nativeEnd();
      this._checkFinish();
      return this;
    }
    _ack() {
      const w = this._wq.shift();
      if (!w) return;
      this._pending -= w.len;
      if (typeof w.cb === 'function') w.cb();
      if (this._needDrain && this._pending < HWM) {
        this._needDrain = false;
        this.emit('drain');
      }
      this._checkFinish();
    }
    _checkFinish() {
      if (this._ending && !this._finished && this._wq.length === 0 && (!this._needEndAck || this._endAcked)) {
        this._finished = true;
        this.writableFinished = true;
        process.nextTick(() => this.emit('finish'));
      }
    }
    _failWrites(err) {
      const q = this._wq;
      this._wq = [];
      this._pending = 0;
      for (const w of q) if (typeof w.cb === 'function') w.cb(err);
    }
  }

  // ---- option plumbing -----------------------------------------------------
  function pemList(v, out) {
    out = out || [];
    if (v === undefined || v === null) return out;
    if (Array.isArray(v)) {
      for (const x of v) pemList(x, out);
    } else if (typeof v === 'string') {
      out.push(v);
    } else if (v instanceof Uint8Array) {
      out.push(Buffer.from(v.buffer, v.byteOffset, v.byteLength).toString('utf8'));
    } else if (typeof v === 'object' && v.pem !== undefined) {
      pemList(v.pem, out);
    } else {
      throw mkErr('ERR_INVALID_ARG_TYPE', 'TLS key/cert/ca options must be strings, Buffers, or arrays of them');
    }
    return out;
  }
  function pfxList(v) {
    const out = [];
    const add = (x) => {
      if (x === undefined || x === null) return;
      if (Array.isArray(x)) return x.forEach(add);
      if (typeof x === 'object' && !(x instanceof Uint8Array) && x.buf !== undefined) return add(x.buf);
      if (typeof x === 'string') return out.push(Buffer.from(x, 'latin1').toString('base64'));
      if (x instanceof Uint8Array) out.push(Buffer.from(x.buffer, x.byteOffset, x.byteLength).toString('base64'));
    };
    add(v);
    return out;
  }
  function alpnList(v) {
    if (v === undefined || v === null) return [];
    if (Array.isArray(v)) return v.map(String);
    if (v instanceof Uint8Array) {
      const out = [];
      let i = 0;
      while (i < v.length) {
        const len = v[i++];
        out.push(Buffer.from(v.subarray(i, i + len)).toString('latin1'));
        i += len;
      }
      return out;
    }
    throw mkErr('ERR_INVALID_ARG_TYPE', 'ALPNProtocols must be an array of strings or a Buffer');
  }
  function passphraseOf(opts) {
    if (opts.passphrase !== undefined) return String(opts.passphrase);
    const keys = Array.isArray(opts.key) ? opts.key : [opts.key];
    for (const k of keys) if (k && typeof k === 'object' && !(k instanceof Uint8Array) && k.passphrase !== undefined) return String(k.passphrase);
    return undefined;
  }
  function mergeSecureContext(opts) {
    if (opts && opts.secureContext && opts.secureContext.context) {
      return Object.assign({}, opts.secureContext.context, opts);
    }
    return opts || {};
  }
  function tlsPayload(raw, isServer) {
    const opts = mergeSecureContext(raw);
    if (typeof opts.SNICallback === 'function') throw unavailable('`SNICallback` (use server.addContext)');
    if (typeof opts.ALPNCallback === 'function') throw unavailable('`ALPNCallback` (use ALPNProtocols)');
    if (opts.socket) throw unavailable('the `socket` option (TLS over an existing net.Socket)');
    const envReject = process.env.NODE_TLS_REJECT_UNAUTHORIZED === '0' ? false : true;
    const out = {
      rejectUnauthorized: opts.rejectUnauthorized === undefined ? envReject : !!opts.rejectUnauthorized,
      ca: pemList(opts.ca),
      cert: pemList(opts.cert),
      key: pemList(opts.key),
      pfx: pfxList(opts.pfx),
      alpn: alpnList(opts.ALPNProtocols),
      requestCert: !!opts.requestCert,
    };
    if (!isServer && typeof opts.checkServerIdentity === 'function' && opts.checkServerIdentity !== checkServerIdentity) {
      out.deferIdentity = true;
    }
    const pass = passphraseOf(opts);
    if (pass !== undefined) out.passphrase = pass;
    if (opts.minVersion) out.minVersion = String(opts.minVersion);
    if (opts.maxVersion) out.maxVersion = String(opts.maxVersion);
    if (opts.handshakeTimeout !== undefined) out.handshakeTimeoutMs = Number(opts.handshakeTimeout);
    return out;
  }
  function isIP(s) {
    return /^\d+\.\d+\.\d+\.\d+$/.test(s) || s.includes(':');
  }

  function opensslCipherName(std, version) {
    if (!std) return std;
    if (version === 'TLSv1.3') return std;
    const m = /^TLS_(.+)_WITH_(.+)$/.exec(std);
    if (!m) return std;
    let rest = m[2].replace(/AES_(128|256)/, 'AES$1').replace(/_/g, '-');
    if (/CHACHA20/.test(rest)) rest = rest.replace(/-SHA256$/, '');
    return `${m[1].replace(/_/g, '-')}-${rest}`;
  }

  function checkServerIdentity(hostname, cert) {
    const sans = String((cert && cert.subjectaltname) || '')
      .split(', ')
      .filter(Boolean);
    const host = String(hostname).toLowerCase();
    const reasons = [];
    const ip = isIP(host);
    let ok = false;
    if (ip) {
      const list = sans.filter((s) => s.startsWith('IP Address:')).map((s) => s.slice(11).toLowerCase());
      ok = list.includes(host);
      if (!ok) reasons.push(`IP: ${host} is not in the cert's list: ${list.join(', ')}`);
    } else {
      const dns = sans.filter((s) => s.startsWith('DNS:')).map((s) => s.slice(4).toLowerCase());
      let names = dns;
      if (dns.length === 0 && cert && cert.subject && cert.subject.CN) names = [String(cert.subject.CN).toLowerCase()];
      for (const n of names) {
        if (n === host) ok = true;
        else if (n.startsWith('*.') && host.includes('.')) {
          const rest = host.slice(host.indexOf('.') + 1);
          if (rest === n.slice(2) && host.indexOf('.') > 0) ok = true;
        }
      }
      if (!ok) {
        reasons.push(
          names.length
            ? `Host: ${host}. is not in the cert's altnames: ${names.map((x) => 'DNS:' + x).join(', ')}`
            : "Cert does not contain a DNS name"
        );
      }
    }
    if (ok) return undefined;
    const e = mkErr('ERR_TLS_CERT_ALTNAME_INVALID', `Hostname/IP does not match certificate's altnames: ${reasons.join('; ')}`);
    e.reason = reasons.join('; ');
    e.host = hostname;
    e.cert = cert;
    return e;
  }

  // ---- TLSSocket -----------------------------------------------------------
  function applyInfo(sock, info, der) {
    sock.alpnProtocol = info.alpn ? info.alpn : false;
    sock._protocol = info.protocol || null;
    sock._cipherStd = info.cipher || '';
    if (info.servername) sock.servername = info.servername;
    sock.authorized = !!info.authorized;
    sock.authorizationError = info.authorizationError || null;
    sock._authMessage = info.authorizationMessage || null;
    sock.remoteAddress = info.remoteAddress;
    sock.remotePort = info.remotePort;
    sock.remoteFamily = info.family;
    sock.localAddress = info.localAddress;
    sock.localPort = info.localPort;
    sock._peerCert = info.peerCert || null;
    sock._peerDer = der || null;
  }

  function certObject(info, der) {
    if (!info) return {};
    const out = Object.assign({}, info);
    if (der) out.raw = Buffer.from(der.buffer, der.byteOffset, der.byteLength);
    return out;
  }

  class TLSSocket extends DuplexBase {
    constructor(token, cfg) {
      if (token !== INTERNAL) throw unavailable('constructing TLSSocket over an existing net.Socket');
      super();
      this._id = 0;
      this._server = cfg.server || null;
      this._isServer = !!cfg.server;
      this.connecting = !!cfg.connecting;
      this.pending = !!cfg.connecting;
      this.encrypted = true;
      this.authorized = false;
      this.authorizationError = null;
      this.alpnProtocol = false;
      this.allowHalfOpen = !!cfg.allowHalfOpen;
      this.bytesRead = 0;
      this.bytesWritten = 0;
      this._refd = true;
      this._hadError = false;
      this._closed = false;
      this._peerCert = null;
      this._timeoutMs = 0;
      this._timeoutTimer = null;
      this._needEndAck = true;
      this._ctx = cfg.ctx || null;
      this._localCertPem = cfg.localCertPem || null;
      this.servername = cfg.servername;
    }
    get readyState() {
      if (this.connecting) return 'opening';
      if (this.destroyed) return 'closed';
      if (this.readable && this.writable) return 'open';
      if (this.readable) return 'readOnly';
      if (this.writable) return 'writeOnly';
      return 'closed';
    }
    _attach(id) {
      this._id = id;
      register(id, this);
    }
    _nativeWrite(buf) {
      this.bytesWritten += buf.length;
      N.tlsWrite(this._id, buf);
    }
    _nativeEnd() {
      N.tlsEnd(this._id);
    }
    _touch() {
      if (this._timeoutMs > 0) {
        if (this._timeoutTimer) clearTimeout(this._timeoutTimer);
        this._timeoutTimer = setTimeout(() => this.emit('timeout'), this._timeoutMs);
        this._timeoutTimer.unref();
      }
    }
    setTimeout(ms, cb) {
      this._timeoutMs = Number(ms) || 0;
      if (typeof cb === 'function') this.once('timeout', cb);
      if (this._timeoutMs === 0 && this._timeoutTimer) {
        clearTimeout(this._timeoutTimer);
        this._timeoutTimer = null;
      } else {
        this._touch();
      }
      return this;
    }
    setNoDelay() {
      return this;
    }
    setKeepAlive() {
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
    address() {
      return { port: this.localPort, address: this.localAddress, family: this.remoteFamily };
    }
    getPeerCertificate() {
      return certObject(this._peerCert, this._peerDer);
    }
    getCertificate() {
      let pem = this._localCertPem;
      if (this._isServer && this._server) pem = this._server._certPemFor(this.servername);
      if (!pem) return null;
      const s = N.certInfo(pem);
      return s ? JSON.parse(s) : null;
    }
    getProtocol() {
      return this._protocol || null;
    }
    getCipher() {
      if (!this._cipherStd) return null;
      return {
        name: opensslCipherName(this._cipherStd, this._protocol),
        standardName: this._cipherStd,
        version: this._protocol,
      };
    }
    isSessionReused() {
      return false;
    }
    getSession() {
      return undefined;
    }
    disableRenegotiation() {}
    _onEvent(ev) {
      switch (ev.k) {
        case 'secure': {
          const info = JSON.parse(ev.s);
          applyInfo(this, info, ev.b);
          if (this._identityFn && this.authorized) {
            let verr;
            try {
              verr = this._identityFn(this._identityHost, this.getPeerCertificate(true));
            } catch (e) {
              verr = e;
            }
            if (verr) {
              this.authorized = false;
              this.authorizationError = verr.code || verr.message;
              this._authMessage = verr.message;
              if (this._rejectUnauthorized) {
                this.connecting = false;
                this.destroy(verr);
                break;
              }
            }
          }
          this.connecting = false;
          this.pending = false;
          this._touch();
          this.emit('connect');
          this.emit('secureConnect');
          break;
        }
        case 'data': {
          this.bytesRead += ev.b.length;
          this._touch();
          this._pushData(Buffer.from(ev.b.buffer, ev.b.byteOffset, ev.b.byteLength));
          break;
        }
        case 'end':
          this._pushEnd();
          if (!this.allowHalfOpen && !this._ending) this.end();
          break;
        case 'written':
          this._ack();
          break;
        case 'endack':
          this._endAcked = true;
          this._checkFinish();
          break;
        case 'error':
          this._hadError = true;
          this._fail(nativeErr(ev.s, this._ctx));
          break;
        case 'close':
          this._finalize();
          break;
        default:
          break;
      }
    }
    _fail(err) {
      if (this._closed) return;
      this.destroyed = true;
      this._failWrites(err);
      if (this._timeoutTimer) clearTimeout(this._timeoutTimer);
      this.emit('error', err);
    }
    _finalize() {
      if (this._closed) return;
      this._closed = true;
      this.destroyed = true;
      this.connecting = false;
      this.readable = false;
      this.writable = false;
      unregister(this._id);
      if (this._timeoutTimer) clearTimeout(this._timeoutTimer);
      this._failWrites(mkErr('ERR_STREAM_DESTROYED', 'Cannot call write after a stream was destroyed'));
      if (!this._rEndEmitted && this._rq.length > 0 && this._flowing === true) this._flush();
      this.emit('close', this._hadError);
      if (this._server) this._server._connClosed(this);
    }
    destroy(err) {
      if (this._closed) return this;
      if (this.destroyed && !this._id) return this;
      const already = this.destroyed;
      this.destroyed = true;
      if (!already && this._id) N.tlsDestroy(this._id);
      if (err) this._hadError = true;
      process.nextTick(() => {
        if (err) {
          this._failWrites(err);
          this.emit('error', err);
        }
        this._finalize();
      });
      return this;
    }
    destroySoon() {
      if (this.writable) this.end();
      if (this._finished) this.destroy();
      else this.once('finish', () => this.destroy());
    }
    resetAndDestroy() {
      return this.destroy();
    }
  }

  // ---- tls.connect ---------------------------------------------------------
  function normalizeConnectArgs(args) {
    args = Array.prototype.slice.call(args);
    let cb;
    if (typeof args[args.length - 1] === 'function') cb = args.pop();
    let options = {};
    if (args[0] !== null && typeof args[0] === 'object') {
      options = Object.assign({}, args[0]);
    } else {
      options.port = args[0];
      if (typeof args[1] === 'string') {
        options.host = args[1];
        if (args[2] && typeof args[2] === 'object') options = Object.assign({}, args[2], options);
      } else if (args[1] && typeof args[1] === 'object') {
        options = Object.assign({}, args[1], options);
      }
    }
    return { options, cb };
  }

  function connect() {
    const { options: raw, cb } = normalizeConnectArgs(arguments);
    const opts = mergeSecureContext(raw);
    if (opts.path) throw unavailable('connecting TLS over a UNIX socket path');
    const host = String(opts.host || opts.hostname || 'localhost');
    const port = Number(opts.port);
    if (!Number.isInteger(port) || port < 0 || port > 65535) {
      throw mkErr('ERR_SOCKET_BAD_PORT', `Port should be >= 0 and < 65536. Received ${String(opts.port)}.`);
    }
    const payload = tlsPayload(opts, false);
    payload.host = host;
    payload.port = port;
    const sni = opts.servername !== undefined ? String(opts.servername) : isIP(host) ? undefined : host;
    if (sni) payload.servername = sni;
    const sock = new TLSSocket(INTERNAL, {
      connecting: true,
      allowHalfOpen: opts.allowHalfOpen,
      servername: sni,
      ctx: { host, port },
      localCertPem: payload.cert[0],
    });
    sock._connectOpts = { host, port };
    if (payload.deferIdentity) {
      sock._identityFn = opts.checkServerIdentity;
      sock._identityHost = sni || host;
      sock._rejectUnauthorized = payload.rejectUnauthorized;
    }
    if (typeof cb === 'function') sock.once('secureConnect', cb);
    if (opts.timeout) sock.setTimeout(opts.timeout);
    let id;
    try {
      id = N.tlsConnect(JSON.stringify(payload));
    } catch (e) {
      sock.connecting = true;
      process.nextTick(() => sock.destroy(e));
      return sock;
    }
    sock._attach(id);
    // Node verifies the hostname in JS; here rustls already did (see TLS_CONTRACT.md).
    return sock;
  }

  // ---- tls.Server ----------------------------------------------------------
  function normalizeListenArgs(args) {
    args = Array.prototype.slice.call(args);
    let cb;
    if (typeof args[args.length - 1] === 'function') cb = args.pop();
    let o = {};
    if (args[0] !== null && typeof args[0] === 'object') {
      o = Object.assign({}, args[0]);
    } else {
      if (args[0] !== undefined) o.port = args[0];
      if (typeof args[1] === 'string') o.host = args[1];
    }
    if (o.path) throw unavailable('listening on a UNIX socket path');
    return { o, cb };
  }

  class Server extends EventEmitter {
    constructor(options, listener) {
      super();
      if (typeof options === 'function') {
        listener = options;
        options = {};
      }
      this._opts = Object.assign({}, options || {});
      this._contexts = [];
      this._ctxPem = new Map();
      this._id = 0;
      this._conns = new Set();
      this._nativeClosed = true;
      this._closeEmitted = true;
      this._refd = true;
      this.listening = false;
      this._addr = null;
      if (typeof listener === 'function') this.on('secureConnection', listener);
      // Validate eagerly so bad key/cert fail at construction like Node.
      tlsPayload(this._opts, true);
    }
    _certPemFor(servername) {
      const o = mergeSecureContext(this._opts);
      if (servername && this._ctxPem.has(String(servername).toLowerCase())) {
        return this._ctxPem.get(String(servername).toLowerCase());
      }
      return pemList(o.cert)[0] || null;
    }
    addContext(hostname, context) {
      const o = mergeSecureContext(context && context.context ? context.context : context || {});
      const ctx = {
        servername: String(hostname),
        cert: pemList(o.cert),
        key: pemList(o.key),
      };
      const pass = passphraseOf(o);
      if (pass !== undefined) ctx.passphrase = pass;
      this._ctxPem.set(String(hostname).toLowerCase(), ctx.cert[0]);
      if (this.listening) N.tlsAddContext(this._id, JSON.stringify(ctx));
      else this._contexts.push(ctx);
      return this;
    }
    listen() {
      const { o, cb } = normalizeListenArgs(arguments);
      if (typeof cb === 'function') this.once('listening', cb);
      if (this.listening) {
        process.nextTick(() => this.emit('error', mkErr('ERR_SERVER_ALREADY_LISTEN', 'Listen method has been called more than once without closing.')));
        return this;
      }
      let info;
      try {
        const payload = {
          host: o.host === undefined ? '' : String(o.host),
          port: o.port === undefined ? 0 : Number(o.port),
          tls: tlsPayload(this._opts, true),
        };
        payload.tls.contexts = this._contexts;
        info = JSON.parse(N.tlsListen(JSON.stringify(payload)));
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
    getConnections(cb) {
      process.nextTick(() => cb(null, this._conns.size));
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
    _connClosed(sock) {
      this._conns.delete(sock);
      this._maybeClosed();
    }
    _maybeClosed() {
      if (this._nativeClosed && this._conns.size === 0 && !this._closeEmitted) {
        this._closeEmitted = true;
        process.nextTick(() => this.emit('close'));
      }
    }
    _onEvent(ev) {
      switch (ev.k) {
        case 'connection': {
          const info = JSON.parse(ev.s);
          const sock = new TLSSocket(INTERNAL, { server: this, allowHalfOpen: this._opts.allowHalfOpen });
          applyInfo(sock, info, ev.b);
          sock._attach(ev.id2);
          this._conns.add(sock);
          this.emit('secureConnection', sock);
          break;
        }
        case 'tlserror': {
          const err = nativeErr(ev.s);
          const dead = new TLSSocket(INTERNAL, { server: null });
          dead.destroyed = true;
          dead._closed = true;
          this.emit('tlsClientError', err, dead);
          break;
        }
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

  // ---- misc exports --------------------------------------------------------
  function createSecureContext(options) {
    const o = Object.assign({}, options || {});
    tlsPayload(o, true);
    // Node keeps the key inside OpenSSL; this copy must not show up in logs.
    Object.defineProperty(o, Symbol.for('nodejs.util.inspect.custom'), { value: () => 'SecureContext {}' });
    return { context: o };
  }

  const tlsApi = {
    connect,
    createServer: (options, listener) => new Server(options, listener),
    Server,
    TLSSocket,
    createSecureContext,
    checkServerIdentity,
    getCiphers() {
      return [
        'aes128-gcm-sha256',
        'aes256-gcm-sha384',
        'chacha20-poly1305-sha256',
        'ecdhe-ecdsa-aes128-gcm-sha256',
        'ecdhe-ecdsa-aes256-gcm-sha384',
        'ecdhe-ecdsa-chacha20-poly1305',
        'ecdhe-rsa-aes128-gcm-sha256',
        'ecdhe-rsa-aes256-gcm-sha384',
        'ecdhe-rsa-chacha20-poly1305',
      ];
    },
    DEFAULT_MIN_VERSION: 'TLSv1.2',
    DEFAULT_MAX_VERSION: 'TLSv1.3',
    DEFAULT_CIPHERS:
      'TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256:ECDHE-RSA-AES128-GCM-SHA256:ECDHE-ECDSA-AES128-GCM-SHA256:ECDHE-RSA-AES256-GCM-SHA384:ECDHE-ECDSA-AES256-GCM-SHA384',
    DEFAULT_ECDH_CURVE: 'auto',
    CLIENT_RENEG_LIMIT: 3,
    CLIENT_RENEG_WINDOW: 600,
  };

  N.internal = {
    EventEmitter,
    ReadableBase,
    DuplexBase,
    register,
    unregister,
    ensurePump,
    runPumpTick: tick,
    mkErr,
    nativeErr,
    unavailable,
    toBuffer,
    tlsPayload,
    mergeSecureContext,
    pemList,
    applyInfo,
    certObject,
    opensslCipherName,
    isIP,
    normalizeListenArgs,
    connect,
    TLSSocket,
    INTERNAL,
    checkServerIdentity,
  };
  globalThis.tls = tlsApi;
})();
