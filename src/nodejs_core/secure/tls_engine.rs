//! TLS client/server sockets on rustls + tokio.
//!
//! Verification semantics follow Node: `ca` *replaces* the default roots, and
//! `rejectUnauthorized: false` still connects but records why the certificate failed so
//! `socket.authorized` / `socket.authorizationError` stay truthful.

use super::{next_id, push, runtime, Event};
use once_cell::sync::Lazy;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::server::{ClientHello, ResolvesServerCert, WebPkiClientVerifier};
use rustls::sign::CertifiedKey;
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, DistinguishedName, RootCertStore,
    ServerConfig, SignatureScheme, SupportedProtocolVersion,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};

#[derive(Debug, Clone, Serialize)]
pub struct TlsErr {
    pub code: String,
    pub message: String,
}

impl TlsErr {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        TlsErr {
            code: code.to_string(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct SniContext {
    pub servername: String,
    pub cert: Vec<String>,
    pub key: Vec<String>,
    pub passphrase: Option<String>,
}

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct TlsOptions {
    pub host: String,
    pub port: u16,
    pub servername: Option<String>,
    pub reject_unauthorized: Option<bool>,
    pub ca: Vec<String>,
    pub cert: Vec<String>,
    pub key: Vec<String>,
    pub passphrase: Option<String>,
    /// PKCS#12 bundles, base64 encoded; expanded into `cert`/`key`/`ca` by [`expand_pfx`].
    pub pfx: Vec<String>,
    pub alpn: Vec<String>,
    pub min_version: Option<String>,
    pub max_version: Option<String>,
    pub request_cert: bool,
    pub contexts: Vec<SniContext>,
    pub connect_timeout_ms: Option<u64>,
    pub handshake_timeout_ms: Option<u64>,
    /// Hostname verification is performed by a user `checkServerIdentity` after the handshake.
    pub defer_identity: bool,
}

impl TlsOptions {
    fn reject(&self) -> bool {
        self.reject_unauthorized.unwrap_or(true)
    }
}

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct ListenOptions {
    pub host: String,
    pub port: u16,
    pub tls: TlsOptions,
}

#[derive(Debug, Serialize)]
pub struct ListenInfo {
    pub id: u64,
    pub port: u16,
    pub address: String,
    pub family: String,
}

pub(crate) static PROVIDER: Lazy<Arc<CryptoProvider>> =
    Lazy::new(|| Arc::new(rustls::crypto::ring::default_provider()));

static DEFAULT_ROOTS: Lazy<Arc<RootCertStore>> = Lazy::new(|| {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    Arc::new(roots)
});

// ---------------------------------------------------------------------------
// PEM / key material
// ---------------------------------------------------------------------------

/// Node `pfx`: unpack PKCS#12 into PEM `cert` (leaf + chain) and `key`.
pub fn expand_pfx(opts: &mut TlsOptions) -> Result<(), TlsErr> {
    use base64::Engine as _;
    for b64 in std::mem::take(&mut opts.pfx) {
        let der = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|e| {
                TlsErr::new("ERR_OSSL_PKCS12_ERROR", format!("invalid pfx base64: {e}"))
            })?;
        let p12 = openssl::pkcs12::Pkcs12::from_der(&der)
            .map_err(|e| TlsErr::new("ERR_OSSL_PKCS12_ERROR", format!("invalid pfx: {e}")))?;
        let parsed = p12
            .parse2(opts.passphrase.as_deref().unwrap_or(""))
            .map_err(|e| {
                TlsErr::new(
                    "ERR_OSSL_PKCS12_MAC_VERIFY_FAILURE",
                    format!("mac verify failure: {e}"),
                )
            })?;
        let mut chain_pem = String::new();
        if let Some(leaf) = &parsed.cert {
            chain_pem.push_str(&String::from_utf8_lossy(&leaf.to_pem().unwrap_or_default()));
        }
        if let Some(chain) = &parsed.ca {
            for c in chain {
                chain_pem.push_str(&String::from_utf8_lossy(&c.to_pem().unwrap_or_default()));
            }
        }
        if !chain_pem.is_empty() {
            opts.cert.push(chain_pem);
        }
        if let Some(pkey) = &parsed.pkey {
            let pem = pkey
                .private_key_to_pem_pkcs8()
                .map_err(|e| TlsErr::new("ERR_OSSL_PEM_BAD_PRIVATE_KEY", e.to_string()))?;
            opts.key.push(String::from_utf8_lossy(&pem).to_string());
        }
    }
    Ok(())
}

pub fn cert_json_from_pem(pem: &str) -> Option<serde_json::Value> {
    let x = openssl::x509::X509::from_pem(pem.as_bytes()).ok()?;
    cert_json(&x.to_der().ok()?)
}

fn parse_certs(pems: &[String]) -> Result<Vec<CertificateDer<'static>>, TlsErr> {
    let mut out = Vec::new();
    for pem in pems {
        let mut reader = std::io::Cursor::new(pem.as_bytes());
        for cert in rustls_pemfile::certs(&mut reader) {
            out.push(cert.map_err(|e| {
                TlsErr::new(
                    "ERR_OSSL_PEM_BAD_BASE64_DECODE",
                    format!("invalid certificate PEM: {e}"),
                )
            })?);
        }
    }
    Ok(out)
}

fn parse_key(pems: &[String], passphrase: Option<&str>) -> Result<PrivateKeyDer<'static>, TlsErr> {
    for pem in pems {
        if pem.contains("ENCRYPTED") {
            let pass = passphrase.ok_or_else(|| {
                TlsErr::new(
                    "ERR_MISSING_PASSPHRASE",
                    "Private key is encrypted: passphrase required",
                )
            })?;
            let pkey = openssl::pkey::PKey::private_key_from_pem_passphrase(
                pem.as_bytes(),
                pass.as_bytes(),
            )
            .map_err(|e| TlsErr::new("ERR_OSSL_BAD_DECRYPT", format!("bad decrypt: {e}")))?;
            let der = pkey
                .private_key_to_pkcs8()
                .map_err(|e| TlsErr::new("ERR_OSSL_PEM_BAD_PRIVATE_KEY", e.to_string()))?;
            return Ok(PrivateKeyDer::Pkcs8(der.into()));
        }
        let mut reader = std::io::Cursor::new(pem.as_bytes());
        match rustls_pemfile::private_key(&mut reader) {
            Ok(Some(key)) => return Ok(key),
            Ok(None) => continue,
            Err(e) => {
                return Err(TlsErr::new(
                    "ERR_OSSL_PEM_BAD_PRIVATE_KEY",
                    format!("invalid key PEM: {e}"),
                ))
            }
        }
    }
    Err(TlsErr::new(
        "ERR_OSSL_PEM_NO_START_LINE",
        "no private key found in `key` option",
    ))
}

