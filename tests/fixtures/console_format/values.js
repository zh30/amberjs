// Golden input for tests/console_format_tests.rs. Regenerate the expected output with Node.js 22:
//   node values.js > values.node22.txt
const util = require('util');
const section = (name) => console.log(`\n## ${name}`);
const fakeStack = (error, frames = 2) => {
  error.stack = `${error.name}: ${error.message}` +
    Array.from({ length: frames }, (_, i) => `\n    at frame${i} (/app/file.js:${i + 1}:1)`).join('');
  return error;
};

section('primitives');
console.log('text', 1, -0, 0, 1.5, 1e21, 1e-7, NaN, -Infinity, 10n, true, null, undefined, Symbol('s'), Symbol());
console.log([-0, 'it\'s', "a\"b'c", `\`"'`, 'new\nline', '\x1b[0m\x7f', '\ud83d', '😀', 'é中']);
console.log();
console.log('');
console.log('', 'after empty');
console.log(new Number(-0), new String('abc'), new Boolean(false), Object(5n), Object(Symbol('b')));
console.log(Object.assign(new String('ab'), { x: 1 }), Object.assign(new Number(3), { y: 2 }));

section('objects');
console.log({}, { a: 1 }, { a: { b: { c: { d: 1 } } } }, { a: { b: { c: {} } } });
console.log({ 'a-b': 1, 2: 2, $x: 3, _y: 4, 'q\'q': 5, __proto__: { hidden: 1 }, [Symbol('k')]: 6, ['__proto__']: 7 });
console.log({ f() {}, g: () => {}, h: function () {}, async i() {}, *j() {}, async *k() {} });
console.log(class A {}, class extends Map {}, class B extends Array { static z = 1; }, class {}, Math.max);
console.log(class C /* ( */ {}, class D extends (() => Object)() {});
class Foo { constructor() { this.x = 1; } get y() { return 2; } }
class Bar extends Foo { get [Symbol.toStringTag]() { return 'Tagged'; } }
console.log(new Foo(), new Bar(), Foo.prototype, Bar.prototype, new (class {})(), new (class Empty {})());
console.log(Object.create(null), Object.assign(Object.create(null), { a: 1 }), Object.create({ inherited: 1 }));
console.log(Object.create(Object.create(null)), Object.create(new Foo()));
console.log({ get a() { return 1; }, set a(v) {}, get b() { return 1; }, set c(v) {}, d: undefined });
console.log(Object.defineProperty({}, 'hidden', { value: 1, enumerable: false }));
console.log({ [Symbol.toStringTag]: 'own' }, JSON, Math, Reflect, globalThis === global);
console.log((function () { return arguments; })(1, 'b'), [undefined, null], { u: undefined, n: null });
console.log({
  name: 'a fairly long value to force wrapping', description: 'another long value here',
  nested: { list: [1, 2, 3], when: new Date(0) }, more: true,
});
console.log({ long: 'x'.repeat(100), lines: 'first line that is long enough\nsecond line that is also long enough\nthird' });
console.log(Object.fromEntries(Array.from({ length: 30 }, (_, i) => [`key${i}`, i])));

section('arrays');
console.log([], [1, 2, 3], ['a', 'b'], [[1, [2, [3, [4]]]]], [, 1, , , 2, ,], new Array(5));
console.log(Array.from({ length: 7 }, (_, i) => i), Array.from({ length: 120 }, (_, i) => i));
console.log(Array.from({ length: 30 }, (_, i) => 'item' + i), Array.from({ length: 27 }, (_, i) => i * 1000.5));
console.log(Array.from({ length: 101 }, () => 'z'), Array.from({ length: 10 }, (_, i) => ({ id: i, name: `n${i}` })));
console.log(['中文', '日本語', 'abc', 'é', '한국어', 'x', 'yy', 'zzz'], [1n, 2n, 3n, 4n, 5n, 6n, 7n, 100n]);
console.log(Object.assign([1, 2], { extra: 'x', '-1': 'neg' }), Object.assign([, 1], { k: 1 }));
class MyArray extends Array {}
console.log(MyArray.from([1, 2]), new MyArray(), [function named() {}, class K {}], [[[[]]]], [[[{}]]], [[[{ a: 1 }]]]);
console.log([1.5, -2, 3, 4, 5, 6, 7.25], ['a', 1, 2, 3, 4, 5, 6, 'long string value']);
const sparse = []; sparse[4294967293] = 1; console.log(sparse);

section('collections');
console.log(new Map(), new Map([['a', 1], [{ k: 1 }, new Map([[1, 2]])]]), new Set(), new Set([1, 'a', [1]]));
console.log(new Map([['a', { b: { c: { d: 1 } } }]]), new Set(Array.from({ length: 105 }, (_, i) => i)));
console.log(new Map([['a', 1]]).entries(), new Map([['a', 1]]).keys(), new Set([5]).values(), new Set([5]).entries());
console.log([1][Symbol.iterator](), 'ab'[Symbol.iterator](), (function* gen() {})());
console.log(new WeakMap(), new WeakSet(), new WeakRef({ a: 1 }));
class MyMap extends Map {}
class MySet extends Set {}
console.log(new MyMap([[1, 2]]), new MySet([1]), Object.assign(new Map([[1, 2]]), { extra: 1 }));

