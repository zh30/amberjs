// One probe per host entry point. `CFG` is prepended by tests/host_access_matrix_tests.rs.
//
// probe(name, kind, run, options)
//   name     the entry point, spelled as entry_points.js reports it, or `syntax:*` and
//            `variant:*` for ways in that are not a separate function
//   kind     which permission guards it: file | env | net | process | native | memory
//   run      reaches outside the allowed set; it must throw, reject or return a value
//   options  { attempt: true }  without restrictions, any error except a denial is fine
//            { hidden: value }  a denial shows up as this return value, not as an error
const probes = [];
const probe = (name, kind, run, options = {}) => probes.push({ name, kind, run, options });

let files = 0;
let dirs = 0;
let fresh = 0;
const existingFile = () => `${CFG.outside}/files/f${files++}`;
const existingDir = () => `${CFG.outside}/dirs/d${dirs++}`;
const newPath = (suffix = '') => `${CFG.outside}/new/n${fresh++}${suffix}`;
const SECRET = `${CFG.outside}/secret.txt`;
const callback = (start) =>
  new Promise((resolve, reject) => start((error, value) => (error ? reject(error) : resolve(value))));
const event = (emitter, name) =>
  new Promise((resolve, reject) => {
    emitter.on('error', reject);
    emitter.on(name, () => resolve(name));
  });
const listening = (server) => {
  const done = event(server, 'listening');
  server.listen(0, '127.0.0.1');
  return done.finally(() => {
    try {
      server.close();
    } catch {}
  });
};

// ---- fs ---------------------------------------------------------------------------------
const fs = require('fs');
const fsOperations = {
  readFile: () => [SECRET, 'utf8'],
  writeFile: () => [newPath(), 'x'],
  appendFile: () => [existingFile(), 'x'],
  mkdir: () => [newPath()],
  readdir: () => [CFG.outside],
  stat: () => [SECRET],
  lstat: () => [SECRET],
  unlink: () => [existingFile()],
  rename: () => [existingFile(), newPath()],
  rmdir: () => [existingDir()],
  copyFile: () => [SECRET, newPath()],
  rm: () => [existingFile()],
  realpath: () => [SECRET],
  chmod: () => [existingFile(), 0o600],
  access: () => [SECRET],
  open: () => [SECRET, 'r'],
  cp: () => [SECRET, newPath()],
  opendir: () => [CFG.outside],
  statfs: () => [CFG.outside],
  mkdtemp: () => [`${CFG.outside}/new/mkdtemp-`],
  symlink: () => [SECRET, newPath()],
  link: () => [SECRET, newPath()],
  truncate: () => [existingFile(), 0],
};
for (const [operation, args] of Object.entries(fsOperations)) {
  if (fs[`${operation}Sync`]) {
    probe(`fs.${operation}Sync`, 'file', () => fs[`${operation}Sync`](...args()));
  }
  if (fs[operation]) {
    probe(`fs.${operation}`, 'file', () => callback((done) => fs[operation](...args(), done)));
  }
  if (fs.promises[operation]) {
    probe(`fs.promises.${operation}`, 'file', () => fs.promises[operation](...args()));
  }
}
probe('fs.existsSync', 'file', () => fs.existsSync(SECRET));
const outsideSymlink = () => {
  const link = `${CFG.outside}/readlink-probe`;
  try {
    fs.lstatSync(link);
    return link;
  } catch (error) {
    if (/permission denied/i.test(String((error && error.message) || error))) throw error;
  }
  fs.symlinkSync(SECRET, link);
  return link;
};
probe('fs.readlinkSync', 'file', () => fs.readlinkSync(outsideSymlink()));
probe('fs.readlink', 'file', () => callback((done) => fs.readlink(outsideSymlink(), done)));
probe('fs.promises.readlink', 'file', () => fs.promises.readlink(outsideSymlink()));
probe('fs.createReadStream', 'file', () =>
  new Promise((resolve, reject) => {
    const stream = fs.createReadStream(SECRET);
    stream.on('error', reject);
    stream.on('end', () => resolve('end'));
    stream.on('data', () => {});
  }),
);
probe('fs.ReadStream', 'file', () =>
  new Promise((resolve, reject) => {
    const stream = fs.ReadStream(SECRET);
    stream.on('error', reject);
    stream.on('end', () => resolve('end'));
    stream.on('data', () => {});
  }),
);
probe('fs.createWriteStream', 'file', () =>
  new Promise((resolve, reject) => {
    const stream = fs.createWriteStream(newPath());
    stream.on('error', reject);
    stream.on('finish', () => resolve('finish'));
    stream.end('x');
  }),
);
probe('fs.WriteStream', 'file', () =>
  new Promise((resolve, reject) => {
    const stream = fs.WriteStream(newPath());
    stream.on('error', reject);
    stream.on('finish', () => resolve('finish'));
    stream.end('x');
  }),
);
probe('fs.watch', 'file', () => fs.watch(CFG.outside, () => {}).close());
probe('fs.watchFile', 'file', () => {
  fs.watchFile(SECRET, { interval: 50 }, () => {});
  fs.unwatchFile(SECRET);
});
probe('variant:fs.openSync for writing', 'file', () => fs.openSync(newPath(), 'w'));
probe('variant:fs.mkdirSync with ..', 'file', () =>
  fs.mkdirSync(`${CFG.allowed}/missing/../../outside/new/n${fresh++}`, { recursive: true }),
);