fn trusted_ders(ca: &[String]) -> Result<Vec<Vec<u8>>, TlsErr> {
    Ok(parse_certs(ca)?
        .into_iter()
        .map(|c| c.as_ref().to_vec())
        .collect())
}

fn root_store(ca: &[String]) -> Result<Arc<RootCertStore>, TlsErr> {
    if ca.is_empty() {
        return Ok(DEFAULT_ROOTS.clone());
    }
    let mut roots = RootCertStore::empty();
    let certs = parse_certs(ca)?;
    if certs.is_empty() {
        return Err(TlsErr::new(
            "ERR_OSSL_PEM_NO_START_LINE",
            "no certificate found in `ca` option",
        ));
    }
    for cert in certs {
        roots.add(cert).map_err(|e| {
            TlsErr::new(
                "ERR_OSSL_X509_BAD_CA",
                format!("invalid CA certificate: {e}"),
            )
        })?;
    }
    Ok(Arc::new(roots))
}

fn protocol_versions(opts: &TlsOptions) -> Result<Vec<&'static SupportedProtocolVersion>, TlsErr> {
    let rank = |s: &str| match s {
        "TLSv1.2" => Some(2u8),
        "TLSv1.3" => Some(3u8),
        _ => None,
    };
    let min = match opts.min_version.as_deref() {
        None => 2,
        Some(s) => rank(s).ok_or_else(|| {
            TlsErr::new(
                "ERR_TLS_INVALID_PROTOCOL_VERSION",
                format!("{s} is not a valid minVersion (TLSv1.2 or TLSv1.3)"),
            )
        })?,
    };
    let max = match opts.max_version.as_deref() {
        None => 3,
        Some(s) => rank(s).ok_or_else(|| {
            TlsErr::new(
                "ERR_TLS_INVALID_PROTOCOL_VERSION",
                format!("{s} is not a valid maxVersion (TLSv1.2 or TLSv1.3)"),
            )
        })?,
    };
    let mut out = Vec::new();
    if min <= 2 && max >= 2 {
        out.push(&rustls::version::TLS12);
    }
    if min <= 3 && max >= 3 {
        out.push(&rustls::version::TLS13);
    }
    if out.is_empty() {
        return Err(TlsErr::new(
            "ERR_TLS_INVALID_PROTOCOL_VERSION",
            "minVersion is greater than maxVersion",
        ));
    }
    Ok(out)
}

fn alpn_bytes(list: &[String]) -> Vec<Vec<u8>> {
    list.iter().map(|s| s.as_bytes().to_vec()).collect()
}

// ---------------------------------------------------------------------------
// Verification result mapping (Node-style codes)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct VerifyError {
    pub code: String,
    pub message: String,
}

fn is_self_signed(der: &[u8]) -> bool {
    openssl::x509::X509::from_der(der)
        .map(|c| {
            c.subject_name_hash() == c.issuer_name_hash()
                && c.subject_name().to_der().ok() == c.issuer_name().to_der().ok()
        })
        .unwrap_or(false)
}

fn map_cert_error(err: &rustls::Error, leaf: Option<&[u8]>) -> VerifyError {
    let (code, message) = match err {
        rustls::Error::InvalidCertificate(ce) => match ce {
            ce if matches!(ce, CertificateError::UnknownIssuer)
                || matches!(ce, CertificateError::Other(o) if format!("{o:?}").contains("CaUsedAsEndEntity")) =>
            {
                if leaf.map(is_self_signed).unwrap_or(false) {
                    (
                        "DEPTH_ZERO_SELF_SIGNED_CERT",
                        "self-signed certificate".to_string(),
                    )
                } else {
                    (
                        "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
                        "unable to verify the first certificate".to_string(),
                    )
                }
            }
            CertificateError::Expired | CertificateError::ExpiredContext { .. } => {
                ("CERT_HAS_EXPIRED", "certificate has expired".to_string())
            }
            CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. } => (
                "CERT_NOT_YET_VALID",
                "certificate is not yet valid".to_string(),
            ),
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => {
                (
                    "ERR_TLS_CERT_ALTNAME_INVALID",
                    "Hostname/IP does not match certificate's altnames".to_string(),
                )
            }
            CertificateError::Revoked => ("CERT_REVOKED", "certificate revoked".to_string()),
            CertificateError::BadSignature => (
                "CERT_SIGNATURE_FAILURE",
                "certificate signature failure".to_string(),
            ),
            other => (
                "ERR_SSL_CERTIFICATE_VERIFY_FAILED",
                format!("certificate verify failed: {other:?}"),
            ),
        },
        other => ("ERR_SSL_CERTIFICATE_VERIFY_FAILED", other.to_string()),
    };
    VerifyError {
        code: code.to_string(),
        message,
    }
}

