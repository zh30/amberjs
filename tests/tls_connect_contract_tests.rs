//! Pins docs/TLS_CONNECT_CONTRACT.md — Preview `tls.connect` handshake carve.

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

fn generate_self_signed_pem() -> (String, Vec<u8>, Vec<u8>) {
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
    let cert_der = cert.to_der().unwrap();
    let key_der = pkey.private_key_to_pkcs8().unwrap();
    (cert_pem, cert_der, key_der)
}

fn start_tls_echo_listener() -> (u16, String) {
    let (cert_pem, cert_der, key_der) = generate_self_signed_pem();
    let cert = CertificateDer::from(cert_der);
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der));
    let server_config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .expect("server config");
    let server_config = Arc::new(server_config);
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        while let Ok((mut tcp, _)) = listener.accept() {
            let cfg = server_config.clone();
            thread::spawn(move || {
                if let Ok(mut conn) = rustls::ServerConnection::new(cfg) {
                    let mut stream = rustls::Stream::new(&mut conn, &mut tcp);
                    let mut buf = [0u8; 64];
                    let _ = stream.read(&mut buf);
                    let _ = stream.write_all(b"ok");
                    let _ = stream.flush();
                }
            });
        }
    });
    thread::sleep(Duration::from_millis(40));
    (port, cert_pem)
}

#[test]
#[serial]
fn tls_connect_succeeds_with_reject_unauthorized_false() {
    let (port, _ca) = start_tls_echo_listener();
    let out = eval(&format!(
        r#"
        const tls = require('tls');
        let hit = false;
        const sock = tls.connect({{
          host: '127.0.0.1', port: {port},
          servername: 'localhost',
          rejectUnauthorized: false
        }}, function() {{ hit = true; }});
        ['auth=' + sock.authorized, 'enc=' + sock.encrypted, 'hit=' + hit].join('|');
        "#,
        port = port
    ));
    assert_eq!(out, "auth=true|enc=true|hit=true");
}

#[test]
#[serial]
fn tls_connect_succeeds_with_ca_pem() {
    let (port, ca) = start_tls_echo_listener();
    let ca_js = ca
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\'', "\\'");
    let out = eval(&format!(
        r#"
        const tls = require('tls');
        let hit = false;
        const sock = tls.connect({{
          host: '127.0.0.1', port: {port},
          servername: 'localhost',
          ca: '{ca}'
        }}, function() {{ hit = true; }});
        ['auth=' + sock.authorized, 'hit=' + hit].join('|');
        "#,
        port = port,
        ca = ca_js
    ));
    assert_eq!(out, "auth=true|hit=true");
}

#[test]
#[serial]
fn tls_connect_rejects_untrusted_self_signed() {
    let (port, _ca) = start_tls_echo_listener();
    let out = eval(&format!(
        r#"
        const tls = require('tls');
        const sock = tls.connect({{
          host: '127.0.0.1', port: {port},
          servername: 'localhost',
          rejectUnauthorized: true
        }});
        sock.authorized === false && sock.authorizationError
          ? 'ERR' : ('BAD:' + sock.authorized + ':' + sock.authorizationError);
        "#,
        port = port
    ));
    assert_eq!(out, "ERR");
}

#[test]
#[serial]
fn tls_default_min_version_and_create_server_stub() {
    let out = eval(
        r#"
        const tls = require('tls');
        const s = tls.createServer();
        [tls.DEFAULT_MIN_VERSION, typeof tls.connect, typeof s].join('|');
        "#,
    );
    assert_eq!(out, "TLSv1.2|function|object");
}
