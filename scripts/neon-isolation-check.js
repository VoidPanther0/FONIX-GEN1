'use strict';

// Cross-user isolation check for the Fonix Postgres schema.
//
// Runs every probe inside ONE transaction and always ROLLS BACK, so it leaves no
// rows behind. It refuses to run without FONIX_DB_TEST=1: point it at a
// disposable/test branch only, never production.
//
//   $env:FONIX_DB_TEST=1
//   $env:DATABASE_URL_UNPOOLED='postgresql://...test-branch...'
//   node scripts/neon-isolation-check.js
//
// Apply the schema first with `npm run neon:migrate`.

const path = require('path');
const { Client } = require('pg');
const crypto = require('crypto');

try { require('dotenv').config({ path: path.join(__dirname, '..', '.env'), quiet: true }); } catch { /* optional */ }

if (process.env.FONIX_DB_TEST !== '1') {
  console.error('[isolation] Refusing to run: set FONIX_DB_TEST=1 and use a disposable database.');
  process.exit(2);
}

const raw = process.env.DATABASE_URL_UNPOOLED || process.env.DATABASE_URL || '';
if (!raw) {
  console.error('[isolation] DATABASE_URL_UNPOOLED / DATABASE_URL is not set.');
  process.exit(2);
}

let passed = 0;
const failures = [];
function check(name, ok, detail = '') {
  if (ok) { passed += 1; console.log(`PASS  ${name}`); }
  else { failures.push(name); console.log(`FAIL  ${name}${detail ? ' - ' + detail : ''}`); }
}

async function main() {
  const client = new Client({ connectionString: raw.replace('sslmode=require', 'sslmode=verify-full') });
  await client.connect();
  const host = (() => { try { return new URL(raw).hostname; } catch { return 'unknown'; } })();
  console.log(`[isolation] connected to ${host} (transaction will be rolled back)`);

  const userA = crypto.randomUUID();
  const userB = crypto.randomUUID();
  const tokenA = 'fnxd_test_' + crypto.randomBytes(16).toString('hex');
  const tokenB = 'fnxd_test_' + crypto.randomBytes(16).toString('hex');
  const hash = (v) => crypto.createHash('sha256').update(v).digest('hex');
  const keyA = 'FNX-TEST-' + crypto.randomBytes(6).toString('hex').toUpperCase();

  await client.query('begin');
  try {
    // Two users, each with a row that has the SAME kind/id but a different payload.
    await client.query(
      "insert into public.app_data (user_id, kind, id, payload) values ($1, 'notes', 'shared-id', $2::jsonb), ($3, 'notes', 'shared-id', $4::jsonb)",
      [userA, JSON.stringify({ owner: 'A' }), userB, JSON.stringify({ owner: 'B' })],
    );
    const ownA = await client.query("select payload from public.app_data where user_id = $1 and kind = 'notes' and id = 'shared-id'", [userA]);
    check('app_data: user A reads only A', ownA.rows.length === 1 && ownA.rows[0].payload.owner === 'A', JSON.stringify(ownA.rows));
    const ownB = await client.query("select payload from public.app_data where user_id = $1 and kind = 'notes' and id = 'shared-id'", [userB]);
    check('app_data: user B reads only B', ownB.rows.length === 1 && ownB.rows[0].payload.owner === 'B', JSON.stringify(ownB.rows));

    // A licence bound to A must never be reported for B.
    await client.query(
      `insert into public.license_keys (key_hash, key_hint, plan, user_id, device_id, device_name)
       values (public.fonix_key_hash($1), $2, 'monthly', $3, 'device-a', 'PC A')`,
      [keyA, 'FNX-****-****-****-' + keyA.slice(-4), userA],
    );
    const licA = await client.query('select public.fonix_license_status($1, $2) as o', [userA, 'device-a']);
    check('license status: A sees A', licA.rows[0].o && licA.rows[0].o.key_hint === 'FNX-****-****-****-' + keyA.slice(-4), JSON.stringify(licA.rows[0].o));
    const licB = await client.query('select public.fonix_license_status($1, $2) as o', [userB, 'device-b']);
    check('license status: B sees nothing', licB.rows[0].o === null, JSON.stringify(licB.rows[0].o));
    const stolen = await client.query('select public.fonix_activate_license($1, $2, $3, $4) as o', [userB, keyA, 'device-b', 'PC B']);
    check('activation: A key cannot be taken by B', stolen.rows[0].o && stolen.rows[0].o.code === 'key_in_use', JSON.stringify(stolen.rows[0].o));

    // Device tokens are looked up by hash and resolve to their own owner.
    await client.query('insert into public.device_sessions (user_id, token_hash, device_name) values ($1, $2, $3), ($4, $5, $6)', [
      userA, hash(tokenA), 'PC A', userB, hash(tokenB), 'PC B',
    ]);
    const devA = await client.query('select user_id from public.device_sessions where token_hash = $1', [hash(tokenA)]);
    check('device token: hash resolves to A only', devA.rows.length === 1 && devA.rows[0].user_id === userA);
    const cross = await client.query('select user_id from public.device_sessions where token_hash = $1 and user_id = $2', [hash(tokenA), userB]);
    check('device token: B cannot claim A token', cross.rows.length === 0);
  } finally {
    await client.query('rollback');
    await client.end();
  }
}

main().then(() => {
  console.log(`\n${passed} passed, ${failures.length} failed`);
  process.exit(failures.length ? 1 : 0);
}).catch((error) => {
  console.error('[isolation] crashed:', error && error.message);
  process.exit(1);
});
