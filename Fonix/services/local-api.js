'use strict';

// ─────────────────────────────────────────────────────────────────────────────
// Local HTTP endpoints used by the renderer.
//
// The UI is served from localhost; these routes forward to the Fonix website
// Worker (see getApiBase) with the signed-in user's token. The server decides
// balance, cloud AI and plans; on any error the app stays on BYOK / local mode.
// ─────────────────────────────────────────────────────────────────────────────

const fs = require('fs');
const path = require('path');

// ONE place for the website Worker's address. Override with env STONIC_API_BASE
// (no trailing slash) until the final domain is set. Licence, plan, balance,
// cloud AI, telemetry and updates are all decided by this server, never here.
const DEFAULT_API_BASE = 'https://fonix-ai-webside.sachin-sapkota-dev.workers.dev';
function getApiBase() {
  const raw = String(process.env.STONIC_API_BASE || DEFAULT_API_BASE).trim().replace(/\/+$/, '');
  return /^https:\/\//i.test(raw) || /^http:\/\/(localhost|127\.0\.0\.1)(:|\/|$)/i.test(raw) ? raw : DEFAULT_API_BASE;
}

/** Call the Worker. Resolves { ok, status, data, date } and never throws (network error => ok:false, status 0). */
async function workerRequest(pathname, { method = 'GET', body, token, headers = {}, timeoutMs = 15000 } = {}) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  try {
    const res = await fetch(getApiBase() + pathname, {
      method,
      headers: {
        Accept: 'application/json',
        ...(body === undefined ? {} : { 'Content-Type': 'application/json' }),
        ...(token ? { Authorization: `Bearer ${token}` } : {}),
        ...headers,
      },
      body: body === undefined ? undefined : JSON.stringify(body),
      signal: controller.signal,
    });
    const text = await res.text();
    let data = null;
    try { data = text ? JSON.parse(text) : null; } catch { data = null; }
    return { ok: res.ok, status: res.status, data, date: res.headers.get('date') || '' };
  } catch (error) {
    return { ok: false, status: 0, data: null, date: '', error: error && error.message ? error.message : 'network_error' };
  } finally {
    clearTimeout(timer);
  }
}

/** Access token the app saved after sign-in (same file app-handlers.js writes). */
function readStoredToken(dir) {
  for (const name of ['fonix-session.json', 'supabase-session.json']) {
    try {
      const saved = JSON.parse(fs.readFileSync(path.join(dir, name), 'utf8'));
      if (saved && typeof saved.access_token === 'string') return saved.access_token;
    } catch { /* try the next file */ }
  }
  return '';
}

const json = (res, status, value, headers = {}) => {
  const body = JSON.stringify(value);
  res.writeHead(status, {
    'Content-Type': 'application/json; charset=utf-8',
    'Cache-Control': 'no-store',
    'Content-Length': Buffer.byteLength(body),
    ...headers,
  });
  res.end(body);
};

/** The renderer is served from 127.0.0.1, but the feedback form posts to
 *  http://localhost:<port>/feedback — a different origin. Without these
 *  headers Chromium blocks the request (and the preflight) before it lands. */
const feedbackCors = (req) => ({
  'Access-Control-Allow-Origin': req.headers.origin || 'null', // origin already validated by main.js (loopback only)
  'Access-Control-Allow-Methods': 'POST, OPTIONS',
  'Access-Control-Allow-Headers': 'Content-Type',
  'Access-Control-Max-Age': '86400',
  Vary: 'Origin',
});

const html = (res, title, message) => {
  const body = `<!doctype html><html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${title} — Fonix</title>
<style>
  html,body{height:100%;margin:0}
  body{display:grid;place-items:center;background:#05070b;color:#b6cad5;
       font:15px/1.6 "Segoe UI",system-ui,sans-serif;text-align:center;padding:32px}
  main{max-width:560px}
  h1{margin:0 0 12px;color:#f2fafd;font-size:22px;letter-spacing:.01em}
  p{margin:0;color:#8aa2b1}
  b{color:#5fe1ff;font-weight:600}
</style></head><body><main><h1>${title}</h1><p>${message}</p>
<p style="margin-top:22px"><b>Fonix</b> · local build</p></main></body></html>`;
  res.writeHead(200, {
    'Content-Type': 'text/html; charset=utf-8',
    'Cache-Control': 'no-store',
    'Content-Length': Buffer.byteLength(body),
  });
  res.end(body);
};

function readBody(req, limit = 1024 * 1024) {
  return new Promise((resolve) => {
    let size = 0;
    const chunks = [];
    req.on('data', (chunk) => {
      size += chunk.length;
      if (size <= limit) chunks.push(chunk);
    });
    req.on('end', () => resolve(Buffer.concat(chunks).toString('utf8')));
    req.on('error', () => resolve(''));
  });
}

async function fetchPaymentConfig() {
  const r = await workerRequest('/api/config/public');
  return r.ok && r.data ? (r.data.config || null) : null;
}

