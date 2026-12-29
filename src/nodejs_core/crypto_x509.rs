//! Node `crypto.X509Certificate` (Preview).
use openssl::hash::MessageDigest;
use openssl::x509::X509;
use rusty_v8 as v8;

fn parse_x509_from_buffer(bytes: &[u8]) -> Result<X509, String> {
    if let Ok(cert) = X509::from_pem(bytes) {
        return Ok(cert);
    }
    X509::from_der(bytes).map_err(|error| format!("Invalid X.509 certificate: {}", error))
}

fn dn_string(name: &openssl::x509::X509NameRef) -> String {
    name.entries()
        .map(|entry| {
            entry
                .data()
                .as_utf8()
                .map(|s| s.to_string())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_asn1_time(time: &openssl::asn1::Asn1TimeRef) -> String {
    time.to_string()
}

fn fingerprint_hex(cert: &X509, digest: MessageDigest) -> Result<String, String> {
    let digest = cert
        .digest(digest)
        .map_err(|error| format!("fingerprint failed: {}", error))?;
    let hex = hex::encode(digest).to_uppercase();
    Ok(hex
        .as_bytes()
        .chunks(2)
        .map(|pair| std::str::from_utf8(pair).unwrap_or(""))
        .collect::<Vec<_>>()
        .join(":"))
}

fn set_cert_on_instance(scope: &mut v8::PinScope, obj: v8::Local<v8::Object>, cert: X509) {
    let der = cert.to_der().unwrap_or_default();
    let raw_key = v8::String::new(scope, "_rawDer").unwrap();
    let raw_buffer = v8::ArrayBuffer::new(scope, der.len());
    if !der.is_empty() {
        let store = raw_buffer.get_backing_store();
        if let Some(ptr) = store.data().map(|p| p.as_ptr() as *mut u8) {
            if !ptr.is_null() {
                unsafe {
                    std::ptr::copy_nonoverlapping(der.as_ptr(), ptr, der.len());
                }
            }
        }
    }
    obj.set(scope, raw_key.into(), raw_buffer.into());

    let subject_key = v8::String::new(scope, "_subject").unwrap();
    let subject = v8::String::new(scope, &dn_string(cert.subject_name())).unwrap();
    obj.set(scope, subject_key.into(), subject.into());

    let issuer_key = v8::String::new(scope, "_issuer").unwrap();
    let issuer = v8::String::new(scope, &dn_string(cert.issuer_name())).unwrap();
    obj.set(scope, issuer_key.into(), issuer.into());

    let serial_key = v8::String::new(scope, "_serial").unwrap();
    let serial = cert
        .serial_number()
        .to_bn()
        .and_then(|bn| bn.to_hex_str())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let serial_val = v8::String::new(scope, &serial).unwrap();
    obj.set(scope, serial_key.into(), serial_val.into());

    let from_key = v8::String::new(scope, "_validFrom").unwrap();
    let from = v8::String::new(scope, &format_asn1_time(cert.not_before())).unwrap();
    obj.set(scope, from_key.into(), from.into());

    let to_key = v8::String::new(scope, "_validTo").unwrap();
    let to = v8::String::new(scope, &format_asn1_time(cert.not_after())).unwrap();
    obj.set(scope, to_key.into(), to.into());

    let fp1_key = v8::String::new(scope, "_fingerprint").unwrap();
    let fp1 = fingerprint_hex(&cert, MessageDigest::sha1()).unwrap_or_default();
    let fp1_val = v8::String::new(scope, &fp1).unwrap();
    obj.set(scope, fp1_key.into(), fp1_val.into());

    let fp256_key = v8::String::new(scope, "_fingerprint256").unwrap();
    let fp256 = fingerprint_hex(&cert, MessageDigest::sha256()).unwrap_or_default();
    let fp256_val = v8::String::new(scope, &fp256).unwrap();
    obj.set(scope, fp256_key.into(), fp256_val.into());

    if let Ok(pem) = cert.to_pem() {
        let pem_key = v8::String::new(scope, "_pem").unwrap();
        let pem_str = String::from_utf8_lossy(&pem);
        let pem_val = v8::String::new(scope, pem_str.as_ref()).unwrap();
        obj.set(scope, pem_key.into(), pem_val.into());
    }
}

fn property_string(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    field: &str,
    mut retval: v8::ReturnValue,
) {
    let this = args.this();
    let key = v8::String::new(scope, field).unwrap();
    if let Some(val) = this.get(scope, key.into()) {
        retval.set(val);
    } else {
        retval.set(v8::undefined(scope).into());
    }
}

fn x509_raw_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let this = args.this();
    let key = v8::String::new(scope, "_rawDer").unwrap();
    if let Some(val) = this.get(scope, key.into()) {
        retval.set(val);
    } else {
        retval.set(v8::undefined(scope).into());
    }
}

fn x509_subject_getter(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    property_string(scope, args, "_subject", retval);
}

fn x509_issuer_getter(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    property_string(scope, args, "_issuer", retval);
}

fn x509_serial_getter(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    property_string(scope, args, "_serial", retval);
}

fn x509_valid_from_getter(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    property_string(scope, args, "_validFrom", retval);
}

fn x509_valid_to_getter(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    property_string(scope, args, "_validTo", retval);
}

fn x509_fingerprint_getter(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    property_string(scope, args, "_fingerprint", retval);
}

fn x509_fingerprint256_getter(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    property_string(scope, args, "_fingerprint256", retval);
}

fn x509_to_string_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let this = args.this();
    let key = v8::String::new(scope, "_pem").unwrap();
    if let Some(val) = this.get(scope, key.into()) {
        retval.set(val);
        return;
    }
    retval.set(
        v8::String::new(scope, "[object X509Certificate]")
            .unwrap()
            .into(),
    );
}

pub fn install_x509_certificate(scope: &mut v8::PinScope, crypto_obj: v8::Local<v8::Object>) {
    let class_name = v8::String::new(scope, "X509Certificate").unwrap();
    let template = v8::FunctionTemplate::new(
        scope,
        |scope: &mut v8::PinScope,
         args: v8::FunctionCallbackArguments,
         mut retval: v8::ReturnValue| {
            let this = args.this();
            if args.length() < 1 {
                let message =
                    v8::String::new(scope, "X509Certificate data must be provided").unwrap();
                let error = v8::Exception::type_error(scope, message);
                scope.throw_exception(error);
                return;
            }

            let bytes = if args.get(0).is_string() {
                args.get(0)
                    .to_string(scope)
                    .map(|s| s.to_rust_string_lossy(scope).into_bytes())
                    .unwrap_or_default()
            } else if let Ok(buf) = v8::Local::<v8::ArrayBuffer>::try_from(args.get(0)) {
                let store = buf.get_backing_store();
                let len = store.byte_length();
                if len == 0 {
                    Vec::new()
                } else if let Some(ptr) = store.data().map(|p| p.as_ptr() as *const u8) {
                    unsafe { std::slice::from_raw_parts(ptr, len).to_vec() }
                } else {
                    Vec::new()
                }
            } else if args.get(0).is_array_buffer_view() {
                if let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(args.get(0)) {
                    let len = view.byte_length();
                    let mut data = vec![0u8; len];
                    view.copy_contents(&mut data);
                    data
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            };

            let cert = match parse_x509_from_buffer(&bytes) {
                Ok(cert) => cert,
                Err(message) => {
                    let error =
                        v8::Exception::type_error(scope, v8::String::new(scope, &message).unwrap());
                    scope.throw_exception(error);
                    return;
                }
            };

            set_cert_on_instance(scope, this, cert);
            retval.set(this.into());
        },
    );
    template.set_class_name(class_name);

    let proto = template.prototype_template(scope);
    macro_rules! x509_ro_accessor {
        ($name:expr, $getter:expr) => {
            proto.set_accessor_property(
                v8::String::new(scope, $name).unwrap().into(),
                Some(v8::FunctionTemplate::new(scope, $getter)),
                None,
                v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_DELETE,
            );
        };
    }
    x509_ro_accessor!("subject", x509_subject_getter);
    x509_ro_accessor!("issuer", x509_issuer_getter);
    x509_ro_accessor!("serialNumber", x509_serial_getter);
    x509_ro_accessor!("validFrom", x509_valid_from_getter);
    x509_ro_accessor!("validTo", x509_valid_to_getter);
    x509_ro_accessor!("fingerprint", x509_fingerprint_getter);
    x509_ro_accessor!("fingerprint256", x509_fingerprint256_getter);

    let raw_key = v8::String::new(scope, "raw").unwrap();
    let raw_getter = v8::FunctionTemplate::new(scope, x509_raw_callback);
    proto.set_accessor_property(
        raw_key.into(),
        Some(raw_getter),
        None,
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_DELETE,
    );

    let to_string_key = v8::String::new(scope, "toString").unwrap();
    let to_string_fn = v8::FunctionTemplate::new(scope, x509_to_string_callback);
    proto.set(to_string_key.into(), to_string_fn.into());

    let constructor = template.get_function(scope).unwrap();
    let x509_key = v8::String::new(scope, "X509Certificate").unwrap();
    crypto_obj.set(scope, x509_key.into(), constructor.into());
}
