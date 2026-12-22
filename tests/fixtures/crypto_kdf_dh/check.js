// Checks pbkdf2, scrypt, hkdf and createDiffieHellman against vectors.json.
//
// The same file runs under Amber (tests/crypto_kdf_dh_vectors_tests.rs) and under
// Node, which confirms that the expected values are Node's:
//   node tests/fixtures/crypto_kdf_dh/check.js
const crypto = require('crypto');
const fs = require('fs');
const path = require('path');

const vectors = JSON.parse(fs.readFileSync(path.join(__dirname, 'vectors.json'), 'utf8'));
const isAmber = Boolean(process.versions.amber);
let checks = 0;
let failures = 0;

const bytes = (hex) => Buffer.from(hex, 'hex');
const toHex = (value) => {
  const view = value instanceof ArrayBuffer ? new Uint8Array(value) : value;
  return Array.from(view, (byte) => byte.toString(16).padStart(2, '0')).join('');
};
function equal(actual, expected, label) {
  checks += 1;
  if (actual !== expected) {
    failures += 1;
    console.log(`FAIL ${label}\n  expected ${expected}\n  actual   ${actual}`);
  }
}
function throws(fn, code, label) {
  let actual = 'no error';
  try {
    fn();
  } catch (error) {
    actual = error.code;
  }
  equal(actual, code, label);
}

// The same bytes behind every accepted type. The views sit inside a larger buffer,
// so using the whole backing store instead of the window gives a different key.
function inputForms(hex) {
  const data = bytes(hex);
  const padded = new Uint8Array(data.length + 16).fill(0xaa);
  padded.set(data, 8);
  const forms = {
    Buffer: data,
    'Uint8Array window': padded.subarray(8, 8 + data.length),
    'DataView window': new DataView(padded.buffer, 8, data.length),
    ArrayBuffer: padded.slice(8, 8 + data.length).buffer,
  };
  if (/^([0-7][0-9a-f])*$/.test(hex)) forms.string = data.toString('latin1');
  return Object.entries(forms);
}

for (const v of vectors.pbkdf2) {
  const label = `pbkdf2 ${v.digest} [${v.source}] c=${v.iterations} dkLen=${v.keylen}`;
  for (const [type, password] of inputForms(v.password)) {
    if (v.iterations > 5000 && type !== 'Buffer') continue;
    equal(toHex(crypto.pbkdf2Sync(password, bytes(v.salt), v.iterations, v.keylen, v.digest)), v.key, `${label} password as ${type}`);
  }
  for (const [type, salt] of inputForms(v.salt)) {
    if (v.iterations > 5000) continue;
    equal(toHex(crypto.pbkdf2Sync(bytes(v.password), salt, v.iterations, v.keylen, v.digest)), v.key, `${label} salt as ${type}`);
  }
}

for (const v of vectors.scrypt) {
  const label = `scrypt [${v.source}] ${JSON.stringify(v.options)}`;
  const cheap = (v.options.N || 16384) <= 16;
  for (const [type, password] of inputForms(v.password)) {
    if (!cheap && type !== 'Buffer') continue;
    equal(toHex(crypto.scryptSync(password, bytes(v.salt), v.keylen, v.options)), v.key, `${label} password as ${type}`);
  }
  for (const [type, salt] of inputForms(v.salt)) {
    if (!cheap) continue;
    equal(toHex(crypto.scryptSync(bytes(v.password), salt, v.keylen, v.options)), v.key, `${label} salt as ${type}`);
  }
}

for (const v of vectors.hkdf) {
  const label = `hkdf ${v.digest} [${v.source}] L=${v.keylen}`;
  const run = (ikm, salt, info) => toHex(crypto.hkdfSync(v.digest, ikm, salt, info, v.keylen));
  for (const [type, value] of inputForms(v.ikm)) equal(run(value, bytes(v.salt), bytes(v.info)), v.key, `${label} ikm as ${type}`);
  for (const [type, value] of inputForms(v.salt)) equal(run(bytes(v.ikm), value, bytes(v.info)), v.key, `${label} salt as ${type}`);
  for (const [type, value] of inputForms(v.info)) equal(run(bytes(v.ikm), bytes(v.salt), value), v.key, `${label} info as ${type}`);
  if (v.ikm) equal(run(crypto.createSecretKey(bytes(v.ikm)), bytes(v.salt), bytes(v.info)), v.key, `${label} ikm as KeyObject`);
}