/// OpenSSL (and so Node) accepts a certificate that is itself listed in `ca` even when it carries
/// `CA:TRUE`; webpki rejects that as `CaUsedAsEndEntity`. Returns `Some` when `leaf` is such a
/// directly trusted certificate, with the validity/hostname verdict.
fn trusted_leaf_verdict(
    leaf: &[u8],
    trusted: &[Vec<u8>],
    name: Option<&ServerName<'_>>,
    now: UnixTime,
) -> Option<Result<(), rustls::Error>> {
    if !trusted.iter().any(|t| t.as_slice() == leaf) {
        return None;
    }
    let cert = match openssl::x509::X509::from_der(leaf) {
        Ok(c) => c,
        Err(_) => {
            return Some(Err(rustls::Error::InvalidCertificate(
                CertificateError::BadEncoding,
            )))
        }
    };
    let secs = now.as_secs() as i64;
    let now_t = match openssl::asn1::Asn1Time::from_unix(secs) {
        Ok(t) => t,
        Err(_) => return None,
    };
    if cert.not_after() < now_t.as_ref() {
        return Some(Err(rustls::Error::InvalidCertificate(
            CertificateError::Expired,
        )));
    }
    if cert.not_before() > now_t.as_ref() {
        return Some(Err(rustls::Error::InvalidCertificate(
            CertificateError::NotValidYet,
        )));
    }
    if let Some(name) = name {
        if !cert_matches_name(&cert, name) {
            return Some(Err(rustls::Error::InvalidCertificate(
                CertificateError::NotValidForName,
            )));
        }
    }
    Some(Ok(()))
}

fn dns_pattern_matches(pattern: &str, host: &str) -> bool {
    let pattern = pattern.to_ascii_lowercase();
    let host = host.to_ascii_lowercase();
    if pattern == host {
        return true;
    }
    if let Some(rest) = pattern.strip_prefix("*.") {
        if let Some((first, tail)) = host.split_once('.') {
            return !first.is_empty() && tail == rest;
        }
    }
    false
}

fn cert_matches_name(cert: &openssl::x509::X509Ref, name: &ServerName<'_>) -> bool {
    use openssl::nid::Nid;
    match name {
        ServerName::IpAddress(ip) => {
            let want: std::net::IpAddr = (*ip).into();
            let octets: Vec<u8> = match want {
                std::net::IpAddr::V4(v4) => v4.octets().to_vec(),
                std::net::IpAddr::V6(v6) => v6.octets().to_vec(),
            };
            cert.subject_alt_names()
                .map(|sans| {
                    sans.iter()
                        .any(|g| g.ipaddress() == Some(octets.as_slice()))
                })
                .unwrap_or(false)
        }
        ServerName::DnsName(d) => {
            let host = d.as_ref();
            let mut saw_dns = false;
            if let Some(sans) = cert.subject_alt_names() {
                for g in sans.iter() {
                    if let Some(dns) = g.dnsname() {
                        saw_dns = true;
                        if dns_pattern_matches(dns, host) {
                            return true;
                        }
                    }
                }
            }
            if saw_dns {
                return false;
            }
            cert.subject_name()
                .entries_by_nid(Nid::COMMONNAME)
                .map(|e| String::from_utf8_lossy(e.data().as_slice()).to_string())
                .any(|cn| dns_pattern_matches(&cn, host))
        }
        _ => false,
    }
}

#[derive(Debug)]
struct RecordingServerVerifier {
    inner: Arc<WebPkiServerVerifier>,
    trusted: Vec<Vec<u8>>,
    reject: bool,
    defer_identity: bool,
    result: Arc<Mutex<Option<VerifyError>>>,
}

impl ServerCertVerifier for RecordingServerVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let direct =
            trusted_leaf_verdict(end_entity.as_ref(), &self.trusted, Some(server_name), now);
        let outcome = match direct {
            Some(Ok(())) => Ok(ServerCertVerified::assertion()),
            Some(Err(e)) => Err(e),
            None => self.inner.verify_server_cert(
                end_entity,
                intermediates,
                server_name,
                ocsp_response,
                now,
            ),
        };
        match outcome {
            Ok(ok) => Ok(ok),
            Err(rustls::Error::InvalidCertificate(
                CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. },
            )) if self.defer_identity => Ok(ServerCertVerified::assertion()),
            Err(e) => {
                let mapped = map_cert_error(&e, Some(end_entity.as_ref()));
                *self.result.lock().unwrap_or_else(|p| p.into_inner()) = Some(mapped);
                if self.reject {
                    Err(e)
                } else {
                    Ok(ServerCertVerified::assertion())
                }
            }
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

type ClientErrors = Arc<Mutex<HashMap<Vec<u8>, VerifyError>>>;

#[derive(Debug)]
struct RecordingClientVerifier {
    inner: Arc<dyn ClientCertVerifier>,
    trusted: Vec<Vec<u8>>,
    reject: bool,
    errors: ClientErrors,
}

impl ClientCertVerifier for RecordingClientVerifier {
    fn offer_client_auth(&self) -> bool {
        true
    }
    fn client_auth_mandatory(&self) -> bool {
        self.inner.client_auth_mandatory()
    }
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        self.inner.root_hint_subjects()
    }
    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        let direct = trusted_leaf_verdict(end_entity.as_ref(), &self.trusted, None, now);
        let outcome = match direct {
            Some(Ok(())) => Ok(ClientCertVerified::assertion()),
            Some(Err(e)) => Err(e),
            None => self
                .inner
                .verify_client_cert(end_entity, intermediates, now),
        };
        match outcome {
            Ok(ok) => Ok(ok),
            Err(e) => {
                let mapped = map_cert_error(&e, Some(end_entity.as_ref()));
                self.errors
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(end_entity.as_ref().to_vec(), mapped);
                if self.reject {
                    Err(e)
                } else {
                    Ok(ClientCertVerified::assertion())
                }
            }
        }
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

// ---------------------------------------------------------------------------
// Config builders
// ---------------------------------------------------------------------------

pub struct ClientTls {
    pub config: Arc<ClientConfig>,
    pub verify_error: Arc<Mutex<Option<VerifyError>>>,
    pub server_name: ServerName<'static>,
}

