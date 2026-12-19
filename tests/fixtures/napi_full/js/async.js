run(async () => {
  // promises
  const settled = addon.promiseSettled(true, { v: 1 });
  eq(addon.isPromise(settled), true); ok(settled instanceof Promise, 'real Promise');
  deq(await settled, { v: 1 });
  let rejected;
  try { await addon.promiseSettled(false, new RangeError('nope')); } catch (e) { rejected = e; }
  ok(rejected instanceof RangeError, 'rejection value preserved'); eq(rejected.message, 'nope');
  eq(addon.isPromise({ then() {} }), false, 'thenable is not a promise'); eq(addon.isPromise(1), false);
  eq(addon.isPromise(Promise.resolve()), true);
  const late = addon.makeDeferred();
  let seen = null; late.then((v) => { seen = v; });
  await sleep(10); eq(seen, null, 'pending until resolved');
  addon.settleDeferred(true, 'later'); await sleep(5); eq(seen, 'later');
  const late2 = addon.makeDeferred();
  addon.settleDeferred(false, 'bad');
  try { await late2; ok(false, 'should reject'); } catch (e) { eq(e, 'bad'); }

  // async work: callback and promise forms, executed off the JS thread
  const viaCb = await new Promise((res, rej) => addon.computeCallback(1000, (err, r) => (err ? rej(err) : res(r))));
  eq(viaCb.sum, 500500); eq(viaCb.offThread, true, 'execute runs on a worker thread'); eq(viaCb.status, 0);
  const viaPromise = await addon.computePromise(10, false);
  eq(viaPromise.sum, 55);
  let failure;
  try { await addon.computePromise(10, true); } catch (e) { failure = e; }
  ok(failure instanceof Error, 'rejects with Error'); eq(failure.message, 'compute failed');
  const many = await Promise.all(Array.from({ length: 20 }, (_, i) => addon.computePromise(i + 1, false)));
  deq(many.map((m) => m.sum), Array.from({ length: 20 }, (_, i) => ((i + 1) * (i + 2)) / 2));
  const t0 = Date.now();
  await addon.computePromise(1, false);
  ok(Date.now() - t0 < 1000, 'async work does not wait for the poll timer');

  // cancellation
  const cancel = addon.computeCancel(12);
  eq(cancel.cancelStatus, 0, 'queued work can be cancelled');
  const outcomes = await Promise.allSettled(cancel.promises);
  eq(outcomes.filter((o) => o.status === 'rejected').length, 1, 'exactly one cancelled');
  eq(outcomes[11].status, 'rejected'); eq(outcomes[11].reason.message, 'cancelled');
  eq(outcomes.filter((o) => o.status === 'fulfilled').length, 11);
  eq(addon.doubleCancel(), 9, 'cancel of unqueued work is generic_failure');

  // thread-safe functions
  const got = [];
  await addon.tsfnProduce((v, ctx) => got.push([v, ctx]), 50, 0);
  eq(got.length, 50); deq(got.map((g) => g[0]), Array.from({ length: 50 }, (_, i) => i));
  eq(got[0][1], 'tsfn-context', 'context pointer delivered to call_js_cb');
  const gotBlocking = [];
  await addon.tsfnProduce((v) => gotBlocking.push(v), 40, 1);
  deq(gotBlocking, Array.from({ length: 40 }, (_, i) => i), 'blocking producer with queue size 1 loses nothing');
  let defaults = 0;
  addon.tsfnDefaultCall(() => { defaults++; });
  await waitFor(() => defaults === 2, 'default call_js_cb');
  deq(addon.tsfnQueueFull(() => {}), [0, 15, 0, 0, 1, true], 'queue_full, then invalid_arg after the last release (as Node)');
  addon.tsfnUnref(() => {});

  // async context
  const recv = { tag: 'recv' };
  eq(addon.makeCallback(recv, function (x) { return this.tag + x; }, '!'), 'recv!');
  eq(addon.makeCallback(globalThis, (x) => x * 2, 21), 42);
  throws(() => addon.makeCallback(recv, () => { throw new TypeError('inside'); }, 0), TypeError, /inside/);
  eq(addon.callbackScope(() => 'scoped'), 'scoped');
  let order = [];
  Promise.resolve().then(() => order.push('micro'));
  order.push('sync');
  await sleep(1);
  deq(order, ['sync', 'micro']);
});
