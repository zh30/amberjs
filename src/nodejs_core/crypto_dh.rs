//! Node `crypto.createDiffieHellman`: finite-field Diffie-Hellman over OpenSSL.
//!
//! An instance keeps `p`, `g` and its keys as big-endian bytes in V8 private
//! properties, so scripts cannot read or change them except through the methods
//! and they are collected together with the object.
use super::child_process::child_process_bytes_to_v8_value;
use super::crypto_kdf::{
    bytes_arg, integer_arg, set_method, unknown_encoding, CryptoError, ErrorKind,
};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use openssl::bn::BigNum;
use openssl::derive::Deriver;
use openssl::dh::Dh;
use openssl::error::ErrorStack;
use openssl::pkey::{PKey, Params, Private};
use rusty_v8 as v8;

const PRIME: &str = "amberjs:dh:prime";
const GENERATOR: &str = "amberjs:dh:generator";
const PUBLIC_KEY: &str = "amberjs:dh:publicKey";
const PRIVATE_KEY: &str = "amberjs:dh:privateKey";

const DEFAULT_GENERATOR: u32 = 2;

fn openssl_error(context: &str, stack: ErrorStack) -> CryptoError {
    // Node derives the code from the reason, for example ERR_OSSL_DH_MODULUS_TOO_SMALL.
    let code = stack
        .errors()
        .iter()
        .find(|error| error.library() == Some("Diffie-Hellman routines"))
        .and_then(|error| error.reason())
        .map(|reason| {
            format!(
                "ERR_OSSL_DH_{}",
                reason.to_ascii_uppercase().replace(' ', "_")
            )
        })
        .unwrap_or_else(|| "ERR_CRYPTO_OPERATION_FAILED".to_string());
    CryptoError::new(ErrorKind::Error, code, format!("{context}: {stack}"))
}

fn invalid_state(message: &str) -> CryptoError {
    CryptoError::new(ErrorKind::Error, "ERR_CRYPTO_INVALID_STATE", message)
}

struct Group {
    prime: BigNum,
    generator: BigNum,
}

impl Group {
    fn params(&self) -> Result<Dh<Params>, ErrorStack> {
        Dh::from_pqg(self.prime.to_owned()?, None, self.generator.to_owned()?)
    }

    /// Returns `(public, private)`. An existing private key is kept and only its
    /// public key is computed, as in Node.
    fn generate_keys(&self, private: Option<&[u8]>) -> Result<(Vec<u8>, Vec<u8>), ErrorStack> {
        let key = match private {
            Some(private) => self
                .params()?
                .set_private_key(BigNum::from_slice(private)?)?,
            None => self.params()?.generate_key()?,
        };
        Ok((key.public_key().to_vec(), key.private_key().to_vec()))
    }

    fn check_peer(&self, peer: &BigNum) -> Result<(), CryptoError> {
        let bounds = || -> Result<(BigNum, BigNum), ErrorStack> {
            let mut last = self.prime.to_owned()?;
            last.sub_word(1)?;
            Ok((BigNum::from_u32(1)?, last))
        };
        let (first, last) = bounds().map_err(|error| openssl_error("computeSecret", error))?;
        // 0, 1 and p-1 force a predictable secret; values >= p are not reduced.
        let message = if *peer <= first {
            "Supplied key is too small"
        } else if *peer >= last {
            "Supplied key is too large"
        } else {
            return Ok(());
        };
        Err(CryptoError::new(
            ErrorKind::Range,
            "ERR_CRYPTO_INVALID_KEYLEN",
            message,
        ))
    }

    fn compute_secret(
        &self,
        public: Option<&[u8]>,
        private: &[u8],
        peer: BigNum,
    ) -> Result<Vec<u8>, ErrorStack> {
        let private = BigNum::from_slice(private)?;
        let own: Dh<Private> = match public {
            Some(public) => self
                .params()?
                .set_key(BigNum::from_slice(public)?, private)?,
            None => self.params()?.set_private_key(private)?,
        };
        let own = PKey::from_dh(own)?;
        let peer = PKey::from_dh(self.params()?.set_public_key(peer)?)?;

        // Not `Dh::compute_key`: OpenSSL strips leading zero bytes there and the
        // crate drops the returned length, so about 1 in 256 secrets is misaligned.
        let mut deriver = Deriver::new(&own)?;
        deriver.set_peer(&peer)?;
        let secret = deriver.derive_to_vec()?;

        // Node always returns a secret as long as the prime.
        let mut padded = vec![0u8; self.prime.num_bytes() as usize - secret.len()];
        padded.extend_from_slice(&secret);
        Ok(padded)
    }
}

