//! Remaining node-05 builtins: slash modules, v8, console, punycode, pipeline.
use amberjs::nodejs_core::commonjs_resolver::{
    is_builtin_module, resolve_commonjs_module, ResolvedModule,
};
use amberjs::runtime_minimal::MinimalRuntime;
use serial_test::serial;
use std::process::Command;

fn run(code: &str) -> String {
    let mut runtime = MinimalRuntime::new().expect("runtime");
    runtime
        .execute_code(code)
        .unwrap_or_else(|err| panic!("Execution failed: {err}"))
        .trim()
        .to_string()
}

const MODULES: &[&str] = &[
    "v8",
    "console",
    "punycode",
    "path/posix",
    "path/win32",
    "dns/promises",
    "util/types",
    "stream/web",
    "stream/consumers",
    "readline/promises",
];

#[test]
fn resolver_treats_remaining_node05_names_as_builtins() {
    let dir = std::env::temp_dir();
    for name in MODULES {
        assert!(is_builtin_module(name), "{name}");
        assert!(is_builtin_module(&format!("node:{name}")), "node:{name}");
        match resolve_commonjs_module(name, &dir).unwrap() {
            ResolvedModule::Builtin(resolved) => assert_eq!(resolved, *name),
            ResolvedModule::File(path) => panic!("expected builtin {name}, got {}", path.display()),
        }
    }
}

#[test]
#[serial]
fn require_remaining_node05_modules() {
    let output = run(r#"
        const posix = require('path/posix');
        const win32 = require('node:path/win32');
        const types = require('util/types');
        const web = require('stream/web');
        const consumers = require('stream/consumers');
        const dnsPromises = require('dns/promises');
        const dns = require('dns');
        const v8 = require('v8');
        const consoleMod = require('console');
        const punycode = require('punycode');
        const readlinePromises = require('readline/promises');
        [
          posix.sep === '/',
          win32.sep === '\\',
          types.isDate(new Date()) === true,
          typeof web.ReadableStream === 'function',
          web.ReadableStream !== ReadableStream,
          typeof consumers.text === 'function',
          typeof dnsPromises.lookup === 'function',
          typeof dnsPromises.resolve === 'function',
          dns.promises === dnsPromises,
          typeof v8.getHeapStatistics === 'function',
          typeof v8.getHeapStatistics().used_heap_size === 'number',
          consoleMod === console,
          punycode.toASCII('mañana.com').includes('xn--'),
          typeof readlinePromises.createInterface === 'function'
        ].join('|');
        "#);
    assert_eq!(
        output,
        "true|true|true|true|true|true|true|true|true|true|true|true|true|true"
    );
}

#[test]
#[serial]
fn unimplemented_v8_serialize_throws() {
    let output = run(r#"
        try {
          require('v8').serialize({ a: 1 });
          'no-throw';
        } catch (err) {
          String(err.code || err.message);
        }
        "#);
    assert!(
        output.contains("ERR_METHOD_NOT_IMPLEMENTED") || output.contains("not implemented"),
        "got {output}"
    );
}

#[test]
fn cli_require_and_esm_import_subpaths() {
    let dir = tempfile::tempdir().expect("temp");
    let cjs = dir.path().join("load.cjs");
    std::fs::write(
        &cjs,
        "const posix = require('path/posix');\n\
         if (posix.sep !== '/') throw new Error('posix');\n\
         const v8 = require('node:v8');\n\
         if (typeof v8.getHeapStatistics !== 'function') throw new Error('v8');\n\
         console.log('cjs-ok');\n",
    )
    .expect("write cjs");
    let esm = dir.path().join("load.mjs");
    std::fs::write(
        &esm,
        "import posix from 'node:path/posix';\n\
         import { isDate } from 'node:util/types';\n\
         if (posix.sep !== '/') throw new Error('posix');\n\
         if (!isDate(new Date())) throw new Error('types');\n\
         console.log('esm-ok');\n",
    )
    .expect("write esm");

    let amber = env!("CARGO_BIN_EXE_amber");
    let cjs_out = Command::new(amber)
        .args(["run", cjs.to_str().unwrap()])
        .output()
        .expect("run cjs");
    assert!(
        cjs_out.status.success(),
        "cjs failed: {}",
        String::from_utf8_lossy(&cjs_out.stderr)
    );
    assert!(String::from_utf8_lossy(&cjs_out.stdout).contains("cjs-ok"));

    let esm_out = Command::new(amber)
        .args(["run", esm.to_str().unwrap()])
        .output()
        .expect("run esm");
    assert!(
        esm_out.status.success(),
        "esm failed: {}",
        String::from_utf8_lossy(&esm_out.stderr)
    );
    assert!(String::from_utf8_lossy(&esm_out.stdout).contains("esm-ok"));
}

#[test]
fn dns_promises_resolve_settles() {
    let dir = tempfile::tempdir().expect("temp");
    let script = dir.path().join("dns_promises.js");
    std::fs::write(
        &script,
        "const dns = require('dns/promises');\n\
         Promise.all([\n\
           dns.resolve('localhost'),\n\
           dns.resolve4('localhost'),\n\
           dns.resolve6('localhost').catch(() => []),\n\
           dns.reverse('127.0.0.1').catch(() => []),\n\
         ]).then((rows) => {\n\
           if (!Array.isArray(rows[0]) || rows[0].length === 0) throw new Error('resolve');\n\
           console.log('dns-promises-ok');\n\
         }).catch((err) => {\n\
           console.error(err);\n\
           process.exitCode = 1;\n\
         });\n",
    )
    .expect("write");
    let amber = env!("CARGO_BIN_EXE_amber");
    let out = Command::new(amber)
        .args(["run", script.to_str().unwrap()])
        .output()
        .expect("run dns promises");
    assert!(
        out.status.success(),
        "dns.promises failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("dns-promises-ok"));
}

#[test]
fn stream_promises_pipeline_settles() {
    let dir = tempfile::tempdir().expect("temp");
    let script = dir.path().join("pipeline.js");
    std::fs::write(
        &script,
        "const { pipeline } = require('stream/promises');\n\
         const { Readable, Writable } = require('stream');\n\
         const r = Readable.from(['a', 'b']);\n\
         let got = '';\n\
         const w = new Writable({ write(c, e, cb) { got += String(c); cb(); } });\n\
         pipeline(r, w).then(() => {\n\
           if (got !== 'ab') throw new Error('got ' + got);\n\
           console.log('pipeline-ok');\n\
         }).catch((err) => {\n\
           console.error(err);\n\
           process.exitCode = 1;\n\
         });\n",
    )
    .expect("write");
    let amber = env!("CARGO_BIN_EXE_amber");
    let out = Command::new(amber)
        .args(["run", script.to_str().unwrap()])
        .output()
        .expect("run pipeline");
    assert!(
        out.status.success(),
        "pipeline failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("pipeline-ok"));
}
