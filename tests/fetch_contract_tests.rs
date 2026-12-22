// Pins the Stable fetch contract in docs/FETCH_CONTRACT.md.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use amberjs::runtime_minimal::MinimalRuntime;
use base64::Engine as _;
use sha2::Digest as _;

fn run_js(code: &str) -> Result<String, String> {
    let mut runtime = MinimalRuntime::new().map_err(|error| error.to_string())?;
    runtime
        .execute_code(code)
        .map(|value| value.trim().to_string())
        .map_err(|error| error.to_string())
}

fn read_until_request_headers(stream: &mut std::net::TcpStream) {
    // accept() on a nonblocking listener inherits that flag. On macOS a
    // single read can return before the request arrives, and writing then
    // closes the channel under the client.
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(500) {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if buf.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
}

fn spawn_one(raw: Vec<u8>, hits: Arc<AtomicUsize>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("addr");
    thread::spawn(move || {
        listener.set_nonblocking(true).expect("nonblocking");
        let started = Instant::now();
        loop {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    hits.fetch_add(1, Ordering::SeqCst);
                    let _ = stream.set_nodelay(true);
                    read_until_request_headers(&mut stream);
                    let _ = stream.write_all(&raw);
                    break;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if started.elapsed() > Duration::from_secs(2) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(15));
                }
                Err(_) => break,
            }
        }
    });
    format!("http://{address}")
}

fn sha256_sri(bytes: &[u8]) -> String {
    let digest = sha2::Sha256::digest(bytes);
    format!(
        "sha256-{}",
        base64::engine::general_purpose::STANDARD.encode(digest)
    )
}

fn decode_reader_script(url: &str, init: &str) -> String {
    format!(
        r#"
        (async () => {{
            const response = await fetch({url:?}, {init});
            const reader = response.body.getReader();
            const first = await reader.read();
            let text = '';
            const bytes = first.value;
            if (bytes && typeof bytes.length === 'number') {{
                for (let i = 0; i < bytes.length; i++) text += String.fromCharCode(bytes[i]);
            }}
            return text + ':' + first.done + ':' + (typeof response.body.getReader);
        }})();
        "#
    )
}

#[test]
#[serial_test::serial]
fn fetch_streams_body_before_content_length_is_finished() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("addr");
    thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let _ = stream.set_nodelay(true);
        let mut buffer = [0u8; 1024];
        let _ = stream.read(&mut buffer);
        let head = b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 6\r\nConnection: close\r\n\r\nAAA";
        let _ = stream.write_all(head);
        let _ = stream.flush();
        thread::sleep(Duration::from_millis(2000));
        let _ = stream.write_all(b"BBB");
    });
    let url = format!("http://{address}");
    let started = Instant::now();
    let output = run_js(&decode_reader_script(&url, "undefined")).expect("stream script");
    assert!(
        started.elapsed() < Duration::from_millis(1200),
        "fetch buffered the rest of the body: {output} after {:?}",
        started.elapsed()
    );
    assert_eq!(output, "AAA:false:function", "got {output}");
}

#[test]
#[serial_test::serial]
fn fetch_init_streams_reqwest_body_without_buffering_content_length() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("addr");
    thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let _ = stream.set_nodelay(true);
        let mut buffer = [0u8; 1024];
        let _ = stream.read(&mut buffer);
        let head = b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 6\r\nConnection: close\r\n\r\nAAA";
        let _ = stream.write_all(head);
        let _ = stream.flush();
        thread::sleep(Duration::from_millis(2000));
        let _ = stream.write_all(b"BBB");
    });
    let url = format!("http://{address}");
    let started = Instant::now();
    let output = run_js(&decode_reader_script(&url, "{ method: 'GET' }")).expect("reqwest stream");
    assert!(
        started.elapsed() < Duration::from_millis(1200),
        "init fetch buffered the body: {output} after {:?}",
        started.elapsed()
    );
    assert_eq!(output, "AAA:false:function", "got {output}");
}

