// Endpoints the desktop app calls (besides Supabase itself):
//
//   POST /api/telemetry/app-open     { events: [...] }  -> { success, done: [ids] }
//   POST /api/telemetry/runs         { runs:   [...] }  -> { success, done: [ids] }
//   POST /api/telemetry/onboarding   { steps:  [...] }  -> { success, done: [ids] }
//   POST /api/feedback               { message, category?, email?, appVersion?, os? }
//   GET  /api/config/public          payment config + update switches + server time
//   GET  /api/time                   server clock (the app also reads the Date header)
//   GET  /api/health
//   GET  /api/me/entitlement         Authorization: Bearer <Supabase access token>
//
// Telemetry/feedback payloads are validated + allow-listed here, then written
// through SECURITY DEFINER functions (see the telemetry migration). Nothing the
// app is documented NEVER to send (prompts, audio, screens, paths, tool args)
// has a field to land in.

import { clientIp, fail, json, PUBLIC_CORS, rateLimited, readJson, type Env } from '../lib/http';
import { getBearerSession, getSession } from '../lib/session';
import { rest } from '../lib/supabase';
import { publicShape, scrub } from '../lib/plan-config';
import { licenseStatus } from './license';

const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const STEP_RE = /^[a-z_]{1,24}$/;
const DETAIL_RE = /^[a-z0-9_]{1,24}$/;
const CHARACTER_RE = /^(female|male)_[a-z_]{1,30}$/;
const MAX_BODY = 256 * 1024;
const MAX_EVENTS = 50;

type Obj = Record<string, unknown>;
const isObj = (v: unknown): v is Obj => Boolean(v) && typeof v === 'object' && !Array.isArray(v);
const str = (v: unknown, max: number): string | undefined =>
  typeof v === 'string' && v ? v.replace(/[\u0000-\u001f]/g, ' ').slice(0, max) : undefined;
const int = (v: unknown, max = 2_000_000_000): number => {
  const n = Math.floor(Number(v));
  return Number.isFinite(n) && n > 0 ? Math.min(n, max) : 0;
};
const iso = (v: unknown): string | undefined => {
  if (typeof v !== 'string') return undefined;
  const t = Date.parse(v);
  return Number.isNaN(t) ? undefined : new Date(t).toISOString();
};
const prune = (o: Obj): Obj => Object.fromEntries(Object.entries(o).filter(([, v]) => v !== undefined));

function cleanOpen(e: Obj): Obj | null {
  if (typeof e.id !== 'string' || !UUID_RE.test(e.id)) return null;
  if (e.type === 'close') return { id: e.id, type: 'close', sessionSeconds: Math.min(int(e.sessionSeconds), 31_536_000) };
  if (e.type !== 'open') return null;
  return prune({
    id: e.id, type: 'open', email: str(e.email, 320), deviceId: str(e.deviceId, 64), appVersion: str(e.appVersion, 32),
    platform: str(e.platform, 16), osVersion: str(e.osVersion, 64), openedAt: iso(e.openedAt),
  });
}

function cleanRun(e: Obj): Obj | null {
  if (typeof e.id !== 'string' || !UUID_RE.test(e.id)) return null;
  const mode = str(e.mode, 40);
  const status = str(e.status, 40);
  if (!mode || !status) return null;
  const tools = (Array.isArray(e.tools) ? e.tools : []).slice(0, 20)
    .filter((t): t is Obj => isObj(t) && typeof t.name === 'string' && t.name.length > 0)
    .map((t) => ({ name: String(t.name).slice(0, 64), calls: int(t.calls, 100000), errors: int(t.errors, 100000) }));
  return prune({
    id: e.id, email: str(e.email, 320), deviceId: str(e.deviceId, 64), appVersion: str(e.appVersion, 32), at: iso(e.at),
    mode, route: str(e.route, 40), trigger: str(e.trigger, 40), origin: str(e.origin, 40), status,
    errorKind: str(e.errorKind, 40) ?? '',
    steps: int(e.steps, 100000), toolCalls: int(e.toolCalls, 100000), toolErrors: int(e.toolErrors, 100000),
    held: int(e.held, 100000), refused: int(e.refused, 100000), durationMs: int(e.durationMs, 86_400_000 * 2), tools,
  });
}

