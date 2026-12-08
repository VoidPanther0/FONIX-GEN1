'use strict';

// Apply SQL migrations for the Neon integration (Lakebase Postgres).
// Uses the DIRECT connection string: pooled connections are for app traffic.
//
// Applies both migration folders, tracked in _fonix_neon_migrations:
//   Fonix/services/neon/migrations        desktop app services
//   Fonix Ai Webside/neon/migrations      website Worker backend
//
//   npm run neon:migrate

const fs = require('fs');
const path = require('path');
const { Client } = require('pg');

try { require('dotenv').config({ path: path.join(__dirname, '..', '.env'), quiet: true }); } catch { /* optional */ }

const ROOT = path.join(__dirname, '..');
const MIGRATIONS = [
  { dir: path.join(ROOT, 'Fonix', 'services', 'neon', 'migrations'), prefix: '' },
  { dir: path.join(ROOT, 'Fonix Ai Webside', 'neon', 'migrations'), prefix: 'website/' },
];

async function main() {
  const raw = process.env.DATABASE_URL_UNPOOLED || process.env.DATABASE_URL || '';
  if (!raw) throw new Error('DATABASE_URL_UNPOOLED / DATABASE_URL is not set (run neon deploy first)');
  const connectionString = raw.replace('sslmode=require', 'sslmode=verify-full');

  const client = new Client({ connectionString });
  await client.connect();
  try {
    await client.query(
      'create table if not exists _fonix_neon_migrations (version text primary key, applied_at timestamptz not null default now())'
    );
    const applied = new Set(
      (await client.query('select version from _fonix_neon_migrations')).rows.map((row) => row.version)
    );
    for (const { dir, prefix } of MIGRATIONS) {
      if (!fs.existsSync(dir)) continue;
      const files = fs.readdirSync(dir).filter((file) => file.endsWith('.sql')).sort();
      for (const file of files) {
        const version = prefix + file;
        if (applied.has(version)) {
          console.log(`[neon-migrate] skip ${version}`);
          continue;
        }
        console.log(`[neon-migrate] apply ${version}`);
        const sql = fs.readFileSync(path.join(dir, file), 'utf8');
        await client.query('begin');
        try {
          await client.query(sql);
          await client.query('insert into _fonix_neon_migrations (version) values ($1)', [version]);
          await client.query('commit');
        } catch (error) {
          await client.query('rollback');
          throw error;
        }
      }
    }
    console.log('[neon-migrate] up to date');
  } finally {
    await client.end();
  }
}

main().catch((error) => {
  console.error('[neon-migrate] failed:', (error && error.message) || error);
  process.exitCode = 1;
});
