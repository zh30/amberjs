//! Node.js `zlib` builtin (gzip/deflate via flate2, brotli via the brotli crate).
//!
//! G21: six sync methods. G48: async `gzip` / `gunzip`. G58: async deflate/inflate(+Raw).
//! Preview (not Stable): `zlib.constants`, brotli codecs, and the `create*` stream family.

use anyhow::Result;
use flate2::read::{DeflateDecoder, GzDecoder, ZlibDecoder};
use flate2::write::{DeflateEncoder, GzEncoder, ZlibEncoder};
use flate2::Compression;
use rusty_v8 as v8;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{Read, Write};

thread_local! {
    static ZLIB_JOBS: RefCell<HashMap<u32, ZlibAsyncJob>> = RefCell::new(HashMap::new());
    static ZLIB_JOB_SEQ: Cell<u32> = const { Cell::new(1) };
    static ZLIB_STREAMS: RefCell<HashMap<u32, ZlibStreamState>> = RefCell::new(HashMap::new());
    static ZLIB_STREAM_SEQ: Cell<u32> = const { Cell::new(1) };
}

enum ZlibAsyncOp {
    Gzip,
    Gunzip,
    Deflate,
    Inflate,
    DeflateRaw,
    InflateRaw,
    Unzip,
    BrotliCompress,
    BrotliDecompress,
}

#[derive(Clone, Copy)]
enum ZlibStreamKind {
    Gzip,
    Gunzip,
    Deflate,
    Inflate,
    DeflateRaw,
    InflateRaw,
    Unzip,
    BrotliCompress,
    BrotliDecompress,
}

struct ZlibStreamState {
    kind: ZlibStreamKind,
    chunks: Vec<u8>,
    ended: bool,
}

struct ZlibAsyncJob {
    op: ZlibAsyncOp,
    input: Vec<u8>,
    callback: v8::Global<v8::Function>,
}

pub fn setup_zlib_api(
    scope: &mut v8::ContextScope<v8::HandleScope>,
    context: &v8::Local<v8::Context>,
) -> Result<()> {
    let global = context.global(scope);
    let zlib = v8::Object::new(scope);

    let gzip_sync = v8::Function::new(scope, gzip_sync_cb).unwrap();
    let gunzip_sync = v8::Function::new(scope, gunzip_sync_cb).unwrap();
    let deflate_sync = v8::Function::new(scope, deflate_sync_cb).unwrap();
    let inflate_sync = v8::Function::new(scope, inflate_sync_cb).unwrap();
    let deflate_raw_sync = v8::Function::new(scope, deflate_raw_sync_cb).unwrap();
    let inflate_raw_sync = v8::Function::new(scope, inflate_raw_sync_cb).unwrap();
    let gzip = v8::Function::new(scope, gzip_async_cb).unwrap();
    let gunzip = v8::Function::new(scope, gunzip_async_cb).unwrap();
    let deflate = v8::Function::new(scope, deflate_async_cb).unwrap();
    let inflate = v8::Function::new(scope, inflate_async_cb).unwrap();
    let deflate_raw = v8::Function::new(scope, deflate_raw_async_cb).unwrap();
    let inflate_raw = v8::Function::new(scope, inflate_raw_async_cb).unwrap();

    for (name, func) in [
        ("gzipSync", gzip_sync),
        ("gunzipSync", gunzip_sync),
        ("deflateSync", deflate_sync),
        ("inflateSync", inflate_sync),
        ("deflateRawSync", deflate_raw_sync),
        ("inflateRawSync", inflate_raw_sync),
        ("gzip", gzip),
        ("gunzip", gunzip),
        ("deflate", deflate),
        ("inflate", inflate),
        ("deflateRaw", deflate_raw),
        ("inflateRaw", inflate_raw),
    ] {
        let key = v8::String::new(scope, name).unwrap();
        zlib.set(scope, key.into(), func.into());
    }

    let key = v8::String::new(scope, "zlib").unwrap();
    global.set(scope, key.into(), zlib.into());
    Ok(())
}

const ZLIB_PREVIEW_FLAG: &str = "_amberZlibPreview";

/// Preview zlib surface (#402): brotli, streams, `zlib.constants`. Paid on first `require('zlib')` or stream use.
pub fn ensure_zlib_preview_api(
    scope: &mut v8::ContextScope<v8::HandleScope>,
    context: &v8::Local<v8::Context>,
) -> Result<()> {
    let global = context.global(scope);
    let zlib_key = v8::String::new(scope, "zlib").unwrap();
    let Some(zlib_val) = global.get(scope, zlib_key.into()) else {
        return Ok(());
    };
    let Ok(zlib) = v8::Local::<v8::Object>::try_from(zlib_val) else {
        return Ok(());
    };
    let flag_key = v8::String::new(scope, ZLIB_PREVIEW_FLAG).unwrap();
    if zlib
        .get(scope, flag_key.into())
        .map(|v| v.is_true())
        .unwrap_or(false)
    {
        return Ok(());
    }
    install_zlib_preview_surface(scope, zlib)?;
    zlib.set(scope, flag_key.into(), v8::Boolean::new(scope, true).into());
    let _ = context;
    Ok(())
}

