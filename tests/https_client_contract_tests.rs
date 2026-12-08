//! Pins docs/HTTPS_CLIENT_CONTRACT.md — Preview Node `https` client (rustls + HTTP/1.1).

use amberjs::runtime_minimal::MinimalRuntime;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serial_test::serial;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

fn eval(code: &str) -> String {
    let mut runtime = MinimalRuntime::new().expect("runtime");
    runtime
        .execute_code(code)
        .unwrap_or_else(|error| panic!("{code} should evaluate: {error}"))
        .trim()
        .to_string()
}

fn generate_self_signed_pem() -> (String, String, Vec<u8>) {
    use openssl::asn1::Asn1Time;
    use openssl::bn::{BigNum, MsbOption};
    use openssl::hash::MessageDigest;
    use openssl::pkey::PKey;
    use openssl::rsa::Rsa;
    use openssl::x509::extension::{BasicConstraints, KeyUsage, SubjectAlternativeName};
    use openssl::x509::{X509NameBuilder, X509};

    let rsa = Rsa::generate(2048).expect("rsa");
    let pkey = PKey::from_rsa(rsa).expect("pkey");
    let mut name = X509NameBuilder::new().expect("name");
    name.append_entry_by_text("CN", "localhost").unwrap();
    let name = name.build();
    let mut builder = X509::builder().expect("builder");
    builder.set_version(2).unwrap();
    let mut serial = BigNum::new().unwrap();
    serial.rand(64, MsbOption::MAYBE_ZERO, false).unwrap();
    builder
        .set_serial_number(serial.to_asn1_integer().unwrap().as_ref())
        .unwrap();
    builder.set_subject_name(&name).unwrap();
    builder.set_issuer_name(&name).unwrap();
    builder.set_pubkey(&pkey).unwrap();
    builder
        .set_not_before(Asn1Time::days_from_now(0).unwrap().as_ref())
        .unwrap();
    builder
        .set_not_after(Asn1Time::days_from_now(2).unwrap().as_ref())
        .unwrap();
    builder
        .append_extension(BasicConstraints::new().build().unwrap())
        .unwrap();
    builder
        .append_extension(
            KeyUsage::new()
                .digital_signature()
                .key_encipherment()
                .build()
                .unwrap(),
        )
        .unwrap();
    let mut san = SubjectAlternativeName::new();
    san.dns("localhost").ip("127.0.0.1");
    let san_ext = san.build(&builder.x509v3_context(None, None)).expect("san");
    builder.append_extension(san_ext).unwrap();
    builder.sign(&pkey, MessageDigest::sha256()).unwrap();
    let cert = builder.build();
    let cert_pem = String::from_utf8(cert.to_pem().unwrap()).unwrap();
    let key_pem = String::from_utf8(pkey.private_key_to_pem_pkcs8().unwrap()).unwrap();
    let cert_der = cert.to_der().unwrap();
    (cert_pem, key_pem, cert_der)
}

fn serve_https_once(response: &str) -> (u16, String, std::sync::mpsc::Receiver<String>) {
    let (cert_pem, key_pem, cert_der) = generate_self_signed_pem();
    let cert = CertificateDer::from(cert_der);
    let mut key_reader = std::io::Cursor::new(key_pem.as_bytes());
    let key = rustls_pemfile::pkcs8_private_keys(&mut key_reader)
        .next()
        .expect("key")
        .expect("pkcs8");
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key));
    let mut server_config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .expect("server config");
    server_config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let server_config = Arc::new(server_config);

    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    let response = response.to_string();
    thread::spawn(move || {
        if let Ok((mut tcp, _)) = listener.accept() {
            let mut conn = rustls::ServerConnection::new(server_config).expect("conn");
            let mut stream = rustls::Stream::new(&mut conn, &mut tcp);
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(he) = find_subslice(&buf, b"\r\n\r\n") {
                            let head = &buf[..he];
                            let need: usize = std::str::from_utf8(head)
                                .unwrap_or("")
                                .lines()
                                .find_map(|l| {
                                    l.to_ascii_lowercase()
                                        .strip_prefix("content-length:")
                                        .and_then(|v| v.trim().parse().ok())
                                })
                                .unwrap_or(0);
                            if buf.len() >= he + 4 + need {
                                break;
                            }
                        }
                    }
                    Err(_) => break,
                }
                if std::time::Instant::now() > deadline {
                    break;
                }
            }
            let _ = tx.send(String::from_utf8_lossy(&buf).to_string());
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    });
    thread::sleep(Duration::from_millis(40));
    (port, cert_pem, rx)
}