pub fn build_client(opts: &TlsOptions) -> Result<ClientTls, TlsErr> {
    let mut expanded = opts.clone();
    expand_pfx(&mut expanded)?;
    let opts = &expanded;
    let roots = root_store(&opts.ca)?;
    let inner = WebPkiServerVerifier::builder_with_provider(roots, PROVIDER.clone())
        .build()
        .map_err(|e| TlsErr::new("ERR_TLS_VERIFIER", format!("verifier: {e}")))?;
    let verify_error = Arc::new(Mutex::new(None));
    let trusted = trusted_ders(&opts.ca)?;
    let verifier = Arc::new(RecordingServerVerifier {
        inner,
        trusted,
        reject: opts.reject(),
        defer_identity: opts.defer_identity,
        result: verify_error.clone(),
    });
    let versions = protocol_versions(opts)?;
    let builder = ClientConfig::builder_with_provider(PROVIDER.clone())
        .with_protocol_versions(&versions)
        .map_err(|e| TlsErr::new("ERR_TLS_INVALID_PROTOCOL_VERSION", e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(verifier);
    let mut config = if !opts.cert.is_empty() && !opts.key.is_empty() {
        let chain = parse_certs(&opts.cert)?;
        let key = parse_key(&opts.key, opts.passphrase.as_deref())?;
        builder.with_client_auth_cert(chain, key).map_err(|e| {
            TlsErr::new("ERR_TLS_CERT_KEY_MISMATCH", format!("client cert/key: {e}"))
        })?
    } else {
        builder.with_no_client_auth()
    };
    config.alpn_protocols = alpn_bytes(&opts.alpn);

    let name = opts
        .servername
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| opts.host.clone());
    let server_name = ServerName::try_from(name.clone()).map_err(|_| {
        TlsErr::new(
            "ERR_INVALID_ARG_VALUE",
            format!("invalid servername: {name}"),
        )
    })?;
    Ok(ClientTls {
        config: Arc::new(config),
        verify_error,
        server_name,
    })
}

#[derive(Debug)]
struct SniResolver {
    inner: RwLock<SniInner>,
}

#[derive(Debug, Default)]
struct SniInner {
    default: Option<Arc<CertifiedKey>>,
    by_name: HashMap<String, Arc<CertifiedKey>>,
}

impl ResolvesServerCert for SniResolver {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
        if let Some(name) = hello.server_name() {
            let name = name.to_ascii_lowercase();
            if let Some(k) = inner.by_name.get(&name) {
                return Some(k.clone());
            }
            if let Some((_, rest)) = name.split_once('.') {
                if let Some(k) = inner.by_name.get(&format!("*.{rest}")) {
                    return Some(k.clone());
                }
            }
        }
        inner.default.clone()
    }
}

fn certified_key(
    cert: &[String],
    key: &[String],
    pass: Option<&str>,
) -> Result<Arc<CertifiedKey>, TlsErr> {
    let chain = parse_certs(cert)?;
    if chain.is_empty() {
        return Err(TlsErr::new(
            "ERR_OSSL_PEM_NO_START_LINE",
            "no certificate found in `cert` option",
        ));
    }
    let key = parse_key(key, pass)?;
    let ck = CertifiedKey::from_der(chain, key, &PROVIDER)
        .map_err(|e| TlsErr::new("ERR_TLS_CERT_KEY_MISMATCH", format!("cert/key: {e}")))?;
    Ok(Arc::new(ck))
}

#[derive(Clone)]
pub struct ServerTls {
    pub config: Arc<ServerConfig>,
    resolver: Arc<SniResolver>,
    client_errors: ClientErrors,
    pub request_cert: bool,
}

pub fn build_server(opts: &TlsOptions) -> Result<ServerTls, TlsErr> {
    let mut expanded = opts.clone();
    expand_pfx(&mut expanded)?;
    let opts = &expanded;
    let versions = protocol_versions(opts)?;
    let mut inner = SniInner::default();
    if !opts.cert.is_empty() || !opts.key.is_empty() {
        inner.default = Some(certified_key(
            &opts.cert,
            &opts.key,
            opts.passphrase.as_deref(),
        )?);
    }
    for ctx in &opts.contexts {
        let ck = certified_key(&ctx.cert, &ctx.key, ctx.passphrase.as_deref())?;
        inner
            .by_name
            .insert(ctx.servername.to_ascii_lowercase(), ck);
    }
    if inner.default.is_none() && inner.by_name.is_empty() {
        return Err(TlsErr::new(
            "ERR_TLS_NO_CERT",
            "TLS server requires `key` and `cert` (or `secureContext`)",
        ));
    }
    let resolver = Arc::new(SniResolver {
        inner: RwLock::new(inner),
    });
    let client_errors: ClientErrors = Arc::new(Mutex::new(HashMap::new()));
    let builder = ServerConfig::builder_with_provider(PROVIDER.clone())
        .with_protocol_versions(&versions)
        .map_err(|e| TlsErr::new("ERR_TLS_INVALID_PROTOCOL_VERSION", e.to_string()))?;
    let builder = if opts.request_cert {
        let roots = root_store(&opts.ca)?;
        let mut vb = WebPkiClientVerifier::builder_with_provider(roots, PROVIDER.clone());
        if !opts.reject() {
            vb = vb.allow_unauthenticated();
        }
        let inner_v = vb
            .build()
            .map_err(|e| TlsErr::new("ERR_TLS_VERIFIER", format!("client verifier: {e}")))?;
        builder.with_client_cert_verifier(Arc::new(RecordingClientVerifier {
            inner: inner_v,
            trusted: trusted_ders(&opts.ca)?,
            reject: opts.reject(),
            errors: client_errors.clone(),
        }))
    } else {
        builder.with_no_client_auth()
    };
    let mut config = builder.with_cert_resolver(resolver.clone());
    config.alpn_protocols = alpn_bytes(&opts.alpn);
    Ok(ServerTls {
        config: Arc::new(config),
        resolver,
        client_errors,
        request_cert: opts.request_cert,
    })
}

// ---------------------------------------------------------------------------
// Error classification
// ---------------------------------------------------------------------------

