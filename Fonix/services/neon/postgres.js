'use strict';

// Lakebase Postgres (Neon) connection for the Electron main process.
// node-postgres is the right driver here: the main process is a long-running
// Node.js process, not a serverless/edge runtime. The pooled URL is for app
// traffic; migrations use DATABASE_URL_UNPOOLED (see scripts/neon-migrate.js).

const { Pool } = require('pg');
const config = require('./config');

let pool = null;

function connectionString() {
  // pg warns about sslmode=require; verify-full keeps the same checks quietly.
  return config.databaseUrl().replace('sslmode=require', 'sslmode=verify-full');
}

function getPool() {
  if (pool) return pool;
  pool = new Pool({
    connectionString: connectionString(),
    max: 3,                    // desktop app: a handful of connections is plenty
    idleTimeoutMillis: 30000,
    connectionTimeoutMillis: 15000,
  });
  // The compute can scale to zero; an idle disconnect must not crash the app.
  pool.on('error', (error) => console.warn('[Neon] idle Postgres client error:', error && error.message));
  return pool;
}

async function query(text, params) {
  if (!config.has('postgres')) throw new Error('Neon Postgres is not configured (DATABASE_URL missing)');
  const result = await getPool().query(text, params);
  return result;
}

async function health() {
  const result = await query('SELECT current_database() AS database, version() AS version, now() AS time');
  const row = result.rows[0] || {};
  return {
    database: row.database,
    time: row.time,
    // "PostgreSQL 17.x on x86_64..." → keep the first two words for logs.
    server: String(row.version || '').split(' ').slice(0, 2).join(' '),
  };
}

async function close() {
  const current = pool;
  pool = null;
  if (current) {
    try { await current.end(); } catch { /* already closed */ }
  }
}

module.exports = { query, health, close, getPool };
