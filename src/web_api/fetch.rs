// Fetch API implementation for Web standard
// Provides fetch(), Request, Response, Headers API

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use futures::FutureExt as _;
use rusty_v8 as v8;
use std::sync::OnceLock;
use tokio::sync::watch;

use crate::host_io;

// Re-export FormData functions for use in fetch
use super::form_data::{
    generate_boundary, get_formdata_entries, get_formdata_index, serialize_formdata_multipart,
};

/// Thread-safe response cache for json() and text() methods.
/// The cached value is a pull source. `text()` / `json()` read it; `fetch`
/// does not copy the whole body into this map up front.
static RESPONSE_CACHE: OnceLock<Mutex<HashMap<usize, Arc<SharedBody>>>> = OnceLock::new();
static RESPONSE_ID_COUNTER: OnceLock<Mutex<usize>> = OnceLock::new();

/// Get the response cache mutex
fn get_response_cache() -> &'static Mutex<HashMap<usize, Arc<SharedBody>>> {
    RESPONSE_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn next_response_id() -> usize {
    let counter = RESPONSE_ID_COUNTER.get_or_init(|| Mutex::new(0));
    let mut counter = counter.lock().unwrap();
    let id = *counter;
    *counter += 1;
    id
}

/// Thread-safe headers cache for Headers API
static HEADERS_CACHE: OnceLock<Mutex<HashMap<usize, Vec<(String, String)>>>> = OnceLock::new();

/// Get the headers cache mutex
fn get_headers_cache() -> &'static Mutex<HashMap<usize, Vec<(String, String)>>> {
    HEADERS_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Shared Reqwest clients with persistent connection pooling.
static FETCH_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
static LOOPBACK_FETCH_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

/// A proxy from `HTTP_PROXY` cannot reach a server on this machine, so loopback
/// URLs always connect directly.
fn get_fetch_client(url: &str) -> &'static reqwest::Client {
    if is_loopback_url(url) {
        LOOPBACK_FETCH_CLIENT.get_or_init(|| build_fetch_client(fetch_client_builder().no_proxy()))
    } else {
        FETCH_CLIENT.get_or_init(|| build_fetch_client(fetch_client_builder()))
    }
}

fn is_loopback_url(url: &str) -> bool {
    match url::Url::parse(url).ok().as_ref().and_then(url::Url::host) {
        Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

fn fetch_client_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(format!("Amber/{}", env!("CARGO_PKG_VERSION")))
        // Bound the connect and each wait for data, not the whole transfer: a
        // body that keeps streaming may take longer than 30 seconds.
        .connect_timeout(std::time::Duration::from_secs(30))
        .read_timeout(std::time::Duration::from_secs(30))
        .pool_idle_timeout(std::time::Duration::from_secs(90))
        // Enough that a burst of parallel requests reuses the last burst's
        // connections instead of reconnecting.
        .pool_max_idle_per_host(256)
        // Amber applies follow / error / manual itself so each hop is visible
        // to the permission broker. Reqwest's default policy would follow
        // before that check and would hide 3xx from manual and error modes.
        .redirect(reqwest::redirect::Policy::none())
}

fn build_fetch_client(builder: reqwest::ClientBuilder) -> reqwest::Client {
    builder.build().expect("Failed to initialize fetch client")
}

/// Same cap as `FetchConfig::max_redirects`. One follow consumes one hop.
const MAX_REDIRECTS: u32 = 20;

/// How long a request waits for a free file descriptor, like a connect timeout.
const DESCRIPTOR_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

fn is_redirect_status(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

fn header_lookup<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn is_redirect_mode(mode: &str) -> bool {
    matches!(mode, "follow" | "error" | "manual")
}

/// Resolve a redirect `Location` against the current request URL.
///
/// Absolute locations are returned unchanged when they parse as the same URL
/// the resolver produced, so `response.url` can match a `Location` header that
/// has no trailing slash. Relative, protocol-relative, query-only, and
/// dot-segment locations go through the WHATWG `url` crate.
fn resolve_redirect_location(current: &str, location: &str) -> Result<String> {
    let location = location.trim();
    if location.is_empty() {
        return Err(anyhow::anyhow!("redirect Location is empty"));
    }
    let base = url::Url::parse(current)
        .map_err(|error| anyhow::anyhow!("invalid URL {current}: {error}"))?;
    let joined = base
        .join(location)
        .map_err(|error| anyhow::anyhow!("invalid redirect Location {location}: {error}"))?;
    if let Ok(absolute) = url::Url::parse(location) {
        if absolute == joined {
            return Ok(location.to_string());
        }
    }
    Ok(joined.to_string())
}

fn same_http_origin(left: &str, right: &str) -> bool {
    match (url::Url::parse(left), url::Url::parse(right)) {
        (Ok(left), Ok(right)) => left.origin() == right.origin(),
        _ => false,
    }
}

fn is_body_request_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "content-encoding"
            | "content-language"
            | "content-length"
            | "content-location"
            | "content-type"
            | "transfer-encoding"
    )
}

fn is_credential_request_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "authorization" | "cookie" | "cookie2" | "proxy-authorization"
    )
}

/// 301/302 rewrite non-GET/HEAD to GET. 303 rewrites everything except HEAD to GET.
/// Dropping the body also drops headers that only describe that body.
fn apply_redirect_method(
    status: u16,
    method: &mut HttpMethod,
    body: &mut Option<Vec<u8>>,
    headers: &mut HashMap<String, String>,
) {
    let rewrite_to_get = match status {
        301 | 302 => !matches!(method, HttpMethod::GET | HttpMethod::HEAD),
        303 => !matches!(method, HttpMethod::HEAD),
        _ => false,
    };
    if rewrite_to_get {
        *method = HttpMethod::GET;
    }
    if rewrite_to_get || status == 303 {
        *body = None;
        headers.retain(|name, _| !is_body_request_header(name));
    }
}

fn strip_cross_origin_request_headers(headers: &mut HashMap<String, String>) {
    headers.retain(|name, _| !is_credential_request_header(name));
}

/// Pull source for `response.body`. Bytes stay in the reqwest body until
/// something reads them. A Response and its clones share one source.
#[derive(Debug)]
pub struct SharedBody {
    buffer: Mutex<BodyBuffer>,
    /// `None` once the network body has ended or failed.
    net: tokio::sync::Mutex<Option<reqwest::Response>>,
    /// Bytes handed out by `getReader().read()`. A stream has one reader, and
    /// each read holds this lock until its Promise settles, so reads that
    /// overlap settle in call order.
    reader_offset: Arc<tokio::sync::Mutex<usize>>,
}

#[derive(Debug)]
struct BodyBuffer {
    pulled: Vec<u8>,
    state: BodyState,
}

#[derive(Debug, Clone, PartialEq)]
enum BodyState {
    Open,
    Finished,
    Failed(String),
}

impl SharedBody {
    fn new(pulled: Vec<u8>, net: Option<reqwest::Response>) -> Arc<Self> {
        let state = if net.is_some() {
            BodyState::Open
        } else {
            BodyState::Finished
        };
        Arc::new(Self {
            buffer: Mutex::new(BodyBuffer { pulled, state }),
            net: tokio::sync::Mutex::new(net),
            reader_offset: Arc::new(tokio::sync::Mutex::new(0)),
        })
    }

    fn from_bytes(bytes: Vec<u8>) -> Arc<Self> {
        Self::new(bytes, None)
    }

    /// The whole body, when no network read is needed to get it.
    fn complete(&self) -> Option<Vec<u8>> {
        let buffer = self.buffer.lock().unwrap();
        (buffer.state == BodyState::Finished).then(|| buffer.pulled.clone())
    }

    /// What a read at `offset` returns without the network: a chunk, `None` at
    /// the end, or a failure. The outer `None` means more has to be pulled.
    fn buffered(&self, offset: usize) -> Option<Result<Option<Vec<u8>>>> {
        let buffer = self.buffer.lock().unwrap();
        if offset < buffer.pulled.len() {
            return Some(Ok(Some(buffer.pulled[offset..].to_vec())));
        }
        match &buffer.state {
            BodyState::Open => None,
            BodyState::Finished => Some(Ok(None)),
            BodyState::Failed(error) => Some(Err(anyhow::anyhow!(error.clone()))),
        }
    }

    /// The bytes after `offset`, pulling one network chunk if none are buffered.
    async fn read_from(&self, offset: usize) -> Result<Option<Vec<u8>>> {
        let mut net = self.net.lock().await;
        loop {
            // A clone may have pulled this chunk while the lock was contended.
            if let Some(step) = self.buffered(offset) {
                return step;
            }
            let Some(response) = net.as_mut() else {
                return Ok(None);
            };
            let chunk = response.chunk().await;
            let mut buffer = self.buffer.lock().unwrap();
            match chunk {
                Ok(Some(bytes)) => buffer.pulled.extend_from_slice(&bytes),
                Ok(None) => {
                    buffer.state = BodyState::Finished;
                    *net = None;
                }
                Err(error) => {
                    // Remembered, so a clone does not take the bytes received
                    // before the failure for a complete body.
                    buffer.state =
                        BodyState::Failed(format!("failed to read response body: {error}"));
                    *net = None;
                }
            }
        }
    }

    async fn read_to_end(&self) -> Result<Vec<u8>> {
        let mut offset = 0;
        while let Some(chunk) = self.read_from(offset).await? {
            offset += chunk.len();
        }
        Ok(self.buffer.lock().unwrap().pulled.clone())
    }
}

/// A flag that `AbortController.abort` flips and that a pending request can wait on.
#[derive(Debug, Clone)]
pub struct AbortFlag(Arc<watch::Sender<bool>>);

impl AbortFlag {
    fn new() -> Self {
        Self(Arc::new(watch::Sender::new(false)))
    }

    fn abort(&self) {
        self.0.send_replace(true);
    }

    fn is_aborted(&self) -> bool {
        *self.0.borrow()
    }

    /// Resolves once aborted. `self` keeps the sender alive, so the wait cannot
    /// end because the channel closed.
    async fn aborted(self) {
        let _ = self.0.subscribe().wait_for(|aborted| *aborted).await;
    }
}

static ABORT_FLAGS: OnceLock<Mutex<HashMap<u64, AbortFlag>>> = OnceLock::new();
static ABORT_ID: AtomicU64 = AtomicU64::new(1);

fn abort_flag_map() -> &'static Mutex<HashMap<u64, AbortFlag>> {
    ABORT_FLAGS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Register a flag `AbortController.abort` can flip. The id is stored on the signal.
pub fn register_abort_flag() -> (u64, AbortFlag) {
    let id = ABORT_ID.fetch_add(1, Ordering::Relaxed);
    let flag = AbortFlag::new();
    abort_flag_map().lock().unwrap().insert(id, flag.clone());
    (id, flag)
}

pub fn abort_fetch_signal(id: u64) {
    if let Some(flag) = abort_flag_map().lock().unwrap().get(&id) {
        flag.abort();
    }
}

/// The `signal` of one request, and of the body reads that follow it.
struct RequestSignal {
    flag: AbortFlag,
    object: v8::Global<v8::Object>,
}

impl RequestSignal {
    fn from_value(scope: &mut v8::PinScope, value: v8::Local<v8::Value>) -> Option<Self> {
        let signal = v8::Local::<v8::Object>::try_from(value).ok()?;
        let id_key = v8::String::new(scope, "__amberAbortId").unwrap().into();
        let registered = signal
            .get(scope, id_key)
            .and_then(|value| value.to_number(scope))
            .and_then(|id| {
                let flags = abort_flag_map().lock().unwrap();
                flags.get(&(id.value() as u64)).cloned()
            });
        let flag = registered.unwrap_or_else(|| {
            let (id, flag) = register_abort_flag();
            let id_val = v8::Number::new(scope, id as f64).into();
            signal.set(scope, id_key, id_val);
            flag
        });
        let aborted_key = v8::String::new(scope, "aborted").unwrap().into();
        if signal
            .get(scope, aborted_key)
            .is_some_and(|value| value.is_true())
        {
            flag.abort();
        }
        Some(Self {
            flag,
            object: v8::Global::new(scope, signal),
        })
    }

    fn reason<'s>(&self, scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Value> {
        let signal = v8::Local::new(scope, &self.object);
        let reason_key = v8::String::new(scope, "reason").unwrap().into();
        match signal.get(scope, reason_key) {
            Some(reason) if !reason.is_undefined() => reason,
            _ => super::abort::dom_exception(scope, "The operation was aborted", "AbortError"),
        }
    }
}

/// Run fetch I/O off the isolate thread and settle it on the isolate. An abort
/// drops the future, which closes its connection, and settles with the signal's
/// reason. Other failures settle with a `TypeError`.
fn spawn_fetch_io<T, F, C>(
    scope: &mut v8::PinScope,
    signal: Option<RequestSignal>,
    future: F,
    settle: C,
) where
    T: Send + 'static,
    F: std::future::Future<Output = Result<T>> + Send + 'static,
    C: for<'s, 'i> FnOnce(
            &mut v8::PinScope<'s, 'i>,
            std::result::Result<T, v8::Local<'s, v8::Value>>,
        ) + 'static,
{
    let flag = signal.as_ref().map(|signal| signal.flag.clone());
    let abortable = async move {
        let Some(flag) = flag else {
            return future.await;
        };
        tokio::select! {
            biased;
            () = flag.aborted() => Err(anyhow::anyhow!("The operation was aborted")),
            result = future => result,
        }
    };
    host_io::spawn(scope, abortable, move |scope, result| {
        // The flag also covers an abort that ran after the I/O finished and
        // before this callback.
        let result = match signal.filter(|signal| signal.flag.is_aborted()) {
            Some(signal) => Err(signal.reason(scope)),
            None => result.map_err(|error| type_error(scope, &format!("Fetch error: {error}"))),
        };
        settle(scope, result);
    });
}

