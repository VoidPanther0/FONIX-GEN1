// Cookie session handling on top of Supabase Auth.
//
// The browser never sees the tokens: they live in HttpOnly cookies set by this
// Worker. Every protected request re-validates the access token with Supabase
// (the authority), refreshing it with the refresh cookie when it has expired.

import { clearCookie, parseCookies, serializeCookie, type Env } from './http';
import { auth, type SbSession, type SbUser } from './supabase';

export const AT_COOKIE = 'sb_at';
export const RT_COOKIE = 'sb_rt';
const REFRESH_MAX_AGE = 60 * 60 * 24 * 30;

export interface Session {
  user: SbUser;
  token: string;
  /** Set-Cookie headers to attach to the response (only when the session was refreshed). */
  setCookies: string[];
}

export const isSecure = (url: URL): boolean => url.protocol === 'https:';

export function sessionCookies(s: SbSession, url: URL): string[] {
  const secure = isSecure(url);
  return [
    serializeCookie(AT_COOKIE, s.access_token, { maxAge: Math.min(s.expires_in || 3600, 3600), secure }),
    serializeCookie(RT_COOKIE, s.refresh_token, { maxAge: REFRESH_MAX_AGE, secure, path: '/' }),
  ];
}

export function clearSessionCookies(url: URL): string[] {
  const secure = isSecure(url);
  return [clearCookie(AT_COOKIE, secure), clearCookie(RT_COOKIE, secure)];
}

// Short-lived cache of validated tokens, so one page load (many API calls) costs one GoTrue call.
const verified = new Map<string, { user: SbUser; until: number }>();

async function verifyToken(env: Env, token: string): Promise<SbUser | null> {
  const hit = verified.get(token);
  if (hit && hit.until > Date.now()) return hit.user;
  const r = await auth<SbUser>(env, 'user', { token });
  if (!r.ok || !r.data || !r.data.id) {
    verified.delete(token);
    return null;
  }
  if (verified.size > 500) verified.clear();
  verified.set(token, { user: r.data, until: Date.now() + 20_000 });
  return r.data;
}

export async function getSession(req: Request, env: Env, url: URL): Promise<Session | null> {
  const cookies = parseCookies(req);
  const at = cookies[AT_COOKIE];
  if (at) {
    const user = await verifyToken(env, at);
    if (user) return { user, token: at, setCookies: [] };
  }
  const rt = cookies[RT_COOKIE];
  if (!rt) return null;
  const r = await auth<SbSession>(env, 'token?grant_type=refresh_token', { method: 'POST', body: { refresh_token: rt } });
  if (!r.ok || !r.data || !r.data.access_token) return null;
  const user = r.data.user ?? (await verifyToken(env, r.data.access_token));
  if (!user) return null;
  return { user, token: r.data.access_token, setCookies: sessionCookies(r.data, url) };
}

/** Bearer-token variant for the desktop app (no cookies, no CSRF surface). */
export async function getBearerSession(req: Request, env: Env): Promise<Session | null> {
  const h = req.headers.get('authorization') || '';
  const m = /^Bearer\s+([A-Za-z0-9._-]{20,4096})$/.exec(h);
  if (!m) return null;
  const user = await verifyToken(env, m[1]);
  return user ? { user, token: m[1], setCookies: [] } : null;
}

export function adminEmails(env: Env): string[] {
  return (env.ADMIN_EMAILS || '')
    .split(',')
    .map((s) => s.trim().toLowerCase())
    .filter(Boolean);
}

/**
 * Server-side admin gate: allow-listed email AND a confirmed address. The
 * database enforces the same rule independently (public.is_admin()).
 */
export function isAdmin(env: Env, user: SbUser): boolean {
  const email = (user.email || '').toLowerCase();
  const confirmed = Boolean(user.email_confirmed_at || user.confirmed_at);
  return Boolean(email) && confirmed && adminEmails(env).includes(email);
}

export function publicUser(env: Env, user: SbUser) {
  const meta = (user.user_metadata || {}) as Record<string, unknown>;
  const str = (v: unknown) => (typeof v === 'string' && v ? v.slice(0, 200) : null);
  const avatar = str(meta.avatar_url) || str(meta.picture);
  return {
    id: user.id,
    email: user.email || '',
    name: str(meta.full_name) || str(meta.name),
    avatarUrl: avatar && avatar.startsWith('https://') ? avatar : null,
    isAdmin: isAdmin(env, user),
  };
}
