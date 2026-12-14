//! Pins docs/HTTP2_CONTRACT.md — `node:http2` interoperability with the independent `h2` crate:
//! Amber server <-> Rust client and Rust server <-> Amber client, over TLS (ALPN h2) and h2c.

mod secure_peer;

use bytes::Bytes;
use secure_peer::*;
use std::time::Duration;
use tokio::net::TcpStream;

const W: Duration = Duration::from_secs(40);

const AMBER_SERVER: &str = r#"
const http2 = require('http2');
const fs = require('fs');
const read = (n) => fs.readFileSync('__FIXTURES__/' + n);
const server = __CREATE__;
server.on('stream', (stream, headers) => {
  const path = headers[':path'];
  if (path === '/status') {
    stream.respond({ ':status': 418, 'set-cookie': ['a=1', 'b=2'] });
    return stream.end();
  }
  if (path === '/reset') return stream.close(http2.constants.NGHTTP2_REFUSED_STREAM);
  const chunks = [];
  stream.on('data', (c) => chunks.push(c));
  stream.on('end', () => {
    const body = Buffer.concat(chunks).toString('utf8');
    stream.respond({ ':status': 200, 'content-type': 'application/json', 'x-amber': 'yes' }, { waitForTrailers: true });
    stream.on('wantTrailers', () => stream.sendTrailers({ 'x-trailer': 'done' }));
    stream.end(JSON.stringify({ method: headers[':method'], path, scheme: headers[':scheme'], authority: headers[':authority'], bodyLen: body.length, body: body.slice(0, 32), custom: headers['x-custom'] || null }));
  });
});
server.on('session', (s) => console.log('SESSION ' + JSON.stringify({ alpn: s.alpnProtocol || null, encrypted: !!s.encrypted })));
server.listen(0, '127.0.0.1', () => console.log('PORT ' + server.address().port));
"#;

fn tls_server_script() -> String {
    AMBER_SERVER.replace(
        "__CREATE__",
        "http2.createSecureServer({ key: read('server.key'), cert: read('server.pem') })",
    )
}

fn h2c_server_script() -> String {
    AMBER_SERVER.replace("__CREATE__", "http2.createServer()")
}

struct Reply {
    status: u16,
    headers: http::HeaderMap,
    trailers: Option<http::HeaderMap>,
    body: Vec<u8>,
}

async fn do_request<S>(
    io: S,
    req: http::Request<()>,
    body: Option<Vec<u8>>,
) -> Result<Reply, h2::Error>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (send, conn) = h2::client::handshake(io).await?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let mut send = send.ready().await?;
    let end = body.is_none();
    let (resp, mut stream) = send.send_request(req, end)?;
    if let Some(b) = body {
        stream.send_data(Bytes::from(b), true)?;
    }
    let resp = resp.await?;
    let (parts, mut recv) = resp.into_parts();
    let mut out = Vec::new();
    while let Some(chunk) = recv.data().await {
        let chunk = chunk?;
        let _ = recv.flow_control().release_capacity(chunk.len());
        out.extend_from_slice(&chunk);
    }
    let trailers = recv.trailers().await?;
    Ok(Reply {
        status: parts.status.as_u16(),
        headers: parts.headers,
        trailers,
        body: out,
    })
}

async fn tls_io(
    port: u16,
    alpn: &[&str],
) -> (tokio_rustls::client::TlsStream<TcpStream>, Option<Vec<u8>>) {
    let connector = tokio_rustls::TlsConnector::from(client_config("ca.pem", alpn, None, None));
    let tcp = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let tls = connector
        .connect("localhost".try_into().unwrap(), tcp)
        .await
        .unwrap();
    let negotiated = tls.get_ref().1.alpn_protocol().map(|p| p.to_vec());
    (tls, negotiated)
}

fn request(method: &str, uri: &str, extra: &[(&str, &str)]) -> http::Request<()> {
    let mut b = http::Request::builder().method(method).uri(uri);
    for (k, v) in extra {
        b = b.header(*k, *v);
    }
    b.body(()).unwrap()
}

#[tokio::test]
async fn rust_client_reaches_amber_secure_server_via_alpn_h2() {
    let script = tls_server_script();
    let mut p = tokio::task::spawn_blocking(move || AmberProcess::spawn(&script))
        .await
        .unwrap();
    let port = p.port();
    let (io, alpn) = tls_io(port, &["h2"]).await;
    assert_eq!(alpn.as_deref(), Some(&b"h2"[..]));
    let reply = do_request(
        io,
        request(
            "POST",
            &format!("https://localhost:{port}/echo"),
            &[("x-custom", "abc")],
        ),
        Some(b"hello http2".to_vec()),
    )
    .await
    .expect("reply");
    assert_eq!(reply.status, 200);
    assert_eq!(reply.headers["x-amber"], "yes");
    let v: serde_json::Value = serde_json::from_slice(&reply.body).unwrap();
    assert_eq!(v["method"], "POST");
    assert_eq!(v["path"], "/echo");
    assert_eq!(v["scheme"], "https");
    assert_eq!(v["body"], "hello http2");
    assert_eq!(v["custom"], "abc");
    assert_eq!(reply.trailers.expect("trailers")["x-trailer"], "done");
    let session: serde_json::Value = serde_json::from_str(&p.wait_for("SESSION ", W)).unwrap();
    assert_eq!(session["alpn"], "h2");
    assert_eq!(session["encrypted"], true);
}