#[test]
#[serial_test::serial]
fn fetch_keeps_duplicate_set_cookie() {
    let hits = Arc::new(AtomicUsize::new(0));
    let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nSet-Cookie: a=1\r\nSet-Cookie: b=2\r\nConnection: close\r\n\r\nok".to_vec();
    let url = spawn_one(raw, hits);
    let hits_b = Arc::new(AtomicUsize::new(0));
    let raw_b = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nSet-Cookie: a=1\r\nSet-Cookie: b=2\r\nConnection: close\r\n\r\nok".to_vec();
    let url_b = spawn_one(raw_b, hits_b);
    let script = format!(
        r#"
        (async () => {{
            const streamed = await fetch({url:?});
            const viaInit = await fetch({url_b:?}, {{ method: 'GET' }});
            return streamed.headers.getSetCookie().join('|') + '#' + viaInit.headers.getSetCookie().join('|');
        }})();
        "#
    );
    let output = run_js(&script).expect("set-cookie");
    assert_eq!(output, "a=1|b=2#a=1|b=2", "got {output}");
}

#[test]
#[serial_test::serial]
fn fetch_cors_mode_filters_headers_and_strips_set_cookie() {
    let hits = Arc::new(AtomicUsize::new(0));
    let raw = b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nX-Secret: no\r\nX-Exposed: yes\r\nAccess-Control-Expose-Headers: x-exposed\r\nSet-Cookie: a=1\r\nSet-Cookie: b=2\r\nConnection: close\r\n\r\nok".to_vec();
    let url = spawn_one(raw, hits);
    let script = format!(
        r#"
        (async () => {{
            const response = await fetch({url:?}, {{ mode: 'cors' }});
            const secret = response.headers.get('x-secret');
            return [
                response.type,
                response.headers.get('content-type'),
                secret === null ? 'null' : String(secret),
                response.headers.get('x-exposed'),
                response.headers.getSetCookie().length
            ].join('|');
        }})();
        "#
    );
    let output = run_js(&script).expect("cors");
    assert_eq!(output, "cors|text/plain|null|yes|0", "got {output}");
}

#[test]
#[serial_test::serial]
fn fetch_same_origin_type_is_basic() {
    let hits = Arc::new(AtomicUsize::new(0));
    let raw = b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec();
    let url = spawn_one(raw, hits);
    let hits_b = Arc::new(AtomicUsize::new(0));
    let raw_b = b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec();
    let url_b = spawn_one(raw_b, hits_b);
    let script = format!(
        r#"
        (async () => {{
            const plain = await fetch({url:?});
            const viaInit = await fetch({url_b:?}, {{ method: 'GET' }});
            return plain.type + '|' + viaInit.type;
        }})();
        "#
    );
    let output = run_js(&script).expect("basic type");
    assert_eq!(output, "basic|basic", "got {output}");
}

#[test]
#[serial_test::serial]
fn fetch_no_cors_is_opaque() {
    let hits = Arc::new(AtomicUsize::new(0));
    let raw = b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nX-Secret: no\r\nSet-Cookie: a=1\r\nConnection: close\r\n\r\nok".to_vec();
    let url = spawn_one(raw, hits);
    let script = format!(
        r#"
        (async () => {{
            const response = await fetch({url:?}, {{ mode: 'no-cors' }});
            const typeHeader = response.headers.get('content-type');
            return [
                response.type,
                response.status,
                typeHeader === null ? 'null' : String(typeHeader),
                await response.text(),
                response.url,
                response.headers.getSetCookie().length
            ].join('|');
        }})();
        "#
    );
    let output = run_js(&script).expect("no-cors");
    assert_eq!(output, "opaque|0|null|||0", "got {output}");
}

