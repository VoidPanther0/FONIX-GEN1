'use strict';

// ─────────────────────────────────────────────────────────────────────────────
// Guard for renderer-supplied SQL on the Neon Realtime seal path.
//
// `neon:realtime-seal` runs in the Electron main process, which holds the
// branch's database credentials. The renderer is trusted app UI, but it is not
// a trust boundary: any injected script there could seal `select * from
// profiles` or `device_sessions` and read every user's data. The documented
// use of the channel is the append-only event log, so only that table is
// allowed, and only through one plain SELECT.
// ─────────────────────────────────────────────────────────────────────────────

const MAX_SQL = 4000;
// Tables the renderer may read. fonix_neon_events holds no personal data.
const ALLOWED_TABLES = new Set(['fonix_neon_events']);
// Names that must never appear even in a comment-free, literal-free query.
const FORBIDDEN = /\b(?:pg_[a-z0-9_]+|information_schema|neon_auth|profiles|device_sessions|license_keys|entitlements|app_data|admins|admin_audit_log|payment_config|releases|dynamic_updates)\b/i;
const MUTATING = /\b(?:insert|update|delete|drop|alter|create|truncate|grant|revoke|copy|call|do|merge|vacuum|analyze|reindex|refresh|set|reset|listen|notify|load|into)\b/i;

class UnsafeSealQuery extends Error {
  constructor(message) {
    super(message);
    this.code = 'E_UNSAFE_SEAL_QUERY';
  }
}

/** Remove single-quoted literals ('' escapes included) so keywords inside data do not count. */
function stripStringLiterals(sql) {
  let out = '';
  let i = 0;
  while (i < sql.length) {
    const ch = sql[i];
    if (ch !== "'") { out += ch; i += 1; continue; }
    i += 1;
    while (i < sql.length) {
      if (sql[i] === "'" && sql[i + 1] === "'") { i += 2; continue; }
      if (sql[i] === "'") { i += 1; break; }
      i += 1;
    }
    out += "''";
  }
  return out;
}

/**
 * Validate a query before it is sealed. Returns the original string when it is
 * safe, throws UnsafeSealQuery otherwise.
 * @param {unknown} sql
 * @returns {string}
 */
function assertSealableSql(sql) {
  if (typeof sql !== 'string' || !sql.trim()) throw new UnsafeSealQuery('A SQL query is required.');
  if (sql.length > MAX_SQL) throw new UnsafeSealQuery(`The query is longer than ${MAX_SQL} characters.`);
  if (sql.includes('\0')) throw new UnsafeSealQuery('The query contains an invalid character.');
  if (sql.includes('--') || sql.includes('/*')) throw new UnsafeSealQuery('Comments are not allowed in a live query.');
  if (/\$[A-Za-z_0-9]*\$/.test(sql)) throw new UnsafeSealQuery('Dollar-quoted text is not allowed in a live query.');

  const clean = stripStringLiterals(sql).replace(/"/g, '');
  if (clean.includes(';')) throw new UnsafeSealQuery('Only a single statement is allowed.');
  if (!/^\s*select\b/i.test(clean)) throw new UnsafeSealQuery('Only a SELECT query can be watched.');
  if (MUTATING.test(clean)) throw new UnsafeSealQuery('The query contains a statement or keyword that changes data.');
  if (FORBIDDEN.test(clean)) throw new UnsafeSealQuery('The query touches data outside the event log.');

  const refs = [...clean.matchAll(/\b(?:from|join)\s+([a-z_][a-z0-9_.]*)/gi)].map((m) => m[1].toLowerCase());
  if (!refs.length) throw new UnsafeSealQuery('The query must read from the event log.');
  for (const ref of refs) {
    const parts = ref.split('.');
    const schema = parts.length > 1 ? parts[parts.length - 2] : 'public';
    const table = parts[parts.length - 1];
    if (schema !== 'public' || !ALLOWED_TABLES.has(table)) {
      throw new UnsafeSealQuery(`Watching ${ref} is not allowed. Only the event log can be watched live.`);
    }
  }
  return sql;
}

module.exports = { assertSealableSql, UnsafeSealQuery, ALLOWED_TABLES, MAX_SQL };