fn install_zlib_preview_surface(
    scope: &mut v8::ContextScope<v8::HandleScope>,
    zlib: v8::Local<v8::Object>,
) -> Result<()> {
    let unzip_sync = v8::Function::new(scope, unzip_sync_cb).unwrap();
    let unzip = v8::Function::new(scope, unzip_async_cb).unwrap();
    let brotli_compress_sync = v8::Function::new(scope, brotli_compress_sync_cb).unwrap();
    let brotli_decompress_sync = v8::Function::new(scope, brotli_decompress_sync_cb).unwrap();
    let brotli_compress = v8::Function::new(scope, brotli_compress_async_cb).unwrap();
    let brotli_decompress = v8::Function::new(scope, brotli_decompress_async_cb).unwrap();
    let create_gzip = v8::Function::new(scope, create_gzip_cb).unwrap();
    let create_gunzip = v8::Function::new(scope, create_gunzip_cb).unwrap();
    let create_deflate = v8::Function::new(scope, create_deflate_cb).unwrap();
    let create_inflate = v8::Function::new(scope, create_inflate_cb).unwrap();
    let create_deflate_raw = v8::Function::new(scope, create_deflate_raw_cb).unwrap();
    let create_inflate_raw = v8::Function::new(scope, create_inflate_raw_cb).unwrap();
    let create_unzip = v8::Function::new(scope, create_unzip_cb).unwrap();
    let create_brotli_compress = v8::Function::new(scope, create_brotli_compress_cb).unwrap();
    let create_brotli_decompress = v8::Function::new(scope, create_brotli_decompress_cb).unwrap();

    for (name, func) in [
        ("unzipSync", unzip_sync),
        ("unzip", unzip),
        ("brotliCompressSync", brotli_compress_sync),
        ("brotliDecompressSync", brotli_decompress_sync),
        ("brotliCompress", brotli_compress),
        ("brotliDecompress", brotli_decompress),
        ("createGzip", create_gzip),
        ("createGunzip", create_gunzip),
        ("createDeflate", create_deflate),
        ("createInflate", create_inflate),
        ("createDeflateRaw", create_deflate_raw),
        ("createInflateRaw", create_inflate_raw),
        ("createUnzip", create_unzip),
        ("createBrotliCompress", create_brotli_compress),
        ("createBrotliDecompress", create_brotli_decompress),
        ("Gzip", create_gzip),
        ("Gunzip", create_gunzip),
        ("Deflate", create_deflate),
        ("Inflate", create_inflate),
        ("DeflateRaw", create_deflate_raw),
        ("InflateRaw", create_inflate_raw),
        ("Unzip", create_unzip),
        ("BrotliCompress", create_brotli_compress),
        ("BrotliDecompress", create_brotli_decompress),
    ] {
        let key = v8::String::new(scope, name).unwrap();
        zlib.set(scope, key.into(), func.into());
    }

    install_zlib_constants(scope, &zlib);
    Ok(())
}

/// Node `zlib.constants` values used by packages such as axios at module load.
/// `Z_*` flush / level names are also copied onto the module object, matching Node.
fn install_zlib_constants(
    scope: &mut v8::ContextScope<v8::HandleScope>,
    zlib: &v8::Local<v8::Object>,
) {
    const CONSTANTS: &[(&str, i32, bool)] = &[
        ("Z_NO_FLUSH", 0, true),
        ("Z_PARTIAL_FLUSH", 1, true),
        ("Z_SYNC_FLUSH", 2, true),
        ("Z_FULL_FLUSH", 3, true),
        ("Z_FINISH", 4, true),
        ("Z_BLOCK", 5, true),
        ("Z_OK", 0, true),
        ("Z_STREAM_END", 1, true),
        ("Z_NEED_DICT", 2, true),
        ("Z_ERRNO", -1, true),
        ("Z_STREAM_ERROR", -2, true),
        ("Z_DATA_ERROR", -3, true),
        ("Z_MEM_ERROR", -4, true),
        ("Z_BUF_ERROR", -5, true),
        ("Z_VERSION_ERROR", -6, true),
        ("Z_NO_COMPRESSION", 0, true),
        ("Z_BEST_SPEED", 1, true),
        ("Z_BEST_COMPRESSION", 9, true),
        ("Z_DEFAULT_COMPRESSION", -1, true),
        ("Z_FILTERED", 1, true),
        ("Z_HUFFMAN_ONLY", 2, true),
        ("Z_RLE", 3, true),
        ("Z_FIXED", 4, true),
        ("Z_DEFAULT_STRATEGY", 0, true),
        ("Z_MIN_WINDOWBITS", 8, true),
        ("Z_MAX_WINDOWBITS", 15, true),
        ("Z_DEFAULT_WINDOWBITS", 15, true),
        ("Z_MIN_CHUNK", 64, true),
        ("Z_MAX_CHUNK", i32::MAX, true),
        ("Z_DEFAULT_CHUNK", 16384, true),
        ("Z_MIN_MEMLEVEL", 1, true),
        ("Z_MAX_MEMLEVEL", 9, true),
        ("Z_DEFAULT_MEMLEVEL", 8, true),
        ("Z_MIN_LEVEL", -1, true),
        ("Z_MAX_LEVEL", 9, true),
        ("Z_DEFAULT_LEVEL", -1, true),
        ("BROTLI_OPERATION_PROCESS", 0, false),
        ("BROTLI_OPERATION_FLUSH", 1, false),
        ("BROTLI_OPERATION_FINISH", 2, false),
        ("BROTLI_OPERATION_EMIT_METADATA", 3, false),
        ("BROTLI_PARAM_MODE", 0, false),
        ("BROTLI_MODE_GENERIC", 0, false),
        ("BROTLI_MODE_TEXT", 1, false),
        ("BROTLI_MODE_FONT", 2, false),
        ("BROTLI_DEFAULT_MODE", 0, false),
        ("BROTLI_PARAM_QUALITY", 1, false),
        ("BROTLI_MIN_QUALITY", 0, false),
        ("BROTLI_MAX_QUALITY", 11, false),
        ("BROTLI_DEFAULT_QUALITY", 11, false),
        ("BROTLI_PARAM_LGWIN", 2, false),
        ("BROTLI_MIN_WINDOW_BITS", 10, false),
        ("BROTLI_MAX_WINDOW_BITS", 24, false),
        ("BROTLI_LARGE_MAX_WINDOW_BITS", 30, false),
        ("BROTLI_DEFAULT_WINDOW", 22, false),
        ("BROTLI_PARAM_SIZE_HINT", 5, false),
        ("ZSTD_e_continue", 0, false),
        ("ZSTD_e_flush", 1, false),
        ("ZSTD_e_end", 2, false),
    ];

    let constants = v8::Object::new(scope);
    for (name, value, copy_to_module) in CONSTANTS {
        let key = v8::String::new(scope, name).unwrap();
        let num = v8::Integer::new(scope, *value);
        constants.set(scope, key.into(), num.into());
        if *copy_to_module {
            zlib.set(scope, key.into(), num.into());
        }
    }
    let constants_key = v8::String::new(scope, "constants").unwrap();
    zlib.set(scope, constants_key.into(), constants.into());
}

