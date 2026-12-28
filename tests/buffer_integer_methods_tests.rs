//! CLI Buffer fixed-width accessors and utf16le encoding (node-03).
use amberjs::runtime_minimal::MinimalRuntime;
use serial_test::serial;

fn runtime() -> MinimalRuntime {
    MinimalRuntime::new().expect("Failed to create runtime")
}

fn run(code: &str) -> String {
    runtime()
        .execute_code(code)
        .unwrap_or_else(|err| panic!("Execution failed: {err}"))
        .trim()
        .to_string()
}

#[test]
#[serial]
fn write_and_read_uint_le_be_roundtrip() {
    let out = run(r#"
        const buf = Buffer.alloc(16);
        const n8 = buf.writeUInt8(0xab, 0);
        const n16le = buf.writeUInt16LE(0x1234, 1);
        const n16be = buf.writeUInt16BE(0x1234, 3);
        const n32le = buf.writeUInt32LE(0x89abcdef, 5);
        const n32be = buf.writeUInt32BE(0x89abcdef, 9);
        const req = require('buffer').Buffer.alloc(4);
        req.writeUint32LE(0x01020304, 0);
        [
          n8, n16le, n16be, n32le, n32be,
          buf.readUInt8(0),
          buf.readUInt16LE(1), buf.readUInt16BE(1),
          buf.readUInt16BE(3),
          buf.readUInt32LE(5), buf.readUInt32BE(5),
          buf.readUInt32BE(9),
          buf.readUint32LE(5) === buf.readUInt32LE(5),
          req.readUInt32LE(0),
          typeof Buffer.prototype.writeUInt32LE
        ].join('|');
        "#);
    assert_eq!(
        out,
        "1|3|5|9|13|171|4660|13330|4660|2309737967|4023233417|2309737967|true|16909060|function"
    );
}

#[test]
#[serial]
fn signed_bigint_float_and_variable_width() {
    let out = run(r#"
        const buf = Buffer.alloc(24);
        buf.writeInt8(-2, 0);
        buf.writeInt16LE(-2, 1);
        buf.writeInt32BE(-2, 3);
        buf.writeUIntLE(0xabcdef, 7, 3);
        buf.writeIntBE(-2, 10, 3);
        buf.writeBigUInt64LE(0x0102030405060708n, 13);
        const f = Buffer.alloc(8);
        f.writeFloatLE(1.5, 0);
        f.writeDoubleBE(Math.PI, 0);
        const d = Buffer.alloc(8);
        d.writeDoubleLE(Math.PI, 0);
        [
          buf.readInt8(0),
          buf.readInt16LE(1),
          buf.readInt32BE(3),
          buf.readUIntLE(7, 3),
          buf.readUIntBE(7, 3),
          buf.readIntBE(10, 3),
          buf.readBigUInt64LE(13).toString(),
          buf.readBigUInt64BE(13).toString(),
          Buffer.alloc(4).writeFloatBE(1.5, 0),
          (() => { const x = Buffer.alloc(4); x.writeFloatLE(1.5, 0); return x.readFloatLE(0); })(),
          d.readDoubleLE(0),
          f.readDoubleBE(0)
        ].join('|');
        "#);
    assert_eq!(
        out,
        "-2|-2|-2|11259375|15715755|-2|72623859790382856|578437695752307201|4|1.5|3.141592653589793|3.141592653589793"
    );
}

#[test]
#[serial]
fn out_of_range_and_invalid_offset_throw() {
    let out = run(r#"
        const buf = Buffer.alloc(8);
        function code(fn) {
          try { fn(); return 'ok'; }
          catch (e) { return (e.code || e.name) + ':' + e.name; }
        }
        [
          code(() => buf.readUInt32LE(5)),
          code(() => buf.writeUInt8(256, 0)),
          code(() => buf.writeUInt8(-1, 0)),
          code(() => Buffer.alloc(0).readUInt8(0)),
          code(() => buf.readUInt32LE('0')),
          code(() => buf.readUIntLE(0, 0)),
          code(() => buf.writeBigUInt64LE(1, 0)),
          code(() => buf.readUInt8(0.5))
        ].join('|');
        "#);
    assert_eq!(
        out,
        "ERR_OUT_OF_RANGE:RangeError|ERR_OUT_OF_RANGE:RangeError|ERR_OUT_OF_RANGE:RangeError|ERR_BUFFER_OUT_OF_BOUNDS:RangeError|ERR_INVALID_ARG_TYPE:TypeError|ERR_OUT_OF_RANGE:RangeError|ERR_INVALID_ARG_TYPE:TypeError|ERR_OUT_OF_RANGE:RangeError"
    );
}

#[test]
#[serial]
fn utf16le_encode_decode_and_byte_length() {
    let out = run(r#"
        const encoded = Buffer.from('Hi', 'utf16le');
        const ucs = Buffer.from('Hi', 'ucs2');
        const written = Buffer.alloc(6);
        const n = written.write('Hi', 0, 'utf16le');
        const odd = Buffer.from([0x48, 0x00, 0x69]).toString('utf16le');
        [
          encoded.toString('hex'),
          encoded.toString('utf16le'),
          encoded.toString('ucs2'),
          ucs.toString('hex'),
          Buffer.byteLength('Hi', 'utf16le'),
          Buffer.byteLength('Hi', 'utf-16le'),
          n,
          written.toString('hex'),
          odd,
          Buffer.from('Hi', 'utf-16le').toString('hex')
        ].join('|');
        "#);
    assert_eq!(out, "48006900|Hi|Hi|48006900|4|4|4|480069000000|H|48006900");
}
