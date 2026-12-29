// Node createSign / createVerify / sign / verify against vectors.json.
//   node tests/fixtures/crypto_sign/check.js
const crypto = require('crypto');
const fs = require('fs');
const path = require('path');

const vectors = JSON.parse(
  fs.readFileSync(path.join(__dirname, 'vectors.json'), 'utf8')
);
let checks = 0;
let failures = 0;

function equal(actual, expected, label) {
  checks += 1;
  if (actual !== expected) {
    failures += 1;
    console.log(`FAIL ${label}\n  expected ${expected}\n  actual   ${actual}`);
  }
}

function toHex(buf) {
  return Buffer.from(buf).toString('hex');
}

{
  const v = vectors.rsaSha256;
  const sign = crypto.createSign('RSA-SHA256');
  sign.update(v.message);
  equal(sign.sign(v.privateKeyPem, 'hex'), v.signatureHex, 'rsa createSign hex');
  const verify = crypto.createVerify('RSA-SHA256');
  verify.update(v.message);
  equal(verify.verify(v.publicKeyPem, v.signatureHex, 'hex'), true, 'rsa createVerify ok');
  equal(
    crypto.createVerify('RSA-SHA256').update(v.message).verify(v.publicKeyPem, 'deadbeef', 'hex'),
    false,
    'rsa createVerify bad sig'
  );
}

{
  const v = vectors.ecdsaSha256;
  const sign = crypto.createSign('SHA256');
  sign.update(v.message);
  const signatureHex = sign.sign(v.privateKeyPem, 'hex');
  equal(
    crypto.createVerify('SHA256').update(v.message).verify(v.publicKeyPem, signatureHex, 'hex'),
    true,
    'ecdsa sign/verify round-trip'
  );
  equal(
    crypto.createVerify('SHA256').update(v.message).verify(v.publicKeyPem, v.signatureHex, 'hex'),
    true,
    'ecdsa Node-recorded signature verifies'
  );
}

{
  const v = vectors.ed25519;
  const message = Buffer.from(v.messageHex, 'hex');
  equal(toHex(crypto.sign(null, message, v.privateKeyPem)), v.signatureHex, 'ed25519 sign');
  equal(crypto.verify(null, message, v.publicKeyPem, Buffer.from(v.signatureHex, 'hex')), true, 'ed25519 verify');
}

function report() {
  console.log(`${failures === 0 ? 'OK' : 'FAILED'} ${checks} checks, ${failures} failures`);
  if (failures > 0) process.exit(1);
}
report();