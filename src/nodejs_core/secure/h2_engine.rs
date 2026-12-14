//! HTTP/2 sessions and streams on the `h2` crate (framing, HPACK, flow control).
//!
//! Servers and clients run over rustls (ALPN `h2`) or plaintext prior-knowledge (h2c). Every
//! observable step is reported to JS through [`Event`]s; JS drives streams through the
//! `h2_*` command functions below.

use super::tls_engine::{self, ListenOptions, TlsErr, TlsOptions};
use super::{next_id, push, runtime, Event};
use bytes::Bytes;
use h2::{Reason, RecvStream, SendStream};
use http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode, Uri};
use once_cell::sync::Lazy;
use serde::Deserialize;
use std::collections::HashMap;
use std::future::poll_fn;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};

use super::tls_engine::wait_true;

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct H2Settings {
    pub initial_window_size: Option<u32>,
    pub max_concurrent_streams: Option<u32>,
    pub max_frame_size: Option<u32>,
    pub max_header_list_size: Option<u32>,
}

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct H2ListenOptions {
    pub listen: ListenOptions,
    pub secure: bool,
    pub settings: H2Settings,
}

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct H2ConnectOptions {
    pub tls: TlsOptions,
    pub secure: bool,
    pub settings: H2Settings,
}

enum Cmd {
    Respond {
        headers: Vec<(String, String)>,
        end: bool,
    },
    Data {
        bytes: Vec<u8>,
        end: bool,
    },
    Trailers(Vec<(String, String)>),
    Rst(u32),
}

#[derive(Clone)]
enum SessState {
    Pending,
    Ready(h2::client::SendRequest<Bytes>),
    Closed,
}

struct SessionCtl {
    kill: watch::Sender<bool>,
    graceful: watch::Sender<bool>,
    state: Option<watch::Sender<SessState>>,
    ping: Arc<tokio::sync::Mutex<Option<h2::PingPong>>>,
}

static SESSIONS: Lazy<Mutex<HashMap<u64, Arc<SessionCtl>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static STREAMS: Lazy<Mutex<HashMap<u64, mpsc::UnboundedSender<Cmd>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

fn session(id: u64) -> Option<Arc<SessionCtl>> {
    SESSIONS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&id)
        .cloned()
}

fn err(code: &str, message: impl Into<String>) -> TlsErr {
    TlsErr::new(code, message)
}

fn h2_err_json(e: &h2::Error) -> String {
    let reason = e.reason().map(u32::from);
    let msg = match e.reason() {
        Some(r) => format!("{r:?}"),
        None => e.to_string(),
    };
    serde_json::json!({
        "code": "ERR_HTTP2_ERROR",
        "message": format!("{e} ({msg})"),
        "reason": reason,
        "goaway": e.is_go_away(),
        "remote": e.is_remote(),
    })
    .to_string()
}

fn headers_json(pairs: &[(String, String)], end: bool, trailers: bool) -> String {
    serde_json::json!({ "h": pairs, "end": end, "trailers": trailers }).to_string()
}

fn map_to_pairs(map: &HeaderMap) -> Vec<(String, String)> {
    map.iter()
        .map(|(k, v)| {
            (
                k.as_str().to_string(),
                String::from_utf8_lossy(v.as_bytes()).to_string(),
            )
        })
        .collect()
}

fn parse_pairs(json: &str) -> Result<Vec<(String, String)>, TlsErr> {
    serde_json::from_str::<Vec<(String, String)>>(json)
        .map_err(|e| err("ERR_INVALID_ARG_VALUE", format!("invalid headers: {e}")))
}

fn to_header_map(pairs: &[(String, String)]) -> Result<HeaderMap, TlsErr> {
    let mut map = HeaderMap::new();
    for (k, v) in pairs {
        if k.starts_with(':') {
            continue;
        }
        let name = HeaderName::from_bytes(k.as_bytes()).map_err(|_| {
            err(
                "ERR_INVALID_HTTP_TOKEN",
                format!("invalid header name: {k}"),
            )
        })?;
        let value = HeaderValue::from_str(v)
            .map_err(|_| err("ERR_INVALID_CHAR", format!("invalid header value for {k}")))?;
        map.append(name, value);
    }
    Ok(map)
}

fn pseudo<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

