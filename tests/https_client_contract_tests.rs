//! Pins docs/HTTPS_CLIENT_CONTRACT.md — `https.request`/`https.get` against an independent
//! rustls HTTP/1.1 server (verification, bodies, chunked responses, error codes).

mod secure_peer;

use secure_peer::*;
use std::io::Write;
use std::time::Duration;

const T: Duration = Duration::from_secs(40);

fn http_server(cert: &str) -> u16 {
    let config = server_config(
        &format!("{cert}.pem"),
        &format!("{cert}.key"),
        &["http/1.1"],
        None,
        None,
    );
    spawn_tls_server(config, |stream| {
        while let Some((head, body)) = read_http_request(stream) {
            let first = head.lines().next().unwrap_or("").to_string();
            let path = first.split_whitespace().nth(1).unwrap_or("/").to_string();
            let host = head
                .lines()
                .find_map(|l| {
                    l.strip_prefix("Host: ")
                        .or_else(|| l.strip_prefix("host: "))
                })
                .unwrap_or("")
                .to_string();
            if path == "/chunked" {
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: text/plain\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n",
                );
            } else if path == "/missing" {
                let _ = stream.write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 4\r\nConnection: close\r\n\r\nnope",
                );
                let _ = stream.flush();
                return;
            } else {
                let payload = serde_json::json!({
                    "line": first,
                    "host": host,
                    "bodyLen": body.len(),
                    "body": String::from_utf8_lossy(&body),
                })
                .to_string();
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Rust-Peer: yes\r\nContent-Length: {}\r\n\r\n{}",
                        payload.len(),
                        payload
                    )
                    .as_bytes(),
                );
            }
            let _ = stream.flush();
        }
    })
}

fn request_script(port: u16, options: &str, body: Option<&str>) -> String {
    let write_body = body.map(|b| format!("req.write({b});")).unwrap_or_default();
    format!(
        r#"
const https = require('https');
const fs = require('fs');
const ca = fs.readFileSync('__FIXTURES__/ca.pem');
const opts = Object.assign({{ host: 'localhost', port: {port}, path: '/echo', method: 'GET', ca }}, ({options}));
const req = https.request(opts, (res) => {{
  let data = '';
  res.setEncoding('utf8');
  res.on('data', (c) => (data += c));
  res.on('end', () => console.log('RESULT ' + JSON.stringify({{ status: res.statusCode, headers: res.headers, data, authorized: res.socket && res.socket.authorized }})));
}});
req.on('error', (e) => console.log('ERROR ' + e.code));
{write_body}
req.end();
"#
    )
}

fn result(out: &Completed) -> serde_json::Value {
    serde_json::from_str(&out.line("RESULT ")).unwrap_or_else(|_| panic!("{}", out.stdout))
}

#[test]
fn get_verifies_server_and_returns_status_headers_body() {
    let port = http_server("server");
    let out = run_amber(&request_script(port, "{}", None), T);
    let r = result(&out);
    assert_eq!(r["status"], 200);
    assert_eq!(r["headers"]["x-rust-peer"], "yes");
    assert_eq!(r["headers"]["content-type"], "application/json");
    let data: serde_json::Value = serde_json::from_str(r["data"].as_str().unwrap()).unwrap();
    assert_eq!(data["line"], "GET /echo HTTP/1.1");
    assert_eq!(data["host"], format!("localhost:{port}"));
}

#[test]
fn post_sends_body_with_content_length() {
    let port = http_server("server");
    let out = run_amber(
        &request_script(
            port,
            "{ method: 'POST', headers: { 'Content-Type': 'text/plain' } }",
            Some("'hello '"),
        )
        .replace("req.end();", "req.end('world');"),
        T,
    );
    let data: serde_json::Value =
        serde_json::from_str(result(&out)["data"].as_str().unwrap()).unwrap();
    assert_eq!(data["line"], "POST /echo HTTP/1.1");
    assert_eq!(data["body"], "hello world");
    assert_eq!(data["bodyLen"], 11);
}

#[test]
fn large_post_body_arrives_intact() {
    let port = http_server("server");
    let out = run_amber(
        &request_script(
            port,
            "{ method: 'POST' }",
            Some("'abcdefghij'.repeat(30000)"),
        ),
        T,
    );
    let data: serde_json::Value =
        serde_json::from_str(result(&out)["data"].as_str().unwrap()).unwrap();
    assert_eq!(data["bodyLen"], 300000);
}