fn throw_type(scope: &mut v8::PinScope, message: &str) {
    let msg = v8::String::new(scope, message).unwrap();
    let exc = v8::Exception::type_error(scope, msg);
    scope.throw_exception(exc);
}

fn throw_err(scope: &mut v8::PinScope, message: &str) {
    let msg = v8::String::new(scope, message).unwrap();
    let exc = v8::Exception::error(scope, msg);
    scope.throw_exception(exc);
}

fn bytes_from_arg(scope: &mut v8::PinScope, value: v8::Local<v8::Value>) -> Option<Vec<u8>> {
    if value.is_array_buffer() {
        let buf = v8::Local::<v8::ArrayBuffer>::try_from(value).ok()?;
        let len = buf.byte_length();
        if len == 0 {
            return Some(Vec::new());
        }
        let store = buf.get_backing_store();
        let ptr = store.as_ref().as_ptr();
        if ptr.is_null() {
            return Some(Vec::new());
        }
        let slice = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
        return Some(slice.to_vec());
    }
    if value.is_typed_array() {
        let ta = v8::Local::<v8::TypedArray>::try_from(value).ok()?;
        let len = ta.byte_length() as usize;
        if len == 0 {
            return Some(Vec::new());
        }
        let buf = ta.buffer(scope)?;
        let store = buf.get_backing_store();
        let ptr = store.as_ref().as_ptr();
        if ptr.is_null() {
            return Some(Vec::new());
        }
        let offset = ta.byte_offset();
        let slice = unsafe { std::slice::from_raw_parts((ptr as *const u8).add(offset), len) };
        return Some(slice.to_vec());
    }
    if value.is_object() {
        if let Ok(obj) = v8::Local::<v8::Object>::try_from(value) {
            let buffer_key = v8::String::new(scope, "buffer").unwrap();
            if let Some(inner) = obj.get(scope, buffer_key.into()) {
                if inner.is_array_buffer() {
                    return bytes_from_arg(scope, inner);
                }
            }
        }
    }
    if value.is_string() {
        let s = value.to_string(scope)?;
        return Some(s.to_rust_string_lossy(scope).into_bytes());
    }
    None
}

fn make_buffer_value<'a>(
    scope: &mut v8::PinScope<'a, '_>,
    bytes: &[u8],
) -> v8::Local<'a, v8::Value> {
    let buffer = v8::ArrayBuffer::new(scope, bytes.len());
    if !bytes.is_empty() {
        let store = buffer.get_backing_store();
        let slice = unsafe {
            std::slice::from_raw_parts_mut(store.as_ref().as_ptr() as *mut u8, bytes.len())
        };
        slice.copy_from_slice(bytes);
    }
    let global = scope.get_current_context().global(scope);
    let buffer_key = v8::String::new(scope, "Buffer").unwrap();
    if let Some(buf_ctor_val) = global.get(scope, buffer_key.into()) {
        if let Ok(buf_ctor) = v8::Local::<v8::Object>::try_from(buf_ctor_val) {
            let from_key = v8::String::new(scope, "from").unwrap();
            if let Some(from_val) = buf_ctor.get(scope, from_key.into()) {
                if let Ok(from_fn) = v8::Local::<v8::Function>::try_from(from_val) {
                    if let Some(buf_obj) = from_fn.call(scope, buf_ctor_val, &[buffer.into()]) {
                        return buf_obj;
                    }
                }
            }
        }
    }
    buffer.into()
}