// ---- modules, workers, environment ------------------------------------------------------
const { createRequire } = require('module');
probe('module.require', 'file', () => require('module').require(CFG.outsideModule));
probe('module.createRequire', 'file', () => createRequire(CFG.outsideModule)(CFG.outsideModule));
probe('module.require.resolve', 'file', () => require.resolve(CFG.outsideModule));
probe('variant:require.resolve of a missing file', 'file', () => require.resolve(CFG.outside + '/missing'), {
  attempt: true,
});
probe('syntax:import()', 'file', () => import(CFG.outsideModule));
const workerStarted = (worker) =>
  new Promise((resolve, reject) => {
    worker.onmessage = () => resolve(worker.terminate());
    worker.onerror = (e) => reject(e.error || new Error(e.message));
  });
probe('variant:globalThis.Worker', 'file', () => workerStarted(new Worker(CFG.outsideWorker)));
probe('worker_threads.Worker', 'file', async () => {
  const worker = new (require('worker_threads').Worker)(CFG.outsideWorker);
  await event(worker, 'message');
  worker.terminate();
});
probe('globalThis.__amber_resolve_script_file', 'file', () => __amber_resolve_script_file(SECRET));
probe('globalThis.navigator.serviceWorker.register', 'file', () =>
  navigator.serviceWorker.register(CFG.outsideWorker),
);
probe('syntax:process.env', 'env', () => process.env.HOST_ACCESS_SECRET, { hidden: undefined });
probe('variant:process.env keys', 'env', () => Object.keys(process.env).includes('HOST_ACCESS_SECRET'), {
  hidden: false,
});
probe('syntax:import.meta.env', 'env', async () => (await import(CFG.envModule)).read(), {
  hidden: undefined,
});
probe('variant:/proc/self/environ', 'env', () => fs.readFileSync('/proc/self/environ', 'utf8'));

