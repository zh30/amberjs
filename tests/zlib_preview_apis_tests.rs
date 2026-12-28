//! Preview Node zlib APIs: constants, brotli, and create* streams (node-04).
//! These stay outside the G21 / G48 / G58 Stable contracts.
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
fn zlib_constants_match_node_flush_values_axios_reads_at_load() {
    let output = run(r#"
        const zlib = require('zlib');
        const c = zlib.constants;
        [
          typeof c,
          c.Z_SYNC_FLUSH,
          c.Z_FINISH,
          c.BROTLI_OPERATION_FLUSH,
          c.BROTLI_OPERATION_FINISH,
          zlib.Z_SYNC_FLUSH,
          require('node:zlib').constants.Z_SYNC_FLUSH
        ].join('|');
        "#);
    assert_eq!(output, "object|2|4|1|2|2|2");
}

#[test]
#[serial]
fn brotli_sync_round_trip_returns_buffer() {
    let output = run(r#"
        const zlib = require('zlib');
        const input = 'Amber brotli preview round trip';
        const compressed = zlib.brotliCompressSync(input);
        const decompressed = zlib.brotliDecompressSync(compressed);
        [
          typeof zlib.brotliCompressSync,
          typeof zlib.createBrotliDecompress,
          Buffer.isBuffer(compressed),
          compressed.length > 0,
          decompressed.toString('utf8') === input
        ].join('|');
        "#);
    assert_eq!(output, "function|function|true|true|true");
}

#[test]
#[serial]
fn brotli_async_callback_round_trip() {
    let output = run(r#"
        const zlib = require('zlib');
        const input = 'Amber async brotli';
        new Promise((resolve, reject) => {
          zlib.brotliCompress(input, (err, compressed) => {
            if (err) return reject(err);
            zlib.brotliDecompress(compressed, (err2, out) => {
              if (err2) return reject(err2);
              resolve(Buffer.isBuffer(out) && out.toString('utf8') === input);
            });
          });
        });
        "#);
    assert_eq!(output, "true");
}

#[test]
#[serial]
fn create_gzip_and_create_gunzip_round_trip() {
    let output = run(r#"
        const zlib = require('zlib');
        const input = 'Amber createGzip stream';
        new Promise((resolve, reject) => {
          const gzip = zlib.createGzip();
          const chunks = [];
          gzip.on('data', (c) => chunks.push(c));
          gzip.on('error', reject);
          gzip.on('end', () => {
            const compressed = Buffer.concat(chunks);
            const gunzip = zlib.createGunzip();
            const out = [];
            gunzip.on('data', (c) => out.push(c));
            gunzip.on('error', reject);
            gunzip.on('end', () => {
              resolve([
                compressed[0] === 0x1f,
                compressed[1] === 0x8b,
                Buffer.concat(out).toString('utf8') === input
              ].join('|'));
            });
            gunzip.end(compressed);
          });
          gzip.end(input);
        });
        "#);
    assert_eq!(output, "true|true|true");
}

#[test]
#[serial]
fn create_unzip_accepts_gzip_and_zlib_members() {
    let output = run(r#"
        const zlib = require('zlib');
        const input = 'unzip-me';
        function collect(stream, payload) {
          return new Promise((resolve, reject) => {
            const chunks = [];
            stream.on('data', (c) => chunks.push(c));
            stream.on('error', reject);
            stream.on('end', () => resolve(Buffer.concat(chunks).toString('utf8')));
            stream.end(payload);
          });
        }
        (async () => {
          const fromGzip = await collect(zlib.createUnzip(), zlib.gzipSync(input));
          const fromDeflate = await collect(zlib.createUnzip(), zlib.deflateSync(input));
          return [fromGzip === input, fromDeflate === input].join('|');
        })();
        "#);
    assert_eq!(output, "true|true");
}

#[test]
#[serial]
fn create_brotli_decompress_stream_round_trip() {
    let output = run(r#"
        const zlib = require('zlib');
        const input = 'br-stream';
        const compressed = zlib.brotliCompressSync(input);
        new Promise((resolve, reject) => {
          const stream = zlib.createBrotliDecompress({
            flush: zlib.constants.BROTLI_OPERATION_FLUSH,
            finishFlush: zlib.constants.BROTLI_OPERATION_FLUSH
          });
          const chunks = [];
          stream.on('data', (c) => chunks.push(c));
          stream.on('error', reject);
          stream.on('end', () => resolve(Buffer.concat(chunks).toString('utf8') === input));
          stream.end(compressed);
        });
        "#);
    assert_eq!(output, "true");
}

#[test]
#[serial]
fn axios_load_shape_reads_constants_without_throwing() {
    let output = run(r#"
        const zlib = require('zlib');
        const zlibOptions = {
          flush: zlib.constants.Z_SYNC_FLUSH,
          finishFlush: zlib.constants.Z_SYNC_FLUSH
        };
        const brotliOptions = {
          flush: zlib.constants.BROTLI_OPERATION_FLUSH,
          finishFlush: zlib.constants.BROTLI_OPERATION_FLUSH
        };
        [
          zlibOptions.flush,
          brotliOptions.flush,
          typeof zlib.createUnzip,
          typeof zlib.createBrotliDecompress
        ].join('|');
        "#);
    assert_eq!(output, "2|1|function|function");
}