fn private_name<'s>(scope: &mut v8::PinScope<'s, '_>, name: &str) -> v8::Local<'s, v8::Private> {
    let name = v8::String::new(scope, name).unwrap();
    v8::Private::for_api(scope, Some(name))
}

fn store(scope: &mut v8::PinScope, dh: v8::Local<v8::Object>, name: &str, bytes: Vec<u8>) {
    let store = v8::ArrayBuffer::new_backing_store_from_vec(bytes).make_shared();
    let value = v8::ArrayBuffer::with_backing_store(scope, &store);
    let key = private_name(scope, name);
    dh.set_private(scope, key, value.into());
}

fn load(
    scope: &mut v8::PinScope,
    dh: v8::Local<v8::Object>,
    name: &str,
) -> Result<Option<Vec<u8>>, CryptoError> {
    let key = private_name(scope, name);
    match dh.get_private(scope, key) {
        Some(value) if value.is_array_buffer() => bytes_arg(scope, value, name, None).map(Some),
        _ => Ok(None),
    }
}

fn load_group(scope: &mut v8::PinScope, dh: v8::Local<v8::Object>) -> Result<Group, CryptoError> {
    let (Some(prime), Some(generator)) = (load(scope, dh, PRIME)?, load(scope, dh, GENERATOR)?)
    else {
        return Err(CryptoError::new(
            ErrorKind::Type,
            "ERR_INVALID_THIS",
            "Value of \"this\" must be of type DiffieHellman",
        ));
    };
    let parse = || -> Result<Group, ErrorStack> {
        Ok(Group {
            prime: BigNum::from_slice(&prime)?,
            generator: BigNum::from_slice(&generator)?,
        })
    };
    parse().map_err(|error| openssl_error("DiffieHellman", error))
}

/// `None` means "return a Buffer".
fn encoding_arg(scope: &mut v8::PinScope, value: v8::Local<v8::Value>) -> Option<String> {
    if !value.boolean_value(scope) {
        return None;
    }
    let encoding = value.to_rust_string_lossy(scope);
    (encoding != "buffer").then_some(encoding)
}

fn encode<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: &[u8],
    encoding: Option<&str>,
) -> Result<v8::Local<'s, v8::Value>, CryptoError> {
    let Some(encoding) = encoding else {
        return Ok(child_process_bytes_to_v8_value(scope, bytes, None));
    };
    let text = match encoding.to_ascii_lowercase().as_str() {
        "hex" => hex::encode(bytes),
        "base64" => STANDARD.encode(bytes),
        "base64url" => URL_SAFE_NO_PAD.encode(bytes),
        "latin1" | "binary" => bytes.iter().map(|&byte| byte as char).collect(),
        "utf8" | "utf-8" => String::from_utf8_lossy(bytes).into_owned(),
        _ => return Err(unknown_encoding(encoding)),
    };
    Ok(v8::String::new(scope, &text).unwrap().into())
}

fn finish<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<v8::Local<'s, v8::Value>, CryptoError>,
    mut retval: v8::ReturnValue,
) {
    match result {
        Ok(value) => retval.set(value),
        Err(error) => error.throw(scope),
    }
}

fn is_encoding_name(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "utf8"
            | "utf-8"
            | "hex"
            | "base64"
            | "base64url"
            | "latin1"
            | "binary"
            | "ascii"
            | "ucs2"
            | "ucs-2"
            | "utf16le"
            | "utf-16le"
            | "buffer"
    )
}

fn bad_generator() -> CryptoError {
    CryptoError::new(
        ErrorKind::Error,
        "ERR_OSSL_DH_BAD_GENERATOR",
        "createDiffieHellman: bad generator",
    )
}

fn numeric_generator(value: v8::Local<v8::Value>) -> Result<u32, CryptoError> {
    match integer_arg(value, "generator", i32::MIN.into(), i32::MAX.into())? {
        0 => Ok(DEFAULT_GENERATOR),
        generator if generator > 1 => Ok(generator as u32),
        _ => Err(bad_generator()),
    }
}

