//! Node.js `tls` module: the JS API lives in `secure/js/tls.js`, backed by the rustls engine in
//! `secure/tls_engine.rs`.
//!
//! Contract: [`docs/TLS_CONTRACT.md`](../../../docs/TLS_CONTRACT.md).

use anyhow::Result;
use rusty_v8 as v8;

pub fn setup_tls_api(
    scope: &mut v8::ContextScope<v8::HandleScope>,
    context: &v8::Local<v8::Context>,
) -> Result<()> {
    super::secure::install_core(scope, context)
}
