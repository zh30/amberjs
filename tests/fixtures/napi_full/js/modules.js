const { spawnSync } = require('child_process');
const path = require('path');
run(async () => {
  const dir = process.env.NAPI_ADDON_DIR;
  const load = (name, existing) => {
    const m = { exports: existing || {} };
    process.dlopen(m, path.join(dir, name));
    return m;
  };

  // NAPI_MODULE_INIT: exports object is the one passed in, and each load gets its own instance data
  const pre = { preexisting: true };
  const a = load('modern.node', pre);
  eq(a.exports, pre, 'addon receives the existing module.exports');
  eq(a.exports.sawPreexisting, true); eq(a.exports.hello(), 'hello');
  eq(a.exports.next(), 1); eq(a.exports.next(), 2);
  const b = load('modern.node');
  eq(b.exports.sawPreexisting, false);
  ok(b.exports !== a.exports, 'second load has fresh exports');
  eq(b.exports.next(), 1, 'instance data is per load');
  eq(a.exports.next(), 3);

  // napi_module_register through a constructor, loaded twice
  const l1 = load('legacy.node');
  eq(l1.exports.hello(), 'hello'); eq(l1.exports.next(), 1);
  const l2 = load('legacy.node');
  eq(l2.exports.next(), 1, 'legacy module can be loaded again with fresh instance data');

  // module version symbol
  const v = load('versioned.node');
  eq(v.exports.hello(), 'hello');

  // init may replace module.exports
  const f = load('function.node');
  eq(typeof f.exports, 'function'); eq(f.exports(), 'hello'); eq(f.exports.marker, 7); eq(f.exports.name, 'replaced');

  // failures
  throws(() => load('does-not-exist.node'), Error, /does-not-exist\.node/, 'missing file');
  throws(() => load('noreg.node'), Error, /napi_register_module_v1|napi_module_register/, 'no registration');
  throws(() => process.dlopen({ exports: {} }), Error, undefined, 'missing filename');
});