fn build_request(pairs: &[(String, String)]) -> Result<Request<()>, TlsErr> {
    let method = pseudo(pairs, ":method").unwrap_or("GET");
    let scheme = pseudo(pairs, ":scheme").unwrap_or("https");
    let path = pseudo(pairs, ":path").unwrap_or("/");
    let authority = pseudo(pairs, ":authority").unwrap_or("localhost");
    let method = Method::from_bytes(method.as_bytes())
        .map_err(|_| err("ERR_INVALID_ARG_VALUE", format!("invalid :method {method}")))?;
    let uri = Uri::builder()
        .scheme(scheme)
        .authority(authority)
        .path_and_query(path)
        .build()
        .map_err(|e| err("ERR_INVALID_URL", format!("invalid request target: {e}")))?;
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .body(())
        .map_err(|e| err("ERR_INVALID_ARG_VALUE", e.to_string()))?;
    *req.headers_mut() = to_header_map(pairs)?;
    Ok(req)
}

fn build_response(pairs: &[(String, String)]) -> Result<Response<()>, TlsErr> {
    let status = pseudo(pairs, ":status").unwrap_or("200");
    let status = StatusCode::from_bytes(status.as_bytes()).map_err(|_| {
        err(
            "ERR_HTTP2_STATUS_INVALID",
            format!("invalid status code {status}"),
        )
    })?;
    let mut resp = Response::builder()
        .status(status)
        .body(())
        .map_err(|e| err("ERR_INVALID_ARG_VALUE", e.to_string()))?;
    *resp.headers_mut() = to_header_map(pairs)?;
    Ok(resp)
}

fn request_pairs<B>(req: &Request<B>) -> Vec<(String, String)> {
    let mut out = vec![(":method".to_string(), req.method().as_str().to_string())];
    let uri = req.uri();
    let path = uri
        .path_and_query()
        .map(|p| p.as_str().to_string())
        .unwrap_or_else(|| "/".to_string());
    out.push((":path".to_string(), path));
    if let Some(s) = uri.scheme_str() {
        out.push((":scheme".to_string(), s.to_string()));
    }
    let authority = uri.authority().map(|a| a.to_string()).or_else(|| {
        req.headers()
            .get("host")
            .and_then(|h| h.to_str().ok())
            .map(|s| s.to_string())
    });
    if let Some(a) = authority {
        out.push((":authority".to_string(), a));
    }
    out.extend(map_to_pairs(req.headers()));
    out
}

fn reason_code(e: &h2::Error) -> Option<u32> {
    e.reason().map(u32::from)
}

// ---------------------------------------------------------------------------
// Stream IO
// ---------------------------------------------------------------------------

async fn send_all(send: &mut SendStream<Bytes>, data: Vec<u8>, end: bool) -> Result<(), h2::Error> {
    let mut data = Bytes::from(data);
    if data.is_empty() {
        return send.send_data(Bytes::new(), end);
    }
    while !data.is_empty() {
        send.reserve_capacity(data.len());
        let cap = match poll_fn(|cx| send.poll_capacity(cx)).await {
            Some(Ok(c)) => c,
            Some(Err(e)) => return Err(e),
            None => return Err(Reason::CANCEL.into()),
        };
        if cap == 0 {
            continue;
        }
        let chunk = data.split_to(cap.min(data.len()));
        let last = data.is_empty() && end;
        send.send_data(chunk, last)?;
    }
    Ok(())
}

/// Drives the write half of one stream until it is finished, reset, or abandoned.
async fn send_loop(
    id: u64,
    mut send: SendStream<Bytes>,
    rx: &mut mpsc::UnboundedReceiver<Cmd>,
    mut end_sent: bool,
    mut recv_done: watch::Receiver<bool>,
    close_code: Arc<AtomicU32>,
) {
    loop {
        tokio::select! {
            cmd = rx.recv() => match cmd {
                None => break,
                Some(Cmd::Data { bytes, end }) => {
                    if end_sent {
                        continue;
                    }
                    match send_all(&mut send, bytes, end).await {
                        Ok(()) => {
                            if end { end_sent = true; }
                            push(Event::new("h2drain", id));
                        }
                        Err(e) => {
                            push(Event::new("h2streamerror", id).s(h2_err_json(&e)));
                            break;
                        }
                    }
                }
                Some(Cmd::Trailers(pairs)) => {
                    let map = match to_header_map(&pairs) {
                        Ok(m) => m,
                        Err(e) => {
                            push(Event::new("h2streamerror", id).s(tls_engine::error_json_pub(&e)));
                            break;
                        }
                    };
                    match send.send_trailers(map) {
                        Ok(()) => end_sent = true,
                        Err(e) => {
                            push(Event::new("h2streamerror", id).s(h2_err_json(&e)));
                            break;
                        }
                    }
                }
                Some(Cmd::Rst(code)) => {
                    close_code.store(code, Ordering::Relaxed);
                    send.send_reset(Reason::from(code));
                    break;
                }
                Some(Cmd::Respond { .. }) => {}
            },
            reset = poll_fn(|cx| send.poll_reset(cx)) => {
                if let Ok(reason) = reset {
                    let code = u32::from(reason);
                    close_code.store(code, Ordering::Relaxed);
                    push(Event::new("h2rst", id).n(code as i64));
                }
                break;
            }
            _ = wait_true(&mut recv_done), if end_sent => break,
        }
    }
}