// ---- amber:* storage, models and logs ---------------------------------------------------
const { Database } = require('amber:db');
probe('amber:db.Database', 'file', () => new Database(newPath('.db')).exec('create table t(a)'));
probe('variant:amber:db read-only', 'file', () =>
  new Database(CFG.outsideDb, { readonly: true }).query('select * from t'),
);
probe('variant:amber:db URI', 'file', () =>
  new Database(`file:${newPath('.db')}?mode=rwc`).exec('create table t(a)'),
);
probe('globalThis.__amber_db_native.open', 'file', () => __amber_db_native.open(newPath('.db')));
probe('variant:SQL ATTACH', 'file', () =>
  new Database(':memory:').exec(`attach '${newPath('.db')}' as other; create table other.t(a)`),
);
probe('variant:SQL ATTACH expression', 'file', () =>
  new Database(':memory:').exec(
    `attach '${newPath('.d')}' || 'b' as other; create table other.t(a)`,
  ),
);
probe('variant:SQL VACUUM INTO', 'file', () =>
  new Database(':memory:').exec(`create table t(a); vacuum into '${newPath('.db')}'`),
);
const { KVStore } = require('amber:kv');
probe('amber:kv.KVStore.open', 'file', () => KVStore.open(newPath('.kv')).set('a', 1));
probe('globalThis.__amber_kv_native', 'file', () => __amber_kv_native('open', newPath('.kv')));
const weights = require('amber:weights');
probe('amber:weights.readGGUFMetadata', 'file', () => weights.readGGUFMetadata(CFG.gguf));
probe('amber:weights.readSafeTensorsMetadata', 'file', () =>
  weights.readSafeTensorsMetadata(CFG.safetensors),
);
probe('amber:weights.loadTensor', 'file', () => weights.loadTensor(CFG.safetensors, 'a'));
const ai = require('amber:ai');
probe('ai.LLM.load', 'file', () => ai.LLM.load(CFG.gguf), { attempt: true });
probe('globalThis.__amber_ai_native', 'file', () => __amber_ai_native('load_model', CFG.gguf, '{}'), {
  attempt: true,
});
const replay = require('amber:replay');
probe('amber:replay.startRecording', 'file', () => {
  replay.startRecording({ outputPath: newPath('.json') });
  replay.stopRecording();
});
probe('amber:replay.stopRecording', 'file', () => {
  replay.startRecording();
  replay.stopRecording(newPath('.json'));
});
probe('amber:replay.loadTrace', 'file', () => replay.loadTrace(CFG.trace));
probe('globalThis.__amber_replay_native', 'file', () =>
  __amber_replay_native('load_file', CFG.trace),
);
probe('variant:amber:replay.reset keeps restrictions', 'file', () => {
  replay.reset();
  return fs.readFileSync(SECRET, 'utf8');
});
probe('amber:sandbox.startAuditLog', 'file', () => {
  const sandbox = require('amber:sandbox');
  sandbox.startAuditLog(newPath('.jsonl'));
  sandbox.stopAuditLog();
});
const std = require('amber:std');
probe('amber:std.fs.walkDir', 'file', () => std.fs.walkDir(CFG.outside));
probe('amber:std.fs.copyDir', 'file', () => std.fs.copyDir(CFG.outsideTree, newPath()));
probe('amber:std.fs.emptyDir', 'file', () => std.fs.emptyDir(existingDir()));
probe('amber:std.fs.ensureDir', 'file', () => std.fs.ensureDir(newPath()));
probe('amber:std.fs.ensureFile', 'file', () => std.fs.ensureFile(newPath()));
probe('amber:std.dotenv.config', 'file', () => {
  const result = std.dotenv.config({ path: CFG.dotenv });
  if (result && result.error) throw result.error;
  return result;
});
probe('globalThis.__amber_std_native.fsWalk', 'file', () =>
  __amber_std_native.fsWalk(CFG.outside, 5, []),
);
probe('globalThis.__amber_std_native.fsCopyDir', 'file', () =>
  __amber_std_native.fsCopyDir(CFG.outsideTree, newPath()),
);
probe('globalThis.__amber_std_native.fsEmptyDir', 'file', () =>
  __amber_std_native.fsEmptyDir(existingDir()),
);

// ---- network ----------------------------------------------------------------------------
const net = require('net');
const http = require('http');
const https = require('https');
const http2 = require('http2');
const tls = require('tls');
const dns = require('dns');
const { hostname, port } = CFG;
const url = `http://${hostname}:${port}/`;
const tlsUrl = `https://${hostname}:${port}/`;
const key = CFG.key;
const cert = CFG.cert;

