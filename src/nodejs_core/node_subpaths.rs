//! Remaining Node builtin subpath modules (`node-05`).
//!
//! `constants` already ships separately. This installer publishes the other
//! names packages still `require`: `v8`, `console`, `punycode`, `path/posix`,
//! `path/win32`, `dns/promises`, `util/types`, `stream/web`,
//! `stream/consumers`, and `readline/promises`. Unimplemented methods throw.

use anyhow::Result;
use rusty_v8 as v8;

const SUBPATHS_READY_KEY: &str = "__amberNodeSubpathsReady";

/// True when `require()` should lazy-install [`ensure_node_subpath_modules`].
pub fn is_lazy_subpath_builtin(name: &str) -> bool {
    matches!(
        name,
        "console"
            | "punycode"
            | "v8"
            | "path/posix"
            | "path/win32"
            | "dns/promises"
            | "util/types"
            | "stream/web"
            | "stream/consumers"
            | "readline/promises"
    )
}

/// Install slash-named builtins on `globalThis` after the parent modules exist.
pub fn setup_node_subpath_modules(
    scope: &mut v8::ContextScope<v8::HandleScope>,
    context: &v8::Local<v8::Context>,
) -> Result<()> {
    let source = v8::String::new(scope, NODE_SUBPATH_JS)
        .ok_or_else(|| anyhow::anyhow!("failed to allocate node subpath source"))?;
    let script = v8::Script::compile(scope, source, None)
        .ok_or_else(|| anyhow::anyhow!("failed to compile node subpath modules"))?;
    script
        .run(scope)
        .ok_or_else(|| anyhow::anyhow!("failed to install node subpath modules"))?;
    let global = context.global(scope);
    let ready = v8::String::new(scope, SUBPATHS_READY_KEY).unwrap();
    global.set(scope, ready.into(), v8::Boolean::new(scope, true).into());
    Ok(())
}

/// Idempotent install for slash-named Node builtins (#404).
pub fn ensure_node_subpath_modules(
    scope: &mut v8::ContextScope<v8::HandleScope>,
    context: &v8::Local<v8::Context>,
) -> Result<()> {
    let global = context.global(scope);
    let ready = v8::String::new(scope, SUBPATHS_READY_KEY).unwrap();
    if global
        .get(scope, ready.into())
        .map(|v| v.is_true())
        .unwrap_or(false)
    {
        return Ok(());
    }
    setup_node_subpath_modules(scope, context)
}