#[test]
#[serial_test::serial]
fn fetch_manual_redirect_returns_the_3xx_and_does_not_follow() {
    let target_hits = Arc::new(AtomicUsize::new(0));
    let target = spawn_one(
        b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nland".to_vec(),
        Arc::clone(&target_hits),
    );
    let redirect_hits = Arc::new(AtomicUsize::new(0));
    let redirect = spawn_one(
        format!("HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .into_bytes(),
        redirect_hits,
    );
    let script = format!(
        r#"
        (async () => {{
            const response = await fetch({redirect:?}, {{ redirect: 'manual' }});
            return response.status + ':' + response.redirected + ':' + response.ok + ':' + response.headers.get('location');
        }})();
        "#
    );
    let output = run_js(&script).expect("manual");
    assert_eq!(output, format!("302:false:false:{target}"), "got {output}");
    assert_eq!(target_hits.load(Ordering::SeqCst), 0);
}

#[test]
#[serial_test::serial]
fn fetch_aborted_signal_does_not_connect() {
    let hits = Arc::new(AtomicUsize::new(0));
    let url = spawn_one(
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec(),
        Arc::clone(&hits),
    );
    let script = format!(
        r#"
        (async () => {{
            const controller = new AbortController();
            controller.abort();
            return await fetch({url:?}, {{ signal: controller.signal }});
        }})();
        "#
    );
    let error = run_js(&script).expect_err("aborted fetch should reject");
    assert!(error.contains("aborted"), "expected abort, got {error}");
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

#[test]
#[serial_test::serial]
fn fetch_abort_during_a_redirect_hop_does_not_reach_the_next_one() {
    let target_hits = Arc::new(AtomicUsize::new(0));
    let target = spawn_one(
        b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nland".to_vec(),
        Arc::clone(&target_hits),
    );
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("addr");
    let redirect = format!("http://{address}");
    let location = target.clone();
    thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let mut buffer = [0u8; 1024];
        let _ = stream.read(&mut buffer);
        // Answer well after the script has aborted this hop.
        thread::sleep(Duration::from_millis(300));
        let raw = format!(
            "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let _ = stream.write_all(raw.as_bytes());
    });
    let script = format!(
        r#"
        const controller = new AbortController();
        setTimeout(() => controller.abort(), 50);
        fetch({redirect:?}, {{ redirect: 'follow', signal: controller.signal }});
        "#
    );
    let error = run_js(&script).expect_err("the first hop should abort");
    assert!(
        error.contains("aborted"),
        "expected abort before the next hop, got {error}"
    );
    thread::sleep(Duration::from_millis(450));
    assert_eq!(target_hits.load(Ordering::SeqCst), 0);
}

#[test]
#[serial_test::serial]
fn fetch_integrity_is_checked_on_the_redirect_hop_and_the_final_body() {
    let good = sha256_sri(b"yes");
    let target_hits = Arc::new(AtomicUsize::new(0));
    let target = spawn_one(
        b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nyes".to_vec(),
        Arc::clone(&target_hits),
    );
    let bad_redirect = spawn_one(
        format!("HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 3\r\nConnection: close\r\n\r\nno!")
            .into_bytes(),
        Arc::new(AtomicUsize::new(0)),
    );
    let bad_script =
        format!(r#"fetch({bad_redirect:?}, {{ redirect: 'follow', integrity: {good:?} }});"#);
    let error = run_js(&bad_script).expect_err("redirect body must match integrity");
    assert!(error.contains("integrity mismatch"), "got {error}");
    assert_eq!(target_hits.load(Ordering::SeqCst), 0);

    let land_hits = Arc::new(AtomicUsize::new(0));
    let land = spawn_one(
        b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nyes".to_vec(),
        land_hits,
    );
    let ok_redirect = spawn_one(
        format!("HTTP/1.1 302 Found\r\nLocation: {land}\r\nContent-Length: 3\r\nConnection: close\r\n\r\nyes")
            .into_bytes(),
        Arc::new(AtomicUsize::new(0)),
    );
    let ok_script = format!(
        r#"
        (async () => {{
            const response = await fetch({ok_redirect:?}, {{ redirect: 'follow', integrity: {good:?} }});
            return response.status + ':' + response.redirected + ':' + await response.text();
        }})();
        "#
    );
    let output = run_js(&ok_script).expect("matching integrity");
    assert_eq!(output, "200:true:yes", "got {output}");
}

struct SeenRequest {
    method: String,
    path: String,
    header_text: String,
    body: Vec<u8>,
}

fn read_http_request(stream: &mut std::net::TcpStream) -> SeenRequest {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    loop {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|window| window == b"\r\n\r\n") {
                    let header = String::from_utf8_lossy(&buf[..pos]).to_string();
                    let mut body = buf[pos + 4..].to_vec();
                    let mut content_length = 0usize;
                    for line in header.lines().skip(1) {
                        let Some((name, value)) = line.split_once(':') else {
                            continue;
                        };
                        if name.eq_ignore_ascii_case("content-length") {
                            content_length = value.trim().parse().unwrap_or(0);
                        }
                    }
                    while body.len() < content_length {
                        match stream.read(&mut tmp) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => body.extend_from_slice(&tmp[..n]),
                        }
                    }
                    body.truncate(content_length);
                    let request_line = header.lines().next().unwrap_or("");
                    let mut parts = request_line.split_whitespace();
                    return SeenRequest {
                        method: parts.next().unwrap_or("").to_string(),
                        path: parts.next().unwrap_or("").to_string(),
                        header_text: header,
                        body,
                    };
                }
            }
            Err(_) => break,
        }
    }
    SeenRequest {
        method: String::new(),
        path: String::new(),
        header_text: String::new(),
        body: Vec::new(),
    }
}