#[test]
fn chunked_response_is_decoded() {
    let port = http_server("server");
    let out = run_amber(&request_script(port, "{ path: '/chunked' }", None), T);
    let r = result(&out);
    assert_eq!(r["data"], "hello world");
    assert_eq!(r["headers"]["transfer-encoding"], "chunked");
}

#[test]
fn non_2xx_status_is_reported_not_thrown() {
    let port = http_server("server");
    let out = run_amber(&request_script(port, "{ path: '/missing' }", None), T);
    let r = result(&out);
    assert_eq!(r["status"], 404);
    assert_eq!(r["data"], "nope");
}

#[test]
fn https_get_accepts_url_strings_and_options() {
    let port = http_server("server");
    let out = run_amber(
        &format!(
            r#"
const https = require('https');
const fs = require('fs');
https.get('https://localhost:{port}/via-url', {{ ca: fs.readFileSync('__FIXTURES__/ca.pem') }}, (res) => {{
  let d = '';
  res.on('data', (c) => (d += c));
  res.on('end', () => console.log('RESULT ' + res.statusCode + ' ' + JSON.parse(d).line));
}}).on('error', (e) => console.log('ERROR ' + e.code));
"#
        ),
        T,
    );
    assert_eq!(out.line("RESULT "), "200 GET /via-url HTTP/1.1");
}

#[test]
fn certificate_failures_surface_node_error_codes() {
    let cases = [
        ("selfsigned", "{}", "DEPTH_ZERO_SELF_SIGNED_CERT"),
        (
            "server",
            "{ ca: undefined }",
            "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
        ),
        ("expired", "{}", "CERT_HAS_EXPIRED"),
        ("other", "{}", "ERR_TLS_CERT_ALTNAME_INVALID"),
    ];
    for (cert, options, code) in cases {
        let port = http_server(cert);
        let out = run_amber(&request_script(port, options, None), T);
        assert_eq!(out.line("ERROR "), code, "{cert}: {}", out.stdout);
    }
}

#[test]
fn reject_unauthorized_false_allows_untrusted_server() {
    let port = http_server("selfsigned");
    let out = run_amber(
        &request_script(port, "{ ca: undefined, rejectUnauthorized: false }", None),
        T,
    );
    let r = result(&out);
    assert_eq!(r["status"], 200);
}

#[test]
fn check_server_identity_override_is_honored() {
    let port = http_server("other");
    let out = run_amber(
        &request_script(port, "{ checkServerIdentity: () => undefined }", None),
        T,
    );
    assert_eq!(result(&out)["status"], 200, "{}", out.stdout);
}

#[test]
fn https_scheme_routes_through_http_request() {
    let port = http_server("server");
    let out = run_amber(
        &format!(
            r#"
const http = require('http');
const fs = require('fs');
http.get('https://localhost:{port}/via-http', {{ ca: fs.readFileSync('__FIXTURES__/ca.pem') }}, (res) => {{
  res.resume();
  res.on('end', () => console.log('RESULT ' + res.statusCode));
}}).on('error', (e) => console.log('ERROR ' + e.code));
"#
        ),
        T,
    );
    assert_eq!(out.line("RESULT "), "200");
}

#[test]
fn keep_alive_agent_reuses_one_tls_connection() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    let accepted = Arc::new(AtomicUsize::new(0));
    let counter = accepted.clone();
    let config = server_config("server.pem", "server.key", &["http/1.1"], None, None);
    let port = spawn_tls_server(config, move |stream| {
        counter.fetch_add(1, Ordering::SeqCst);
        while let Some((_, _)) = read_http_request(stream) {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
            let _ = stream.flush();
        }
    });
    let out = run_amber(
        &format!(
            r#"
const https = require('https');
const fs = require('fs');
const agent = new https.Agent({{ keepAlive: true, ca: fs.readFileSync('__FIXTURES__/ca.pem') }});
const get = () => new Promise((resolve, reject) => {{
  https.get({{ host: 'localhost', port: {port}, path: '/', agent }}, (res) => {{
    let d = '';
    res.on('data', (c) => (d += c));
    res.on('end', () => resolve(d));
  }}).on('error', reject);
}});
get().then(() => get()).then((d) => {{ console.log('RESULT ' + d); agent.destroy(); }}).catch((e) => console.log('ERROR ' + e.code));
"#
        ),
        T,
    );
    assert_eq!(out.line("RESULT "), "ok", "{}", out.stdout);
    assert_eq!(
        accepted.load(Ordering::SeqCst),
        1,
        "second request must reuse the TLS connection"
    );
}
