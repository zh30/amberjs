//! Pins docs/TLS_CONTRACT.md — `tls.connect` against an independent rustls server:
//! handshake, ALPN, protocol versions, certificate verification codes, client certificates.

mod secure_peer;

use secure_peer::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::Duration;

const T: Duration = Duration::from_secs(40);

fn greeter(stream: &mut RustTlsStream) {
    if stream.write_all(b"hello-from-rust\n").is_err() {
        return;
    }
    let _ = stream.flush();
    let mut line = String::new();
    let mut reader = BufReader::new(&mut *stream);
    if reader.read_line(&mut line).is_ok() && !line.is_empty() {
        let _ = reader.get_mut().write_all(format!("got:{line}").as_bytes());
        let _ = reader.get_mut().flush();
    }
    stream.conn.send_close_notify();
    let _ = stream.flush();
}

fn client_script(port: u16, options: &str) -> String {
    format!(
        r#"
const tls = require('tls');
const fs = require('fs');
const read = (n) => fs.readFileSync('__FIXTURES__/' + n);
const opts = Object.assign({{ host: '127.0.0.1', port: {port}, servername: 'localhost' }}, ({options}));
let buf = '';
const s = tls.connect(opts, () => s.write('ping\n'));
s.setEncoding('utf8');
s.on('data', (d) => (buf += d));
s.on('error', (e) => console.log('ERROR ' + e.code));
s.on('end', () => {{
  console.log('RESULT ' + JSON.stringify({{
    authorized: s.authorized,
    authorizationError: s.authorizationError,
    alpn: s.alpnProtocol,
    protocol: s.getProtocol(),
    cn: s.getPeerCertificate().subject.CN,
    encrypted: s.encrypted,
    buf,
  }}));
}});
"#
    )
}

fn result(out: &Completed) -> serde_json::Value {
    serde_json::from_str(&out.line("RESULT ")).expect("json result")
}

#[test]
fn connect_with_ca_authorizes_and_negotiates_alpn() {
    let config = server_config("server.pem", "server.key", &["h2", "http/1.1"], None, None);
    let port = spawn_tls_server(config, greeter);
    let out = run_amber(
        &client_script(port, "{ ca: read('ca.pem'), ALPNProtocols: ['http/1.1'] }"),
        T,
    );
    let r = result(&out);
    assert_eq!(r["authorized"], true, "{out:?}", out = out.stdout);
    assert!(r["authorizationError"].is_null());
    assert_eq!(r["alpn"], "http/1.1");
    assert_eq!(r["cn"], "localhost");
    assert_eq!(r["encrypted"], true);
    assert_eq!(r["buf"], "hello-from-rust\ngot:ping\n");
    assert!(matches!(
        r["protocol"].as_str(),
        Some("TLSv1.3" | "TLSv1.2")
    ));
}

#[test]
fn connect_alpn_server_preference_and_no_alpn() {
    let config = server_config("server.pem", "server.key", &["h2", "http/1.1"], None, None);
    let port = spawn_tls_server(config, greeter);
    let out = run_amber(
        &client_script(
            port,
            "{ ca: read('ca.pem'), ALPNProtocols: ['http/1.1', 'h2'] }",
        ),
        T,
    );
    assert_eq!(
        result(&out)["alpn"],
        "h2",
        "rustls picks by server preference"
    );

    let out = run_amber(&client_script(port, "{ ca: read('ca.pem') }"), T);
    assert_eq!(result(&out)["alpn"], false);
}

#[test]
fn connect_negotiates_tls12_and_honors_min_version() {
    let config = server_config(
        "server.pem",
        "server.key",
        &[],
        None,
        Some(&[&rustls::version::TLS12]),
    );
    let port = spawn_tls_server(config, greeter);
    let out = run_amber(&client_script(port, "{ ca: read('ca.pem') }"), T);
    assert_eq!(result(&out)["protocol"], "TLSv1.2");

    let out = run_amber(
        &client_script(port, "{ ca: read('ca.pem'), minVersion: 'TLSv1.3' }"),
        T,
    );
    assert!(
        out.stdout.contains("ERROR "),
        "TLS 1.3-only client must fail against a TLS 1.2 server: {}",
        out.stdout
    );
    assert!(!out.stdout.contains("RESULT "));

    let tls13 = server_config(
        "server.pem",
        "server.key",
        &[],
        None,
        Some(&[&rustls::version::TLS13]),
    );
    let port13 = spawn_tls_server(tls13, greeter);
    let out = run_amber(
        &client_script(port13, "{ ca: read('ca.pem'), maxVersion: 'TLSv1.2' }"),
        T,
    );
    assert!(out.stdout.contains("ERROR "), "{}", out.stdout);
}