section('binary');
console.log(new Uint8Array([1, 2, 3]), new Float64Array(2), new BigInt64Array(1), new Uint8Array(0), new Float32Array([0.5, -0]));
console.log(new ArrayBuffer(4), new Uint8Array(120), new SharedArrayBuffer(2));
console.log(new DataView(new ArrayBuffer(2)));
console.log(Buffer.from('hello'), Buffer.alloc(0), Buffer.alloc(60, 1), [Buffer.from('a')], { b: Buffer.from('zz') });

section('built-ins');
console.log(/a\/b/gi, Object.assign(/x/, { p: 1 }), new Date(0), new Date(NaN), new Date(-1e14), new Date(8.64e15), [new Date(1234567890123)]);
console.log(Promise.resolve(4), Promise.resolve({ a: [1] }), new Promise(() => {}), Object.assign(Promise.resolve(), { x: 1 }));
const rejected = Promise.reject(3); rejected.catch(() => {}); console.log(rejected);
console.log(new Proxy({ a: 1 }, {}), new Proxy([1, 2], {}), new Proxy(function f() {}, {}));
const revoked = Proxy.revocable({}, {}); revoked.revoke(); console.log(revoked.proxy);
console.log(new Proxy({ a: 1 }, { get() { throw new Error('trap'); }, ownKeys() { throw new Error('trap'); } }));

section('circular');
const loop = { name: 'loop' }; loop.self = loop; loop.list = [loop, { loop }]; console.log(loop);
const m = new Map(); m.set('m', m); console.log(m);
const x = {}; const y = { x }; x.y = y; console.log({ x, y }, [x]);
const shared = { s: 1 }; console.log({ a: shared, b: shared });

section('errors');
console.log(fakeStack(new Error('boom')));
console.log('prefix', fakeStack(new TypeError('bad')), { e: fakeStack(new RangeError('nested\nmultiline')) });
console.log(fakeStack(Object.assign(new Error('props'), { code: 'E_CODE', errno: -2 })));
console.log(fakeStack(new Error('outer', { cause: fakeStack(new Error('inner')) }), 6));
console.log(fakeStack(new Error('outer', { cause: 'plain' })), fakeStack(new Error('outer', { cause: fakeStack(new Error('same'), 6) }), 6));
console.log(fakeStack(new AggregateError([fakeStack(new Error('one')), 2], 'many')));
class CustomError extends Error { constructor(message) { super(message); this.name = 'Renamed'; } }
class PlainError extends Error {}
console.log(fakeStack(new CustomError('custom')), fakeStack(new PlainError('plain')));
const bare = new Error('no stack'); bare.stack = undefined; console.log(bare, [bare]);
const headline = new Error('headline'); headline.stack = 'Error: headline'; console.log(headline, { headline });
const renamed = fakeStack(new Error('later')); renamed.name = 'Changed'; renamed.message = 'other'; console.log(renamed);
const noProto = fakeStack(new Error('null proto')); Object.setPrototypeOf(noProto, null); console.log(noProto);

section('format specifiers');
console.log('%s|%s|%s|%s|%s|%s', 'a', 1, -0, 5n, Symbol('q'), null);
console.log('%s|%s|%s|%s', undefined, { a: { b: 1 } }, [1, [2]], () => 1);
console.log('%s|%s|%s|%s', new Foo(), new (class T { toString() { return 'custom'; } })(), new Date(0), fakeStack(new Error('in %s'), 1));
console.log('%s|%s|%s', class Q {}, Object.create(null), { toString() { return 'own'; } });
console.log('%d|%d|%d|%d|%d|%d|%d', 42, '42', '0x10', 'x', 5n, Symbol('q'), {});
console.log('%d|%d|%d|%d', -0, null, undefined, [7]);
console.log('%i|%i|%i|%i|%i|%i|%i', 42.9, '42.9px', '0x1f', 'x', 5n, -0.5, {});
console.log('%i|%i|%i', 1e21, '  -12', '123456789012345678901234');
console.log('%f|%f|%f|%f|%f|%f', 1.5, '1.5abc', '.5e1x', 'x', '-Infinityx', Symbol('q'));
console.log('%j|%j|%j|%j|%j', { a: [1] }, 'str', undefined, null, loop);
console.log('%o', { f() {}, a: [1, { b: 2 }] });
console.log('%o|%o', 'str', [1, 2]);
console.log('%O|%O|%O', { a: { b: { c: { d: 1 } } } }, 'str', [1]);
console.log('%c styled %c', 'color: red', '', 'rest');
console.log('%%|%s%%|%x|%', 'a', 'extra');
console.log('100%', 'done', '%s', 5);
console.log('%s %s', 'only one');
console.log('%s', 'a', 'b', { c: 1 }, [2]);
console.log('%%', '%d%%');
console.log('%%');
console.log(5, '%s', 'x');
console.log('é%s中%d', '😀', 1);