fn spawn_router(handler: impl Fn(SeenRequest) -> Vec<u8> + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("addr");
    thread::spawn(move || {
        listener.set_nonblocking(true).expect("nonblocking");
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(8) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_nodelay(true);
                    let request = read_http_request(&mut stream);
                    let raw = handler(request);
                    let _ = stream.write_all(&raw);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });
    format!("http://{address}")
}

fn http_raw(status: u16, reason: &str, headers: &[(&str, &str)], body: &str) -> Vec<u8> {
    let mut raw = format!("HTTP/1.1 {status} {reason}\r\n");
    for (name, value) in headers {
        raw.push_str(name);
        raw.push_str(": ");
        raw.push_str(value);
        raw.push_str("\r\n");
    }
    raw.push_str("Content-Length: ");
    raw.push_str(&body.len().to_string());
    raw.push_str("\r\nConnection: close\r\n\r\n");
    raw.push_str(body);
    raw.into_bytes()
}

#[test]
#[serial_test::serial]
fn fetch_redirect_error_rejects() {
    let url = spawn_one(
        b"HTTP/1.1 302 Found\r\nLocation: /next\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            .to_vec(),
        Arc::new(AtomicUsize::new(0)),
    );
    let script = format!(
        r#"
        (async () => {{
            try {{
                await fetch({url:?}, {{ redirect: 'error' }});
                return 'no-throw';
            }} catch (error) {{
                return String(error && error.message ? error.message : error);
            }}
        }})();
        "#
    );
    let output = run_js(&script).expect("redirect error");
    assert!(output.contains("redirect not allowed"), "got {output}");
}

#[test]
#[serial_test::serial]
fn fetch_follow_rewrites_303_and_preserves_307() {
    let url = spawn_router(|request| {
        if request.path == "/see-other" {
            return http_raw(303, "See Other", &[("Location", "/landed")], "");
        }
        if request.path == "/keep" {
            return http_raw(307, "Temporary Redirect", &[("Location", "/kept")], "");
        }
        let body = String::from_utf8_lossy(&request.body);
        http_raw(
            200,
            "OK",
            &[("Content-Type", "text/plain")],
            &format!("{}:{body}", request.method),
        )
    });
    let script = format!(
        r#"
        (async () => {{
            const rewritten = await fetch({url:?} + '/see-other', {{
                method: 'POST',
                body: 'secret',
                redirect: 'follow'
            }});
            const preserved = await fetch({url:?} + '/keep', {{
                method: 'POST',
                body: 'secret',
                redirect: 'follow'
            }});
            return rewritten.status + ':' + rewritten.redirected + ':' + await rewritten.text()
                + '#' + preserved.status + ':' + preserved.redirected + ':' + await preserved.text();
        }})();
        "#
    );
    let output = run_js(&script).expect("follow rewrite");
    assert_eq!(output, "200:true:GET:#200:true:POST:secret", "got {output}");
}