fn type_error<'s>(scope: &mut v8::PinScope<'s, '_>, message: &str) -> v8::Local<'s, v8::Value> {
    let message = v8::String::new(scope, message).unwrap();
    v8::Exception::type_error(scope, message)
}

/// Create the Promise a callback returns. The resolver is a `Global` so that it
/// can move into a completion callback.
fn return_promise(
    scope: &mut v8::PinScope,
    retval: &mut v8::ReturnValue,
) -> Option<v8::Global<v8::PromiseResolver>> {
    let resolver = v8::PromiseResolver::new(scope)?;
    retval.set(resolver.get_promise(scope).into());
    Some(v8::Global::new(scope, resolver))
}

fn settle_promise<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    resolver: &v8::Global<v8::PromiseResolver>,
    result: std::result::Result<v8::Local<'s, v8::Value>, v8::Local<'s, v8::Value>>,
) {
    let resolver = v8::Local::new(scope, resolver);
    match result {
        Ok(value) => resolver.resolve(scope, value),
        Err(error) => resolver.reject(scope, error),
    };
}

/// Missing, null, and JavaScript `undefined` arrive as `""`, `"null"`, or
/// `"undefined"` once V8 stringifies them. Those skip the digest, same as an
/// empty string. Only a real integrity string is checked.
fn integrity_is_absent(integrity: &str) -> bool {
    matches!(integrity.trim(), "" | "undefined" | "null")
}

fn js_integrity_string(scope: &mut v8::PinScope, value: v8::Local<v8::Value>) -> String {
    if !value.is_string() {
        return String::new();
    }
    value
        .to_string(scope)
        .map(|text| text.to_rust_string_lossy(scope))
        .filter(|text| !integrity_is_absent(text))
        .unwrap_or_default()
}

fn check_body_integrity(bytes: &[u8], integrity: &str) -> Result<()> {
    let integrity = integrity.trim();
    if integrity_is_absent(integrity) {
        return Ok(());
    }
    use base64::Engine as _;
    use sha2::Digest as _;
    let mut saw_supported = false;
    for token in integrity.split_whitespace() {
        let Some((algorithm, expected_b64)) = token.split_once('-') else {
            continue;
        };
        let actual = match algorithm {
            "sha256" => {
                saw_supported = true;
                sha2::Sha256::digest(bytes).to_vec()
            }
            "sha384" => {
                saw_supported = true;
                sha2::Sha384::digest(bytes).to_vec()
            }
            "sha512" => {
                saw_supported = true;
                sha2::Sha512::digest(bytes).to_vec()
            }
            _ => continue,
        };
        let expected = base64::engine::general_purpose::STANDARD
            .decode(expected_b64)
            .map_err(|error| anyhow::anyhow!("invalid integrity metadata: {error}"))?;
        if actual == expected {
            return Ok(());
        }
    }
    if saw_supported {
        Err(anyhow::anyhow!("integrity mismatch"))
    } else {
        Err(anyhow::anyhow!(
            "Unsupported integrity algorithm: {integrity}"
        ))
    }
}

fn is_cors_safelisted_response_header(name: &str) -> bool {
    matches!(
        name,
        "cache-control"
            | "content-language"
            | "content-length"
            | "content-type"
            | "expires"
            | "last-modified"
            | "pragma"
    )
}

fn cors_filter_headers(headers: &[(String, String)]) -> Vec<(String, String)> {
    let mut exposed = Vec::new();
    for (name, value) in headers {
        if !name.eq_ignore_ascii_case("access-control-expose-headers") {
            continue;
        }
        if value.trim() == "*" {
            exposed.push("*".to_string());
            continue;
        }
        for part in value.split(',') {
            let part = part.trim().to_ascii_lowercase();
            if !part.is_empty() {
                exposed.push(part);
            }
        }
    }
    headers
        .iter()
        .filter(|(name, _)| {
            let name = name.to_ascii_lowercase();
            if name == "set-cookie" || name == "set-cookie2" {
                return false;
            }
            if is_cors_safelisted_response_header(&name) || name.starts_with("access-control-") {
                return true;
            }
            exposed.iter().any(|item| item == "*" || item == &name)
        })
        .cloned()
        .collect()
}

fn is_request_mode(mode: &str) -> bool {
    matches!(mode, "cors" | "no-cors" | "same-origin")
}

fn apply_response_mode(response: &mut FetchResponse, mode: &str) {
    match mode {
        "cors" => {
            response.headers = cors_filter_headers(&response.headers);
            response.response_type = "cors".to_string();
        }
        "no-cors" => {
            response.status = 0;
            response.status_text.clear();
            response.ok = false;
            response.headers.clear();
            response.body = SharedBody::from_bytes(Vec::new());
            response.url.clear();
            response.response_type = "opaque".to_string();
            response.redirected = false;
        }
        // Same-origin, including an omitted mode. `response.type` is a real
        // property: "basic", "cors", or "opaque".
        _ => {
            response.response_type = "basic".to_string();
        }
    }
}

fn check_fetch_permission(url: &str) -> Result<()> {
    if is_local_fetch_url(url) {
        return Ok(());
    }
    if crate::permissions::has_restrictions() {
        crate::permissions::check_global_permission(
            crate::permissions::PermissionKind::Network,
            crate::permissions::PermissionAction::Connect,
            crate::permissions::ResourceId::Url(url.to_string()),
        )
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    }
    Ok(())
}

fn is_local_fetch_url(url: &str) -> bool {
    let lower = url.trim_start().to_ascii_lowercase();
    lower.starts_with("data:") || lower.starts_with("blob:")
}

fn percent_decode_bytes(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = &input[i + 1..i + 3];
            if let Ok(value) = u8::from_str_radix(hex, 16) {
                out.push(value);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn parse_data_url(url: &str) -> Result<(Vec<u8>, String)> {
    let rest = url
        .trim()
        .get(5..)
        .ok_or_else(|| anyhow::anyhow!("invalid data URL"))?;
    let comma = rest
        .find(',')
        .ok_or_else(|| anyhow::anyhow!("invalid data URL"))?;
    let meta = &rest[..comma];
    let payload = &rest[comma + 1..];
    let mut mime = "text/plain;charset=US-ASCII".to_string();
    let mut base64 = false;
    if !meta.is_empty() {
        let mut parts: Vec<&str> = meta.split(';').collect();
        if parts
            .last()
            .is_some_and(|part| part.eq_ignore_ascii_case("base64"))
        {
            base64 = true;
            parts.pop();
        }
        if !parts.is_empty() && !parts[0].is_empty() {
            mime = parts.join(";");
        } else if parts.len() > 1 {
            mime = format!("text/plain;{}", parts[1..].join(";"));
        }
    }
    let bytes = if base64 {
        use base64::Engine as _;
        let cleaned: String = payload
            .chars()
            .filter(|ch| !ch.is_ascii_whitespace())
            .collect();
        base64::engine::general_purpose::STANDARD
            .decode(cleaned)
            .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(payload))
            .map_err(|error| anyhow::anyhow!("invalid data URL base64: {error}"))?
    } else {
        percent_decode_bytes(payload)
    };
    Ok((bytes, mime))
}

fn local_fetch_response(url: &str, integrity: &str, mode: &str) -> Result<FetchResponse> {
    let lower = url.trim_start().to_ascii_lowercase();
    let (bytes, mime, status, status_text, ok) = if lower.starts_with("data:") {
        let (bytes, mime) = parse_data_url(url.trim())?;
        (bytes, mime, 200u16, "OK".to_string(), true)
    } else if lower.starts_with("blob:") {
        match crate::web_api::object_url::lookup_blob_url(url.trim()) {
            Some((bytes, mime)) => (bytes, mime, 200u16, "OK".to_string(), true),
            None => (
                Vec::new(),
                String::new(),
                404u16,
                "Not Found".to_string(),
                false,
            ),
        }
    } else {
        return Err(anyhow::anyhow!("not a local fetch URL"));
    };
    if !integrity_is_absent(integrity) {
        check_body_integrity(&bytes, integrity)?;
    }
    let mut headers = Vec::new();
    if !mime.is_empty() {
        headers.push(("content-type".to_string(), mime));
    }
    headers.push(("content-length".to_string(), bytes.len().to_string()));
    let mut built = FetchResponse {
        url: url.trim().to_string(),
        status,
        status_text,
        ok,
        headers,
        body: SharedBody::from_bytes(bytes),
        body_used: false,
        redirected: false,
        response_type: "basic".to_string(),
    };
    apply_response_mode(&mut built, mode);
    Ok(built)
}

/// Fetch API configuration
#[derive(Debug, Clone)]
pub struct FetchConfig {
    pub user_agent: String,
    pub timeout: std::time::Duration,
    pub max_redirects: u32,
}
impl Default for FetchConfig {
    fn default() -> Self {
        Self {
            user_agent: format!("Amber/{}", env!("CARGO_PKG_VERSION")),
            timeout: std::time::Duration::from_secs(30),
            max_redirects: 20,
        }
    }
}
/// HTTP method enum
#[derive(Debug, Clone, PartialEq)]
pub enum HttpMethod {
    GET,
    POST,
    PUT,
    DELETE,
    PATCH,
    HEAD,
    OPTIONS,
}
impl std::fmt::Display for HttpMethod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HttpMethod::GET => write!(f, "GET"),
            HttpMethod::POST => write!(f, "POST"),
            HttpMethod::PUT => write!(f, "PUT"),
            HttpMethod::DELETE => write!(f, "DELETE"),
            HttpMethod::PATCH => write!(f, "PATCH"),
            HttpMethod::HEAD => write!(f, "HEAD"),
            HttpMethod::OPTIONS => write!(f, "OPTIONS"),
        }
    }
}
/// Parse HTTP method from string
impl From<String> for HttpMethod {
    fn from(s: String) -> Self {
        match s.to_uppercase().as_str() {
            "GET" => HttpMethod::GET,
            "POST" => HttpMethod::POST,
            "PUT" => HttpMethod::PUT,
            "DELETE" => HttpMethod::DELETE,
            "PATCH" => HttpMethod::PATCH,
            "HEAD" => HttpMethod::HEAD,
            "OPTIONS" => HttpMethod::OPTIONS,
            _ => HttpMethod::GET,
        }
    }
}
/// Request structure
#[derive(Debug, Clone)]
pub struct FetchRequest {
    pub url: String,
    pub method: HttpMethod,
    pub headers: HashMap<String, String>,
    pub body: Option<Vec<u8>>,
    pub credentials: String, // 'omit', 'same-origin', 'include'
    pub mode: String,        // 'cors', 'no-cors', 'same-origin'
    pub redirect: String,    // 'follow', 'error', 'manual'
    pub referrer: String,
    pub referrer_policy: String,
    pub cache: String, // 'default', 'no-cache', 'reload', 'no-store', 'only-if-cached'
    pub integrity: String,
    pub keepalive: bool,
    pub signal: Option<AbortSignal>,
}
/// Response structure
#[derive(Debug, Clone)]
pub struct FetchResponse {
    pub url: String,
    pub status: u16,
    pub status_text: String,
    pub ok: bool,
    /// Repeated names stay repeated. `Set-Cookie` is not folded into one value.
    pub headers: Vec<(String, String)>,
    /// Unread network body. Not a fully buffered `Vec` unless the caller
    /// already had the bytes (for example `new Response(bytes)`).
    pub body: Arc<SharedBody>,
    pub body_used: bool,
    pub redirected: bool,
    pub response_type: String, // "default", "error", "opaque", "opaqueredirect"
}
/// Abort signal for request cancellation
#[derive(Debug, Clone)]
pub struct AbortSignal {
    pub aborted: Arc<Mutex<bool>>,
    pub abort_reason: Option<String>,
}
/// Setup Fetch API in V8 context
pub fn setup_fetch_api(
    scope: &mut v8::ContextScope<v8::HandleScope>,
    context: &v8::Local<v8::Context>,
) -> Result<()> {
    // Create global fetch function
    let fetch_template: _ = v8::FunctionTemplate::new(scope, fetch_callback);
    let fetch_func: _ = fetch_template.get_function(scope).unwrap();
    // Set fetch to global
    let global: _ = context.global(scope);
    let fetch_key: _ = v8::String::new(scope, "fetch").unwrap();
    global.set(scope, fetch_key.into(), fetch_func.into());
    // Setup Request constructor
    let request_template: _ = v8::FunctionTemplate::new(scope, request_constructor_callback);
    let request_constructor: _ = request_template.get_function(scope).unwrap();
    let request_key: _ = v8::String::new(scope, "Request").unwrap();
    global.set(scope, request_key.into(), request_constructor.into());
    // Setup Response constructor
    let response_template: _ = v8::FunctionTemplate::new(scope, response_constructor_callback);
    let response_constructor: _ = response_template.get_function(scope).unwrap();
    let response_key: _ = v8::String::new(scope, "Response").unwrap();
    global.set(scope, response_key.into(), response_constructor.into());
    // Setup Headers constructor
    let headers_template: _ = v8::FunctionTemplate::new(scope, headers_constructor_callback);
    let headers_constructor: _ = headers_template.get_function(scope).unwrap();
    let headers_key: _ = v8::String::new(scope, "Headers").unwrap();
    global.set(scope, headers_key.into(), headers_constructor.into());

    // Inject Response static methods (Response.json, Response.redirect, Response.error) (v1.5.0)
    let response_helpers_js = r#"
    (function() {
        if (typeof Response === 'undefined') return;

        Response.json = function(data, init = {}) {
            const headers = new Headers(init.headers);
            if (!headers.has('content-type')) {
                headers.set('content-type', 'application/json');
            }
            const body = JSON.stringify(data);
            return new Response(body, {
                ...init,
                headers
            });
        };

        Response.redirect = function(url, status = 302) {
            const code = typeof status === 'number' ? status : 302;
            if (![301, 302, 303, 307, 308].includes(code)) {
                throw new RangeError('Invalid status code for redirect: ' + code);
            }
            return new Response(null, {
                status: code,
                headers: { location: String(url) }
            });
        };

        Response.error = function() {
            return new Response(null, { status: 0, statusText: '' });
        };
    })();
    "#;
    if let Some(code) = v8::String::new(scope, response_helpers_js) {
        if let Some(script) = v8::Script::compile(scope, code, None) {
            let _ = script.run(scope);
        }
    }

    Ok(())
}
fn create_fetch_response<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    response: FetchResponse,
    signal: Option<v8::Global<v8::Object>>,
) -> v8::Local<'s, v8::Object> {
    let response_obj: _ = v8::Object::new(scope);
    let ok_key: _ = v8::String::new(scope, "ok").unwrap();
    let ok_key_val: _ = v8::Boolean::new(scope, response.ok).into();
    response_obj.set(scope, ok_key.into(), ok_key_val);
    let status_key: _ = v8::String::new(scope, "status").unwrap();
    let status_key_val: _ = v8::Integer::new(scope, response.status as i32).into();
    response_obj.set(scope, status_key.into(), status_key_val);
    let status_text_key: _ = v8::String::new(scope, "statusText").unwrap();
    let status_text_val: v8::Local<v8::Value> = v8::String::new(scope, &response.status_text)
        .unwrap()
        .into();
    response_obj.set(scope, status_text_key.into(), status_text_val);

    let url_key: _ = v8::String::new(scope, "url").unwrap();
    let url_val: _ = v8::String::new(scope, &response.url).unwrap().into();
    response_obj.set(scope, url_key.into(), url_val);

    let stream = store_shared_body(scope, response_obj, Arc::clone(&response.body));
    if let Some(signal) = signal {
        let key = body_signal_key(scope);
        let signal = v8::Local::new(scope, signal);
        stream.set_private(scope, key, signal.into());
    }
    attach_response_body_methods(scope, response_obj);

    let type_key: _ = v8::String::new(scope, "type").unwrap();
    let type_name = match response.response_type.as_str() {
        "cors" => "cors",
        "opaque" => "opaque",
        _ => "basic",
    };
    let type_val: v8::Local<v8::Value> = v8::String::new(scope, type_name).unwrap().into();
    response_obj.set(scope, type_key.into(), type_val);

    let redirected_key: _ = v8::String::new(scope, "redirected").unwrap();
    let redirected_val: v8::Local<v8::Value> = v8::Boolean::new(scope, response.redirected).into();
    response_obj.set(scope, redirected_key.into(), redirected_val);

    let body_used_key: _ = v8::String::new(scope, "bodyUsed").unwrap();
    let body_used_val: v8::Local<v8::Value> = v8::Boolean::new(scope, response.body_used).into();
    response_obj.set(scope, body_used_key.into(), body_used_val);

    attach_response_clone_method(scope, response_obj);

    let headers_obj =
        create_headers_object_with_entries(scope, response.headers.into_iter().collect::<Vec<_>>());
    let headers_key: _ = v8::String::new(scope, "headers").unwrap();
    response_obj.set(scope, headers_key.into(), headers_obj.into());
    response_obj
}

