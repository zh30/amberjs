//! cry-04: Node crypto + WebCrypto algorithm coverage with known vectors.
use amberjs::runtime_minimal::MinimalRuntime;
use serial_test::serial;

#[test]
#[serial]
fn node_sha224_sha3_ripemd_vectors() {
    let mut runtime = MinimalRuntime::new().unwrap();
    let code = r#"
      const c = require('crypto');
      const abc = 'abc';
      [
        c.createHash('sha224').update(abc).digest('hex'),
        c.createHash('sha3-256').update(abc).digest('hex'),
        c.createHash('ripemd160').update(abc).digest('hex'),
        c.createHmac('sha224', 'key').update(abc).digest('hex'),
      ].join('|');
    "#;
    let got = runtime.execute_code(code).unwrap().trim().to_string();
    assert_eq!(
        got,
        concat!(
            "23097d223405d8228642a477bda255b32aadbce4bda0b3f7e36c9da7",
            "|",
            "3a985da74fe225b2045c172d6bd390bd855f086e3e9d525b46bfe24511431532",
            "|",
            "8eb208f7e05d987a9b044a8e98c6b087f15a0bfc",
            "|",
            "f524670b7e34f31467de0aa96593861cf65117d414fb2d86158d760e",
        )
    );
}

#[test]
#[serial]
fn node_chacha20_poly1305_encrypt_smoke() {
    let mut runtime = MinimalRuntime::new().unwrap();
    let code = r#"
      const c = require('crypto');
      const key = Buffer.alloc(32, 7);
      const nonce = Buffer.alloc(12, 3);
      const plain = Buffer.from('cry-04-chacha', 'utf8');
      let ok = false;
      try {
        const cipher = c.createCipheriv('chacha20-poly1305', key, nonce);
        cipher.setAAD(Buffer.from('aad'));
        const enc = Buffer.concat([cipher.update(plain), cipher.final()]);
        const tag = cipher.getAuthTag();
        ok = enc.length === plain.length && tag.length === 16;
      } catch (_) {
        ok = false;
      }
      let bad = true;
      try {
        c.createCipheriv('not-a-cipher', key, nonce);
        bad = false;
      } catch (e) {
        bad = String(e && e.code || e.message || e).includes('ERR_CRYPTO_UNKNOWN_CIPHER')
          || String(e.message || e).includes('unsupported');
      }
      ok && bad;
    "#;
    assert_eq!(runtime.execute_code(code).unwrap().trim(), "true");
}

#[test]
#[serial]
fn node_random_int_and_x509() {
    let mut runtime = MinimalRuntime::new().unwrap();
    let pem = std::fs::read_to_string("tests/conformance/fixtures/tls/selfsigned.pem").unwrap();
    let pem_js = pem.replace('\\', "\\\\").replace('`', "\\`");
    let code = format!(
        r#"
      const c = require('crypto');
      const n = c.randomInt(3, 9);
      const okRange = Number.isInteger(n) && n >= 3 && n < 9;
      const cert = new c.X509Certificate(`{pem_js}`);
      const okCert = cert.subject.includes('localhost')
        && cert.fingerprint256 === '8E:C5:46:75:62:16:B7:EA:78:F3:87:FE:3A:C9:E4:40:C8:F1:42:87:37:37:E2:D3:78:9E:9E:02:E4:5C:09:F8';
      okRange && okCert;
    "#
    );
    assert_eq!(runtime.execute_code(&code).unwrap().trim(), "true");
}

#[test]
#[serial]
fn webcrypto_hkdf_x25519_rsa_pss_vectors() {
    let mut runtime = MinimalRuntime::new().unwrap();
    let code = r#"
      (async () => {
        const te = new TextEncoder();
        const ikm = te.encode('0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b');
        const salt = te.encode('000102030405060708090a0b0c');
        const info = te.encode('f0f1f2f3f4f5f6f7f8f9');
        const base = await crypto.subtle.importKey('raw', ikm, { name: 'HKDF' }, false, ['deriveBits']);
        const bits = await crypto.subtle.deriveBits(
          { name: 'HKDF', hash: 'SHA-256', salt, info },
          base,
          256,
        );
        const subtleHex = Array.from(new Uint8Array(bits)).map((b) => b.toString(16).padStart(2, '0')).join('');
        const nodeHex = require('crypto').hkdfSync('sha256', ikm, salt, info, 32).toString('hex');
        const hkdfMatch = subtleHex === nodeHex;

        const xPair = await crypto.subtle.generateKey({ name: 'X25519' }, true, ['deriveBits', 'deriveKey']);
        const xDerived = await crypto.subtle.deriveBits(
          { name: 'X25519', public: xPair.publicKey },
          xPair.privateKey,
          256,
        );
        const xLen = xDerived.byteLength;

        const rsaPair = await crypto.subtle.generateKey(
          { name: 'RSA-PSS', modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: 'SHA-256' },
          true,
          ['sign', 'verify'],
        );
        const data = te.encode('cry-04');
        const sig = await crypto.subtle.sign({ name: 'RSA-PSS', saltLength: 32 }, rsaPair.privateKey, data);
        const ok = await crypto.subtle.verify({ name: 'RSA-PSS', saltLength: 32 }, rsaPair.publicKey, sig, data);
        const bad = await crypto.subtle.verify({ name: 'RSA-PSS', saltLength: 32 }, rsaPair.publicKey, sig, te.encode('cry-04x'));

        return [hkdfMatch, subtleHex, xLen, ok, bad].join('|');
      })();
    "#;
    let got = runtime.execute_code(code).unwrap().trim().to_string();
    let parts: Vec<_> = got.split('|').collect();
    assert_eq!(parts[0], "true");
    assert_eq!(
        parts[1],
        "be59a2cd0c655bf708f598ec012fb70ae2c535ad8530aaecfecb2f8377a8f729"
    );
    assert_eq!(parts[2], "32");
    assert_eq!(parts[3], "true");
    assert_eq!(parts[4], "false");
}
