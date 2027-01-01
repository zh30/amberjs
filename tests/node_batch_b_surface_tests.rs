//! V1 batch B (node-02): util / assert / events / process E-11 gap fixes.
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
fn util_is_deep_strict_equal_exported() {
    let code = r#"
        const util = require('util');
        [
          typeof util.isDeepStrictEqual,
          util.isDeepStrictEqual({ a: 1 }, { a: 1 }),
          util.isDeepStrictEqual({ a: 1 }, { a: 2 }),
          util.isDeepStrictEqual([1, 2], [1, 2])
        ].join('|');
    "#;
    assert_eq!(run(code), "function|true|false|true");
}

#[test]
#[serial]
fn assert_not_deep_strict_equal() {
    let code = r#"
        const assert = require('assert');
        assert.notDeepStrictEqual({ a: 1 }, { a: 2 });
        let msg = '';
        try { assert.notDeepStrictEqual({ x: 1 }, { x: 1 }); }
        catch (e) { msg = String(e.message); }
        [
          typeof assert.notDeepStrictEqual,
          msg.includes('not to be deeply equal')
        ].join('|');
    "#;
    assert_eq!(run(code), "function|true");
}

#[test]
#[serial]
fn events_get_event_listeners_matches_raw_listeners() {
    let code = r#"
        const events = require('events');
        const ee = new events();
        const a = () => 1;
        const b = () => 2;
        ee.on('ping', a);
        ee.once('ping', b);
        const listed = events.getEventListeners(ee, 'ping');
        [
          typeof events.getEventListeners,
          listed.length,
          listed[0] === a,
          typeof listed[1]
        ].join('|');
    "#;
    assert_eq!(run(code), "function|2|true|function");
}

#[test]
#[serial]
fn process_emit_warning_is_callable() {
    let code = r#"
        let warned = '';
        const orig = console.warn;
        console.warn = (line) => { warned = String(line); };
        process.emitWarning('batch-b');
        process.emitWarning('typed', 'DeprecationWarning');
        process.emitWarning('coded', { type: 'DeprecationWarning', code: 'AMBER_TEST' });
        console.warn = orig;
        [
          typeof process.emitWarning,
          warned.includes('DeprecationWarning'),
          warned.includes('AMBER_TEST'),
          warned.includes('coded')
        ].join('|');
    "#;
    assert_eq!(run(code), "function|true|true|true");
}
