#!/usr/bin/env node
// Writes vectors.json next to this script (same schema as check.js).
const crypto = require('crypto');
const fs = require('fs');
const path = require('path');

const rsa = crypto.generateKeyPairSync('rsa', {
  modulusLength: 2048,
  publicExponent: 0x10001,
});
const rsaMessage = 'cry-05 RSA-SHA256 known vector';
const rsaSignatureHex = crypto
  .createSign('RSA-SHA256')
  .update(rsaMessage)
  .sign(rsa.privateKey, 'hex');

const ec = crypto.generateKeyPairSync('ec', { namedCurve: 'prime256v1' });
const ecMessage = 'cry-05 ECDSA-SHA256 known vector';
const ecSignatureHex = crypto.createSign('SHA256').update(ecMessage).sign(ec.privateKey, 'hex');

const ed = crypto.generateKeyPairSync('ed25519');
const edMessage = Buffer.from('cry-05 ed25519 vector', 'utf8');
const edSignatureHex = crypto.sign(null, edMessage, ed.privateKey).toString('hex');

const vectors = {
  generatedWith: `node ${process.version}`,
  rsaSha256: {
    message: rsaMessage,
    signatureHex: rsaSignatureHex,
    privateKeyPem: rsa.privateKey.export({ type: 'pkcs8', format: 'pem' }),
    publicKeyPem: rsa.publicKey.export({ type: 'spki', format: 'pem' }),
  },
  ecdsaSha256: {
    message: ecMessage,
    signatureHex: ecSignatureHex,
    privateKeyPem: ec.privateKey.export({ type: 'pkcs8', format: 'pem' }),
    publicKeyPem: ec.publicKey.export({ type: 'spki', format: 'pem' }),
  },
  ed25519: {
    messageHex: edMessage.toString('hex'),
    signatureHex: edSignatureHex,
    privateKeyPem: ed.privateKey.export({ type: 'pkcs8', format: 'pem' }),
    publicKeyPem: ed.publicKey.export({ type: 'spki', format: 'pem' }),
  },
};

fs.writeFileSync(path.join(__dirname, 'vectors.json'), `${JSON.stringify(vectors, null, 1)}\n`);
console.log('wrote vectors.json');