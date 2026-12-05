// /api/auth/*  - Google-only sign-in against the SAME Supabase project the desktop app uses,
// with the session kept in HttpOnly cookies. Email+password routes are permanently removed (410).
//
//   POST /api/auth/logout
//   GET  /api/auth/session
//   GET  /api/auth/google?next=/account
//   GET  /api/auth/callback  (Supabase redirects here after Google)
//   GET  /api/me             session + plan (entitlement)
//   GET  /api/auth/remote-token  short-lived access token for the /app phone remote (same-origin only)
//   GET  /api/auth/app/start?challenge=&state=   desktop app: begin Google sign-in (see below)
//   GET  /api/auth/app/callback                  Supabase returns here; redirects to /app-signin#ticket=...
//   POST /api/auth/app/exchange {ticket, verifier}  -> session for the app (ticket <= 60 s, bound to the app's PKCE)
//   POST /api/auth/app/refresh  {refresh_token}     -> new session for the app
//   POST /api/auth/app/logout   (Bearer)            -> revoke
//   ANY  /api/auth/{login,signup,forgot,reset}  -> 410 Gone

import {
  b64url, clearCookie, clientIp, fail, isSameSiteRequest, json, parseCookies, rateLimited, readJson,
  safeNextPath, serializeCookie, type Env,
} from '../lib/http';
import { auth, rest, type SbSession } from '../lib/supabase';
import { open, safeEqual, seal, sha256b64url, TicketKeyMissing } from '../lib/ticket';
import {
  clearSessionCookies, getSession, isSecure, publicUser, sessionCookies,
} from '../lib/session';

function withCookies(res: Response, cookies: string[]): Response {
  for (const c of cookies) res.headers.append('set-cookie', c);
  return res;
}

function appSession(s: SbSession) {
  return { access_token: s.access_token, refresh_token: s.refresh_token, expires_in: s.expires_in || 3600, user: s.user ?? null };
}

/** Errors of the app hand-back flow are shown by the /app-signin page (fixed friendly texts, chosen by code). */
function appPage(code: string, _status = 400): Response {
  return new Response(null, { status: 302, headers: { location: `/app-signin#error=${code}`, 'cache-control': 'no-store', 'referrer-policy': 'no-referrer' } });
}

const REMOVED_ROUTES = new Set(['/api/auth/login', '/api/auth/signup', '/api/auth/forgot', '/api/auth/reset']);