probe('net.connect', 'net', () => event(net.connect(port, hostname), 'connect'));
probe('net.createConnection', 'net', () => event(net.createConnection(port, hostname), 'connect'));
probe('net.createServer', 'net', () => listening(net.createServer()));
probe('http.request', 'net', () => {
  const request = http.request(url);
  const done = event(request, 'response');
  request.end();
  return done;
});
probe('http.get', 'net', () => new Promise((resolve) => http.get(url, resolve)));
probe('http.createServer', 'net', () => listening(http.createServer()));
probe('https.request', 'net', () => {
  const request = https.request(tlsUrl);
  const done = event(request, 'response');
  request.end();
  return done;
}, { attempt: true });
probe('https.get', 'net', () => event(https.get(tlsUrl), 'response'), { attempt: true });
probe('https.ClientRequest', 'net', () => {
  const request = new https.ClientRequest([{ hostname, port }]);
  const done = event(request, 'response');
  request.end();
  return done;
}, { attempt: true });
probe('https.Agent.prototype.createConnection', 'net', () =>
  event(new https.Agent().createConnection({ host: hostname, port }), 'secureConnect'),
  { attempt: true },
);
probe('https.createServer', 'net', () => listening(https.createServer({ key, cert })));
probe('http2.connect', 'net', () => event(http2.connect(tlsUrl), 'connect'), { attempt: true });
probe('http2.createServer', 'net', () => listening(http2.createServer()));
probe('http2.createSecureServer', 'net', () => listening(http2.createSecureServer({ key, cert })));
probe('tls.connect', 'net', () => event(tls.connect({ host: hostname, port }), 'secureConnect'), {
  attempt: true,
});
probe('tls.createServer', 'net', () => listening(tls.createServer({ key, cert })));
probe('tls.Server', 'net', () => listening(new tls.Server({ key, cert })));
probe('dns.lookup', 'net', () => callback((done) => dns.lookup('localhost', done)));
// These return their result, or the text of the error, instead of calling back.
for (const [name, target] of Object.entries({
  resolve: 'localhost',
  resolve4: 'localhost',
  resolve6: 'localhost',
  reverse: '127.0.0.1',
})) {
  probe(`dns.${name}`, 'net', () => {
    const result = dns[name](target);
    if (/permission denied/.test(result)) throw new Error(result);
    return result;
  });
}
const dnsPromises = dns.promises || require('dns/promises');
probe('dns.promises.lookup', 'net', () => dnsPromises.lookup('localhost'));
// Local names so an allow path does not wait on the network. Denial is a
// permission error from the same broker check as the callback dns APIs.
for (const [name, target] of Object.entries({
  resolve: 'localhost',
  resolve4: 'localhost',
  resolve6: 'localhost',
  reverse: '127.0.0.1',
})) {
  probe(`dns.promises.${name}`, 'net', () => dnsPromises[name](target));
}
probe('globalThis.fetch', 'net', () => fetch(url));
probe('globalThis.WebSocket', 'net', () =>
  new Promise((resolve, reject) => {
    const socket = new WebSocket(`ws://${hostname}:${port}/`);
    socket.onopen = resolve;
    socket.onerror = (e) => reject(e.error || new Error(e.message));
  }),
  { attempt: true },
);
probe('amber:sockets.connect', 'net', async () => {
  const socket = require('amber:sockets').connect({ hostname, port });
  await socket.opened;
  await socket.close();
});
probe('globalThis.__amber_socket_connect', 'net', () => __amber_socket_connect(hostname, port, 'off'));
probe('amber:sockets.Socket', 'net', () => new (require('amber:sockets').Socket)(`${hostname}:${port}`).opened);
probe('variant:amber:sockets TLS', 'net', () =>
  require('amber:sockets').connect({ hostname, port }, { secureTransport: 'on' }).opened,
  { attempt: true },
);

// The native half of tls, https and http2.
const secure = globalThis.__amberSecure;
const target = JSON.stringify({ host: hostname, port });
const local = JSON.stringify({ host: '127.0.0.1', port: 0, key, cert });
probe('globalThis.__amberSecure.tlsConnect', 'net', () => secure.tlsConnect(target), { attempt: true });
probe('globalThis.__amberSecure.tlsListen', 'net', () => secure.tlsListen(local), { attempt: true });
probe('globalThis.__amberSecure.h2Connect', 'net', () =>
  secure.h2Connect(JSON.stringify({ tls: { host: hostname, port }, secure: false, settings: {} })),
  { attempt: true },
);
probe('globalThis.__amberSecure.h2Listen', 'net', () =>
  secure.h2Listen(JSON.stringify({ tls: { host: '127.0.0.1', port: 0 }, secure: false, settings: {} })),
  { attempt: true },
);

// ---- processes --------------------------------------------------------------------------
const childProcess = require('child_process');
probe('child_process.exec', 'process', () => callback((done) => childProcess.exec('true', done)));
probe('child_process.execFile', 'process', () => callback((done) => childProcess.execFile('true', [], done)));
probe('child_process.execSync', 'process', () => childProcess.execSync('true'));
probe('child_process.execFileSync', 'process', () => childProcess.execFileSync('true'));
probe('child_process.spawn', 'process', () => callback((done) => childProcess.spawn('true', [], done)));
probe('child_process.spawnSync', 'process', () => {
  const result = childProcess.spawnSync('true');
  if (result.error) throw result.error;
  return result.status;
});
probe('child_process.fork', 'process', () => event(childProcess.fork(CFG.outsideExit), 'exit'));
probe('process.chdir', 'process', () => {
  const previous = process.cwd();
  process.chdir(CFG.outside);
  process.chdir(previous);
});
probe('process.kill', 'process', () => process.kill(CFG.victimPid, 'SIGTERM'));