fn return_buffer(scope: &mut v8::PinScope, bytes: &[u8], rv: &mut v8::ReturnValue) {
    rv.set(make_buffer_value(scope, bytes));
}

fn gzip_sync_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(input) = bytes_from_arg(scope, args.get(0)) else {
        throw_type(scope, "zlib.gzipSync: invalid input");
        return;
    };
    match gzip_bytes(&input) {
        Ok(out) => return_buffer(scope, &out, &mut rv),
        Err(_) => throw_err(scope, "zlib.gzipSync failed"),
    }
}

fn gunzip_sync_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(input) = bytes_from_arg(scope, args.get(0)) else {
        throw_type(scope, "zlib.gunzipSync: invalid input");
        return;
    };
    match gunzip_bytes(&input) {
        Ok(out) => return_buffer(scope, &out, &mut rv),
        Err(_) => throw_err(scope, "zlib.gunzipSync failed"),
    }
}

fn deflate_sync_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(input) = bytes_from_arg(scope, args.get(0)) else {
        throw_type(scope, "zlib.deflateSync: invalid input");
        return;
    };
    match deflate_bytes(&input) {
        Ok(out) => return_buffer(scope, &out, &mut rv),
        Err(_) => throw_err(scope, "zlib.deflateSync failed"),
    }
}

fn inflate_sync_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(input) = bytes_from_arg(scope, args.get(0)) else {
        throw_type(scope, "zlib.inflateSync: invalid input");
        return;
    };
    match inflate_bytes(&input) {
        Ok(out) => return_buffer(scope, &out, &mut rv),
        Err(_) => throw_err(scope, "zlib.inflateSync failed"),
    }
}

fn deflate_raw_sync_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(input) = bytes_from_arg(scope, args.get(0)) else {
        throw_type(scope, "zlib.deflateRawSync: invalid input");
        return;
    };
    match deflate_raw_bytes(&input) {
        Ok(out) => return_buffer(scope, &out, &mut rv),
        Err(_) => throw_err(scope, "zlib.deflateRawSync failed"),
    }
}

fn inflate_raw_sync_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(input) = bytes_from_arg(scope, args.get(0)) else {
        throw_type(scope, "zlib.inflateRawSync: invalid input");
        return;
    };
    match inflate_raw_bytes(&input) {
        Ok(out) => return_buffer(scope, &out, &mut rv),
        Err(_) => throw_err(scope, "zlib.inflateRawSync failed"),
    }
}

fn gzip_bytes(input: &[u8]) -> Result<Vec<u8>, ()> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(input).map_err(|_| ())?;
    encoder.finish().map_err(|_| ())
}

fn gunzip_bytes(input: &[u8]) -> Result<Vec<u8>, ()> {
    let mut decoder = GzDecoder::new(input);
    let mut out = Vec::new();
    decoder.read_to_end(&mut out).map_err(|_| ())?;
    Ok(out)
}

fn deflate_bytes(input: &[u8]) -> Result<Vec<u8>, ()> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(input).map_err(|_| ())?;
    encoder.finish().map_err(|_| ())
}

fn inflate_bytes(input: &[u8]) -> Result<Vec<u8>, ()> {
    let mut decoder = ZlibDecoder::new(input);
    let mut out = Vec::new();
    decoder.read_to_end(&mut out).map_err(|_| ())?;
    Ok(out)
}

fn deflate_raw_bytes(input: &[u8]) -> Result<Vec<u8>, ()> {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(input).map_err(|_| ())?;
    encoder.finish().map_err(|_| ())
}

fn inflate_raw_bytes(input: &[u8]) -> Result<Vec<u8>, ()> {
    let mut decoder = DeflateDecoder::new(input);
    let mut out = Vec::new();
    decoder.read_to_end(&mut out).map_err(|_| ())?;
    Ok(out)
}

fn unzip_bytes(input: &[u8]) -> Result<Vec<u8>, ()> {
    if input.len() >= 2 && input[0] == 0x1f && input[1] == 0x8b {
        return gunzip_bytes(input);
    }
    inflate_bytes(input).or_else(|_| inflate_raw_bytes(input))
}

fn brotli_compress_bytes(input: &[u8]) -> Result<Vec<u8>, ()> {
    let mut output = Vec::new();
    {
        let mut writer = brotli::CompressorWriter::new(&mut output, 4096, 5, 22);
        writer.write_all(input).map_err(|_| ())?;
    }
    Ok(output)
}

fn brotli_decompress_bytes(input: &[u8]) -> Result<Vec<u8>, ()> {
    let mut decoder = brotli::Decompressor::new(input, 4096);
    let mut out = Vec::new();
    decoder.read_to_end(&mut out).map_err(|_| ())?;
    Ok(out)
}

fn codec_bytes(kind: ZlibStreamKind, input: &[u8]) -> Result<Vec<u8>, ()> {
    match kind {
        ZlibStreamKind::Gzip => gzip_bytes(input),
        ZlibStreamKind::Gunzip => gunzip_bytes(input),
        ZlibStreamKind::Deflate => deflate_bytes(input),
        ZlibStreamKind::Inflate => inflate_bytes(input),
        ZlibStreamKind::DeflateRaw => deflate_raw_bytes(input),
        ZlibStreamKind::InflateRaw => inflate_raw_bytes(input),
        ZlibStreamKind::Unzip => unzip_bytes(input),
        ZlibStreamKind::BrotliCompress => brotli_compress_bytes(input),
        ZlibStreamKind::BrotliDecompress => brotli_decompress_bytes(input),
    }
}

