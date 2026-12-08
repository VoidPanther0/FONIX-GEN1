'use strict';

// ─────────────────────────────────────────────────────────────────────────────
// Update metadata verification (Ed25519).
//
// The website Worker signs the exact JSON string it puts in `signed.payload`
// with the UPDATE_SIGNING_KEY secret. The desktop trusts only what verifies
// against the public key shipped with the app - never the unsigned response.
//
// The public key is provisioned with `node scripts/generate-update-keys.js`
// (raw 32-byte Ed25519 key, base64) and read from STONIC_UPDATE_PUBKEY or
// Fonix/config/update-public-key.txt. No key configured = no update accepted.
// ─────────────────────────────────────────────────────────��───────────────────

const crypto = require('crypto');
const fs = require('fs');

const ED25519_SPKI_PREFIX = Buffer.from('302a300506032b6570032100', 'hex');

/** Public key from the environment or a file; '' when not provisioned. */
function readPublicKey({ env = process.env, filePath } = {}) {
  const fromEnv = String((env && env.STONIC_UPDATE_PUBKEY) || '').trim();
  if (fromEnv) return fromEnv;
  if (!filePath) return '';
  try { return String(fs.readFileSync(filePath, 'utf8')).trim(); } catch { return ''; }
}

/**
 * Verify a signed update payload and return the parsed payload, or null.
 * @param {string} publicKeyB64 raw 32-byte Ed25519 public key, base64
 * @param {{alg?: string, payload?: string, signature?: string}} signed
 * @param {{platform?: string, current?: string}} expect
 * @param {number} now ms epoch
 */
function verifySignedPayload(publicKeyB64, signed, expect = {}, now = Date.now()) {
  if (!publicKeyB64) return null;
  try {
    if (!signed || signed.alg !== 'Ed25519') return null;
    if (typeof signed.payload !== 'string' || typeof signed.signature !== 'string') return null;
    const key = crypto.createPublicKey({
      key: Buffer.concat([ED25519_SPKI_PREFIX, Buffer.from(publicKeyB64, 'base64')]),
      format: 'der',
      type: 'spki',
    });
    const ok = crypto.verify(
      null,
      Buffer.from(signed.payload, 'utf8'),
      key,
      Buffer.from(signed.signature, 'base64'),
    );
    if (!ok) return null;
    const payload = JSON.parse(signed.payload);
    if (!(Date.parse(payload.validUntil) > now)) return null;
    if (payload.kind !== 'exe') return null;
    if (expect.platform && payload.platform !== expect.platform) return null;
    if (expect.current && payload.current !== expect.current) return null;
    return payload;
  } catch {
    return null;
  }
}

module.exports = { readPublicKey, verifySignedPayload };