async fn recv_loop(
    id: u64,
    mut recv: RecvStream,
    recv_done: watch::Sender<bool>,
    close_code: Arc<AtomicU32>,
) {
    let outcome: Result<(), h2::Error> = async {
        while let Some(chunk) = recv.data().await {
            let chunk = chunk?;
            let n = chunk.len();
            push(Event::new("h2data", id).b(chunk.to_vec()));
            let _ = recv.flow_control().release_capacity(n);
        }
        if let Some(trailers) = recv.trailers().await? {
            push(Event::new("h2headers", id).s(headers_json(&map_to_pairs(&trailers), true, true)));
        }
        Ok(())
    }
    .await;
    match outcome {
        Ok(()) => push(Event::new("h2end", id)),
        Err(e) => {
            if e.is_reset() {
                let code = reason_code(&e).unwrap_or(0);
                close_code.store(code, Ordering::Relaxed);
                push(Event::new("h2rst", id).n(code as i64));
            } else {
                push(Event::new("h2streamerror", id).s(h2_err_json(&e)));
            }
        }
    }
    let _ = recv_done.send(true);
}

fn finish_stream(id: u64, close_code: &AtomicU32) {
    STREAMS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&id);
    push(Event::new("h2streamclose", id).n(close_code.load(Ordering::Relaxed) as i64));
}

fn register_stream() -> (u64, mpsc::UnboundedReceiver<Cmd>) {
    let id = next_id();
    let (tx, rx) = mpsc::unbounded_channel();
    STREAMS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(id, tx);
    (id, rx)
}

fn spawn_server_stream(
    session_id: u64,
    req: Request<RecvStream>,
    mut respond: h2::server::SendResponse<Bytes>,
) {
    let (stream_id, mut rx) = register_stream();
    let h2_id = u32::from(respond.stream_id());
    let pairs = request_pairs(&req);
    let recv = req.into_body();
    let end = recv.is_end_stream();
    push(
        Event::new("h2stream", session_id)
            .id2(stream_id)
            .n(h2_id as i64)
            .s(headers_json(&pairs, end, false)),
    );
    tokio::spawn(async move {
        let close_code = Arc::new(AtomicU32::new(0));
        let (done_tx, done_rx) = watch::channel(false);
        let recv_task = tokio::spawn(recv_loop(stream_id, recv, done_tx, close_code.clone()));
        let send = loop {
            tokio::select! {
                cmd = rx.recv() => match cmd {
                    None => break None,
                    Some(Cmd::Respond { headers, end }) => {
                        let resp = match build_response(&headers) {
                            Ok(r) => r,
                            Err(e) => {
                                push(Event::new("h2streamerror", stream_id).s(tls_engine::error_json_pub(&e)));
                                respond.send_reset(Reason::INTERNAL_ERROR);
                                break None;
                            }
                        };
                        match respond.send_response(resp, end) {
                            Ok(s) => break Some((s, end)),
                            Err(e) => {
                                push(Event::new("h2streamerror", stream_id).s(h2_err_json(&e)));
                                break None;
                            }
                        }
                    }
                    Some(Cmd::Rst(code)) => {
                        close_code.store(code, Ordering::Relaxed);
                        respond.send_reset(Reason::from(code));
                        break None;
                    }
                    Some(_) => {}
                },
                reset = poll_fn(|cx| respond.poll_reset(cx)) => {
                    if let Ok(reason) = reset {
                        let code = u32::from(reason);
                        close_code.store(code, Ordering::Relaxed);
                        push(Event::new("h2rst", stream_id).n(code as i64));
                    }
                    break None;
                }
            }
        };
        if let Some((send, end_sent)) = send {
            send_loop(
                stream_id,
                send,
                &mut rx,
                end_sent,
                done_rx,
                close_code.clone(),
            )
            .await;
        }
        let _ = recv_task.await;
        finish_stream(stream_id, &close_code);
    });
}

