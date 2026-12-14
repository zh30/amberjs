//! Pins docs/TLS_CONTRACT.md — `tls.createServer` driven by an independent rustls client:
//! handshake, SNI, ALPN, protocol version, mutual TLS and socket properties.

mod secure_peer;

use secure_peer::*;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

const W: Duration = Duration::from_secs(40);

fn server_script(options: &str) -> String {
    format!(
        r#"
const tls = require('tls');
const fs = require('fs');
const read = (n) => fs.readFileSync('__FIXTURES__/' + n);
const srv = tls.createServer(Object.assign({{ key: read('server.key'), cert: read('server.pem') }}, ({options})), (s) => {{
  const peer = s.getPeerCertificate();
  console.log('CONN ' + JSON.stringify({{
    authorized: s.authorized,
    alpn: s.alpnProtocol,
    servername: s.servername,
    protocol: s.getProtocol(),
    encrypted: s.encrypted,
    peerCN: peer && peer.subject ? peer.subject.CN : null,
  }}));
  s.on('data', (d) => s.write('echo:' + d));
  s.on('error', (e) => console.log('SOCKERR ' + e.code));
  s.on('end', () => s.end());
}});
srv.on('tlsClientError', (e) => console.log('CLIENTERR ' + (e && e.code)));
srv.listen(0, '127.0.0.1', () => console.log('PORT ' + srv.address().port));
"#
    )
}

struct Exchange {
    alpn: Option<Vec<u8>>,
    version: Option<rustls::ProtocolVersion>,
    reply: String,
}

fn exchange(
    port: u16,
    config: std::sync::Arc<rustls::ClientConfig>,
    name: &'static str,
) -> std::io::Result<Exchange> {
    let tcp = TcpStream::connect(("127.0.0.1", port))?;
    tcp.set_read_timeout(Some(Duration::from_secs(15)))?;
    let conn = rustls::ClientConnection::new(config, name.try_into().expect("server name"))
        .map_err(std::io::Error::other)?;
    let mut stream = rustls::StreamOwned::new(conn, tcp);
    stream.write_all(b"hello")?;
    stream.flush()?;
    let mut reply = [0u8; 10];
    stream.read_exact(&mut reply)?;
    Ok(Exchange {
        alpn: stream.conn.alpn_protocol().map(|p| p.to_vec()),
        version: stream.conn.protocol_version(),
        reply: String::from_utf8_lossy(&reply).to_string(),
    })
}

#[test]
fn server_handshake_echo_sni_and_alpn() {
    let mut p = AmberProcess::spawn(&server_script("{ ALPNProtocols: ['h2', 'http/1.1'] }"));
    let port = p.port();
    let cfg = client_config("ca.pem", &["http/1.1"], None, None);
    let got = exchange(port, cfg, "localhost").expect("exchange");
    assert_eq!(got.reply, "echo:hello");
    assert_eq!(got.alpn.as_deref(), Some(&b"http/1.1"[..]));
    let conn: serde_json::Value = serde_json::from_str(&p.wait_for("CONN ", W)).expect("conn json");
    assert_eq!(conn["alpn"], "http/1.1");
    assert_eq!(conn["servername"], "localhost");
    assert_eq!(conn["encrypted"], true);
    assert_eq!(
        conn["authorized"], false,
        "no client certificate was requested"
    );
}

#[test]
fn server_picks_h2_when_client_offers_it_and_negotiates_tls13_by_default() {
    let mut p = AmberProcess::spawn(&server_script("{ ALPNProtocols: ['h2', 'http/1.1'] }"));
    let port = p.port();
    let cfg = client_config("ca.pem", &["h2", "http/1.1"], None, None);
    let got = exchange(port, cfg, "localhost").expect("exchange");
    assert_eq!(got.alpn.as_deref(), Some(&b"h2"[..]));
    assert_eq!(got.version, Some(rustls::ProtocolVersion::TLSv1_3));
    let conn: serde_json::Value = serde_json::from_str(&p.wait_for("CONN ", W)).unwrap();
    assert_eq!(conn["alpn"], "h2");
    assert_eq!(conn["protocol"], "TLSv1.3");
}

