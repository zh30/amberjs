//! Node `crypto` key derivation: `pbkdf2`, `scrypt`, `hkdf` and their `Sync` forms.
//!
//! All derivation is done by OpenSSL. This module only converts arguments and
//! reports errors. Sync and callback results use Node `Buffer` when no encoding is given.
use super::child_process::child_process_bytes_to_v8_value;
use base64::{
    alphabet,
    engine::{general_purpose::GeneralPurpose, DecodePaddingMode, GeneralPurposeConfig},
    Engine,
};
use openssl::error::ErrorStack;
use openssl::hash::MessageDigest;
use openssl::md::Md;
use openssl::pkey::{Id, PKey};
use openssl::pkey_ctx::{HkdfMode, PkeyCtx};
use openssl::sign::Signer;
use rusty_v8 as v8;

const MAX_INT32: u32 = i32::MAX as u32;
/// Node rejects a longer `info`; OpenSSL 1.1 has the same limit.
const HKDF_MAX_INFO: usize = 1024;
const SCRYPT_DEFAULT_MAXMEM: u64 = 64 * 1024 * 1024;

const BASE64_LENIENT: GeneralPurposeConfig = GeneralPurposeConfig::new()
    .with_decode_padding_mode(DecodePaddingMode::Indifferent)
    .with_decode_allow_trailing_bits(true);
const BASE64_DECODE: GeneralPurpose = GeneralPurpose::new(&alphabet::STANDARD, BASE64_LENIENT);

#[derive(Debug, Clone, Copy)]
pub(super) enum ErrorKind {
    Error,
    Type,
    Range,
}

/// A failure that becomes a JavaScript exception with a Node-style `code`.
#[derive(Debug)]
pub(super) struct CryptoError {
    kind: ErrorKind,
    code: String,
    message: String,
}

impl CryptoError {
    pub(super) fn new(
        kind: ErrorKind,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            code: code.into(),
            message: message.into(),
        }
    }

    fn operation(context: &str, stack: ErrorStack) -> Self {
        Self::new(
            ErrorKind::Error,
            "ERR_CRYPTO_OPERATION_FAILED",
            format!("{context}: {stack}"),
        )
    }

    pub(super) fn to_exception<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
    ) -> v8::Local<'s, v8::Value> {
        let message = v8::String::new(scope, &self.message).unwrap();
        let exception = match self.kind {
            ErrorKind::Error => v8::Exception::error(scope, message),
            ErrorKind::Type => v8::Exception::type_error(scope, message),
            ErrorKind::Range => v8::Exception::range_error(scope, message),
        };
        if let Some(object) = exception.to_object(scope) {
            let key = v8::String::new(scope, "code").unwrap();
            let code = v8::String::new(scope, &self.code).unwrap();
            object.set(scope, key.into(), code.into());
        }
        exception
    }

    pub(super) fn throw(&self, scope: &mut v8::PinScope) {
        let exception = self.to_exception(scope);
        scope.throw_exception(exception);
    }
}

pub(super) fn set_method(
    scope: &mut v8::PinScope,
    target: v8::Local<v8::Object>,
    name: &str,
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
) {
    let key = v8::String::new(scope, name).unwrap();
    let function = v8::Function::new(scope, callback).unwrap();
    function.set_name(key);
    target.set(scope, key.into(), function.into());
}

fn decode_string(text: String, encoding: &str) -> Result<Vec<u8>, CryptoError> {
    let invalid = |detail: String| {
        CryptoError::new(
            ErrorKind::Type,
            "ERR_INVALID_ARG_VALUE",
            format!("Invalid {encoding} string: {detail}"),
        )
    };
    match encoding.to_ascii_lowercase().as_str() {
        "utf8" | "utf-8" | "buffer" => Ok(text.into_bytes()),
        "hex" => hex::decode(&text).map_err(|error| invalid(error.to_string())),
        // Node accepts both alphabets, padded or not, under either name.
        "base64" | "base64url" => BASE64_DECODE
            .decode(text.replace('-', "+").replace('_', "/"))
            .map_err(|error| invalid(error.to_string())),
        "latin1" | "binary" | "ascii" => Ok(text.encode_utf16().map(|unit| unit as u8).collect()),
        _ => Err(unknown_encoding(encoding)),
    }
}

pub(super) fn unknown_encoding(encoding: &str) -> CryptoError {
    CryptoError::new(
        ErrorKind::Type,
        "ERR_UNKNOWN_ENCODING",
        format!("Unknown encoding: {encoding}"),
    )
}

