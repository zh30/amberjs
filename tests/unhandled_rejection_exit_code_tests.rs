//! Unhandled Promise rejections and HTTP handler throws, compared with the
//! exit codes and stderr of Node 22 (rt-06).
use amberjs::runtime_minimal::MinimalRuntime;
use serial_test::serial;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};
use tempfile::TempDir;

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

fn run_ok(name: &str, source: &str) -> (String, String) {
    let (output, _) = run_file(name, source, &[]);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(output.status.code(), Some(0), "{source}\n{stdout}{stderr}");
    assert!(
        !stderr.contains("Amber v"),
        "crash banner for {source}\n{stderr}"
    );
    (stdout, stderr)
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

#[test]
fn rejected_promise_is_fatal() {
    for source in [
        "Promise.reject(new Error('boom'));",
        "async function f() { throw new Error('boom'); } f();",
        "Promise.resolve().then(() => { throw new Error('boom'); });",
    ] {
        assert_fatal("rej.js", source, "Error: boom");
    }
}

#[test]
fn non_error_rejection_reasons_are_fatal() {
    // (source, text the crash report must contain for the reason)
    for (source, reason_text) in [
        ("Promise.reject('oops');", "\"oops\""),
        ("Promise.reject(42);", "42"),
        ("Promise.reject(null);", "null"),
        ("Promise.reject({ code: 7 });", "#<Object>"),
    ] {
        let (output, _) = run_file("rej.js", source, &[]);
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert_eq!(
            output.status.code(),
            Some(1),
            "{source}\n{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(
            stderr.contains("UnhandledPromiseRejection:"),
            "{source}\n{stderr}"
        );
        assert!(stderr.contains(reason_text), "{source}\n{stderr}");
    }
}

#[test]
fn caught_rejection_exits_zero() {
    let (stdout, _) = run_ok(
        "caught.js",
        "Promise.reject(new Error('boom')).catch(e => console.log('caught', e.message));
         setTimeout(() => console.log('AFTER'), 20);",
    );
    assert!(stdout.contains("caught boom"), "{stdout}");
    assert!(stdout.contains("AFTER"), "{stdout}");
}

#[test]
fn late_catch_same_turn_exits_zero() {
    let (stdout, _) = run_ok(
        "late.js",
        "const p = Promise.reject(new Error('boom'));
         queueMicrotask(() => p.catch(e => console.log('caught-late')));
         setTimeout(() => console.log('AFTER'), 20);",
    );
    assert!(stdout.contains("caught-late"), "{stdout}");
    assert!(stdout.contains("AFTER"), "{stdout}");
}

#[test]
fn late_catch_in_timer_is_fatal() {
    let stderr = assert_fatal(
        "latetimer.js",
        "const p = Promise.reject(new Error('boom'));
         setTimeout(() => p.catch(() => console.log('caught')), 10);
         setTimeout(() => console.log('AFTER'), 30);",
        "Error: boom",
    );
    assert!(!stderr.contains("caught"), "{stderr}");
}

#[test]
fn unhandled_rejection_listener_handles() {
    let (stdout, _) = run_ok(
        "listener.js",
        "const p = Promise.reject(new Error('boom'));
         process.on('unhandledRejection', (reason, promise) => {
             console.log('EV', reason instanceof Error, reason.message,
                 promise === p, promise instanceof Promise);
         });
         setTimeout(() => console.log('AFTER'), 20);",
    );
    assert!(stdout.contains("EV true boom true true"), "{stdout}");
    assert!(stdout.contains("AFTER"), "{stdout}");
}

#[test]
fn rejection_handled_fires_after_late_catch() {
    let (stdout, _) = run_ok(
        "handledlater.js",
        "const p = Promise.reject(new Error('boom'));
         process.on('unhandledRejection', () => console.log('UR'));
         process.on('rejectionHandled', (promise) => console.log('RH', promise === p));
         setTimeout(() => p.catch(() => console.log('caught')), 10);
         setTimeout(() => console.log('AFTER'), 30);",
    );
    let pos = |needle: &str| {
        stdout
            .find(needle)
            .unwrap_or_else(|| panic!("{needle} missing from {stdout}"))
    };
    assert!(pos("UR") < pos("caught"), "{stdout}");
    assert!(pos("caught") < pos("RH true"), "{stdout}");
    assert!(pos("RH true") < pos("AFTER"), "{stdout}");
}

#[test]
fn rejection_handled_listener_alone_does_not_save() {
    let (output, _) = run_file(
        "rhonly.js",
        "const p = Promise.reject(new Error('boom'));
         process.on('rejectionHandled', () => console.log('RH'));
         setTimeout(() => p.catch(() => {}), 10);",
        &[],
    );
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(output.status.code(), Some(1), "{stdout}{stderr}");
    assert!(stderr.contains("Error: boom"), "{stderr}");
}

#[test]
fn uncaught_exception_listener_handles_rejection() {
    let (stdout, _) = run_ok(
        "ueonly.js",
        "process.on('uncaughtException', (e, origin) => console.log('UE', e.message, origin));
         Promise.reject(new Error('boom'));
         setTimeout(() => console.log('AFTER'), 20);",
    );
    assert!(stdout.contains("UE boom unhandledRejection"), "{stdout}");
    assert!(stdout.contains("AFTER"), "{stdout}");
}

#[test]
fn uncaught_exception_listener_gets_wrapper_for_string_reason() {
    let (stdout, _) = run_ok(
        "wrap.js",
        "process.on('uncaughtException', (e, origin) => {
             console.log('UE', typeof e, e.name, e.code, origin);
         });
         Promise.reject('oops');
         setTimeout(() => console.log('AFTER'), 20);",
    );
    assert!(
        stdout.contains("object UnhandledPromiseRejection ERR_UNHANDLED_REJECTION"),
        "{stdout}"
    );
    assert!(stdout.contains("AFTER"), "{stdout}");
}