#[test]
#[serial_test::serial]
fn fetch_follow_stops_after_twenty_hops() {
    let url = spawn_router(|_| http_raw(302, "Found", &[("Location", "/loop")], ""));
    let script = format!(
        r#"
        (async () => {{
            try {{
                await fetch({url:?} + '/loop');
                return 'no-throw';
            }} catch (error) {{
                return String(error && error.message ? error.message : error);
            }}
        }})();
        "#
    );
    let output = run_js(&script).expect("redirect cap");
    assert!(output.contains("Too many redirects"), "got {output}");
}

#[test]
#[serial_test::serial]
fn fetch_follow_drops_authorization_on_cross_origin() {
    let destination = spawn_router(|request| {
        let kept = request
            .header_text
            .to_ascii_lowercase()
            .contains("authorization:");
        http_raw(
            200,
            "OK",
            &[("Content-Type", "text/plain")],
            if kept { "kept" } else { "stripped" },
        )
    });
    let location = destination.clone();
    let start = spawn_router(move |_| http_raw(302, "Found", &[("Location", &location)], ""));
    let script = format!(
        r#"
        (async () => {{
            const response = await fetch({start:?} + '/', {{
                headers: {{ Authorization: 'Bearer secret' }},
                redirect: 'follow'
            }});
            return response.status + ':' + response.redirected + ':' + await response.text();
        }})();
        "#
    );
    let output = run_js(&script).expect("cross-origin redirect");
    assert_eq!(output, "200:true:stripped", "got {output}");
}

/// Send `head`, then each chunk after its delay. Serves every connection on its
/// own thread, so overlapping requests overlap here too.
fn spawn_slow(head: &'static str, chunks: &'static [(u64, &'static str)]) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("addr");
    thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            thread::spawn(move || {
                let _ = stream.set_nodelay(true);
                read_until_request_headers(&mut stream);
                let _ = stream.write_all(head.as_bytes());
                for (delay_ms, chunk) in chunks {
                    thread::sleep(Duration::from_millis(*delay_ms));
                    if stream.write_all(chunk.as_bytes()).is_err() {
                        break;
                    }
                }
            });
        }
    });
    format!("http://{address}")
}

fn run_cli(file_name: &str, script: &str) -> String {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join(file_name);
    std::fs::write(&file, script).expect("write script");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_amber"))
        .arg("run")
        .arg(&file)
        // Nothing listens there: loopback requests must not use a proxy.
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .env("http_proxy", "http://127.0.0.1:1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn amber");
    let deadline = Instant::now() + Duration::from_secs(15);
    while child.try_wait().expect("wait for amber").is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let output = child.wait_with_output().expect("collect output");
            panic!("amber run did not exit: {output:?}");
        }
        thread::sleep(Duration::from_millis(20));
    }
    let output = child.wait_with_output().expect("collect output");
    assert!(output.status.success(), "amber run failed: {output:?}");
    String::from_utf8_lossy(&output.stdout).to_string()
}

#[test]
#[serial_test::serial]
fn fetch_and_body_methods_return_promises() {
    let url = spawn_router(|_| {
        http_raw(
            200,
            "OK",
            &[("Content-Type", "application/json")],
            r#"{"n":1}"#,
        )
    });
    let script = format!(
        r#"
        (async () => {{
            const pending = fetch({url:?});
            const seen = [pending instanceof Promise, pending.status === undefined];
            const [a, b, c, d] = await Promise.all([pending, fetch({url:?}), fetch({url:?}), fetch({url:?})]);
            const reads = [a.json(), b.text(), c.arrayBuffer(), d.blob()];
            seen.push(reads.every((read) => read instanceof Promise), a.bodyUsed);
            const [json, text, buffer, blob] = await Promise.all(reads);
            seen.push(json.n, text, buffer instanceof ArrayBuffer, buffer.byteLength);
            seen.push(blob instanceof Blob, blob.size, blob.type);
            const again = a.text();
            seen.push(again instanceof Promise, await again.catch((error) => error.name));
            return seen.join('|');
        }})();
        "#
    );
    assert_eq!(
        run_js(&script).expect("promises"),
        r#"true|true|true|true|1|{"n":1}|true|7|true|7|application/json|true|TypeError"#
    );
}

