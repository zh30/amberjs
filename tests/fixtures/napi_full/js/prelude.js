// Prepended by tests/napi_full_*_tests.rs: loads the compiled addon from NAPI_ADDON.
const __mod = { exports: {} };
process.dlopen(__mod, process.env.NAPI_ADDON);
const addon = __mod.exports;
let __checks = 0;
const show = (v) => (typeof v === 'bigint' ? `${v}n` : typeof v === 'symbol' ? v.toString() : JSON.stringify(v));
function ok(cond, msg) {
  __checks++;
  if (!cond) throw new Error('check failed: ' + msg);
}
function eq(actual, expected, msg) {
  __checks++;
  if (!Object.is(actual, expected)) {
    throw new Error(`${msg || 'eq'}: expected ${show(expected)} but got ${show(actual)}`);
  }
}
function deq(actual, expected, msg) {
  __checks++;
  const a = JSON.stringify(actual, (k, v) => (typeof v === 'bigint' ? `${v}n` : v));
  const b = JSON.stringify(expected, (k, v) => (typeof v === 'bigint' ? `${v}n` : v));
  if (a !== b) throw new Error(`${msg || 'deq'}: expected ${b} but got ${a}`);
}
function throws(fn, ctor, pattern, msg) {
  __checks++;
  let caught;
  try {
    fn();
  } catch (e) {
    caught = e;
  }
  if (caught === undefined) throw new Error(`${msg || 'throws'}: nothing thrown`);
  if (ctor && !(caught instanceof ctor)) {
    throw new Error(`${msg || 'throws'}: wrong error type: ${caught && caught.stack}`);
  }
  if (pattern && !pattern.test(String(caught && caught.message))) {
    throw new Error(`${msg || 'throws'}: message ${caught.message} !~ ${pattern}`);
  }
  return caught;
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function waitFor(cond, msg, timeoutMs = 4000) {
  const start = Date.now();
  while (Date.now() - start < timeoutMs) {
    if (typeof gc === 'function') gc();
    if (cond()) return;
    await sleep(15);
  }
  throw new Error('timeout waiting for: ' + msg);
}
function run(main) {
  Promise.resolve()
    .then(main)
    .then(() => console.log('PASS ' + __checks))
    .catch((e) => {
      console.error('FAIL', e && e.stack ? e.stack : e);
      process.exit(1);
    });
}
