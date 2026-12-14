run(async () => {
  // typeof
  const types = [
    [undefined, 'undefined'], [null, 'null'], [true, 'boolean'], [1.5, 'number'], ['s', 'string'],
    [Symbol('x'), 'symbol'], [{}, 'object'], [[], 'object'], [() => 1, 'function'], [1n, 'bigint'],
    [new Date(), 'object'],
  ];
  for (const [v, name] of types) eq(addon.typeOf(v), name, 'typeOf ' + name);
  eq(addon.typeOf(addon.makeExternal()), 'external', 'typeOf external');

  // numbers
  eq(addon.roundInt32(42), 42); eq(addon.roundInt32(-5), -5); eq(addon.roundInt32(3.9), 3);
  eq(addon.roundInt32(2 ** 31), -2147483648, 'int32 wraps'); eq(addon.roundInt32(NaN), 0);
  eq(addon.roundInt32(Infinity), 0); eq(addon.roundInt32(1e10), 1410065408);
  eq(addon.roundUint32(-1), 4294967295); eq(addon.roundUint32(3.7), 3); eq(addon.roundUint32(2 ** 32 + 5), 5);
  eq(addon.roundInt64(2 ** 40), 2 ** 40); eq(addon.roundInt64(-1.9), -1); eq(addon.roundInt64(NaN), 0);
  eq(addon.roundInt64(-Infinity), 0); eq(addon.roundInt64(2 ** 53), 2 ** 53);
  eq(addon.roundDouble(1.5), 1.5); eq(addon.roundDouble(-0), -0); eq(addon.roundDouble(NaN), NaN);
  eq(addon.roundDouble(Infinity), Infinity);
  eq(addon.statusOfGet('x', 'double'), 6, 'number_expected'); eq(addon.statusOfGet('x', 'int32'), 6);
  eq(addon.statusOfGet(1, 'bool'), 7, 'boolean_expected'); eq(addon.statusOfGet(1, 'string'), 3, 'string_expected');
  eq(addon.statusOfGet(1, 'bigint'), 17, 'bigint_expected'); eq(addon.statusOfGet({}, 'date'), 18, 'date_expected');
  eq(addon.statusOfGet({}, 'array'), 8, 'array_expected'); eq(addon.statusOfGet(1, 'double'), 0);
  eq(addon.notBool(true), false); eq(addon.notBool(false), true);
  const singles = addon.getSingletons();
  eq(singles[0], undefined); eq(singles[1], null); eq(singles[2], true); eq(singles[3], false);
  eq(singles[4], globalThis, 'global');

  // strings
  const sample = 'héllo 🌍 世界';
  eq(addon.echoUtf8(sample), sample); eq(addon.echoUtf8(''), '');
  eq(addon.utf8Length('héllo 🌍'), unescape(encodeURIComponent('héllo 🌍')).length);
  deq(addon.utf8Truncated('héllo', 4), [3, 'hé']);
  deq(addon.utf8Truncated('héllo', 3), [1, 'h'], 'no partial utf8 sequence');
  deq(addon.utf8Truncated('héllo', 1), [0, '']);
  eq(addon.echoLatin1('caf\u00e9'), 'caf\u00e9'); eq(addon.echoUtf16('a\u{1F30D}\u4e16'), 'a\u{1F30D}\u4e16');
  eq(addon.propertyKey(), 'keyed');

  // bigint
  deq(addon.bigintInt64(123n), { value: '123n', lossless: true });
  deq(addon.bigintInt64(-5n), { value: '-5n', lossless: true });
  const big = addon.bigintInt64(2n ** 70n);
  eq(big.lossless, false); eq(big.value, 0n);
  deq(addon.bigintUint64(2n ** 64n - 1n), { value: `${2n ** 64n - 1n}n`, lossless: true });
  eq(addon.bigintUint64(-1n).lossless, false);
  deq(addon.bigintToWords(2n ** 64n + 5n), [0, 2, 5n, 1n]);
  deq(addon.bigintToWords(-(2n ** 65n)), [1, 2, 0n, 2n]);
  eq(addon.bigintFromWords(0, 5n, 1n), 2n ** 64n + 5n); eq(addon.bigintFromWords(1, 5n, 1n), -(2n ** 64n + 5n));

  // date / symbol
  const d = addon.makeDate(1e12);
  ok(d instanceof Date, 'Date instance'); eq(d.getTime(), 1e12);
  eq(addon.dateValue(new Date(1234)), 1234); eq(addon.isDate(new Date()), true); eq(addon.isDate({}), false);
  eq(addon.makeSymbol('desc').toString(), 'Symbol(desc)'); eq(addon.makeSymbol().description, undefined);
  eq(addon.symbolFor(), Symbol.for('amber.shared'));

  // coercion / equality
  eq(addon.coerce('5', 'number'), 5); eq(addon.coerce(0, 'bool'), false); eq(addon.coerce(12, 'string'), '12');
  ok(addon.coerce('s', 'object') instanceof String, 'coerce object');
  throws(() => addon.coerce(Symbol('x'), 'number'), TypeError, undefined, 'symbol->number');
  eq(addon.strictEquals(1, 1), true); eq(addon.strictEquals(1, '1'), false); eq(addon.strictEquals(NaN, NaN), false);

  // objects / arrays
  const o = addon.makeObject();
  eq(Object.getPrototypeOf(o), Object.prototype);
  eq(addon.setProp(o, 'a', 1), o); eq(addon.getProp(o, 'a'), 1); eq(addon.hasProp(o, 'a'), true);
  eq(addon.hasProp({}, 'toString'), true); eq(addon.hasOwn({}, 'toString'), false); eq(addon.hasOwn(o, 'a'), true);
  eq(addon.deleteProp(o, 'a'), true); eq(addon.hasProp(o, 'a'), false);
  const frozen = Object.freeze({ k: 1 });
  eq(addon.deleteProp(frozen, 'k'), false, 'delete on frozen object');
  const sym = Symbol('s');
  addon.setProp(o, sym, 'symval'); eq(o[sym], 'symval');
  throws(() => addon.getProp({ get x() { throw new RangeError('boom'); } }, 'x'), RangeError, /boom/, 'getter throws');
  throws(() => addon.hasOwn(o, 1), Error, /string or symbol/, 'name expected');
  deq(addon.namedRoundtrip({}), [true, 7]);
  deq(addon.elementOps([1]), [true, true, 'x', true, false]);
  const arr = addon.makeArray(3); eq(arr.length, 3); eq(addon.arrayLength(arr), 3);
  eq(addon.arrayLength(addon.makeArray()), 0); eq(addon.isArray([]), true); eq(addon.isArray({}), false);
  const proto = { inh: 1 }; const child = Object.create(proto); child.a = 1;
  deq(addon.propertyNames(child), ['a', 'inh']); deq(addon.propertyNames([5, 6]), ['0', '1']);
  const keysObj = { a: 1, 5: 3, [sym]: 2 };
  Object.defineProperty(keysObj, 'h', { value: 1, enumerable: false });
  const k0 = addon.allPropertyNames(keysObj, 1, 0, 0);
  deq(k0.map((k) => (typeof k === 'symbol' ? 'sym' : typeof k + ':' + String(k))), ['number:5', 'string:a', 'string:h', 'sym']);
  deq(addon.allPropertyNames(keysObj, 1, 0, 1).filter((k) => typeof k === 'string'), ['5', 'a', 'h']);
  deq(addon.allPropertyNames(keysObj, 1, 2 | 16, 1), ['5', 'a'], 'enumerable + skip symbols');
  deq(addon.allPropertyNames(keysObj, 1, 8, 0), [sym], 'skip strings');
  eq(addon.allPropertyNames(child, 0, 2, 1).includes('inh'), true, 'include prototypes');
  eq(addon.allPropertyNames(child, 1, 2, 1).includes('inh'), false, 'own only');
  eq(addon.getPrototype(child), proto); eq(addon.getPrototype([]), Array.prototype);
  const f = addon.freeze({ a: 1 }); ok(Object.isFrozen(f), 'frozen'); ok(Object.isSealed(addon.seal({ b: 1 })), 'sealed');
  eq(addon.instanceOf([], Array), true); eq(addon.instanceOf({}, Array), false);
  const ie = throws(() => addon.instanceOf({}, {}), TypeError, /Constructor must be a function/);
  eq(ie.code, 'ERR_NAPI_CONS_FUNCTION');

  // define_properties
  const dp = addon.defineProps({});
  eq(dp.fixed, 'fixed');
  const fixedDesc = Object.getOwnPropertyDescriptor(dp, 'fixed');
  deq([fixedDesc.writable, fixedDesc.enumerable, fixedDesc.configurable], [false, true, false]);
  const hiddenDesc = Object.getOwnPropertyDescriptor(dp, 'hidden');
  deq([hiddenDesc.writable, hiddenDesc.enumerable, hiddenDesc.configurable], [true, false, false]);
  eq(dp.triple(4), 12); eq(dp.store, 5); dp.store = 9; eq(dp.store, 9);
  deq(Object.keys(dp), ['fixed', 'store']);

  // type tags
  const tagged = addon.tagObject({}, 0);
  eq(addon.checkTag(tagged, 0), true); eq(addon.checkTag(tagged, 1), false); eq(addon.checkTag({}, 0), false);
  eq(addon.tagTwiceStatus({}), 1, 'second type tag is invalid_arg');

  // class + wrap
  const { Counter } = addon;
  eq(Counter.name, 'Counter'); eq(Counter.KIND, 'counter');
  const c = new Counter(5);
  eq(c.increment(3).increment().value, 9); c.value = 100; eq(c.value, 100);
  deq(Object.keys(Counter.prototype), ['value']);
  throws(() => Counter(), TypeError, /without 'new'/);
  throws(() => Counter.prototype.increment.call({}), Error, /invalid argument/i, 'unwrap of foreign object');
  eq(Counter.unwrapStatus({}), 1); eq(Counter.unwrapStatus(5), 2, 'object_expected');
  class Sub extends Counter { constructor() { super(10); } bump() { return this.increment(5).value; } }
  const sub = new Sub();
  ok(sub instanceof Counter && sub instanceof Sub, 'subclass instance'); eq(sub.bump(), 15);
  const detached = new Counter(1);
  const liveBefore = Counter.stats().live;
  Counter.detach(detached);
  eq(Counter.unwrapStatus(detached), 1, 'unwrap after remove_wrap'); eq(Counter.stats().live, liveBefore - 1);

  // GC-driven finalizers run on the JS thread
  const before = Counter.stats();
  (function () { for (let i = 0; i < 5; i++) new Counter(i); })();
  (function () { addon.makeExternal(); addon.makeExternal(); })();
  await waitFor(() => Counter.stats().finalized >= before.finalized + 5, 'Counter finalizers');
  await waitFor(() => addon.externalFinalizedCount() >= 2, 'external finalizers');
  eq(addon.externalValue(addon.makeExternal()), 1234);
});
