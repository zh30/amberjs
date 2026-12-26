//! Uncaught exceptions without a JS caller and `process.exitCode`, compared with
//! the exit codes and stderr of Node 22.
use amberjs::runtime_minimal::MinimalRuntime;
use serial_test::serial;
use std::fs;
use std::process::{Command, Output};
use tempfile::TempDir;

/// macOS temp paths are often `/var/...` while the runtime reports `/private/var/...`.
#[cfg(target_os = "macos")]
fn normalize_paths_for_compare(output: &str) -> String {
    output
        .replace("/private/var/", "/var/")
        .replace("/private/tmp/", "/tmp/")
}

#[cfg(not(target_os = "macos"))]
fn normalize_paths_for_compare(output: &str) -> String {
    output.to_owned()
}

fn run_file(name: &str, source: &str, args: &[&str]) -> (Output, String) {
    let dir = TempDir::new().expect("temp dir");
    let file = dir.path().join(name);
    fs::write(&file, source).expect("write script");
    let output = Command::new(env!("CARGO_BIN_EXE_amber"))
        .arg("run")
        .args(args)
        .arg(&file)
        .output()
        .expect("run amber");
    (output, file.to_string_lossy().into_owned())
}

/// The script must exit 1, print the error with its stack, and stop at once.
fn assert_fatal(name: &str, source: &str, message: &str) -> String {
    let (output, path) = run_file(name, source, &[]);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(output.status.code(), Some(1), "{source}\n{stdout}{stderr}");
    assert!(stderr.contains(message), "{source}\n{stderr}");
    assert!(
        stderr.contains("\n    at ") && stderr.contains(&path),
        "stack missing for {source}\n{stderr}"
    );
    assert!(
        !stdout.contains("AFTER"),
        "ran past the error: {source}\n{stdout}"
    );
    stderr
}

fn exit_code(source: &str) -> Option<i32> {
    run_file("code.js", source, &[]).0.status.code()
}

#[test]
fn timer_errors_are_fatal() {
    for source in [
        "setTimeout(() => { throw new Error('boom'); }, 1); setTimeout(() => console.log('AFTER'), 20);",
        "setTimeout(() => { throw new Error('boom'); }, 0); setTimeout(() => console.log('AFTER'), 0);",
        "setInterval(() => { throw new Error('boom'); }, 1);",
        "setImmediate(() => { throw new Error('boom'); }); setImmediate(() => console.log('AFTER'));",
    ] {
        assert_fatal("timer.js", source, "Error: boom");
    }
}

#[test]
fn next_tick_error_is_fatal() {
    assert_fatal(
        "tick.js",
        "process.nextTick(() => { throw new Error('boom'); });
         process.nextTick(() => console.log('AFTER'));
         Promise.resolve().then(() => console.log('AFTER'));",
        "Error: boom",
    );
}

#[test]
fn queue_microtask_error_is_fatal() {
    assert_fatal(
        "microtask.js",
        "queueMicrotask(() => { throw new Error('boom'); });
         queueMicrotask(() => console.log('AFTER'));
         Promise.resolve().then(() => console.log('AFTER'));
         setTimeout(() => console.log('AFTER'), 1);",
        "Error: boom",
    );
}

#[test]
fn unhandled_emitter_error_is_fatal() {
    assert_fatal(
        "emitter.js",
        "const EventEmitter = require('events');
         setTimeout(() => new EventEmitter().emit('error', new Error('boom')), 1);
         setTimeout(() => console.log('AFTER'), 20);",
        "Error: boom",
    );
}

#[test]
fn errors_in_host_delivered_callbacks_are_fatal() {
    assert_fatal(
        "exec.js",
        "require('child_process').exec('echo hi', () => { throw new Error('boom'); });
         setTimeout(() => console.log('AFTER'), 3000);",
        "Error: boom",
    );
    assert_fatal(
        "read_file.js",
        "require('fs').readFile(__filename, () => { throw new Error('boom'); });
         setTimeout(() => console.log('AFTER'), 100);",
        "Error: boom",
    );
}

