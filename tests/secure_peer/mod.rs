//! Shared helpers for the TLS / https / http2 integration tests: static certificate fixtures,
//! rustls peers and a harness that runs scripts through the real `amber` CLI.
#![allow(dead_code)]

use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub fn amber_bin() -> &'static str {
    env!("CARGO_BIN_EXE_amber")
}

pub fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/conformance/fixtures/tls")
}

pub fn fixture(name: &str) -> PathBuf {
    fixture_dir().join(name)
}

pub fn read_fixture(name: &str) -> Vec<u8> {
    std::fs::read(fixture(name)).unwrap_or_else(|e| panic!("fixture {name}: {e}"))
}

pub fn load_certs(name: &str) -> Vec<CertificateDer<'static>> {
    let bytes = read_fixture(name);
    rustls_pemfile::certs(&mut bytes.as_slice())
        .collect::<Result<Vec<_>, _>>()
        .expect("certs")
}

pub fn load_key(name: &str) -> PrivateKeyDer<'static> {
    let bytes = read_fixture(name);
    rustls_pemfile::private_key(&mut bytes.as_slice())
        .expect("key parse")
        .expect("key present")
}

pub fn root_store(ca: &str) -> rustls::RootCertStore {
    let mut roots = rustls::RootCertStore::empty();
    for cert in load_certs(ca) {
        roots.add(cert).expect("add root");
    }
    roots
}

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

pub fn server_config(
    cert: &str,
    key: &str,
    alpn: &[&str],
    client_ca: Option<&str>,
    versions: Option<&[&'static rustls::SupportedProtocolVersion]>,
) -> Arc<rustls::ServerConfig> {
    let builder = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(versions.unwrap_or(rustls::ALL_VERSIONS))
        .expect("versions");
    let builder = match client_ca {
        Some(ca) => {
            let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
                Arc::new(root_store(ca)),
                provider(),
            )
            .build()
            .expect("client verifier");
            builder.with_client_cert_verifier(verifier)
        }
        None => builder.with_no_client_auth(),
    };
    let mut config = builder
        .with_single_cert(load_certs(cert), load_key(key))
        .expect("server cert");
    config.alpn_protocols = alpn.iter().map(|p| p.as_bytes().to_vec()).collect();
    Arc::new(config)
}