// Wrong arguments fail instead of deriving a key from their string form.
throws(() => crypto.pbkdf2Sync('p', undefined, 1, 32, 'sha256'), 'ERR_INVALID_ARG_TYPE', 'pbkdf2 undefined salt');
throws(() => crypto.pbkdf2Sync({}, 's', 1, 32, 'sha256'), 'ERR_INVALID_ARG_TYPE', 'pbkdf2 object password');
throws(() => crypto.pbkdf2Sync('p', 's', 0, 32, 'sha256'), 'ERR_OUT_OF_RANGE', 'pbkdf2 zero iterations');
throws(() => crypto.pbkdf2Sync('p', 's', 1, -1, 'sha256'), 'ERR_OUT_OF_RANGE', 'pbkdf2 negative keylen');
throws(() => crypto.pbkdf2Sync('p', 's', 1, 32, 'nope'), 'ERR_CRYPTO_INVALID_DIGEST', 'pbkdf2 unknown digest');
throws(() => crypto.scryptSync('p', null, 32), 'ERR_INVALID_ARG_TYPE', 'scrypt null salt');
throws(() => crypto.scryptSync('p', 's', 32, { N: 3 }), 'ERR_CRYPTO_INVALID_SCRYPT_PARAMS', 'scrypt N not a power of two');
throws(() => crypto.scryptSync('p', 's', 32, { N: 2 ** 32 + 16384 }), 'ERR_OUT_OF_RANGE', 'scrypt N above uint32');
throws(() => crypto.scryptSync('p', 's', 32, { N: 16, cost: 16 }), 'ERR_CRYPTO_SCRYPT_INVALID_PARAMETER', 'scrypt N and cost');
throws(() => crypto.hkdfSync('sha256', undefined, 's', 'i', 32), 'ERR_INVALID_ARG_TYPE', 'hkdf undefined ikm');
throws(() => crypto.hkdfSync('sha256', 'k', 's', 'i', 255 * 32 + 1), 'ERR_CRYPTO_INVALID_KEYLEN', 'hkdf keylen above 255 * HashLen');
throws(() => crypto.hkdfSync('sha256', 'k', 's', Buffer.alloc(1025), 32), 'ERR_OUT_OF_RANGE', 'hkdf info above 1024 bytes');

for (const v of vectors.dh) {
  const make = () => crypto.createDiffieHellman(v.prime, 'hex', v.generator, 'hex');
  const alice = make();
  const bob = crypto.createDiffieHellman(bytes(v.prime), bytes(v.generator));
  const label = `dh [${v.source}]`;

  alice.setPrivateKey(v.alicePrivate, 'hex');
  bob.setPrivateKey(bytes(v.bobPrivate));
  equal(alice.computeSecret(v.bobPublic, 'hex', 'hex'), v.secret, `${label} secret before the public key is computed`);
  equal(alice.generateKeys('hex'), v.alicePublic, `${label} alice public key`);
  equal(bob.generateKeys().toString('hex'), v.bobPublic, `${label} bob public key`);
  equal(alice.getPrivateKey('hex'), v.alicePrivate, `${label} generateKeys keeps the private key`);
  equal(alice.getPublicKey('hex'), v.alicePublic, `${label} getPublicKey`);
  equal(alice.computeSecret(bob.getPublicKey(), null, 'hex'), v.secret, `${label} alice secret`);
  equal(bob.computeSecret(alice.getPublicKey('base64'), 'base64').toString('hex'), v.secret, `${label} bob secret`);
  equal(alice.computeSecret(v.bobPublic, 'hex', 'base64'), bytes(v.secret).toString('base64'), `${label} base64 secret`);
  equal(v.secret.length, v.prime.length, `${label} secret is as long as the prime`);
  equal(alice.getPrime('hex'), v.prime, `${label} getPrime`);
  equal(alice.getGenerator().toString('hex'), v.generator, `${label} getGenerator`);

  const fresh = make();
  const publicKey = fresh.generateKeys();
  equal(Buffer.isBuffer(publicKey), true, `${label} generateKeys returns a Buffer`);
  equal(fresh.generateKeys('hex'), publicKey.toString('hex'), `${label} generateKeys twice`);
  equal(fresh.computeSecret(v.alicePublic, 'hex', 'hex'), alice.computeSecret(publicKey, null, 'hex'), `${label} fresh key pair agrees`);
}