fn alert_code(alert: &rustls::AlertDescription) -> String {
    use rustls::AlertDescription as A;
    match alert {
        A::NoApplicationProtocol => "ERR_SSL_TLSV1_ALERT_NO_APPLICATION_PROTOCOL".into(),
        A::HandshakeFailure => "ERR_SSL_SSLV3_ALERT_HANDSHAKE_FAILURE".into(),
        A::BadCertificate => "ERR_SSL_SSLV3_ALERT_BAD_CERTIFICATE".into(),
        A::UnknownCA => "ERR_SSL_TLSV1_ALERT_UNKNOWN_CA".into(),
        A::CertificateExpired => "ERR_SSL_SSLV3_ALERT_CERTIFICATE_EXPIRED".into(),
        A::CertificateUnknown => "ERR_SSL_SSLV3_ALERT_CERTIFICATE_UNKNOWN".into(),
        A::ProtocolVersion => "ERR_SSL_TLSV1_ALERT_PROTOCOL_VERSION".into(),
        A::CertificateRequired => "ERR_SSL_TLSV13_ALERT_CERTIFICATE_REQUIRED".into(),
        A::DecryptError => "ERR_SSL_TLSV1_ALERT_DECRYPT_ERROR".into(),
        other => format!(
            "ERR_SSL_ALERT_{}",
            format!("{other:?}").to_ascii_uppercase()
        ),
    }
}