// ---------------------------------------------------------------------------
// Sessions
// ---------------------------------------------------------------------------

fn apply_server_settings(b: &mut h2::server::Builder, s: &H2Settings) {
    if let Some(v) = s.initial_window_size {
        b.initial_window_size(v);
    }
    if let Some(v) = s.max_concurrent_streams {
        b.max_concurrent_streams(v);
    }
    if let Some(v) = s.max_frame_size {
        b.max_frame_size(v);
    }
    if let Some(v) = s.max_header_list_size {
        b.max_header_list_size(v);
    }
}

fn apply_client_settings(b: &mut h2::client::Builder, s: &H2Settings) {
    if let Some(v) = s.initial_window_size {
        b.initial_window_size(v);
    }
    if let Some(v) = s.max_concurrent_streams {
        b.max_concurrent_streams(v);
    }
    if let Some(v) = s.max_frame_size {
        b.max_frame_size(v);
    }
    if let Some(v) = s.max_header_list_size {
        b.max_header_list_size(v);
    }
    b.enable_push(false);
}

fn register_session(state: Option<watch::Sender<SessState>>) -> (u64, Arc<SessionCtl>) {
    let id = next_id();
    let ctl = Arc::new(SessionCtl {
        kill: watch::channel(false).0,
        graceful: watch::channel(false).0,
        state,
        ping: Arc::new(tokio::sync::Mutex::new(None)),
    });
    SESSIONS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(id, ctl.clone());
    (id, ctl)
}

fn end_session(id: u64) {
    SESSIONS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&id);
    push(Event::new("h2sessionclose", id));
}

async fn serve_connection<S>(
    server_id: u64,
    io: S,
    settings: H2Settings,
    info_json: String,
    peer_der: Option<Vec<u8>>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut builder = h2::server::Builder::new();
    apply_server_settings(&mut builder, &settings);
    let mut conn = match builder.handshake::<_, Bytes>(io).await {
        Ok(c) => c,
        Err(e) => {
            push(Event::new("tlserror", server_id).s(h2_err_json(&e)));
            return;
        }
    };
    let (session_id, ctl) = register_session(None);
    *ctl.ping.lock().await = conn.ping_pong();
    let mut ev = Event::new("h2session", server_id)
        .id2(session_id)
        .s(info_json);
    if let Some(der) = peer_der {
        ev = ev.b(der);
    }
    push(ev);

    let mut kill = ctl.kill.subscribe();
    let mut graceful = ctl.graceful.subscribe();
    let mut graceful_started = false;
    loop {
        tokio::select! {
            _ = wait_true(&mut kill) => {
                conn.abrupt_shutdown(Reason::NO_ERROR);
                let _ = tokio::time::timeout(Duration::from_millis(200), poll_fn(|cx| conn.poll_closed(cx))).await;
                break;
            }
            _ = wait_true(&mut graceful), if !graceful_started => {
                graceful_started = true;
                conn.graceful_shutdown();
            }
            next = conn.accept() => match next {
                Some(Ok((req, respond))) => spawn_server_stream(session_id, req, respond),
                Some(Err(e)) => {
                    push(Event::new("h2sessionerror", session_id).s(h2_err_json(&e)));
                    break;
                }
                None => break,
            }
        }
    }
    end_session(session_id);
}

