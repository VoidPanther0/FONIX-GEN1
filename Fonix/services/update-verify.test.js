'use strict';
// Regression tests for update metadata verification.
// Plain Node: `node Fonix/services/update-verify.test.js`

const assert = require('assert');
const crypto = require('crypto');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { readPublicKey, verifySignedPayload } = require('./update-verify');

let passed = 0;
function test(name, fn) {
  try {
    fn();
    passed += 1;
    console.log(`ok - ${name}`);
  } catch (error) {
    console.error(`FAIL - ${name}: ${error.message}`);
    process.exitCode = 1;
  }
}

const { publicKey, privateKey } = crypto.generateKeyPairSync('ed25519');
const publicKeyB64 = publicKey.export({ format: 'der', type: 'spki' }).subarray(-32).toString('base64');
const sign = (payload) => {
  const text = JSON.stringify(payload);
  return { alg: 'Ed25519', keyId: 'k1', payload: text, signature: crypto.sign(null, Buffer.from(text), privateKey).toString('base64') };
};
const now = Date.now();
const valid = { kind: 'exe', platform: 'win32', current: '1.0.0', validUntil: new Date(now + 60_000).toISOString(), version: '1.0.1' };

test('a correctly signed payload is accepted', () => {
  const out = verifySignedPayload(publicKeyB64, sign(valid), { platform: 'win32', current: '1.0.0' }, now);
  assert.ok(out);
  assert.strictEqual(out.version, '1.0.1');
});

test('no configured public key means no update', () => {
  assert.strictEqual(verifySignedPayload('', sign(valid), { platform: 'win32' }, now), null);
});

test('a tampered payload is rejected', () => {
  const signed = sign(valid);
  signed.payload = signed.payload.replace('1.0.1', '9.9.9');
  assert.strictEqual(verifySignedPayload(publicKeyB64, signed, { platform: 'win32' }, now), null);
});

test('a payload signed by another key is rejected', () => {
  const other = crypto.generateKeyPairSync('ed25519').privateKey;
  const text = JSON.stringify(valid);
  const signed = { alg: 'Ed25519', payload: text, signature: crypto.sign(null, Buffer.from(text), other).toString('base64') };
  assert.strictEqual(verifySignedPayload(publicKeyB64, signed, { platform: 'win32' }, now), null);
});

test('expired, wrong-platform and wrong-version payloads are rejected', () => {
  assert.strictEqual(verifySignedPayload(publicKeyB64, sign({ ...valid, validUntil: new Date(now - 1000).toISOString() }), { platform: 'win32' }, now), null);
  assert.strictEqual(verifySignedPayload(publicKeyB64, sign(valid), { platform: 'darwin' }, now), null);
  assert.strictEqual(verifySignedPayload(publicKeyB64, sign(valid), { platform: 'win32', current: '0.9.0' }, now), null);
});

test('non-Ed25519 and malformed blocks are rejected', () => {
  assert.strictEqual(verifySignedPayload(publicKeyB64, { ...sign(valid), alg: 'none' }, {}, now), null);
  assert.strictEqual(verifySignedPayload(publicKeyB64, { alg: 'Ed25519', payload: '{}', signature: '!!!' }, {}, now), null);
  assert.strictEqual(verifySignedPayload(publicKeyB64, null, {}, now), null);
});

test('the PKCS#8 key material the Worker signs with verifies here', () => {
  // sign.ts imports UPDATE_SIGNING_KEY as PKCS#8 Ed25519. Same key material,
  // same signature, verified by the desktop module.
  const pkcs8 = privateKey.export({ format: 'der', type: 'pkcs8' });
  const key = crypto.createPrivateKey({ key: pkcs8, format: 'der', type: 'pkcs8' });
  const text = JSON.stringify(valid);
  const signed = { alg: 'Ed25519', payload: text, signature: crypto.sign(null, Buffer.from(text), key).toString('base64') };
  assert.ok(verifySignedPayload(publicKeyB64, signed, { platform: 'win32', current: '1.0.0' }, now));
});

test('readPublicKey prefers the environment, then the file', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'fonix-upd-'));
  const file = path.join(dir, 'update-public-key.txt');
  fs.writeFileSync(file, `${publicKeyB64}\n`);
  assert.strictEqual(readPublicKey({ env: {}, filePath: file }), publicKeyB64);
  assert.strictEqual(readPublicKey({ env: { STONIC_UPDATE_PUBKEY: 'env-key' }, filePath: file }), 'env-key');
  assert.strictEqual(readPublicKey({ env: {}, filePath: path.join(dir, 'missing.txt') }), '');
});

console.log(`\n${passed} passed${process.exitCode ? ', failures above' : ''}`);