pub fn client_config(
    ca: &str,
    alpn: &[&str],
    client_auth: Option<(&str, &str)>,
    versions: Option<&[&'static rustls::SupportedProtocolVersion]>,
) -> Arc<rustls::ClientConfig> {
    let builder = rustls::ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(versions.unwrap_or(rustls::ALL_VERSIONS))
        .expect("versions")
        .with_root_certificates(root_store(ca));
    let mut config = match client_auth {
        Some((cert, key)) => builder
            .with_client_auth_cert(load_certs(cert), load_key(key))
            .expect("client auth"),
        None => builder.with_no_client_auth(),
    };
    config.alpn_protocols = alpn.iter().map(|p| p.as_bytes().to_vec()).collect();
    Arc::new(config)
}

/// Replaces `__FIXTURES__` with the fixture directory so scripts can `readFileSync` certs.
pub fn script(src: &str) -> String {
    src.replace("__FIXTURES__", &fixture_dir().to_string_lossy())
}

pub struct Completed {
    pub status_ok: bool,
    pub stdout: String,
    pub stderr: String,
}

impl Completed {
    pub fn lines_with(&self, prefix: &str) -> Vec<String> {
        self.stdout
            .lines()
            .filter_map(|l| l.strip_prefix(prefix))
            .map(|l| l.trim().to_string())
            .collect()
    }
    pub fn line(&self, prefix: &str) -> String {
        self.lines_with(prefix)
            .into_iter()
            .next()
            .unwrap_or_else(|| {
                panic!(
                    "no `{prefix}` line\nstdout:\n{}\nstderr:\n{}",
                    self.stdout, self.stderr
                )
            })
    }
}

fn write_script(src: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("case.js");
    std::fs::write(&path, script(src)).expect("write script");
    (dir, path)
}

/// Runs a script to completion (killing it after `timeout`).
pub fn run_amber(src: &str, timeout: Duration) -> Completed {
    let (_dir, path) = write_script(src);
    let mut child = Command::new(amber_bin())
        .arg("run")
        .arg(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn amber");
    let mut stdout = child.stdout.take().expect("stdout");
    let mut stderr = child.stderr.take().expect("stderr");
    let out_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let err_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + timeout;
    let mut status_ok = false;
    loop {
        match child.try_wait().expect("try_wait") {
            Some(status) => {
                status_ok = status.success();
                break;
            }
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    Completed {
        status_ok,
        stdout: String::from_utf8_lossy(&out_thread.join().unwrap_or_default()).to_string(),
        stderr: String::from_utf8_lossy(&err_thread.join().unwrap_or_default()).to_string(),
    }
}

/// A long-running Amber script (a server) whose stdout lines can be awaited.
pub struct AmberProcess {
    child: Child,
    lines: Receiver<String>,
    seen: Vec<String>,
    _dir: tempfile::TempDir,
}

impl AmberProcess {
    pub fn spawn(src: &str) -> Self {
        let (dir, path) = write_script(src);
        let mut child = Command::new(amber_bin())
            .arg("run")
            .arg(&path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn amber");
        let stdout = child.stdout.take().expect("stdout");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            lines: rx,
            seen: Vec::new(),
            _dir: dir,
        }
    }

    /// Waits for a stdout line starting with `prefix` and returns the remainder.
    pub fn wait_for(&mut self, prefix: &str, timeout: Duration) -> String {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left.max(Duration::from_millis(1))) {
                Ok(line) => {
                    self.seen.push(line.clone());
                    if let Some(rest) = line.strip_prefix(prefix) {
                        return rest.trim().to_string();
                    }
                }
                Err(_) => panic!(
                    "timed out waiting for `{prefix}`; output so far: {:?}",
                    self.seen
                ),
            }
        }
    }

    pub fn port(&mut self) -> u16 {
        self.wait_for("PORT ", Duration::from_secs(20))
            .parse()
            .expect("port number")
    }
}

impl Drop for AmberProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub type RustTlsStream = rustls::StreamOwned<rustls::ServerConnection, std::net::TcpStream>;

/// Blocking rustls server: one thread per connection, `handler` runs after accept.
pub fn spawn_tls_server<F>(config: Arc<rustls::ServerConfig>, handler: F) -> u16
where
    F: Fn(&mut RustTlsStream) + Send + Sync + 'static,
{
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let handler = Arc::new(handler);
    std::thread::spawn(move || {
        while let Ok((tcp, _)) = listener.accept() {
            let config = config.clone();
            let handler = handler.clone();
            std::thread::spawn(move || {
                let _ = tcp.set_read_timeout(Some(Duration::from_secs(20)));
                let Ok(conn) = rustls::ServerConnection::new(config) else {
                    return;
                };
                let mut stream = rustls::StreamOwned::new(conn, tcp);
                handler(&mut stream);
            });
        }
    });
    port
}

pub fn free_port() -> u16 {
    let l = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    l.local_addr().expect("addr").port()
}

/// Minimal HTTP/1.1 request reader for the rustls test servers: returns (head, body).
pub fn read_http_request<R: std::io::Read>(stream: &mut R) -> Option<(String, Vec<u8>)> {
    let mut data = Vec::new();
    let mut byte = [0u8; 1];
    while !data.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).ok()? == 0 {
            return None;
        }
        data.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&data).to_string();
    let len = head
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())?
        })
        .unwrap_or(0);
    let chunked = head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked");
    let mut body = Vec::new();
    if chunked {
        loop {
            let mut size_line = Vec::new();
            while !size_line.ends_with(b"\r\n") {
                stream.read_exact(&mut byte).ok()?;
                size_line.push(byte[0]);
            }
            let size =
                usize::from_str_radix(String::from_utf8_lossy(&size_line).trim(), 16).ok()?;
            let mut chunk = vec![0u8; size + 2];
            stream.read_exact(&mut chunk).ok()?;
            if size == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..size]);
        }
    } else {
        body = vec![0u8; len];
        stream.read_exact(&mut body).ok()?;
    }
    Some((head, body))
}

/// Performs a TLS HTTP/1.1 request against `port` with `Connection: close`; returns the raw response.
pub fn https_raw(
    port: u16,
    config: Arc<rustls::ClientConfig>,
    request: &[u8],
) -> std::io::Result<Vec<u8>> {
    use std::io::{Read, Write};
    let tcp = std::net::TcpStream::connect(("127.0.0.1", port))?;
    tcp.set_read_timeout(Some(Duration::from_secs(20)))?;
    let conn = rustls::ClientConnection::new(config, "localhost".try_into().unwrap())
        .map_err(std::io::Error::other)?;
    let mut stream = rustls::StreamOwned::new(conn, tcp);
    stream.write_all(request)?;
    stream.flush()?;
    let mut out = Vec::new();
    match stream.read_to_end(&mut out) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof && !out.is_empty() => {}
        Err(e) => return Err(e),
    }
    Ok(out)
}
