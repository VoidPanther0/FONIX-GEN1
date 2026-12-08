// Neon Postgres access for the website Worker.
//
// Uses the HTTP driver from @neondatabase/serverless, which works in the
// Workers runtime (no TCP sockets). DATABASE_URL is a Worker secret holding
// the pooled connection string; migrations use the unpooled one offline.

import { neon } from '@neondatabase/serverless';
import type { Env } from './http';

export type Row = Record<string, unknown>;

function connectionString(env: Env): string {
  const raw = env.DATABASE_URL || '';
  if (!raw) throw new Error('DATABASE_URL is not configured');
  // libpq-only options the HTTP driver does not understand.
  return raw
    .replace(/([?&])channel_binding=[^&]*/g, '$1')
    .replace(/[?&]$/, '');
}

export function db(env: Env) {
  return neon(connectionString(env));
}

/** Run one parameterised query and return its rows. */
export async function sql<T = Row>(env: Env, query: string, params: unknown[] = []): Promise<T[]> {
  return (await db(env).query(query, params)) as T[];
}

/** Run a query expected to return at most one row. */
export async function one<T = Row>(env: Env, query: string, params: unknown[] = []): Promise<T | null> {
  const rows = await sql<T>(env, query, params);
  return rows[0] ?? null;
}
