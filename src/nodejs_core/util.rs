// Node.js Util模块实现
/// 实用工具函数
use anyhow::Result;
use rusty_v8 as v8;

pub fn setup_util_api(
    scope: &mut v8::ContextScope<v8::HandleScope>,
    context: &v8::Local<v8::Context>,
) -> Result<()> {
    let global = context.global(scope);

    // Create util object
    let util_obj = v8::Object::new(scope);

    // console.* uses the same formatter; see `inspect.rs`.
    let inspect_instance = super::inspect::inspect_function(scope)
        .ok_or_else(|| anyhow::anyhow!("Failed to create util.inspect"))?;
    let inspect_key = v8::String::new(scope, "inspect").unwrap();
    util_obj.set(scope, inspect_key.into(), inspect_instance.into());

    let format_instance = v8::Function::new(scope, super::inspect::format_callback)
        .ok_or_else(|| anyhow::anyhow!("Failed to create util.format"))?;
    let format_key = v8::String::new(scope, "format").unwrap();
    util_obj.set(scope, format_key.into(), format_instance.into());

    let format_with_options_instance =
        v8::Function::new(scope, super::inspect::format_with_options_callback)
            .ok_or_else(|| anyhow::anyhow!("Failed to create util.formatWithOptions"))?;
    let format_with_options_key = v8::String::new(scope, "formatWithOptions").unwrap();
    util_obj.set(
        scope,
        format_with_options_key.into(),
        format_with_options_instance.into(),
    );

    // types object
    let types_obj = v8::Object::new(scope);
    let is_array_buffer_key = v8::String::new(scope, "isArrayBuffer").unwrap();
    let is_array_buffer_value = v8::FunctionTemplate::new(
        scope,
        |_scope: &mut v8::PinScope,
         args: v8::FunctionCallbackArguments,
         mut retval: v8::ReturnValue| {
            // Real V8 ArrayBuffer check (not SharedArrayBuffer / views).
            retval.set(v8::Boolean::new(_scope, args.get(0).is_array_buffer()).into());
        },
    )
    .get_function(scope)
    .unwrap();
    types_obj.set(
        scope,
        is_array_buffer_key.into(),
        is_array_buffer_value.into(),
    );

    let is_date_key = v8::String::new(scope, "isDate").unwrap();
    let is_date_value = v8::FunctionTemplate::new(
        scope,
        |_scope: &mut v8::PinScope,
         args: v8::FunctionCallbackArguments,
         mut retval: v8::ReturnValue| {
            retval.set(v8::Boolean::new(_scope, args.get(0).is_date()).into());
        },
    )
    .get_function(scope)
    .unwrap();
    types_obj.set(scope, is_date_key.into(), is_date_value.into());

    let is_regexp_key = v8::String::new(scope, "isRegExp").unwrap();
    let is_regexp_value = v8::FunctionTemplate::new(
        scope,
        |_scope: &mut v8::PinScope,
         args: v8::FunctionCallbackArguments,
         mut retval: v8::ReturnValue| {
            // Real V8 RegExp check (truthy Rust stub previously blocked the JS overlay).
            retval.set(v8::Boolean::new(_scope, args.get(0).is_reg_exp()).into());
        },
    )
    .get_function(scope)
    .unwrap();
    types_obj.set(scope, is_regexp_key.into(), is_regexp_value.into());

    let types_key = v8::String::new(scope, "types").unwrap();
    util_obj.set(scope, types_key.into(), types_obj.into());

    // isArray function
    let is_array_func = v8::FunctionTemplate::new(
        scope,
        |_scope: &mut v8::PinScope,
         args: v8::FunctionCallbackArguments,
         mut retval: v8::ReturnValue| {
            retval.set(v8::Boolean::new(_scope, args.get(0).is_array()).into());
        },
    )
    .get_function(scope)
    .unwrap();
    let is_array_key = v8::String::new(scope, "isArray").unwrap();
    util_obj.set(scope, is_array_key.into(), is_array_func.into());

    // isBoolean function
    let is_bool_func = v8::FunctionTemplate::new(
        scope,
        |_scope: &mut v8::PinScope,
         args: v8::FunctionCallbackArguments,
         mut retval: v8::ReturnValue| {
            retval.set(v8::Boolean::new(_scope, args.get(0).is_boolean()).into());
        },
    )
    .get_function(scope)
    .unwrap();
    let is_bool_key = v8::String::new(scope, "isBoolean").unwrap();
    util_obj.set(scope, is_bool_key.into(), is_bool_func.into());

    // isNull function
    let is_null_func = v8::FunctionTemplate::new(
        scope,
        |_scope: &mut v8::PinScope,
         args: v8::FunctionCallbackArguments,
         mut retval: v8::ReturnValue| {
            retval.set(v8::Boolean::new(_scope, args.get(0).is_null()).into());
        },
    )
    .get_function(scope)
    .unwrap();
    let is_null_key = v8::String::new(scope, "isNull").unwrap();
    util_obj.set(scope, is_null_key.into(), is_null_func.into());

    // isNumber function
    let is_number_func = v8::FunctionTemplate::new(
        scope,
        |_scope: &mut v8::PinScope,
         args: v8::FunctionCallbackArguments,
         mut retval: v8::ReturnValue| {
            retval.set(v8::Boolean::new(_scope, args.get(0).is_number()).into());
        },
    )
    .get_function(scope)
    .unwrap();
    let is_number_key = v8::String::new(scope, "isNumber").unwrap();
    util_obj.set(scope, is_number_key.into(), is_number_func.into());

    // isString function
    let is_string_func = v8::FunctionTemplate::new(
        scope,
        |_scope: &mut v8::PinScope,
         args: v8::FunctionCallbackArguments,
         mut retval: v8::ReturnValue| {
            retval.set(v8::Boolean::new(_scope, args.get(0).is_string()).into());
        },
    )
    .get_function(scope)
    .unwrap();
    let is_string_key = v8::String::new(scope, "isString").unwrap();
    util_obj.set(scope, is_string_key.into(), is_string_func.into());

    // is_undefined function
    let is_undefined_func = v8::FunctionTemplate::new(
        scope,
        |_scope: &mut v8::PinScope,
         args: v8::FunctionCallbackArguments,
         mut retval: v8::ReturnValue| {
            retval.set(v8::Boolean::new(_scope, args.get(0).is_undefined()).into());
        },
    )
    .get_function(scope)
    .unwrap();
    let is_undefined_key = v8::String::new(scope, "is_undefined").unwrap();
    util_obj.set(scope, is_undefined_key.into(), is_undefined_func.into());

    // isObject function
    let is_object_func = v8::FunctionTemplate::new(
        scope,
        |_scope: &mut v8::PinScope,
         args: v8::FunctionCallbackArguments,
         mut retval: v8::ReturnValue| {
            let val = args.get(0);
            retval.set(v8::Boolean::new(_scope, val.is_object() && !val.is_null()).into());
        },
    )
    .get_function(scope)
    .unwrap();
    let is_object_key = v8::String::new(scope, "isObject").unwrap();
    util_obj.set(scope, is_object_key.into(), is_object_func.into());

    // isFunction function
    let is_function_func = v8::FunctionTemplate::new(
        scope,
        |_scope: &mut v8::PinScope,
         args: v8::FunctionCallbackArguments,
         mut retval: v8::ReturnValue| {
            retval.set(v8::Boolean::new(_scope, args.get(0).is_function()).into());
        },
    )
    .get_function(scope)
    .unwrap();
    let is_function_key = v8::String::new(scope, "isFunction").unwrap();
    util_obj.set(scope, is_function_key.into(), is_function_func.into());

    // promisify function
    let promisify_func = v8::FunctionTemplate::new(
        scope,
        |_scope: &mut v8::PinScope,
         _args: v8::FunctionCallbackArguments,
         mut retval: v8::ReturnValue| {
            retval.set(v8::undefined(_scope).into());
        },
    )
    .get_function(scope)
    .unwrap();
    let promisify_key = v8::String::new(scope, "promisify").unwrap();
    util_obj.set(scope, promisify_key.into(), promisify_func.into());

    // debuglog function
    let debuglog_func = v8::FunctionTemplate::new(
        scope,
        |_scope: &mut v8::PinScope,
         _args: v8::FunctionCallbackArguments,
         mut retval: v8::ReturnValue| {
            retval.set(v8::undefined(_scope).into());
        },
    )
    .get_function(scope)
    .unwrap();
    let debuglog_key = v8::String::new(scope, "debuglog").unwrap();
    util_obj.set(scope, debuglog_key.into(), debuglog_func.into());

    // Set util as global
    let util_key = v8::String::new(scope, "util").unwrap();
    global.set(scope, util_key.into(), util_obj.into());

    let util_script = r#"
    (function() {
        if (!globalThis.util) {
            globalThis.util = {};
        }
        const util = globalThis.util;

        util.debuglog = function(section, callback) {
            function logger(...args) {}
            logger.enabled = false;
            return logger;
        };

        util.deprecate = function(fn, msg, code) {
            if (typeof fn !== 'function') {
                throw new TypeError('The "fn" argument must be of type function');
            }
            let warned = false;
            function deprecated(...args) {
                if (!warned) {
                    warned = true;
                    if (typeof process !== 'undefined' && typeof process.emitWarning === 'function') {
                        process.emitWarning(msg, 'DeprecationWarning', code);
                    }
                }
                if (new.target) {
                    return Reflect.construct(fn, args, new.target);
                }
                return fn.apply(this, args);
            }
            Object.setPrototypeOf(deprecated, fn);
            if (fn.prototype) {
                deprecated.prototype = fn.prototype;
            }
            return deprecated;
        };

        util.inherits = function(ctor, superCtor) {
            if (ctor === undefined || ctor === null)
                throw new TypeError('The constructor to "inherits" must not be empty');
            if (superCtor === undefined || superCtor === null)
                throw new TypeError('The super constructor to "inherits" must not be empty');
            if (superCtor.prototype === undefined)
                throw new TypeError('The super constructor to "inherits" must have a prototype');
            ctor.super_ = superCtor;
            if (!ctor.prototype) ctor.prototype = Object.create(superCtor.prototype);
            else Object.setPrototypeOf(ctor.prototype, superCtor.prototype);
        };

        util.callbackify = function(original) {
            if (typeof original !== 'function') {
                throw new TypeError('The "original" argument must be of type function');
            }
            return function(...args) {
                const cb = args.pop();
                if (typeof cb !== 'function') {
                    throw new TypeError('The last argument must be of type function');
                }
                Reflect.apply(original, this, args).then(
                    ret => { cb(null, ret); },
                    rej => { cb(rej); }
                );
            };
        };

        const kCustomPromisify = Symbol.for('nodejs.util.promisify.custom');
        util.promisify = function(original) {
            if (typeof original !== 'function') {
                throw new TypeError('The "original" argument must be of type function');
            }
            if (original[kCustomPromisify]) {
                return original[kCustomPromisify];
            }
            function fn(...args) {
                return new Promise((resolve, reject) => {
                    try {
                        original.call(this, ...args, (err, ...values) => {
                            if (err) {
                                return reject(err);
                            }
                            if (values.length <= 1) {
                                resolve(values[0]);
                            } else {
                                resolve(values);
                            }
                        });
                    } catch (err) {
                        reject(err);
                    }
                });
            }
            Object.setPrototypeOf(fn, Object.getPrototypeOf(original));
            Object.defineProperties(fn, Object.getOwnPropertyDescriptors(original));
            return fn;
        };
        util.promisify.custom = kCustomPromisify;

        // Same expression as Node's lib/internal/util/inspect.js (from ansi-regex).
        const ansiPattern = new RegExp(
            '[\\u001B\\u009B][[\\]()#;?]*' +
            '(?:(?:(?:(?:;[-a-zA-Z\\d\\/\\#&.:=?%@~_]+)*' +
            '|[a-zA-Z\\d]+(?:;[-a-zA-Z\\d\\/\\#&.:=?%@~_]*)*)?' +
            '(?:\\u0007|\\u001B\\u005C|\\u009C))' +
            '|(?:(?:\\d{1,4}(?:;\\d{0,4})*)?' +
            '[\\dA-PR-TZcf-ntqry=><~]))', 'g');
        util.isDeepStrictEqual = function isDeepStrictEqual(a, b) {
            const seen = new WeakMap();
            function inner(x, y) {
                if (x === y) return true;
                if (x === null || y === null) return x === y;
                if (typeof x !== typeof y) return false;
                if (Array.isArray(x)) {
                    if (!Array.isArray(y) || x.length !== y.length) return false;
                    let map = seen.get(x);
                    if (map && map.has(y)) return true;
                    if (!map) {
                        map = new WeakSet();
                        seen.set(x, map);
                    }
                    map.add(y);
                    for (let i = 0; i < x.length; i++) {
                        if (!inner(x[i], y[i])) return false;
                    }
                    return true;
                }
                if (typeof x === 'object') {
                    if (typeof y !== 'object') return false;
                    let map = seen.get(x);
                    if (map && map.has(y)) return true;
                    if (!map) {
                        map = new WeakSet();
                        seen.set(x, map);
                    }
                    map.add(y);
                    const keysX = Object.keys(x);
                    const keysY = Object.keys(y);
                    if (keysX.length !== keysY.length) return false;
                    for (const key of keysX) {
                        if (!Object.prototype.hasOwnProperty.call(y, key)) return false;
                        if (!inner(x[key], y[key])) return false;
                    }
                    return true;
                }
                return false;
            }
            return inner(a, b);
        };

        util.stripVTControlCharacters = function stripVTControlCharacters(str) {
            if (typeof str !== 'string') {
                const error = new TypeError('The "str" argument must be of type string');
                error.code = 'ERR_INVALID_ARG_TYPE';
                throw error;
            }
            return str.replace(ansiPattern, '');
        };

        util.isUndefined = function(v) { return v === undefined; };

        // Node 22+ terminal styling (inquirer and others import as named export).
        if (typeof util.styleText !== 'function') {
            const ansi = {
                reset: '\u001b[0m',
                bold: '\u001b[1m',
                red: '\u001b[31m',
                green: '\u001b[32m',
                yellow: '\u001b[33m',
                blue: '\u001b[34m',
                magenta: '\u001b[35m',
                cyan: '\u001b[36m',
                white: '\u001b[37m',
                gray: '\u001b[90m',
                grey: '\u001b[90m',
            };
            util.styleText = function(style, text) {
                const styles = Array.isArray(style) ? style : [style];
                let open = '';
                for (const s of styles) {
                    if (ansi[s]) open += ansi[s];
                }
                return open ? open + String(text) + ansi.reset : String(text);
            };
        }

        if (!util.types) {
            util.types = {};
        }
        const types = util.types;
        types.isAnyArrayBuffer = types.isAnyArrayBuffer || (v => v instanceof ArrayBuffer || (typeof SharedArrayBuffer !== 'undefined' && v instanceof SharedArrayBuffer));
        types.isArrayBuffer = types.isArrayBuffer || (v => v instanceof ArrayBuffer);
        types.isArgumentsObject = types.isArgumentsObject || (v => Object.prototype.toString.call(v) === '[object Arguments]');
        types.isAsyncFunction = types.isAsyncFunction || (v => typeof v === 'function' && v.constructor && v.constructor.name === 'AsyncFunction');
        types.isBooleanObject = types.isBooleanObject || (v => typeof v === 'object' && v !== null && Object.prototype.toString.call(v) === '[object Boolean]');
        types.isBoxedPrimitive = types.isBoxedPrimitive || (v => typeof v === 'object' && v !== null && (v instanceof Number || v instanceof String || v instanceof Boolean || v instanceof Symbol || (typeof BigInt !== 'undefined' && v instanceof BigInt)));
        types.isDataView = types.isDataView || (v => v instanceof DataView);
        types.isDate = types.isDate || (v => v instanceof Date);
        types.isGeneratorFunction = types.isGeneratorFunction || (v => typeof v === 'function' && v.constructor && v.constructor.name === 'GeneratorFunction');
        types.isMap = types.isMap || (v => v instanceof Map);
        types.isNativeError = types.isNativeError || (v => v instanceof Error);
        types.isNumberObject = types.isNumberObject || (v => typeof v === 'object' && v !== null && Object.prototype.toString.call(v) === '[object Number]');
        types.isPromise = types.isPromise || (v => v instanceof Promise || (v && typeof v.then === 'function'));
        types.isRegExp = types.isRegExp || (v => v instanceof RegExp);
        types.isSet = types.isSet || (v => v instanceof Set);
        types.isStringObject = types.isStringObject || (v => typeof v === 'object' && v !== null && Object.prototype.toString.call(v) === '[object String]');
        types.isSymbolObject = types.isSymbolObject || (v => typeof v === 'object' && v !== null && Object.prototype.toString.call(v) === '[object Symbol]');
        types.isTypedArray = types.isTypedArray || (v => ArrayBuffer.isView(v) && !(v instanceof DataView));
        types.isWeakMap = types.isWeakMap || (v => v instanceof WeakMap);
        types.isWeakSet = types.isWeakSet || (v => v instanceof WeakSet);
        types.isProxy = types.isProxy || (() => false);
    })();
    "#;
    if let Some(code) = v8::String::new(scope, util_script) {
        if let Some(script) = v8::Script::compile(scope, code, None) {
            let _ = script.run(scope);
        }
    }

    Ok(())
}