/// Reads a string (decoded with `encoding`, UTF-8 by default), an `ArrayBuffer`,
/// or the exact window of a `Buffer` / `TypedArray` / `DataView`. Any other value
/// is rejected: stringifying it would derive a valid-looking key from wrong bytes.
pub(super) fn bytes_arg(
    scope: &mut v8::PinScope,
    value: v8::Local<v8::Value>,
    name: &str,
    encoding: Option<&str>,
) -> Result<Vec<u8>, CryptoError> {
    if value.is_string() {
        let text = value.to_rust_string_lossy(scope);
        return decode_string(text, encoding.unwrap_or("utf8"));
    }
    if let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(value) {
        let mut bytes = vec![0u8; view.byte_length()];
        let copied = view.copy_contents(&mut bytes);
        bytes.truncate(copied);
        return Ok(bytes);
    }
    if let Ok(buffer) = v8::Local::<v8::ArrayBuffer>::try_from(value) {
        let length = buffer.byte_length();
        let view = v8::Uint8Array::new(scope, buffer, 0, length).unwrap();
        let mut bytes = vec![0u8; length];
        view.copy_contents(&mut bytes);
        return Ok(bytes);
    }
    Err(CryptoError::new(
        ErrorKind::Type,
        "ERR_INVALID_ARG_TYPE",
        format!(
            "The \"{name}\" argument must be of type string or an instance of ArrayBuffer, \
             Buffer, TypedArray, or DataView."
        ),
    ))
}

pub(super) fn integer_arg(
    value: v8::Local<v8::Value>,
    name: &str,
    min: i64,
    max: i64,
) -> Result<i64, CryptoError> {
    let Ok(number) = v8::Local::<v8::Number>::try_from(value) else {
        return Err(CryptoError::new(
            ErrorKind::Type,
            "ERR_INVALID_ARG_TYPE",
            format!("The \"{name}\" argument must be of type number."),
        ));
    };
    let number = number.value();
    if number.fract() != 0.0 || !(min as f64..=max as f64).contains(&number) {
        return Err(CryptoError::new(
            ErrorKind::Range,
            "ERR_OUT_OF_RANGE",
            format!(
                "The value of \"{name}\" is out of range. It must be an integer >= {min} && <= {max}. \
                 Received {number}"
            ),
        ));
    }
    Ok(number as i64)
}

fn digest_arg(
    scope: &mut v8::PinScope,
    value: v8::Local<v8::Value>,
) -> Result<MessageDigest, CryptoError> {
    if !value.is_string() {
        return Err(CryptoError::new(
            ErrorKind::Type,
            "ERR_INVALID_ARG_TYPE",
            "The \"digest\" argument must be of type string.",
        ));
    }
    let name = value.to_rust_string_lossy(scope);
    MessageDigest::from_name(&name).ok_or_else(|| {
        CryptoError::new(
            ErrorKind::Type,
            "ERR_CRYPTO_INVALID_DIGEST",
            format!("Unsupported digest algorithm: {name}"),
        )
    })
}

fn check_length_argument(bytes: &[u8], name: &str) -> Result<(), CryptoError> {
    if bytes.len() <= MAX_INT32 as usize {
        return Ok(());
    }
    Err(CryptoError::new(
        ErrorKind::Range,
        "ERR_OUT_OF_RANGE",
        format!("{name} is too big"),
    ))
}

fn empty_output() -> CryptoError {
    CryptoError::new(
        ErrorKind::Error,
        "ERR_CRYPTO_OPERATION_FAILED",
        "Deriving bits failed: keylen must be greater than zero",
    )
}

fn pbkdf2(
    password: &[u8],
    salt: &[u8],
    iterations: usize,
    keylen: usize,
    digest: MessageDigest,
) -> Result<Vec<u8>, CryptoError> {
    check_length_argument(password, "password")?;
    check_length_argument(salt, "salt")?;
    if keylen == 0 {
        return Err(empty_output());
    }
    let mut key = vec![0u8; keylen];
    openssl::pkcs5::pbkdf2_hmac(password, salt, iterations, digest, &mut key)
        .map_err(|error| CryptoError::operation("pbkdf2", error))?;
    Ok(key)
}

pub(crate) fn hkdf_derive_bytes(
    digest: MessageDigest,
    ikm: &[u8],
    salt: &[u8],
    info: &[u8],
    keylen: usize,
) -> Result<Vec<u8>, String> {
    hkdf(digest, ikm, salt, info, keylen).map_err(|error| error.message)
}

