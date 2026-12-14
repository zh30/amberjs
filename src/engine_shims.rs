//! Host-side ECMAScript shims for gaps V8 leaves in otherwise shipped features.
//!
//! Installed on the main realm and on every `$262.createRealm()` context so
//! cross-realm checks see one shim per realm:
//!
//! * `legacy-regexp` (Annex B legacy static accessors): V8 exposes `RegExp.$1`
//!   etc. with a callable setter and without the `SameValue(%RegExp%, this)`
//!   receiver check. The shim wraps the native accessors; the match state still
//!   comes from V8.
//! * Function-source masking: Amber-defined polyfills (`Promise.try`,
//!   `Promise.allKeyed`, `Iterator.prototype.includes`, ...) are plain JS
//!   functions, so `Function.prototype.toString` would leak their source. The
//!   mask makes them print as `NativeFunction`, as the spec requires of
//!   built-in function objects.
//!
//! Non-goals: replacing the `Function.prototype.caller`/`arguments` poison pills
//! with `%ThrowTypeError%` (tried; V8 relies on the native accessors for sloppy
//! `f.caller` semantics and `built-ins/Function/15.3.5.4_2-*gs` regress); the
//! `[[LegacyFeaturesEnabled]]` invalidation of the legacy statics after a
//! subclass/cross-realm match (V8 tracks one global last-match record); and
//! `Error.prototype.stack` (V8 installs an own `stack` on every
//! instance, which JS cannot remove).

use anyhow::Result;
use rusty_v8 as v8;

pub const LEGACY_REGEXP_JS: &str = r#"
(function () {
  'use strict';
  if (typeof RegExp !== 'function') {
    return;
  }
  var RegExpCtor = RegExp;
  var RegExpProto = RegExp.prototype;
  var gopd = Object.getOwnPropertyDescriptor;
  var defineProperty = Object.defineProperty;
  var getPrototypeOf = Object.getPrototypeOf;
  var apply = Reflect.apply;

  // [name, hasSetter]
  var legacy = [
    ['$1', false], ['$2', false], ['$3', false], ['$4', false], ['$5', false],
    ['$6', false], ['$7', false], ['$8', false], ['$9', false],
    ['input', true], ['$_', true],
    ['lastMatch', false], ['$&', false],
    ['lastParen', false], ['$+', false],
    ['leftContext', false], ['$`', false],
    ['rightContext', false], ["$'", false]
  ];

  function install(name, hasSetter) {
    var native = gopd(RegExpCtor, name);
    if (!native || typeof native.get !== 'function') {
      return;
    }
    var nativeGet = native.get;
    var nativeSet = native.set;
    if (hasSetter && typeof nativeSet !== 'function') {
      return;
    }
    var holder;
    if (hasSetter) {
      holder = {
        get [name]() {
          if (this !== RegExpCtor) {
            throw new TypeError('RegExp.' + name + ' getter called on incompatible receiver');
          }
          return apply(nativeGet, RegExpCtor, []);
        },
        set [name](value) {
          if (this !== RegExpCtor) {
            throw new TypeError('RegExp.' + name + ' setter called on incompatible receiver');
          }
          apply(nativeSet, RegExpCtor, [value]);
        }
      };
    } else {
      holder = {
        get [name]() {
          if (this !== RegExpCtor) {
            throw new TypeError('RegExp.' + name + ' getter called on incompatible receiver');
          }
          return apply(nativeGet, RegExpCtor, []);
        }
      };
    }
    var shimmed = gopd(holder, name);
    defineProperty(RegExpCtor, name, {
      get: shimmed.get,
      set: shimmed.set,
      enumerable: false,
      configurable: true
    });
  }

  for (var i = 0; i < legacy.length; i++) {
    install(legacy[i][0], legacy[i][1]);
  }

  // RegExp.prototype.compile is only defined for instances created by the
  // current realm's %RegExp% itself ([[LegacyFeaturesEnabled]]); approximated
  // by the instance's [[Prototype]] being %RegExp.prototype%.
  var nativeCompile = RegExpProto.compile;
  var sourceDesc = gopd(RegExpProto, 'source');
  if (typeof nativeCompile === 'function' && sourceDesc && typeof sourceDesc.get === 'function') {
    var sourceGetter = sourceDesc.get;
    var compileHolder = {
      compile(pattern, flags) {
        if (this !== RegExpProto && typeof this === 'object' && this !== null) {
          var isRegExp = true;
          try {
            apply(sourceGetter, this, []);
          } catch (_) {
            isRegExp = false;
          }
          if (isRegExp && getPrototypeOf(this) !== RegExpProto) {
            throw new TypeError(
              'RegExp.prototype.compile cannot be used on subclass or cross-realm RegExp instances'
            );
          }
        }
        return apply(nativeCompile, this, [pattern, flags]);
      }
    };
    var compileDesc = gopd(RegExpProto, 'compile');
    defineProperty(RegExpProto, 'compile', {
      value: compileHolder.compile,
      writable: compileDesc.writable,
      enumerable: compileDesc.enumerable,
      configurable: compileDesc.configurable
    });
  }
})();
"#;

