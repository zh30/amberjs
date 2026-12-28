// Preview: URL.createObjectURL / revokeObjectURL blob URL store.
// Not part of the G10 Stable URL contract.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use anyhow::Result;
use rusty_v8 as v8;

use super::blob::blob_bytes_and_type;

struct BlobUrlEntry {
    bytes: Vec<u8>,
    mime: String,
}

static BLOB_URL_STORE: OnceLock<Mutex<HashMap<String, BlobUrlEntry>>> = OnceLock::new();

fn blob_url_store() -> &'static Mutex<HashMap<String, BlobUrlEntry>> {
    BLOB_URL_STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Look up a live `blob:` URL created by `URL.createObjectURL`.
pub fn lookup_blob_url(url: &str) -> Option<(Vec<u8>, String)> {
    let store = blob_url_store().lock().ok()?;
    store
        .get(url)
        .map(|entry| (entry.bytes.clone(), entry.mime.clone()))
}

fn throw_type_error(scope: &mut v8::PinScope, message: &str) {
    let text = v8::String::new(scope, message).unwrap();
    scope.throw_exception(v8::Exception::type_error(scope, text));
}

fn create_object_url_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if args.length() < 1 {
        throw_type_error(
            scope,
            "Failed to execute 'createObjectURL' on 'URL': 1 argument required, but only 0 present.",
        );
        return;
    }
    let Some(object) = args.get(0).to_object(scope) else {
        throw_type_error(
            scope,
            "Failed to execute 'createObjectURL' on 'URL': Overload resolution failed.",
        );
        return;
    };
    let Some((bytes, mime)) = blob_bytes_and_type(scope, object) else {
        throw_type_error(
            scope,
            "Failed to execute 'createObjectURL' on 'URL': Overload resolution failed.",
        );
        return;
    };
    let url = format!("blob:nodedata:{}", uuid::Uuid::new_v4());
    if let Ok(mut store) = blob_url_store().lock() {
        store.insert(url.clone(), BlobUrlEntry { bytes, mime });
    }
    let value = v8::String::new(scope, &url).unwrap();
    retval.set(value.into());
}

fn revoke_object_url_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    if args.length() < 1 {
        return;
    }
    let url = args
        .get(0)
        .to_string(scope)
        .map(|value| value.to_rust_string_lossy(scope))
        .unwrap_or_default();
    if let Ok(mut store) = blob_url_store().lock() {
        store.remove(&url);
    }
}

/// Install `URL.createObjectURL` and `URL.revokeObjectURL` on the global URL constructor.
pub fn setup_object_url_api(
    scope: &mut v8::ContextScope<v8::HandleScope>,
    context: &v8::Local<v8::Context>,
) -> Result<()> {
    let global = context.global(scope);
    let Some(url_value) = global.get(scope, v8::String::new(scope, "URL").unwrap().into()) else {
        return Ok(());
    };
    let Ok(url_ctor) = v8::Local::<v8::Object>::try_from(url_value) else {
        return Ok(());
    };

    let create_fn = v8::Function::new(scope, create_object_url_callback).unwrap();
    url_ctor.set(
        scope,
        v8::String::new(scope, "createObjectURL").unwrap().into(),
        create_fn.into(),
    );

    let revoke_fn = v8::Function::new(scope, revoke_object_url_callback).unwrap();
    url_ctor.set(
        scope,
        v8::String::new(scope, "revokeObjectURL").unwrap().into(),
        revoke_fn.into(),
    );
    Ok(())
}