pub fn listen(opts: H2ListenOptions) -> Result<tls_engine::ListenInfo, TlsErr> {
    let mut tls_opts = opts.listen.tls.clone();
    if tls_opts.alpn.is_empty() {
        tls_opts.alpn = vec!["h2".to_string()];
    }
    let tls = if opts.secure {
        Some(tls_engine::build_server(&tls_opts)?)
    } else {
        None
    };
    let std_listener = tls_engine::bind_std(&opts.listen.host, opts.listen.port)?;
    let addr = std_listener
        .local_addr()
        .map_err(|e| tls_engine::classify_io_error(&e, None))?;
    let id = next_id();
    let (kill, _) = watch::channel(false);
    if let Some(t) = &tls {
        tls_engine::register_listener(id, kill.clone(), t.clone());
    }
    let handshake_timeout = Duration::from_millis(tls_opts.handshake_timeout_ms.unwrap_or(120_000));
    let settings = opts.settings.clone();
    let is_plain = tls.is_none();
    let mut kill_rx = kill.subscribe();
    runtime().spawn(async move {
        let listener = match tokio::net::TcpListener::from_std(std_listener) {
            Ok(l) => l,
            Err(e) => {
                push(
                    Event::new("servererror", id)
                        .s(tls_engine::error_json_pub(&tls_engine::classify_io_error(&e, None))),
                );
                return;
            }
        };
        let acceptor = tls
            .as_ref()
            .map(|t| tokio_rustls::TlsAcceptor::from(t.config.clone()));
        loop {
            tokio::select! {
                _ = wait_true(&mut kill_rx) => break,
                accepted = listener.accept() => match accepted {
                    Ok((tcp, peer)) => {
                        let acceptor = acceptor.clone();
                        let tls = tls.clone();
                        let settings = settings.clone();
                        tokio::spawn(async move {
                            accept_connection(id, tcp, peer, acceptor, tls, settings, handshake_timeout).await;
                        });
                    }
                    Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
                }
            }
        }
        drop(listener);
        tls_engine::unregister_listener(id);
        push(Event::new("serverclosed", id));
    });
    if is_plain {
        PLAIN_LISTENERS
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id, kill);
    }
    Ok(tls_engine::listen_addr_info(&addr, id))
}

/// Plain (h2c) listeners are not in the TLS registry, so `serverClose` needs this map too.
pub(crate) static PLAIN_LISTENERS: Lazy<Mutex<HashMap<u64, watch::Sender<bool>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

async fn accept_connection(
    server_id: u64,
    tcp: TcpStream,
    peer: SocketAddr,
    acceptor: Option<tokio_rustls::TlsAcceptor>,
    tls: Option<tls_engine::ServerTls>,
    settings: H2Settings,
    handshake_timeout: Duration,
) {
    match (acceptor, tls) {
        (Some(acceptor), Some(tls)) => {
            match tls_engine::server_handshake(tcp, peer, &acceptor, &tls, handshake_timeout).await
            {
                Ok(conn) => {
                    serve_connection(
                        server_id,
                        conn.stream,
                        settings,
                        conn.info_json,
                        conn.peer_der,
                    )
                    .await
                }
                Err(e) => push(Event::new("tlserror", server_id).s(tls_engine::error_json_pub(&e))),
            }
        }
        _ => {
            let _ = tcp.set_nodelay(true);
            let local = tcp.local_addr().ok();
            let info = tls_engine::info_for_plain(Some(peer), local);
            serve_connection(server_id, tcp, settings, info, None).await;
        }
    }
}

pub fn connect(opts: H2ConnectOptions) -> Result<u64, TlsErr> {
    let mut tls_opts = opts.tls.clone();
    if tls_opts.alpn.is_empty() {
        tls_opts.alpn = vec!["h2".to_string()];
    }
    if opts.secure {
        tls_engine::build_client(&tls_opts)?;
    }
    let (state_tx, _) = watch::channel(SessState::Pending);
    let (session_id, ctl) = register_session(Some(state_tx));
    let settings = opts.settings.clone();
    let secure = opts.secure;
    runtime().spawn(async move {
        let fail = |e: TlsErr| {
            push(Event::new("h2sessionerror", session_id).s(tls_engine::error_json_pub(&e)));
            if let Some(s) = &ctl.state {
                s.send_replace(SessState::Closed);
            }
            end_session(session_id);
        };
        if secure {
            match tls_engine::client_handshake(&tls_opts).await {
                Ok(conn) => {
                    run_client(
                        session_id,
                        ctl.clone(),
                        conn.stream,
                        settings,
                        conn.info_json,
                        conn.peer_der,
                    )
                    .await
                }
                Err(e) => fail(e),
            }
        } else {
            let timeout = Duration::from_millis(tls_opts.connect_timeout_ms.unwrap_or(30_000));
            let target = (tls_opts.host.clone(), tls_opts.port);
            match tokio::time::timeout(timeout, TcpStream::connect((target.0.as_str(), target.1)))
                .await
            {
                Ok(Ok(tcp)) => {
                    let _ = tcp.set_nodelay(true);
                    let info =
                        tls_engine::info_for_plain(tcp.peer_addr().ok(), tcp.local_addr().ok());
                    run_client(session_id, ctl.clone(), tcp, settings, info, None).await
                }
                Ok(Err(e)) => fail(tls_engine::classify_io_error(&e, None)),
                Err(_) => fail(err(
                    "ETIMEDOUT",
                    format!("connect ETIMEDOUT {}:{}", target.0, target.1),
                )),
            }
        }
    });
    Ok(session_id)
}

