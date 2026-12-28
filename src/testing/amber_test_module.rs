//! `amber:test` module installer.
//!
//! `amber test` publishes the live harness on `globalThis.__amber_test`.
//! Outside that runner the module still exports `describe` / `it` / `expect`
//! so `require('amber:test')` and `import from 'amber:test'` resolve.

use anyhow::Result;
use rusty_v8 as v8;

/// Install `globalThis.__amber_test` once per context.
pub fn setup_amber_test_api(
    scope: &mut v8::ContextScope<v8::HandleScope>,
    context: &v8::Local<v8::Context>,
) -> Result<()> {
    let global = context.global(scope);
    let existing_key = v8::String::new(scope, "__amber_test").unwrap();
    if let Some(existing) = global.get(scope, existing_key.into()) {
        if existing.is_object() {
            return Ok(());
        }
    }

    let source = v8::String::new(scope, AMBER_TEST_MODULE_JS).unwrap();
    let script = v8::Script::compile(scope, source, None)
        .ok_or_else(|| anyhow::anyhow!("failed to compile amber:test module"))?;
    script
        .run(scope)
        .ok_or_else(|| anyhow::anyhow!("failed to install amber:test module"))?;
    Ok(())
}

const AMBER_TEST_MODULE_JS: &str = r#"
(function () {
    function reuseHarness() {
        const existing = globalThis.__amber_test;
        if (existing && typeof existing.describe === 'function' && typeof existing.expect === 'function') {
            return existing;
        }
        if (typeof globalThis.describe === 'function' && typeof globalThis.expect === 'function') {
            return {
                describe: globalThis.describe,
                it: globalThis.it || globalThis.test,
                test: globalThis.test || globalThis.it,
                expect: globalThis.expect,
                beforeEach: globalThis.beforeEach,
                afterEach: globalThis.afterEach,
                beforeAll: globalThis.beforeAll,
                afterAll: globalThis.afterAll
            };
        }
        return null;
    }

    function deepEqual(actual, expected) {
        if (Object.is(actual, expected)) return true;
        if (typeof actual !== typeof expected) return false;
        if (actual === null || expected === null) return actual === expected;
        if (typeof actual !== 'object') return false;
        if (Array.isArray(actual) !== Array.isArray(expected)) return false;
        const actualKeys = Object.keys(actual);
        const expectedKeys = Object.keys(expected);
        if (actualKeys.length !== expectedKeys.length) return false;
        for (const key of actualKeys) {
            if (!Object.prototype.hasOwnProperty.call(expected, key)) return false;
            if (!deepEqual(actual[key], expected[key])) return false;
        }
        return true;
    }

    function fail(message) {
        throw new Error(message);
    }

    function createExpect(actual, negated) {
        const api = {
            get not() {
                return createExpect(actual, !negated);
            },
            toBe(expected) {
                const pass = Object.is(actual, expected);
                if (pass === negated) {
                    fail('expected ' + String(actual) + (negated ? ' not' : '') + ' to be ' + String(expected));
                }
            },
            toEqual(expected) {
                const pass = deepEqual(actual, expected);
                if (pass === negated) {
                    fail('expected ' + JSON.stringify(actual) + (negated ? ' not' : '') + ' to equal ' + JSON.stringify(expected));
                }
            },
            toBeTruthy() {
                const pass = Boolean(actual);
                if (pass === negated) {
                    fail('expected ' + String(actual) + (negated ? ' not' : '') + ' to be truthy');
                }
            },
            toBeFalsy() {
                const pass = !actual;
                if (pass === negated) {
                    fail('expected ' + String(actual) + (negated ? ' not' : '') + ' to be falsy');
                }
            },
            toContain(expected) {
                const pass = actual != null && typeof actual.includes === 'function' && actual.includes(expected);
                if (pass === negated) {
                    fail('expected ' + String(actual) + (negated ? ' not' : '') + ' to contain ' + String(expected));
                }
            },
            toHaveLength(expected) {
                const pass = actual != null && actual.length === expected;
                if (pass === negated) {
                    fail('expected length ' + (actual && actual.length) + (negated ? ' not' : '') + ' to be ' + expected);
                }
            },
            toThrow(expected) {
                if (typeof actual !== 'function') {
                    fail('toThrow expects a function');
                }
                let thrown = null;
                try {
                    actual();
                } catch (error) {
                    thrown = error;
                }
                const pass = thrown !== null && (
                    expected === undefined
                    || (expected instanceof RegExp && expected.test(String(thrown && thrown.message || thrown)))
                    || String(thrown && thrown.message || thrown).includes(String(expected))
                );
                if (pass === negated) {
                    fail(negated ? 'expected function not to throw' : 'expected function to throw');
                }
            }
        };
        return api;
    }

    function runSuite(callback) {
        if (typeof callback !== 'function') {
            throw new Error('callback must be a function');
        }
        callback();
    }

    const reused = reuseHarness();
    const describe = reused ? reused.describe : function describe(name, callback) {
        runSuite(callback);
    };
    const test = reused ? reused.test : function test(name, callback) {
        runSuite(callback);
    };
    const it = reused ? reused.it : test;
    const expect = reused ? reused.expect : function expect(actual) {
        return createExpect(actual, false);
    };
    const beforeEach = reused && reused.beforeEach ? reused.beforeEach : function beforeEach(callback) {
        runSuite(callback);
    };
    const afterEach = reused && reused.afterEach ? reused.afterEach : function afterEach(callback) {
        runSuite(callback);
    };
    const beforeAll = reused && reused.beforeAll ? reused.beforeAll : function beforeAll(callback) {
        runSuite(callback);
    };
    const afterAll = reused && reused.afterAll ? reused.afterAll : function afterAll(callback) {
        runSuite(callback);
    };

    const api = {
        describe,
        it,
        test,
        expect,
        beforeEach,
        afterEach,
        beforeAll,
        afterAll
    };
    api.default = api;
    globalThis.__amber_test = api;
})();
"#;