pub fn classify_io_error(e: &std::io::Error, recorded: Option<VerifyError>) -> TlsErr {
    use std::io::ErrorKind as K;
    if let Some(inner) = e.get_ref() {
        if let Some(re) = inner.downcast_ref::<rustls::Error>() {
            match re {
                rustls::Error::InvalidCertificate(_) => {
                    if let Some(v) = recorded {
                        return TlsErr::new(&v.code, v.message);
                    }
                    let m = map_cert_error(re, None);
                    return TlsErr::new(&m.code, m.message);
                }
                rustls::Error::AlertReceived(a) => {
                    return TlsErr::new(&alert_code(a), format!("TLS alert received: {a:?}"));
                }
                rustls::Error::NoCertificatesPresented => {
                    return TlsErr::new(
                        "ERR_SSL_PEER_DID_NOT_RETURN_A_CERTIFICATE",
                        "peer did not return a certificate",
                    );
                }
                other => {
                    return TlsErr::new("ERR_SSL_HANDSHAKE_FAILURE", other.to_string());
                }
            }
        }
    }
    let msg = e.to_string();
    match e.kind() {
        K::ConnectionRefused => TlsErr::new("ECONNREFUSED", format!("connect ECONNREFUSED: {msg}")),
        K::ConnectionReset | K::ConnectionAborted | K::BrokenPipe => {
            TlsErr::new("ECONNRESET", format!("read ECONNRESET: {msg}"))
        }
        K::UnexpectedEof => TlsErr::new(
            "ECONNRESET",
            "Client network socket disconnected before secure TLS connection was established",
        ),
        K::TimedOut => TlsErr::new("ETIMEDOUT", format!("connect ETIMEDOUT: {msg}")),
        K::AddrInUse => TlsErr::new("EADDRINUSE", format!("listen EADDRINUSE: {msg}")),
        K::PermissionDenied => TlsErr::new("EACCES", format!("EACCES: {msg}")),
        K::AddrNotAvailable => TlsErr::new("EADDRNOTAVAIL", format!("EADDRNOTAVAIL: {msg}")),
        _ => {
            if msg.to_ascii_lowercase().contains("lookup") || msg.contains("Name or service") {
                TlsErr::new("ENOTFOUND", format!("getaddrinfo ENOTFOUND {msg}"))
            } else {
                TlsErr::new("ERR_SSL_HANDSHAKE_FAILURE", msg)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Peer / connection info
// ---------------------------------------------------------------------------

fn x509_name_json(name: &openssl::x509::X509NameRef) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    for entry in name.entries() {
        let key = entry
            .object()
            .nid()
            .short_name()
            .unwrap_or("UNKNOWN")
            .to_string();
        let val = String::from_utf8_lossy(entry.data().as_slice()).to_string();
        map.insert(key, serde_json::Value::String(val));
    }
    serde_json::Value::Object(map)
}

fn colon_hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

pub fn cert_json(der: &[u8]) -> Option<serde_json::Value> {
    use openssl::hash::MessageDigest;
    let x = openssl::x509::X509::from_der(der).ok()?;
    let mut san = Vec::new();
    if let Some(names) = x.subject_alt_names() {
        for n in names {
            if let Some(d) = n.dnsname() {
                san.push(format!("DNS:{d}"));
            } else if let Some(ip) = n.ipaddress() {
                let text = match ip.len() {
                    4 => std::net::Ipv4Addr::new(ip[0], ip[1], ip[2], ip[3]).to_string(),
                    16 => {
                        let mut a = [0u8; 16];
                        a.copy_from_slice(ip);
                        std::net::Ipv6Addr::from(a).to_string()
                    }
                    _ => continue,
                };
                san.push(format!("IP Address:{text}"));
            }
        }
    }
    let serial = x
        .serial_number()
        .to_bn()
        .ok()
        .and_then(|b| b.to_hex_str().ok().map(|s| s.to_string()))
        .unwrap_or_default();
    let mut obj = serde_json::Map::new();
    obj.insert("subject".into(), x509_name_json(x.subject_name()));
    obj.insert("issuer".into(), x509_name_json(x.issuer_name()));
    if !san.is_empty() {
        obj.insert("subjectaltname".into(), san.join(", ").into());
    }
    obj.insert("valid_from".into(), x.not_before().to_string().into());
    obj.insert("valid_to".into(), x.not_after().to_string().into());
    obj.insert("serialNumber".into(), serial.into());
    if let Ok(fp) = x.digest(MessageDigest::sha1()) {
        obj.insert("fingerprint".into(), colon_hex(&fp).into());
    }
    if let Ok(fp) = x.digest(MessageDigest::sha256()) {
        obj.insert("fingerprint256".into(), colon_hex(&fp).into());
    }
    Some(serde_json::Value::Object(obj))
}

fn cipher_json(conn: &rustls::CommonState) -> (String, String) {
    let version = conn
        .protocol_version()
        .map(|v| match v {
            rustls::ProtocolVersion::TLSv1_3 => "TLSv1.3",
            rustls::ProtocolVersion::TLSv1_2 => "TLSv1.2",
            _ => "unknown",
        })
        .unwrap_or("unknown")
        .to_string();
    let name = conn
        .negotiated_cipher_suite()
        .map(|s| {
            let raw = format!("{:?}", s.suite());
            match raw.strip_prefix("TLS13_") {
                Some(rest) => format!("TLS_{rest}"),
                None => raw,
            }
        })
        .unwrap_or_default();
    (version, name)
}

#[derive(Serialize)]
struct SockInfo {
    alpn: Option<String>,
    protocol: String,
    cipher: String,
    servername: Option<String>,
    authorized: bool,
    #[serde(rename = "authorizationError")]
    authorization_error: Option<String>,
    #[serde(rename = "authorizationMessage")]
    authorization_message: Option<String>,
    #[serde(rename = "peerCert")]
    peer_cert: Option<serde_json::Value>,
    #[serde(rename = "remoteAddress")]
    remote_address: String,
    #[serde(rename = "remotePort")]
    remote_port: u16,
    #[serde(rename = "localAddress")]
    local_address: String,
    #[serde(rename = "localPort")]
    local_port: u16,
    family: String,
}

fn family_of(addr: &SocketAddr) -> String {
    if addr.is_ipv4() { "IPv4" } else { "IPv6" }.to_string()
}

fn norm_ip(addr: &SocketAddr) -> String {
    match addr.ip() {
        std::net::IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => v6.to_string(),
        },
        ip => ip.to_string(),
    }
}

/// Shared by client and server connections via `Deref` to `CommonState`.
struct HandshakeSummary {
    info_json: String,
    peer_der: Option<Vec<u8>>,
}

fn summarize(
    common: &rustls::CommonState,
    servername: Option<String>,
    peer: Option<SocketAddr>,
    local: Option<SocketAddr>,
    authorized: bool,
    auth_err: Option<VerifyError>,
) -> HandshakeSummary {
    let (protocol, cipher) = cipher_json(common);
    let peer_der = common
        .peer_certificates()
        .and_then(|c| c.first())
        .map(|c| c.as_ref().to_vec());
    let peer_cert = peer_der.as_deref().and_then(cert_json);
    let alpn = common
        .alpn_protocol()
        .map(|p| String::from_utf8_lossy(p).to_string());
    let p = peer.unwrap_or_else(|| SocketAddr::from(([0, 0, 0, 0], 0)));
    let l = local.unwrap_or_else(|| SocketAddr::from(([0, 0, 0, 0], 0)));
    let info = SockInfo {
        alpn,
        protocol,
        cipher,
        servername,
        authorized,
        authorization_error: auth_err.as_ref().map(|e| e.code.clone()),
        authorization_message: auth_err.map(|e| e.message),
        peer_cert,
        remote_address: norm_ip(&p),
        remote_port: p.port(),
        local_address: norm_ip(&l),
        local_port: l.port(),
        family: family_of(&p),
    };
    HandshakeSummary {
        info_json: serde_json::to_string(&info).unwrap_or_default(),
        peer_der,
    }
}

// ---------------------------------------------------------------------------
// Socket registry + IO loop
// ---------------------------------------------------------------------------

enum Cmd {
    Write(Vec<u8>),
    End,
}

struct SockCtl {
    tx: mpsc::UnboundedSender<Cmd>,
    kill: watch::Sender<bool>,
}

static SOCKETS: Lazy<Mutex<HashMap<u64, SockCtl>>> = Lazy::new(|| Mutex::new(HashMap::new()));

fn register_socket(id: u64) -> (mpsc::UnboundedReceiver<Cmd>, watch::Sender<bool>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let (kill, _) = watch::channel(false);
    SOCKETS.lock().unwrap_or_else(|p| p.into_inner()).insert(
        id,
        SockCtl {
            tx,
            kill: kill.clone(),
        },
    );
    (rx, kill)
}

pub fn write(id: u64, bytes: Vec<u8>) -> bool {
    SOCKETS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&id)
        .map(|c| c.tx.send(Cmd::Write(bytes)).is_ok())
        .unwrap_or(false)
}

pub fn end(id: u64) {
    if let Some(c) = SOCKETS.lock().unwrap_or_else(|p| p.into_inner()).get(&id) {
        let _ = c.tx.send(Cmd::End);
    }
}

pub fn destroy(id: u64) {
    if let Some(c) = SOCKETS.lock().unwrap_or_else(|p| p.into_inner()).get(&id) {
        let _ = c.kill.send(true);
    }
}

pub(crate) async fn wait_true(rx: &mut watch::Receiver<bool>) {
    let _ = rx.wait_for(|v| *v).await;
}

fn error_json(e: &TlsErr) -> String {
    serde_json::to_string(e).unwrap_or_default()
}

/// How long a destroyed socket waits for its peer to close.
const DESTROY_LINGER: std::time::Duration = std::time::Duration::from_secs(1);

async fn run_io<S>(
    id: u64,
    stream: S,
    mut rx: mpsc::UnboundedReceiver<Cmd>,
    kill: watch::Sender<bool>,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static,
{
    let (mut rd, mut wr) = tokio::io::split(stream);
    let mut kill_r = kill.subscribe();
    let mut kill_w = kill.subscribe();
    let kill_for_reader = kill.clone();
    let kill_for_writer = kill.clone();

    let reader = async move {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            tokio::select! {
                _ = wait_true(&mut kill_r) => break,
                r = rd.read(&mut buf) => match r {
                    Ok(0) => { push(Event::new("end", id)); break; }
                    Ok(n) => push(Event::new("data", id).b(buf[..n].to_vec())),
                    Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                        push(Event::new("end", id));
                        break;
                    }
                    Err(e) => {
                        push(Event::new("error", id).s(error_json(&classify_io_error(&e, None))));
                        let _ = kill_for_reader.send(true);
                        break;
                    }
                }
            }
        }
        rd
    };

    let writer = async move {
        loop {
            tokio::select! {
                _ = wait_true(&mut kill_w) => break,
                cmd = rx.recv() => match cmd {
                    Some(Cmd::Write(bytes)) => {
                        let n = bytes.len();
                        let res = async { wr.write_all(&bytes).await?; wr.flush().await }.await;
                        match res {
                            Ok(()) => push(Event::new("written", id).n(n as i64)),
                            Err(e) => {
                                push(Event::new("error", id).s(error_json(&classify_io_error(&e, None))));
                                let _ = kill_for_writer.send(true);
                                break;
                            }
                        }
                    }
                    Some(Cmd::End) => {
                        let _ = wr.shutdown().await;
                        push(Event::new("endack", id));
                        break;
                    }
                    None => break,
                }
            }
        }
        wr
    };

    let (mut rd, mut wr) = tokio::join!(reader, writer);
    SOCKETS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&id);
    push(Event::new("close", id));

    // Closing a socket with unread data resets the peer. The native handshake
    // completes before JS sees `secureConnect`, so a `destroy()` in that callback
    // would give the peer an ECONNRESET that Node's never sees. Close cleanly.
    if *kill.borrow() {
        let _ = tokio::time::timeout(DESTROY_LINGER, async {
            let _ = wr.shutdown().await;
            let mut sink = [0u8; 4096];
            while matches!(rd.read(&mut sink).await, Ok(n) if n > 0) {}
        })
        .await;
    }
}

