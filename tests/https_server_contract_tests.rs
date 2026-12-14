//! Pins docs/HTTPS_CLIENT_CONTRACT.md (server half) — `https.createServer` driven by an
//! independent rustls client speaking raw HTTP/1.1.

mod secure_peer;

use secure_peer::*;
use std::time::Duration;

const W: Duration = Duration::from_secs(40);

const SERVER: &str = r#"
const https = require('https');
const fs = require('fs');
const read = (n) => fs.readFileSync('__FIXTURES__/' + n);
const server = https.createServer({ key: read('server.key'), cert: read('server.pem') }, (req, res) => {
  let body = '';
  req.on('data', (c) => (body += c));
  req.on('end', () => {
    if (req.url === '/redirect') {
      res.writeHead(302, { Location: '/target' });
      return res.end();
    }
    res.setHeader('Content-Type', 'application/json');
    res.setHeader('X-Amber-Peer', 'yes');
    res.end(JSON.stringify({ method: req.method, url: req.url, host: req.headers.host, bodyLen: body.length, encrypted: !!req.socket.encrypted, ua: req.headers['user-agent'] || null }));
  });
});
server.listen(0, '127.0.0.1', () => console.log('PORT ' + server.address().port));
"#;

fn split(resp: &[u8]) -> (String, String) {
    let text = String::from_utf8_lossy(resp).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    (head.to_string(), body.to_string())
}

fn json_body(body: &str) -> serde_json::Value {
    let start = body.find('{').expect("json start");
    let end = body.rfind('}').expect("json end");
    serde_json::from_str(&body[start..=end]).expect("json")
}

#[test]
fn server_answers_get_over_verified_tls_with_http11_alpn() {
    let mut p = AmberProcess::spawn(SERVER);
    let port = p.port();
    let cfg = client_config("ca.pem", &["h2", "http/1.1"], None, None);
    let resp = https_raw(
        port,
        cfg,
        b"GET /hello?x=1 HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .expect("response");
    let (head, body) = split(&resp);
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert!(
        head.to_ascii_lowercase().contains("x-amber-peer: yes"),
        "{head}"
    );
    let v = json_body(&body);
    assert_eq!(v["method"], "GET");
    assert_eq!(v["url"], "/hello?x=1");
    assert_eq!(v["host"], "localhost");
    assert_eq!(v["encrypted"], true);
}

#[test]
fn server_only_advertises_http11_even_when_client_offers_h2() {
    let mut p = AmberProcess::spawn(SERVER);
    let port = p.port();
    let cfg = client_config("ca.pem", &["h2", "http/1.1"], None, None);
    let tcp = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    let conn = rustls::ClientConnection::new(cfg, "localhost".try_into().unwrap()).unwrap();
    let mut stream = rustls::StreamOwned::new(conn, tcp);
    use std::io::Write;
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .unwrap();
    stream.flush().unwrap();
    assert_eq!(stream.conn.alpn_protocol(), Some(&b"http/1.1"[..]));
}

#[test]
fn server_reads_content_length_and_chunked_request_bodies() {
    let mut p = AmberProcess::spawn(SERVER);
    let port = p.port();
    let cfg = client_config("ca.pem", &[], None, None);

    let fixed = format!(
        "POST /fixed HTTP/1.1\r\nHost: localhost\r\nContent-Length: 300000\r\nConnection: close\r\n\r\n{}",
        "abcdefghij".repeat(30000)
    );
    let resp = https_raw(port, cfg.clone(), fixed.as_bytes()).expect("fixed");
    assert_eq!(json_body(&split(&resp).1)["bodyLen"], 300000);

    let half = "abcdefghij".repeat(15000);
    let chunked = format!(
        "POST /chunked HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{half}\r\n{:x}\r\n{half}\r\n0\r\n\r\n",
        half.len(),
        half.len()
    );
    let resp = https_raw(port, cfg, chunked.as_bytes()).expect("chunked");
    assert_eq!(json_body(&split(&resp).1)["bodyLen"], 300000);
}

#[test]
fn server_sends_redirects_and_headers() {
    let mut p = AmberProcess::spawn(SERVER);
    let port = p.port();
    let cfg = client_config("ca.pem", &[], None, None);
    let resp = https_raw(
        port,
        cfg,
        b"GET /redirect HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .expect("response");
    let (head, _) = split(&resp);
    assert!(head.starts_with("HTTP/1.1 302"), "{head}");
    assert!(
        head.to_ascii_lowercase().contains("location: /target"),
        "{head}"
    );
}

#[test]
fn server_rejects_clients_that_do_not_trust_its_certificate() {
    let mut p = AmberProcess::spawn(SERVER);
    let port = p.port();
    let cfg = client_config("rogue-ca.pem", &[], None, None);
    assert!(https_raw(port, cfg, b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n").is_err());
}

#[test]
fn server_close_invokes_callback_and_emits_close() {
    let out = run_amber(
        r#"
const https = require('https');
const fs = require('fs');
const read = (n) => fs.readFileSync('__FIXTURES__/' + n);
const server = https.createServer({ key: read('server.key'), cert: read('server.pem') }, (req, res) => res.end('x'));
server.on('close', () => console.log('EVENT close'));
server.listen(0, '127.0.0.1', () => {
  console.log('EVENT listening ' + (server.address().port > 0));
  server.close(() => console.log('EVENT callback'));
});
"#,
        W,
    );
    assert!(
        out.stdout.contains("EVENT listening true"),
        "{}",
        out.stdout
    );
    assert!(out.stdout.contains("EVENT callback"), "{}", out.stdout);
    assert!(out.stdout.contains("EVENT close"), "{}", out.stdout);
}

#[test]
fn amber_https_client_talks_to_amber_https_server() {
    let out = run_amber(
        r#"
const https = require('https');
const fs = require('fs');
const read = (n) => fs.readFileSync('__FIXTURES__/' + n);
const server = https.createServer({ key: read('server.key'), cert: read('server.pem') }, (req, res) => {
  let b = '';
  req.on('data', (c) => (b += c));
  req.on('end', () => res.end('echo:' + req.method + ':' + b));
});
server.listen(0, '127.0.0.1', () => {
  const req = https.request({ host: 'localhost', port: server.address().port, method: 'POST', ca: read('ca.pem') }, (res) => {
    let d = '';
    res.on('data', (c) => (d += c));
    res.on('end', () => { console.log('RESULT ' + d); server.close(); });
  });
  req.end('payload');
});
"#,
        W,
    );
    assert_eq!(out.line("RESULT "), "echo:POST:payload", "{}", out.stdout);
}