section('custom inspect');
const custom = Symbol.for('nodejs.util.inspect.custom');
console.log(util.inspect.custom === custom);
console.log({ [custom]() { return 'CUSTOM'; } }, [{ [custom]() { return { replaced: true }; } }], { a: { [custom]() { return 'two\nlines'; } } });
class Money {
  constructor(n) { this.n = n; }
  [custom](depth, options, inspect) { return `Money<${options.stylize(this.n, 'number')} ${depth} ${inspect(this.n, options)} ${inspect === util.inspect}>`; }
}
console.log(new Money(5), { deep: [new Money(6)] }, util.inspect(new Money(7), { colors: true, extra: 1 }));
console.log({ [custom]() { return this; }, kept: 1 }.kept);

section('inspect options');
const deep = { a: { b: { c: { d: { e: 1 } } } } };
console.log(util.inspect(deep), util.inspect(deep, { depth: 0 }), util.inspect(deep, { depth: null }), util.inspect(deep, false, 1));
console.log(util.inspect(deep, { depth: Infinity }), util.inspect(deep, { compact: false, depth: 9 }), util.inspect(deep, { compact: true, depth: 9 }));
console.log(util.inspect({ a: 1, b: 'x', c: [1, 2, { d: /x/ }], n: null, u: undefined, s: Symbol('q'), f() {}, w: new Date(0), g: 1n }, { colors: true }));
console.log(util.inspect(Array.from({ length: 20 }, (_, i) => i * 3), { colors: true }));
console.log(util.inspect({ b: 1, a: 2, c: { z: 1, y: 2 } }, { sorted: true }), util.inspect({ b: 1, a: 2 }, { sorted: (p, q) => (p < q ? 1 : -1) }));
console.log(util.inspect({ get a() { return { x: 1 }; }, get b() { return 'v'; }, set b(v) {}, get c() { throw new Error('no'); } }, { getters: true }));
console.log(util.inspect({ get a() { return 1; }, get b() { return 2; }, set b(v) {} }, { getters: 'get' }));
console.log(util.inspect(['a', 'b', 'c', 'd'], { maxArrayLength: 2 }), util.inspect([1, 2], { maxArrayLength: 0 }), util.inspect('abcdef', { maxStringLength: 3 }));
console.log(util.inspect(new Map([[1, 2], [3, 4]]), { maxArrayLength: 1 }), util.inspect(new Set([1, 2, 3]), { maxArrayLength: 1 }));
console.log(util.inspect([1, [2, 3]], { showHidden: true }), util.inspect(new Foo(), { showHidden: true }), util.inspect(new Uint8Array(2), { showHidden: true }));
console.log(util.inspect(new Proxy({ a: 1 }, { get() {} }), { showProxy: true }), util.inspect(new Map([[1, 2]]), { showHidden: true }));
console.log(util.inspect([1234567, 1234.5678, -1234567n, 123, 0.1234567], { numericSeparator: true }));
console.log(util.inspect({ a: 'x'.repeat(30), b: 'y'.repeat(30), c: 'z'.repeat(30) }, { breakLength: Infinity }), util.inspect({ a: 1, b: 2 }, { breakLength: 3 }));
console.log(util.inspect({ a: 'x'.repeat(50), b: ['y'.repeat(50)] }, { compact: true, breakLength: 40 }));
console.log(util.inspect({ [custom]() { return 'no'; } }, { customInspect: false }));
const weakKey = { k: 1 };
console.log(util.inspect(new WeakSet([weakKey]), { showHidden: true }), util.inspect(new WeakMap([[weakKey, 1]]), { showHidden: true }));

section('util.format');
console.log(util.format('%s', 'a') === 'a', util.format('%s:%i', 'k', 1.9), util.format(1, 2, '3'), JSON.stringify(util.format()));
console.log(util.formatWithOptions({ compact: false }, 'x %O', { a: 1 }), util.formatWithOptions({ colors: true }, '%O %s', 5, 6));
try { util.formatWithOptions(1, 'x'); } catch (e) { console.log(e.name, e.code); }

section('exceptions propagate');
for (const run of [
  () => console.log({ [custom]() { throw new Error('from custom'); } }),
  () => console.log('%s', { toString() { throw new Error('from toString'); } }),
  () => console.log('%j', { toJSON() { throw new Error('from toJSON'); } }),
  () => console.log('%d', Object.create(null)),
]) {
  try { run(); } catch (e) { console.log(e.name); }
}

section('dir');
console.dir(deep, { depth: 0 });
console.dir({ [custom]() { return 'no'; }, a: 1 });
console.dir('text');
console.info({ info: [1] }); console.debug('%s', 'debug');
