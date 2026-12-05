// Thin Supabase REST/Auth client. Only the PUBLISHABLE key is ever used here;
// privileged operations run with the signed-in admin's own JWT and are
// authorised by RLS (public.is_admin()).

import type { Env } from './http';

export interface SbResult<T = unknown> {
  ok: boolean;
  status: number;
  data: T | null;
  headers: Headers;
}

export interface SbUser {
  id: string;
  email?: string;
  email_confirmed_at?: string | null;
  confirmed_at?: string | null;
  user_metadata?: Record<string, unknown>;
  app_metadata?: Record<string, unknown>;
}

export interface SbSession {
  access_token: string;
  refresh_token: string;
  expires_in: number;
  user?: SbUser;
}

interface CallOpts {
  /** User access token; defaults to the publishable key (anonymous role). */
  token?: string | null;
  method?: string;
  body?: unknown;
  rawBody?: BodyInit;
  headers?: Record<string, string>;
}

async function call<T>(env: Env, path: string, o: CallOpts = {}): Promise<SbResult<T>> {
  const headers: Record<string, string> = {
    apikey: env.SUPABASE_PUBLISHABLE_KEY,
    authorization: `Bearer ${o.token || env.SUPABASE_PUBLISHABLE_KEY}`,
    accept: 'application/json',
    ...(o.headers || {}),
  };
  let body: BodyInit | undefined = o.rawBody;
  if (o.body !== undefined) {
    headers['content-type'] = 'application/json';
    body = JSON.stringify(o.body);
  }
  let res: Response;
  try {
    res = await fetch(`${env.SUPABASE_URL}${path}`, { method: o.method || 'GET', headers, body });
  } catch {
    return { ok: false, status: 502, data: null, headers: new Headers() };
  }
  let data: unknown = null;
  const text = await res.text();
  if (text) {
    try { data = JSON.parse(text); } catch { data = text; }
  }
  return { ok: res.ok, status: res.status, data: data as T, headers: res.headers };
}

/** PostgREST call, e.g. rest(env, 'releases?select=*', { token }). */
export const rest = <T = unknown>(env: Env, path: string, o: CallOpts = {}) => call<T>(env, `/rest/v1/${path}`, o);

/** GoTrue call, e.g. auth(env, 'token?grant_type=password', { method: 'POST', body }). */
export const auth = <T = unknown>(env: Env, path: string, o: CallOpts = {}) => call<T>(env, `/auth/v1/${path}`, o);

export const storage = <T = unknown>(env: Env, path: string, o: CallOpts = {}) => call<T>(env, `/storage/v1/${path}`, o);

/** Row count via the Content-Range header (cheap HEAD-style count). */
export async function count(env: Env, table: string, filter: string, token?: string | null): Promise<number | null> {
  const r = await rest(env, `${table}?select=id${filter ? `&${filter}` : ''}&limit=1`, {
    token,
    headers: { prefer: 'count=exact' },
  });
  if (!r.ok) return null;
  const range = r.headers.get('content-range') || '';
  const total = Number(range.split('/')[1]);
  return Number.isFinite(total) ? total : null;
}

/** Escape a value for use inside a PostgREST filter (eq.<value>). */
export const pgValue = (v: string): string => encodeURIComponent(v);