#[test]
fn connect_reports_node_certificate_error_codes() {
    let cases: [(&str, &str, &str, &str); 5] = [
        (
            "server",
            "{}",
            "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
            "default roots do not trust the test CA",
        ),
        (
            "selfsigned",
            "{}",
            "DEPTH_ZERO_SELF_SIGNED_CERT",
            "self-signed leaf",
        ),
        (
            "expired",
            "{ ca: read('ca.pem') }",
            "CERT_HAS_EXPIRED",
            "expired leaf",
        ),
        (
            "other",
            "{ ca: read('ca.pem') }",
            "ERR_TLS_CERT_ALTNAME_INVALID",
            "hostname mismatch",
        ),
        (
            "server",
            "{ ca: read('rogue-ca.pem') }",
            "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
            "wrong CA",
        ),
    ];
    for (cert, options, code, why) in cases {
        let config = server_config(
            &format!("{cert}.pem"),
            &format!("{cert}.key"),
            &[],
            None,
            None,
        );
        let port = spawn_tls_server(config, greeter);
        let out = run_amber(&client_script(port, options), T);
        assert_eq!(out.line("ERROR "), code, "{why}: {}", out.stdout);
        assert!(!out.stdout.contains("RESULT "), "{why}");
    }
}

#[test]
fn connect_reject_unauthorized_false_keeps_authorization_error() {
    let config = server_config("expired.pem", "expired.key", &[], None, None);
    let port = spawn_tls_server(config, greeter);
    let out = run_amber(
        &client_script(port, "{ ca: read('ca.pem'), rejectUnauthorized: false }"),
        T,
    );
    let r = result(&out);
    assert_eq!(r["authorized"], false);
    assert_eq!(r["authorizationError"], "CERT_HAS_EXPIRED");
    assert_eq!(r["buf"], "hello-from-rust\ngot:ping\n");
}

#[test]
fn connect_presents_client_certificate_for_mutual_tls() {
    let config = server_config("server.pem", "server.key", &[], Some("ca.pem"), None);
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let tx = Mutex::new(tx);
    let port = spawn_tls_server(config, move |stream| {
        let mut byte = [0u8; 1];
        let _ = stream.read(&mut byte);
        if let Some(certs) = stream.conn.peer_certificates() {
            if let Some(first) = certs.first() {
                let _ = tx.lock().unwrap().send(first.as_ref().to_vec());
            }
        }
        let _ = stream.write_all(b"hi");
        stream.conn.send_close_notify();
        let _ = stream.flush();
    });
    let out = run_amber(
        &client_script(
            port,
            "{ ca: read('ca.pem'), key: read('client.key'), cert: read('client.pem') }",
        ),
        T,
    );
    assert_eq!(result(&out)["buf"], "hi", "{}", out.stdout);
    let presented = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("server saw client cert");
    assert_eq!(presented, load_certs("client.pem")[0].as_ref().to_vec());

    let out = run_amber(&client_script(port, "{ ca: read('ca.pem') }"), T);
    assert!(
        !out.stdout.contains("RESULT ") || result(&out)["buf"] != "hi",
        "client without a certificate must not get a response: {}",
        out.stdout
    );
}

#[test]
fn connect_refused_reports_econnrefused() {
    let port = free_port();
    let out = run_amber(&client_script(port, "{}"), T);
    assert_eq!(out.line("ERROR "), "ECONNREFUSED");
}

#[test]
fn connect_is_asynchronous() {
    let config = server_config("server.pem", "server.key", &[], None, None);
    let port = spawn_tls_server(config, greeter);
    let out = run_amber(
        &format!(
            r#"
const tls = require('tls');
const fs = require('fs');
const s = tls.connect({{ host: '127.0.0.1', port: {port}, servername: 'localhost', ca: fs.readFileSync('__FIXTURES__/ca.pem') }});
console.log('SYNC connecting=' + s.connecting + ' authorized=' + s.authorized + ' encrypted=' + s.encrypted);
s.on('secureConnect', () => {{
  console.log('EVENT authorized=' + s.authorized + ' connecting=' + s.connecting);
  s.destroy();
}});
"#
        ),
        T,
    );
    assert_eq!(
        out.line("SYNC "),
        "connecting=true authorized=false encrypted=true"
    );
    assert_eq!(out.line("EVENT "), "authorized=true connecting=false");
}
