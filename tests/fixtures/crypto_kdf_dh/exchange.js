// One side of a live exchange between two runtimes. State passes through a file:
//   start    generate a DH group and key pair, derive keys from random bytes
//   respond  repeat the derivations, join the DH group, compute the secret
//   finish   compute the same secret from the responder's public key
const crypto = require('crypto');
const fs = require('fs');

const step = process.env.EXCHANGE_STEP;
const file = process.env.EXCHANGE_FILE;
const hex = (value) => Buffer.from(value).toString('hex');
const bytes = (text) => Buffer.from(text, 'hex');
const equal = (actual, expected, label) => {
  if (actual !== expected) throw new Error(`${label}: expected ${expected}, got ${actual}`);
};

const kdfs = {
  pbkdf2: (digest, key, salt, info) => hex(crypto.pbkdf2Sync(key, salt, 5, 150, digest)),
  hkdf: (digest, key, salt, info) => hex(crypto.hkdfSync(digest, key, salt, info, 150)),
  scrypt: (digest, key, salt, info) => hex(crypto.scryptSync(key, salt, 150, { N: 16, r: 2, p: 2 })),
};

if (step === 'start') {
  const derivations = [];
  for (const digest of ['sha1', 'sha256', 'sha384', 'sha512']) {
    for (const length of [1, 20, 64, 65, 128, 129, 300]) {
      const [key, salt, info] = [length, length, length].map((size) => crypto.randomBytes(size));
      for (const name of Object.keys(kdfs)) {
        derivations.push([name, digest, hex(key), hex(salt), hex(info), kdfs[name](digest, key, salt, info)]);
      }
    }
  }
  const dh = crypto.createDiffieHellman(512);
  dh.generateKeys();
  fs.writeFileSync(file, JSON.stringify({
    derivations,
    prime: dh.getPrime('hex'),
    generator: dh.getGenerator('hex'),
    privateKey: dh.getPrivateKey('hex'),
    publicKey: dh.getPublicKey('hex'),
  }));
} else {
  const state = JSON.parse(fs.readFileSync(file, 'utf8'));
  const dh = crypto.createDiffieHellman(state.prime, 'hex', state.generator, 'hex');
  if (step === 'respond') {
    for (const [name, digest, key, salt, info, expected] of state.derivations) {
      equal(kdfs[name](digest, bytes(key), bytes(salt), bytes(info)), expected, `${name} ${digest}`);
    }
    state.peerPublicKey = dh.generateKeys('base64');
    state.secret = dh.computeSecret(state.publicKey, 'hex', 'hex');
    fs.writeFileSync(file, JSON.stringify(state));
  } else {
    dh.setPrivateKey(state.privateKey, 'hex');
    equal(dh.computeSecret(state.peerPublicKey, 'base64', 'hex'), state.secret, 'shared secret');
  }
}
console.log(`${step} done`);