function cleanStep(e: Obj): Obj | null {
  if (typeof e.id !== 'string' || !UUID_RE.test(e.id)) return null;
  if (typeof e.step !== 'string' || !STEP_RE.test(e.step)) return null;
  const from = typeof e.from === 'string' && STEP_RE.test(e.from) ? e.from : undefined;
  return prune({
    id: e.id, step: e.step, from, fromSeconds: from ? Math.min(int(e.fromSeconds), 21_600) : undefined,
    detail: typeof e.detail === 'string' && DETAIL_RE.test(e.detail) ? e.detail : undefined,
    character: typeof e.character === 'string' && CHARACTER_RE.test(e.character) ? e.character : undefined,
    device: str(e.device ?? e.deviceId, 64), appVersion: str(e.appVersion, 32), at: iso(e.at),
  });
}

async function ingest(req: Request, env: Env, key: 'events' | 'runs' | 'steps', rpc: string, clean: (e: Obj) => Obj | null): Promise<Response> {
  if (rateLimited(`ingest:${clientIp(req)}`, 120, 60_000)) return fail(429, 'rate_limited', undefined, PUBLIC_CORS);
  const body = await readJson<Obj>(req, MAX_BODY);
  const list = body && Array.isArray(body[key]) ? (body[key] as unknown[]) : null;
  if (!list) return fail(400, 'bad_request', `Expected { ${key}: [...] }`, PUBLIC_CORS);
  const cleaned = list.slice(0, MAX_EVENTS).filter(isObj).map(clean).filter((x): x is Obj => x !== null);
  // Events that can never be valid are acknowledged so the app drops them (its contract:
  // anything not in `done` is retried).
  const rejected = list.slice(0, MAX_EVENTS)
    .filter((e) => isObj(e) && typeof e.id === 'string' && !cleaned.some((c) => c.id === e.id))
    .map((e) => (e as Obj).id as string);
  if (!cleaned.length) return json({ success: true, done: rejected }, 200, PUBLIC_CORS);

  const r = await rest<string[]>(env, `rpc/${rpc}`, { method: 'POST', body: { p: cleaned } });
  if (!r.ok || !Array.isArray(r.data)) {
    // e.g. migration not applied yet: a 503 makes the app keep the events and retry later.
    return json({ success: false, error: 'ingest_unavailable', done: [] }, 503, PUBLIC_CORS);
  }
  return json({ success: true, done: [...r.data, ...rejected] }, 200, PUBLIC_CORS);
}

async function feedback(req: Request, env: Env): Promise<Response> {
  if (rateLimited(`feedback:${clientIp(req)}`, 10, 10 * 60_000)) return fail(429, 'rate_limited', 'Too many messages. Try again later.', PUBLIC_CORS);
  const b = await readJson<Obj>(req, 32 * 1024);
  const nested = b && isObj(b.payload) ? b.payload : b; // the app's old form posts { payload: {...} }
  const message = nested ? str(nested.message ?? nested.text ?? nested.feedback, 5000) : undefined;
  if (!nested || !message) return fail(400, 'bad_request', 'A message is required.', PUBLIC_CORS);
  const email = str(nested.email, 320);
  const row = prune({
    message,
    category: str(nested.category ?? nested.type, 40),
    email: email && /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email) ? email : undefined,
    appVersion: str(nested.appVersion ?? nested.app_version, 32),
    os: str(nested.os, 64),
  });
  const r = await rest(env, 'rpc/submit_feedback', { method: 'POST', body: { p: row } });
  if (!r.ok) return json({ success: false, error: 'feedback_unavailable' }, 503, PUBLIC_CORS);
  return json({ success: true, stored: true }, 200, PUBLIC_CORS);
}