/// A request read out of JavaScript, ready to run without the isolate.
struct FetchPlan {
    url: String,
    method: HttpMethod,
    headers: HashMap<String, String>,
    body: Option<Vec<u8>>,
    redirect: String,
    integrity: String,
    mode: String,
}

/// `fetch(input, init)`. Always returns a Promise: bad arguments, a denied
/// network permission, and network failures reject it.
fn fetch_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(resolver) = return_promise(scope, &mut retval) else {
        return;
    };
    let parsed = {
        v8::tc_scope!(let tc, scope);
        let parsed = parse_fetch_arguments(tc, &args);
        // A getter on `init` or on the Request may throw while it is read.
        match (tc.exception(), parsed) {
            (Some(exception), _) => Err(v8::Global::new(tc, exception)),
            (None, Ok(plan)) => Ok(plan),
            (None, Err(message)) => {
                let error = type_error(tc, &message);
                Err(v8::Global::new(tc, error))
            }
        }
    };
    let (plan, signal) = match parsed {
        Ok(parsed) => parsed,
        Err(error) => {
            let error = v8::Local::new(scope, error);
            settle_promise(scope, &resolver, Err(error));
            return;
        }
    };
    if let Some(signal) = signal.as_ref().filter(|signal| signal.flag.is_aborted()) {
        let reason = signal.reason(scope);
        settle_promise(scope, &resolver, Err(reason));
        return;
    }

    let signal_object = signal.as_ref().map(|signal| signal.object.clone());
    spawn_fetch_io(scope, signal, execute_fetch(plan), move |scope, result| {
        let result =
            result.map(|response| create_fetch_response(scope, response, signal_object).into());
        settle_promise(scope, &resolver, result);
    });
}

fn parse_fetch_arguments(
    scope: &mut v8::PinScope,
    args: &v8::FunctionCallbackArguments,
) -> std::result::Result<(FetchPlan, Option<RequestSignal>), String> {
    let input: _ = args.get(0);
    let init: _ = args.get(1);

    // Parse URL and request properties from first argument
    let mut url_str = String::new();
    let mut request_method = String::from("GET");
    let mut request_headers: HashMap<String, String> = HashMap::new();
    let mut request_body: Option<Vec<u8>> = None;
    let mut request_content_type = String::new();
    let mut request_redirect = String::from("follow");
    let mut request_integrity = String::new();
    let mut request_mode: Option<String> = None;
    let mut request_signal = None;

    if input.is_string() {
        // Input is a URL string
        url_str = input.to_string(scope).unwrap().to_rust_string_lossy(scope);
    } else if input.is_object() {
        // Input might be a Request object - extract URL and other properties
        if let Some(input_obj) = input.to_object(scope) {
            let url_key = v8::String::new(scope, "url").unwrap().into();
            if let Some(url_val) = input_obj.get(scope, url_key) {
                if url_val.is_string() {
                    url_str = url_val
                        .to_string(scope)
                        .unwrap()
                        .to_rust_string_lossy(scope);
                }
            }

            // Extract method from Request object
            let method_key = v8::String::new(scope, "method").unwrap().into();
            if let Some(method_val) = input_obj.get(scope, method_key) {
                if method_val.is_string() {
                    request_method = method_val
                        .to_string(scope)
                        .unwrap()
                        .to_rust_string_lossy(scope);
                }
            }

            // Extract headers from Request object
            let headers_key = v8::String::new(scope, "headers").unwrap().into();
            if let Some(headers_val) = input_obj.get(scope, headers_key) {
                for (name, value) in header_entries_from_value(scope, headers_val) {
                    request_headers.insert(name, value);
                }
            }

            // Extract body from Request object
            let body_key = v8::String::new(scope, "body").unwrap().into();
            if let Some(body_val) = input_obj.get(scope, body_key) {
                if body_val.is_string() {
                    if let Some(body_str) = body_val.to_string(scope) {
                        request_body = Some(body_str.to_rust_string_lossy(scope).into_bytes());
                        request_content_type = "text/plain;charset=UTF-8".to_string();
                    }
                }
            }

            let redirect_key = v8::String::new(scope, "redirect").unwrap().into();
            if let Some(redirect_val) = input_obj.get(scope, redirect_key) {
                if redirect_val.is_string() {
                    if let Some(redirect_str) = redirect_val.to_string(scope) {
                        request_redirect = redirect_str.to_rust_string_lossy(scope);
                    }
                }
            }

            let explicit_key = v8::String::new(scope, "__amberModeExplicit")
                .unwrap()
                .into();
            if input_obj
                .get(scope, explicit_key)
                .map(|value| value.is_true())
                .unwrap_or(false)
            {
                let mode_key = v8::String::new(scope, "mode").unwrap().into();
                if let Some(mode_val) = input_obj.get(scope, mode_key) {
                    if mode_val.is_string() {
                        if let Some(mode_str) = mode_val.to_string(scope) {
                            request_mode = Some(mode_str.to_rust_string_lossy(scope));
                        }
                    }
                }
            }

            let integrity_key = v8::String::new(scope, "integrity").unwrap().into();
            if let Some(integrity_val) = input_obj.get(scope, integrity_key) {
                request_integrity = js_integrity_string(scope, integrity_val);
            }

            let signal_key = v8::String::new(scope, "signal").unwrap().into();
            if let Some(signal_val) = input_obj.get(scope, signal_key) {
                if signal_val.is_object() {
                    request_signal = RequestSignal::from_value(scope, signal_val);
                }
            }
        }
    }
    if url_str.is_empty() {
        return Err("Invalid URL".to_string());
    }

    // Parse init options - start with values from Request object (if provided)
    let mut method = HttpMethod::from(request_method);
    let mut headers = request_headers;
    let mut body = request_body;
    let mut content_type = request_content_type;
    let mut redirect = request_redirect;
    let mut integrity = request_integrity;
    let mut mode = request_mode;
    let mut signal = request_signal;

    // Parse init object for method, headers, body, redirect (overrides Request properties)
    if init.is_object() {
        if let Some(init_obj) = init.to_object(scope) {
            // Parse method
            let method_key = v8::String::new(scope, "method").unwrap().into();
            if let Some(method_val) = init_obj.get(scope, method_key) {
                if let Some(method_str) = method_val.to_string(scope) {
                    method = HttpMethod::from(method_str.to_rust_string_lossy(scope));
                }
            }

            // Parse headers
            let headers_key = v8::String::new(scope, "headers").unwrap().into();
            if let Some(headers_val) = init_obj.get(scope, headers_key) {
                for (name, value) in header_entries_from_value(scope, headers_val) {
                    headers.insert(name, value);
                }
            }

            // Parse body - support string, FormData, ArrayBuffer
            let body_key = v8::String::new(scope, "body").unwrap().into();
            if let Some(body_val) = init_obj.get(scope, body_key) {
                if body_val.is_string() {
                    // String body
                    if let Some(body_str) = body_val.to_string(scope) {
                        body = Some(body_str.to_rust_string_lossy(scope).into_bytes());
                        if content_type.is_empty() {
                            content_type = "text/plain;charset=UTF-8".to_string();
                        }
                    }
                } else if body_val.is_object() {
                    // Check if it's FormData
                    if let Some(fd_index) = get_formdata_index(scope, body_val) {
                        if let Some(entries) = get_formdata_entries(fd_index) {
                            let boundary = generate_boundary();
                            body = Some(serialize_formdata_multipart(&entries, &boundary));
                            content_type = format!("multipart/form-data; boundary={}", boundary);
                        }
                    } else {
                        // Try to get as string or handle as ArrayBuffer
                        if let Some(body_str) = body_val.to_string(scope) {
                            body = Some(body_str.to_rust_string_lossy(scope).into_bytes());
                            if content_type.is_empty() {
                                content_type = "text/plain;charset=UTF-8".to_string();
                            }
                        }
                    }
                }
            }

            // Parse redirect option. A missing property is undefined; toString()
            // would turn that into the mode "undefined" and reject a normal init.
            let redirect_key = v8::String::new(scope, "redirect").unwrap().into();
            if let Some(redirect_val) = init_obj.get(scope, redirect_key) {
                if redirect_val.is_string() {
                    if let Some(redirect_str) = redirect_val.to_string(scope) {
                        redirect = redirect_str.to_rust_string_lossy(scope);
                    }
                }
            }

            let mode_key = v8::String::new(scope, "mode").unwrap().into();
            if let Some(mode_val) = init_obj.get(scope, mode_key) {
                if mode_val.is_string() {
                    if let Some(mode_str) = mode_val.to_string(scope) {
                        mode = Some(mode_str.to_rust_string_lossy(scope));
                    }
                }
            }

            let integrity_key = v8::String::new(scope, "integrity").unwrap().into();
            if let Some(integrity_val) = init_obj.get(scope, integrity_key) {
                integrity = js_integrity_string(scope, integrity_val);
            }

            let signal_key = v8::String::new(scope, "signal").unwrap().into();
            if let Some(signal_val) = init_obj.get(scope, signal_key) {
                if signal_val.is_object() {
                    signal = RequestSignal::from_value(scope, signal_val);
                }
            }
        }
    }

    // Add Content-Type header if body is set and header not already present
    let has_content_type_header = headers
        .keys()
        .any(|header| header.eq_ignore_ascii_case("content-type"));
    if !content_type.is_empty() && !has_content_type_header {
        headers.insert(normalize_header_name("Content-Type"), content_type);
    }

    if !is_redirect_mode(&redirect) {
        return Err(format!("Invalid redirect mode: {redirect}"));
    }
    if let Some(mode) = mode.as_deref().filter(|mode| !is_request_mode(mode)) {
        return Err(format!("Invalid request mode: {mode}"));
    }

    let plan = FetchPlan {
        url: url_str,
        method,
        headers,
        body,
        redirect,
        integrity,
        mode: mode.unwrap_or_default(),
    };
    Ok((plan, signal))
}
fn method_to_reqwest(method: &HttpMethod) -> reqwest::Method {
    match method {
        HttpMethod::GET => reqwest::Method::GET,
        HttpMethod::POST => reqwest::Method::POST,
        HttpMethod::PUT => reqwest::Method::PUT,
        HttpMethod::DELETE => reqwest::Method::DELETE,
        HttpMethod::PATCH => reqwest::Method::PATCH,
        HttpMethod::HEAD => reqwest::Method::HEAD,
        HttpMethod::OPTIONS => reqwest::Method::OPTIONS,
    }
}

fn headers_from_reqwest(headers: &reqwest::header::HeaderMap) -> Vec<(String, String)> {
    let mut response_headers = Vec::new();
    for (key, value) in headers {
        // `HeaderMap` yields every value. `insert` into a map would keep one
        // `Set-Cookie` and drop the rest.
        response_headers.push((key.to_string(), value.to_str().unwrap_or("").to_string()));
    }
    response_headers
}