#[tokio::test]
async fn amber_secure_server_streams_large_bodies_with_flow_control() {
    let script = tls_server_script();
    let mut p = tokio::task::spawn_blocking(move || AmberProcess::spawn(&script))
        .await
        .unwrap();
    let port = p.port();
    let (io, _) = tls_io(port, &["h2"]).await;
    let payload = "abcdefghij".repeat(40_000);
    let reply = do_request(
        io,
        request("POST", &format!("https://localhost:{port}/big"), &[]),
        Some(payload.clone().into_bytes()),
    )
    .await
    .expect("reply");
    let v: serde_json::Value = serde_json::from_slice(&reply.body).unwrap();
    assert_eq!(v["bodyLen"], 400_000);
}

#[tokio::test]
async fn amber_server_status_multi_value_headers_and_stream_reset() {
    let script = tls_server_script();
    let mut p = tokio::task::spawn_blocking(move || AmberProcess::spawn(&script))
        .await
        .unwrap();
    let port = p.port();

    let (io, _) = tls_io(port, &["h2"]).await;
    let reply = do_request(
        io,
        request("GET", &format!("https://localhost:{port}/status"), &[]),
        None,
    )
    .await
    .expect("reply");
    assert_eq!(reply.status, 418);
    let cookies: Vec<_> = reply
        .headers
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .collect();
    assert_eq!(cookies, vec!["a=1", "b=2"]);

    let (io, _) = tls_io(port, &["h2"]).await;
    let err = do_request(
        io,
        request("GET", &format!("https://localhost:{port}/reset"), &[]),
        None,
    )
    .await
    .err()
    .expect("reset stream must surface as an error");
    assert_eq!(err.reason(), Some(h2::Reason::REFUSED_STREAM), "{err:?}");
}

#[tokio::test]
async fn rust_client_reaches_amber_h2c_server_with_prior_knowledge() {
    let script = h2c_server_script();
    let mut p = tokio::task::spawn_blocking(move || AmberProcess::spawn(&script))
        .await
        .unwrap();
    let port = p.port();
    let tcp = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let reply = do_request(
        tcp,
        request("GET", &format!("http://127.0.0.1:{port}/plain"), &[]),
        None,
    )
    .await
    .expect("reply");
    assert_eq!(reply.status, 200);
    let v: serde_json::Value = serde_json::from_slice(&reply.body).unwrap();
    assert_eq!(v["scheme"], "http");
    let session: serde_json::Value = serde_json::from_str(&p.wait_for("SESSION ", W)).unwrap();
    assert_eq!(session["encrypted"], false);
}

#[tokio::test]
async fn amber_secure_server_multiplexes_concurrent_streams() {
    let script = tls_server_script();
    let mut p = tokio::task::spawn_blocking(move || AmberProcess::spawn(&script))
        .await
        .unwrap();
    let port = p.port();
    let (io, _) = tls_io(port, &["h2"]).await;
    let (send, conn) = h2::client::handshake(io).await.unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let mut handles = Vec::new();
    for i in 0..8 {
        let mut send = send.clone().ready().await.unwrap();
        let (resp, _) = send
            .send_request(
                request("GET", &format!("https://localhost:{port}/n{i}"), &[]),
                true,
            )
            .unwrap();
        handles.push(tokio::spawn(async move {
            let resp = resp.await.unwrap();
            let mut body = resp.into_body();
            let mut out = Vec::new();
            while let Some(chunk) = body.data().await {
                out.extend_from_slice(&chunk.unwrap());
            }
            serde_json::from_slice::<serde_json::Value>(&out).unwrap()["path"]
                .as_str()
                .unwrap()
                .to_string()
        }));
    }
    for (i, h) in handles.into_iter().enumerate() {
        assert_eq!(h.await.unwrap(), format!("/n{i}"));
    }
}

