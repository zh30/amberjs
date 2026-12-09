//! Node.js `tls` module — Preview `connect` handshake + stub `createServer`.
//!
//! Contract: [`docs/TLS_CONNECT_CONTRACT.md`](../../../docs/TLS_CONNECT_CONTRACT.md).
//! This is **not** Stable. Full duplex TLS sockets stay Non-goals for this carve.

use anyhow::Result;
use rusty_v8 as v8;

use super::tcp_async::sync_tls_handshake;

pub fn setup_tls_api(
    scope: &mut v8::ContextScope<v8::HandleScope>,
    context: &v8::Local<v8::Context>,
) -> Result<()> {
    let global = context.global(scope);
    let tls = v8::Object::new(scope);

    let connect = v8::Function::new(scope, tls_connect_callback).unwrap();
    let create_server = v8::Function::new(
        scope,
        |scope: &mut v8::PinScope,
         _args: v8::FunctionCallbackArguments,
         mut rv: v8::ReturnValue| {
            // Preview stub — no listen/accept yet (see TLS_CONNECT_CONTRACT Non-goals).
            let server = v8::Object::new(scope);
            rv.set(server.into());
        },
    )
    .unwrap();

    let connect_key = v8::String::new(scope, "connect").unwrap();
    let create_key = v8::String::new(scope, "createServer").unwrap();
    tls.set(scope, connect_key.into(), connect.into());
    tls.set(scope, create_key.into(), create_server.into());

    let default_min_version = v8::String::new(scope, "TLSv1.2").unwrap();
    let min_key = v8::String::new(scope, "DEFAULT_MIN_VERSION").unwrap();
    tls.set(scope, min_key.into(), default_min_version.into());

    let key = v8::String::new(scope, "tls").unwrap();
    global.set(scope, key.into(), tls.into());
    Ok(())
}

fn tls_connect_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let options = args.get(0);

    // tls.connect(port[, host][, callback])
    if options.is_number() {
        let port = options
            .to_int32(scope)
            .map(|n| n.value() as u16)
            .unwrap_or(443);
        let maybe_host = args.get(1);
        let (host, listener) = if maybe_host.is_string() {
            (
                maybe_host
                    .to_string(scope)
                    .map(|s| s.to_rust_string_lossy(scope))
                    .unwrap_or_else(|| "localhost".to_string()),
                args.get(2),
            )
        } else {
            ("localhost".to_string(), maybe_host)
        };
        let sock = finish_tls_connect(scope, &host, port, &host, true, None, listener);
        rv.set(sock.into());
        return;
    }

    // tls.connect(options[, callback])
    if !options.is_object() {
        rv.set(v8::Object::new(scope).into());
        return;
    }
    let obj = match v8::Local::<v8::Object>::try_from(options) {
        Ok(o) => o,
        Err(_) => {
            rv.set(v8::Object::new(scope).into());
            return;
        }
    };
    let host = obj_string(scope, obj, "host")
        .or_else(|| obj_string(scope, obj, "hostname"))
        .unwrap_or_else(|| "localhost".to_string());
    let port = obj
        .get(scope, v8::String::new(scope, "port").unwrap().into())
        .and_then(|v| v.to_int32(scope))
        .map(|n| n.value() as u16)
        .unwrap_or(443);
    let servername = obj_string(scope, obj, "servername").unwrap_or_else(|| host.clone());
    let reject_unauthorized = obj
        .get(
            scope,
            v8::String::new(scope, "rejectUnauthorized").unwrap().into(),
        )
        .map(|v| {
            if v.is_undefined() || v.is_null() {
                true
            } else {
                v.is_true() || v.boolean_value(scope)
            }
        })
        .unwrap_or(true);
    let ca = obj_string(scope, obj, "ca");
    let listener = args.get(1);
    let sock = finish_tls_connect(
        scope,
        &host,
        port,
        &servername,
        reject_unauthorized,
        ca.as_deref(),
        listener,
    );
    rv.set(sock.into());
}

fn obj_string(scope: &mut v8::PinScope, obj: v8::Local<v8::Object>, key: &str) -> Option<String> {
    let k = v8::String::new(scope, key).unwrap();
    obj.get(scope, k.into())
        .filter(|v| v.is_string())
        .and_then(|v| v.to_string(scope))
        .map(|s| s.to_rust_string_lossy(scope))
}

fn finish_tls_connect<'a>(
    scope: &mut v8::PinScope<'a, '_>,
    host: &str,
    port: u16,
    servername: &str,
    reject_unauthorized: bool,
    ca: Option<&str>,
    listener: v8::Local<v8::Value>,
) -> v8::Local<'a, v8::Object> {
    let sock = v8::Object::new(scope);
    let destroyed_key = v8::String::new(scope, "destroyed").unwrap();
    sock.set(
        scope,
        destroyed_key.into(),
        v8::Boolean::new(scope, false).into(),
    );

    let authorized_key = v8::String::new(scope, "authorized").unwrap();
    let encrypted_key = v8::String::new(scope, "encrypted").unwrap();
    sock.set(
        scope,
        encrypted_key.into(),
        v8::Boolean::new(scope, true).into(),
    );

    match sync_tls_handshake(host, port, servername, reject_unauthorized, ca, 10) {
        Ok(()) => {
            sock.set(
                scope,
                authorized_key.into(),
                v8::Boolean::new(scope, true).into(),
            );
            if listener.is_function() {
                if let Ok(f) = v8::Local::<v8::Function>::try_from(listener) {
                    f.call(scope, sock.into(), &[]);
                }
            }
        }
        Err(e) => {
            sock.set(
                scope,
                authorized_key.into(),
                v8::Boolean::new(scope, false).into(),
            );
            let err_key = v8::String::new(scope, "authorizationError").unwrap();
            let msg = v8::String::new(scope, &format!("{e}")).unwrap();
            sock.set(scope, err_key.into(), msg.into());
        }
    }

    sock
}
