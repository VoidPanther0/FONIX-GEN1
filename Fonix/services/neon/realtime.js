'use strict';

// Neon Realtime: live SQL queries over a WebSocket.
//
// The main process is trusted backend code, so it subscribes directly: the
// SDK seals each query with NEON_REALTIME_SECRET and streams committed
// changes. Renderer code should get a sealed query from here (never the
// secret) and subscribe with @neon/realtime/client.
//
// @neon/realtime is ESM-only → dynamic import() from this CJS module.

const config = require('./config');
const { assertSealableSql } = require('./sql-guard');

let serverPromise = null;
const subscriptions = new Set();

function requireConfigured() {
  if (!config.has('realtime')) {
    throw new Error('Neon Realtime is not configured (NEON_REALTIME_URL / NEON_REALTIME_SECRET missing)');
  }
}

function getServer() {
  if (serverPromise) return serverPromise;
  serverPromise = (async () => {
    requireConfigured();
    const { createRealtime } = await import('@neon/realtime/server');
    return createRealtime({
      url: config.realtimeUrl(),
      secret: config.realtimeSecret(),
      db: config.databaseName(),
    });
  })().catch((error) => {
    serverPromise = null;
    throw error;
  });
  return serverPromise;
}

/** Seal a read-only query for an untrusted client (renderer/browser). */
async function seal(sql, params) {
  // The renderer supplies this SQL: keep it to the event log before it is
  // sealed with the database owner's credentials (see sql-guard.js).
  assertSealableSql(sql);
  const server = await getServer();
  const { rawSql } = await import('@neon/realtime/server');
  return server.seal({ query: rawSql(sql, params) });
}

/**
 * Subscribe from trusted main-process code.
 * @param {string} sql read-only SQL, single SELECT, $1 placeholders
 * @param {Array} params
 * @param {{ onChange?: Function, onStateChange?: Function }} [handlers]
 */
async function subscribe(sql, params = [], { onChange, onStateChange } = {}) {
  const server = await getServer();
  const { rawSql } = await import('@neon/realtime/server');
  const subscription = await server.subscribe(rawSql(sql, params));
  if (onChange) subscription.onChange(onChange);
  if (onStateChange) subscription.onStateChange(onStateChange);
  subscriptions.add(subscription);
  return subscription;
}

function close() {
  for (const subscription of subscriptions) {
    try { subscription.unsubscribe(); } catch { /* already closed */ }
  }
  subscriptions.clear();
  const pending = serverPromise;
  serverPromise = null;
  if (pending) {
    pending.then((server) => { try { server.close(); } catch { /* already closed */ } }).catch(() => {});
  }
}

module.exports = { seal, subscribe, close };