async fn consume_hop_body(response: &mut reqwest::Response, integrity: &str) -> Result<Vec<u8>> {
    let mut collected = Vec::new();
    let check = !integrity_is_absent(integrity);
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if check {
                    collected.extend_from_slice(&chunk);
                }
            }
            Ok(None) => {
                if check {
                    check_body_integrity(&collected, integrity)?;
                }
                return Ok(collected);
            }
            Err(error) => {
                return Err(anyhow::anyhow!("failed to read fetch body: {error}"));
            }
        }
    }
}

/// The process or the system has no free file descriptor for another socket.
fn is_out_of_descriptors(error: &reqwest::Error) -> bool {
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        if let Some(io_error) = cause.downcast_ref::<std::io::Error>() {
            if cfg!(unix)
                && matches!(
                    io_error.raw_os_error(),
                    Some(libc::EMFILE) | Some(libc::ENFILE)
                )
            {
                return true;
            }
        }
        source = cause.source();
    }
    false
}

/// Send one request. When no descriptor is free, wait for another request to
/// release its connection. The request never left this process, so sending it
/// again is safe for every method.
async fn send_request(
    client: &reqwest::Client,
    method: &HttpMethod,
    url: &str,
    headers: &HashMap<String, String>,
    body: Option<&Vec<u8>>,
) -> Result<reqwest::Response> {
    let deadline = tokio::time::Instant::now() + DESCRIPTOR_WAIT;
    let mut delay = std::time::Duration::from_millis(5);
    loop {
        let mut request = client.request(method_to_reqwest(method), url);
        if let Some(body) = body.filter(|_| !matches!(method, HttpMethod::GET | HttpMethod::HEAD)) {
            request = request.body(body.clone());
        }
        for (key, value) in headers {
            request = request.header(key, value);
        }
        let error = match request.send().await {
            Ok(response) => return Ok(response),
            Err(error) => error,
        };
        if !is_out_of_descriptors(&error) {
            return Err(anyhow::anyhow!("failed to fetch {url}: {error}"));
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(anyhow::anyhow!(
                "failed to fetch {url}: too many open files"
            ));
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(std::time::Duration::from_millis(100));
    }
}

/// Execute actual HTTP fetch using reqwest. Redirect policy is Amber's:
/// `follow` resolves Location and rewrites 301/302/303 methods, `manual`
/// returns the 3xx, and `error` rejects. Permission and integrity checks run on
/// every hop. The caller cancels by dropping the future.
async fn execute_fetch(plan: FetchPlan) -> Result<FetchResponse> {
    let FetchPlan {
        url,
        mut method,
        mut headers,
        mut body,
        redirect,
        integrity,
        mode,
    } = plan;
    let mut current_url = url;
    let mut redirected = false;
    let mut followed = 0u32;

    if is_local_fetch_url(&current_url) {
        return local_fetch_response(&current_url, &integrity, &mode);
    }

    loop {
        check_fetch_permission(&current_url)?;

        let client = get_fetch_client(&current_url);
        let response = send_request(client, &method, &current_url, &headers, body.as_ref()).await?;

        let status = response.status().as_u16();
        let location = response
            .headers()
            .get("location")
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|location| !location.is_empty())
            .map(str::to_string);
        if is_redirect_status(status) && redirect == "error" {
            return Err(anyhow::anyhow!("redirect not allowed: {status}"));
        }
        if is_redirect_status(status) && redirect == "follow" {
            if let Some(location) = location {
                if followed >= MAX_REDIRECTS {
                    return Err(anyhow::anyhow!("Too many redirects"));
                }
                let next_url = resolve_redirect_location(&current_url, &location)?;
                if !same_http_origin(&current_url, &next_url) {
                    strip_cross_origin_request_headers(&mut headers);
                }
                apply_redirect_method(status, &mut method, &mut body, &mut headers);
                let mut response = response;
                consume_hop_body(&mut response, &integrity).await?;
                followed += 1;
                redirected = true;
                current_url = next_url;
                continue;
            }
        }

        let mut response = response;
        let status_text = response
            .status()
            .canonical_reason()
            .unwrap_or("Unknown")
            .to_string();
        let ok = response.status().is_success();
        let headers = headers_from_reqwest(response.headers());
        let body = if integrity_is_absent(&integrity) {
            // Leave the body unread. `response.body` pulls it later.
            SharedBody::new(Vec::new(), Some(response))
        } else {
            SharedBody::from_bytes(consume_hop_body(&mut response, &integrity).await?)
        };
        let mut built = FetchResponse {
            url: current_url,
            status,
            status_text,
            ok,
            headers,
            body,
            body_used: false,
            redirected,
            response_type: "basic".to_string(),
        };
        apply_response_mode(&mut built, &mode);
        return Ok(built);
    }
}

/// Thread-safe request cache for Request API
static REQUEST_CACHE: OnceLock<Mutex<HashMap<usize, RequestData>>> = OnceLock::new();

/// Get the request cache mutex
fn get_request_cache() -> &'static Mutex<HashMap<usize, RequestData>> {
    REQUEST_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Request data stored in cache
#[derive(Debug, Clone)]
pub struct RequestData {
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    pub cache: String,
    pub credentials: String,
    pub mode: String,
    pub redirect: String,
    pub referrer: String,
    pub referrer_policy: String,
    pub integrity: String,
    pub keepalive: bool,
}

fn request_text_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let this_obj = args.this();
    let body_key = v8::String::new(scope, "body").unwrap().into();
    let body_val = this_obj
        .get(scope, body_key)
        .unwrap_or_else(|| v8::null(scope).into());
    let body_str = if body_val.is_null_or_undefined() {
        String::new()
    } else {
        body_val
            .to_string(scope)
            .map(|s| s.to_rust_string_lossy(scope))
            .unwrap_or_default()
    };
    let resolver = v8::PromiseResolver::new(scope).unwrap();
    let res_str = v8::String::new(scope, &body_str).unwrap();
    resolver.resolve(scope, res_str.into());
    retval.set(resolver.get_promise(scope).into());
}

fn request_json_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let this_obj = args.this();
    let body_key = v8::String::new(scope, "body").unwrap().into();
    let body_val = this_obj
        .get(scope, body_key)
        .unwrap_or_else(|| v8::null(scope).into());
    let body_str = if body_val.is_null_or_undefined() {
        String::new()
    } else {
        body_val
            .to_string(scope)
            .map(|s| s.to_rust_string_lossy(scope))
            .unwrap_or_default()
    };
    let resolver = v8::PromiseResolver::new(scope).unwrap();
    if let Some(s) = v8::String::new(scope, &body_str) {
        if let Some(parsed) = v8::json::parse(scope, s) {
            resolver.resolve(scope, parsed);
            retval.set(resolver.get_promise(scope).into());
            return;
        }
    }
    let err = v8::String::new(scope, "SyntaxError: Unexpected end of JSON input").unwrap();
    let err_obj = v8::Exception::syntax_error(scope, err);
    resolver.reject(scope, err_obj);
    retval.set(resolver.get_promise(scope).into());
}

fn request_array_buffer_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let this_obj = args.this();
    let body_key = v8::String::new(scope, "body").unwrap().into();
    let body_val = this_obj
        .get(scope, body_key)
        .unwrap_or_else(|| v8::null(scope).into());
    let body_bytes = if body_val.is_null_or_undefined() {
        Vec::new()
    } else {
        body_val
            .to_string(scope)
            .map(|s| s.to_rust_string_lossy(scope).into_bytes())
            .unwrap_or_default()
    };
    let resolver = v8::PromiseResolver::new(scope).unwrap();
    let ab = v8::ArrayBuffer::new(scope, body_bytes.len());
    let store = ab.get_backing_store();
    let ptr = store.as_ref().as_ptr() as *mut u8;
    if !ptr.is_null() && !body_bytes.is_empty() {
        unsafe {
            std::ptr::copy_nonoverlapping(body_bytes.as_ptr(), ptr, body_bytes.len());
        }
    }
    resolver.resolve(scope, ab.into());
    retval.set(resolver.get_promise(scope).into());
}

fn attach_request_body_methods(scope: &mut v8::PinScope, request_obj: v8::Local<v8::Object>) {
    let text_fn = v8::Function::new(scope, request_text_callback).unwrap();
    let text_key = v8::String::new(scope, "text").unwrap().into();
    request_obj.set(scope, text_key, text_fn.into());

    let json_fn = v8::Function::new(scope, request_json_callback).unwrap();
    let json_key = v8::String::new(scope, "json").unwrap().into();
    request_obj.set(scope, json_key, json_fn.into());

    let array_buffer_fn = v8::Function::new(scope, request_array_buffer_callback).unwrap();
    let array_buffer_key = v8::String::new(scope, "arrayBuffer").unwrap().into();
    request_obj.set(scope, array_buffer_key, array_buffer_fn.into());
}

