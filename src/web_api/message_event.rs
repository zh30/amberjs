// Preview: MessageEvent constructor. Not part of the G12 Stable events contract.

use rusty_v8 as v8;

/// Install the global `MessageEvent` constructor. Instances inherit `Event`.
pub fn setup_message_event_api(
    scope: &mut v8::ContextScope<v8::HandleScope>,
    _context: &v8::Local<v8::Context>,
) {
    let source = r#"
        (function () {
            if (typeof globalThis.MessageEvent === "function") return;
            const Base = typeof Event === "function" ? Event : Object;
            globalThis.MessageEvent = class MessageEvent extends Base {
                constructor(type, init = {}) {
                    if (arguments.length < 1) {
                        throw new TypeError("Failed to construct 'MessageEvent': 1 argument required, but only 0 present.");
                    }
                    super(String(type), init);
                    this.data = init && init.data !== undefined ? init.data : null;
                    this.origin = init && init.origin !== undefined ? String(init.origin) : "";
                    this.lastEventId = init && init.lastEventId !== undefined ? String(init.lastEventId) : "";
                    this.source = init && init.source !== undefined ? init.source : null;
                    this.ports = init && Array.isArray(init.ports) ? init.ports : [];
                }
            };
        })();
    "#;
    if let Some(code) = v8::String::new(scope, source) {
        if let Some(script) = v8::Script::compile(scope, code, None) {
            let _ = script.run(scope);
        }
    }
}