fn hkdf(
    digest: MessageDigest,
    ikm: &[u8],
    salt: &[u8],
    info: &[u8],
    keylen: usize,
) -> Result<Vec<u8>, CryptoError> {
    check_length_argument(ikm, "ikm")?;
    check_length_argument(salt, "salt")?;
    if info.len() > HKDF_MAX_INFO {
        return Err(CryptoError::new(
            ErrorKind::Range,
            "ERR_OUT_OF_RANGE",
            format!(
                "The value of \"info\" is out of range. It must not contain more than \
                 {HKDF_MAX_INFO} bytes. Received {}",
                info.len()
            ),
        ));
    }
    // RFC 5869 section 2.3: L <= 255 * HashLen.
    if keylen > 255 * digest.size() {
        return Err(CryptoError::new(
            ErrorKind::Range,
            "ERR_CRYPTO_INVALID_KEYLEN",
            "Invalid key length",
        ));
    }
    if keylen == 0 {
        return Err(empty_output());
    }

    let derive = || -> Result<Vec<u8>, ErrorStack> {
        // Extract is one HMAC call. OpenSSL's combined mode refuses an empty
        // `ikm`, which Node accepts, so extract and expand run separately.
        // RFC 5869 section 2.2 defines an empty salt as HashLen zero bytes; the
        // empty form is an allocation failure in OpenSSL 3.0.
        let zero_salt = vec![0u8; digest.size()];
        let salt_key = PKey::hmac(if salt.is_empty() { &zero_salt } else { salt })?;
        let mut extract = Signer::new(digest, &salt_key)?;
        let prk = extract.sign_oneshot_to_vec(ikm)?;

        let mut expand = PkeyCtx::new_id(Id::HKDF)?;
        expand.derive_init()?;
        expand.set_hkdf_mode(HkdfMode::EXPAND_ONLY)?;
        expand.set_hkdf_md(Md::from_nid(digest.type_()).ok_or_else(ErrorStack::get)?)?;
        expand.set_hkdf_key(&prk)?;
        expand.add_hkdf_info(info)?;
        let mut key = vec![0u8; keylen];
        expand.derive(Some(&mut key))?;
        Ok(key)
    };
    derive().map_err(|error| CryptoError::operation("hkdf", error))
}

fn pbkdf2_from_args(
    scope: &mut v8::PinScope,
    args: &v8::FunctionCallbackArguments,
) -> Result<Vec<u8>, CryptoError> {
    let digest = digest_arg(scope, args.get(4))?;
    let password = bytes_arg(scope, args.get(0), "password", None)?;
    let salt = bytes_arg(scope, args.get(1), "salt", None)?;
    let iterations = integer_arg(args.get(2), "iterations", 1, MAX_INT32.into())?;
    let keylen = integer_arg(args.get(3), "keylen", 0, MAX_INT32.into())?;
    pbkdf2(
        &password,
        &salt,
        iterations as usize,
        keylen as usize,
        digest,
    )
}

/// `ikm` may also be a secret KeyObject, which Amber stores as base64 in `pem`.
fn hkdf_key_arg(
    scope: &mut v8::PinScope,
    value: v8::Local<v8::Value>,
) -> Result<Vec<u8>, CryptoError> {
    if value.is_object() && !value.is_array_buffer() && !value.is_array_buffer_view() {
        let object = v8::Local::<v8::Object>::try_from(value).unwrap();
        let property = |name: &str| {
            let key = v8::String::new(scope, name).unwrap();
            object
                .get(scope, key.into())
                .filter(|value| value.is_string())
                .map(|value| value.to_rust_string_lossy(scope))
        };
        if property("type").as_deref() == Some("secret") {
            if let Some(encoded) = property("pem") {
                return decode_string(encoded, "base64");
            }
        }
    }
    bytes_arg(scope, value, "ikm", None)
}

fn hkdf_from_args(
    scope: &mut v8::PinScope,
    args: &v8::FunctionCallbackArguments,
) -> Result<Vec<u8>, CryptoError> {
    let digest = digest_arg(scope, args.get(0))?;
    let ikm = hkdf_key_arg(scope, args.get(1))?;
    let salt = bytes_arg(scope, args.get(2), "salt", None)?;
    let info = bytes_arg(scope, args.get(3), "info", None)?;
    let keylen = integer_arg(args.get(4), "length", 0, MAX_INT32.into())?;
    hkdf(digest, &ikm, &salt, &info, keylen as usize)
}

/// Reads one scrypt option under its short name or its long alias. Zero selects
/// the default, as in Node.
fn scrypt_option(
    scope: &mut v8::PinScope,
    options: v8::Local<v8::Object>,
    names: &[&str],
    max: i64,
) -> Result<Option<u64>, CryptoError> {
    let mut found = None;
    for name in names {
        let key = v8::String::new(scope, name).unwrap();
        let Some(value) = options.get(scope, key.into()) else {
            continue;
        };
        if value.is_undefined() {
            continue;
        }
        if found.is_some() {
            return Err(CryptoError::new(
                ErrorKind::Error,
                "ERR_CRYPTO_SCRYPT_INVALID_PARAMETER",
                "Invalid scrypt parameter",
            ));
        }
        found = Some(integer_arg(value, name, 0, max)? as u64);
    }
    Ok(found.filter(|value| *value != 0))
}

