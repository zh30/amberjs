//! Node.js `https` module — Preview TLS client + TLS-capable `createServer`.
//!
//! Client surface: [`docs/HTTPS_CLIENT_CONTRACT.md`](../../../docs/HTTPS_CLIENT_CONTRACT.md).
//! This is **not** Stable. Do not graduate without CURRENT_SCOPE Graduation Rule.

use anyhow::Result;
use rusty_v8 as v8;

use super::http::{
    attach_tls_options_to_server, build_http_server_object, populate_client_request_object,
};

pub fn setup_https_api(
    scope: &mut v8::ContextScope<v8::HandleScope>,
    context: &v8::Local<v8::Context>,
) -> Result<()> {
    let global = context.global(scope);
    let https = v8::Object::new(scope);

    // Agent / globalAgent stay the thin http copies (Preview Non-goals for pooling).
    let http_key = v8::String::new(scope, "http").unwrap();
    if let Some(http_val) = global.get(scope, http_key.into()) {
        if let Ok(http_obj) = v8::Local::<v8::Object>::try_from(http_val) {
            for name in ["Agent", "globalAgent"] {
                let key = v8::String::new(scope, name).unwrap();
                if let Some(val) = http_obj.get(scope, key.into()) {
                    https.set(scope, key.into(), val);
                }
            }
        }
    }

    let request = v8::FunctionTemplate::new(scope, https_request_callback);
    let request_fn = request.get_function(scope).unwrap();
    let request_key = v8::String::new(scope, "request").unwrap();
    https.set(scope, request_key.into(), request_fn.into());

    let get = v8::FunctionTemplate::new(scope, https_get_callback);
    let get_fn = get.get_function(scope).unwrap();
    let get_key = v8::String::new(scope, "get").unwrap();
    https.set(scope, get_key.into(), get_fn.into());

    let create_server = v8::FunctionTemplate::new(scope, https_create_server_callback);
    let create_server_fn = create_server.get_function(scope).unwrap();
    let create_server_key = v8::String::new(scope, "createServer").unwrap();
    https.set(scope, create_server_key.into(), create_server_fn.into());

    let tls_flag = v8::Boolean::new(scope, true);
    let tls_key = v8::String::new(scope, "_beeUsesTls").unwrap();
    https.set(scope, tls_key.into(), tls_flag.into());

    let key = v8::String::new(scope, "https").unwrap();
    global.set(scope, key.into(), https.into());
    Ok(())
}

fn https_request_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let options = args.get(0);
    let callback = args.get(1);
    let method = if options.is_object() {
        let key = v8::String::new(scope, "method").unwrap();
        if let Ok(obj) = v8::Local::<v8::Object>::try_from(options) {
            obj.get(scope, key.into())
                .and_then(|v| v.to_string(scope))
                .map(|s| s.to_rust_string_lossy(scope))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "GET".to_string())
        } else {
            "GET".to_string()
        }
    } else {
        "GET".to_string()
    };
    let req_obj = v8::Object::new(scope);
    populate_client_request_object(scope, req_obj, options, callback, &method, 443, true);
    retval.set(req_obj.into());
}

fn https_get_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let options = args.get(0);
    let callback = args.get(1);
    let req_obj = v8::Object::new(scope);
    populate_client_request_object(scope, req_obj, options, callback, "GET", 443, true);

    let end_key = v8::String::new(scope, "end").unwrap();
    if let Some(end_fn) = req_obj.get(scope, end_key.into()) {
        if end_fn.is_function() {
            if let Ok(f) = v8::Local::<v8::Function>::try_from(end_fn) {
                f.call(scope, req_obj.into(), &[]);
            }
        }
    }

    retval.set(req_obj.into());
}

fn https_create_server_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let (options, handler) = if args.get(0).is_function() {
        (v8::undefined(scope).into(), args.get(0))
    } else {
        (args.get(0), args.get(1))
    };

    let server_obj = build_http_server_object(scope);
    if handler.is_function() {
        let handler_key = v8::String::new(scope, "_requestHandler").unwrap();
        server_obj.set(scope, handler_key.into(), handler);
        let context = scope.get_current_context();
        let global = context.global(scope);
        let global_handler_key = v8::String::new(scope, "_httpServerRequestHandler").unwrap();
        global.set(scope, global_handler_key.into(), handler);
    }
    attach_tls_options_to_server(scope, server_obj, options);
    let tls_flag = v8::Boolean::new(scope, true);
    let tls_key = v8::String::new(scope, "_beeUsesTls").unwrap();
    server_obj.set(scope, tls_key.into(), tls_flag.into());
    retval.set(server_obj.into());
}