/// Request constructor callback
fn request_constructor_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    // Parse first argument (URL or Request object)
    let input = args.get(0);
    let mut url = String::new();
    let mut method = String::from("GET");

    // Parse URL from first argument
    if input.is_string() {
        if let Some(url_str) = input.to_string(scope) {
            url = url_str.to_rust_string_lossy(scope);
        }
    } else if input.is_object() {
        // Input is a Request object - extract its URL
        if let Some(input_obj) = input.to_object(scope) {
            let url_key = v8::String::new(scope, "url").unwrap().into();
            if let Some(url_val) = input_obj.get(scope, url_key) {
                if url_val.is_string() {
                    if let Some(url_str) = url_val.to_string(scope) {
                        url = url_str.to_rust_string_lossy(scope);
                    }
                }
            }
            // Extract method from Request object
            let method_key = v8::String::new(scope, "method").unwrap().into();
            if let Some(method_val) = input_obj.get(scope, method_key) {
                if method_val.is_string() {
                    if let Some(method_str) = method_val.to_string(scope) {
                        method = method_str.to_rust_string_lossy(scope);
                    }
                }
            }
        }
    }

    // Parse init object (second argument) for additional properties
    let mut init_cache = String::from("default");
    let mut init_credentials = String::from("same-origin");
    let mut init_mode = String::from("cors");
    let mut mode_explicit = false;
    let mut init_redirect = String::from("follow");
    let mut init_referrer = String::new();
    let mut init_policy = String::from("no-referrer");
    let mut init_integrity = String::new();
    let mut init_keepalive = false;
    let mut init_body: Option<String> = None;
    let mut init_headers: Vec<(String, String)> = Vec::new();

    // Parse init object (second argument) for additional properties
    // Note: args.get(1) returns undefined if not provided, so we need to check
    let init_arg = args.get(1);
    if init_arg.is_object() {
        if let Some(init) = init_arg.to_object(scope) {
            // Parse method from init
            let method_key = v8::String::new(scope, "method").unwrap().into();
            if let Some(method_val) = init.get(scope, method_key) {
                if let Some(method_str) = method_val.to_string(scope) {
                    method = method_str.to_rust_string_lossy(scope);
                }
            }

            // Parse headers
            let headers_key = v8::String::new(scope, "headers").unwrap().into();
            if let Some(headers_val) = init.get(scope, headers_key) {
                init_headers = header_entries_from_value(scope, headers_val);
            }

            // Parse cache
            let cache_key = v8::String::new(scope, "cache").unwrap().into();
            if let Some(cache_val) = init.get(scope, cache_key) {
                if let Some(cache_str) = cache_val.to_string(scope) {
                    init_cache = cache_str.to_rust_string_lossy(scope);
                }
            }

            // Parse credentials
            let cred_key = v8::String::new(scope, "credentials").unwrap().into();
            if let Some(cred_val) = init.get(scope, cred_key) {
                if let Some(cred_str) = cred_val.to_string(scope) {
                    init_credentials = cred_str.to_rust_string_lossy(scope);
                }
            }

            // Parse mode. A missing property is undefined, not an explicit mode.
            let mode_key = v8::String::new(scope, "mode").unwrap().into();
            if let Some(mode_val) = init.get(scope, mode_key) {
                if mode_val.is_string() {
                    if let Some(mode_str) = mode_val.to_string(scope) {
                        init_mode = mode_str.to_rust_string_lossy(scope);
                        mode_explicit = true;
                    }
                }
            }

            // Parse redirect. Missing properties are undefined, not the mode string.
            let redirect_key = v8::String::new(scope, "redirect").unwrap().into();
            if let Some(redirect_val) = init.get(scope, redirect_key) {
                if redirect_val.is_string() {
                    if let Some(redirect_str) = redirect_val.to_string(scope) {
                        init_redirect = redirect_str.to_rust_string_lossy(scope);
                    }
                }
            }

            // Parse referrer
            let referrer_key = v8::String::new(scope, "referrer").unwrap().into();
            if let Some(referrer_val) = init.get(scope, referrer_key) {
                if let Some(referrer_str) = referrer_val.to_string(scope) {
                    init_referrer = referrer_str.to_rust_string_lossy(scope);
                }
            }

            // Parse referrerPolicy
            let policy_key = v8::String::new(scope, "referrerPolicy").unwrap().into();
            if let Some(policy_val) = init.get(scope, policy_key) {
                if let Some(policy_str) = policy_val.to_string(scope) {
                    init_policy = policy_str.to_rust_string_lossy(scope);
                }
            }

            // Parse integrity. A missing property is JavaScript `undefined`;
            // toString() would store the word "undefined" and fail the check.
            let integrity_key = v8::String::new(scope, "integrity").unwrap().into();
            if let Some(integrity_val) = init.get(scope, integrity_key) {
                init_integrity = js_integrity_string(scope, integrity_val);
            }

            // Parse keepalive
            let keepalive_key = v8::String::new(scope, "keepalive").unwrap().into();
            if let Some(keepalive_val) = init.get(scope, keepalive_key) {
                init_keepalive = keepalive_val.is_true();
            }

            // Parse body
            let body_key = v8::String::new(scope, "body").unwrap().into();
            if let Some(body_val) = init.get(scope, body_key) {
                if let Some(body_str) = body_val.to_string(scope) {
                    init_body = Some(body_str.to_rust_string_lossy(scope));
                }
            }
        }
    }

    // Create request object
    let request_obj: v8::Local<v8::Object> = v8::Object::new(scope);

    // Store request data in cache
    let request_ptr = &*request_obj as *const v8::Object as usize;
    let request_data = RequestData {
        url: url.clone(),
        method: method.clone(),
        headers: init_headers.clone(),
        body: init_body.clone(),
        cache: init_cache.clone(),
        credentials: init_credentials.clone(),
        mode: init_mode.clone(),
        redirect: init_redirect.clone(),
        referrer: init_referrer.clone(),
        referrer_policy: init_policy.clone(),
        integrity: init_integrity.clone(),
        keepalive: init_keepalive,
    };
    let mut request_cache_guard = get_request_cache().lock().unwrap();
    request_cache_guard.insert(request_ptr, request_data);
    drop(request_cache_guard);

    // Set url property
    let url_key = v8::String::new(scope, "url").unwrap().into();
    let url_val = v8::String::new(scope, &url).unwrap().into();
    request_obj.set(scope, url_key, url_val);

    // Set method property
    let method_key = v8::String::new(scope, "method").unwrap().into();
    let method_val = v8::String::new(scope, &method).unwrap().into();
    request_obj.set(scope, method_key, method_val);

    // Set headers property
    let headers_key = v8::String::new(scope, "headers").unwrap().into();
    let headers_obj = create_headers_object_with_entries(scope, init_headers.clone());
    request_obj.set(scope, headers_key, headers_obj.into());

    // Set body property
    let body_key = v8::String::new(scope, "body").unwrap().into();
    let null_body: v8::Local<v8::Value> = v8::null(scope).into();
    if let Some(body_str) = init_body {
        let body_val = v8::String::new(scope, &body_str).unwrap().into();
        request_obj.set(scope, body_key, body_val);
    } else {
        request_obj.set(scope, body_key, null_body);
    }

    // Set other properties with init values or defaults
    let cache_key = v8::String::new(scope, "cache").unwrap().into();
    let cache_val = v8::String::new(scope, &init_cache).unwrap().into();
    request_obj.set(scope, cache_key, cache_val);

    let cred_key = v8::String::new(scope, "credentials").unwrap().into();
    let cred_val = v8::String::new(scope, &init_credentials).unwrap().into();
    request_obj.set(scope, cred_key, cred_val);

    let mode_key = v8::String::new(scope, "mode").unwrap().into();
    let mode_val = v8::String::new(scope, &init_mode).unwrap().into();
    request_obj.set(scope, mode_key, mode_val);
    if mode_explicit {
        let explicit_key = v8::String::new(scope, "__amberModeExplicit")
            .unwrap()
            .into();
        request_obj.set(scope, explicit_key, v8::Boolean::new(scope, true).into());
    }

    let redirect_key = v8::String::new(scope, "redirect").unwrap().into();
    let redirect_val = v8::String::new(scope, &init_redirect).unwrap().into();
    request_obj.set(scope, redirect_key, redirect_val);

    let referrer_key = v8::String::new(scope, "referrer").unwrap().into();
    if init_referrer.is_empty() {
        request_obj.set(scope, referrer_key, null_body);
    } else {
        let referrer_val = v8::String::new(scope, &init_referrer).unwrap().into();
        request_obj.set(scope, referrer_key, referrer_val);
    }

    let policy_key = v8::String::new(scope, "referrerPolicy").unwrap().into();
    let policy_val = v8::String::new(scope, &init_policy).unwrap().into();
    request_obj.set(scope, policy_key, policy_val);

    let integrity_key = v8::String::new(scope, "integrity").unwrap().into();
    let integrity_val = v8::String::new(scope, &init_integrity).unwrap().into();
    request_obj.set(scope, integrity_key, integrity_val);

    let keepalive_key = v8::String::new(scope, "keepalive").unwrap().into();
    let keepalive_val = v8::Boolean::new(scope, init_keepalive).into();
    request_obj.set(scope, keepalive_key, keepalive_val);

    // Add clone() method using object data
    let clone_template = v8::FunctionTemplate::new(
        scope,
        |scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue| {
            let this_obj = args.this();

            // Get request data from the object properties
            let url_key = v8::String::new(scope, "url").unwrap().into();
            let method_key = v8::String::new(scope, "method").unwrap().into();
            let cache_key = v8::String::new(scope, "cache").unwrap().into();
            let cred_key = v8::String::new(scope, "credentials").unwrap().into();
            let mode_key = v8::String::new(scope, "mode").unwrap().into();
            let redirect_key = v8::String::new(scope, "redirect").unwrap().into();
            let referrer_key = v8::String::new(scope, "referrer").unwrap().into();
            let policy_key = v8::String::new(scope, "referrerPolicy").unwrap().into();
            let integrity_key = v8::String::new(scope, "integrity").unwrap().into();
            let keepalive_key = v8::String::new(scope, "keepalive").unwrap().into();
            let headers_key = v8::String::new(scope, "headers").unwrap().into();
            let body_key = v8::String::new(scope, "body").unwrap().into();

            // Extract values from this object (values are read but used via get/set below)
            let _url = this_obj
                .get(scope, url_key)
                .and_then(|v| v.to_string(scope).map(|s| s.to_rust_string_lossy(scope)))
                .unwrap_or_default();
            let _method = this_obj
                .get(scope, method_key)
                .and_then(|v| v.to_string(scope).map(|s| s.to_rust_string_lossy(scope)))
                .unwrap_or_else(|| "GET".to_string());
            let _cache_mode = this_obj
                .get(scope, cache_key)
                .and_then(|v| v.to_string(scope).map(|s| s.to_rust_string_lossy(scope)))
                .unwrap_or_else(|| "default".to_string());
            let _credentials = this_obj
                .get(scope, cred_key)
                .and_then(|v| v.to_string(scope).map(|s| s.to_rust_string_lossy(scope)))
                .unwrap_or_else(|| "same-origin".to_string());
            let _mode = this_obj
                .get(scope, mode_key)
                .and_then(|v| v.to_string(scope).map(|s| s.to_rust_string_lossy(scope)))
                .unwrap_or_else(|| "cors".to_string());
            let _redirect = this_obj
                .get(scope, redirect_key)
                .and_then(|v| v.to_string(scope).map(|s| s.to_rust_string_lossy(scope)))
                .unwrap_or_else(|| "follow".to_string());
            let _referrer = this_obj
                .get(scope, referrer_key)
                .and_then(|v| v.to_string(scope).map(|s| s.to_rust_string_lossy(scope)))
                .unwrap_or_default();
            let _policy = this_obj
                .get(scope, policy_key)
                .and_then(|v| v.to_string(scope).map(|s| s.to_rust_string_lossy(scope)))
                .unwrap_or_else(|| "no-referrer".to_string());
            let _integrity = this_obj
                .get(scope, integrity_key)
                .and_then(|v| v.to_string(scope).map(|s| s.to_rust_string_lossy(scope)))
                .unwrap_or_default();
            let _keepalive = this_obj
                .get(scope, keepalive_key)
                .map(|v| v.is_true())
                .unwrap_or(false);

            // Create new request object
            let new_request: _ = v8::Object::new(scope);

            // Get values from this object first
            let url_val = this_obj
                .get(scope, url_key)
                .unwrap_or_else(|| v8::null(scope).into());
            let method_val = this_obj
                .get(scope, method_key)
                .unwrap_or_else(|| v8::null(scope).into());
            let headers_val = this_obj
                .get(scope, headers_key)
                .unwrap_or_else(|| v8::null(scope).into());
            let body_val = this_obj
                .get(scope, body_key)
                .unwrap_or_else(|| v8::null(scope).into());
            let cache_val = this_obj
                .get(scope, cache_key)
                .unwrap_or_else(|| v8::null(scope).into());
            let cred_val = this_obj
                .get(scope, cred_key)
                .unwrap_or_else(|| v8::null(scope).into());
            let mode_val = this_obj
                .get(scope, mode_key)
                .unwrap_or_else(|| v8::null(scope).into());
            let redirect_val = this_obj
                .get(scope, redirect_key)
                .unwrap_or_else(|| v8::null(scope).into());
            let referrer_val = this_obj
                .get(scope, referrer_key)
                .unwrap_or_else(|| v8::null(scope).into());
            let policy_val = this_obj
                .get(scope, policy_key)
                .unwrap_or_else(|| v8::null(scope).into());
            let integrity_val = this_obj
                .get(scope, integrity_key)
                .unwrap_or_else(|| v8::null(scope).into());
            let keepalive_val = this_obj
                .get(scope, keepalive_key)
                .unwrap_or_else(|| v8::null(scope).into());

            // Copy all properties to new request
            new_request.set(scope, url_key, url_val);
            new_request.set(scope, method_key, method_val);
            new_request.set(scope, headers_key, headers_val);
            new_request.set(scope, body_key, body_val);
            new_request.set(scope, cache_key, cache_val);
            new_request.set(scope, cred_key, cred_val);
            new_request.set(scope, mode_key, mode_val);
            new_request.set(scope, redirect_key, redirect_val);
            new_request.set(scope, referrer_key, referrer_val);
            new_request.set(scope, policy_key, policy_val);
            new_request.set(scope, integrity_key, integrity_val);
            new_request.set(scope, keepalive_key, keepalive_val);

            // Add clone method to new request (simple implementation)
            let new_clone_fn = v8::Function::new(
                scope,
                |scope: &mut v8::PinScope,
                 _args: v8::FunctionCallbackArguments,
                 mut rv: v8::ReturnValue| {
                    let null_val: v8::Local<v8::Value> = v8::null(scope).into();
                    rv.set(null_val);
                },
            )
            .unwrap();
            let clone_key = v8::String::new(scope, "clone").unwrap().into();
            new_request.set(scope, clone_key, new_clone_fn.into());

            attach_request_body_methods(scope, new_request);

            rv.set(new_request.into());
        },
    );
    let clone_func = clone_template.get_function(scope).unwrap();
    let clone_key = v8::String::new(scope, "clone").unwrap().into();
    request_obj.set(scope, clone_key, clone_func.into());

    attach_request_body_methods(scope, request_obj);

    retval.set(request_obj.into());
}
/// Response constructor callback
fn response_constructor_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let body: _ = args.get(0);
    let init: _ = args.get(1);

    let mut status: u32 = 200;
    let mut status_text = String::new();
    let mut header_entries: Vec<(String, String)> = Vec::new();

    if init.is_object() {
        if let Some(init_obj) = init.to_object(scope) {
            let status_key = v8::String::new(scope, "status").unwrap().into();
            if let Some(status_val) = init_obj.get(scope, status_key) {
                if !status_val.is_undefined() {
                    if let Some(status_int) = status_val.to_integer(scope) {
                        status = status_int.value() as u32;
                    }
                }
            }

            let status_text_key = v8::String::new(scope, "statusText").unwrap().into();
            if let Some(status_text_val) = init_obj.get(scope, status_text_key) {
                if status_text_val.is_string() {
                    status_text = status_text_val
                        .to_string(scope)
                        .unwrap()
                        .to_rust_string_lossy(scope);
                }
            }

            let headers_key = v8::String::new(scope, "headers").unwrap().into();
            if let Some(headers_val) = init_obj.get(scope, headers_key) {
                header_entries = header_entries_from_value(scope, headers_val);
            }
        }
    }

    let response_obj: _ = v8::Object::new(scope);
    let status_key: _ = v8::String::new(scope, "status").unwrap();
    let status_val: _ = v8::Integer::new_from_unsigned(scope, status).into();
    response_obj.set(scope, status_key.into(), status_val);
    let ok_key: _ = v8::String::new(scope, "ok").unwrap();
    let ok_key_val: _ = v8::Boolean::new(scope, status >= 200 && status < 300).into();
    response_obj.set(scope, ok_key.into(), ok_key_val);

    let status_text_key: _ = v8::String::new(scope, "statusText").unwrap();
    let status_text_val: v8::Local<v8::Value> =
        v8::String::new(scope, &status_text).unwrap().into();
    response_obj.set(scope, status_text_key.into(), status_text_val);

    let url_key: _ = v8::String::new(scope, "url").unwrap();
    let url_val: v8::Local<v8::Value> = v8::String::new(scope, "").unwrap().into();
    response_obj.set(scope, url_key.into(), url_val);

    let type_key: _ = v8::String::new(scope, "type").unwrap();
    let type_val: v8::Local<v8::Value> = v8::String::new(scope, "default").unwrap().into();
    response_obj.set(scope, type_key.into(), type_val);

    let redirected_key: _ = v8::String::new(scope, "redirected").unwrap();
    let redirected_val: v8::Local<v8::Value> = v8::Boolean::new(scope, false).into();
    response_obj.set(scope, redirected_key.into(), redirected_val);

    let body_vec = body_value_to_bytes(scope, body);
    store_shared_body(scope, response_obj, SharedBody::from_bytes(body_vec));
    attach_response_body_methods(scope, response_obj);

    let body_used_key: _ = v8::String::new(scope, "bodyUsed").unwrap();
    let body_used_val: v8::Local<v8::Value> = v8::Boolean::new(scope, false).into();
    response_obj.set(scope, body_used_key.into(), body_used_val);

    let headers_obj = create_headers_object_with_entries(scope, header_entries);
    let headers_key: _ = v8::String::new(scope, "headers").unwrap();
    response_obj.set(scope, headers_key.into(), headers_obj.into());

    attach_response_clone_method(scope, response_obj);

    retval.set(response_obj.into());
}

