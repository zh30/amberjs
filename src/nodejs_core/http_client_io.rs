//! Cleartext `http` client I/O helpers (net-02): background wire I/O with
//! in-process server pumping, and binary-safe request body accumulation.

use once_cell::sync::Lazy;
use rusty_v8 as v8;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use super::child_process::{child_process_bytes_to_v8_value, string_from_v8_value};

static HTTP_BODY_SEQ: AtomicU64 = AtomicU64::new(1);
static HTTP_REQ_BODIES: Lazy<Mutex<HashMap<u64, Vec<u8>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

const HTTP_BODY_ID_KEY: &str = "__amberHttpBodyId";

pub fn attach_http_client_body_id(scope: &mut v8::PinScope, req: v8::Local<v8::Object>) {
    let id = HTTP_BODY_SEQ.fetch_add(1, Ordering::Relaxed);
    let key = v8::String::new(scope, HTTP_BODY_ID_KEY).unwrap();
    let id_val = v8::Number::new(scope, id as f64);
    req.set(scope, key.into(), id_val.into());
    let body_key = v8::String::new(scope, "_body").unwrap();
    req.set(
        scope,
        body_key.into(),
        v8::String::new(scope, "").unwrap().into(),
    );
    if let Ok(mut map) = HTTP_REQ_BODIES.lock() {
        map.insert(id, Vec::new());
    }
}

fn body_id_from_request(scope: &mut v8::PinScope, req: v8::Local<v8::Object>) -> Option<u64> {
    let key = v8::String::new(scope, HTTP_BODY_ID_KEY).unwrap();
    let id_v = req.get(scope, key.into())?;
    v8::Local::<v8::Number>::try_from(id_v)
        .ok()
        .and_then(|n| n.integer_value(scope))
        .map(|n| n as u64)
}

pub fn http_chunk_to_bytes(scope: &mut v8::PinScope, chunk: v8::Local<v8::Value>) -> Vec<u8> {
    if chunk.is_string() {
        return string_from_v8_value(scope, chunk).into_bytes();
    }
    if let Ok(buf) = v8::Local::<v8::Object>::try_from(chunk) {
        let len_key = v8::String::new(scope, "length").unwrap();
        if let Some(len_v) = buf.get(scope, len_key.into()) {
            if let Ok(len_i) = v8::Local::<v8::Integer>::try_from(len_v) {
                let len = len_i.uint32_value(scope).unwrap_or(0) as usize;
                let mut out = Vec::with_capacity(len);
                for i in 0..len {
                    if let Some(byte_v) = buf.get_index(scope, i as u32) {
                        if let Ok(byte_i) = v8::Local::<v8::Integer>::try_from(byte_v) {
                            out.push(byte_i.int32_value(scope).unwrap_or(0) as u8);
                            continue;
                        }
                    }
                    break;
                }
                if out.len() == len {
                    return out;
                }
            }
        }
    }
    Vec::new()
}

pub fn append_http_client_body(
    scope: &mut v8::PinScope,
    req: v8::Local<v8::Object>,
    chunk: v8::Local<v8::Value>,
) {
    if chunk.is_undefined() || chunk.is_null() {
        return;
    }
    let Some(id) = body_id_from_request(scope, req) else {
        return;
    };
    let bytes = http_chunk_to_bytes(scope, chunk);
    if bytes.is_empty() {
        return;
    }
    if let Ok(mut map) = HTTP_REQ_BODIES.lock() {
        if let Some(vec) = map.get_mut(&id) {
            vec.extend_from_slice(&bytes);
        }
    }
    // String chunks still mirror onto `_body` for legacy introspection/tests.
    if chunk.is_string() {
        let body_key = v8::String::new(scope, "_body").unwrap();
        let existing = req
            .get(scope, body_key.into())
            .map(|v| string_from_v8_value(scope, v))
            .unwrap_or_default();
        let chunk_s = string_from_v8_value(scope, chunk);
        req.set(
            scope,
            body_key.into(),
            v8::String::new(scope, &format!("{existing}{chunk_s}"))
                .unwrap()
                .into(),
        );
    }
}

pub fn take_http_client_body(scope: &mut v8::PinScope, req: v8::Local<v8::Object>) -> Vec<u8> {
    let Some(id) = body_id_from_request(scope, req) else {
        return Vec::new();
    };
    HTTP_REQ_BODIES
        .lock()
        .ok()
        .and_then(|mut map| map.remove(&id))
        .unwrap_or_default()
}

pub fn body_chunk_v8_value<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    body: &[u8],
) -> v8::Local<'s, v8::Value> {
    if body.is_empty() {
        return v8::String::new(scope, "").unwrap().into();
    }
    if std::str::from_utf8(body).is_ok() && !body.iter().any(|b| *b == 0) {
        return v8::String::new(scope, std::str::from_utf8(body).unwrap())
            .unwrap()
            .into();
    }
    child_process_bytes_to_v8_value(scope, body, Some("buffer"))
}
