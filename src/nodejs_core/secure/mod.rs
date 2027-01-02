//! Native secure-transport engine behind Node `tls`, `https` (client) and `http2`.
//!
//! Rust owns the sockets: rustls (via tokio-rustls) for TLS and the `h2` crate for HTTP/2
//! framing + HPACK. JavaScript (`js/*.js`) owns the Node-shaped API and drives this layer
//! through the non-enumerable global `__amberSecure`: commands go in as plain calls, and
//! completed I/O comes back as [`Event`]s drained by `poll()` from one JS timer pump.
//!
//! Contracts: `docs/TLS_CONTRACT.md`, `docs/HTTPS_CLIENT_CONTRACT.md`, `docs/HTTP2_CONTRACT.md`.

pub mod h2_engine;
pub mod tls_engine;

use once_cell::sync::Lazy;
use rusty_v8 as v8;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

/// One completed I/O notification for the JS pump. Fields are generic on purpose:
/// `s` carries JSON text, `b` carries raw bytes, `n` / `id2` carry small integers.
#[derive(Debug, Clone, Default)]
pub struct Event {
    pub kind: &'static str,
    pub id: u64,
    pub id2: u64,
    pub n: i64,
    pub s: String,
    pub b: Option<Vec<u8>>,
}

impl Event {
    pub fn new(kind: &'static str, id: u64) -> Self {
        Event {
            kind,
            id,
            ..Default::default()
        }
    }
    pub fn id2(mut self, id2: u64) -> Self {
        self.id2 = id2;
        self
    }
    pub fn n(mut self, n: i64) -> Self {
        self.n = n;
        self
    }
    pub fn s(mut self, s: impl Into<String>) -> Self {
        self.s = s.into();
        self
    }
    pub fn b(mut self, b: Vec<u8>) -> Self {
        self.b = Some(b);
        self
    }
}

static QUEUE: Lazy<Mutex<VecDeque<Event>>> = Lazy::new(|| Mutex::new(VecDeque::new()));
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

pub fn push(event: Event) {
    QUEUE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .push_back(event);
}

fn drain(max: usize) -> Vec<Event> {
    let mut q = QUEUE.lock().unwrap_or_else(|p| p.into_inner());
    let n = q.len().min(max);
    q.drain(..n).collect()
}

/// Shared tokio runtime for all secure sockets (same runtime `net` uses).
pub fn runtime() -> &'static tokio::runtime::Runtime {
    super::tcp_async::get_net_tokio_runtime()
}

// ---------------------------------------------------------------------------
// V8 helpers
// ---------------------------------------------------------------------------

fn throw_coded(scope: &mut v8::PinScope, code: &str, message: &str) {
    let msg = v8::String::new(scope, message).unwrap();
    let err = v8::Exception::error(scope, msg);
    if let Ok(obj) = v8::Local::<v8::Object>::try_from(err) {
        let k = v8::String::new(scope, "code").unwrap();
        let v = v8::String::new(scope, code).unwrap();
        obj.set(scope, k.into(), v.into());
    }
    scope.throw_exception(err);
}

fn arg_string(scope: &mut v8::PinScope, args: &v8::FunctionCallbackArguments, i: i32) -> String {
    args.get(i)
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default()
}

fn arg_u64(scope: &mut v8::PinScope, args: &v8::FunctionCallbackArguments, i: i32) -> u64 {
    args.get(i)
        .number_value(scope)
        .map(|n| {
            if n.is_finite() && n > 0.0 {
                n as u64
            } else {
                0
            }
        })
        .unwrap_or(0)
}

fn arg_bool(scope: &mut v8::PinScope, args: &v8::FunctionCallbackArguments, i: i32) -> bool {
    args.get(i).boolean_value(scope)
}