fn scrypt_from_args(
    scope: &mut v8::PinScope,
    args: &v8::FunctionCallbackArguments,
) -> Result<Vec<u8>, CryptoError> {
    const MAX_UINT32: i64 = u32::MAX as i64;
    const MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;

    let password = bytes_arg(scope, args.get(0), "password", None)?;
    let salt = bytes_arg(scope, args.get(1), "salt", None)?;
    let keylen = integer_arg(args.get(2), "keylen", 0, MAX_INT32.into())?;

    let (mut n, mut r, mut p, mut maxmem) = (16384, 8, 1, SCRYPT_DEFAULT_MAXMEM);
    let options = args.get(3);
    if options.is_object() && !options.is_function() {
        let options = v8::Local::<v8::Object>::try_from(options).unwrap();
        n = scrypt_option(scope, options, &["N", "cost"], MAX_UINT32)?.unwrap_or(n);
        r = scrypt_option(scope, options, &["r", "blockSize"], MAX_UINT32)?.unwrap_or(r);
        p = scrypt_option(scope, options, &["p", "parallelization"], MAX_UINT32)?.unwrap_or(p);
        maxmem = scrypt_option(scope, options, &["maxmem"], MAX_SAFE_INTEGER)?.unwrap_or(maxmem);
    }

    let mut key = vec![0u8; keylen as usize];
    openssl::pkcs5::scrypt(&password, &salt, n, r, p, maxmem, &mut key).map_err(|error| {
        CryptoError::new(
            ErrorKind::Range,
            "ERR_CRYPTO_INVALID_SCRYPT_PARAMS",
            format!("Invalid scrypt params: {error}"),
        )
    })?;
    Ok(key)
}

fn to_buffer_value<'s>(scope: &mut v8::PinScope<'s, '_>, bytes: &[u8]) -> v8::Local<'s, v8::Value> {
    child_process_bytes_to_v8_value(scope, bytes, None)
}

fn return_or_throw(
    scope: &mut v8::PinScope,
    result: Result<Vec<u8>, CryptoError>,
    mut retval: v8::ReturnValue,
) {
    match result {
        Ok(key) => retval.set(to_buffer_value(scope, &key)),
        Err(error) => error.throw(scope),
    }
}

/// The derivation runs on the calling thread and the promise is already settled
/// when it is returned.
fn return_promise(
    scope: &mut v8::PinScope,
    result: Result<Vec<u8>, CryptoError>,
    mut retval: v8::ReturnValue,
) {
    let Some(resolver) = v8::PromiseResolver::new(scope) else {
        return;
    };
    match result {
        Ok(key) => {
            let key = to_buffer_value(scope, &key);
            resolver.resolve(scope, key);
        }
        Err(error) => {
            let exception = error.to_exception(scope);
            resolver.reject(scope, exception);
        }
    }
    retval.set(resolver.get_promise(scope).into());
}

fn pbkdf2_sync_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    let result = pbkdf2_from_args(scope, &args);
    return_or_throw(scope, result, retval);
}

fn pbkdf2_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    let result = pbkdf2_from_args(scope, &args);
    return_promise(scope, result, retval);
}

fn hkdf_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    let result = hkdf_from_args(scope, &args);
    return_or_throw(scope, result, retval);
}

fn scrypt_sync_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    let result = scrypt_from_args(scope, &args);
    return_or_throw(scope, result, retval);
}

fn scrypt_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    let callback = if args.length() >= 5 {
        args.get(4)
    } else {
        args.get(3)
    };
    let callback = match v8::Local::<v8::Function>::try_from(callback) {
        Ok(callback) => callback,
        Err(_) if args.length() >= 5 => {
            CryptoError::new(
                ErrorKind::Type,
                "ERR_INVALID_ARG_TYPE",
                "scrypt: callback must be a function",
            )
            .throw(scope);
            return;
        }
        Err(_) => {
            let result = scrypt_from_args(scope, &args);
            return_promise(scope, result, retval);
            return;
        }
    };

    let null = v8::null(scope).into();
    let callback_args = match scrypt_from_args(scope, &args) {
        Ok(key) => [null, to_buffer_value(scope, &key)],
        Err(error) => [error.to_exception(scope), null],
    };
    let receiver = v8::undefined(scope).into();
    callback.call(scope, receiver, &callback_args);
}

pub(crate) fn set_kdf_methods(scope: &mut v8::PinScope, crypto: v8::Local<v8::Object>) {
    set_method(scope, crypto, "pbkdf2Sync", pbkdf2_sync_callback);
    set_method(scope, crypto, "pbkdf2", pbkdf2_callback);
    set_method(scope, crypto, "scryptSync", scrypt_sync_callback);
    set_method(scope, crypto, "scrypt", scrypt_callback);
    set_method(scope, crypto, "hkdfSync", hkdf_callback);
    set_method(scope, crypto, "hkdf", hkdf_callback);
}
