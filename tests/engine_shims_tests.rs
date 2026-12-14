//! `src/engine_shims.rs`: legacy-regexp receiver checks and native-source mask.

use serial_test::serial;
use std::fs;
use std::process::Command;
use tempfile::tempdir;

fn run_js(source: &str) -> (bool, String, String) {
    let dir = tempdir().unwrap();
    let file = dir.path().join("t.js");
    fs::write(&file, source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_amber"))
        .arg("run")
        .arg(&file)
        .output()
        .expect("spawn amber");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
#[serial]
fn legacy_regexp_statics_still_work_on_the_constructor() {
    let (ok, out, err) = run_js(
        r#"
/(b)(c)/.exec('abcd');
console.log([RegExp.$1, RegExp.$2, RegExp.lastMatch, RegExp['$&'], RegExp.leftContext,
             RegExp.rightContext, RegExp.lastParen, RegExp.input].join('|'));
"#,
    );
    assert!(ok, "stderr: {err}");
    assert_eq!(out.trim(), "b|c|bc|bc|a|d|c|abcd");
}

#[test]
#[serial]
fn legacy_regexp_accessors_reject_non_constructor_receivers() {
    let (ok, out, err) = run_js(
        r#"
const results = [];
class Sub extends RegExp {}
for (const name of ['$1', 'input', '$_', 'lastMatch', "$'"]) {
  const desc = Object.getOwnPropertyDescriptor(RegExp, name);
  let subclass = 'no-throw';
  try { Sub[name]; } catch (e) { subclass = e.constructor.name; }
  let receiver = 'no-throw';
  try { desc.get.call({}); } catch (e) { receiver = e.constructor.name; }
  results.push(name + ':' + subclass + ':' + receiver + ':' + desc.enumerable + ':' + desc.configurable);
}
const readOnly = Object.getOwnPropertyDescriptor(RegExp, '$1');
results.push('setter-$1=' + readOnly.set);
results.push('setter-input=' + typeof Object.getOwnPropertyDescriptor(RegExp, 'input').set);
console.log(results.join('\n'));
"#,
    );
    assert!(ok, "stderr: {err}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "$1:TypeError:TypeError:false:true");
    assert_eq!(lines[1], "input:TypeError:TypeError:false:true");
    assert_eq!(lines[2], "$_:TypeError:TypeError:false:true");
    assert_eq!(lines[3], "lastMatch:TypeError:TypeError:false:true");
    assert_eq!(lines[4], "$':TypeError:TypeError:false:true");
    assert_eq!(lines[5], "setter-$1=undefined");
    assert_eq!(lines[6], "setter-input=function");
}

#[test]
#[serial]
fn regexp_compile_rejects_subclass_instances_but_keeps_plain_regexps() {
    let (ok, out, err) = run_js(
        r#"
const plain = /a/g;
const same = plain.compile('b', 'i');
let sub = 'no-throw';
try { new (class extends RegExp {})('x').compile(); } catch (e) { sub = e.constructor.name; }
let nonRegExp = 'no-throw';
try { RegExp.prototype.compile.call({}); } catch (e) { nonRegExp = e.constructor.name; }
console.log([same === plain, plain.source, plain.flags, sub, nonRegExp,
             RegExp.prototype.compile.length].join('|'));
"#,
    );
    assert!(ok, "stderr: {err}");
    assert_eq!(out.trim(), "true|b|i|TypeError|TypeError|2");
}

#[test]
#[serial]
fn host_polyfills_print_as_native_functions() {
    let (ok, out, err) = run_js(
        r#"
const native = /^function (?:(?:get|set) )?(?:[A-Za-z_$][\w$]*)?\(\) \{ \[native code\] \}$/;
const targets = {
  'Promise.try': Promise.try,
  'Promise.allKeyed': Promise.allKeyed,
  'Iterator.prototype.chunks': Iterator.prototype.chunks,
  'RegExp.$1 getter': Object.getOwnPropertyDescriptor(RegExp, '$1').get,
  'RegExp.prototype.compile': RegExp.prototype.compile,
  'Function.prototype.toString': Function.prototype.toString,
};
const bad = Object.entries(targets)
  .filter(([, fn]) => typeof fn !== 'function' || !native.test(Function.prototype.toString.call(fn)))
  .map(([name]) => name);
function userFn(a) { return a + 1; }
console.log(bad.length === 0 ? 'ok' : 'bad:' + bad.join(','));
console.log(Function.prototype.toString.call(userFn).includes('return a + 1') ? 'user-ok' : 'user-masked');
let nonFn = 'no-throw';
try { Function.prototype.toString.call({}); } catch (e) { nonFn = e.constructor.name; }
console.log(nonFn);
"#,
    );
    assert!(ok, "stderr: {err}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines, ["ok", "user-ok", "TypeError"], "stderr: {err}");
}

#[test]
#[serial]
fn non_extensible_objects_reject_new_private_fields() {
    let (ok, out, err) = run_js(
        r#"
class Base { constructor(o) { return o; } }
class Stamp extends Base { #x = 1; static has(o) { return #x in o; } }
const sealed = Object.preventExtensions({});
let r = 'no-throw';
try { new Stamp(sealed); } catch (e) { r = e.constructor.name; }
const open = new Stamp({});
console.log(r + '|' + Stamp.has(sealed) + '|' + Stamp.has(open));
"#,
    );
    assert!(ok, "stderr: {err}");
    assert_eq!(out.trim(), "TypeError|false|true");
}