fn arg_bytes(scope: &mut v8::PinScope, args: &v8::FunctionCallbackArguments, i: i32) -> Vec<u8> {
    let value = args.get(i);
    if value.is_array_buffer_view() {
        if let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(value) {
            let mut out = vec![0u8; view.byte_length()];
            let copied = view.copy_contents(&mut out);
            out.truncate(copied);
            return out;
        }
    }
    if value.is_array_buffer() {
        if let Ok(ab) = v8::Local::<v8::ArrayBuffer>::try_from(value) {
            let store = ab.get_backing_store();
            if let Some(ptr) = store.data() {
                let slice = unsafe {
                    std::slice::from_raw_parts(ptr.as_ptr() as *const u8, ab.byte_length())
                };
                return slice.to_vec();
            }
        }
    }
    if value.is_string() {
        return arg_string(scope, args, i).into_bytes();
    }
    Vec::new()
}

fn check_net_permission(
    scope: &mut v8::PinScope,
    action: crate::permissions::PermissionAction,
    host: &str,
    port: u16,
) -> bool {
    if let Err(error) = crate::permissions::check_global_permission(
        crate::permissions::PermissionKind::Network,
        action,
        crate::permissions::tcp_resource(host, port),
    ) {
        throw_coded(scope, "ERR_ACCESS_DENIED", &error.to_string());
        return false;
    }
    true
}

fn set_str(scope: &mut v8::PinScope, obj: v8::Local<v8::Object>, key: &str, val: &str) {
    let k = v8::String::new(scope, key).unwrap();
    let v = v8::String::new(scope, val).unwrap();
    obj.set(scope, k.into(), v.into());
}

fn set_num(scope: &mut v8::PinScope, obj: v8::Local<v8::Object>, key: &str, val: f64) {
    let k = v8::String::new(scope, key).unwrap();
    let v = v8::Number::new(scope, val);
    obj.set(scope, k.into(), v.into());
}

fn event_to_js<'s>(scope: &mut v8::PinScope<'s, '_>, ev: &Event) -> v8::Local<'s, v8::Object> {
    let obj = v8::Object::new(scope);
    set_str(scope, obj, "k", ev.kind);
    set_num(scope, obj, "id", ev.id as f64);
    set_num(scope, obj, "id2", ev.id2 as f64);
    set_num(scope, obj, "n", ev.n as f64);
    if !ev.s.is_empty() {
        set_str(scope, obj, "s", &ev.s);
    }
    if let Some(bytes) = &ev.b {
        let ab = v8::ArrayBuffer::new(scope, bytes.len());
        if !bytes.is_empty() {
            let store = ab.get_backing_store();
            if let Some(ptr) = store.data() {
                let dst =
                    unsafe { std::slice::from_raw_parts_mut(ptr.as_ptr() as *mut u8, bytes.len()) };
                dst.copy_from_slice(bytes);
            }
        }
        if let Some(u8arr) = v8::Uint8Array::new(scope, ab, 0, bytes.len()) {
            let k = v8::String::new(scope, "b").unwrap();
            obj.set(scope, k.into(), u8arr.into());
        }
    }
    obj
}

fn set_fn(
    scope: &mut v8::PinScope,
    obj: v8::Local<v8::Object>,
    name: &str,
    cb: impl v8::MapFnTo<v8::FunctionCallback>,
) {
    let f = v8::Function::new(scope, cb).unwrap();
    let k = v8::String::new(scope, name).unwrap();
    obj.set(scope, k.into(), f.into());
}

fn poll_cb(scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    let max = match arg_u64(scope, &args, 0) {
        0 => 256,
        n => n as usize,
    };
    let events = drain(max);
    let arr = v8::Array::new(scope, events.len() as i32);
    for (i, ev) in events.iter().enumerate() {
        let o = event_to_js(scope, ev);
        arr.set_index(scope, i as u32, o.into());
    }
    rv.set(arr.into());
}

fn has_pending_cb(
    _scope: &mut v8::PinScope,
    _args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let any = !QUEUE.lock().unwrap_or_else(|p| p.into_inner()).is_empty();
    rv.set(v8::Boolean::new(_scope, any).into());
}

/// True when the native secure queue has undrained completion events.
pub fn has_pending_secure_events() -> bool {
    !QUEUE.lock().unwrap_or_else(|p| p.into_inner()).is_empty()
}