#[test]
fn unhandled_rejection_listener_throw_is_fatal() {
    assert_fatal(
        "listenerthrows.js",
        "process.on('unhandledRejection', () => { throw new Error('handler-boom'); });
         Promise.reject(new Error('boom'));
         setTimeout(() => console.log('AFTER'), 20);",
        "Error: handler-boom",
    );
}

#[test]
fn unhandled_rejection_listener_throw_reaches_uncaught_listener() {
    let (stdout, _) = run_ok(
        "boththrow.js",
        "process.on('uncaughtException', (e, origin) => console.log('UE', e.message, origin));
         process.on('unhandledRejection', () => { throw new Error('handler-boom'); });
         Promise.reject(new Error('boom'));
         setTimeout(() => console.log('AFTER'), 20);",
    );
    assert!(
        stdout.contains("UE handler-boom uncaughtException"),
        "{stdout}"
    );
    assert!(stdout.contains("AFTER"), "{stdout}");
}

#[test]
fn uncaught_listener_throw_exits_7() {
    let (output, _) = run_file(
        "uethrows.js",
        "process.on('uncaughtException', () => { throw new Error('handler-boom'); });
         setTimeout(() => { throw new Error('boom'); }, 1);",
        &[],
    );
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(output.status.code(), Some(7), "{stdout}{stderr}");
    assert!(stderr.contains("Error: handler-boom"), "{stderr}");
}

#[test]
fn once_unhandled_rejection_second_is_fatal() {
    let stderr = assert_fatal(
        "once.js",
        "process.once('unhandledRejection', (r) => console.log('UR', r.message));
         Promise.reject(new Error('first'));
         setTimeout(() => Promise.reject(new Error('second')), 10);
         setTimeout(() => console.log('AFTER'), 30);",
        "Error: second",
    );
    assert!(stderr.contains("Error: second"), "{stderr}");
}

#[test]
fn esm_tla_rejection_is_fatal() {
    assert_fatal(
        "tla.mjs",
        "await Promise.reject(new Error('tla-boom'));",
        "Error: tla-boom",
    );
}

#[test]
fn esm_tla_rejection_with_listener_exits_zero() {
    let (stdout, _) = run_ok(
        "tla.mjs",
        "process.on('uncaughtException', (e, o) => console.log('UE', e.message, o));
         await Promise.reject(new Error('tla-boom'));",
    );
    assert!(
        stdout.contains("UE tla-boom unhandledRejection"),
        "{stdout}"
    );
}

