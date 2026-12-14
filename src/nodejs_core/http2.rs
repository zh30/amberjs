//! Node.js `http2` module: the JS API lives in `secure/js/http2.js`, backed by the `h2` crate in
//! `secure/h2_engine.rs`.
//!
//! Contract: [`docs/HTTP2_CONTRACT.md`](../../../docs/HTTP2_CONTRACT.md).

use anyhow::Result;
use rusty_v8 as v8;

pub fn setup_http2_api(
    scope: &mut v8::ContextScope<v8::HandleScope>,
    context: &v8::Local<v8::Context>,
) -> Result<()> {
    super::secure::install_core(scope, context)
}