/// Drive one TLS/HTTP2 JS pump turn (same as the internal `setTimeout` tick).
pub fn pump_secure_transport_tick(scope: &mut v8::PinScope) {
    let js = r#"(function () {
      const S = globalThis.__amberSecure;
      if (S && S.internal && typeof S.internal.runPumpTick === 'function') {
        S.internal.runPumpTick();
      } else if (S && typeof S.hasPending === 'function' && S.poll) {
        S.poll(512);
      }
    })()"#;
    if let Some(code) = v8::String::new(scope, js) {
        if let Some(script) = v8::Script::compile(scope, code, None) {
            let _ = script.run(scope);
        }
    }
}

// ---- TLS bindings -----------------------------------------------------------

fn tls_connect_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let json = arg_string(scope, &args, 0);
    let opts: tls_engine::TlsOptions = match serde_json::from_str(&json) {
        Ok(o) => o,
        Err(e) => return throw_coded(scope, "ERR_INVALID_ARG_VALUE", &format!("tls options: {e}")),
    };
    if !check_net_permission(
        scope,
        crate::permissions::PermissionAction::Connect,
        &opts.host,
        opts.port,
    ) {
        return;
    }
    match tls_engine::connect(opts) {
        Ok(id) => rv.set(v8::Number::new(scope, id as f64).into()),
        Err(e) => throw_coded(scope, &e.code, &e.message),
    }
}

fn tls_write_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let id = arg_u64(scope, &args, 0);
    let bytes = arg_bytes(scope, &args, 1);
    rv.set(v8::Boolean::new(scope, tls_engine::write(id, bytes)).into());
}

fn tls_end_cb(scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, _rv: v8::ReturnValue) {
    tls_engine::end(arg_u64(scope, &args, 0));
}

fn tls_destroy_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    _rv: v8::ReturnValue,
) {
    tls_engine::destroy(arg_u64(scope, &args, 0));
}

fn tls_listen_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let json = arg_string(scope, &args, 0);
    let opts: tls_engine::ListenOptions = match serde_json::from_str(&json) {
        Ok(o) => o,
        Err(e) => {
            return throw_coded(
                scope,
                "ERR_INVALID_ARG_VALUE",
                &format!("listen options: {e}"),
            )
        }
    };
    if !check_net_permission(
        scope,
        crate::permissions::PermissionAction::Listen,
        &opts.host,
        opts.port,
    ) {
        return;
    }
    match tls_engine::listen(opts) {
        Ok(info) => {
            let text = serde_json::to_string(&info).unwrap_or_default();
            let s = v8::String::new(scope, &text).unwrap();
            rv.set(s.into());
        }
        Err(e) => throw_coded(scope, &e.code, &e.message),
    }
}

fn server_close_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    _rv: v8::ReturnValue,
) {
    let id = arg_u64(scope, &args, 0);
    tls_engine::close_listener(id);
    h2_engine::close_plain_listener(id);
}

fn tls_add_context_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let id = arg_u64(scope, &args, 0);
    let json = arg_string(scope, &args, 1);
    match serde_json::from_str::<tls_engine::SniContext>(&json) {
        Ok(ctx) => match tls_engine::add_context(id, ctx) {
            Ok(()) => rv.set(v8::Boolean::new(scope, true).into()),
            Err(e) => throw_coded(scope, &e.code, &e.message),
        },
        Err(e) => throw_coded(scope, "ERR_INVALID_ARG_VALUE", &format!("context: {e}")),
    }
}

fn cert_info_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let pem = arg_string(scope, &args, 0);
    match tls_engine::cert_json_from_pem(&pem) {
        Some(v) => {
            let s = v8::String::new(scope, &v.to_string()).unwrap();
            rv.set(s.into());
        }
        None => rv.set(v8::null(scope).into()),
    }
}

// ---- HTTP/2 bindings --------------------------------------------------------