// ---------------------------------------------------------------------------
// Client connect
// ---------------------------------------------------------------------------

pub(crate) struct ClientConn {
    pub stream: tokio_rustls::client::TlsStream<TcpStream>,
    pub info_json: String,
    pub peer_der: Option<Vec<u8>>,
}

/// TCP connect + TLS handshake with Node verification semantics.
pub(crate) async fn client_handshake(opts: &TlsOptions) -> Result<ClientConn, TlsErr> {
    let client = build_client(opts)?;
    let timeout = Duration::from_millis(opts.connect_timeout_ms.unwrap_or(30_000));
    let host = opts.host.clone();
    let port = opts.port;
    let tcp = match tokio::time::timeout(timeout, TcpStream::connect((host.as_str(), port))).await {
        Ok(Ok(t)) => t,
        Ok(Err(e)) => return Err(classify_io_error(&e, None)),
        Err(_) => {
            return Err(TlsErr::new(
                "ETIMEDOUT",
                format!("connect ETIMEDOUT {host}:{port}"),
            ))
        }
    };
    let _ = tcp.set_nodelay(true);
    let peer = tcp.peer_addr().ok();
    let local = tcp.local_addr().ok();
    let connector = tokio_rustls::TlsConnector::from(client.config.clone());
    let recorded = || {
        client
            .verify_error
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    };
    let hs_timeout = Duration::from_millis(opts.handshake_timeout_ms.unwrap_or(120_000));
    let tls = match tokio::time::timeout(
        hs_timeout,
        connector.connect(client.server_name.clone(), tcp),
    )
    .await
    {
        Ok(Ok(t)) => t,
        Ok(Err(e)) => return Err(classify_io_error(&e, recorded())),
        Err(_) => {
            return Err(TlsErr::new(
                "ERR_TLS_HANDSHAKE_TIMEOUT",
                "TLS handshake timeout",
            ))
        }
    };
    let verify = recorded();
    let servername = opts
        .servername
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| Some(opts.host.clone()));
    let summary = summarize(
        tls.get_ref().1,
        servername,
        peer,
        local,
        verify.is_none(),
        verify,
    );
    Ok(ClientConn {
        stream: tls,
        info_json: summary.info_json,
        peer_der: summary.peer_der,
    })
}

pub fn connect(opts: TlsOptions) -> Result<u64, TlsErr> {
    build_client(&opts)?;
    let id = next_id();
    let (rx, kill) = register_socket(id);
    runtime().spawn(async move {
        let mut kill_rx = kill.subscribe();
        let handshake = tokio::select! {
            r = client_handshake(&opts) => Some(r),
            _ = wait_true(&mut kill_rx) => None,
        };
        let Some(handshake) = handshake else {
            SOCKETS
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&id);
            push(Event::new("close", id));
            return;
        };
        match handshake {
            Err(err) => {
                push(Event::new("error", id).s(error_json(&err)));
                SOCKETS
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&id);
                push(Event::new("close", id).n(1));
            }
            Ok(conn) => {
                let mut ev = Event::new("secure", id).s(conn.info_json);
                if let Some(der) = conn.peer_der {
                    ev = ev.b(der);
                }
                push(ev);
                run_io(id, conn.stream, rx, kill).await;
            }
        }
    });
    Ok(id)
}

// ---------------------------------------------------------------------------
// Server
// ---------------------------------------------------------------------------

struct ListenerCtl {
    kill: watch::Sender<bool>,
    tls: ServerTls,
}

static LISTENERS: Lazy<Mutex<HashMap<u64, ListenerCtl>>> = Lazy::new(|| Mutex::new(HashMap::new()));

pub fn bind_std(host: &str, port: u16) -> Result<std::net::TcpListener, TlsErr> {
    let try_bind = |h: &str| std::net::TcpListener::bind((h, port));
    let listener = if host.is_empty() {
        try_bind("::").or_else(|_| try_bind("0.0.0.0"))
    } else {
        try_bind(host)
    };
    let listener = listener.map_err(|e| classify_io_error(&e, None))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| classify_io_error(&e, None))?;
    Ok(listener)
}

