run(async () => {
  // ArrayBuffer
  const ab = addon.createArrayBuffer(8);
  ok(ab instanceof ArrayBuffer, 'ArrayBuffer instance'); eq(ab.byteLength, 8);
  deq(Array.from(new Uint8Array(ab)), [1, 2, 3, 4, 5, 6, 7, 8]);
  deq(addon.arrayBufferInfo(ab), [8, 36]);
  new Uint8Array(ab)[0] = 100; deq(addon.arrayBufferInfo(ab), [8, 135], 'native sees JS writes');
  addon.fillArrayBuffer(ab, 7); deq(Array.from(new Uint8Array(ab)), new Array(8).fill(7), 'JS sees native writes');
  deq(addon.arrayBufferInfo(new ArrayBuffer(0)), [0, 0]);
  eq(addon.isKind(ab, 'arraybuffer'), true); eq(addon.isKind({}, 'arraybuffer'), false);
  eq(addon.isKind(new Uint8Array(1), 'arraybuffer'), false);
  throws(() => addon.arrayBufferInfo({}), Error, /Invalid argument/);

  // TypedArray: every element type
  const names = ['Int8Array', 'Uint8Array', 'Uint8ClampedArray', 'Int16Array', 'Uint16Array', 'Int32Array',
    'Uint32Array', 'Float32Array', 'Float64Array', 'BigInt64Array', 'BigUint64Array'];
  const sizes = [1, 1, 1, 2, 2, 4, 4, 4, 8, 8, 8];
  const base = new ArrayBuffer(64);
  names.forEach((name, type) => {
    const ta = addon.createTypedArray(type, 2, base, 8);
    ok(ta instanceof globalThis[name], 'created ' + name);
    const meta = addon.typedArrayInfo(ta);
    eq(meta.type, type, name + ' type'); eq(meta.length, 2, name + ' length'); eq(meta.byteOffset, 8, name + ' offset');
    eq(meta.buffer, base, name + ' buffer identity'); eq(meta.dataOffsetMatches, true, name + ' data pointer');
    eq(ta.byteLength, 2 * sizes[type], name + ' byteLength');
    const own = new globalThis[name](3);
    eq(addon.typedArrayInfo(own).type, type, name + ' info of JS-created array');
  });
  eq(addon.isKind(new Int16Array(2), 'typedarray'), true); eq(addon.isKind(new DataView(base), 'typedarray'), false);
  eq(addon.isKind(new Uint8Array(1), 'buffer'), true, 'is_buffer accepts typed array views');
  eq(addon.isKind(new DataView(base), 'buffer'), true); eq(addon.isKind(base, 'buffer'), false);
  const shared = addon.createTypedArray(5, 4, base, 0);
  shared[1] = -2; eq(new Int32Array(base)[1], -2, 'typed array shares memory');
  let rerr = throws(() => addon.createTypedArray(3, 2, base, 1), RangeError, /multiple of 2/, 'misaligned offset');
  eq(rerr.code, 'ERR_NAPI_INVALID_TYPEDARRAY_ALIGNMENT');
  rerr = throws(() => addon.createTypedArray(1, 100, base, 0), RangeError, /Invalid typed array length/);
  eq(rerr.code, 'ERR_NAPI_INVALID_TYPEDARRAY_LENGTH');
  throws(() => addon.createTypedArray(1, 1, {}, 0), Error, /Invalid argument/, 'non-arraybuffer');

  // DataView
  const dv = addon.createDataView(8, base, 16);
  ok(dv instanceof DataView, 'DataView instance'); eq(dv.byteLength, 8); eq(dv.byteOffset, 16);
  const dvi = addon.dataViewInfo(dv);
  eq(dvi.byteLength, 8); eq(dvi.byteOffset, 16); eq(dvi.buffer, base);
  eq(addon.isKind(dv, 'dataview'), true); eq(addon.isKind(new Uint8Array(1), 'dataview'), false);
  rerr = throws(() => addon.createDataView(100, base, 0), RangeError, /byte_offset \+ byte_length/);
  eq(rerr.code, 'ERR_NAPI_INVALID_DATAVIEW_ARGS');

  // detach
  const det = new ArrayBuffer(16);
  eq(addon.isKind(det, 'detached'), false);
  addon.detach(det);
  eq(det.byteLength, 0, 'detached length'); eq(addon.isKind(det, 'detached'), true);
  eq(addon.detachStatus({}), 19, 'arraybuffer_expected');

  // external memory
  (function () {
    const ext = addon.externalArrayBuffer();
    eq(ext.byteLength, 8); deq(Array.from(new Uint8Array(ext)), [10, 20, 30, 40, 50, 60, 70, 80]);
    addon.setExternalByte(0, 11); eq(new Uint8Array(ext)[0], 11, 'external memory is shared');
  })();
  (function () {
    const eb = addon.externalBuffer();
    eq(eb.length, 15); eq(eb.toString(), 'external-buffer');
    for (let i = 0; i < 4; i++) addon.externalBuffer();
  })();
  await waitFor(() => { const [a, b] = addon.externalCounts(); return a >= 1 && b >= 5; }, 'external buffer finalizers');

  // Buffer
  const b = addon.createBuffer(30);
  eq(Buffer.isBuffer(b), true); eq(b.length, 30); eq(b.toString().slice(0, 5), 'abcde'); eq(b.toString().length, 30);
  eq(b.toString('hex').slice(0, 6), '616263');
  deq(addon.bufferInfo(b), [30, [...b].reduce((s, x) => s + x, 0)]);
  eq(addon.createBuffer(0).length, 0);
  const copied = addon.createBufferCopy();
  eq(copied.toString(), 'Copied buffer'); eq(Buffer.isBuffer(copied), true);
  const mine = Buffer.from('hello amber');
  eq(addon.uppercaseInPlace(mine), mine); eq(mine.toString(), 'HELLO AMBER', 'native mutation visible to JS');
  deq(addon.bufferInfo(new Uint8Array([1, 2, 3])), [3, 6]);
  throws(() => addon.bufferInfo({}), Error, /Invalid argument/);
});