/// `(primeLength[, generator])` or
/// `(prime[, primeEncoding][, generator][, generatorEncoding])`.
fn group_from_args(
    scope: &mut v8::PinScope,
    args: &v8::FunctionCallbackArguments,
) -> Result<Group, CryptoError> {
    let openssl = |error| openssl_error("createDiffieHellman", error);
    let size_or_prime = args.get(0);

    if size_or_prime.is_number() {
        let bits = integer_arg(size_or_prime, "sizeOrKey", 0, i32::MAX.into())?;
        let generator = if args.get(1).boolean_value(scope) {
            numeric_generator(args.get(1))?
        } else {
            DEFAULT_GENERATOR
        };
        let params = Dh::generate_params(bits as u32, generator).map_err(openssl)?;
        return Ok(Group {
            prime: params.prime_p().to_owned().map_err(openssl)?,
            generator: params.generator().to_owned().map_err(openssl)?,
        });
    }

    let mut prime_encoding = None;
    let (mut generator, mut generator_encoding) = (args.get(1), args.get(2));
    let skipped = generator.is_null_or_undefined();
    let encoding_name = generator
        .is_string()
        .then(|| generator.to_rust_string_lossy(scope))
        .filter(|name| is_encoding_name(name));
    if skipped || encoding_name.is_some() {
        prime_encoding = encoding_name;
        (generator, generator_encoding) = (args.get(2), args.get(3));
    }

    let prime = bytes_arg(scope, size_or_prime, "sizeOrKey", prime_encoding.as_deref())?;
    let prime = BigNum::from_slice(&prime).map_err(openssl)?;
    if prime.num_bits() == 0 {
        return Err(CryptoError::new(
            ErrorKind::Type,
            "ERR_INVALID_ARG_VALUE",
            "createDiffieHellman: the prime is empty or zero",
        ));
    }

    let generator = if !generator.boolean_value(scope) {
        BigNum::from_u32(DEFAULT_GENERATOR)
    } else if generator.is_number() {
        BigNum::from_u32(numeric_generator(generator)?)
    } else {
        let encoding = encoding_arg(scope, generator_encoding);
        let generator = bytes_arg(scope, generator, "generator", encoding.as_deref())?;
        BigNum::from_slice(&generator)
    }
    .map_err(openssl)?;
    if generator.num_bits() <= 1 {
        return Err(bad_generator());
    }
    Ok(Group { prime, generator })
}

fn create_diffie_hellman_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let group = match group_from_args(scope, &args) {
        Ok(group) => group,
        Err(error) => return error.throw(scope),
    };
    let dh = v8::Object::new(scope);
    store(scope, dh, PRIME, group.prime.to_vec());
    store(scope, dh, GENERATOR, group.generator.to_vec());

    set_method(scope, dh, "generateKeys", generate_keys_callback);
    set_method(scope, dh, "computeSecret", compute_secret_callback);
    set_method(scope, dh, "getPrime", get_prime_callback);
    set_method(scope, dh, "getGenerator", get_generator_callback);
    set_method(scope, dh, "getPublicKey", get_public_key_callback);
    set_method(scope, dh, "getPrivateKey", get_private_key_callback);
    set_method(scope, dh, "setPublicKey", set_public_key_callback);
    set_method(scope, dh, "setPrivateKey", set_private_key_callback);

    let getter = v8::Function::new(scope, verify_error_callback).unwrap();
    let mut descriptor =
        v8::PropertyDescriptor::new_from_get_set(getter.into(), v8::undefined(scope).into());
    // Not enumerable: the check is a primality test, too slow for object printing.
    descriptor.set_enumerable(false);
    let key = v8::String::new(scope, "verifyError").unwrap();
    dh.define_property(scope, key.into(), &descriptor);

    retval.set(dh.into());
}

