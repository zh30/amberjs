//! `require('constants')` / `require('node:constants')` as a CLI builtin.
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

#[test]
fn resolver_treats_constants_as_builtin() {
    assert!(is_builtin_module("constants"));
    assert!(is_builtin_module("node:constants"));
    let dir = std::env::temp_dir();
    match resolve_commonjs_module("constants", &dir).unwrap() {
        ResolvedModule::Builtin(name) => assert_eq!(name, "constants"),
        ResolvedModule::File(path) => panic!("expected builtin, got {}", path.display()),
    }
    match resolve_commonjs_module("node:constants", &dir).unwrap() {
        ResolvedModule::Builtin(name) => assert_eq!(name, "constants"),
        ResolvedModule::File(path) => panic!("expected builtin, got {}", path.display()),
    }
}

#[test]
#[serial]
fn require_constants_matches_fs_os_and_errno() {
    let output = run(r#"
        const constants = require('constants');
        const again = require('node:constants');
        const fs = require('fs');
        const os = require('os');
        [
          constants === again,
          require.resolve('constants'),
          require.resolve('node:constants'),
          constants.F_OK === fs.constants.F_OK,
          constants.O_RDONLY === fs.constants.O_RDONLY,
          constants.COPYFILE_EXCL === fs.constants.COPYFILE_EXCL,
          constants.SIGINT === os.constants.signals.SIGINT,
          constants.SIGHUP === os.constants.signals.SIGHUP,
          constants.UV_UDP_REUSEADDR === os.constants.UV_UDP_REUSEADDR,
          typeof constants.EACCES === 'number',
          constants.EACCES > 0,
          typeof constants.ENOENT === 'number',
          constants.ENOENT > 0
        ].join('|');
        "#);
    assert_eq!(
        output,
        "true|constants|constants|true|true|true|true|true|true|true|true|true|true"
    );
}

#[test]
fn cli_require_constants_and_esm_import() {
    let dir = tempfile::tempdir().expect("temp");
    let cjs = dir.path().join("load.cjs");
    std::fs::write(
        &cjs,
        "const c = require('constants');\n\
         if (c.F_OK !== 0) throw new Error('F_OK');\n\
         if (typeof c.SIGINT !== 'number') throw new Error('SIGINT');\n\
         console.log('cjs-ok');\n",
    )
    .expect("write cjs");
    let esm = dir.path().join("load.mjs");
    std::fs::write(
        &esm,
        "import constants, { F_OK, SIGINT } from 'node:constants';\n\
         if (F_OK !== 0) throw new Error('F_OK');\n\
         if (typeof SIGINT !== 'number') throw new Error('SIGINT');\n\
         if (constants.F_OK !== F_OK) throw new Error('default');\n\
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