fn gzip_async_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    rv: v8::ReturnValue,
) {
    enqueue_async_codec(scope, args, rv, ZlibAsyncOp::Gzip, "zlib.gzip");
}

fn gunzip_async_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    rv: v8::ReturnValue,
) {
    enqueue_async_codec(scope, args, rv, ZlibAsyncOp::Gunzip, "zlib.gunzip");
}

fn deflate_async_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    rv: v8::ReturnValue,
) {
    enqueue_async_codec(scope, args, rv, ZlibAsyncOp::Deflate, "zlib.deflate");
}

fn inflate_async_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    rv: v8::ReturnValue,
) {
    enqueue_async_codec(scope, args, rv, ZlibAsyncOp::Inflate, "zlib.inflate");
}

fn deflate_raw_async_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    rv: v8::ReturnValue,
) {
    enqueue_async_codec(scope, args, rv, ZlibAsyncOp::DeflateRaw, "zlib.deflateRaw");
}

fn inflate_raw_async_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    rv: v8::ReturnValue,
) {
    enqueue_async_codec(scope, args, rv, ZlibAsyncOp::InflateRaw, "zlib.inflateRaw");
}

fn unzip_sync_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(input) = bytes_from_arg(scope, args.get(0)) else {
        throw_type(scope, "zlib.unzipSync: invalid input");
        return;
    };
    match unzip_bytes(&input) {
        Ok(out) => return_buffer(scope, &out, &mut rv),
        Err(_) => throw_err(scope, "zlib.unzipSync failed"),
    }
}

fn brotli_compress_sync_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(input) = bytes_from_arg(scope, args.get(0)) else {
        throw_type(scope, "zlib.brotliCompressSync: invalid input");
        return;
    };
    match brotli_compress_bytes(&input) {
        Ok(out) => return_buffer(scope, &out, &mut rv),
        Err(_) => throw_err(scope, "zlib.brotliCompressSync failed"),
    }
}

fn brotli_decompress_sync_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(input) = bytes_from_arg(scope, args.get(0)) else {
        throw_type(scope, "zlib.brotliDecompressSync: invalid input");
        return;
    };
    match brotli_decompress_bytes(&input) {
        Ok(out) => return_buffer(scope, &out, &mut rv),
        Err(_) => throw_err(scope, "zlib.brotliDecompressSync failed"),
    }
}

fn unzip_async_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    rv: v8::ReturnValue,
) {
    enqueue_preview_async(scope, args, rv, ZlibAsyncOp::Unzip, "zlib.unzip");
}

fn brotli_compress_async_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    rv: v8::ReturnValue,
) {
    enqueue_preview_async(
        scope,
        args,
        rv,
        ZlibAsyncOp::BrotliCompress,
        "zlib.brotliCompress",
    );
}

fn brotli_decompress_async_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    rv: v8::ReturnValue,
) {
    enqueue_preview_async(
        scope,
        args,
        rv,
        ZlibAsyncOp::BrotliDecompress,
        "zlib.brotliDecompress",
    );
}

/// Preview async codecs accept `(input, callback)` or `(input, options, callback)`.
fn enqueue_preview_async(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
    op: ZlibAsyncOp,
    name: &str,
) {
    let callback_index = if args.length() >= 3 {
        2
    } else if args.length() == 2 {
        1
    } else {
        throw_type(
            scope,
            &format!("{name}: expected (input, callback) or (input, options, callback)"),
        );
        return;
    };
    let Ok(callback) = v8::Local::<v8::Function>::try_from(args.get(callback_index)) else {
        throw_type(scope, &format!("{name}: callback must be a function"));
        return;
    };
    let Some(input) = bytes_from_arg(scope, args.get(0)) else {
        throw_type(scope, &format!("{name}: invalid input"));
        return;
    };

    let id = ZLIB_JOB_SEQ.with(|seq| {
        let id = seq.get();
        seq.set(id.wrapping_add(1));
        id
    });
    ZLIB_JOBS.with(|jobs| {
        jobs.borrow_mut().insert(
            id,
            ZlibAsyncJob {
                op,
                input,
                callback: v8::Global::new(scope, callback),
            },
        );
    });

    let trampoline = v8::Function::new(scope, zlib_job_trampoline).unwrap();
    let id_val = v8::Number::new(scope, f64::from(id));
    let trampoline_val: v8::Local<v8::Value> = trampoline.into();
    let id_value: v8::Local<v8::Value> = id_val.into();
    crate::nodejs_core::process::push_next_tick_callback(
        v8::Global::new(scope, trampoline_val),
        vec![v8::Global::new(scope, id_value)],
    );
    rv.set(v8::undefined(scope).into());
}