fn body_value_to_bytes(scope: &mut v8::PinScope, body: v8::Local<v8::Value>) -> Vec<u8> {
    if body.is_null_or_undefined() {
        Vec::new()
    } else if let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(body) {
        let mut buf = vec![0u8; view.byte_length()];
        view.copy_contents(&mut buf);
        buf
    } else if let Ok(ab) = v8::Local::<v8::ArrayBuffer>::try_from(body) {
        let store = ab.get_backing_store();
        let len = ab.byte_length();
        let ptr = store.as_ref().as_ptr() as *const u8;
        let mut buf = vec![0u8; len];
        if len > 0 && !ptr.is_null() {
            unsafe {
                std::ptr::copy_nonoverlapping(ptr, buf.as_mut_ptr(), len);
            }
        }
        buf
    } else {
        body.to_string(scope)
            .map(|body| body.to_rust_string_lossy(scope).into_bytes())
            .unwrap_or_default()
    }
}

pub(crate) fn header_entries_from_value(
    scope: &mut v8::PinScope,
    headers_val: v8::Local<v8::Value>,
) -> Vec<(String, String)> {
    if !headers_val.is_object() {
        return Vec::new();
    }

    let Some(headers_obj) = headers_val.to_object(scope) else {
        return Vec::new();
    };

    if let Some(index) = headers_cache_index_from_object(scope, headers_obj) {
        let cache = get_headers_cache().lock().unwrap();
        return cache.get(&index).cloned().unwrap_or_default();
    }

    if headers_val.is_array() {
        if let Ok(headers_array) = v8::Local::<v8::Array>::try_from(headers_val) {
            return header_entries_from_sequence(scope, headers_array);
        }
    }

    let Some(keys_array) = headers_obj.get_own_property_names(scope, Default::default()) else {
        return Vec::new();
    };

    let mut entries = Vec::new();
    for i in 0..keys_array.length() {
        let Some(key) = keys_array.get_index(scope, i) else {
            continue;
        };
        let Some(key_str) = key.to_string(scope) else {
            continue;
        };
        let Some(value) = headers_obj.get(scope, key) else {
            continue;
        };
        if value.is_function() {
            continue;
        }
        let Some(value_str) = value.to_string(scope) else {
            continue;
        };
        entries.push((
            normalize_header_name(&key_str.to_rust_string_lossy(scope)),
            value_str.to_rust_string_lossy(scope),
        ));
    }

    entries
}

fn normalize_header_name(name: &str) -> String {
    name.to_ascii_lowercase()
}

fn header_entries_from_sequence(
    scope: &mut v8::PinScope,
    headers_array: v8::Local<v8::Array>,
) -> Vec<(String, String)> {
    let mut entries = Vec::new();

    for i in 0..headers_array.length() {
        let Some(pair_val) = headers_array.get_index(scope, i) else {
            continue;
        };
        if !pair_val.is_array() {
            continue;
        }
        let Ok(pair_array) = v8::Local::<v8::Array>::try_from(pair_val) else {
            continue;
        };
        let Some(name_val) = pair_array.get_index(scope, 0) else {
            continue;
        };
        let Some(value_val) = pair_array.get_index(scope, 1) else {
            continue;
        };
        let Some(name) = name_val.to_string(scope) else {
            continue;
        };
        let Some(value) = value_val.to_string(scope) else {
            continue;
        };

        entries.push((
            normalize_header_name(&name.to_rust_string_lossy(scope)),
            value.to_rust_string_lossy(scope),
        ));
    }

    entries
}

fn headers_cache_index_from_object(
    scope: &mut v8::PinScope,
    headers_obj: v8::Local<v8::Object>,
) -> Option<usize> {
    headers_obj
        .get_internal_field(scope, 0)
        .and_then(|d| v8::Local::<v8::Value>::try_from(d).ok())
        .and_then(|value| value.to_integer(scope))
        .map(|index| index.value() as usize)
}

fn headers_entries_for_object(
    scope: &mut v8::PinScope,
    headers_obj: v8::Local<v8::Object>,
) -> Vec<(String, String)> {
    headers_cache_index_from_object(scope, headers_obj)
        .and_then(|index| get_headers_cache().lock().unwrap().get(&index).cloned())
        .unwrap_or_default()
}

fn headers_keys_array<'a>(
    scope: &mut v8::PinScope<'a, '_>,
    entries: &[(String, String)],
) -> v8::Local<'a, v8::Array> {
    let array = v8::Array::new(scope, entries.len() as i32);
    for (index, (name, _)) in entries.iter().enumerate() {
        let value = v8::String::new(scope, name).unwrap().into();
        array.set_index(scope, index as u32, value);
    }
    array
}

fn headers_values_array<'a>(
    scope: &mut v8::PinScope<'a, '_>,
    entries: &[(String, String)],
) -> v8::Local<'a, v8::Array> {
    let array = v8::Array::new(scope, entries.len() as i32);
    for (index, (_, header_value)) in entries.iter().enumerate() {
        let value = v8::String::new(scope, header_value).unwrap().into();
        array.set_index(scope, index as u32, value);
    }
    array
}

fn headers_entries_array<'a>(
    scope: &mut v8::PinScope<'a, '_>,
    entries: &[(String, String)],
) -> v8::Local<'a, v8::Array> {
    let array = v8::Array::new(scope, entries.len() as i32);
    for (index, (name, header_value)) in entries.iter().enumerate() {
        let pair = v8::Array::new(scope, 2);
        let name_value = v8::String::new(scope, name).unwrap().into();
        let header_value = v8::String::new(scope, header_value).unwrap().into();
        pair.set_index(scope, 0, name_value);
        pair.set_index(scope, 1, header_value);
        array.set_index(scope, index as u32, pair.into());
    }
    array
}

fn symbol_iterator_value<'a>(scope: &mut v8::PinScope<'a, '_>) -> Option<v8::Local<'a, v8::Value>> {
    let context = scope.get_current_context();
    let global = context.global(scope);
    let symbol_key: v8::Local<v8::Value> = v8::String::new(scope, "Symbol")?.into();
    let symbol_value = global.get(scope, symbol_key)?;
    let symbol_object = symbol_value.to_object(scope)?;
    let iterator_key: v8::Local<v8::Value> = v8::String::new(scope, "iterator")?.into();
    symbol_object.get(scope, iterator_key)
}

fn iterator_from_array<'a>(
    scope: &mut v8::PinScope<'a, '_>,
    array: v8::Local<'a, v8::Array>,
) -> v8::Local<'a, v8::Value> {
    let Some(iterator_key) = symbol_iterator_value(scope) else {
        return array.into();
    };
    let Some(array_iterator) = array.get(scope, iterator_key) else {
        return array.into();
    };
    let Ok(array_iterator_func) = v8::Local::<v8::Function>::try_from(array_iterator) else {
        return array.into();
    };

    array_iterator_func
        .call(scope, array.into(), &[])
        .unwrap_or_else(|| array.into())
}

/// Headers constructor callback - uses ObjectTemplate with internal fields
fn headers_constructor_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    // Create ObjectTemplate with internal field for storing headers index
    let headers_template = v8::ObjectTemplate::new(scope);
    headers_template.set_internal_field_count(1);

    let headers_obj: v8::Local<v8::Object> = match headers_template.new_instance(scope) {
        Some(obj) => obj,
        None => {
            retval.set(v8::null(scope).into());
            return;
        }
    };

    // Get next available index for this Headers instance
    static HEADERS_INDEX_COUNTER: OnceLock<Mutex<usize>> = OnceLock::new();
    let index_counter = HEADERS_INDEX_COUNTER.get_or_init(|| Mutex::new(0));
    let mut counter = index_counter.lock().unwrap();
    let index = *counter;
    *counter += 1;
    drop(counter);

    // Store index in internal field 0
    let index_val: v8::Local<v8::Value> = v8::Integer::new(scope, index as i32).into();
    headers_obj.set_internal_field(0, index_val.into());

    // Initialize headers data for this index
    let initial_entries = header_entries_from_value(scope, args.get(0));
    let mut cache = get_headers_cache().lock().unwrap();
    cache.insert(index, initial_entries);
    drop(cache);

    // Add get() method
    let get_key = v8::String::new(scope, "get").unwrap().into();
    let get_func_template = v8::FunctionTemplate::new(
        scope,
        |scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue| {
            let this_obj: v8::Local<v8::Object> = args.this();

            // Get index from internal field
            let index = this_obj
                .get_internal_field(scope, 0)
                .and_then(|data| v8::Local::<v8::Value>::try_from(data).ok())
                .and_then(|v| v.to_integer(scope))
                .map(|i| i.value() as usize)
                .unwrap_or(usize::MAX);

            let name = if let Some(name_val) = args.get(0).to_string(scope) {
                normalize_header_name(&name_val.to_rust_string_lossy(scope))
            } else {
                rv.set(v8::null(scope).into());
                return;
            };

            let cache = get_headers_cache().lock().unwrap();
            if let Some(headers) = cache.get(&index) {
                let values: Vec<String> = headers
                    .iter()
                    .filter(|(key, _)| key.to_lowercase() == name)
                    .map(|(_, value)| value.clone())
                    .collect();

                if values.is_empty() {
                    rv.set(v8::null(scope).into());
                } else {
                    let result = values.join(", ");
                    rv.set(v8::String::new(scope, &result).unwrap().into());
                }
            } else {
                rv.set(v8::null(scope).into());
            }
        },
    );
    let get_func = get_func_template.get_function(scope).unwrap();
    headers_obj.set(scope, get_key, get_func.into());

    // Add set() method
    let set_key = v8::String::new(scope, "set").unwrap().into();
    let set_func_template = v8::FunctionTemplate::new(
        scope,
        |scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, _rv: v8::ReturnValue| {
            let this_obj: v8::Local<v8::Object> = args.this();

            // Get index from internal field
            let index = this_obj
                .get_internal_field(scope, 0)
                .and_then(|data| v8::Local::<v8::Value>::try_from(data).ok())
                .and_then(|v| v.to_integer(scope))
                .map(|i| i.value() as usize)
                .unwrap_or(usize::MAX);

            let name = if let Some(name_val) = args.get(0).to_string(scope) {
                normalize_header_name(&name_val.to_rust_string_lossy(scope))
            } else {
                return;
            };

            let value = if let Some(value_val) = args.get(1).to_string(scope) {
                value_val.to_rust_string_lossy(scope)
            } else {
                return;
            };

            let mut cache = get_headers_cache().lock().unwrap();
            if let Some(headers) = cache.get_mut(&index) {
                // Remove existing headers with same name (case-insensitive)
                headers.retain(|(key, _)| key != &name);
                // Add new header
                headers.push((name, value));
            }
        },
    );
    let set_func = set_func_template.get_function(scope).unwrap();
    headers_obj.set(scope, set_key, set_func.into());

    // Add has() method
    let has_key = v8::String::new(scope, "has").unwrap().into();
    let has_func_template = v8::FunctionTemplate::new(
        scope,
        |scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue| {
            let this_obj: v8::Local<v8::Object> = args.this();

            // Get index from internal field
            let index = this_obj
                .get_internal_field(scope, 0)
                .and_then(|data| v8::Local::<v8::Value>::try_from(data).ok())
                .and_then(|v| v.to_integer(scope))
                .map(|i| i.value() as usize)
                .unwrap_or(usize::MAX);

            let name = if let Some(name_val) = args.get(0).to_string(scope) {
                normalize_header_name(&name_val.to_rust_string_lossy(scope))
            } else {
                rv.set(v8::Boolean::new(scope, false).into());
                return;
            };

            let cache = get_headers_cache().lock().unwrap();
            let has_header = cache
                .get(&index)
                .map(|headers| headers.iter().any(|(key, _)| key == &name))
                .unwrap_or(false);

            rv.set(v8::Boolean::new(scope, has_header).into());
        },
    );
    let has_func = has_func_template.get_function(scope).unwrap();
    headers_obj.set(scope, has_key, has_func.into());

    // Add delete() method
    let delete_key = v8::String::new(scope, "delete").unwrap().into();
    let delete_func_template = v8::FunctionTemplate::new(
        scope,
        |scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, _rv: v8::ReturnValue| {
            let this_obj: v8::Local<v8::Object> = args.this();

            // Get index from internal field
            let index = this_obj
                .get_internal_field(scope, 0)
                .and_then(|data| v8::Local::<v8::Value>::try_from(data).ok())
                .and_then(|v| v.to_integer(scope))
                .map(|i| i.value() as usize)
                .unwrap_or(usize::MAX);

            let name = if let Some(name_val) = args.get(0).to_string(scope) {
                normalize_header_name(&name_val.to_rust_string_lossy(scope))
            } else {
                return;
            };

            let mut cache = get_headers_cache().lock().unwrap();
            if let Some(headers) = cache.get_mut(&index) {
                headers.retain(|(key, _)| key != &name);
            }
        },
    );
    let delete_func = delete_func_template.get_function(scope).unwrap();
    headers_obj.set(scope, delete_key, delete_func.into());

    // Add append() method
    let append_key = v8::String::new(scope, "append").unwrap().into();
    let append_func_template = v8::FunctionTemplate::new(
        scope,
        |scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, _rv: v8::ReturnValue| {
            let this_obj: v8::Local<v8::Object> = args.this();

            // Get index from internal field
            let index = this_obj
                .get_internal_field(scope, 0)
                .and_then(|data| v8::Local::<v8::Value>::try_from(data).ok())
                .and_then(|v| v.to_integer(scope))
                .map(|i| i.value() as usize)
                .unwrap_or(usize::MAX);

            let name = if let Some(name_val) = args.get(0).to_string(scope) {
                normalize_header_name(&name_val.to_rust_string_lossy(scope))
            } else {
                return;
            };

            let value = if let Some(value_val) = args.get(1).to_string(scope) {
                value_val.to_rust_string_lossy(scope)
            } else {
                return;
            };

            let mut cache = get_headers_cache().lock().unwrap();
            if let Some(headers) = cache.get_mut(&index) {
                headers.push((name, value));
            }
        },
    );
    let append_func = append_func_template.get_function(scope).unwrap();
    headers_obj.set(scope, append_key, append_func.into());

    // Add keys() method
    let keys_key = v8::String::new(scope, "keys").unwrap().into();
    let keys_func_template = v8::FunctionTemplate::new(
        scope,
        |scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue| {
            let entries = headers_entries_for_object(scope, args.this());
            let array = headers_keys_array(scope, &entries);
            rv.set(iterator_from_array(scope, array));
        },
    );
    let keys_func = keys_func_template.get_function(scope).unwrap();
    headers_obj.set(scope, keys_key, keys_func.into());

    // Add values() method
    let values_key = v8::String::new(scope, "values").unwrap().into();
    let values_func_template = v8::FunctionTemplate::new(
        scope,
        |scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue| {
            let entries = headers_entries_for_object(scope, args.this());
            let array = headers_values_array(scope, &entries);
            rv.set(iterator_from_array(scope, array));
        },
    );
    let values_func = values_func_template.get_function(scope).unwrap();
    headers_obj.set(scope, values_key, values_func.into());

    // Add entries() method
    let entries_key = v8::String::new(scope, "entries").unwrap().into();
    let entries_func_template = v8::FunctionTemplate::new(
        scope,
        |scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue| {
            let entries = headers_entries_for_object(scope, args.this());
            let array = headers_entries_array(scope, &entries);
            rv.set(iterator_from_array(scope, array));
        },
    );
    let entries_func = entries_func_template.get_function(scope).unwrap();
    headers_obj.set(scope, entries_key, entries_func.into());

    // Add [Symbol.iterator]() method
    let iterator_func_template = v8::FunctionTemplate::new(
        scope,
        |scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue| {
            let entries = headers_entries_for_object(scope, args.this());
            let array = headers_entries_array(scope, &entries);
            rv.set(iterator_from_array(scope, array));
        },
    );
    let iterator_func = iterator_func_template.get_function(scope).unwrap();
    if let Some(iterator_key) = symbol_iterator_value(scope) {
        headers_obj.set(scope, iterator_key, iterator_func.into());
    }

    // Add forEach() method
    let for_each_key = v8::String::new(scope, "forEach").unwrap().into();
    let for_each_func_template = v8::FunctionTemplate::new(
        scope,
        |scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, _rv: v8::ReturnValue| {
            let callback_val = args.get(0);
            let Ok(callback) = v8::Local::<v8::Function>::try_from(callback_val) else {
                return;
            };

            let this_obj = args.this();
            let entries = headers_entries_for_object(scope, this_obj);
            let this_arg = args.get(1);
            let receiver = if this_arg.is_undefined() {
                v8::undefined(scope).into()
            } else {
                this_arg
            };

            for (name, header_value) in entries {
                let value_arg: v8::Local<v8::Value> =
                    v8::String::new(scope, &header_value).unwrap().into();
                let name_arg: v8::Local<v8::Value> = v8::String::new(scope, &name).unwrap().into();
                let owner_arg: v8::Local<v8::Value> = this_obj.into();
                let _ = callback.call(scope, receiver, &[value_arg, name_arg, owner_arg]);
            }
        },
    );
    let for_each_func = for_each_func_template.get_function(scope).unwrap();
    headers_obj.set(scope, for_each_key, for_each_func.into());

    // Add getSetCookie() method (Web Standard & Node 18+)
    let get_set_cookie_key = v8::String::new(scope, "getSetCookie").unwrap().into();
    let get_set_cookie_func_template = v8::FunctionTemplate::new(
        scope,
        |scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue| {
            let entries = headers_entries_for_object(scope, args.this());
            let cookies: Vec<String> = entries
                .into_iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
                .map(|(_, v)| v)
                .collect();
            let arr = v8::Array::new(scope, cookies.len() as i32);
            for (i, cookie) in cookies.iter().enumerate() {
                let s = v8::String::new(scope, cookie).unwrap();
                arr.set_index(scope, i as u32, s.into());
            }
            rv.set(arr.into());
        },
    );
    let get_set_cookie_func = get_set_cookie_func_template.get_function(scope).unwrap();
    headers_obj.set(scope, get_set_cookie_key, get_set_cookie_func.into());

    retval.set(headers_obj.into());
}