async fn run_client<S>(
    session_id: u64,
    ctl: Arc<SessionCtl>,
    io: S,
    settings: H2Settings,
    info_json: String,
    peer_der: Option<Vec<u8>>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut builder = h2::client::Builder::new();
    apply_client_settings(&mut builder, &settings);
    let (send_request, mut conn) = match builder.handshake::<_, Bytes>(io).await {
        Ok(p) => p,
        Err(e) => {
            push(Event::new("h2sessionerror", session_id).s(h2_err_json(&e)));
            if let Some(s) = &ctl.state {
                s.send_replace(SessState::Closed);
            }
            end_session(session_id);
            return;
        }
    };
    *ctl.ping.lock().await = conn.ping_pong();
    if let Some(s) = &ctl.state {
        s.send_replace(SessState::Ready(send_request));
    }
    let mut ev = Event::new("h2connect", session_id).s(info_json);
    if let Some(der) = peer_der {
        ev = ev.b(der);
    }
    push(ev);

    let mut kill = ctl.kill.subscribe();
    let mut graceful = ctl.graceful.subscribe();
    let mut graceful_started = false;
    let result = loop {
        tokio::select! {
            _ = wait_true(&mut kill) => {
                if let Some(s) = &ctl.state {
                    s.send_replace(SessState::Closed);
                }
                break Ok(());
            }
            _ = wait_true(&mut graceful), if !graceful_started => {
                graceful_started = true;
                if let Some(s) = &ctl.state {
                    s.send_replace(SessState::Closed);
                }
            }
            r = &mut conn => break r,
        }
    };
    if let Err(e) = result {
        push(Event::new("h2sessionerror", session_id).s(h2_err_json(&e)));
    }
    if let Some(s) = &ctl.state {
        s.send_replace(SessState::Closed);
    }
    end_session(session_id);
}

// ---------------------------------------------------------------------------
// Commands from JS
// ---------------------------------------------------------------------------

pub fn request(session_id: u64, headers: &str, end: bool) -> Result<u64, TlsErr> {
    let ctl = session(session_id).ok_or_else(|| {
        err(
            "ERR_HTTP2_INVALID_SESSION",
            "The session has been destroyed",
        )
    })?;
    let state = ctl
        .state
        .as_ref()
        .ok_or_else(|| {
            err(
                "ERR_HTTP2_INVALID_SESSION",
                "request() is only available on client sessions",
            )
        })?
        .subscribe();
    if matches!(*state.borrow(), SessState::Closed) {
        return Err(err(
            "ERR_HTTP2_GOAWAY_SESSION",
            "New streams cannot be created after receiving a GOAWAY",
        ));
    }
    let pairs = parse_pairs(headers)?;
    let req = build_request(&pairs)?;
    let (stream_id, mut rx) = register_stream();
    runtime().spawn(async move {
        let close_code = Arc::new(AtomicU32::new(0));
        let mut state = state;
        let sender = loop {
            match state.wait_for(|s| !matches!(s, SessState::Pending)).await {
                Ok(guard) => match &*guard {
                    SessState::Ready(sr) => break Some(sr.clone()),
                    _ => break None,
                },
                Err(_) => break None,
            }
        };
        let Some(sender) = sender else {
            push(
                Event::new("h2streamerror", stream_id).s(tls_engine::error_json_pub(&err(
                    "ERR_HTTP2_GOAWAY_SESSION",
                    "session closed before the request could be sent",
                ))),
            );
            finish_stream(stream_id, &close_code);
            return;
        };
        let mut sender = match sender.ready().await {
            Ok(s) => s,
            Err(e) => {
                push(Event::new("h2streamerror", stream_id).s(h2_err_json(&e)));
                finish_stream(stream_id, &close_code);
                return;
            }
        };
        let (resp_fut, send) = match sender.send_request(req, end) {
            Ok(p) => p,
            Err(e) => {
                push(Event::new("h2streamerror", stream_id).s(h2_err_json(&e)));
                finish_stream(stream_id, &close_code);
                return;
            }
        };
        push(Event::new("h2sent", stream_id).n(u32::from(send.stream_id()) as i64));
        let (done_tx, done_rx) = watch::channel(false);
        let cc = close_code.clone();
        let recv_task = tokio::spawn(async move {
            match resp_fut.await {
                Ok(resp) => {
                    let status = resp.status().as_u16().to_string();
                    let mut pairs = vec![(":status".to_string(), status)];
                    pairs.extend(map_to_pairs(resp.headers()));
                    let body = resp.into_body();
                    push(Event::new("h2response", stream_id).s(headers_json(
                        &pairs,
                        body.is_end_stream(),
                        false,
                    )));
                    recv_loop(stream_id, body, done_tx, cc).await;
                }
                Err(e) => {
                    if e.is_reset() {
                        let code = reason_code(&e).unwrap_or(0);
                        cc.store(code, Ordering::Relaxed);
                        push(Event::new("h2rst", stream_id).n(code as i64));
                    } else {
                        push(Event::new("h2streamerror", stream_id).s(h2_err_json(&e)));
                    }
                    let _ = done_tx.send(true);
                }
            }
        });
        send_loop(stream_id, send, &mut rx, end, done_rx, close_code.clone()).await;
        let _ = recv_task.await;
        finish_stream(stream_id, &close_code);
    });
    Ok(stream_id)
}