pub fn listen(opts: ListenOptions) -> Result<ListenInfo, TlsErr> {
    let tls = build_server(&opts.tls)?;
    let std_listener = bind_std(&opts.host, opts.port)?;
    let addr = std_listener
        .local_addr()
        .map_err(|e| classify_io_error(&e, None))?;
    let id = next_id();
    let (kill, _) = watch::channel(false);
    LISTENERS.lock().unwrap_or_else(|p| p.into_inner()).insert(
        id,
        ListenerCtl {
            kill: kill.clone(),
            tls: tls.clone(),
        },
    );
    let handshake_timeout = Duration::from_millis(opts.tls.handshake_timeout_ms.unwrap_or(120_000));
    let mut kill_rx = kill.subscribe();
    runtime().spawn(async move {
        let listener = match tokio::net::TcpListener::from_std(std_listener) {
            Ok(l) => l,
            Err(e) => {
                push(Event::new("servererror", id).s(error_json(&classify_io_error(&e, None))));
                return;
            }
        };
        let acceptor = tokio_rustls::TlsAcceptor::from(tls.config.clone());
        loop {
            tokio::select! {
                _ = wait_true(&mut kill_rx) => break,
                accepted = listener.accept() => match accepted {
                    Ok((tcp, peer)) => {
                        let acceptor = acceptor.clone();
                        let tls = tls.clone();
                        tokio::spawn(async move {
                            accept_one(id, tcp, peer, acceptor, tls, handshake_timeout).await;
                        });
                    }
                    Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
                }
            }
        }
        drop(listener);
        LISTENERS
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&id);
        push(Event::new("serverclosed", id));
    });
    Ok(ListenInfo {
        id,
        port: addr.port(),
        address: norm_ip(&addr),
        family: family_of(&addr),
    })
}

pub(crate) struct ServerConn {
    pub stream: tokio_rustls::server::TlsStream<TcpStream>,
    pub info_json: String,
    pub peer_der: Option<Vec<u8>>,
}

pub(crate) async fn server_handshake(
    tcp: TcpStream,
    peer: SocketAddr,
    acceptor: &tokio_rustls::TlsAcceptor,
    tls: &ServerTls,
    handshake_timeout: Duration,
) -> Result<ServerConn, TlsErr> {
    let _ = tcp.set_nodelay(true);
    let local = tcp.local_addr().ok();
    let stream = match tokio::time::timeout(handshake_timeout, acceptor.accept(tcp)).await {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => return Err(classify_io_error(&e, None)),
        Err(_) => {
            return Err(TlsErr::new(
                "ERR_TLS_HANDSHAKE_TIMEOUT",
                "TLS handshake timeout",
            ))
        }
    };
    let conn = stream.get_ref().1;
    let sni = conn.server_name().map(|s| s.to_string());
    let (authorized, auth_err) = if tls.request_cert {
        match conn.peer_certificates().and_then(|c| c.first()) {
            None => (
                false,
                Some(VerifyError {
                    code: "UNABLE_TO_GET_ISSUER_CERT".into(),
                    message: "unable to get issuer certificate".into(),
                }),
            ),
            Some(leaf) => {
                let recorded = tls
                    .client_errors
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(leaf.as_ref());
                (recorded.is_none(), recorded)
            }
        }
    } else {
        (false, None)
    };
    let summary = summarize(conn, sni, Some(peer), local, authorized, auth_err);
    Ok(ServerConn {
        stream,
        info_json: summary.info_json,
        peer_der: summary.peer_der,
    })
}

async fn accept_one(
    server_id: u64,
    tcp: TcpStream,
    peer: SocketAddr,
    acceptor: tokio_rustls::TlsAcceptor,
    tls: ServerTls,
    handshake_timeout: Duration,
) {
    let conn = match server_handshake(tcp, peer, &acceptor, &tls, handshake_timeout).await {
        Ok(c) => c,
        Err(err) => {
            push(Event::new("tlserror", server_id).s(error_json(&err)));
            return;
        }
    };
    let socket_id = next_id();
    let (rx, kill) = register_socket(socket_id);
    let mut ev = Event::new("connection", server_id)
        .id2(socket_id)
        .s(conn.info_json);
    if let Some(der) = conn.peer_der {
        ev = ev.b(der);
    }
    push(ev);
    run_io(socket_id, conn.stream, rx, kill).await;
}

pub fn close_listener(id: u64) {
    if let Some(l) = LISTENERS.lock().unwrap_or_else(|p| p.into_inner()).get(&id) {
        let _ = l.kill.send(true);
    }
}

pub fn add_context(id: u64, ctx: SniContext) -> Result<(), TlsErr> {
    let tls = {
        let guard = LISTENERS.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .get(&id)
            .map(|l| l.tls.clone())
            .ok_or_else(|| TlsErr::new("ERR_SERVER_NOT_RUNNING", "server is not listening"))?
    };
    let ck = certified_key(&ctx.cert, &ctx.key, ctx.passphrase.as_deref())?;
    tls.resolver
        .inner
        .write()
        .unwrap_or_else(|p| p.into_inner())
        .by_name
        .insert(ctx.servername.to_ascii_lowercase(), ck);
    Ok(())
}

pub(crate) fn register_listener(id: u64, kill: watch::Sender<bool>, tls: ServerTls) {
    LISTENERS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(id, ListenerCtl { kill, tls });
}

pub(crate) fn unregister_listener(id: u64) {
    LISTENERS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&id);
}

pub(crate) fn error_json_pub(e: &TlsErr) -> String {
    error_json(e)
}

pub(crate) fn info_for_plain(peer: Option<SocketAddr>, local: Option<SocketAddr>) -> String {
    let p = peer.unwrap_or_else(|| SocketAddr::from(([0, 0, 0, 0], 0)));
    let l = local.unwrap_or_else(|| SocketAddr::from(([0, 0, 0, 0], 0)));
    serde_json::json!({
        "alpn": serde_json::Value::Null,
        "protocol": serde_json::Value::Null,
        "cipher": "",
        "authorized": false,
        "remoteAddress": norm_ip(&p),
        "remotePort": p.port(),
        "localAddress": norm_ip(&l),
        "localPort": l.port(),
        "family": family_of(&p),
    })
    .to_string()
}

pub(crate) fn listen_addr_info(addr: &SocketAddr, id: u64) -> ListenInfo {
    ListenInfo {
        id,
        port: addr.port(),
        address: norm_ip(addr),
        family: family_of(addr),
    }
}