#[test]
#[serial_test::serial]
fn fetch_failures_reject_and_never_throw() {
    let script = r#"
        (async () => {
            const calls = [
                () => fetch(),
                () => fetch('http://127.0.0.1:1/'),
                () => fetch('http://127.0.0.1:1/', { redirect: 'sideways' }),
                () => fetch('http://127.0.0.1:1/', { mode: 'sideways' }),
                () => fetch('http://127.0.0.1:1/', { get method() { throw new RangeError('getter'); } }),
                () => new Response('not json').json(),
            ];
            const names = [];
            for (const call of calls) {
                let promise;
                try { promise = call(); } catch (error) { names.push('threw ' + error.name); continue; }
                names.push(await promise.then(() => 'resolved', (error) => error.name));
            }
            return names.join('|');
        })();
        "#;
    assert_eq!(
        run_js(script).expect("rejections"),
        "TypeError|TypeError|TypeError|TypeError|RangeError|SyntaxError"
    );
}

#[test]
#[serial_test::serial]
fn fetch_reaches_a_server_in_the_same_process() {
    let script = r#"
        const http = require('http');
        const server = http.createServer((req, res) => {
            const chunks = [];
            req.on('data', (chunk) => chunks.push(chunk));
            req.on('end', () => setTimeout(() => res.end(req.method + req.url + chunks.join('')), 20));
        });
        const listening = new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
        (async () => {
            await listening;
            const base = 'http://127.0.0.1:' + server.address().port;
            const first = await (await fetch(base + '/a')).text();
            const rest = await Promise.all(['/b', '/c'].map(async (path) => {
                const response = await fetch(base + path, { method: 'POST', body: 'x' });
                return response.text();
            }));
            server.close();
            return [first, ...rest].join('|');
        })();
        "#;
    assert_eq!(run_js(script).expect("self fetch"), "GET/a|POST/bx|POST/cx");
}

#[test]
#[serial_test::serial]
fn amber_run_top_level_await_fetches_its_own_server_and_exits() {
    let stdout = run_cli(
        "self.mjs",
        r#"
        const server = require('http').createServer((req, res) => res.end('own ' + req.url));
        await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
        const response = await fetch(`http://127.0.0.1:${server.address().port}/tla`);
        console.log(await response.text());
        server.close();
        "#,
    );
    assert!(stdout.contains("own /tla"), "got {stdout}");
}

#[test]
#[serial_test::serial]
fn a_request_handler_can_await_fetch_while_the_server_keeps_running() {
    let upstream = spawn_router(|request| http_raw(200, "OK", &[], &request.path));
    let script = format!(
        r#"
        const http = require('http');
        const server = http.createServer(async (req, res) => {{
            const response = await fetch({upstream:?} + req.url);
            res.end('proxied ' + await response.text());
        }});
        server.listen(0, '127.0.0.1', async () => {{
            const response = await fetch('http://127.0.0.1:' + server.address().port + '/up');
            console.log(await response.text());
            server.close();
        }});
        "#
    );
    let stdout = run_cli("proxy.js", &script);
    assert!(stdout.contains("proxied /up"), "got {stdout}");
}

#[test]
#[serial_test::serial]
fn a_worker_can_fetch_from_a_server_on_the_main_thread() {
    let stdout = run_cli(
        "worker.js",
        r#"
        const http = require('http');
        const { Worker } = require('worker_threads');
        const server = http.createServer((req, res) => res.end('main ' + req.url));
        server.listen(0, '127.0.0.1', () => {
            const url = `http://127.0.0.1:${server.address().port}/from-worker`;
            // No message listener: only the pending fetch keeps this worker alive.
            const worker = new Worker(`
                const { parentPort } = require('worker_threads');
                fetch('${url}').then((response) => response.text()).then((text) => parentPort.postMessage(text));
            `, { eval: true });
            worker.on('message', (text) => console.log(text));
            worker.on('exit', () => server.close());
        });
        "#,
    );
    assert!(stdout.contains("main /from-worker"), "got {stdout}");
}