fn stream_tx(id: u64) -> Option<mpsc::UnboundedSender<Cmd>> {
    STREAMS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&id)
        .cloned()
}

pub fn respond(stream_id: u64, headers_json: &str, end: bool) -> Result<(), TlsErr> {
    let headers = parse_pairs(headers_json)?;
    stream_tx(stream_id)
        .ok_or_else(|| err("ERR_HTTP2_INVALID_STREAM", "The stream has been destroyed"))?
        .send(Cmd::Respond { headers, end })
        .map_err(|_| err("ERR_HTTP2_INVALID_STREAM", "The stream has been destroyed"))
}

pub fn send_data(stream_id: u64, bytes: Vec<u8>, end: bool) -> bool {
    stream_tx(stream_id)
        .map(|tx| tx.send(Cmd::Data { bytes, end }).is_ok())
        .unwrap_or(false)
}

pub fn send_trailers(stream_id: u64, headers_json: &str) -> Result<(), TlsErr> {
    let headers = parse_pairs(headers_json)?;
    stream_tx(stream_id)
        .ok_or_else(|| err("ERR_HTTP2_INVALID_STREAM", "The stream has been destroyed"))?
        .send(Cmd::Trailers(headers))
        .map_err(|_| err("ERR_HTTP2_INVALID_STREAM", "The stream has been destroyed"))
}

pub fn reset_stream(stream_id: u64, code: u32) {
    if let Some(tx) = stream_tx(stream_id) {
        let _ = tx.send(Cmd::Rst(code));
    }
}

pub fn close_plain_listener(id: u64) {
    if let Some(kill) = PLAIN_LISTENERS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&id)
    {
        let _ = kill.send(true);
    }
}

pub fn close_session(id: u64) {
    if let Some(ctl) = session(id) {
        let _ = ctl.graceful.send(true);
    }
}

pub fn destroy_session(id: u64) {
    if let Some(ctl) = session(id) {
        let _ = ctl.kill.send(true);
    }
}

pub fn ping(session_id: u64, seq: u64) -> bool {
    let Some(ctl) = session(session_id) else {
        return false;
    };
    runtime().spawn(async move {
        let mut guard = ctl.ping.lock().await;
        let Some(pp) = guard.as_mut() else {
            push(
                Event::new("h2pong", session_id)
                    .n(seq as i64)
                    .s("unavailable"),
            );
            return;
        };
        match tokio::time::timeout(Duration::from_secs(30), pp.ping(h2::Ping::opaque())).await {
            Ok(Ok(_)) => push(Event::new("h2pong", session_id).n(seq as i64)),
            Ok(Err(e)) => push(
                Event::new("h2pong", session_id)
                    .n(seq as i64)
                    .s(e.to_string()),
            ),
            Err(_) => push(
                Event::new("h2pong", session_id)
                    .n(seq as i64)
                    .s("ping timed out"),
            ),
        }
    });
    true
}