const DEFAULT_SUPPORT_EMAIL = 'sachinsap20@gmail.com';

// The three plans Fonix is sold as. Owner: change prices here, or override any field from the
// admin panel (payment_config.payload.plans[] matched by `code`). monthly/yearly prices are PLACEHOLDERS.
const DEFAULT_PLANS: Array<{ code: string; name: string; badge?: string; days: number; priceUsd: number; pricePkr: number; features: string[] }> = [
  { code: 'monthly', name: 'Fonix Monthly', days: 30, priceUsd: 9, pricePkr: 2500,
    features: ['Full Fonix AI on one Windows PC', 'Key runs for exactly 30 days from activation', 'Bring your own API keys', 'Updates while your key is active', 'Support by email'] },
  { code: 'yearly', name: 'Fonix Yearly', badge: 'Best value', days: 365, priceUsd: 49, pricePkr: 13500,
    features: ['Full Fonix AI on one Windows PC', 'Key runs for exactly 365 days from activation', 'Bring your own API keys', 'Updates while your key is active', 'Support by email'] },
  { code: 'lifetime', name: 'Fonix Lifetime', badge: 'Yours for life', days: 0, priceUsd: 59, pricePkr: 15700,
    features: ['Full Fonix AI on one Windows PC', 'Never expires', 'Bring your own API keys', 'All updates included', 'Priority support'] },
];

const num = (v: unknown): number | undefined => (typeof v === 'number' && Number.isFinite(v) && v >= 0 ? v : undefined);

/** Exactly monthly / yearly / lifetime: stored values override defaults; cloud and unknown codes are dropped. */
function buildPlans(stored: Obj): Obj[] {
  const list = Array.isArray(stored.plans) ? stored.plans.filter(isObj) : [];
  return DEFAULT_PLANS.map((d) => {
    const r = list.find((x) => x.code === d.code) ?? {};
    const features = Array.isArray(r.features) ? r.features.map((f) => str(f, 200)).filter((f): f is string => Boolean(f)).slice(0, 12) : [];
    const name = str(r.name, 60);
    return {
      code: d.code,
      // names from older configs still say Stonic or Cloud: fall back to the default
      name: name && !/stonic|cloud/i.test(name) ? name : d.name,
      badge: str(r.badge, 40) && !/stonic|cloud/i.test(String(r.badge)) ? str(r.badge, 40) : d.badge,
      days: d.days,
      months: d.days === 0 ? 0 : d.days === 30 ? 1 : 12,
      priceUsd: num(r.priceUsd) ?? d.priceUsd,
      pricePkr: num(r.pricePkr) ?? d.pricePkr,
      features: features.length ? features : d.features,
    };
  }).map((p) => prune(p));
}

async function publicConfig(env: Env): Promise<Response> {
  const [cfg, settings] = await Promise.all([
    rest<Array<{ payload: Obj }>>(env, 'payment_config?select=payload&id=eq.default&limit=1'),
    rest<Obj[]>(env, 'update_settings?select=exe_updates_enabled,dynamic_updates_enabled,message&id=eq.1&limit=1'),
  ]);
  const stored = cfg.ok && Array.isArray(cfg.data) ? cfg.data[0]?.payload ?? {} : {};
  // Legacy keys the app already reads stay (minus anything secret-looking); plan/payments/supportEmail are rebuilt from a whitelist.
  const storedObj = isObj(stored) ? stored : {};
  const config: Obj = { ...(scrub(storedObj) as Obj), ...publicShape(storedObj), plans: buildPlans(storedObj) };
  const sw = settings.ok && Array.isArray(settings.data) ? settings.data[0] ?? null : null;
  const supportEmail = typeof config.supportEmail === 'string' && config.supportEmail ? config.supportEmail : DEFAULT_SUPPORT_EMAIL;
  config.supportEmail = supportEmail;
  config.support_email = supportEmail;
  if (isObj(config.support)) config.support = { ...config.support, email: supportEmail };
  // Public client config for the phone remote page. The Supabase publishable key is
  // meant to be public (it ships in the desktop app too); RLS protects the data.
  config.supabaseUrl = env.SUPABASE_URL;
  config.supabaseKey = env.SUPABASE_PUBLISHABLE_KEY;
  return json({ success: true, ok: true, config, ...config, updates: sw, serverTime: new Date().toISOString() }, 200, {
    ...PUBLIC_CORS, 'cache-control': 'public, max-age=60, s-maxage=60',
  });
}