fn enqueue_async_codec(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
    op: ZlibAsyncOp,
    name: &str,
) {
    // Contract shape: method(input, callback). No options bag.
    if args.length() != 2 {
        throw_type(
            scope,
            &format!("{name}: expected (input, callback); options are not supported"),
        );
        return;
    }
    let Ok(callback) = v8::Local::<v8::Function>::try_from(args.get(1)) else {
        throw_type(scope, &format!("{name}: callback must be a function"));
        return;
    };
    let Some(input) = bytes_from_arg(scope, args.get(0)) else {
        throw_type(scope, &format!("{name}: invalid input"));
        return;
    };

    let id = ZLIB_JOB_SEQ.with(|seq| {
        let id = seq.get();
        seq.set(id.wrapping_add(1));
        id
    });
    ZLIB_JOBS.with(|jobs| {
        jobs.borrow_mut().insert(
            id,
            ZlibAsyncJob {
                op,
                input,
                callback: v8::Global::new(scope, callback),
            },
        );
    });

    let trampoline = v8::Function::new(scope, zlib_job_trampoline).unwrap();
    let id_val = v8::Number::new(scope, f64::from(id));
    let trampoline_val: v8::Local<v8::Value> = trampoline.into();
    let id_value: v8::Local<v8::Value> = id_val.into();
    crate::nodejs_core::process::push_next_tick_callback(
        v8::Global::new(scope, trampoline_val),
        vec![v8::Global::new(scope, id_value)],
    );
    rv.set(v8::undefined(scope).into());
}

fn zlib_job_trampoline(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    _rv: v8::ReturnValue,
) {
    let id = args.get(0).number_value(scope).unwrap_or(0.0) as u32;
    let job = ZLIB_JOBS.with(|jobs| jobs.borrow_mut().remove(&id));
    let Some(job) = job else {
        return;
    };

    let result = match job.op {
        ZlibAsyncOp::Gzip => gzip_bytes(&job.input).map_err(|_| "zlib.gzip failed"),
        ZlibAsyncOp::Gunzip => gunzip_bytes(&job.input).map_err(|_| "zlib.gunzip failed"),
        ZlibAsyncOp::Deflate => deflate_bytes(&job.input).map_err(|_| "zlib.deflate failed"),
        ZlibAsyncOp::Inflate => inflate_bytes(&job.input).map_err(|_| "zlib.inflate failed"),
        ZlibAsyncOp::DeflateRaw => {
            deflate_raw_bytes(&job.input).map_err(|_| "zlib.deflateRaw failed")
        }
        ZlibAsyncOp::InflateRaw => {
            inflate_raw_bytes(&job.input).map_err(|_| "zlib.inflateRaw failed")
        }
        ZlibAsyncOp::Unzip => unzip_bytes(&job.input).map_err(|_| "zlib.unzip failed"),
        ZlibAsyncOp::BrotliCompress => {
            brotli_compress_bytes(&job.input).map_err(|_| "zlib.brotliCompress failed")
        }
        ZlibAsyncOp::BrotliDecompress => {
            brotli_decompress_bytes(&job.input).map_err(|_| "zlib.brotliDecompress failed")
        }
    };

    let callback = v8::Local::new(scope, job.callback);
    let undefined = v8::undefined(scope);
    match result {
        Ok(bytes) => {
            let null: v8::Local<v8::Value> = v8::null(scope).into();
            let buf = make_buffer_value(scope, &bytes);
            let _ = callback.call(scope, undefined.into(), &[null, buf]);
        }
        Err(message) => {
            let msg = v8::String::new(scope, message).unwrap();
            let err = v8::Exception::error(scope, msg);
            let _ = callback.call(scope, undefined.into(), &[err]);
        }
    }
}

fn create_gzip_cb(
    scope: &mut v8::PinScope,
    _args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    rv.set(make_zlib_stream(scope, ZlibStreamKind::Gzip));
}

fn create_gunzip_cb(
    scope: &mut v8::PinScope,
    _args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    rv.set(make_zlib_stream(scope, ZlibStreamKind::Gunzip));
}

fn create_deflate_cb(
    scope: &mut v8::PinScope,
    _args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    rv.set(make_zlib_stream(scope, ZlibStreamKind::Deflate));
}

fn create_inflate_cb(
    scope: &mut v8::PinScope,
    _args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    rv.set(make_zlib_stream(scope, ZlibStreamKind::Inflate));
}

fn create_deflate_raw_cb(
    scope: &mut v8::PinScope,
    _args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    rv.set(make_zlib_stream(scope, ZlibStreamKind::DeflateRaw));
}

fn create_inflate_raw_cb(
    scope: &mut v8::PinScope,
    _args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    rv.set(make_zlib_stream(scope, ZlibStreamKind::InflateRaw));
}

fn create_unzip_cb(
    scope: &mut v8::PinScope,
    _args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    rv.set(make_zlib_stream(scope, ZlibStreamKind::Unzip));
}

fn create_brotli_compress_cb(
    scope: &mut v8::PinScope,
    _args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    rv.set(make_zlib_stream(scope, ZlibStreamKind::BrotliCompress));
}

fn create_brotli_decompress_cb(
    scope: &mut v8::PinScope,
    _args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    rv.set(make_zlib_stream(scope, ZlibStreamKind::BrotliDecompress));
}

