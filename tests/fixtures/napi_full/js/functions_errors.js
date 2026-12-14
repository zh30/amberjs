run(async () => {
  // call_function / new_instance
  eq(addon.callFunction((a, b) => a + b, 2, 3), 5);
  eq(addon.callFunction(function () { return this === undefined || this === globalThis; }), true);
  eq(addon.callWithThis(function (x) { return this.base + x; }, { base: 40 }, 2), 42);
  throws(() => addon.callFunction(() => { throw new RangeError('from js'); }), RangeError, /from js/, 'JS exception propagates');
  throws(() => addon.callFunction(42), Error, /Invalid argument/, 'call non-function');
  const tc = addon.tryCall(() => { throw new Error('caught natively'); });
  eq(tc.ok, false); eq(tc.error.message, 'caught natively');
  deq(addon.tryCall(() => 7), { ok: true, value: 7 });
  class P { constructor(a, b) { this.sum = a + b; } }
  const p = addon.newInstance(P, 3, 4);
  ok(p instanceof P, 'new_instance prototype'); eq(p.sum, 7);
  eq(addon.newInstance(Date, 0).getTime(), 0);
  throws(() => addon.newInstance(class { constructor() { throw new TypeError('ctor boom'); } }), TypeError, /ctor boom/);

  // create_function with data, names and cb_info
  const add5 = addon.makeAdder(5);
  eq(add5(10), 15); eq(addon.makeAdder(-1)(1), 0); eq(add5.name, 'adder'); eq(typeof add5, 'function');
  deq(addon.argInfo(1, 2, 3, 4, 5), [5, 2]); deq(addon.argInfo(), [0, undefined]); deq(addon.argInfo(9), [1, undefined]);
  eq(addon.isConstructCall(), false); eq(new addon.isConstructCall() instanceof Object, true);
  const holder = { f: addon.returnThis };
  eq(holder.f(), holder, 'this binding');
  // Re-entrancy: native -> JS -> native -> JS
  const nested = (n) => (n <= 0 ? 0 : n + addon.recurse(nested, n - 1));
  eq(addon.recurse(nested, 20), 210);
  eq(addon.runScript('1 + 2'), 3); eq(addon.runScript('({a: 1}).a'), 1);
  throws(() => addon.runScript('throw new SyntaxError("script boom")'), SyntaxError, /script boom/);
  throws(() => addon.runScript('let ='), SyntaxError, undefined, 'parse error');
  eq(addon.runScriptStatus(5), 3, 'string_expected'); eq(addon.runScriptStatus('1'), 0);

  // errors thrown from native code
  let e = throws(addon.throwError, Error, /native error/); eq(e.code, 'ERR_AMBER_TEST'); eq(e.name, 'Error');
  e = throws(addon.throwErrorNoCode, Error, /no code/); eq(e.code, undefined);
  e = throws(addon.throwTypeError, TypeError, /native type error/); eq(e.code, 'ERR_AMBER_TYPE');
  e = throws(addon.throwRangeError, RangeError, /native range error/); eq(e.code, 'ERR_AMBER_RANGE');
  e = throws(addon.throwSyntaxError, SyntaxError, /native syntax error/); eq(e.code, 'ERR_AMBER_SYNTAX');
  const thrown = (() => { try { addon.throwValue({ custom: 1 }); } catch (x) { return x; } })();
  eq(thrown.custom, 1, 'napi_throw arbitrary value');
  eq((() => { try { addon.throwValue('str'); } catch (x) { return x; } })(), 'str');
  const kinds = [Error, TypeError, RangeError, SyntaxError];
  kinds.forEach((K, i) => {
    const err = addon.createErrorKind(i, 'ERR_X' + i, 'msg' + i);
    ok(err instanceof K, 'error kind ' + i); eq(err.code, 'ERR_X' + i); eq(err.message, 'msg' + i);
    ok(typeof err.stack === 'string', 'error has stack');
  });
  eq(addon.createErrorKind(0, undefined, 'nocode').code, undefined);
  throws(() => addon.createErrorKind(0, 1, 'bad code'), Error, /string was expected/, 'code must be a string');
  throws(() => addon.createErrorKind(0, 'c', 5), Error, /string was expected/, 'message must be a string');
  eq(addon.isError(new TypeError('x')), true); eq(addon.isError({ message: 'x' }), false);
  deq(addon.pendingLifecycle(), [true, 'pending-one', false]);
  eq(addon.callWhilePending(() => 1), 10, 'napi_pending_exception');
  const info = addon.lastErrorInfo('not a number');
  eq(info[0], 6); eq(info[1], 'A number was expected'); eq(info[2], 6);
  eq(addon.lastErrorInfo(5)[0], 0);

  // handle scopes
  eq(addon.manyHandles(50000), (50000 * 49999) / 2);
  eq(addon.escapeObject().tag, 'escaped');
  for (let i = 0; i < 1000; i++) eq(addon.escapeObject().tag, 'escaped');
  eq(addon.escapeTwice(), 12, 'escape_called_twice'); eq(addon.scopeMismatch(), 13, 'handle_scope_mismatch');

  // references
  const strongTarget = { tag: 'strong' };
  addon.refCreate(strongTarget, 1);
  eq(addon.refValue(), strongTarget); eq(addon.refRef(), 2); eq(addon.refUnref(), 1); eq(addon.refUnref(), 0);
  eq(addon.refValue(), strongTarget, 'weak ref still resolves while object alive');
  eq(addon.refRef(), 1, 'weak -> strong'); eq(addon.refUnrefStatus(), 0); eq(addon.refUnrefStatus(), 9, 'unref at 0 fails');
  addon.refDelete();
  (function () { addon.refCreate({ tag: 'ephemeral' }, 0); })();
  await waitFor(() => addon.refValue() === undefined, 'weak reference cleared after GC');
  addon.refDelete();
  (function () { addon.refCreate({ tag: 'kept' }, 1); })();
  for (let i = 0; i < 3; i++) { gc(); await sleep(10); }
  eq(addon.refValue().tag, 'kept', 'strong reference survives GC');
  addon.refDelete();
  eq(addon.refPrimitiveStatus('str'), 1, 'weak primitive reference rejected');

  // finalizers
  (function () { addon.addFinalizer({}); addon.addFinalizer({}); addon.addFinalizer({}); })();
  addon.postFinalizer();
  await waitFor(() => { const [f, post] = addon.finalizerCounts(); return f >= 3 && post === 5; }, 'finalizers');

  // instance data, versions, misc
  eq(addon.nextInstanceCounter(), 1); eq(addon.nextInstanceCounter(), 2);
  const v = addon.versions(); eq(v[0], 8); eq(v[1], 20); eq(v[2], 'node');
  ok(/^file:\/\/.*functions_errors\.node$/.test(addon.moduleFile()), 'module file name ' + addon.moduleFile());
  eq(addon.adjustMemory(), true);
  deq(addon.cleanupHookStatuses(), [0, 0]);
  eq(addon.uvLoopStatus(), 9, 'uv loop is not available');
});
