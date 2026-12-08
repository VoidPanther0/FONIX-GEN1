'use strict';
// Regression tests for the renderer-supplied SQL guard on the Realtime seal path.
// Plain Node: `node Fonix/services/neon/sql-guard.test.js`

const assert = require('assert');
const { assertSealableSql, UnsafeSealQuery } = require('./sql-guard');

let passed = 0;
function test(name, fn) {
  try {
    fn();
    passed += 1;
    console.log(`ok - ${name}`);
  } catch (error) {
    console.error(`FAIL - ${name}: ${error.message}`);
    process.exitCode = 1;
  }
}

const rejects = (sql) => assert.throws(() => assertSealableSql(sql), UnsafeSealQuery, String(sql));
const accepts = (sql) => assert.strictEqual(assertSealableSql(sql), sql);

test('the documented event-log query is allowed', () => {
  accepts('SELECT id, kind, payload FROM fonix_neon_events ORDER BY id DESC LIMIT 20');
  accepts("select id from public.fonix_neon_events where kind = 'smoke' and payload->>'marker' = $1");
  accepts("SELECT * FROM fonix_neon_events WHERE kind = 'this; is not a second statement'");
});

test('data-changing statements are refused', () => {
  rejects('DELETE FROM fonix_neon_events');
  rejects('UPDATE fonix_neon_events SET kind = $1');
  rejects("WITH x AS (DELETE FROM fonix_neon_events RETURNING *) SELECT * FROM x");
  rejects('SELECT * FROM fonix_neon_events; DROP TABLE profiles');
  rejects('SELECT * INTO copied FROM fonix_neon_events');
});

test('other users\' data cannot be reached', () => {
  rejects('SELECT * FROM profiles');
  rejects('SELECT * FROM public.device_sessions');
  rejects('SELECT * FROM neon_auth."user"');
  rejects("SELECT * FROM fonix_neon_events WHERE id IN (SELECT user_id FROM license_keys)");
  rejects("SELECT * FROM fonix_neon_events, app_data");
  rejects('SELECT * FROM information_schema.tables');
  rejects('SELECT * FROM pg_catalog.pg_shadow');
});

for (const [label, sql] of [
  ['comments', 'SELECT * FROM fonix_neon_events -- where is it'],
  ['block comments', 'SELECT /* x */ * FROM fonix_neon_events'],
  ['dollar quoting', "SELECT $$ FROM profiles $$"],
  ['no table', 'SELECT 1'],
  ['non-select', 'EXPLAIN SELECT * FROM fonix_neon_events'],
  ['empty', '   '],
]) test(`${label} is refused`, () => rejects(sql));

test('a non-string or oversized query is refused', () => {
  rejects(null);
  rejects(42);
  rejects(`SELECT * FROM fonix_neon_events WHERE kind = '${'x'.repeat(5000)}'`);
});

console.log(`\n${passed} passed${process.exitCode ? ', failures above' : ''}`);