pub const NATIVE_MASK_JS: &str = r#"
(function () {
  'use strict';
  var FunctionProto = Function.prototype;
  var nativeToString = FunctionProto.toString;
  var masked = new WeakMap();
  var visited = new WeakSet();
  var gopd = Object.getOwnPropertyDescriptor;
  var ownKeys = Reflect.ownKeys;
  var apply = Reflect.apply;
  var nativeText = /\{\s*\[native code\]\s*\}\s*$/;
  var validName = /^(?:(?:get|set) )?[A-Za-z_$][A-Za-z0-9_$]*$/;

  function nativeSource(fn) {
    var desc = gopd(fn, 'name');
    var name = desc && typeof desc.value === 'string' ? desc.value : '';
    if (name !== '' && !validName.test(name)) {
      name = '';
    }
    return 'function ' + name + '() { [native code] }';
  }

  function mask(fn) {
    if (typeof fn !== 'function' || visited.has(fn)) {
      return;
    }
    visited.add(fn);
    var text;
    try {
      text = apply(nativeToString, fn, []);
    } catch (_) {
      return;
    }
    if (!nativeText.test(text)) {
      masked.set(fn, nativeSource(fn));
    }
  }

  function maskWithPrototype(fn) {
    if (typeof fn !== 'function') {
      return;
    }
    mask(fn);
    var protoDesc = gopd(fn, 'prototype');
    if (protoDesc && 'value' in protoDesc) {
      var proto = protoDesc.value;
      if (typeof proto === 'object' && proto !== null && !scannedPrototypes.has(proto)) {
        scannedPrototypes.add(proto);
        var keys = ownKeys(proto);
        for (var i = 0; i < keys.length; i++) {
          var d = gopd(proto, keys[i]);
          if (d && 'value' in d) {
            mask(d.value);
          }
        }
      }
    }
  }

  var scannedPrototypes = new WeakSet();

  function scan(target) {
    if (target === undefined || target === null) {
      return;
    }
    var keys = ownKeys(target);
    for (var i = 0; i < keys.length; i++) {
      var desc = gopd(target, keys[i]);
      if (!desc) {
        continue;
      }
      if ('value' in desc) {
        maskWithPrototype(desc.value);
      } else {
        maskWithPrototype(desc.get);
        maskWithPrototype(desc.set);
      }
    }
  }

  var roots = [
    typeof Object === 'function' ? Object : undefined,
    typeof Promise === 'function' ? Promise : undefined,
    typeof Iterator === 'function' ? Iterator : undefined,
    typeof Iterator === 'function' ? Iterator.prototype : undefined,
    typeof RegExp === 'function' ? RegExp : undefined,
    typeof RegExp === 'function' ? RegExp.prototype : undefined
  ];
  for (var r = 0; r < roots.length; r++) {
    scan(roots[r]);
  }

  var holder = {
    toString() {
      if (typeof this === 'function') {
        var text = masked.get(this);
        if (text !== undefined) {
          return text;
        }
      }
      return apply(nativeToString, this, []);
    }
  };
  var patched = holder.toString;
  masked.set(patched, 'function toString() { [native code] }');
  var desc = gopd(FunctionProto, 'toString');
  Object.defineProperty(FunctionProto, 'toString', {
    value: patched,
    writable: desc.writable,
    enumerable: desc.enumerable,
    configurable: desc.configurable
  });
})();
"#;

fn run_js(
    scope: &mut v8::ContextScope<'_, '_, v8::HandleScope<'_>>,
    label: &str,
    source: &str,
) -> Result<()> {
    let code = v8::String::new(scope, source)
        .ok_or_else(|| anyhow::anyhow!("oom installing {label} shim"))?;
    let script = v8::Script::compile(scope, code, None)
        .ok_or_else(|| anyhow::anyhow!("failed to compile {label} shim"))?;
    script
        .run(scope)
        .ok_or_else(|| anyhow::anyhow!("{label} shim threw"))?;
    Ok(())
}

/// Install shims in the current context. Call after the other host polyfills so
/// the native-source mask can see them.
pub fn install(scope: &mut v8::ContextScope<'_, '_, v8::HandleScope<'_>>) -> Result<()> {
    run_js(scope, "legacy-regexp", LEGACY_REGEXP_JS)?;
    run_js(scope, "native-mask", NATIVE_MASK_JS)?;
    Ok(())
}