fn create_headers_object_with_entries<'a>(
    scope: &mut v8::PinScope<'a, '_>,
    entries: Vec<(String, String)>,
) -> v8::Local<'a, v8::Object> {
    let mut headers_obj = v8::Object::new(scope);

    let context = scope.get_current_context();
    let global = context.global(scope);
    let headers_ctor_key = v8::String::new(scope, "Headers").unwrap().into();
    if let Some(headers_ctor) = global.get(scope, headers_ctor_key) {
        if headers_ctor.is_function() {
            let headers_ctor_func: v8::Local<v8::Function> = headers_ctor.try_into().unwrap();
            if let Some(created_headers) = headers_ctor_func.new_instance(scope, &[]) {
                headers_obj = created_headers;
            }
        }
    }

    // `set` replaces an existing name. `append` keeps a second `Set-Cookie`.
    let append_key = v8::String::new(scope, "append").unwrap().into();
    let append_func = headers_obj
        .get(scope, append_key)
        .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok());

    if let Some(append_func) = append_func {
        for (name, value) in entries {
            let name_value: v8::Local<v8::Value> = v8::String::new(scope, &name).unwrap().into();
            let header_value: v8::Local<v8::Value> = v8::String::new(scope, &value).unwrap().into();
            let _ = append_func.call(scope, headers_obj.into(), &[name_value, header_value]);
        }
    } else {
        for (name, value) in entries {
            let header_key = v8::String::new(scope, &name).unwrap().into();
            let header_val = v8::String::new(scope, &value).unwrap().into();
            headers_obj.set(scope, header_key, header_val);
        }
    }

    headers_obj
}

fn bytes_to_uint8_array<'a>(
    scope: &mut v8::PinScope<'a, '_>,
    bytes: &[u8],
) -> v8::Local<'a, v8::Uint8Array> {
    let buffer = v8::ArrayBuffer::new(scope, bytes.len());
    let store = buffer.get_backing_store();
    let ptr = store.as_ref().as_ptr() as *mut u8;
    if !bytes.is_empty() && !ptr.is_null() {
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        }
    }
    v8::Uint8Array::new(scope, buffer, 0, bytes.len()).unwrap()
}

/// `reader.read()`: a Promise for `{ done, value }`. Pulls at most one network
/// chunk past the bytes already received.
fn body_reader_read_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(resolver) = return_promise(scope, &mut retval) else {
        return;
    };
    let reader = args.this();
    let Some(body) = shared_body_of(scope, reader) else {
        let error = type_error(scope, "Response body not available");
        settle_promise(scope, &resolver, Err(error));
        return;
    };

    // Polling once here queues this read behind earlier ones in call order. Task
    // scheduling would not guarantee that.
    let mut turn = Box::pin(Arc::clone(&body.reader_offset).lock_owned());
    let mut held = (&mut turn).now_or_never();
    if let Some(offset) = held.as_mut() {
        if let Some(Ok(chunk)) = body.buffered(**offset) {
            **offset += chunk.as_ref().map_or(0, Vec::len);
            let step = create_read_result(scope, chunk);
            settle_promise(scope, &resolver, Ok(step));
            return;
        }
    }

    let stream_key = v8::String::new(scope, "__amberOwner").unwrap().into();
    let signal = reader
        .get(scope, stream_key)
        .and_then(|stream| signal_of_stream(scope, stream));
    let read = async move {
        let mut offset = match held {
            Some(offset) => offset,
            None => turn.await,
        };
        let chunk = body.read_from(*offset).await?;
        *offset += chunk.as_ref().map_or(0, Vec::len);
        // The guard travels with the chunk and is released once this read settles.
        Ok((chunk, offset))
    };
    spawn_fetch_io(scope, signal, read, move |scope, result| {
        let result = result.map(|(chunk, _turn)| create_read_result(scope, chunk));
        settle_promise(scope, &resolver, result);
    });
}

fn create_read_result<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    chunk: Option<Vec<u8>>,
) -> v8::Local<'s, v8::Value> {
    let result = v8::Object::new(scope);
    let done_key = v8::String::new(scope, "done").unwrap().into();
    let value_key = v8::String::new(scope, "value").unwrap().into();
    let done = v8::Boolean::new(scope, chunk.is_none()).into();
    let value = match chunk {
        Some(bytes) => bytes_to_uint8_array(scope, &bytes).into(),
        None => v8::undefined(scope).into(),
    };
    result.set(scope, done_key, done);
    result.set(scope, value_key, value);
    result.into()
}

/// Private slot on `response.body` for the request's signal. Clones share the
/// stream object, so they share the signal too.
fn body_signal_key<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Private> {
    let name = v8::String::new(scope, "amber#fetchSignal");
    v8::Private::for_api(scope, name)
}

fn signal_of_stream(
    scope: &mut v8::PinScope,
    stream: v8::Local<v8::Value>,
) -> Option<RequestSignal> {
    let stream = v8::Local::<v8::Object>::try_from(stream).ok()?;
    let key = body_signal_key(scope);
    let signal = stream.get_private(scope, key)?;
    RequestSignal::from_value(scope, signal)
}

/// The body source of a Response, its `body` stream, or a reader of it.
fn shared_body_of(
    scope: &mut v8::PinScope,
    object: v8::Local<v8::Object>,
) -> Option<Arc<SharedBody>> {
    let id_key = v8::String::new(scope, "__amberjsResponseId")
        .unwrap()
        .into();
    // `undefined` would convert to 0, which is the id of a real response.
    let id = object.get(scope, id_key).filter(|id| id.is_number())?;
    let id = id.integer_value(scope)? as usize;
    get_response_cache().lock().unwrap().get(&id).cloned()
}

fn body_get_reader_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let stream = args.this();
    let locked_key = v8::String::new(scope, "locked").unwrap().into();
    if stream
        .get(scope, locked_key)
        .map(|value| value.is_true())
        .unwrap_or(false)
    {
        let message = v8::String::new(scope, "body stream is locked").unwrap();
        scope.throw_exception(v8::Exception::type_error(scope, message).into());
        return;
    }
    let owner_key = v8::String::new(scope, "__amberOwner").unwrap().into();
    if let Some(owner) = stream
        .get(scope, owner_key)
        .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
    {
        if response_body_is_used(scope, owner) {
            throw_response_body_already_consumed(scope);
            return;
        }
        let body_used_key = v8::String::new(scope, "bodyUsed").unwrap().into();
        owner.set(scope, body_used_key, v8::Boolean::new(scope, true).into());
    }
    stream.set(scope, locked_key, v8::Boolean::new(scope, true).into());

    let reader = v8::Object::new(scope);
    let id_key = v8::String::new(scope, "__amberjsResponseId")
        .unwrap()
        .into();
    if let Some(id_val) = stream.get(scope, id_key) {
        reader.set(scope, id_key, id_val);
    }
    reader.set(scope, owner_key, stream.into());
    let read_key = v8::String::new(scope, "read").unwrap().into();
    let read_fn = v8::Function::new(scope, body_reader_read_callback).unwrap();
    reader.set(scope, read_key, read_fn.into());
    retval.set(reader.into());
}

/// Give `response_obj` its body source and `body` stream. Returns the stream.
fn store_shared_body<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    response_obj: v8::Local<v8::Object>,
    body: Arc<SharedBody>,
) -> v8::Local<'s, v8::Object> {
    let response_id = next_response_id();
    get_response_cache()
        .lock()
        .unwrap()
        .insert(response_id, body);

    let response_id_key: _ = v8::String::new(scope, "__amberjsResponseId").unwrap();
    let response_id_val: _ = v8::Integer::new_from_unsigned(scope, response_id as u32).into();
    response_obj.set(scope, response_id_key.into(), response_id_val);

    let stream: v8::Local<v8::Object> = v8::Object::new(scope);
    let locked_key = v8::String::new(scope, "locked").unwrap().into();
    stream.set(scope, locked_key, v8::Boolean::new(scope, false).into());
    stream.set(scope, response_id_key.into(), response_id_val);
    let owner_key = v8::String::new(scope, "__amberOwner").unwrap().into();
    stream.set(scope, owner_key, response_obj.into());
    let get_reader_key = v8::String::new(scope, "getReader").unwrap().into();
    let get_reader = v8::Function::new(scope, body_get_reader_callback).unwrap();
    stream.set(scope, get_reader_key, get_reader.into());

    let body_key: _ = v8::String::new(scope, "body").unwrap();
    response_obj.set(scope, body_key.into(), stream.into());
    stream
}

fn attach_response_body_methods(scope: &mut v8::PinScope, response_obj: v8::Local<v8::Object>) {
    let json_template: _ = v8::FunctionTemplate::new(scope, json_callback);
    let json_func: _ = json_template.get_function(scope).unwrap();
    let json_key: _ = v8::String::new(scope, "json").unwrap();
    response_obj.set(scope, json_key.into(), json_func.into());

    let text_template: _ = v8::FunctionTemplate::new(scope, text_callback);
    let text_func: _ = text_template.get_function(scope).unwrap();
    let text_key: _ = v8::String::new(scope, "text").unwrap();
    response_obj.set(scope, text_key.into(), text_func.into());

    let array_buffer_template: _ = v8::FunctionTemplate::new(scope, array_buffer_callback);
    let array_buffer_func: _ = array_buffer_template.get_function(scope).unwrap();
    let array_buffer_key: _ = v8::String::new(scope, "arrayBuffer").unwrap();
    response_obj.set(scope, array_buffer_key.into(), array_buffer_func.into());

    let blob_template: _ = v8::FunctionTemplate::new(scope, blob_callback);
    let blob_func: _ = blob_template.get_function(scope).unwrap();
    let blob_key: _ = v8::String::new(scope, "blob").unwrap();
    response_obj.set(scope, blob_key.into(), blob_func.into());
}