fn generate_keys_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    let this = args.this();
    let encoding = encoding_arg(scope, args.get(0));
    let result = load_group(scope, this).and_then(|group| {
        let private = load(scope, this, PRIVATE_KEY)?;
        let (public, private) = group
            .generate_keys(private.as_deref())
            .map_err(|error| openssl_error("Key generation failed", error))?;
        let value = encode(scope, &public, encoding.as_deref())?;
        store(scope, this, PUBLIC_KEY, public);
        store(scope, this, PRIVATE_KEY, private);
        Ok(value)
    });
    finish(scope, result, retval);
}

fn compute_secret_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    let this = args.this();
    let input_encoding = encoding_arg(scope, args.get(1));
    let output_encoding = encoding_arg(scope, args.get(2));
    let result = load_group(scope, this).and_then(|group| {
        let peer = bytes_arg(scope, args.get(0), "key", input_encoding.as_deref())?;
        let peer =
            BigNum::from_slice(&peer).map_err(|error| openssl_error("computeSecret", error))?;
        group.check_peer(&peer)?;
        // Node returns an empty or all-zero Buffer here. That is not a secret.
        let private = load(scope, this, PRIVATE_KEY)?.ok_or_else(no_private_key)?;
        let public = load(scope, this, PUBLIC_KEY)?;
        let secret = group
            .compute_secret(public.as_deref(), &private, peer)
            .map_err(|error| openssl_error("computeSecret", error))?;
        encode(scope, &secret, output_encoding.as_deref())
    });
    finish(scope, result, retval);
}

fn no_private_key() -> CryptoError {
    invalid_state("No private key - did you forget to generate one?")
}

fn return_stored(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
    name: &str,
    missing: impl FnOnce() -> CryptoError,
) {
    let this = args.this();
    let encoding = encoding_arg(scope, args.get(0));
    let result = load_group(scope, this).and_then(|_| {
        let bytes = load(scope, this, name)?.ok_or_else(missing)?;
        encode(scope, &bytes, encoding.as_deref())
    });
    finish(scope, result, retval);
}

fn get_prime_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    return_stored(scope, args, retval, PRIME, || invalid_state("p is null"));
}

fn get_generator_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    return_stored(scope, args, retval, GENERATOR, || {
        invalid_state("g is null")
    });
}

fn get_public_key_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    return_stored(scope, args, retval, PUBLIC_KEY, || {
        invalid_state("No public key - did you forget to generate one?")
    });
}

fn get_private_key_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    return_stored(scope, args, retval, PRIVATE_KEY, no_private_key);
}

fn store_key(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
    name: &str,
) {
    let this = args.this();
    let encoding = encoding_arg(scope, args.get(1));
    let result = load_group(scope, this).and_then(|_| {
        let key = bytes_arg(scope, args.get(0), "key", encoding.as_deref())?;
        let key = BigNum::from_slice(&key).map_err(|error| openssl_error("set key", error))?;
        if key.num_bits() == 0 {
            return Err(CryptoError::new(
                ErrorKind::Range,
                "ERR_CRYPTO_INVALID_KEYLEN",
                "Supplied key is too small",
            ));
        }
        store(scope, this, name, key.to_vec());
        Ok(v8::Local::new(scope, this).into())
    });
    finish(scope, result, retval);
}

fn set_public_key_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    store_key(scope, args, retval, PUBLIC_KEY);
}

fn set_private_key_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    store_key(scope, args, retval, PRIVATE_KEY);
}

/// Returns 0 for good parameters, like Node. The crate does not expose which
/// `DH_check` flags failed, so bad parameters throw instead of reporting a made-up
/// code or a falsy value that callers would read as "safe".
fn verify_error_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    let result = load_group(scope, args.this()).and_then(|group| {
        match group.params().and_then(|params| params.check_key()) {
            Ok(true) => Ok(v8::Integer::new(scope, 0).into()),
            Ok(false) => Err(CryptoError::new(
                ErrorKind::Error,
                "ERR_CRYPTO_OPERATION_FAILED",
                "Diffie-Hellman parameters failed OpenSSL's DH_check; \
                 Amber does not report the individual verifyError flags",
            )),
            Err(error) => Err(openssl_error("verifyError", error)),
        }
    });
    finish(scope, result, retval);
}

pub(crate) fn set_diffie_hellman_method(scope: &mut v8::PinScope, crypto: v8::Local<v8::Object>) {
    set_method(
        scope,
        crypto,
        "createDiffieHellman",
        create_diffie_hellman_callback,
    );
}