#[test]
#[serial_test::serial]
fn timers_run_and_requests_overlap_while_fetch_is_pending() {
    let url = spawn_slow(
        "",
        &[(
            400,
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
        )],
    );
    let script = format!(
        r#"
        (async () => {{
            let ticks = 0;
            const interval = setInterval(() => ticks++, 10);
            const texts = await Promise.all([1, 2, 3].map(async () => (await fetch({url:?})).text()));
            clearInterval(interval);
            return texts.join() + '|' + (ticks >= 5);
        }})();
        "#
    );
    let started = Instant::now();
    assert_eq!(run_js(&script).expect("overlap"), "ok,ok,ok|true");
    assert!(
        started.elapsed() < Duration::from_millis(1100),
        "three 400 ms requests ran one after another: {:?}",
        started.elapsed()
    );
}

#[test]
#[serial_test::serial]
fn abort_rejects_a_pending_request_with_the_signal_reason() {
    let url = spawn_slow(
        "",
        &[(3000, "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")],
    );
    let script = format!(
        r#"
        (async () => {{
            const byDefault = new AbortController();
            const custom = new AbortController();
            setTimeout(() => {{ byDefault.abort(); custom.abort('mine'); }}, 30);
            const errors = await Promise.all([
                fetch({url:?}, {{ signal: byDefault.signal }}).catch((error) => error),
                fetch({url:?}, {{ signal: custom.signal }}).catch((error) => error),
                fetch({url:?}, {{ signal: AbortSignal.timeout(30) }}).catch((error) => error),
            ]);
            return [errors[0].name, errors[0] === byDefault.signal.reason, errors[1], errors[2].name].join('|');
        }})();
        "#
    );
    let started = Instant::now();
    assert_eq!(
        run_js(&script).expect("abort"),
        "AbortError|true|mine|TimeoutError"
    );
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "abort waited for the server: {:?}",
        started.elapsed()
    );
}

#[test]
#[serial_test::serial]
fn abort_rejects_an_unfinished_body_read_but_not_a_finished_one() {
    let url = spawn_slow(
        "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nAAA",
        &[(3000, "BBB")],
    );
    let done = spawn_router(|_| http_raw(200, "OK", &[], "whole"));
    let script = format!(
        r#"
        (async () => {{
            const text = new AbortController();
            const stream = new AbortController();
            const textRead = (await fetch({url:?}, {{ signal: text.signal }})).text();
            const reader = (await fetch({url:?}, {{ signal: stream.signal }})).body.getReader();
            const first = await reader.read();
            const secondRead = reader.read();
            setTimeout(() => {{ text.abort(); stream.abort(); }}, 30);
            const errors = await Promise.all([textRead, secondRead].map((read) => read.catch((error) => error.name)));

            const finished = new AbortController();
            const response = await fetch({done:?}, {{ signal: finished.signal }});
            const copy = response.clone();
            await response.text();
            finished.abort();
            return [first.value.length, ...errors, await copy.text()].join('|');
        }})();
        "#
    );
    let started = Instant::now();
    assert_eq!(
        run_js(&script).expect("body abort"),
        "3|AbortError|AbortError|whole"
    );
    assert!(started.elapsed() < Duration::from_millis(1500));
}

#[test]
#[serial_test::serial]
fn overlapping_reads_settle_in_call_order() {
    let url = spawn_slow(
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
        &[
            (40, "1\r\na\r\n"),
            (40, "1\r\nb\r\n"),
            (40, "1\r\nc\r\n0\r\n\r\n"),
        ],
    );
    let script = format!(
        r#"
        (async () => {{
            const reader = (await fetch({url:?})).body.getReader();
            const order = [];
            await Promise.all([0, 1, 2, 3].map(async (index) => {{
                const {{ done, value }} = await reader.read();
                order.push(index + ':' + (done ? 'done' : String.fromCharCode(...value)));
            }}));
            return order.join('|');
        }})();
        "#
    );
    assert_eq!(run_js(&script).expect("reads"), "0:a|1:b|2:c|3:done");
}