async fn rust_h2_server(port_tx: std::sync::mpsc::Sender<u16>, tls: bool) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    port_tx.send(listener.local_addr().unwrap().port()).unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(server_config(
        "server.pem",
        "server.key",
        &["h2"],
        None,
        None,
    ));
    loop {
        let Ok((tcp, _)) = listener.accept().await else {
            return;
        };
        let acceptor = acceptor.clone();
        tokio::spawn(async move {
            if tls {
                let Ok(io) = acceptor.accept(tcp).await else {
                    return;
                };
                serve_h2(io).await;
            } else {
                serve_h2(tcp).await;
            }
        });
    }
}

async fn serve_h2<S>(io: S)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let Ok(mut conn) = h2::server::handshake(io).await else {
        return;
    };
    while let Some(Ok((req, mut respond))) = conn.accept().await {
        tokio::spawn(async move {
            let (parts, mut body) = req.into_parts();
            let mut data = Vec::new();
            while let Some(chunk) = body.data().await {
                let Ok(chunk) = chunk else { return };
                let _ = body.flow_control().release_capacity(chunk.len());
                data.extend_from_slice(&chunk);
            }
            let payload = serde_json::json!({
                "method": parts.method.as_str(),
                "path": parts.uri.path(),
                "authority": parts.uri.authority().map(|a| a.to_string()),
                "bodyLen": data.len(),
                "custom": parts.headers.get("x-custom").and_then(|v| v.to_str().ok()),
            })
            .to_string();
            let resp = http::Response::builder()
                .status(201)
                .header("x-rust", "yes")
                .body(())
                .unwrap();
            let mut send = respond.send_response(resp, false).unwrap();
            let _ = send.send_data(Bytes::from(payload), false);
            let mut trailers = http::HeaderMap::new();
            trailers.insert("x-rust-trailer", "t".parse().unwrap());
            let _ = send.send_trailers(trailers);
        });
    }
}

const AMBER_CLIENT: &str = r#"
const http2 = require('http2');
const fs = require('fs');
const client = http2.connect('__URL__', __OPTS__);
client.on('error', (e) => console.log('ERROR ' + e.code));
client.on('connect', () => {
  const req = client.request({ ':method': 'POST', ':path': '/from-amber', 'x-custom': 'abc' });
  let headers; let trailers; let data = '';
  req.on('response', (h) => (headers = h));
  req.on('trailers', (t) => (trailers = t));
  req.setEncoding('utf8');
  req.on('data', (c) => (data += c));
  req.on('end', () => {
    console.log('RESULT ' + JSON.stringify({ status: headers[':status'], rust: headers['x-rust'], trailer: trailers && trailers['x-rust-trailer'], data: JSON.parse(data), alpn: client.alpnProtocol, encrypted: client.encrypted }));
    client.close();
  });
  req.end('x'.repeat(100000));
});
"#;

fn spawn_rust_server(tls: bool) -> u16 {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(rust_h2_server(tx, tls));
    });
    rx.recv_timeout(Duration::from_secs(5)).unwrap()
}

#[test]
fn amber_client_reaches_rust_tls_h2_server() {
    let port = spawn_rust_server(true);
    let script = AMBER_CLIENT
        .replace("__URL__", &format!("https://localhost:{port}"))
        .replace("__OPTS__", "{ ca: fs.readFileSync('__FIXTURES__/ca.pem') }");
    let out = run_amber(&script, W);
    let r: serde_json::Value =
        serde_json::from_str(&out.line("RESULT ")).unwrap_or_else(|_| panic!("{}", out.stdout));
    assert_eq!(r["status"], 201);
    assert_eq!(r["rust"], "yes");
    assert_eq!(r["trailer"], "t");
    assert_eq!(r["alpn"], "h2");
    assert_eq!(r["encrypted"], true);
    assert_eq!(r["data"]["bodyLen"], 100_000);
    assert_eq!(r["data"]["custom"], "abc");
    assert_eq!(r["data"]["method"], "POST");
    assert_eq!(r["data"]["path"], "/from-amber");
}

#[test]
fn amber_client_reaches_rust_h2c_server() {
    let port = spawn_rust_server(false);
    let script = AMBER_CLIENT
        .replace("__URL__", &format!("http://127.0.0.1:{port}"))
        .replace("__OPTS__", "{}");
    let out = run_amber(&script, W);
    let r: serde_json::Value =
        serde_json::from_str(&out.line("RESULT ")).unwrap_or_else(|_| panic!("{}", out.stdout));
    assert_eq!(r["status"], 201);
    assert_eq!(r["encrypted"], false);
    assert_eq!(r["data"]["bodyLen"], 100_000);
}

#[test]
fn amber_client_rejects_untrusted_rust_h2_server() {
    let port = spawn_rust_server(true);
    let script = AMBER_CLIENT
        .replace("__URL__", &format!("https://localhost:{port}"))
        .replace("__OPTS__", "{}");
    let out = run_amber(&script, W);
    assert_eq!(
        out.line("ERROR "),
        "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
        "{}",
        out.stdout
    );
}