/** Same decision the app makes locally in accessEnvelope(), available to the website / other clients. */
async function entitlement(req: Request, env: Env, url: URL): Promise<Response> {
  const s = (await getBearerSession(req, env)) ?? (await getSession(req, env, url));
  if (!s) return fail(401, 'not_signed_in', 'Sign in required.');
  const r = await rest<Array<{ plan: string | null; status: string | null; period_end: string | null }>>(
    env, `entitlements?user_id=eq.${encodeURIComponent(s.user.id)}&select=plan,status,period_end&limit=1`, { token: s.token },
  );
  if (!r.ok) return fail(502, 'entitlement_unavailable', 'Could not read your plan.');
  const ent = Array.isArray(r.data) ? r.data[0] ?? null : null;
  const plan = ent?.plan ?? null;
  const status = ent?.status ?? 'none';
  const periodEnd = ent?.period_end ?? null;
  const notExpired = !periodEnd || new Date(periodEnd).getTime() > Date.now();
  const approved = Boolean(ent) && notExpired && ['active', 'trialing', 'lifetime'].includes(status);
  // One device per key: when the app sends its deviceId, the plan only counts if a license is bound to THIS device.
  const deviceId = url.searchParams.get('deviceId');
  if (deviceId) {
    if (!/^[A-Za-z0-9][A-Za-z0-9._:-]{5,127}$/.test(deviceId)) return fail(400, 'bad_request', 'deviceId is not valid.');
    const lic = await licenseStatus(env, s.token, deviceId);
    if (!lic) return json({ success: true, ok: true, approved: false, plan, status, periodEnd, email: s.user.email || '', license: { error: 'license_unavailable' } });
    if (lic.available) {
      const licensed = lic.active && !lic.expired && lic.deviceMatch;
      return json({
        success: true, ok: true, approved: licensed, plan: licensed ? lic.plan ?? plan : plan, status: licensed ? status : lic.expired ? 'expired' : 'inactive', periodEnd: lic.expiresAt ?? periodEnd,
        email: s.user.email || '',
        license: {
          active: lic.active, deviceMatch: lic.deviceMatch, plan: lic.plan, keyHint: lic.keyHint,
          expiresAt: lic.expiresAt, daysLeft: lic.daysLeft, durationDays: lic.durationDays, expired: lic.expired,
        },
      });
    }
  }
  return json({ success: true, ok: true, approved, plan, status, periodEnd, email: s.user.email || '' });
}

export async function handleApp(req: Request, env: Env, url: URL): Promise<Response | null> {
  const p = url.pathname;
  if (p === '/api/health') return json({ ok: true, service: 'fonix-web', time: new Date().toISOString() }, 200, PUBLIC_CORS);
  if (p === '/api/time') return json({ ok: true, now: Date.now(), iso: new Date().toISOString() }, 200, PUBLIC_CORS);
  if (p === '/api/config/public' && req.method === 'GET') return publicConfig(env);
  if (p === '/api/me/entitlement' && req.method === 'GET') return entitlement(req, env, url);

  if (req.method !== 'POST') return null;
  if (p === '/api/telemetry/app-open') return ingest(req, env, 'events', 'ingest_app_events', cleanOpen);
  if (p === '/api/telemetry/runs') return ingest(req, env, 'runs', 'ingest_run_events', cleanRun);
  if (p === '/api/telemetry/onboarding') return ingest(req, env, 'steps', 'ingest_onboarding_steps', cleanStep);
  if (p === '/api/feedback') return feedback(req, env);
  return null;
}
