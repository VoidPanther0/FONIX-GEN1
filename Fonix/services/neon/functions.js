'use strict';

// Neon Functions: long-running Node.js handlers deployed on the branch.
// Each function has a public HTTPS URL of the form
//   https://<branch-id>-<slug><NEON_FUNCTION_HOST_SUFFIX>
// so callers must authenticate themselves (the URL is not a secret).

const config = require('./config');

function requireConfigured() {
  if (!config.has('functions')) {
    throw new Error('Neon Functions are not configured (NEON_BRANCH_ID / NEON_FUNCTION_HOST_SUFFIX missing)');
  }
}

/** Public invocation URL for a function slug (see neon.ts `functions`). */
function functionUrl(slug, path = '/') {
  requireConfigured();
  const cleanSlug = String(slug || '').trim();
  if (!/^[a-z0-9]{1,20}$/.test(cleanSlug)) throw new Error(`Invalid function slug: ${slug}`);
  const cleanPath = path && path !== '/' ? `/${String(path).replace(/^\/+/, '')}` : '/';
  return `https://${config.branchId()}-${cleanSlug}${config.functionHostSuffix()}${cleanPath}`;
}

/**
 * Call a function and return its parsed body.
 * @param {string} slug
 * @param {{ path?: string, method?: string, body?: any, headers?: object, timeoutMs?: number }} [options]
 */
async function call(slug, { path = '/', method = 'GET', body, headers, timeoutMs = 30000 } = {}) {
  const url = functionUrl(slug, path);
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  try {
    const init = {
      method,
      headers: { ...(headers || {}) },
      signal: controller.signal,
    };
    if (body !== undefined) {
      init.body = typeof body === 'string' ? body : JSON.stringify(body);
      if (!init.headers['Content-Type']) init.headers['Content-Type'] = 'application/json';
    }
    const response = await fetch(url, init);
    const text = await response.text();
    let parsed = text;
    try { parsed = text ? JSON.parse(text) : null; } catch { /* plain text response */ }
    return { ok: response.ok, status: response.status, body: parsed, url };
  } finally {
    clearTimeout(timer);
  }
}

module.exports = { functionUrl, call };