const NODE_SUBPATH_JS: &str = r#"
(function () {
    function notImplemented(name) {
        return function () {
            const err = new Error(name + ' is not implemented in Amber');
            err.code = 'ERR_METHOD_NOT_IMPLEMENTED';
            throw err;
        };
    }

    const path = globalThis.path;
    if (path) {
        if (path.posix) globalThis['path/posix'] = path.posix;
        if (path.win32) globalThis['path/win32'] = path.win32;
    }

    const util = globalThis.util;
    if (util && util.types) {
        globalThis['util/types'] = util.types;
    }

    if (globalThis.console) {
        globalThis['console'] = globalThis.console;
    }

    const dns = globalThis.dns;
    if (dns) {
        function wrapCallback(method) {
            return function (...args) {
                return new Promise((resolve, reject) => {
                    if (typeof dns[method] !== 'function') {
                        reject(new Error('dns.' + method + ' is not available'));
                        return;
                    }
                    dns[method](...args, (err, ...rest) => {
                        if (err) {
                            reject(err instanceof Error ? err : new Error(String(err)));
                            return;
                        }
                        if (method === 'lookup') {
                            resolve({ address: rest[0], family: rest[1] });
                            return;
                        }
                        resolve(rest.length <= 1 ? rest[0] : rest);
                    });
                });
            };
        }
        // Amber's dns.resolve / resolve4 / resolve6 / reverse are synchronous and
        // return an array or an error string. They do not take a callback, so a
        // callback wrapper would leave the Promise pending forever.
        function wrapSync(method) {
            return function (...args) {
                return new Promise((resolve, reject) => {
                    if (typeof dns[method] !== 'function') {
                        reject(new Error('dns.' + method + ' is not available'));
                        return;
                    }
                    try {
                        const result = dns[method](...args);
                        if (typeof result === 'string') {
                            reject(new Error(result));
                            return;
                        }
                        resolve(result);
                    } catch (err) {
                        reject(err);
                    }
                });
            };
        }
        const promises = {
            lookup: wrapCallback('lookup'),
            resolve: wrapSync('resolve'),
            resolve4: wrapSync('resolve4'),
            resolve6: wrapSync('resolve6'),
            reverse: wrapSync('reverse'),
            getServers: function () {
                return Promise.resolve(
                    typeof dns.getServers === 'function' ? dns.getServers() : []
                );
            },
        };
        promises.Resolver = notImplemented('dns.promises.Resolver');
        dns.promises = promises;
        globalThis['dns/promises'] = promises;
    }

    // Distinct constructor identities so host-access inventory still sees
    // globalThis.ReadableStream and the stream/web export as separate functions.
    function distinctConstructor(Ctor) {
        if (typeof Ctor !== 'function') return Ctor;
        const wrapped = function (...args) {
            if (new.target) {
                return Reflect.construct(Ctor, args, new.target === wrapped ? Ctor : new.target);
            }
            return Ctor.apply(this, args);
        };
        wrapped.prototype = Ctor.prototype;
        try {
            Object.setPrototypeOf(wrapped, Ctor);
        } catch (_) {}
        for (const key of Object.getOwnPropertyNames(Ctor)) {
            if (key === 'prototype' || key === 'name' || key === 'length') continue;
            try {
                const desc = Object.getOwnPropertyDescriptor(Ctor, key);
                if (desc) Object.defineProperty(wrapped, key, desc);
            } catch (_) {}
        }
        return wrapped;
    }
    const web = {};
    for (const name of [
        'ReadableStream',
        'WritableStream',
        'TransformStream',
        'ByteLengthQueuingStrategy',
        'CountQueuingStrategy',
        'TextEncoderStream',
        'TextDecoderStream',
        'CompressionStream',
        'DecompressionStream',
    ]) {
        if (typeof globalThis[name] !== 'undefined') {
            web[name] = distinctConstructor(globalThis[name]);
        }
    }
    globalThis['stream/web'] = web;

    async function collectBytes(stream) {
        if (stream == null) {
            throw new TypeError('stream is required');
        }
        if (typeof stream.getReader === 'function') {
            const reader = stream.getReader();
            const chunks = [];
            let total = 0;
            while (true) {
                const { value, done } = await reader.read();
                if (done) break;
                const buf = value instanceof Uint8Array ? value : Buffer.from(value);
                chunks.push(buf);
                total += buf.length;
            }
            const out = new Uint8Array(total);
            let offset = 0;
            for (const chunk of chunks) {
                out.set(chunk, offset);
                offset += chunk.length;
            }
            return out;
        }
        if (typeof stream[Symbol.asyncIterator] === 'function') {
            const chunks = [];
            let total = 0;
            for await (const value of stream) {
                const buf = value instanceof Uint8Array ? value : Buffer.from(String(value));
                chunks.push(buf);
                total += buf.length;
            }
            const out = new Uint8Array(total);
            let offset = 0;
            for (const chunk of chunks) {
                out.set(chunk, offset);
                offset += chunk.length;
            }
            return out;
        }
        throw new TypeError('stream must be readable');
    }

    globalThis['stream/consumers'] = {
        async arrayBuffer(stream) {
            const bytes = await collectBytes(stream);
            return bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
        },
        async buffer(stream) {
            return Buffer.from(await collectBytes(stream));
        },
        async text(stream) {
            return Buffer.from(await collectBytes(stream)).toString('utf8');
        },
        async json(stream) {
            return JSON.parse(await this.text(stream));
        },
        async blob(stream) {
            const bytes = await collectBytes(stream);
            return new Blob([bytes]);
        },
    };

    const readline = globalThis.readline;
    if (readline && typeof readline.createInterface === 'function') {
        globalThis['readline/promises'] = {
            createInterface(options) {
                const rl = readline.createInterface(options);
                return {
                    question(query) {
                        return new Promise((resolve, reject) => {
                            try {
                                rl.question(query, (answer) => resolve(answer == null ? '' : answer));
                            } catch (err) {
                                reject(err);
                            }
                        });
                    },
                    close() {
                        if (typeof rl.close === 'function') rl.close();
                    },
                };
            },
        };
    }

    const v8mod = {
        cachedDataVersionTag() {
            return 0;
        },
        getHeapStatistics() {
            const mem = (globalThis.process && typeof process.memoryUsage === 'function')
                ? process.memoryUsage()
                : { heapTotal: 0, heapUsed: 0, external: 0 };
            return {
                total_heap_size: mem.heapTotal || 0,
                total_heap_size_executable: 0,
                total_physical_size: mem.heapTotal || 0,
                total_available_size: Math.max(0, (mem.heapTotal || 0) - (mem.heapUsed || 0)),
                used_heap_size: mem.heapUsed || 0,
                heap_size_limit: mem.heapTotal || 0,
                malloced_memory: 0,
                peak_malloced_memory: 0,
                does_zap_garbage: 0,
                number_of_native_contexts: 1,
                number_of_detached_contexts: 0,
                total_global_handles_size: 0,
                used_global_handles_size: 0,
                external_memory: mem.external || 0,
            };
        },
        getHeapSpaceStatistics: notImplemented('v8.getHeapSpaceStatistics'),
        getHeapSnapshot: notImplemented('v8.getHeapSnapshot'),
        serialize: notImplemented('v8.serialize'),
        deserialize: notImplemented('v8.deserialize'),
        setFlagsFromString: notImplemented('v8.setFlagsFromString'),
    };
    globalThis.v8 = v8mod;

    // RFC 3492 punycode (Node's deprecated builtin). Enough for IDNA round-trips.
    const punycode = (function () {
        const BASE = 36, TMIN = 1, TMAX = 26, SKEW = 38, DAMP = 700;
        const INITIAL_BIAS = 72, INITIAL_N = 128, DELIMITER = '-';
        function adapt(delta, numPoints, firstTime) {
            let k = 0;
            delta = firstTime ? Math.floor(delta / DAMP) : delta >> 1;
            delta += Math.floor(delta / numPoints);
            while (delta > ((BASE - TMIN) * TMAX) >> 1) {
                delta = Math.floor(delta / (BASE - TMIN));
                k += BASE;
            }
            return k + Math.floor(((BASE - TMIN + 1) * delta) / (delta + SKEW));
        }
        function digitToBasic(digit) {
            return digit + 22 + 75 * (digit < 26);
        }
        function basicToDigit(code) {
            if (code - 48 < 10) return code - 22;
            if (code - 65 < 26) return code - 65;
            if (code - 97 < 26) return code - 97;
            return BASE;
        }
        function ucs2decode(string) {
            const output = [];
            let counter = 0;
            while (counter < string.length) {
                const value = string.charCodeAt(counter++);
                if (value >= 0xD800 && value <= 0xDBFF && counter < string.length) {
                    const extra = string.charCodeAt(counter++);
                    if ((extra & 0xFC00) === 0xDC00) {
                        output.push(((value & 0x3FF) << 10) + (extra & 0x3FF) + 0x10000);
                    } else {
                        output.push(value);
                        counter--;
                    }
                } else {
                    output.push(value);
                }
            }
            return output;
        }
        function ucs2encode(array) {
            return array.map((value) => {
                if (value > 0xFFFF) {
                    value -= 0x10000;
                    return String.fromCharCode((value >>> 10) + 0xD800, (value & 0x3FF) + 0xDC00);
                }
                return String.fromCharCode(value);
            }).join('');
        }
        function encode(input) {
            const codePoints = typeof input === 'string' ? ucs2decode(input) : input;
            const output = [];
            let n = INITIAL_N, delta = 0, bias = INITIAL_BIAS;
            let handled = 0;
            for (const cp of codePoints) {
                if (cp < 128) {
                    output.push(String.fromCharCode(cp));
                    handled++;
                }
            }
            const basicLength = handled;
            if (basicLength) output.push(DELIMITER);
            while (handled < codePoints.length) {
                let m = Infinity;
                for (const cp of codePoints) {
                    if (cp >= n && cp < m) m = cp;
                }
                delta += (m - n) * (handled + 1);
                n = m;
                for (const cp of codePoints) {
                    if (cp < n) delta++;
                    if (cp === n) {
                        let q = delta;
                        for (let k = BASE; ; k += BASE) {
                            const t = k <= bias ? TMIN : (k >= bias + TMAX ? TMAX : k - bias);
                            if (q < t) break;
                            output.push(String.fromCharCode(digitToBasic(t + ((q - t) % (BASE - t)))));
                            q = Math.floor((q - t) / (BASE - t));
                        }
                        output.push(String.fromCharCode(digitToBasic(q)));
                        bias = adapt(delta, handled + 1, handled === basicLength);
                        delta = 0;
                        handled++;
                    }
                }
                delta++;
                n++;
            }
            return output.join('');
        }
        function decode(input) {
            const output = [];
            let n = INITIAL_N, i = 0, bias = INITIAL_BIAS;
            let basic = input.lastIndexOf(DELIMITER);
            if (basic < 0) basic = 0;
            for (let j = 0; j < basic; j++) {
                if (input.charCodeAt(j) >= 128) throw new RangeError('Invalid input');
                output.push(input.charCodeAt(j));
            }
            for (let index = basic > 0 ? basic + 1 : 0; index < input.length; ) {
                const oldi = i;
                for (let w = 1, k = BASE; ; k += BASE) {
                    if (index >= input.length) throw new RangeError('Invalid input');
                    const digit = basicToDigit(input.charCodeAt(index++));
                    if (digit >= BASE) throw new RangeError('Invalid input');
                    i += digit * w;
                    const t = k <= bias ? TMIN : (k >= bias + TMAX ? TMAX : k - bias);
                    if (digit < t) break;
                    w *= BASE - t;
                }
                const outLen = output.length + 1;
                bias = adapt(i - oldi, outLen, oldi === 0);
                n += Math.floor(i / outLen);
                i %= outLen;
                output.splice(i++, 0, n);
            }
            return ucs2encode(output);
        }
        function toUnicode(domain) {
            return String(domain).split('.').map((part) => {
                const lower = part.toLowerCase();
                return lower.startsWith('xn--') ? decode(lower.slice(4)) : part;
            }).join('.');
        }
        function toASCII(domain) {
            return String(domain).split('.').map((part) => {
                for (let i = 0; i < part.length; i++) {
                    if (part.charCodeAt(i) > 127) return 'xn--' + encode(part);
                }
                return part;
            }).join('.');
        }
        return {
            encode,
            decode,
            toASCII,
            toUnicode,
            ucs2: { decode: ucs2decode, encode: ucs2encode },
            version: '2.3.1',
        };
    })();
    globalThis.punycode = punycode;
})();
"#;