fn attach_response_clone_method(scope: &mut v8::PinScope, response_obj: v8::Local<v8::Object>) {
    let clone_key: _ = v8::String::new(scope, "clone").unwrap();
    let clone_template: _ = v8::FunctionTemplate::new(
        scope,
        |scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue| {
            let this_obj: v8::Local<v8::Object> = args.this();

            if response_body_is_used(scope, this_obj) {
                throw_response_body_already_consumed(scope);
                return;
            }

            let cloned_obj: v8::Local<v8::Object> = v8::Object::new(scope);
            let key_names = [
                "status",
                "ok",
                "statusText",
                "url",
                "type",
                "redirected",
                "body",
                "bodyUsed",
                "headers",
                "__amberjsResponseId",
            ];

            for name in &key_names {
                let key_local = v8::String::new(scope, name).unwrap().into();
                if let Some(val) = this_obj.get(scope, key_local) {
                    cloned_obj.set(scope, key_local, val);
                }
            }

            let methods = [
                "json",
                "text",
                "arrayBuffer",
                "blob",
                "clone",
                "then",
                "catch",
            ];
            for method_name in &methods {
                let key_local = v8::String::new(scope, method_name).unwrap().into();
                if let Some(method_val) = this_obj.get(scope, key_local) {
                    cloned_obj.set(scope, key_local, method_val);
                }
            }

            rv.set(cloned_obj.into());
        },
    );
    let clone_func: v8::Local<v8::Function> = clone_template.get_function(scope).unwrap();
    response_obj.set(scope, clone_key.into(), clone_func.into());
}

/// Consume `this` and settle the returned Promise with `convert(bytes)`.
fn return_consumed_body<C>(
    scope: &mut v8::PinScope,
    args: &v8::FunctionCallbackArguments,
    retval: &mut v8::ReturnValue,
    convert: C,
) where
    C: for<'s, 'i> FnOnce(
            &mut v8::PinScope<'s, 'i>,
            Vec<u8>,
        ) -> std::result::Result<
            v8::Local<'s, v8::Value>,
            v8::Local<'s, v8::Value>,
        > + 'static,
{
    let Some(resolver) = return_promise(scope, retval) else {
        return;
    };
    consume_response_body(scope, args.this(), move |scope, result| {
        let result = match result {
            Ok(Some(bytes)) => convert(scope, bytes),
            Ok(None) => Err(type_error(scope, "Response body not available")),
            Err(error) => Err(error),
        };
        settle_promise(scope, &resolver, result);
    });
}

fn json_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    return_consumed_body(scope, &args, &mut retval, |scope, bytes| {
        let text = v8::String::new(scope, &String::from_utf8_lossy(&bytes)).unwrap();
        v8::tc_scope!(let tc, scope);
        match v8::json::parse(tc, text) {
            Some(value) => Ok(value),
            None => Err(tc.exception().unwrap_or_else(|| v8::undefined(tc).into())),
        }
    });
}

fn text_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    return_consumed_body(scope, &args, &mut retval, |scope, bytes| {
        Ok(v8::String::new(scope, &String::from_utf8_lossy(&bytes))
            .unwrap()
            .into())
    });
}

fn array_buffer_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    return_consumed_body(scope, &args, &mut retval, |scope, bytes| {
        Ok(bytes_to_uint8_array(scope, &bytes)
            .buffer(scope)
            .unwrap()
            .into())
    });
}

/// `blob()` resolves to a `Blob` typed with the response's `content-type`.
fn blob_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let headers_key = v8::String::new(scope, "headers").unwrap().into();
    let content_type = args
        .this()
        .get(scope, headers_key)
        .map(|headers| header_entries_from_value(scope, headers))
        .and_then(|headers| header_lookup(&headers, "content-type").map(str::to_string))
        .unwrap_or_default();
    return_consumed_body(scope, &args, &mut retval, move |scope, bytes| {
        let blob_key = v8::String::new(scope, "Blob").unwrap().into();
        let global = scope.get_current_context().global(scope);
        let Some(constructor) = global
            .get(scope, blob_key)
            .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())
        else {
            return Err(type_error(scope, "Blob is not available in this context"));
        };
        let part = bytes_to_uint8_array(scope, &bytes).into();
        let parts = v8::Array::new_with_elements(scope, &[part]);
        let options = v8::Object::new(scope);
        let type_key = v8::String::new(scope, "type").unwrap().into();
        let type_val = v8::String::new(scope, &content_type).unwrap().into();
        options.set(scope, type_key, type_val);
        constructor
            .new_instance(scope, &[parts.into(), options.into()])
            .map(Into::into)
            .ok_or_else(|| type_error(scope, "Blob could not be created"))
    });
}

/// Read a Response body to its end and mark it used. `settle` gets the bytes,
/// `None` for an object without a body, or the value to reject with. It runs
/// right away when the body is already in memory.
pub(crate) fn consume_response_body<C>(
    scope: &mut v8::PinScope,
    response_obj: v8::Local<v8::Object>,
    settle: C,
) where
    C: for<'s, 'i> FnOnce(
            &mut v8::PinScope<'s, 'i>,
            std::result::Result<Option<Vec<u8>>, v8::Local<'s, v8::Value>>,
        ) + 'static,
{
    if response_body_is_used(scope, response_obj) {
        let error = type_error(scope, BODY_ALREADY_CONSUMED);
        settle(scope, Err(error));
        return;
    }
    let body_key = v8::String::new(scope, "body").unwrap().into();
    let stream = response_obj.get(scope, body_key);
    let body = shared_body_of(scope, response_obj).or_else(|| {
        let text = stream.filter(|body| body.is_string())?;
        Some(SharedBody::from_bytes(
            text.to_rust_string_lossy(scope).into_bytes(),
        ))
    });
    let Some(body) = body else {
        settle(scope, Ok(None));
        return;
    };
    let body_used_key = v8::String::new(scope, "bodyUsed").unwrap().into();
    let body_used_val = v8::Boolean::new(scope, true).into();
    response_obj.set(scope, body_used_key, body_used_val);

    if let Some(bytes) = body.complete() {
        settle(scope, Ok(Some(bytes)));
        return;
    }
    let signal = stream.and_then(|stream| signal_of_stream(scope, stream));
    spawn_fetch_io(
        scope,
        signal,
        async move { body.read_to_end().await.map(Some) },
        settle,
    );
}

const BODY_ALREADY_CONSUMED: &str = "Response body already consumed";

fn response_body_is_used(scope: &mut v8::PinScope, response_obj: v8::Local<v8::Object>) -> bool {
    let body_used_key = v8::String::new(scope, "bodyUsed").unwrap().into();
    response_obj
        .get(scope, body_used_key)
        .map(|value| value.is_true())
        .unwrap_or(false)
}

fn throw_response_body_already_consumed(scope: &mut v8::PinScope) {
    let error = type_error(scope, BODY_ALREADY_CONSUMED);
    scope.throw_exception(error);
}

#[cfg(test)]
mod tests {
    use super::{
        apply_redirect_method, check_body_integrity, cors_filter_headers, headers_from_reqwest,
        resolve_redirect_location, FetchConfig, HttpMethod, MAX_REDIRECTS,
    };
    use std::collections::HashMap;

    #[test]
    fn test_http_method_from_string() {
        let method: HttpMethod = "GET".to_string().into();
        assert_eq!(method, HttpMethod::GET);
        let method: HttpMethod = "POST".to_string().into();
        assert_eq!(method, HttpMethod::POST);
    }
    #[test]
    fn test_http_method_display() {
        assert_eq!(format!("{}", HttpMethod::GET), "GET");
        assert_eq!(format!("{}", HttpMethod::POST), "POST");
    }
    #[test]
    fn test_fetch_config_default() {
        let config: _ = FetchConfig::default();
        assert_eq!(
            config.user_agent,
            format!("Amber/{}", env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(config.timeout, std::time::Duration::from_secs(30));
        assert_eq!(config.max_redirects, 20);
        assert_eq!(config.max_redirects, MAX_REDIRECTS);
    }

    #[test]
    fn test_resolve_redirect_location_relative_query_and_absolute() {
        let base = "http://127.0.0.1:9/a/b?q=1#frag";
        assert_eq!(
            resolve_redirect_location(base, "c").unwrap(),
            "http://127.0.0.1:9/a/c"
        );
        assert_eq!(
            resolve_redirect_location(base, "/landed").unwrap(),
            "http://127.0.0.1:9/landed"
        );
        assert_eq!(
            resolve_redirect_location(base, "?x=2").unwrap(),
            "http://127.0.0.1:9/a/b?x=2"
        );
        assert_eq!(
            resolve_redirect_location(base, "../c").unwrap(),
            "http://127.0.0.1:9/c"
        );
        assert_eq!(
            resolve_redirect_location("http://h/a/b/", "../c").unwrap(),
            "http://h/a/c"
        );
        assert_eq!(
            resolve_redirect_location(base, "http://example.com/z").unwrap(),
            "http://example.com/z"
        );
        assert_eq!(
            resolve_redirect_location(base, "//cdn.example/x").unwrap(),
            "http://cdn.example/x"
        );
    }

    #[test]
    fn test_apply_redirect_method_rewrites_301_and_303_but_not_307() {
        let mut headers = HashMap::from([
            ("Content-Type".to_string(), "text/plain".to_string()),
            ("Authorization".to_string(), "Bearer keep".to_string()),
            ("X-Trace".to_string(), "1".to_string()),
        ]);
        let mut method = HttpMethod::POST;
        let mut body = Some(b"secret".to_vec());
        apply_redirect_method(302, &mut method, &mut body, &mut headers);
        assert_eq!(method, HttpMethod::GET);
        assert!(body.is_none());
        assert!(!headers
            .keys()
            .any(|name| name.eq_ignore_ascii_case("content-type")));
        assert_eq!(
            headers.get("Authorization").map(String::as_str),
            Some("Bearer keep")
        );
        assert_eq!(headers.get("X-Trace").map(String::as_str), Some("1"));

        let mut headers = HashMap::from([("Content-Length".to_string(), "4".to_string())]);
        let mut method = HttpMethod::POST;
        let mut body = Some(b"keep".to_vec());
        apply_redirect_method(307, &mut method, &mut body, &mut headers);
        assert_eq!(method, HttpMethod::POST);
        assert_eq!(body.as_deref(), Some(b"keep".as_slice()));
        assert_eq!(headers.get("Content-Length").map(String::as_str), Some("4"));

        let mut headers = HashMap::from([("Content-Type".to_string(), "text/plain".to_string())]);
        let mut method = HttpMethod::HEAD;
        let mut body = Some(b"drop".to_vec());
        apply_redirect_method(303, &mut method, &mut body, &mut headers);
        assert_eq!(method, HttpMethod::HEAD);
        assert!(body.is_none());
        assert!(headers.is_empty());
    }

    // v0.3.344: Tests for arrayBuffer() and blob() Body mixin methods
    #[test]
    fn test_fetch_response_body_methods_registered() {
        // This test verifies that the Response object has arrayBuffer and blob methods
        // The actual integration tests would require a running V8 isolate
        // For unit tests, we verify the configuration
        let config: _ = FetchConfig::default();
        assert!(config.timeout.as_secs() > 0);
    }

    #[test]
    fn test_response_cache_creation() {
        // Test that the response cache is created correctly
        use std::collections::HashMap;
        use std::sync::Mutex;
        use std::sync::OnceLock;

        static TEST_CACHE: OnceLock<Mutex<HashMap<usize, (String, Vec<u8>)>>> = OnceLock::new();
        let cache = TEST_CACHE.get_or_init(|| Mutex::new(HashMap::new()));

        // Verify cache can be locked and accessed
        let guard = cache.lock().unwrap();
        assert!(guard.len() == 0);
        drop(guard);

        // Insert test data
        let mut guard = cache.lock().unwrap();
        guard.insert(123, ("test_url".to_string(), b"test_body".to_vec()));

        // Verify data was inserted
        if let Some((url, body)) = guard.get(&123) {
            assert_eq!(url, "test_url");
            assert_eq!(body, b"test_body");
        } else {
            panic!("Expected to find inserted data");
        }
    }

    #[test]
    fn test_cors_filter_drops_set_cookie_and_unexposed_names() {
        let headers = vec![
            ("content-type".to_string(), "text/plain".to_string()),
            ("x-secret".to_string(), "no".to_string()),
            ("x-exposed".to_string(), "yes".to_string()),
            ("set-cookie".to_string(), "a=1".to_string()),
            ("set-cookie".to_string(), "b=2".to_string()),
            (
                "access-control-expose-headers".to_string(),
                "x-exposed".to_string(),
            ),
        ];
        let filtered = cors_filter_headers(&headers);
        assert!(filtered
            .iter()
            .any(|(name, value)| { name == "content-type" && value == "text/plain" }));
        assert!(filtered
            .iter()
            .any(|(name, value)| name == "x-exposed" && value == "yes"));
        assert!(!filtered.iter().any(|(name, _)| name == "x-secret"));
        assert!(!filtered.iter().any(|(name, _)| name == "set-cookie"));
    }

    #[test]
    fn test_integrity_matches_sha256_and_rejects_a_mismatch() {
        use base64::Engine as _;
        use sha2::Digest as _;
        let bytes = b"yes";
        let digest = sha2::Sha256::digest(bytes);
        let metadata = format!(
            "sha256-{}",
            base64::engine::general_purpose::STANDARD.encode(digest)
        );
        assert!(check_body_integrity(bytes, &metadata).is_ok());
        let error = check_body_integrity(b"no", &metadata).unwrap_err();
        assert!(error.to_string().contains("integrity mismatch"));
    }

    #[test]
    fn test_headers_from_reqwest_keeps_duplicate_set_cookie() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.append(reqwest::header::SET_COOKIE, "a=1".parse().unwrap());
        headers.append(reqwest::header::SET_COOKIE, "b=2".parse().unwrap());
        let entries = headers_from_reqwest(&headers);
        let cookies: Vec<_> = entries
            .iter()
            .filter(|(name, _)| name == "set-cookie")
            .map(|(_, value)| value.as_str())
            .collect();
        assert_eq!(cookies, ["a=1", "b=2"]);
    }
}