fn h2_listen_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let json = arg_string(scope, &args, 0);
    let opts: h2_engine::H2ListenOptions = match serde_json::from_str(&json) {
        Ok(o) => o,
        Err(e) => {
            return throw_coded(
                scope,
                "ERR_INVALID_ARG_VALUE",
                &format!("http2 options: {e}"),
            )
        }
    };
    if !check_net_permission(
        scope,
        crate::permissions::PermissionAction::Listen,
        &opts.listen.host,
        opts.listen.port,
    ) {
        return;
    }
    match h2_engine::listen(opts) {
        Ok(info) => {
            let text = serde_json::to_string(&info).unwrap_or_default();
            let s = v8::String::new(scope, &text).unwrap();
            rv.set(s.into());
        }
        Err(e) => throw_coded(scope, &e.code, &e.message),
    }
}

fn h2_connect_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let json = arg_string(scope, &args, 0);
    let opts: h2_engine::H2ConnectOptions = match serde_json::from_str(&json) {
        Ok(o) => o,
        Err(e) => {
            return throw_coded(
                scope,
                "ERR_INVALID_ARG_VALUE",
                &format!("http2 options: {e}"),
            )
        }
    };
    if !check_net_permission(
        scope,
        crate::permissions::PermissionAction::Connect,
        &opts.tls.host,
        opts.tls.port,
    ) {
        return;
    }
    match h2_engine::connect(opts) {
        Ok(id) => rv.set(v8::Number::new(scope, id as f64).into()),
        Err(e) => throw_coded(scope, &e.code, &e.message),
    }
}

fn h2_request_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let session = arg_u64(scope, &args, 0);
    let headers = arg_string(scope, &args, 1);
    let end = arg_bool(scope, &args, 2);
    match h2_engine::request(session, &headers, end) {
        Ok(id) => rv.set(v8::Number::new(scope, id as f64).into()),
        Err(e) => throw_coded(scope, &e.code, &e.message),
    }
}

fn h2_respond_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let stream = arg_u64(scope, &args, 0);
    let headers = arg_string(scope, &args, 1);
    let end = arg_bool(scope, &args, 2);
    match h2_engine::respond(stream, &headers, end) {
        Ok(()) => rv.set(v8::Boolean::new(scope, true).into()),
        Err(e) => throw_coded(scope, &e.code, &e.message),
    }
}

fn h2_data_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let stream = arg_u64(scope, &args, 0);
    let bytes = arg_bytes(scope, &args, 1);
    let end = arg_bool(scope, &args, 2);
    rv.set(v8::Boolean::new(scope, h2_engine::send_data(stream, bytes, end)).into());
}

fn h2_trailers_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let stream = arg_u64(scope, &args, 0);
    let headers = arg_string(scope, &args, 1);
    match h2_engine::send_trailers(stream, &headers) {
        Ok(()) => rv.set(v8::Boolean::new(scope, true).into()),
        Err(e) => throw_coded(scope, &e.code, &e.message),
    }
}

fn h2_rst_cb(scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, _rv: v8::ReturnValue) {
    let stream = arg_u64(scope, &args, 0);
    let code = arg_u64(scope, &args, 1) as u32;
    h2_engine::reset_stream(stream, code);
}

fn h2_session_close_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    _rv: v8::ReturnValue,
) {
    h2_engine::close_session(arg_u64(scope, &args, 0));
}

fn h2_session_destroy_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    _rv: v8::ReturnValue,
) {
    h2_engine::destroy_session(arg_u64(scope, &args, 0));
}

fn h2_ping_cb(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let session = arg_u64(scope, &args, 0);
    let seq = arg_u64(scope, &args, 1);
    rv.set(v8::Boolean::new(scope, h2_engine::ping(session, seq)).into());
}

