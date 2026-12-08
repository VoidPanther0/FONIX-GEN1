'use strict';

// ─────────────────────────────────────────────────────────────────────────────
// Neon service config for the desktop app.
//
// Values come from the root .env (dev) or the process environment (packaged
// builds). `neon deploy` / `neon env pull` manage most of these lines in .env.
// Never log a value here: tokens are account-wide credentials.
// ─────────────────────────────────────────────────────────────────────────────

function env(name) {
  return String(process.env[name] || '').trim();
}

function trimSlash(value) {
  return String(value || '').trim().replace(/\/+$/, '');
}

function databaseUrl() {
  return env('DATABASE_URL');
}

/** Direct (non-pooled) URL: migrations, dumps and session state only. */
function databaseUrlUnpooled() {
  return env('DATABASE_URL_UNPOOLED') || databaseUrl();
}

/** Database name embedded in the connection string, e.g. "neondb". */
function databaseName() {
  try {
    const parsed = new URL(databaseUrl());
    const name = parsed.pathname.replace(/^\//, '').trim();
    return name || 'neondb';
  } catch {
    return 'neondb';
  }
}

function branchId() {
  return env('NEON_BRANCH_ID');
}

/** Host suffix for function URLs, e.g. ".compute.c-8.us-east-2.aws.neon.tech". */
function functionHostSuffix() {
  const suffix = env('NEON_FUNCTION_HOST_SUFFIX');
  if (!suffix) return '';
  return suffix.startsWith('.') ? suffix : `.${suffix}`;
}

function authBaseUrl() {
  return trimSlash(env('NEON_AUTH_BASE_URL'));
}

function authJwksUrl() {
  const explicit = trimSlash(env('NEON_AUTH_JWKS_URL'));
  if (explicit) return explicit;
  return authBaseUrl() ? `${authBaseUrl()}/.well-known/jwks.json` : '';
}

function realtimeUrl() {
  return trimSlash(env('NEON_REALTIME_URL'));
}

function realtimeSecret() {
  return env('NEON_REALTIME_SECRET');
}

function aiGatewayBaseUrl() {
  return trimSlash(env('NEON_AI_GATEWAY_BASE_URL'));
}

function aiGatewayToken() {
  return env('NEON_AI_GATEWAY_TOKEN');
}

function has(service) {
  switch (service) {
    case 'postgres': return Boolean(databaseUrl());
    case 'auth': return Boolean(authBaseUrl());
    case 'aiGateway': return Boolean(aiGatewayBaseUrl() && aiGatewayToken());
    case 'functions': return Boolean(branchId() && functionHostSuffix());
    case 'realtime': return Boolean(realtimeUrl() && realtimeSecret());
    default: return false;
  }
}

/** Which services are configured. Booleans only: safe to log or send to the UI. */
function status() {
  return {
    postgres: has('postgres'),
    auth: has('auth'),
    aiGateway: has('aiGateway'),
    functions: has('functions'),
    realtime: has('realtime'),
    branch: env('NEON_BRANCH') || null,
    database: databaseName(),
  };
}

module.exports = {
  databaseUrl,
  databaseUrlUnpooled,
  databaseName,
  branchId,
  functionHostSuffix,
  authBaseUrl,
  authJwksUrl,
  realtimeUrl,
  realtimeSecret,
  aiGatewayBaseUrl,
  aiGatewayToken,
  has,
  status,
};