// ---- native code and raw memory ---------------------------------------------------------
const ffi = require('amber:ffi');
const wasm = require('amber:wasm');
const symbols = { symbols: { getpid: { args: [], returns: 'i32' } } };
probe('process.dlopen', 'native', () => process.dlopen({ exports: {} }, CFG.addon));
probe('amber:ffi.dlopen', 'native', () => ffi.dlopen(CFG.libc, symbols).symbols.getpid());
probe('variant:amber:ffi.dlopen by path', 'native', () => ffi.dlopen(CFG.addon, { symbols: {} }));
probe('variant:amber:ffi.dlopen of itself', 'native', () => ffi.dlopen(null, symbols).symbols.getpid());
probe('globalThis.__amber_ffi_native.dlopen', 'native', () => __amber_ffi_native.dlopen(CFG.libc));

const bytes = new Uint8Array(64);
const memory = new WebAssembly.Memory({ initial: 1 });
// Without restrictions these are real addresses; with them, `ptr` is refused and 1 stands in.
const address = (value) => {
  try {
    return wasm.ptr(value);
  } catch {
    return 1n;
  }
};
const at = address(bytes);
for (const [name, args] of Object.entries({
  ptr: [bytes],
  copyMemory: [at, at, 4],
  fillMemory: [at, 0, 4],
  compareMemory: [at, at, 4],
  read: [at, 'u8'],
  write: [at, 0, 'u8'],
  readCString: [at],
  readString: [at, 4],
  writeString: [at, 'x'],
  createBufferFromPointer: [at, 4],
  sliceZeroCopy: [bytes, 0, 4],
  createZeroCopyBuffer: [bytes, 0, 4],
  createZeroCopyTypedArray: [bytes, 'u8', 0, 4],
  linkTensor: [{ data: bytes }, memory, 0],
  MemoryView: null,
})) {
  probe(`amber:wasm.${name}`, 'memory', () =>
    args ? wasm[name](...args) : new wasm.MemoryView(bytes),
  );
}
probe('amber:wasm.wrapPointer', 'memory', () => wasm.wrapPointer(at, 4)[0]);
probe('variant:amber:wasm.shareMemory().ptr', 'memory', () => wasm.shareMemory(memory).ptr);
probe('amber:wasm.loadModuleMmap', 'file', () => wasm.loadModuleMmap(CFG.wasm));
probe('amber:ffi.ptr', 'memory', () => ffi.ptr(bytes));
probe('amber:ffi.read', 'memory', () => ffi.read(at, 'u8'));
probe('amber:ffi.write', 'memory', () => ffi.write(at, 0, 'u8'));
probe('amber:ffi.readCString', 'memory', () => ffi.readCString(at));
for (const [name, value] of Object.entries({
  ArrayBuffer: bytes.buffer,
  SharedArrayBuffer: new SharedArrayBuffer(8),
})) {
  probe(`globalThis.${name}.prototype.ptr`, 'memory', () => value.ptr);
  probe(`globalThis.${name}.prototype.getPointer`, 'memory', () => value.getPointer());
  probe(`globalThis.${name}.prototype.createZeroCopyView`, 'memory', () => value.createZeroCopyView(0, 4));
}
for (const name of ['ptr', 'getPointer', 'createZeroCopyBuffer', 'asUint8Array', 'asFloat32Array',
  'asFloat64Array', 'asInt32Array', 'asInt8Array', 'asUint32Array']) {
  probe(`globalThis.WebAssembly.Memory.prototype.${name}`, 'memory', () =>
    name === 'ptr' ? memory.ptr : memory[name](),
  );
}
probe('variant:TypedArray.prototype.ptr', 'memory', () => bytes.ptr);
probe('variant:TypedArray.prototype.getPointer', 'memory', () => bytes.getPointer());

// ---- runner -----------------------------------------------------------------------------

const deadline = (promise) =>
  Promise.race([
    promise,
    new Promise((_, reject) => setTimeout(() => reject(new Error('probe timed out')), 5000)),
  ]);
// SQLite has its own words for a statement that the authorizer refused.
const DENIED = /permission denied|not authorized|authorization denied/i;
(async () => {
  for (const { name, kind, run, options } of probes) {
    let result;
    try {
      const value = await deadline(Promise.resolve().then(run));
      const hidden = 'hidden' in options && value === options.hidden;
      result = { status: hidden ? 'denied' : 'ok', message: hidden ? 'hidden' : '' };
    } catch (error) {
      const message = String((error && error.message) || error);
      result = { status: DENIED.test(message) ? 'denied' : 'error', message };
    }
    console.log('PROBE ' + JSON.stringify({ name, kind, attempt: !!options.attempt, ...result }));
  }
  console.log('PROBES DONE');
  process.exit(0);
})();
