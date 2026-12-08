// Neon Postgres access for the website Worker.
//
// Uses the HTTP driver from @neondatabase/serverless, which works in the
// Workers runtime (no TCP sockets). DATABASE_URL is a Worker secret holding
// the pooled connection string; migrations use the unpooled one offline.

import { neon } from '@neondatabase/serverless';
import type { Env } from './http';
import { rateLimited } from './http';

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

/**
 * Shared rate limit (public.fonix_rate_limit, one atomic row per bucket).
 * Returns true when the caller is over the limit. If the database is
 * unavailable it degrades to the isolate-local counter instead of failing open.
 */
export async function rateLimit(env: Env, key: string, limit: number, windowMs: number): Promise<boolean> {
  try {
    const row = await one<{ limited: boolean }>(env, 'select public.fonix_rate_limit($1, $2, $3) as limited', [key, limit, windowMs]);
    return row?.limited === true;
  } catch (e) {
    console.warn('rate limit store unavailable; using in-memory fallback', (e as Error)?.message);
    return rateLimited(key, limit, windowMs);
  }
}

export interface AuthEvent {
  event: string;
  userId?: string | null;
  email?: string | null;
  deviceId?: string | null;
  ip?: string | null;
  userAgent?: string | null;
  detail?: Record<string, unknown> | null;
}

/**
 * Structured authentication audit event. Best effort: an audit write must never
 * break sign-in. Callers pass identifiers only - never a password or a token.
 */
export async function logAuthEvent(env: Env, e: AuthEvent): Promise<void> {
  try {
    await sql(
      env,
      `insert into public.auth_events (event, user_id, email, device_id, ip, user_agent, detail)
       values ($1, $2, $3, $4, $5, $6, $7::jsonb)`,
      [e.event, e.userId ?? null, e.email ?? null, e.deviceId ?? null, e.ip ?? null, (e.userAgent || '').slice(0, 200) || null,
        e.detail ? JSON.stringify(e.detail) : null],
    );
  } catch (err) {
    console.warn('auth event not stored', e.event, (err as Error)?.message);
  }
}
