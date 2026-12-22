// Prints every function and accessor that scripts can reach: exports of the built-in
// modules, then globals. Also reports any string that contains `SECRET`.
// `MODULES` and `SECRET` are prepended by tests/host_access_matrix_tests.rs.
const seen = new Set([globalThis]);
const printed = [];

function visit(name, value, depth) {
  if (typeof value === 'string' && value.includes(SECRET)) console.log(`FOUND ${name}`);
  if (value === null || (typeof value !== 'object' && typeof value !== 'function')) return;
  if (seen.has(value)) return;
  seen.add(value);
  if (typeof value === 'function') printed.push(name);
  if (depth > 4 || Array.isArray(value) || ArrayBuffer.isView(value)) return;
  for (const key of Reflect.ownKeys(value)) {
    if (typeof key === 'symbol' || key === 'constructor') continue;
    const descriptor = Object.getOwnPropertyDescriptor(value, key);
    const path = `${name}.${key}`;
    if (!descriptor.get && !descriptor.set) {
      visit(path, descriptor.value, depth + 1);
      continue;
    }
    printed.push(path);
    let current;
    try {
      current = value[key];
    } catch {
      continue;
    }
    visit(path, current, depth + 1);
  }
}

// `ai` re-exports the other amber:* modules, so it goes last and does not name them.
const order = (name) => (name.startsWith('amber:') ? 0 : name === 'ai' ? 2 : 1);
const loaded = [];
for (const name of [...MODULES].sort((a, b) => order(a) - order(b))) {
  if (name === 'amber:ai') continue;
  try {
    loaded.push([name, require(name)]);
  } catch (error) {
    printed.push(`unavailable:${name}`);
  }
}
for (const [name, exports] of loaded) visit(name, exports, 0);

// Methods that exist only on instances.
const net = require('net');
visit('net.Socket()', new net.Socket(), 0);
visit('net.createServer()', net.createServer(), 0);
visit('http.createServer()', require('http').createServer(), 0);

const script = new Set(['visit', 'order', 'MODULES', 'seen', 'printed', 'loaded', 'net', 'script', 'SECRET']);
for (const key of Reflect.ownKeys(globalThis)) {
  if (typeof key === 'symbol' || script.has(key)) continue;
  visit(`globalThis.${key}`, Object.getOwnPropertyDescriptor(globalThis, key).value, 0);
}
for (const name of new Set(printed)) console.log(`ENTRY ${name}`);