#[test]
fn es_module_and_typescript_entries_are_fatal_too() {
    assert_fatal(
        "entry.mjs",
        "import 'node:fs'; setTimeout(() => { throw new Error('boom'); }, 1);",
        "Error: boom",
    );
    // Raised while top-level await is still pending.
    assert_fatal(
        "tla.mjs",
        "process.nextTick(() => { throw new Error('boom'); });
         await new Promise((resolve) => setTimeout(resolve, 20));
         console.log('AFTER');",
        "Error: boom",
    );
    let (output, _) = run_file(
        "entry.ts",
        "interface Unused { a: string }\n\nconst n: number = 1;\nsetTimeout(() => { throw new Error('boom' + n); }, 1);\n",
        &[],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("Error: boom1"), "{stderr}");
    assert!(stderr.contains("entry.ts:4"), "{stderr}");
}

#[test]
fn report_has_position_excerpt_and_caret() {
    let (output, path) = run_file(
        "report.js",
        "function fail() {\n\tthrow new TypeError('boom');\n}\nsetTimeout(fail, 1);\n",
        &[],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    let expected = format!(
        "{path}:2\n\tthrow new TypeError('boom');\n\t^\n\nTypeError: boom\n    at fail ({path}:2:8)\n\nAmber v{}\n",
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(
        normalize_paths_for_compare(&stderr),
        normalize_paths_for_compare(&expected)
    );
}

#[test]
fn non_error_values_are_fatal() {
    for (value, printed) in [
        ("'text'", "text"),
        ("42", "42"),
        ("null", "null"),
        ("undefined", "undefined"),
        ("{ a: 1 }", "{ a: 1 }"),
    ] {
        let (output, _) = run_file(
            "value.js",
            &format!("setTimeout(() => {{ throw {value}; }}, 1);"),
            &[],
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{value}: {stderr}");
        assert!(stderr.contains(&format!("^\n{printed}\n")), "{stderr}");
    }
}

#[test]
fn caught_errors_stay_caught() {
    let (output, _) = run_file(
        "caught.mjs",
        "import EventEmitter from 'node:events';
         setTimeout(() => {
           try { new EventEmitter().emit('error', new Error('x')); } catch (e) { console.log('emitter ' + e.message); }
         }, 1);
         import('./missing.mjs').catch(() => console.log('import'));
         setTimeout(() => console.log('done'), 20);",
        &[],
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stdout}{stderr}");
    for line in ["emitter x", "import", "done"] {
        assert!(stdout.contains(line), "{stdout}");
    }
}

#[test]
fn onerror_returning_true_keeps_the_loop_running() {
    let (output, _) = run_file(
        "onerror.js",
        "globalThis.onerror = (message, file, line, column, error) => { console.log('handled ' + error.message); return true; };
         process.nextTick(() => { throw new Error('tick'); });
         queueMicrotask(() => { throw new Error('microtask'); });
         setTimeout(() => { throw new Error('timer'); }, 1);
         setTimeout(() => console.log('done'), 20);",
        &[],
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "{stdout}");
    for line in ["handled tick", "handled microtask", "handled timer", "done"] {
        assert!(stdout.contains(line), "{stdout}");
    }
}

/// The native handshake completes before JS sees `secureConnect`, so a client that
/// is destroyed there must not reset the server socket: the resulting 'error' has
/// no listener and would end the process. Node exits 0.
#[test]
fn tls_client_destroyed_on_connect_does_not_fail_the_server() {
    let fixtures = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/conformance/fixtures/tls/"
    );
    let (output, _) = run_file(
        "tls_destroy.js",
        &format!(
            "const fs = require('fs'), tls = require('tls');
             const read = (name) => fs.readFileSync({fixtures:?} + name);
             const server = tls.createServer({{ key: read('server.key'), cert: read('server.pem') }}, (s) => s.end('hi'));
             let left = 100;
             server.listen(0, '127.0.0.1', function next() {{
               if (left-- === 0) {{ console.log('done'); process.exit(); }}
               const c = tls.connect({{ host: '127.0.0.1', port: server.address().port, rejectUnauthorized: false }}, () => c.destroy());
               c.on('close', next);
             }});"
        ),
        &[],
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stdout}{stderr}");
    assert!(stdout.contains("done"), "{stdout}");
}

#[test]
fn a_burst_of_timers_in_a_callback_is_not_an_error() {
    let (output, _) = run_file(
        "burst.js",
        "let ran = 0;
         setTimeout(() => {
           for (let i = 0; i < 20000; i++) setTimeout(() => { if (++ran === 20000) console.log('all ran'); }, 1);
         }, 1);",
        &[],
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stdout}{stderr}");
    assert!(stdout.contains("all ran"), "{stdout}{stderr}");
}

#[test]
fn timeout_inside_a_timer_callback_fails_the_run() {
    let (output, _) = run_file(
        "spin.js",
        "setTimeout(() => { while (true) {} }, 1);",
        &["--timeout", "1000"],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("timed out after 1000ms"), "{stderr}");
}

#[test]
fn process_exit_code_sets_the_exit_status() {
    for (source, code) in [
        ("process.exitCode = 3;", 3),
        ("process.exitCode = '4';", 4),
        ("setTimeout(() => { process.exitCode = 9; }, 5);", 9),
        ("process.exitCode = 3; process.exitCode = undefined;", 0),
        ("process.exitCode = 3; process.exit();", 3),
        ("process.exitCode = 3; process.exit(5);", 5),
        ("process.exitCode = 3; process.exit(undefined);", 0),
        ("process.exitCode = 3; process.exit(0);", 0),
        // An uncaught exception wins over exitCode.
        (
            "process.exitCode = 3; setTimeout(() => { throw 1; }, 1);",
            1,
        ),
        (
            "process.exitCode = 0; setTimeout(() => { throw 1; }, 1);",
            1,
        ),
    ] {
        assert_eq!(exit_code(source), Some(code), "{source}");
    }
    #[cfg(unix)]
    for (source, code) in [
        ("process.exitCode = 300;", 44),
        ("process.exitCode = -1;", 255),
    ] {
        assert_eq!(exit_code(source), Some(code), "{source}");
    }

    let eval = Command::new(env!("CARGO_BIN_EXE_amber"))
        .args(["eval", "process.exitCode = 6"])
        .output()
        .expect("eval");
    assert_eq!(eval.status.code(), Some(6));
}

#[test]
#[serial]
fn process_exit_code_validates_like_node() {
    let mut runtime = MinimalRuntime::new().expect("runtime");
    let result = runtime
        .execute_code(
            r#"
            const out = [String(process.exitCode)];
            for (const value of ['x', '', true, {}, 1.5, NaN]) {
              try { process.exitCode = value; out.push('accepted'); }
              catch (e) { out.push(`${e.name} ${e.code} ${e.message}`); }
            }
            process.exitCode = '7'; out.push(typeof process.exitCode + process.exitCode);
            process.exitCode = null; out.push(String(process.exitCode));
            out.join('\n');
            "#,
        )
        .expect("execute");
    let kind =
        "TypeError ERR_INVALID_ARG_TYPE The \"code\" argument must be of type number. Received";
    let range =
        "RangeError ERR_OUT_OF_RANGE The value of \"code\" is out of range. It must be an integer. Received";
    assert_eq!(
        result.trim(),
        [
            "undefined".to_string(),
            format!("{kind} type string ('x')"),
            format!("{kind} type string ('')"),
            format!("{kind} type boolean (true)"),
            format!("{kind} an instance of Object"),
            format!("{range} 1.5"),
            format!("{range} NaN"),
            "number7".to_string(),
            "undefined".to_string(),
        ]
        .join("\n")
    );
}

#[test]
#[serial]
fn embedder_gets_an_error_and_can_reuse_the_runtime() {
    for source in [
        "setInterval(() => { throw new Error('boom'); }, 1); 0",
        "process.nextTick(() => { throw new Error('boom'); }); process.nextTick(() => { globalThis.leaked = 1; }); 0",
        "queueMicrotask(() => { throw new Error('boom'); }); queueMicrotask(() => { globalThis.leaked = 1; }); 0",
    ] {
        let mut runtime = MinimalRuntime::new().expect("runtime");
        let error = runtime.execute_code(source).expect_err("must fail");
        assert!(error.is::<amberjs::nodejs_core::uncaught::UncaughtException>());
        assert!(error.to_string().contains("Error: boom"), "{error}");
        assert_eq!(
            runtime.execute_code("typeof globalThis.leaked").unwrap().trim(),
            "undefined"
        );
    }
}