fn find_subslice(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

const OK_RESP: &str =
    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 5\r\n\r\nhello";

#[test]
#[serial]
fn https_get_with_reject_unauthorized_false_streams_body() {
    let (port, _ca, rx) = serve_https_once(OK_RESP);
    let out = eval(&format!(
        r#"
        const https = require('https');
        const got = [];
        https.get({{
          hostname: '127.0.0.1', port: {port}, path: '/p',
          rejectUnauthorized: false, servername: 'localhost'
        }}, (res) => {{
          got.push('SC=' + res.statusCode);
          got.push('CT=' + res.headers['content-type']);
          res.on('data', (c) => got.push('D=' + c));
          res.on('end', () => got.push('END'));
        }});
        got.join('|');
        "#,
        port = port
    ));
    let req = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("request bytes");
    assert!(req.starts_with("GET /p HTTP/1.1"), "raw: {req}");
    assert_eq!(out, "SC=200|CT=text/plain|D=hello|END");
}

#[test]
#[serial]
fn https_get_url_string_with_ca_pem() {
    let (port, ca, rx) = serve_https_once(OK_RESP);
    let ca_js = ca
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\'', "\\'");
    let out = eval(&format!(
        r#"
        const https = require('https');
        const got = [];
        https.get({{
          hostname: '127.0.0.1', port: {port}, path: '/',
          ca: '{ca}', servername: 'localhost'
        }}, (res) => {{
          got.push('SC=' + res.statusCode);
          res.on('data', (c) => got.push('D=' + c));
          res.on('end', () => got.push('END'));
        }});
        got.join('|');
        "#,
        port = port,
        ca = ca_js
    ));
    let _ = rx.recv_timeout(Duration::from_secs(5)).expect("request");
    assert_eq!(out, "SC=200|D=hello|END");
}

#[test]
#[serial]
fn https_request_posts_body_over_tls() {
    let (port, _ca, rx) = serve_https_once("HTTP/1.1 201 Created\r\nContent-Length: 2\r\n\r\nok");
    let out = eval(&format!(
        r#"
        const https = require('https');
        const got = [];
        const req = https.request({{
          hostname: '127.0.0.1', port: {port}, path: '/submit', method: 'POST',
          rejectUnauthorized: false, servername: 'localhost',
          headers: {{ 'x-token': 'abc' }}
        }}, (res) => {{ got.push('SC=' + res.statusCode); }});
        req.write('hi');
        req.end('!');
        got.join('|');
        "#,
        port = port
    ));
    let req = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("request bytes");
    assert!(req.starts_with("POST /submit HTTP/1.1"), "raw: {req}");
    assert!(req.contains("x-token: abc"), "header: {req}");
    assert!(req.ends_with("hi!"), "body: {req}");
    assert_eq!(out, "SC=201");
}

#[test]
#[serial]
fn https_untrusted_cert_emits_error_when_reject_unauthorized() {
    let (port, _ca, _rx) = serve_https_once(OK_RESP);
    let out = eval(&format!(
        r#"
        const https = require('https');
        let msg = 'none';
        const req = https.request({{
          hostname: '127.0.0.1', port: {port}, path: '/',
          rejectUnauthorized: true, servername: 'localhost'
        }});
        req.on('error', (e) => {{ msg = e.message || String(e); }});
        req.end();
        msg.indexOf('failed') >= 0 || msg.indexOf('TLS') >= 0 || msg.indexOf('certificate') >= 0
          ? 'ERR' : ('BAD:' + msg);
        "#,
        port = port
    ));
    assert_eq!(out, "ERR");
}
