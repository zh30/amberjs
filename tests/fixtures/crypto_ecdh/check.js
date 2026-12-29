// createECDH shared secret against vectors.json (Node-recorded).
//   node tests/fixtures/crypto_ecdh/check.js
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

const v = vectors.prime256v1;
const alice = crypto.createECDH(v.curve);
alice.setPrivateKey(v.alicePrivateHex, 'hex');
const bob = crypto.createECDH(v.curve);
bob.setPrivateKey(v.bobPrivateHex, 'hex');

equal(alice.getPublicKey('hex'), v.alicePublicHex, 'alice public key');
equal(bob.getPublicKey('hex'), v.bobPublicHex, 'bob public key');
equal(alice.computeSecret(v.bobPublicHex, 'hex', 'hex'), v.secretHex, 'alice secret from bob pubkey hex');
equal(
  bob.computeSecret(Buffer.from(v.alicePublicHex, 'hex')).toString('hex'),
  v.secretHex,
  'bob secret from alice pubkey buffer'
);

function report() {
  console.log(`${failures === 0 ? 'OK' : 'FAILED'} ${checks} checks, ${failures} failures`);
  if (failures > 0) process.exit(1);
}
report();