// Many exchanges in one small group: about 1 in 256 secrets starts with a zero byte.
{
  const { prime, generator } = vectors.dh[2];
  let disagreements = 0;
  let shortSecrets = 0;
  for (let i = 0; i < 600; i += 1) {
    const a = crypto.createDiffieHellman(prime, 'hex', generator, 'hex');
    const b = crypto.createDiffieHellman(prime, 'hex', generator, 'hex');
    const aPublic = a.generateKeys();
    const bPublic = b.generateKeys();
    const secret = a.computeSecret(bPublic, null, 'hex');
    if (secret !== b.computeSecret(aPublic, null, 'hex')) disagreements += 1;
    if (secret.length !== prime.length) shortSecrets += 1;
  }
  equal(disagreements, 0, 'dh repeated exchanges agree');
  equal(shortSecrets, 0, 'dh repeated exchanges keep the prime length');
}

{
  const generated = crypto.createDiffieHellman(512);
  equal(generated.getPrime().length, 64, 'dh generated prime length');
  equal(generated.getPrime('hex'), generated.getPrime('hex'), 'dh generated prime is stable');
  equal(generated.getGenerator('hex'), '02', 'dh default generator');
  equal(generated.verifyError, 0, 'dh generated parameters verify');
  const peer = crypto.createDiffieHellman(generated.getPrime(), generated.getGenerator());
  generated.generateKeys();
  peer.generateKeys();
  equal(generated.computeSecret(peer.getPublicKey(), null, 'hex'), peer.computeSecret(generated.getPublicKey(), null, 'hex'), 'dh generated parameters agree');

  const prime = BigInt('0x' + generated.getPrime('hex'));
  const attempt = (value) => () => generated.computeSecret(value.toString(16).padStart(128, '0'), 'hex');
  throws(attempt(0n), 'ERR_CRYPTO_INVALID_KEYLEN', 'dh peer key 0');
  throws(attempt(1n), 'ERR_CRYPTO_INVALID_KEYLEN', 'dh peer key 1');
  // Node 22 reports these two as ERR_CRYPTO_INVALID_KEYTYPE.
  const tooLarge = isAmber ? 'ERR_CRYPTO_INVALID_KEYLEN' : 'ERR_CRYPTO_INVALID_KEYTYPE';
  throws(attempt(prime - 1n), tooLarge, 'dh peer key p-1');
  throws(attempt(prime), tooLarge, 'dh peer key p');

  const empty = crypto.createDiffieHellman(generated.getPrime());
  throws(() => empty.getPublicKey(), 'ERR_CRYPTO_INVALID_STATE', 'dh no public key');
  throws(() => empty.getPrivateKey(), 'ERR_CRYPTO_INVALID_STATE', 'dh no private key');
  throws(() => generated.computeSecret(undefined), 'ERR_INVALID_ARG_TYPE', 'dh undefined peer key');
  throws(() => crypto.createDiffieHellman(512, 1), 'ERR_OSSL_DH_BAD_GENERATOR', 'dh generator 1');
  throws(() => crypto.createDiffieHellman({}), 'ERR_INVALID_ARG_TYPE', 'dh options object');
  if (isAmber) {
    // Node returns an empty Buffer here; Amber refuses to hand out a non-secret.
    throws(() => empty.computeSecret(peer.getPublicKey()), 'ERR_CRYPTO_INVALID_STATE', 'dh computeSecret without a private key');
  }
}

function report() {
  console.log(`${failures === 0 ? 'OK' : 'FAILED'} ${checks} checks, ${failures} failures`);
  if (failures > 0) process.exit(1);
}

{
  const p = vectors.pbkdf2.find((v) => v.source === 'node' && v.digest === 'sha512' && v.iterations === 3);
  const s = vectors.scrypt.find((v) => v.source === 'node' && v.options.N === 16);
  crypto.scrypt(bytes(s.password), bytes(s.salt), s.keylen, s.options, (error, key) => {
    equal(error ? error.message : toHex(key), s.key, 'scrypt callback');
    if (!isAmber) return report();
    // Amber's callback-free forms return promises; Node has no such form.
    Promise.all([
      crypto.pbkdf2(bytes(p.password), bytes(p.salt), p.iterations, p.keylen, p.digest),
      crypto.scrypt(bytes(s.password), bytes(s.salt), s.keylen, s.options),
    ]).then(([pbkdf2Key, scryptKey]) => {
      equal(toHex(pbkdf2Key), p.key, 'pbkdf2 promise');
      equal(toHex(scryptKey), s.key, 'scrypt promise');
      report();
    });
  });
}