#[test]
fn esm_sync_throw_with_listener_exits_zero() {
    let (stdout, _) = run_ok(
        "tlasync.mjs",
        "process.on('uncaughtException', (e, o) => console.log('UE', e.message, o));
         throw new Error('sync-boom');",
    );
    assert!(
        stdout.contains("UE sync-boom unhandledRejection"),
        "{stdout}"
    );
}

#[test]
fn uncaught_fetch_failure_is_fatal() {
    let (output, _) = run_file(
        "fetchfail.js",
        "fetch('http://127.0.0.1:1/');
         setTimeout(() => console.log('AFTER'), 100);",
        &[],
    );
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(output.status.code(), Some(1), "{stdout}{stderr}");
    assert!(!stdout.contains("AFTER"), "{stdout}");
    assert!(stderr.contains("rror"), "{stderr}");
}

/// Kill the child on drop so a failed assertion never leaks a listening server.
struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0))
        .expect("bind ephemeral port")
        .local_addr()
        .expect("local addr")
        .port()
}

/// Spawn a server script, wait until it prints READY, return child + io paths.
fn spawn_server(
    dir: &Path,
    name: &str,
    source: &str,
) -> (KillOnDrop, std::path::PathBuf, std::path::PathBuf) {
    let file = dir.join(name);
    fs::write(&file, source).expect("write server script");
    let out_path = dir.join("server.out");
    let err_path = dir.join("server.err");
    let stdout = fs::File::create(&out_path).expect("stdout file");
    let stderr = fs::File::create(&err_path).expect("stderr file");
    let child = Command::new(env!("CARGO_BIN_EXE_amber"))
        .arg("run")
        .arg(&file)
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .spawn()
        .expect("spawn amber server");

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let text = fs::read_to_string(&out_path).unwrap_or_default();
        if text.contains("READY") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "server never became ready; stdout={text:?} stderr={:?}",
            fs::read_to_string(&err_path).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    (KillOnDrop(child), out_path, err_path)
}

fn http_get(port: u16, path: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to server");
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .expect("read timeout");
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
    )
    .expect("write request");
    let mut response = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => response.extend_from_slice(&chunk[..n]),
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&response).into_owned()
}

