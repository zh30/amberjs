//! net-02: async cleartext client with in-process loopback + binary integrity.

use amberjs::nodejs_core::http::reset_http_server_channel;
use amberjs::runtime_minimal::MinimalRuntime;
use serial_test::serial;
use std::thread;
use std::time::Duration;

fn eval(code: &str) -> String {
    reset_http_server_channel();
    thread::sleep(Duration::from_millis(150));
    let mut runtime = MinimalRuntime::new().expect("runtime");
    runtime
        .execute_code(code)
        .unwrap_or_else(|error| panic!("{code} should evaluate: {error}"))
        .trim()
        .to_string()
}

#[test]
#[serial]
fn http_client_loopback_same_runtime_delivers_response() {
    let out = eval(
        r#"
        const http = require('http');
        const got = [];
        const server = http.createServer((req, res) => {
          got.push('method=' + req.method);
          res.writeHead(200, { 'Content-Type': 'text/plain', 'Content-Length': 5 });
          res.end('pong\n');
        });
        server.listen(0, '127.0.0.1');
        const port = server.address().port;
        http.get('http://127.0.0.1:' + port + '/ping', (res) => {
          res.on('data', (c) => got.push('body=' + c));
          res.on('end', () => got.push('end'));
        });
        server.close();
        got.join('|');
        "#,
    );
    assert!(
        out.contains("method=GET"),
        "server should handle in-process request: {out}"
    );
    assert!(out.contains("body=pong"), "response body: {out}");
    assert!(out.contains("end"), "response end: {out}");
}

#[test]
#[serial]
fn http_client_binary_request_and_response_ff00fe80() {
    let out = eval(
        r#"
        const http = require('http');
        const got = [];
        const server = http.createServer((req, res) => {
          const parts = [];
          req.on('data', (c) => {
            if (typeof Buffer !== 'undefined' && Buffer.isBuffer(c)) parts.push(c);
            else parts.push(Buffer.from(String(c), 'utf8'));
          });
          req.on('end', () => {
            const body = Buffer.concat(parts);
            got.push('req=' + body.toString('hex'));
            const reply = Buffer.from([0xde, 0xad, 0xbe, 0xef]);
            res.writeHead(200, {
              'Content-Type': 'application/octet-stream',
              'Content-Length': String(reply.length)
            });
            res.end(reply);
          });
        });
        server.listen(0, '127.0.0.1');
        const port = server.address().port;
        const payload = Buffer.from([0xff, 0x00, 0xfe, 0x80]);
        const req = http.request({
          hostname: '127.0.0.1',
          port,
          path: '/bin',
          method: 'POST',
          headers: { 'Content-Type': 'application/octet-stream' }
        }, (res) => {
          res.on('data', (c) => {
            const b = (typeof Buffer !== 'undefined' && Buffer.isBuffer(c))
              ? c
              : Buffer.from(String(c), 'latin1');
            got.push('res=' + b.toString('hex'));
          });
          res.on('end', () => got.push('done'));
        });
        req.end(payload);
        server.close();
        got.join('|');
        "#,
    );
    assert!(
        out.contains("req=ff00fe80"),
        "server must receive exact binary payload: {out}"
    );
    assert!(
        out.contains("res=deadbeef"),
        "client must receive exact binary response: {out}"
    );
    assert!(out.contains("done"), "client end event: {out}");
}