export async function handleAuth(req: Request, env: Env, url: URL): Promise<Response | null> {
  const path = url.pathname;
  const ip = clientIp(req);

  if (REMOVED_ROUTES.has(path)) {
    return fail(410, 'gone', 'Email and password sign-in has been removed. Continue with Google at /login.');
  }

  if (path === '/api/auth/session' && req.method === 'GET') {
    const s = await getSession(req, env, url);
    if (!s) return json({ ok: true, signedIn: false });
    return withCookies(json({ ok: true, signedIn: true, user: publicUser(env, s.user) }), s.setCookies);
  }

  if (path === '/api/auth/remote-token' && req.method === 'GET') {
    // The phone remote (/app) needs the user's own access token to join its private Realtime
    // channel. Only same-origin fetches may read it; no refresh token is ever exposed.
    const site = req.headers.get('sec-fetch-site');
    if (site && site !== 'same-origin') return fail(403, 'bad_origin', 'Cross-site request blocked.');
    const s = await getSession(req, env, url);
    if (!s) return fail(401, 'not_signed_in', 'Sign in required.');
    let exp = Date.now() + 50 * 60_000;
    try { exp = JSON.parse(atob(s.token.split('.')[1].replace(/-/g, '+').replace(/_/g, '/'))).exp * 1000; } catch { /* keep default */ }
    return withCookies(json({ ok: true, access_token: s.token, expires_at: exp, user_id: s.user.id }), s.setCookies);
  }

  if (path === '/api/me' && req.method === 'GET') {
    const s = await getSession(req, env, url);
    if (!s) return fail(401, 'not_signed_in', 'Sign in required.');
    const ent = await rest<Array<Record<string, unknown>>>(
      env, `entitlements?user_id=eq.${encodeURIComponent(s.user.id)}&select=plan,status,period_end,updated_at&limit=1`,
      { token: s.token },
    );
    return withCookies(
      json({ ok: true, user: publicUser(env, s.user), entitlement: ent.ok && ent.data ? ent.data[0] ?? null : null }),
      s.setCookies,
    );
  }

  if (path === '/api/auth/google' && req.method === 'GET') {
    if (rateLimited(`google:${ip}`, 30, 60_000)) return fail(429, 'rate_limited', 'Too many attempts. Wait a minute.');
    const verifierBytes = crypto.getRandomValues(new Uint8Array(48));
    const verifier = b64url(verifierBytes);
    const challenge = b64url(new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(verifier))));
    const secure = isSecure(url);
    const next = safeNextPath(url.searchParams.get('next'));
    const authorize = `${env.SUPABASE_URL}/auth/v1/authorize?provider=google`
      + `&redirect_to=${encodeURIComponent(`${url.origin}/api/auth/callback`)}`
      + `&code_challenge=${challenge}&code_challenge_method=s256`;
    const res = new Response(null, { status: 302, headers: { location: authorize, 'cache-control': 'no-store' } });
    res.headers.append('set-cookie', serializeCookie('sb_pkce', verifier, { maxAge: 600, secure, path: '/api/auth' }));
    res.headers.append('set-cookie', serializeCookie('sb_next', next, { maxAge: 600, secure, path: '/api/auth' }));
    return res;
  }

  if (path === '/api/auth/callback' && req.method === 'GET') {
    const secure = isSecure(url);
    const cookies = parseCookies(req);
    const fin = (location: string, extra: string[] = []) => {
      const r = new Response(null, { status: 302, headers: { location, 'cache-control': 'no-store' } });
      for (const c of extra) r.headers.append('set-cookie', c);
      r.headers.append('set-cookie', clearCookie('sb_pkce', secure, '/api/auth'));
      r.headers.append('set-cookie', clearCookie('sb_next', secure, '/api/auth'));
      return r;
    };
    const code = url.searchParams.get('code');
    const verifier = cookies.sb_pkce;
    const provErr = url.searchParams.get('error');
    const provDesc = (url.searchParams.get('error_description') || '').replace(/[\u0000-\u001f<>]/g, ' ').slice(0, 160);
    const bad = (e: string, extra = '') => {
      // Log only a short code and Supabase's public error text: never the code, verifier or tokens.
      console.warn('auth.callback.fail', JSON.stringify({ e, provErr, provDesc: provDesc.slice(0, 80), hasCode: !!code, hasPkce: !!verifier, extra }));
      const d = e === 'provider_error' && (provDesc || provErr) ? `&detail=${encodeURIComponent(provDesc || provErr || '')}` : '';
      return fin(`/login?error=${e}${d}`);
    };
    if (provErr || url.searchParams.get('error_code')) return bad('provider_error');
    if (!code) return bad('no_code');
    if (!verifier) return bad('state_mismatch', 'pkce cookie missing');
    if (rateLimited(`cb:${ip}`, 30, 60_000)) return bad('exchange_failed', 'rate_limited');
    const r = await auth<SbSession>(env, 'token?grant_type=pkce', {
      method: 'POST', body: { auth_code: code, code_verifier: verifier },
    });
    if (!r.ok || !r.data?.access_token) return bad('exchange_failed', `status ${r.status}`);
    if (!r.data.refresh_token) return bad('session_failed', 'no refresh token');
    console.log('auth.callback.ok', JSON.stringify({ uid: r.data.user?.id ?? null }));
    return fin(safeNextPath(cookies.sb_next), sessionCookies(r.data, url));
  }


  // ---------------------------------------------------------------------------------------
  // Desktop app sign-in through this site. The app never talks to Supabase auth directly.
  //  1. app opens /api/auth/app/start?challenge=<S256 of its secret verifier>&state=<random>
  //  2. we run Google/Supabase PKCE server-side (our own verifier in an encrypted cookie)
  //  3. /api/auth/app/callback turns the result into a ticket: AES-GCM{refresh_token, challenge, exp 60 s}
  //     and redirects to /app-signin#ticket=..&state=.. which opens fonix://auth?ticket=..&state=..
  //  4. the app POSTs {ticket, verifier}; we check sha256(verifier)==challenge and trade the
  //     refresh token for a fresh session. Supabase refresh tokens are single-use, so a replayed
  //     ticket fails once the first exchange has rotated it.
  // ---------------------------------------------------------------------------------------
  if (path === '/api/auth/app/start' && req.method === 'GET') {
    if (rateLimited(`appstart:${ip}`, 20, 60_000)) return appPage('rate_limited', 429);
    const challenge = url.searchParams.get('challenge') || '';
    const state = url.searchParams.get('state') || '';
    if (!/^[A-Za-z0-9_-]{43}$/.test(challenge) || !/^[A-Za-z0-9_-]{16,128}$/.test(state)) {
      return appPage('invalid_link', 400);
    }
    const verifier = b64url(crypto.getRandomValues(new Uint8Array(48)));
    const sbChallenge = await sha256b64url(verifier);
    let flow: string;
    try {
      flow = await seal(env, 'flow', { v: verifier, c: challenge, s: state, exp: Date.now() + 10 * 60_000 });
    } catch (e) {
      if (e instanceof TicketKeyMissing) return appPage('not_configured', 503);
      throw e;
    }
    const secure = isSecure(url);
    const authorize = `${env.SUPABASE_URL}/auth/v1/authorize?provider=google`
      + `&redirect_to=${encodeURIComponent(`${url.origin}/api/auth/app/callback`)}`
      + `&code_challenge=${sbChallenge}&code_challenge_method=s256`;
    const res = new Response(null, { status: 302, headers: { location: authorize, 'cache-control': 'no-store' } });
    res.headers.append('set-cookie', serializeCookie('sb_app', flow, { maxAge: 600, secure, path: '/api/auth/app' }));
    return res;
  }

  if (path === '/api/auth/app/callback' && req.method === 'GET') {
    const secure = isSecure(url);
    const done = (frag: string) => {
      const r = new Response(null, { status: 302, headers: { location: `/app-signin#${frag}`, 'cache-control': 'no-store', 'referrer-policy': 'no-referrer' } });
      r.headers.append('set-cookie', clearCookie('sb_app', secure, '/api/auth/app'));
      return r;
    };
    const errFrag = (code: string) => 'error=' + code;
    if (rateLimited(`appcb:${ip}`, 30, 60_000)) return done(errFrag('rate_limited'));
    let flow: Record<string, any> | null;
    try {
      flow = await open(env, 'flow', parseCookies(req).sb_app || '');
    } catch (e) {
      if (e instanceof TicketKeyMissing) return done(errFrag('not_configured'));
      throw e;
    }
    const code = url.searchParams.get('code');
    if (!flow) return done(errFrag('expired'));
    if (!code) return done(errFrag('cancelled'));
    const r = await auth<SbSession>(env, 'token?grant_type=pkce', { method: 'POST', body: { auth_code: code, code_verifier: flow.v } });
    if (!r.ok || !r.data?.refresh_token) return done(errFrag('failed'));
    const ticket = await seal(env, 'ticket', { rt: r.data.refresh_token, c: flow.c, exp: Date.now() + 60_000 });
    return done(`ticket=${ticket}&state=${encodeURIComponent(flow.s)}`);
  }

  if (path === '/api/auth/app/exchange' && req.method === 'POST') {
    if (rateLimited(`appex:${ip}`, 20, 60_000)) return fail(429, 'rate_limited', 'Too many attempts. Wait a minute.');
    const body = await readJson<Record<string, unknown>>(req);
    const ticketStr = typeof body?.ticket === 'string' ? body.ticket : '';
    const verifier = typeof body?.verifier === 'string' ? body.verifier : '';
    if (!ticketStr || !/^[A-Za-z0-9_-]{32,256}$/.test(verifier)) return fail(400, 'bad_request', 'Invalid request.');
    let t: Record<string, any> | null;
    try { t = await open(env, 'ticket', ticketStr); } catch (e) {
      if (e instanceof TicketKeyMissing) return fail(503, 'not_configured', 'App sign-in is not configured on the server yet.');
      throw e;
    }
    if (!t || typeof t.rt !== 'string' || typeof t.c !== 'string') return fail(401, 'bad_ticket', 'This sign-in expired. Start again from the Fonix app.');
    if (!safeEqual(await sha256b64url(verifier), t.c)) return fail(401, 'bad_verifier', 'This sign-in does not belong to this app session.');
    const r = await auth<SbSession>(env, 'token?grant_type=refresh_token', { method: 'POST', body: { refresh_token: t.rt } });
    if (!r.ok || !r.data?.access_token) return fail(401, 'bad_ticket', 'This sign-in was already used or expired. Start again from the Fonix app.');
    return json({ ok: true, session: appSession(r.data) });
  }

  if (path === '/api/auth/app/refresh' && req.method === 'POST') {
    if (rateLimited(`appref:${ip}`, 60, 60_000)) return fail(429, 'rate_limited', 'Too many attempts. Wait a minute.');
    const body = await readJson<Record<string, unknown>>(req);
    const rt = typeof body?.refresh_token === 'string' ? body.refresh_token : '';
    if (!/^[A-Za-z0-9._-]{6,4096}$/.test(rt)) return fail(400, 'bad_request', 'Invalid request.');
    const r = await auth<SbSession>(env, 'token?grant_type=refresh_token', { method: 'POST', body: { refresh_token: rt } });
    if (!r.ok || !r.data?.access_token) {
      // 401 = the token is really dead (sign the app out); 502 = Supabase unreachable (keep the session).
      return r.status >= 400 && r.status < 500 ? fail(401, 'invalid_refresh', 'Session expired. Sign in again.') : fail(502, 'upstream', 'Sign-in service unavailable.');
    }
    return json({ ok: true, session: appSession(r.data) });
  }

  if (path === '/api/auth/app/logout' && req.method === 'POST') {
    const m = /^Bearer\s+([A-Za-z0-9._-]{20,4096})$/.exec(req.headers.get('authorization') || '');
    if (m) await auth(env, 'logout?scope=local', { method: 'POST', token: m[1] });
    return json({ ok: true });
  }

  // ---- everything below is a state-changing POST ----
  if (!path.startsWith('/api/auth/') || req.method !== 'POST') return null;
  if (!isSameSiteRequest(req, url)) return fail(403, 'bad_origin', 'Cross-site request blocked.');

  if (path === '/api/auth/logout') {
    const s = await getSession(req, env, url);
    if (s) await auth(env, 'logout', { method: 'POST', token: s.token });
    return withCookies(json({ ok: true }), clearSessionCookies(url));
  }

  return null;
}