#[test]
fn server_serves_tls12_only_clients() {
    let mut p = AmberProcess::spawn(&server_script("{}"));
    let port = p.port();
    let cfg = client_config("ca.pem", &[], None, Some(&[&rustls::version::TLS12]));
    let got = exchange(port, cfg, "localhost").expect("exchange");
    assert_eq!(got.version, Some(rustls::ProtocolVersion::TLSv1_2));
    let conn: serde_json::Value = serde_json::from_str(&p.wait_for("CONN ", W)).unwrap();
    assert_eq!(conn["protocol"], "TLSv1.2");
    assert_eq!(conn["alpn"], false);
}

#[test]
fn server_min_version_rejects_older_clients() {
    let mut p = AmberProcess::spawn(&server_script("{ minVersion: 'TLSv1.3' }"));
    let port = p.port();
    let cfg = client_config("ca.pem", &[], None, Some(&[&rustls::version::TLS12]));
    assert!(exchange(port, cfg, "localhost").is_err());
}

#[test]
fn server_request_cert_authorizes_trusted_client_certificate() {
    let mut p = AmberProcess::spawn(&server_script(
        "{ requestCert: true, rejectUnauthorized: true, ca: read('ca.pem') }",
    ));
    let port = p.port();
    let cfg = client_config("ca.pem", &[], Some(("client.pem", "client.key")), None);
    let got = exchange(port, cfg, "localhost").expect("exchange");
    assert_eq!(got.reply, "echo:hello");
    let conn: serde_json::Value = serde_json::from_str(&p.wait_for("CONN ", W)).unwrap();
    assert_eq!(conn["authorized"], true);
    assert_eq!(conn["peerCN"], "amber-client");
}

#[test]
fn server_request_cert_rejects_missing_and_untrusted_client_certificates() {
    let mut p = AmberProcess::spawn(&server_script(
        "{ requestCert: true, rejectUnauthorized: true, ca: read('ca.pem') }",
    ));
    let port = p.port();

    let none = client_config("ca.pem", &[], None, None);
    assert!(exchange(port, none, "localhost").is_err(), "no client cert");
    let code = p.wait_for("CLIENTERR ", W);
    assert_eq!(code, "ERR_SSL_PEER_DID_NOT_RETURN_A_CERTIFICATE");

    let rogue = client_config(
        "ca.pem",
        &[],
        Some(("rogue-client.pem", "rogue-client.key")),
        None,
    );
    assert!(
        exchange(port, rogue, "localhost").is_err(),
        "rogue client cert"
    );
    let code = p.wait_for("CLIENTERR ", W);
    assert_eq!(code, "UNABLE_TO_VERIFY_LEAF_SIGNATURE");
}

#[test]
fn server_request_cert_without_reject_exposes_unauthorized_peers() {
    let mut p = AmberProcess::spawn(&server_script(
        "{ requestCert: true, rejectUnauthorized: false, ca: read('ca.pem') }",
    ));
    let port = p.port();
    let cfg = client_config("ca.pem", &[], None, None);
    let got = exchange(port, cfg, "localhost").expect("exchange");
    assert_eq!(got.reply, "echo:hello");
    let conn: serde_json::Value = serde_json::from_str(&p.wait_for("CONN ", W)).unwrap();
    assert_eq!(conn["authorized"], false);
}

#[test]
fn server_unsupported_callbacks_fail_loudly() {
    let out = run_amber(
        r#"
const tls = require('tls');
for (const opt of ['SNICallback', 'ALPNCallback']) {
  try {
    tls.createServer({ [opt]: () => {} });
    console.log('NOTHROW ' + opt);
  } catch (e) {
    console.log('THROW ' + opt + ' ' + e.code);
  }
}
"#,
        Duration::from_secs(20),
    );
    assert!(
        out.stdout
            .contains("THROW SNICallback ERR_FEATURE_UNAVAILABLE_ON_PLATFORM"),
        "{}",
        out.stdout
    );
    assert!(
        out.stdout
            .contains("THROW ALPNCallback ERR_FEATURE_UNAVAILABLE_ON_PLATFORM"),
        "{}",
        out.stdout
    );
}