fn make_zlib_stream<'a>(
    scope: &mut v8::PinScope<'a, '_>,
    kind: ZlibStreamKind,
) -> v8::Local<'a, v8::Value> {
    let id = ZLIB_STREAM_SEQ.with(|seq| {
        let id = seq.get();
        seq.set(id.wrapping_add(1));
        id
    });
    ZLIB_STREAMS.with(|streams| {
        streams.borrow_mut().insert(
            id,
            ZlibStreamState {
                kind,
                chunks: Vec::new(),
                ended: false,
            },
        );
    });

    let obj = v8::Object::new(scope);
    let id_key = v8::String::new(scope, "_zlibStreamId").unwrap();
    obj.set(
        scope,
        id_key.into(),
        v8::Integer::new(scope, i32::try_from(id).unwrap_or(i32::MAX)).into(),
    );
    let events = v8::Object::new(scope);
    let events_key = v8::String::new(scope, "_events").unwrap();
    obj.set(scope, events_key.into(), events.into());
    // pipeline() treats objects with `push` as Transform-shaped (`_events.finish`).
    let push = v8::Function::new(scope, zlib_stream_push_cb).unwrap();
    let push_key = v8::String::new(scope, "push").unwrap();
    obj.set(scope, push_key.into(), push.into());

    let write = v8::Function::new(scope, zlib_stream_write_cb).unwrap();
    let end = v8::Function::new(scope, zlib_stream_end_cb).unwrap();
    let on = v8::Function::new(scope, zlib_stream_on_cb).unwrap();
    let pipe = v8::Function::new(scope, zlib_stream_pipe_cb).unwrap();
    let destroy = v8::Function::new(scope, zlib_stream_destroy_cb).unwrap();
    let ident = v8::Function::new(scope, zlib_stream_this_cb).unwrap();
    for (name, func) in [
        ("write", write),
        ("end", end),
        ("on", on),
        ("once", on),
        ("addListener", on),
        ("pipe", pipe),
        ("destroy", destroy),
        ("pause", ident),
        ("resume", ident),
        ("setEncoding", ident),
    ] {
        let key = v8::String::new(scope, name).unwrap();
        obj.set(scope, key.into(), func.into());
    }

    let true_val: v8::Local<v8::Value> = v8::Boolean::new(scope, true).into();
    for flag in ["readable", "writable"] {
        let key = v8::String::new(scope, flag).unwrap();
        obj.set(scope, key.into(), true_val);
    }
    obj.into()
}

fn zlib_stream_id(scope: &mut v8::PinScope, this: v8::Local<v8::Object>) -> Option<u32> {
    let key = v8::String::new(scope, "_zlibStreamId").unwrap();
    let val = this.get(scope, key.into())?;
    u32::try_from(val.integer_value(scope)?).ok()
}

fn zlib_stream_this_cb(
    _scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    rv.set(args.this().into());
}

fn zlib_stream_on_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let this_obj = args.this();
    let event = args.get(0);
    let listener = args.get(1);
    if event.is_string() && listener.is_function() {
        let events_key = v8::String::new(scope, "_events").unwrap();
        let events = match this_obj.get(scope, events_key.into()) {
            Some(v) if v.is_object() => v.to_object(scope).unwrap(),
            _ => {
                let obj = v8::Object::new(scope);
                this_obj.set(scope, events_key.into(), obj.into());
                obj
            }
        };
        events.set(scope, event, listener);
    }
    rv.set(this_obj.into());
}

fn zlib_stream_write_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let this_obj = args.this();
    let Some(id) = zlib_stream_id(scope, this_obj) else {
        rv.set(v8::Boolean::new(scope, false).into());
        return;
    };
    let Some(bytes) = bytes_from_arg(scope, args.get(0)) else {
        throw_type(scope, "zlib stream write: invalid input");
        return;
    };
    ZLIB_STREAMS.with(|streams| {
        if let Some(state) = streams.borrow_mut().get_mut(&id) {
            if !state.ended {
                state.chunks.extend_from_slice(&bytes);
            }
        }
    });
    // write(chunk[, encoding][, cb])
    let cb = if args.get(1).is_function() {
        args.get(1)
    } else {
        args.get(2)
    };
    if cb.is_function() {
        if let Ok(f) = v8::Local::<v8::Function>::try_from(cb) {
            let _ = f.call(scope, this_obj.into(), &[]);
        }
    }
    rv.set(v8::Boolean::new(scope, true).into());
}

fn zlib_stream_end_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let this_obj = args.this();
    // end([chunk][, cb])
    if !args.get(0).is_undefined() && !args.get(0).is_function() && !args.get(0).is_null() {
        if let Some(bytes) = bytes_from_arg(scope, args.get(0)) {
            if let Some(id) = zlib_stream_id(scope, this_obj) {
                ZLIB_STREAMS.with(|streams| {
                    if let Some(state) = streams.borrow_mut().get_mut(&id) {
                        if !state.ended {
                            state.chunks.extend_from_slice(&bytes);
                        }
                    }
                });
            }
        }
    }
    finish_zlib_stream(scope, this_obj);
    let cb = if args.get(0).is_function() {
        args.get(0)
    } else if args.get(1).is_function() {
        args.get(1)
    } else {
        args.get(2)
    };
    if cb.is_function() {
        if let Ok(f) = v8::Local::<v8::Function>::try_from(cb) {
            let _ = f.call(scope, this_obj.into(), &[]);
        }
    }
    rv.set(this_obj.into());
}