#[test]
#[serial_test::serial]
fn a_truncated_body_rejects_for_the_response_and_its_clone() {
    let url = spawn_slow(
        "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nAAA",
        &[],
    );
    let script = format!(
        r#"
        (async () => {{
            const response = await fetch({url:?});
            const copy = response.clone();
            const first = await response.text().catch((error) => error.name);
            const second = await copy.text().catch((error) => error.name);
            return first + '|' + second;
        }})();
        "#
    );
    assert_eq!(run_js(&script).expect("truncated"), "TypeError|TypeError");
}

/// A keep-alive server that answers after 100 ms, so a burst of requests really
/// is concurrent. Counts the connections it accepted.
fn spawn_keep_alive() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("addr"));
    let accepted = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&accepted);
    thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            counter.fetch_add(1, Ordering::SeqCst);
            thread::spawn(move || {
                let _ = stream.set_nodelay(true);
                let mut request = Vec::new();
                let mut buffer = [0u8; 1024];
                while let Ok(read @ 1..) = stream.read(&mut buffer) {
                    request.extend_from_slice(&buffer[..read]);
                    if !request.ends_with(b"\r\n\r\n") {
                        continue;
                    }
                    request.clear();
                    thread::sleep(Duration::from_millis(100));
                    let response = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
                    if stream.write_all(response).is_err() {
                        break;
                    }
                }
            });
        }
    });
    (url, accepted)
}

#[test]
#[serial_test::serial]
fn a_second_burst_reuses_the_connections_of_the_first() {
    let (url, accepted) = spawn_keep_alive();
    let script = format!(
        r#"
        (async () => {{
            let ok = 0;
            for (let burst = 0; burst < 3; burst++) {{
                await Promise.all(Array.from({{ length: 100 }}, async () => {{
                    if (await (await fetch({url:?})).text() === 'ok') ok++;
                }}));
            }}
            return String(ok);
        }})();
        "#
    );
    assert_eq!(run_js(&script).expect("bursts"), "300");
    let accepted = accepted.load(Ordering::SeqCst);
    assert!(
        accepted <= 120,
        "300 requests, 100 at a time, opened {accepted} connections"
    );
}

/// Run `script` with `ulimit <limit>` applied first.
#[cfg(unix)]
fn run_cli_with_ulimit(limit: &str, script: &str) -> std::process::Output {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("burst.js");
    std::fs::write(&file, script).expect("write script");
    std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("ulimit {limit} && exec \"$0\" run \"$1\""))
        .arg(env!("CARGO_BIN_EXE_amber"))
        .arg(&file)
        .output()
        .expect("run amber")
}

#[cfg(unix)]
#[test]
#[serial_test::serial]
fn more_requests_than_file_descriptors_queue_instead_of_failing() {
    let (url, accepted) = spawn_keep_alive();
    // The timer is first used while the sockets hold every descriptor.
    let script = format!(
        r#"
        const errors = new Set();
        let ok = 0;
        const requests = Array.from({{ length: 600 }}, () => fetch({url:?})
            .then((response) => response.text())
            .then(() => ok++, (error) => errors.add(error.message)));
        const timer = fetch({url:?}).then(() => new Promise((resolve) => setTimeout(resolve, 10)));
        Promise.all([...requests, timer]).then(() => console.log('ok=' + ok, [...errors].join()));
        "#
    );
    let output = run_cli_with_ulimit("-n 128", &script);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("ok=600"), "got {output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("panicked"), "got {stderr}");
    let accepted = accepted.load(Ordering::SeqCst);
    assert!(accepted < 600, "opened {accepted} connections");
}

#[cfg(unix)]
#[test]
#[serial_test::serial]
fn unread_responses_may_exceed_the_soft_descriptor_limit() {
    let (url, _) = spawn_keep_alive();
    let script = format!(
        r#"
        (async () => {{
            const responses = await Promise.all(Array.from({{ length: 400 }}, () => fetch({url:?})));
            const texts = await Promise.all(responses.map((response) => response.text()));
            console.log('ok=' + texts.filter((text) => text === 'ok').length);
        }})();
        "#
    );
    let output = run_cli_with_ulimit("-S -n 256", &script);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("ok=400"), "got {output:?}");
}