function createLocalApi({ userDataDir } = {}) {
  const dataDir = userDataDir || process.cwd();

  return function handleLocalApi(req, res) {
    let pathname = '/';
    try {
      pathname = decodeURIComponent(new URL(req.url, 'http://localhost').pathname);
    } catch {
      return false;
    }

    // Balance + cloud AI: decided by the Worker with the signed-in user's token.
    // No token, or any Worker error, means "no cloud" (fail closed).
    const bearer = () => {
      const h = String(req.headers.authorization || '');
      const m = /^Bearer\s+(\S+)$/i.exec(h);
      return m ? m[1] : readStoredToken(dataDir);
    };
    const noCloud = (status, code, message) => json(res, status, { error: { message, code }, success: false });

    if (pathname === '/balance') {
      const token = bearer();
      (async () => {
        if (!token) return json(res, 200, { success: true, balanceUsd: 0, usedUsd: 0, cloudActive: false, plan: null, message: 'Sign in to use Fonix Cloud.' });
        const r = await workerRequest('/api/me/balance', { token });
        if (r.ok && r.data && typeof r.data === 'object') return json(res, 200, { success: true, cloudActive: false, ...r.data });
        // Endpoint missing/unreachable: report the plan only, never grant cloud.
        const e = await workerRequest('/api/me/entitlement', { token });
        const plan = e.ok && e.data && e.data.approved ? e.data.plan || null : null;
        return json(res, 200, { success: true, balanceUsd: 0, usedUsd: 0, cloudActive: false, plan, message: 'Fonix Cloud balance is unavailable right now.' });
      })().catch(() => json(res, 200, { success: true, balanceUsd: 0, usedUsd: 0, cloudActive: false, plan: null }));
      return true;
    }

    if (pathname === '/v1/chat/completions' || pathname === '/v1/device-keys' || pathname === '/extra-usage') {
      const token = bearer();
      if (!token) { noCloud(401, 'not_signed_in', 'Sign in to use Fonix Cloud.'); return true; }
      readBody(req, 8 * 1024 * 1024).then(async (raw) => {
        let body;
        try { body = raw ? JSON.parse(raw) : undefined; } catch { return noCloud(400, 'bad_request', 'Invalid request body.'); }
        let upstream;
        try {
          upstream = await fetch(getApiBase() + pathname, {
            method: req.method === 'GET' ? 'GET' : 'POST',
            headers: { Authorization: `Bearer ${token}`, ...(body === undefined ? {} : { 'Content-Type': 'application/json' }) },
            body: body === undefined || req.method === 'GET' ? undefined : JSON.stringify(body),
          });
        } catch {
          return noCloud(503, 'cloud_unreachable', 'Could not reach Fonix Cloud. Add your own API key in Settings to keep working.');
        }
        if (upstream.status === 404) return noCloud(503, 'cloud_not_configured', 'Fonix Cloud is not available yet. Add your own API key in Settings.');
        const headers = { 'Content-Type': upstream.headers.get('content-type') || 'application/json', 'Cache-Control': 'no-store' };
        res.writeHead(upstream.status, headers);
        if (!upstream.body) return res.end();
        try {
          const { Readable } = require('stream');
          Readable.fromWeb(upstream.body).on('error', () => res.end()).pipe(res);
        } catch { res.end(); }
      });
      return true;
    }

    if (pathname === '/feedback' || pathname === '/.netlify/functions/submit-feedback') {
      const cors = feedbackCors(req);
      if (req.method === 'OPTIONS') {
        res.writeHead(204, cors);
        res.end();
        return true;
      }
      if (req.method !== 'POST') {
        json(res, 405, { success: false, error: 'method_not_allowed' }, cors);
        return true;
      }
      readBody(req).then(async (raw) => {
        let payload = null;
        try { payload = raw ? JSON.parse(raw) : null; } catch { /* keep null */ }
        const r = payload ? await workerRequest('/api/feedback', { method: 'POST', body: payload }) : { ok: false };
        if (!r.ok) {
          // Server unreachable: keep it on disk so nothing is lost. Never fails the app.
          try {
            fs.mkdirSync(dataDir, { recursive: true });
            fs.appendFileSync(path.join(dataDir, 'feedback.jsonl'), `${JSON.stringify({ at: new Date().toISOString(), payload })}\n`, 'utf8');
          } catch { /* ignore */ }
        }
        json(res, 200, { success: true, stored: true }, cors);
      });
      return true;
    }

    if (pathname === '/payment-config') {
      fetchPaymentConfig().then((config) => {
        // The Worker's public config has no website address, but the renderer
        // needs one for "Get key" / pricing links. Add this build's website
        // base (unless the server already supplied an https site URL).
        const merged = config && typeof config === 'object' ? { ...config } : {};
        const site = typeof merged.siteUrl === 'string' ? merged.siteUrl.trim().replace(/\/+$/, '') : '';
        merged.siteUrl = /^https:\/\//i.test(site) ? site : getApiBase();
        json(res, 200, { success: true, config: merged, ...merged });
      });
      return true;
    }

    if (pathname === '/interview') {
      if (req.method === 'GET') {
        // The UI asks on boot whether an interview campaign is available.
        // This build has none, so answer calmly instead of throwing an error.
        json(res, 200, { success: true, available: false, campaign: null, status: null, done: 0 });
      } else {
        json(res, 404, { success: false, error: 'not_available', code: 'not_available' });
      }
      return true;
    }

    if (pathname === '/health') {
      json(res, 200, { ok: true, service: 'fonix-local', time: new Date().toISOString() });
      return true;
    }

    // Links the UI opens in the browser (terms, refunds, billing, checkout,
    // cloud, pricing, download, installer). They redirect to your own website
    // so the website backend handles plans, billing and pages. The full URL
    // (path + query string, e.g. ?from=app&email=...) is preserved.
    const WEBSITE_URL = getApiBase();
    const websitePaths = ['/terms', '/refund', '/changelog', '/account', '/checkout', '/cloud', '/pricing', '/app', '/download', '/installer'];
    if (websitePaths.includes(pathname)) {
      res.writeHead(302, { Location: WEBSITE_URL + req.url, 'Cache-Control': 'no-store' });
      res.end();
      return true;
    }

    return false;
  };
}

module.exports = { createLocalApi, getApiBase, workerRequest };