/// Install `globalThis.__amberSecure` (non-enumerable) with every native entry point.
pub fn install_bindings(scope: &mut v8::PinScope, context: &v8::Local<v8::Context>) {
    let global = context.global(scope);
    let key = v8::String::new(scope, "__amberSecure").unwrap();
    if let Some(existing) = global.get(scope, key.into()) {
        if existing.is_object() {
            return;
        }
    }
    let obj = v8::Object::new(scope);
    set_fn(scope, obj, "poll", poll_cb);
    set_fn(scope, obj, "hasPending", has_pending_cb);
    set_fn(scope, obj, "tlsConnect", tls_connect_cb);
    set_fn(scope, obj, "tlsWrite", tls_write_cb);
    set_fn(scope, obj, "tlsEnd", tls_end_cb);
    set_fn(scope, obj, "tlsDestroy", tls_destroy_cb);
    set_fn(scope, obj, "tlsListen", tls_listen_cb);
    set_fn(scope, obj, "tlsAddContext", tls_add_context_cb);
    set_fn(scope, obj, "certInfo", cert_info_cb);
    set_fn(scope, obj, "serverClose", server_close_cb);
    set_fn(scope, obj, "h2Listen", h2_listen_cb);
    set_fn(scope, obj, "h2Connect", h2_connect_cb);
    set_fn(scope, obj, "h2Request", h2_request_cb);
    set_fn(scope, obj, "h2Respond", h2_respond_cb);
    set_fn(scope, obj, "h2Data", h2_data_cb);
    set_fn(scope, obj, "h2Trailers", h2_trailers_cb);
    set_fn(scope, obj, "h2Rst", h2_rst_cb);
    set_fn(scope, obj, "h2SessionClose", h2_session_close_cb);
    set_fn(scope, obj, "h2SessionDestroy", h2_session_destroy_cb);
    set_fn(scope, obj, "h2Ping", h2_ping_cb);

    // Non-enumerable so `Object.keys(globalThis)` stays clean.
    let attrs = v8::PropertyAttribute::DONT_ENUM;
    global.define_own_property(scope, key.into(), obj.into(), attrs);
}

/// Run a JS bootstrap source (one of `js/*.js`) and return its completion value.
pub fn run_bootstrap<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    source: &str,
    name: &str,
) -> anyhow::Result<v8::Local<'s, v8::Value>> {
    let src = v8::String::new(scope, source)
        .ok_or_else(|| anyhow::anyhow!("failed to allocate {name} bootstrap source"))?;
    v8::tc_scope!(let tc, scope);
    let Some(script) = v8::Script::compile(tc, src, None) else {
        let msg = describe_exception(tc);
        return Err(anyhow::anyhow!("failed to compile {name} bootstrap: {msg}"));
    };
    match script.run(tc) {
        Some(v) => Ok(v),
        None => {
            let msg = describe_exception(tc);
            Err(anyhow::anyhow!("failed to run {name} bootstrap: {msg}"))
        }
    }
}

fn describe_exception(tc: &mut v8::PinnedRef<v8::TryCatch<v8::HandleScope>>) -> String {
    match tc.exception() {
        Some(e) => e
            .to_string(tc)
            .map(|s| s.to_rust_string_lossy(tc))
            .unwrap_or_else(|| "unknown error".to_string()),
        None => "unknown error".to_string(),
    }
}

const TLS_JS: &str = include_str!("js/tls.js");
const HTTPS_JS: &str = include_str!("js/https.js");
const H2_CONSTANTS_JS: &str = include_str!("js/http2_constants.js");
const HTTP2_JS: &str = include_str!("js/http2.js");

fn has_global(scope: &mut v8::PinScope, name: &str) -> bool {
    let context = scope.get_current_context();
    let global = context.global(scope);
    let key = v8::String::new(scope, name).unwrap();
    global
        .get(scope, key.into())
        .map(|v| v.is_object())
        .unwrap_or(false)
}

/// Installs the native bindings plus the `tls` and `http2` globals. Idempotent.
pub fn install_core(
    scope: &mut v8::PinScope,
    context: &v8::Local<v8::Context>,
) -> anyhow::Result<()> {
    if has_global(scope, "tls") && has_global(scope, "http2") {
        return Ok(());
    }
    install_bindings(scope, context);
    run_bootstrap(scope, TLS_JS, "tls")?;
    run_bootstrap(scope, H2_CONSTANTS_JS, "http2 constants")?;
    run_bootstrap(scope, HTTP2_JS, "http2")?;
    Ok(())
}

/// Replaces the `https` client with the asynchronous TLS-backed one. Needs `globalThis.https`.
pub fn install_https(
    scope: &mut v8::PinScope,
    context: &v8::Local<v8::Context>,
) -> anyhow::Result<()> {
    install_core(scope, context)?;
    run_bootstrap(scope, HTTPS_JS, "https")?;
    Ok(())
}
