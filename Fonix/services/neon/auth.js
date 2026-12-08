'use strict';

// Neon Auth (Managed Better Auth) client for the main process.
//
// The app keeps its existing sign-in; this module is the Neon identity layer:
// the branch's auth URL, JWKS-backed JWT verification for protected calls
// (e.g. a Neon Function) and session lookup. jose is ESM-only, so it is
// loaded with a dynamic import() from this CommonJS file.

const config = require('./config');

let jwksSet = null;

function requireConfigured() {
  if (!config.has('auth')) throw new Error('Neon Auth is not configured (NEON_AUTH_BASE_URL missing)');
}

function authConfig() {
  return {
    configured: config.has('auth'),
    baseUrl: config.authBaseUrl(),
    jwksUrl: config.authJwksUrl(),
  };
}

async function fetchJson(url, init) {
  const response = await fetch(url, init);
  const text = await response.text();
  let body = null;
  try { body = text ? JSON.parse(text) : null; } catch { body = text; }
  if (!response.ok) {
    const message = body && typeof body === 'object' ? (body.message || body.error || response.statusText) : response.statusText;
    const error = new Error(`Neon Auth ${url.replace(config.authBaseUrl(), '')} → ${response.status} ${message}`);
    error.status = response.status;
    error.body = body;
    throw error;
  }
  return body;
}

/** Health probe: Better Auth's /ok endpoint plus the public JWKS. */
async function ping() {
  requireConfigured();
  const ok = await fetchJson(`${config.authBaseUrl()}/ok`);
  return { ok: Boolean(ok && ok.ok) };
}

async function fetchJwks() {
  requireConfigured();
  const data = await fetchJson(config.authJwksUrl());
  const keys = Array.isArray(data && data.keys) ? data.keys : [];
  return { keys: keys.length, algorithms: [...new Set(keys.map((k) => k.alg).filter(Boolean))] };
}

function getJwks() {
  if (jwksSet) return jwksSet;
  return (async () => {
    const { createRemoteJWKSet } = await import('jose');
    jwksSet = createRemoteJWKSet(new URL(config.authJwksUrl()));
    return jwksSet;
  })();
}

/**
 * Verify a Better Auth JWT (EdDSA) against the branch JWKS.
 * Returns the claims; throws on bad signature, expiry or issuer mismatch.
 */
async function verifyToken(token) {
  requireConfigured();
  if (!token || typeof token !== 'string') throw new Error('verifyToken needs a JWT string');
  const { jwtVerify } = await import('jose');
  const keySet = await getJwks();
  const { payload } = await jwtVerify(token, keySet, {
    issuer: config.authBaseUrl(),
    clockTolerance: 5,
  });
  return payload;
}

/** Current session for a bearer token (null when signed out). */
async function getSession(token) {
  requireConfigured();
  if (!token) return null;
  return fetchJson(`${config.authBaseUrl()}/get-session`, {
    headers: { Authorization: `Bearer ${token}` },
  });
}

module.exports = { authConfig, config: authConfig, ping, fetchJwks, verifyToken, getSession };
