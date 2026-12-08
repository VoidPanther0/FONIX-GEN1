'use strict';

// Neon backend integration for Fonix.
//
// One module per service, all fed by the env vars `neon deploy` writes into
// .env: Lakebase Postgres, Auth, AI Gateway, Functions and Realtime.
// `selfTest()` exercises each service end to end; it backs both
// `npm run neon:smoke` and the app's FONIX_NEON_SELF_TEST startup check.

const config = require('./config');
const postgres = require('./postgres');
const auth = require('./auth');
const ai = require('./ai');
const functions = require('./functions');
const realtime = require('./realtime');

function errorMessage(error) {
  return String((error && error.message) || error || 'unknown error').slice(0, 400);
}

const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function postgresRoundTrip() {
  const health = await postgres.health();
  const marker = `smoke-${Date.now()}`;
  const inserted = await postgres.query(
    "INSERT INTO fonix_neon_events (kind, payload) VALUES ('smoke', $1::jsonb) RETURNING id",
    [JSON.stringify({ marker })]
  );
  const id = inserted.rows[0].id;
  try {
    const read = await postgres.query('SELECT id, kind, payload FROM fonix_neon_events WHERE id = $1', [id]);
    const row = read.rows[0];
    if (!row || row.payload.marker !== marker) throw new Error('Postgres round trip returned the wrong row');
    return { database: health.database, server: health.server, insertedId: String(id) };
  } finally {
    await postgres.query('DELETE FROM fonix_neon_events WHERE id = $1', [id]);
  }
}

async function authCheck() {
  const ping = await auth.ping();
  const jwks = await auth.fetchJwks();
  // Negative path proves the verifier is wired; a real user token is needed
  // for the positive path (the app's own sign-in supplies it at runtime).
  let rejectedInvalidToken = false;
  try {
    await auth.verifyToken('not.a.jwt');
  } catch {
    rejectedInvalidToken = true;
  }
  if (!ping.ok) throw new Error('Neon Auth /ok did not return ok');
  if (!jwks.keys) throw new Error('Neon Auth JWKS returned no keys');
  if (!rejectedInvalidToken) throw new Error('verifyToken accepted an invalid token');
  return { okEndpoint: true, jwksKeys: jwks.keys, algorithms: jwks.algorithms, rejectedInvalidToken };
}

async function aiGatewayCheck() {
  const models = await ai.listModels();
  const enabled = models.filter((model) => model.enabled);
  const result = {
    models: models.length,
    enabled: enabled.length,
    chat: null,
  };
  if (!enabled.length) {
    const reason = (models[0] && models[0].unavailableReason) || 'no enabled models';
    result.chat = { ok: false, skipped: true, error: `no model enabled: ${reason}` };
    return result;
  }
  const model = enabled[0].id;
  try {
    const response = await ai.chat({
      model,
      messages: [{ role: 'user', content: 'Reply with the single word: pong' }],
      maxTokens: 16,
    });
    const text = response && response.choices && response.choices[0]
      && (response.choices[0].message && response.choices[0].message.content);
    result.chat = { ok: true, model, text: String(text || '').slice(0, 80) };
  } catch (error) {
    result.chat = { ok: false, model, error: errorMessage(error), status: error.status || null };
  }
  return result;
}

async function functionsCheck() {
  const response = await functions.call('hello');
  if (!response.ok) throw new Error(`hello function returned HTTP ${response.status}`);
  return { status: response.status, body: response.body, url: response.url };
}

async function realtimeCheck() {
  const marker = `rt-${Date.now()}`;
  let firstSnapshotResolve;
  let firstSnapshotReject;
  const firstSnapshot = new Promise((resolve, reject) => {
    firstSnapshotResolve = resolve;
    firstSnapshotReject = reject;
  });
  let changeResolve;
  let changeReject;
  const change = new Promise((resolve, reject) => {
    changeResolve = resolve;
    changeReject = reject;
  });

  const subscription = await realtime.subscribe(
    'SELECT id, kind, payload FROM fonix_neon_events ORDER BY id DESC LIMIT 20',
    [],
    {
      onChange: (snapshot) => {
        const rows = (snapshot && snapshot.data) || [];
        if (snapshot && snapshot.status === 'live') firstSnapshotResolve();
        const hit = rows.find((row) => row.payload && row.payload.marker === marker);
        if (hit) changeResolve({ id: String(hit.id), marker });
      },
      onStateChange: (state) => {
        if (state.status === 'error') {
          const error = new Error((state.error && state.error.message) || 'Realtime subscription failed');
          firstSnapshotReject(error);
          changeReject(error);
        }
      },
    }
  );

  let insertedId = null;
  try {
    // Wait for the initial result before writing, otherwise the change can be
    // committed before the subscription is actually live.
    await Promise.race([firstSnapshot, delay(15000).then(() => { throw new Error('Realtime did not become live in 15s'); })]);
    const inserted = await postgres.query(
      "INSERT INTO fonix_neon_events (kind, payload) VALUES ('realtime', $1::jsonb) RETURNING id",
      [JSON.stringify({ marker })]
    );
    insertedId = inserted.rows[0].id;
    const hit = await Promise.race([change, delay(30000).then(() => { throw new Error('No Realtime change event in 30s'); })]);
    return { receivedMarker: hit.marker, rowId: hit.id };
  } finally {
    try { subscription.unsubscribe(); } catch { /* already closed */ }
    if (insertedId !== null) {
      try { await postgres.query('DELETE FROM fonix_neon_events WHERE id = $1', [insertedId]); } catch { /* best effort */ }
    }
  }
}

/**
 * Exercise every configured service end to end.
 * @param {{ log?: Function, only?: string[] }} [options]
 */
async function selfTest({ log, only } = {}) {
  const checks = {
    postgres: postgresRoundTrip,
    auth: authCheck,
    aiGateway: aiGatewayCheck,
    functions: functionsCheck,
    realtime: realtimeCheck,
  };
  const results = {};
  for (const [name, check] of Object.entries(checks)) {
    if (only && !only.includes(name)) continue;
    const startedAt = Date.now();
    if (!config.has(name)) {
      results[name] = { ok: false, skipped: true, error: `${name} is not configured` };
    } else {
      try {
        const data = await check();
        results[name] = { ok: true, ms: Date.now() - startedAt, ...data };
      } catch (error) {
        results[name] = { ok: false, ms: Date.now() - startedAt, error: errorMessage(error) };
      }
    }
    if (log) log(`[Neon] ${name}: ${results[name].ok ? 'ok' : 'FAIL'} ${JSON.stringify(results[name])}`);
  }
  return results;
}

async function shutdown() {
  try { realtime.close(); } catch { /* ignore */ }
  try { await postgres.close(); } catch { /* ignore */ }
}

module.exports = {
  config,
  postgres,
  auth,
  ai,
  functions,
  realtime,
  status: config.status,
  selfTest,
  shutdown,
};