fn zlib_stream_push_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let this_obj = args.this();
    let chunk = args.get(0);
    if chunk.is_null() || chunk.is_undefined() {
        emit_stream_event(scope, this_obj, "end", &[]);
        rv.set(v8::Boolean::new(scope, true).into());
        return;
    }
    emit_stream_event(scope, this_obj, "data", &[chunk]);
    let dest_key = v8::String::new(scope, "_pipeDest").unwrap();
    if let Some(dest_val) = this_obj.get(scope, dest_key.into()) {
        if let Ok(dest) = v8::Local::<v8::Object>::try_from(dest_val) {
            let write_key = v8::String::new(scope, "write").unwrap();
            if let Some(w) = dest.get(scope, write_key.into()) {
                if let Ok(wf) = v8::Local::<v8::Function>::try_from(w) {
                    let _ = wf.call(scope, dest.into(), &[chunk]);
                }
            }
        }
    }
    rv.set(v8::Boolean::new(scope, true).into());
}

fn zlib_stream_pipe_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let this_obj = args.this();
    let dest = args.get(0);
    let dest_key = v8::String::new(scope, "_pipeDest").unwrap();
    this_obj.set(scope, dest_key.into(), dest);
    // Forward future data/end through push(); already-finished streams flush now.
    if let Some(id) = zlib_stream_id(scope, this_obj) {
        let ended = ZLIB_STREAMS
            .with(|streams| streams.borrow().get(&id).map(|s| s.ended).unwrap_or(false));
        if ended {
            if let Ok(dest_obj) = v8::Local::<v8::Object>::try_from(dest) {
                let end_key = v8::String::new(scope, "end").unwrap();
                if let Some(e) = dest_obj.get(scope, end_key.into()) {
                    if let Ok(ef) = v8::Local::<v8::Function>::try_from(e) {
                        let _ = ef.call(scope, dest_obj.into(), &[]);
                    }
                }
            }
        }
    }
    rv.set(dest);
}

fn zlib_stream_destroy_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let this_obj = args.this();
    if let Some(id) = zlib_stream_id(scope, this_obj) {
        ZLIB_STREAMS.with(|streams| {
            if let Some(state) = streams.borrow_mut().get_mut(&id) {
                state.ended = true;
                state.chunks.clear();
            }
        });
    }
    let err = args.get(0);
    if !err.is_undefined() && !err.is_null() {
        emit_stream_event(scope, this_obj, "error", &[err]);
    }
    emit_stream_event(scope, this_obj, "close", &[]);
    rv.set(this_obj.into());
}

fn finish_zlib_stream(scope: &mut v8::PinScope, this_obj: v8::Local<v8::Object>) {
    let Some(id) = zlib_stream_id(scope, this_obj) else {
        return;
    };
    let finished = ZLIB_STREAMS.with(|streams| {
        let mut map = streams.borrow_mut();
        let state = map.get_mut(&id)?;
        if state.ended {
            return None;
        }
        state.ended = true;
        Some((state.kind, std::mem::take(&mut state.chunks)))
    });
    let Some((kind, input)) = finished else {
        return;
    };
    match codec_bytes(kind, &input) {
        Ok(out) => {
            if !out.is_empty() {
                let buf = make_buffer_value(scope, &out);
                let push_key = v8::String::new(scope, "push").unwrap();
                if let Some(p) = this_obj.get(scope, push_key.into()) {
                    if let Ok(pf) = v8::Local::<v8::Function>::try_from(p) {
                        let _ = pf.call(scope, this_obj.into(), &[buf]);
                    }
                }
            }
            emit_stream_event(scope, this_obj, "finish", &[]);
            let push_key = v8::String::new(scope, "push").unwrap();
            if let Some(p) = this_obj.get(scope, push_key.into()) {
                if let Ok(pf) = v8::Local::<v8::Function>::try_from(p) {
                    let null: v8::Local<v8::Value> = v8::null(scope).into();
                    let _ = pf.call(scope, this_obj.into(), &[null]);
                }
            }
            let dest_key = v8::String::new(scope, "_pipeDest").unwrap();
            if let Some(dest_val) = this_obj.get(scope, dest_key.into()) {
                if let Ok(dest) = v8::Local::<v8::Object>::try_from(dest_val) {
                    let end_key = v8::String::new(scope, "end").unwrap();
                    if let Some(e) = dest.get(scope, end_key.into()) {
                        if let Ok(ef) = v8::Local::<v8::Function>::try_from(e) {
                            let _ = ef.call(scope, dest.into(), &[]);
                        }
                    }
                }
            }
        }
        Err(_) => {
            let msg = v8::String::new(scope, "zlib stream failed").unwrap();
            let err = v8::Exception::error(scope, msg);
            emit_stream_event(scope, this_obj, "error", &[err]);
        }
    }
}

fn emit_stream_event(
    scope: &mut v8::PinScope,
    this_obj: v8::Local<v8::Object>,
    event: &str,
    args: &[v8::Local<v8::Value>],
) {
    let events_key = v8::String::new(scope, "_events").unwrap();
    let Some(events_val) = this_obj.get(scope, events_key.into()) else {
        return;
    };
    let Ok(events) = v8::Local::<v8::Object>::try_from(events_val) else {
        return;
    };
    let key = v8::String::new(scope, event).unwrap();
    let Some(listener) = events.get(scope, key.into()) else {
        return;
    };
    if let Ok(func) = v8::Local::<v8::Function>::try_from(listener) {
        let _ = func.call(scope, this_obj.into(), args);
    }
}