fn wait_child(child: &mut Child) -> Option<i32> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match child.try_wait().expect("poll child") {
            Some(status) => return status.code(),
            None => {
                assert!(Instant::now() < deadline, "server did not exit in time");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

#[test]
fn http_handler_throw_is_fatal() {
    let port = free_port();
    let dir = TempDir::new().expect("temp dir");
    let (mut child, out_path, err_path) = spawn_server(
        dir.path(),
        "server.js",
        &format!(
            "const http = require('http');
             const s = http.createServer((req, res) => {{ throw new Error('handler-boom'); }});
             s.listen({port}, '127.0.0.1', () => console.log('READY'));"
        ),
    );
    let _ = http_get(port, "/");
    let code = wait_child(&mut child.0);
    let stdout = fs::read_to_string(&out_path).unwrap_or_default();
    let stderr = fs::read_to_string(&err_path).unwrap_or_default();
    assert_eq!(code, Some(1), "{stdout}{stderr}");
    assert!(stderr.contains("Error: handler-boom"), "{stderr}");
    assert!(stderr.contains("\n    at "), "{stderr}");
}

#[test]
fn http_async_handler_throw_is_fatal() {
    let port = free_port();
    let dir = TempDir::new().expect("temp dir");
    let (mut child, out_path, err_path) = spawn_server(
        dir.path(),
        "server.js",
        &format!(
            "const http = require('http');
             const s = http.createServer(async (req, res) => {{ throw new Error('async-boom'); }});
             s.listen({port}, '127.0.0.1', () => console.log('READY'));"
        ),
    );
    let _ = http_get(port, "/");
    let code = wait_child(&mut child.0);
    let stdout = fs::read_to_string(&out_path).unwrap_or_default();
    let stderr = fs::read_to_string(&err_path).unwrap_or_default();
    assert_eq!(code, Some(1), "{stdout}{stderr}");
    assert!(stderr.contains("Error: async-boom"), "{stderr}");
}

#[test]
fn http_handler_throw_with_listener_keeps_serving() {
    let port = free_port();
    let dir = TempDir::new().expect("temp dir");
    let (mut child, out_path, err_path) = spawn_server(
        dir.path(),
        "server.js",
        &format!(
            "const http = require('http');
             process.on('uncaughtException', (e, o) => console.log('UE', e.message, o));
             const s = http.createServer((req, res) => {{
                 if (req.url === '/quit') {{ res.end('bye'); setTimeout(() => process.exit(0), 10); return; }}
                 if (req.url === '/boom') throw new Error('handler-boom');
                 res.end('ok');
             }});
             s.listen({port}, '127.0.0.1', () => console.log('READY'));"
        ),
    );
    let _ = http_get(port, "/boom");
    let ok = http_get(port, "/ok");
    assert!(
        ok.contains("200") && ok.contains("ok"),
        "server should keep serving after handled throw: {ok}"
    );
    let _ = http_get(port, "/quit");
    let code = wait_child(&mut child.0);
    let stdout = fs::read_to_string(&out_path).unwrap_or_default();
    let stderr = fs::read_to_string(&err_path).unwrap_or_default();
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert!(
        stdout.contains("UE handler-boom uncaughtException"),
        "{stdout}"
    );
}

#[test]
#[serial]
fn embedder_unhandled_rejection_is_err_and_runtime_reusable() {
    let mut runtime = MinimalRuntime::new().expect("runtime");
    let error = runtime
        .execute_code("Promise.reject(new Error('boom'))")
        .expect_err("unhandled rejection must fail execute_code");
    let text = format!("{error}");
    assert!(text.contains("Error: boom"), "{text}");
    let uncaught = error
        .downcast_ref::<amberjs::nodejs_core::uncaught::UncaughtException>()
        .expect("must be UncaughtException");
    assert!(!uncaught.handler_threw());
    // Handled rejection executes fine on the same runtime.
    runtime
        .execute_code("Promise.reject(new Error('later')).catch(() => {})")
        .expect("handled rejection should execute");
}

#[test]
#[serial]
fn embedder_window_onunhandledrejection_suppresses_fatal() {
    let mut runtime = MinimalRuntime::new().expect("runtime");
    runtime
        .execute_code(
            "globalThis.__seen = null;
             globalThis.onunhandledrejection = (event) => {
                 globalThis.__seen = event.reason && event.reason.message;
             };
             Promise.reject(new Error('win-boom'));",
        )
        .expect("window-handled rejection must not be fatal");
    let seen = runtime
        .execute_code("globalThis.__seen")
        .expect("read back");
    assert_eq!(seen.trim(), "win-boom");
}

#[test]
#[serial]
fn process_event_validation_matches_node() {
    let mut runtime = MinimalRuntime::new().expect("runtime");
    let result = runtime
        .execute_code(
            "const out = {};
             try { process.on('x', 'notfn'); } catch (e) {
                 out.onError = [e.name, e.code, e instanceof TypeError];
             }
             try { process.setMaxListeners(-1); } catch (e) {
                 out.maxError = [e.name, e.code, e instanceof RangeError];
             }
             out.defaultMax = process.getMaxListeners();
             out.returnsProcess = process.on('x', () => {}) === process;
             process.setMaxListeners(1.5);
             out.afterSet = process.getMaxListeners();
             out.count = process.listenerCount('x');
             const fn = () => {};
             process.on('y', fn);
             process.removeListener('y', fn);
             out.countAfterRemove = process.listenerCount('y');
             JSON.stringify(out);",
        )
        .expect("validation script");
    let value: serde_json::Value =
        serde_json::from_str(result.trim()).expect("result should be JSON");
    assert_eq!(
        value["onError"],
        serde_json::json!(["TypeError", "ERR_INVALID_ARG_TYPE", true])
    );
    assert_eq!(
        value["maxError"],
        serde_json::json!(["RangeError", "ERR_OUT_OF_RANGE", true])
    );
    assert_eq!(value["defaultMax"], 10);
    assert_eq!(value["returnsProcess"], true);
    assert_eq!(value["afterSet"], 1.5);
    assert_eq!(value["count"], 1);
    assert_eq!(value["countAfterRemove"], 0);
}
