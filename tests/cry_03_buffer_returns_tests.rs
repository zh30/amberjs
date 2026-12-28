//! cry-03: Preview crypto APIs return Node `Buffer` when encoding is omitted.
use amberjs::runtime_minimal::MinimalRuntime;
use serial_test::serial;

#[test]
#[serial]
fn cry_03_pbkdf2_scrypt_hkdf_default_buffer() {
    let mut runtime = MinimalRuntime::new().unwrap();
    let code = r#"
        const pbkdf2 = crypto.pbkdf2Sync('pass', 'salt', 1, 32, 'sha256');
        const scrypt = crypto.scryptSync('pass', 'salt', 32, { N: 8, r: 8, p: 1 });
        const hkdf = crypto.hkdfSync('sha256', 'ikm', 'salt', 'info', 32);
        Buffer.isBuffer(pbkdf2) && pbkdf2.length === 32 &&
        Buffer.isBuffer(scrypt) && scrypt.length === 32 &&
        Buffer.isBuffer(hkdf) && hkdf.length === 32;
    "#;
    let result = runtime.execute_code(code).expect("execute");
    assert_eq!(result.trim(), "true");
}

#[test]
#[serial]
fn cry_03_ecdh_get_public_key_uncompressed_buffer() {
    let mut runtime = MinimalRuntime::new().unwrap();
    let code = r#"
        const ecdh = crypto.createECDH('prime256v1');
        const pub = ecdh.getPublicKey();
        Buffer.isBuffer(pub) && pub.length === 65 && pub[0] === 0x04;
    "#;
    let result = runtime.execute_code(code).expect("execute");
    assert_eq!(result.trim(), "true");
}

#[test]
#[serial]
fn cry_03_ecdh_compute_secret_and_sign_default_buffer() {
    let mut runtime = MinimalRuntime::new().unwrap();
    let code = r#"
        const alice = crypto.createECDH('prime256v1');
        const bob = crypto.createECDH('prime256v1');
        const secret = alice.computeSecret(bob.getPublicKey());
        const { privateKey } = crypto.generateKeyPairSync('rsa', { modulusLength: 2048 });
        const sign = crypto.createSign('RSA-SHA256');
        sign.update('amber');
        const signature = sign.sign(privateKey);
        Buffer.isBuffer(secret) && secret.length === 32 &&
        Buffer.isBuffer(signature) && signature.length > 0 &&
        typeof privateKey === 'object' && privateKey.type === 'private';
    "#;
    let result = runtime.execute_code(code).expect("execute");
    assert_eq!(result.trim(), "true");
}

#[test]
#[serial]
fn cry_03_gcm_get_auth_tag_buffer() {
    let mut runtime = MinimalRuntime::new().unwrap();
    let code = r#"
        const key = crypto.randomBytes(16);
        const iv = crypto.randomBytes(12);
        const cipher = crypto.createCipheriv('aes-128-gcm', key, iv);
        cipher.update('a', 'utf8');
        cipher.final();
        const tag = cipher.getAuthTag();
        Buffer.isBuffer(tag) && tag.length === 16;
    "#;
    let result = runtime.execute_code(code).expect("execute");
    assert_eq!(result.trim(), "true");
}
