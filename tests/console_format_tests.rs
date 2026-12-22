//! `console` and `util.inspect` output, compared with output recorded from Node.js 22.

use std::fs;
use std::process::{Command, Output};
use tempfile::TempDir;

fn run_file(path: &str) -> Output {
    let output = Command::new(env!("CARGO_BIN_EXE_amber"))
        .args(["run", path])
        .env("NO_COLOR", "1")
        .output()
        .expect("run amber");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn run_in(dir: &TempDir, name: &str, source: &str) -> Output {
    let path = dir.path().join(name);
    fs::write(&path, source).unwrap();
    run_file(path.to_str().unwrap())
}

fn run(source: &str) -> String {
    let dir = TempDir::new().unwrap();
    String::from_utf8(run_in(&dir, "main.js", source).stdout).unwrap()
}

#[test]
fn matches_output_recorded_from_node_22() {
    let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/console_format");
    let expected = fs::read_to_string(format!("{fixtures}/values.node22.txt")).unwrap();
    let actual = String::from_utf8(run_file(&format!("{fixtures}/values.js")).stdout).unwrap();
    for (index, (actual, expected)) in actual.lines().zip(expected.lines()).enumerate() {
        assert_eq!(actual, expected, "line {}", index + 1);
    }
    assert_eq!(actual.lines().count(), expected.lines().count());
}

#[test]
fn console_and_util_share_one_formatter() {
    let output = run(r#"
        const util = require('util');
        const cycle = { map: new Map([['k', new Set([Symbol('s'), [-0]])]]) };
        cycle.self = cycle;
        for (const args of [[cycle], ['%s %o', 'x', cycle], [1, 'a', null], ['%d%%', 5, 'rest']]) {
          console.log(...args);
          console.log(util.format(...args));
        }
        class Point { [util.inspect.custom]() { return 'custom point'; } }
        console.log(new Point(), util.inspect(new Point()));
        util.inspect.defaultOptions.depth = 0;
        console.log({ a: { b: 1 } });
        "#);
    let (pairs, rest) = output.split_once("custom point").unwrap();
    assert!(pairs.contains("<ref *1>") && pairs.contains("Set(2) { Symbol(s), [Array] }"));
    assert!(
        pairs.ends_with("1 a null\n1 a null\n5% rest\n5% rest\n"),
        "{pairs}"
    );
    assert_eq!(rest, " custom point\n{ a: [Object] }\n");
}

#[test]
fn stderr_methods_format_like_log() {
    let dir = TempDir::new().unwrap();
    let output = run_in(
        &dir,
        "main.js",
        "console.error('%s:%i', 'e', 4.5, { a: [1] }); console.warn(new Map([[1, 2]]));",
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("e:4 { a: [ 1 ] }"), "{stderr}");
    assert!(stderr.contains("Map(1) { 1 => 2 }"), "{stderr}");
}

#[test]
fn worker_console_uses_the_same_formatter() {
    let output = run(r#"
        const { Worker } = require('worker_threads');
        const worker = new Worker('console.log("%s", "w", { a: [1, new Map([[1, 2]])] }, Symbol("x"))', { eval: true });
        "#);
    assert_eq!(output, "w { a: [ 1, Map(1) { 1 => 2 } ] } Symbol(x)\n");
}

#[test]
fn prints_module_namespaces() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("dep.mjs"),
        "export const a = 1; export default function foo() {}",
    )
    .unwrap();
    let output = run_in(
        &dir,
        "main.mjs",
        "import * as dep from './dep.mjs';\nconsole.log(dep);",
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "[Module: null prototype] { a: 1, default: [Function: foo] }\n"
    );
}

#[test]
fn errors_thrown_while_formatting_reach_the_caller() {
    let output = run(r#"
        const util = require('util');
        const bad = { [util.inspect.custom]() { throw new Error('boom'); } };
        for (const print of [console.log, console.error, util.inspect, util.format]) {
          try { print(bad); console.log('not thrown'); } catch (e) { console.log(e.message); }
        }
        "#);
    assert_eq!(output, "boom\n".repeat(4));
}

#[test]
fn unbounded_nesting_does_not_overflow_the_stack() {
    let output = run(r#"
        const util = require('util');
        let object = {}, array = [], proxy = {}, custom = {};
        for (let i = 0; i < 20000; i++) {
          object = { object };
          array = [array];
          proxy = new Proxy({ proxy }, {});
          const inner = custom;
          custom = { [util.inspect.custom]: (depth, options) => util.inspect(inner, options) };
        }
        for (const value of [object, array, proxy]) {
          const text = util.inspect(value, { depth: Infinity, showProxy: true });
          console.log(/Maximum call stack size exceeded|Proxy \[Array\]/.test(text));
        }
        try { util.inspect(custom, { depth: Infinity }); } catch (e) { console.log(e.name); }
        console.log('alive');
        "#);
    assert!(output.starts_with("true\ntrue\ntrue\n"), "{output}");
    assert!(output.ends_with("alive\n"), "{output}");
}

/// Crypto objects keep key material in ordinary properties, which Node does not expose.
#[test]
fn crypto_objects_do_not_print_key_material() {
    let output = run(r#"
        const crypto = require('crypto');
        const tls = require('tls');
        const util = require('util');
        const pem = crypto.generateKeyPairSync('rsa', {
          modulusLength: 2048,
          publicKeyEncoding: { type: 'spki', format: 'pem' },
          privateKeyEncoding: { type: 'pkcs8', format: 'pem' },
        }).privateKey;
        const key = Buffer.from('KEYMATERIALKEYMA');
        const iv = Buffer.alloc(16);
        const ecdh = crypto.createECDH('prime256v1');
        ecdh.generateKeys();
        const dh = crypto.createDiffieHellman(512);
        dh.generateKeys();
        const secrets = [
          'KEYMATERIAL', key.toString('hex'), key.toString('hex').replace(/..(?!$)/g, '$& '),
          key.toString('base64').slice(0, 16), 'PRIVATE KEY', pem.split('\n')[1],
          ecdh.getPrivateKey('hex'), dh.getPrivateKey('hex'),
        ];
        const objects = {
          secretKey: crypto.createSecretKey(key),
          privateKey: crypto.createPrivateKey(pem),
          hmac: crypto.createHmac('sha256', key),
          hmacString: crypto.createHmac('sha256', 'KEYMATERIALKEYMA'),
          cbc: crypto.createCipheriv('aes-128-cbc', key, iv),
          cbcDecipher: crypto.createDecipheriv('aes-128-cbc', key, iv),
          gcm: crypto.createCipheriv('aes-128-gcm', key, Buffer.alloc(12)),
          gcmDecipher: crypto.createDecipheriv('aes-128-gcm', key, Buffer.alloc(12)),
          ecdh,
          dh,
          sign: crypto.createSign('SHA256', pem),
          secureContext: tls.createSecureContext({ key: pem }),
        };
        for (const [name, object] of Object.entries(objects)) {
          const outputs = [
            util.format(object), util.format('%o', object), util.format('%O', { object }),
            util.inspect(object, { showHidden: true, depth: null }),
          ];
          for (const text of outputs)
            for (const secret of secrets)
              if (text.includes(secret)) console.log('leak:', name, text);
        }
        console.log(objects.secretKey.export('base64'), { _key: 1, pem: 2, privateKey: 3 });
        "#);
    assert_eq!(
        output,
        "S0VZTUFURVJJQUxLRVlNQQ== { _key: 1, pem: 2, privateKey: 3 }\n"
    );
}
