// /api/admin/*  — admin panel API.
//
// Authorisation, three layers:
//   1. Valid Supabase session cookie (re-verified with Supabase on every request).
//   2. The signed-in user's CONFIRMED email must be in ADMIN_EMAILS (allow-list).
//   3. Every database call runs with the admin's OWN JWT, so Postgres RLS
//      (public.is_admin(), see the SQL migrations) must agree. No service-role key.
// State-changing calls also require a same-site Origin (CSRF) and are written to
// public.admin_audit_log.

import { fail, isSameSiteRequest, json, readJson, hex, type Env } from '../lib/http';
import { cmpVersion, isVersion } from '../lib/semver';
import { getSession, isAdmin, publicUser, type Session } from '../lib/session';
import { count, rest, storage } from '../lib/supabase';
import { normalizeStored } from '../lib/plan-config';

type Obj = Record<string, unknown>;
const MAX_UPLOAD = 40 * 1024 * 1024;

const isObj = (v: unknown): v is Obj => Boolean(v) && typeof v === 'object' && !Array.isArray(v);
const strField = (v: unknown, max: number): string | null => (typeof v === 'string' ? v.trim().slice(0, max) : null);
const httpsUrl = (v: unknown): string | null => {
  if (typeof v !== 'string') return null;
  const s = v.trim();
  try { return new URL(s).protocol === 'https:' && s.length <= 2048 ? s : null; } catch { return null; }
};
const pct = (v: unknown): number | null => {
  const n = Number(v);
  return Number.isInteger(n) && n >= 0 && n <= 100 ? n : null;
};
const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

class ValidationError extends Error {}

function need<T>(v: T | null | undefined, msg: string): T {
  if (v === null || v === undefined || v === '') throw new ValidationError(msg);
  return v;
}

// ----------------------------------------------------------------- input mapping
function releaseRow(b: Obj, partial: boolean): Obj {
  const row: Obj = {};
  const has = (k: string) => b[k] !== undefined;
  if (!partial || has('version')) {
    const v = strField(b.version, 40);
    if (!isVersion(v)) throw new ValidationError('Version must look like 1.2.3 (optionally -beta.1).');
    row.version = v;
  }
  if (has('platform')) row.platform = need(['win32', 'darwin', 'linux'].includes(String(b.platform)) ? b.platform : null, 'Unknown platform.');
  if (has('channel')) row.channel = need(['stable', 'beta'].includes(String(b.channel)) ? b.channel : null, 'Unknown channel.');
  if (has('notes')) row.notes = strField(b.notes, 20000) ?? '';
  if (!partial || has('download_url')) row.download_url = need(httpsUrl(b.download_url), 'Download URL must be an https:// link (e.g. a GitHub release asset).');
  if (has('release_page_url')) row.release_page_url = b.release_page_url ? need(httpsUrl(b.release_page_url), 'Release page URL must be https://.') : null;
  if (has('file_name')) row.file_name = strField(b.file_name, 200) || null;
  if (has('size_bytes')) row.size_bytes = b.size_bytes === null || b.size_bytes === '' ? null : need(Number.isFinite(Number(b.size_bytes)) && Number(b.size_bytes) >= 0 ? Math.floor(Number(b.size_bytes)) : null, 'Invalid size.');
  if (has('sha256')) {
    const s = b.sha256 === null || b.sha256 === '' ? null : String(b.sha256).trim().toLowerCase();
    if (s !== null && !/^[0-9a-f]{64}$/.test(s)) throw new ValidationError('SHA-256 must be 64 hex characters.');
    row.sha256 = s;
  }
  if (has('mandatory')) row.mandatory = b.mandatory === true;
  if (has('min_supported_version')) {
    const m = b.min_supported_version === null || b.min_supported_version === '' ? null : strField(b.min_supported_version, 40);
    if (m !== null && !isVersion(m)) throw new ValidationError('Minimum supported version must look like 1.2.3.');
    row.min_supported_version = m;
  }
  if (has('rollout_percent')) row.rollout_percent = need(pct(b.rollout_percent), 'Rollout must be a whole number 0-100.');
  if (has('published')) row.published = b.published === true;
  return row;
}

function dynamicRow(b: Obj, partial: boolean): Obj {
  const row: Obj = {};
  const has = (k: string) => b[k] !== undefined;
  if (!partial || has('version')) {
    const v = strField(b.version, 40);
    if (!isVersion(v)) throw new ValidationError('Patch version must look like 1.2.3.');
    row.version = v;
  }
  if (has('channel')) row.channel = need(['stable', 'beta'].includes(String(b.channel)) ? b.channel : null, 'Unknown channel.');
  if (has('patch_kind')) row.patch_kind = need(['ui-bundle', 'js-patch'].includes(String(b.patch_kind)) ? b.patch_kind : null, 'Unknown patch kind.');
  if (!partial || has('target_min_app')) {
    const v = strField(b.target_min_app, 40);
    if (!isVersion(v)) throw new ValidationError('Minimum app version must look like 1.0.0.');
    row.target_min_app = v;
  }
  if (has('target_max_app')) {
    const v = b.target_max_app === null || b.target_max_app === '' ? null : strField(b.target_max_app, 40);
    if (v !== null && !isVersion(v)) throw new ValidationError('Maximum app version must look like 1.0.9.');
    row.target_max_app = v;
  }
  if (has('bundle_path')) row.bundle_path = b.bundle_path ? need(/^[A-Za-z0-9][A-Za-z0-9._\-/]{0,299}$/.test(String(b.bundle_path)) && !String(b.bundle_path).includes('..') ? String(b.bundle_path) : null, 'Invalid bundle path.') : null;
  if (has('bundle_url')) row.bundle_url = b.bundle_url ? need(httpsUrl(b.bundle_url), 'Bundle URL must be https://.') : null;
  if (!partial || has('sha256')) {
    const s = String(b.sha256 || '').trim().toLowerCase();
    if (!/^[0-9a-f]{64}$/.test(s)) throw new ValidationError('SHA-256 must be 64 hex characters.');
    row.sha256 = s;
  }
  if (has('size_bytes')) row.size_bytes = b.size_bytes === null || b.size_bytes === '' ? null : Math.max(0, Math.floor(Number(b.size_bytes)) || 0);
  if (has('notes')) row.notes = strField(b.notes, 20000) ?? '';
  if (has('rollout_percent')) row.rollout_percent = need(pct(b.rollout_percent), 'Rollout must be a whole number 0-100.');
  if (has('enabled')) row.enabled = b.enabled === true;
  if (has('kill_switch')) row.kill_switch = b.kill_switch === true;
  if (!partial && !row.bundle_path && !row.bundle_url) throw new ValidationError('Upload a bundle or give a bundle URL.');
  return row;
}

// ---------------------------------------------------------------------- helpers
function dbError(r: { status: number; data: unknown }): Response {
  const d = (isObj(r.data) ? r.data : {}) as Obj;
  const code = String(d.code || '');
  const raw = String(d.message || 'Database error');
  let message = raw;
  if (code === '23505') message = 'That version already exists for this platform/channel.';
  else if (code === '23514') message = /published_needs_sha/.test(raw) ? 'A published release needs its SHA-256 checksum.' : `Rejected by a database check: ${raw}`;
  else if (code === 'PGRST205' || code === '42P01') message = 'A database table is missing. Apply the SQL migrations first (see supabase/SCHEMA.md).';
  else if (code === 'PGRST202' || code === '42883') message = 'NOT_SET_UP: a database function is missing. Paste supabase/migrations/20261205200000_admin_panel_rpcs.sql into the Supabase SQL editor.';
  else if (r.status === 401 || r.status === 403 || code === '42501') message = 'The database refused this action (RLS). Is the admin row present and your email confirmed?';
  return fail(r.status >= 400 && r.status < 500 ? (r.status === 401 ? 403 : r.status) : 502, code || 'db_error', message);
}

async function audit(env: Env, s: Session, action: string, targetType: string, targetId: string | null, before: unknown, after: unknown) {
  await rest(env, 'admin_audit_log', {
    method: 'POST', token: s.token, headers: { prefer: 'return=minimal' },
    body: {
      admin_email: s.user.email, admin_user_id: s.user.id, action, target_type: targetType,
      target_id: targetId, before_json: before ?? null, after_json: after ?? null,
    },
  });
}

const one = (d: unknown): Obj | null => (Array.isArray(d) && isObj(d[0]) ? (d[0] as Obj) : null);

/** Generic list/create/patch/delete for a table with a uuid id. */
async function crud(
  env: Env, s: Session, req: Request, table: string, id: string | null, label: string,
  mapRow: (b: Obj, partial: boolean) => Obj, order: string,
): Promise<Response> {
  if (req.method === 'GET' && !id) {
    const r = await rest(env, `${table}?select=*&order=${order}&limit=300`, { token: s.token });
    return r.ok ? json({ ok: true, items: r.data }) : dbError(r);
  }
  if (req.method === 'POST' && !id) {
    const body = await readJson<Obj>(req);
    if (!body) return fail(400, 'bad_request', 'Invalid body.');
    const row = mapRow(body, false);
    row.created_by = s.user.email;
    if (row.published === true || row.enabled === true) row.published_at = new Date().toISOString();
    const r = await rest(env, table, { method: 'POST', token: s.token, body: row, headers: { prefer: 'return=representation' } });
    if (!r.ok) return dbError(r);
    const created = one(r.data);
    await audit(env, s, `${label}.create`, table, String(created?.id ?? ''), null, created);
    return json({ ok: true, item: created }, 201);
  }
  if (id && !UUID_RE.test(id)) return fail(400, 'bad_request', 'Bad id.');
  const before = await rest(env, `${table}?id=eq.${id}&select=*&limit=1`, { token: s.token });
  if (!before.ok) return dbError(before);
  const prev = one(before.data);
  if (!prev) return fail(404, 'not_found', 'Not found.');

  if (req.method === 'PATCH') {
    const body = await readJson<Obj>(req);
    if (!body) return fail(400, 'bad_request', 'Invalid body.');
    const row = mapRow(body, true);
    if (!Object.keys(row).length) return fail(400, 'bad_request', 'Nothing to change.');
    // Withdrawing via the kill switch also disables the patch.
    if (table === 'dynamic_updates' && row.kill_switch === true) row.enabled = false;
    if ((row.published === true || row.enabled === true) && !prev.published_at) row.published_at = new Date().toISOString();
    if (table === 'dynamic_updates' && row.enabled === true && prev.kill_switch === true && row.kill_switch === undefined) {
      return fail(409, 'killed', 'This patch was killed. Restore it first (clear the kill switch) or publish a new version.');
    }
    const r = await rest(env, `${table}?id=eq.${id}`, { method: 'PATCH', token: s.token, body: row, headers: { prefer: 'return=representation' } });
    if (!r.ok) return dbError(r);
    const after = one(r.data);
    const action = row.kill_switch === true ? `${label}.kill` : `${label}.update`;
    await audit(env, s, action, table, id, prev, after);
    return json({ ok: true, item: after });
  }
  if (req.method === 'DELETE') {
    if (prev.published_at && (prev.published === true || prev.enabled === true)) {
      return fail(409, 'still_live', 'Unpublish / disable it first, then delete.');
    }
    const r = await rest(env, `${table}?id=eq.${id}`, { method: 'DELETE', token: s.token, headers: { prefer: 'return=minimal' } });
    if (!r.ok) return dbError(r);
    await audit(env, s, `${label}.delete`, table, id, prev, null);
    return json({ ok: true });
  }
  return fail(405, 'method_not_allowed');
}

// ------------------------------------------------------------------- handlers
async function upload(env: Env, s: Session, req: Request, url: URL): Promise<Response> {
  const version = url.searchParams.get('version') || '';
  const channel = url.searchParams.get('channel') || 'stable';
  const name = (url.searchParams.get('name') || 'bundle.zip').replace(/[^A-Za-z0-9._-]/g, '_').slice(0, 100) || 'bundle.zip';
  if (!isVersion(version)) return fail(400, 'bad_request', 'Set the patch version first (e.g. 1.0.3).');
  if (!['stable', 'beta'].includes(channel)) return fail(400, 'bad_request', 'Unknown channel.');
  const declared = Number(req.headers.get('content-length') || 0);
  if (declared > MAX_UPLOAD) return fail(413, 'too_large', 'Bundle is larger than 40 MB.');
  const buf = await req.arrayBuffer();
  if (!buf.byteLength) return fail(400, 'bad_request', 'Empty file.');
  if (buf.byteLength > MAX_UPLOAD) return fail(413, 'too_large', 'Bundle is larger than 40 MB.');
  const sha256 = hex(await crypto.subtle.digest('SHA-256', buf));
  const path = `${channel}/${version}/${name}`;
  const mime = name.endsWith('.zip') ? 'application/zip' : name.endsWith('.js') ? 'application/javascript' : 'application/octet-stream';
  const r = await storage(env, `object/app-updates/${path.split('/').map(encodeURIComponent).join('/')}`, {
    method: 'POST', token: s.token, rawBody: buf, headers: { 'content-type': mime, 'cache-control': 'max-age=3600' },
  });
  if (!r.ok) {
    const msg = isObj(r.data) ? String((r.data as Obj).message || (r.data as Obj).error || '') : '';
    if (r.status === 409 || /exists|duplicate/i.test(msg)) return fail(409, 'exists', 'A file with this version/name already exists. Use a new version (bundles are immutable).');
    if (/bucket not found/i.test(msg)) return fail(502, 'no_bucket', 'Storage bucket "app-updates" is missing. Apply the SQL migrations first.');
    return fail(r.status >= 400 && r.status < 500 ? 403 : 502, 'upload_failed', msg || 'Upload failed.');
  }
  await audit(env, s, 'dynamic.upload', 'storage', path, null, { sha256, sizeBytes: buf.byteLength });
  return json({ ok: true, bundle_path: path, sha256, size_bytes: buf.byteLength });
}

async function overview(env: Env, s: Session): Promise<Response> {
  const since = new Date(Date.now() - 7 * 86400_000).toISOString();
  const [rel, relPub, dyn, dynOn, fbNew, entActive, opens, latest, stats] = await Promise.all([
    count(env, 'releases', '', s.token),
    count(env, 'releases', 'published=eq.true', s.token),
    count(env, 'dynamic_updates', '', s.token),
    count(env, 'dynamic_updates', 'enabled=eq.true&kill_switch=eq.false', s.token),
    count(env, 'feedback', 'status=in.(new,in_progress)', s.token),
    count(env, 'entitlements', 'status=in.(active,trialing,lifetime)', s.token),
    count(env, 'app_open_events', `opened_at=gte.${encodeURIComponent(since)}`, s.token),
    rest<Array<{ version: string }>>(env, 'releases?published=eq.true&platform=eq.win32&channel=eq.stable&select=version&limit=100', { token: s.token }),
    rest(env, 'rpc/admin_overview_stats', { method: 'POST', token: s.token, body: {} }),
  ]);
  const versions = (latest.ok && Array.isArray(latest.data) ? latest.data : []).map((x) => x.version).sort(cmpVersion);
  return json({
    ok: true,
    releases: { total: rel, published: relPub, latestStable: versions.length ? versions[versions.length - 1] : null },
    dynamic: { total: dyn, live: dynOn },
    feedbackNew: fbNew,
    activeEntitlements: entActive,
    appOpens7d: opens,
    stats: stats.ok && isObj(stats.data) ? stats.data : null,
    statsMissing: !stats.ok,
  });
}

const USER_COLS = 'id,email,display_name,created_at,last_sign_in_at,provider,plan,status,period_end,license_id,license_hint,license_status,license_expires_at,license_days_left,bound_device_id,device_name,last_open_at,last_device_id,last_app_version';

async function users(env: Env, s: Session, url: URL): Promise<Response> {
  const q = (url.searchParams.get('q') || '').replace(/[*,()%\\"'_]/g, '').trim().slice(0, 100);
  const rpc = await rest<Obj[]>(env, 'rpc/admin_list_users', { method: 'POST', token: s.token, body: { p_q: q || null, p_limit: 100, p_offset: 0 } });
  if (rpc.ok && Array.isArray(rpc.data)) return json({ ok: true, rich: true, users: rpc.data.map((u) => ({ ...u, entitlement: { plan: u.plan, status: u.status, period_end: u.period_end } })) });
  // Fallback until the SQL migration is applied: profiles + entitlements only.
  const filter = q ? `&email=ilike.*${encodeURIComponent(q)}*` : '';
  const p = await rest<Obj[]>(env, `profiles?select=id,email,display_name,created_at&order=created_at.desc&limit=100${filter}`, { token: s.token });
  if (!p.ok) return dbError(p);
  const list = Array.isArray(p.data) ? p.data : [];
  const ids = list.map((u) => String(u.id)).filter((i) => UUID_RE.test(i));
  let ents: Obj[] = [];
  if (ids.length) {
    const e = await rest<Obj[]>(env, `entitlements?user_id=in.(${ids.join(',')})&select=user_id,plan,status,period_end,updated_at`, { token: s.token });
    if (e.ok && Array.isArray(e.data)) ents = e.data;
  }
  return json({ ok: true, rich: false, users: list.map((u) => ({ ...u, entitlement: ents.find((x) => x.user_id === u.id) ?? null })) });
}

async function userLicenses(env: Env, s: Session, userId: string): Promise<Response> {
  if (!UUID_RE.test(userId)) return fail(400, 'bad_request', 'Bad user id.');
  const r = await rest(env, `license_keys?user_id=eq.${userId}&select=id,key_hint,status,plan,note,email,customer_email,device_name,device_id,bound_device_id,duration_days,expires_at,activated_at,revoked_at,created_at&order=created_at.desc&limit=50`, { token: s.token });
  return r.ok ? json({ ok: true, items: r.data }, 200, { 'cache-control': 'no-store' }) : dbError(r);
}

async function setEntitlement(env: Env, s: Session, req: Request, userId: string): Promise<Response> {
  if (!UUID_RE.test(userId)) return fail(400, 'bad_request', 'Bad user id.');
  const b = await readJson<Obj>(req);
  if (!b) return fail(400, 'bad_request', 'Invalid body.');
  const plan = typeof b.plan === 'string' && /^[a-z0-9_-]{1,32}$/.test(b.plan) ? b.plan : null;
  const status = ['active', 'trialing', 'lifetime', 'canceled', 'expired', 'revoked', 'none'].includes(String(b.status)) ? String(b.status) : null;
  if (!plan || !status) return fail(400, 'bad_request', 'Plan and status are required.');
  let periodEnd: string | null = null;
  if (b.period_end) {
    const t = Date.parse(String(b.period_end));
    if (Number.isNaN(t)) return fail(400, 'bad_request', 'Invalid period end date.');
    periodEnd = new Date(t).toISOString();
  }
  const prev = await rest<Obj[]>(env, `entitlements?user_id=eq.${userId}&select=*&limit=1`, { token: s.token });
  if (!prev.ok) return dbError(prev);
  const before = one(prev.data);
  const row = { plan, status, period_end: periodEnd, updated_at: new Date().toISOString() };
  const r = before
    ? await rest(env, `entitlements?user_id=eq.${userId}`, { method: 'PATCH', token: s.token, body: row, headers: { prefer: 'return=representation' } })
    : await rest(env, 'entitlements', { method: 'POST', token: s.token, body: { user_id: userId, ...row }, headers: { prefer: 'return=representation' } });
  if (!r.ok) return dbError(r);
  await audit(env, s, 'entitlement.set', 'entitlements', userId, before, one(r.data));
  return json({ ok: true, entitlement: one(r.data) });
}

async function settings(env: Env, s: Session, req: Request): Promise<Response> {
  if (req.method === 'GET') {
    const r = await rest(env, 'update_settings?select=*&id=eq.1&limit=1', { token: s.token });
    return r.ok ? json({ ok: true, settings: one(r.data) }) : dbError(r);
  }
  if (req.method !== 'PATCH') return fail(405, 'method_not_allowed');
  const b = await readJson<Obj>(req);
  if (!b) return fail(400, 'bad_request', 'Invalid body.');
  const row: Obj = { updated_at: new Date().toISOString(), updated_by: s.user.email };
  if (b.exe_updates_enabled !== undefined) row.exe_updates_enabled = b.exe_updates_enabled === true;
  if (b.dynamic_updates_enabled !== undefined) row.dynamic_updates_enabled = b.dynamic_updates_enabled === true;
  if (b.message !== undefined) row.message = b.message ? strField(b.message, 500) : null;
  const before = await rest(env, 'update_settings?select=*&id=eq.1&limit=1', { token: s.token });
  const r = await rest(env, 'update_settings?id=eq.1', { method: 'PATCH', token: s.token, body: row, headers: { prefer: 'return=representation' } });
  if (!r.ok) return dbError(r);
  await audit(env, s, 'settings.update', 'update_settings', '1', one(before.data), one(r.data));
  return json({ ok: true, settings: one(r.data) });
}

/** Plan, payment methods and support email, stored in payment_config.payload (id 'default'). Other payload keys are preserved. */
async function planConfig(env: Env, s: Session, req: Request): Promise<Response> {
  const read = await rest<Array<{ payload: Obj }>>(env, 'payment_config?select=payload&id=eq.default&limit=1', { token: s.token });
  if (!read.ok) return dbError(read);
  const row = Array.isArray(read.data) ? read.data[0] ?? null : null;
  const payload: Obj = isObj(row?.payload) ? (row!.payload as Obj) : {};
  if (req.method === 'GET') return json({ ok: true, config: normalizeStored(payload), methodsKnown: true });
  if (req.method !== 'PUT') return fail(405, 'method_not_allowed');
  const b = await readJson<Obj>(req, 64 * 1024);
  if (!b) return fail(400, 'bad_request', 'Invalid body.');
  const next = normalizeStored(b);
  const price = (next.plan as Obj).price;
  if (price !== '' && !(typeof price === 'number') && !/^\d+(\.\d{1,2})?$/.test(String(price))) throw new ValidationError('Price must be a number like 49 or 49.99.');
  if (typeof b.supportEmail === 'string' && b.supportEmail.trim() && !next.supportEmail) throw new ValidationError('Support email is not valid.');
  const merged: Obj = { ...payload, plan: next.plan, payments: next.payments, supportEmail: next.supportEmail };
  const r = row
    ? await rest(env, 'payment_config?id=eq.default', { method: 'PATCH', token: s.token, body: { payload: merged }, headers: { prefer: 'return=representation' } })
    : await rest(env, 'payment_config', { method: 'POST', token: s.token, body: { id: 'default', payload: merged }, headers: { prefer: 'return=representation' } });
  if (!r.ok) return dbError(r);
  await audit(env, s, 'plan_config.update', 'payment_config', 'default',
    { plan: payload.plan ?? null, payments: payload.payments ?? null, supportEmail: payload.supportEmail ?? null },
    { plan: merged.plan, payments: merged.payments, supportEmail: merged.supportEmail });
  return json({ ok: true, config: normalizeStored(merged) });
}

/** Drop anything hash-like before data leaves the Worker. */
function noHashes(v: unknown): unknown {
  if (Array.isArray(v)) return v.map(noHashes);
  if (isObj(v)) {
    const o: Obj = {};
    for (const [k, x] of Object.entries(v)) if (!/hash|secret|salt/i.test(k)) o[k] = noHashes(x);
    return o;
  }
  return v;
}
const LICENSE_ID_RE = /^([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|\d{1,18})$/i;

/** License keys (one device per key). All logic lives in Postgres RPCs; plaintext keys are shown once and never audited. */
async function licensesAdmin(env: Env, s: Session, req: Request, id: string | null, sub: string | null): Promise<Response> {
  const noStore = { 'cache-control': 'no-store' };
  if (!id) {
    if (req.method === 'GET') {
      const r = await rest(env, 'rpc/admin_list_licenses', { method: 'POST', token: s.token, body: {} });
      return r.ok ? json({ ok: true, items: noHashes(Array.isArray(r.data) ? r.data : []) }, 200, noStore) : dbError(r);
    }
    if (req.method !== 'POST') return fail(405, 'method_not_allowed');
    const b = await readJson<Obj>(req, 8 * 1024);
    if (!b) return fail(400, 'bad_request', 'Invalid body.');
    const n = Number(b.count);
    if (!Number.isInteger(n) || n < 1 || n > 100) throw new ValidationError('Count must be a whole number from 1 to 100.');
    const plan = need(strField(b.plan, 40), 'Plan is required.');
    if (!['monthly', 'yearly', 'lifetime'].includes(plan)) throw new ValidationError('Plan must be monthly, yearly or lifetime.');
    const note = strField(b.note, 300) || null;
    const email = strField(b.email, 320) || null;
    if (email && !/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email)) throw new ValidationError('Customer email is not valid.');
    const deviceId = strField(b.deviceId, 128) || null;
    if (deviceId && !/^[A-Za-z0-9][A-Za-z0-9._:-]{5,127}$/.test(deviceId)) throw new ValidationError('Device ID format is not valid (6-128 letters, numbers, . _ : -).');
    if (deviceId && n !== 1) throw new ValidationError('A device-bound key must be created one at a time.');
    let durationDays: number | null = null;
    if (b.durationDays !== null && b.durationDays !== undefined && b.durationDays !== '') {
      durationDays = Number(b.durationDays);
      if (!Number.isInteger(durationDays) || durationDays < 1 || durationDays > 3650) throw new ValidationError('Duration must be 1-3650 days, or Lifetime.');
    }
    const r = await rest(env, 'rpc/admin_create_license_keys', {
      method: 'POST', token: s.token,
      body: { p_count: n, p_plan: plan, p_note: note, p_device_id: deviceId, p_email: email, p_duration_days: durationDays },
    });
    if (!r.ok) return dbError(r);
    await audit(env, s, 'license.create', 'license_keys', null, null, { count: n, plan, note, deviceId, email, durationDays });
    return json({ ok: true, keys: noHashes(r.data), shownOnce: true }, 200, noStore);
  }
  if (!LICENSE_ID_RE.test(id)) return fail(400, 'bad_request', 'Invalid license id.');
  if (req.method !== 'POST') return fail(405, 'method_not_allowed');
  if (sub === 'extend') {
    const b = await readJson<Obj>(req, 1024);
    const days = Number(b?.days);
    if (!Number.isInteger(days) || days < 1 || days > 3650) throw new ValidationError('Days must be a whole number from 1 to 3650.');
    const r = await rest(env, 'rpc/admin_extend_license', { method: 'POST', token: s.token, body: { p_id: id, p_days: days } });
    if (!r.ok) return dbError(r);
    const o = one(Array.isArray(r.data) ? r.data : [r.data]) ?? (isObj(r.data) ? r.data : {});
    if (o.ok === false) {
      const msg: Record<string, string> = { lifetime: 'This is a lifetime key; there is nothing to extend.', revoked: 'Revoked keys cannot be extended.', not_found: 'License not found.', user_has_other_license: 'The user already has another active license.' };
      return fail(409, String(o.code || 'extend_failed'), msg[String(o.code)] || 'Could not extend this license.');
    }
    return json({ ok: true, result: noHashes(o) }, 200, noStore);
  }
  const rpc = sub === 'revoke' ? 'admin_revoke_license' : sub === 'reset-device' ? 'admin_reset_license_device' : null;
  if (!rpc) return fail(404, 'not_found', 'Unknown license action.');
  const r = await rest(env, `rpc/${rpc}`, { method: 'POST', token: s.token, body: { p_id: /^\d+$/.test(id) ? Number(id) : id } });
  if (!r.ok) return dbError(r);
  await audit(env, s, sub === 'revoke' ? 'license.revoke' : 'license.reset_device', 'license_keys', id, null, null);
  return json({ ok: true, result: noHashes(r.data) }, 200, noStore);
}

async function feedbackAdmin(env: Env, s: Session, req: Request, id: string | null): Promise<Response> {
  if (req.method === 'GET') {
    const r = await rest(env, 'feedback?select=*&order=created_at.desc&limit=100', { token: s.token });
    return r.ok ? json({ ok: true, items: r.data }) : dbError(r);
  }
  if (req.method === 'PATCH' && id && UUID_RE.test(id)) {
    const b = await readJson<Obj>(req);
    if (!b) return fail(400, 'bad_request', 'Invalid body.');
    const row: Obj = {};
    if (b.status !== undefined) {
      if (!['new', 'in_progress', 'resolved', 'spam'].includes(String(b.status))) return fail(400, 'bad_request', 'Unknown status.');
      row.status = b.status;
    }
    if (b.admin_notes !== undefined) row.admin_notes = b.admin_notes ? strField(b.admin_notes, 5000) : null;
    if (!Object.keys(row).length) return fail(400, 'bad_request', 'Nothing to change.');
    const r = await rest(env, `feedback?id=eq.${id}`, { method: 'PATCH', token: s.token, body: row, headers: { prefer: 'return=representation' } });
    if (!r.ok) return dbError(r);
    await audit(env, s, 'feedback.update', 'feedback', id, null, row);
    return json({ ok: true, item: one(r.data) });
  }
  return fail(405, 'method_not_allowed');
}

// ------------------------------------------------------------ plans & pricing
const PLAN_DEFAULTS: Array<{ code: string; name: string; months: number; durationDays: number | null; priceUsd: number; pricePkr: number }> = [
  { code: 'monthly', name: 'Fonix Monthly', months: 1, durationDays: 30, priceUsd: 0, pricePkr: 0 },
  { code: 'yearly', name: 'Fonix Yearly', months: 12, durationDays: 365, priceUsd: 0, pricePkr: 0 },
  { code: 'lifetime', name: 'Fonix Lifetime', months: 0, durationDays: null, priceUsd: 0, pricePkr: 0 },
];
const num = (v: unknown): number => (typeof v === 'number' && Number.isFinite(v) && v >= 0 ? v : (typeof v === 'string' && /^\d+(\.\d{1,2})?$/.test(v.trim()) ? Number(v) : 0));

/** Exactly three plans (monthly, yearly, lifetime) in the live payload.plans[] shape; anything else (e.g. cloud) is dropped. */
function normalizePlans(input: unknown): Obj[] {
  const list = Array.isArray(input) ? input.filter(isObj) : [];
  return PLAN_DEFAULTS.map((d) => {
    const r = (list.find((x) => x.code === d.code) ?? {}) as Obj;
    const dd = d.code === 'lifetime' ? null : (() => { const n = Number(r.durationDays); return Number.isInteger(n) && n >= 1 && n <= 3650 ? n : d.durationDays; })();
    return {
      code: d.code,
      name: strField(r.name, 80) || d.name,
      badge: strField(r.badge, 40) || '',
      description: strField(r.description, 300) || '',
      features: (Array.isArray(r.features) ? r.features : []).map((f) => strField(f, 140)).filter(Boolean).slice(0, 12),
      enabled: r.enabled === undefined ? true : r.enabled === true,
      months: d.months,
      durationDays: dd,
      priceUsd: num(r.priceUsd),
      pricePkr: num(r.pricePkr),
    };
  });
}

async function plansAdmin(env: Env, s: Session, req: Request): Promise<Response> {
  const read = await rest<Array<{ payload: Obj }>>(env, 'payment_config?select=payload&id=eq.default&limit=1', { token: s.token });
  if (!read.ok) return dbError(read);
  const row = Array.isArray(read.data) ? read.data[0] ?? null : null;
  const payload: Obj = isObj(row?.payload) ? (row!.payload as Obj) : {};
  const support = isObj(payload.support) ? (payload.support as Obj) : {};
  const view = (p: Obj) => ({ plans: normalizePlans(p.plans), supportEmail: strField((isObj(p.support) ? (p.support as Obj).email : '') || p.supportEmail, 320) || '', whatsapp: strField(isObj(p.support) ? (p.support as Obj).whatsapp : '', 40) || '' });
  if (req.method === 'GET') return json({ ok: true, ...view(payload), hadCloud: Array.isArray(payload.plans) && payload.plans.some((x) => isObj(x) && !['monthly', 'yearly', 'lifetime'].includes(String(x.code)) || (isObj(x) && /cloud/i.test(String(x.name || '')))) });
  if (req.method !== 'PUT') return fail(405, 'method_not_allowed');
  const b = await readJson<Obj>(req, 64 * 1024);
  if (!b) return fail(400, 'bad_request', 'Invalid body.');
  const plans = normalizePlans(b.plans);
  for (const p of plans) {
    const raw = (Array.isArray(b.plans) ? (b.plans as Obj[]).find((x) => isObj(x) && x.code === p.code) : null) as Obj | null;
    if (raw && raw.durationDays !== undefined && raw.durationDays !== null && raw.durationDays !== '' && p.code !== 'lifetime') {
      const n = Number(raw.durationDays);
      if (!Number.isInteger(n) || n < 1 || n > 3650) throw new ValidationError(`${p.name}: duration must be 1-3650 days.`);
    }
    if (raw && ((raw.priceUsd !== undefined && raw.priceUsd !== '' && num(raw.priceUsd) !== Number(raw.priceUsd)) || (raw.pricePkr !== undefined && raw.pricePkr !== '' && num(raw.pricePkr) !== Number(raw.pricePkr)))) {
      throw new ValidationError(`${p.name}: prices must be numbers like 9 or 9.99.`);
    }
  }
  if (!plans.some((p) => p.enabled === true)) throw new ValidationError('Keep at least one plan enabled.');
  const mail = typeof b.supportEmail === 'string' ? b.supportEmail.trim() : '';
  if (mail && !/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(mail)) throw new ValidationError('Support email is not valid.');
  const wa = strField(b.whatsapp, 40) || '';
  if (wa && !/^[+\d][\d\s-]{5,30}$/.test(wa)) throw new ValidationError('WhatsApp number is not valid.');
  const merged: Obj = { ...payload, plans, support: { ...support, email: mail, whatsapp: wa } };
  if (mail || payload.supportEmail !== undefined) merged.supportEmail = mail;
  const r = row
    ? await rest(env, 'payment_config?id=eq.default', { method: 'PATCH', token: s.token, body: { payload: merged }, headers: { prefer: 'return=representation' } })
    : await rest(env, 'payment_config', { method: 'POST', token: s.token, body: { id: 'default', payload: merged }, headers: { prefer: 'return=representation' } });
  if (!r.ok) return dbError(r);
  await audit(env, s, 'plans.update', 'payment_config', 'default', { plans: payload.plans ?? null, support: payload.support ?? null }, { plans, support: merged.support });
  return json({ ok: true, ...view(merged), hadCloud: false });
}

// ------------------------------------------------------- telemetry, admins
async function telemetryAdmin(env: Env, s: Session): Promise<Response> {
  const d7 = encodeURIComponent(new Date(Date.now() - 7 * 86400_000).toISOString());
  const d1 = encodeURIComponent(new Date(Date.now() - 86400_000).toISOString());
  const [opens7, opens1, runs7, runsErr7, steps7, recentOpens, recentRuns, steps] = await Promise.all([
    count(env, 'app_open_events', `opened_at=gte.${d7}`, s.token),
    count(env, 'app_open_events', `opened_at=gte.${d1}`, s.token),
    count(env, 'run_events', `at=gte.${d7}`, s.token),
    count(env, 'run_events', `at=gte.${d7}&status=neq.ok`, s.token),
    count(env, 'onboarding_step_events', `at=gte.${d7}`, s.token),
    rest<Obj[]>(env, 'app_open_events?select=email,device_id,app_version,platform,os_version,opened_at,session_seconds&order=opened_at.desc&limit=20', { token: s.token }),
    rest<Obj[]>(env, 'run_events?select=email,app_version,at,mode,route,status,error_kind,steps,tool_calls,tool_errors,duration_ms&order=at.desc&limit=20', { token: s.token }),
    rest<Obj[]>(env, 'onboarding_step_events?select=step,at&at=gte.' + d7 + '&limit=1000', { token: s.token }),
  ]);
  const byStep: Record<string, number> = {};
  if (steps.ok && Array.isArray(steps.data)) for (const x of steps.data) byStep[String(x.step)] = (byStep[String(x.step)] || 0) + 1;
  return json({
    ok: true,
    opens7d: opens7, opens24h: opens1, runs7d: runs7, runErrors7d: runsErr7, onboardingSteps7d: steps7,
    missing: { opens: !recentOpens.ok, runs: !recentRuns.ok, onboarding: !steps.ok },
    recentOpens: recentOpens.ok ? recentOpens.data : [], recentRuns: recentRuns.ok ? recentRuns.data : [],
    onboardingByStep: byStep,
  });
}

async function adminsList(env: Env, s: Session): Promise<Response> {
  const r = await rest(env, 'admins?select=email,role,active,created_at&order=created_at.asc&limit=50', { token: s.token });
  return r.ok ? json({ ok: true, items: r.data, allowList: (env.ADMIN_EMAILS || '').split(',').map((x) => x.trim()).filter(Boolean).length }) : dbError(r);
}

// ---------------------------------------------------------------------- router
export async function handleAdmin(req: Request, env: Env, url: URL): Promise<Response | null> {
  if (!url.pathname.startsWith('/api/admin/')) return null;
  const s = await getSession(req, env, url);
  const attach = (res: Response) => {
    if (s) for (const c of s.setCookies) res.headers.append('set-cookie', c);
    return res;
  };
  if (!s) return fail(401, 'not_signed_in', 'Sign in required.');
  if (!isAdmin(env, s.user)) return attach(fail(403, 'forbidden', 'This account is not an administrator.'));
  if (req.method !== 'GET' && !isSameSiteRequest(req, url)) return attach(fail(403, 'bad_origin', 'Cross-site request blocked.'));

  const parts = url.pathname.slice('/api/admin/'.length).split('/').filter(Boolean);
  const [res, id, sub] = parts;
  try {
    let out: Response;
    if (res === 'me') out = json({ ok: true, user: publicUser(env, s.user) });
    else if (res === 'overview' && req.method === 'GET') out = await overview(env, s);
    else if (res === 'releases') out = await crud(env, s, req, 'releases', id ?? null, 'release', releaseRow, 'created_at.desc');
    else if (res === 'dynamic' && id === 'upload' && req.method === 'POST') out = await upload(env, s, req, url);
    else if (res === 'dynamic') out = await crud(env, s, req, 'dynamic_updates', id ?? null, 'dynamic', dynamicRow, 'created_at.desc');
    else if (res === 'settings') out = await settings(env, s, req);
    else if (res === 'users' && id && sub === 'licenses' && req.method === 'GET') out = await userLicenses(env, s, id);
    else if (res === 'users' && req.method === 'GET') out = await users(env, s, url);
    else if (res === 'plans') out = await plansAdmin(env, s, req);
    else if (res === 'telemetry' && req.method === 'GET') out = await telemetryAdmin(env, s);
    else if (res === 'admins' && req.method === 'GET') out = await adminsList(env, s);
    else if (res === 'entitlements' && id && req.method === 'PUT') out = await setEntitlement(env, s, req, id);
    else if (res === 'plan-config') out = await planConfig(env, s, req);
    else if (res === 'licenses') out = await licensesAdmin(env, s, req, id ?? null, sub ?? null);
    else if (res === 'feedback') out = await feedbackAdmin(env, s, req, id ?? null);
    else if (res === 'audit' && req.method === 'GET') {
      const r = await rest(env, 'admin_audit_log?select=*&order=created_at.desc&limit=200', { token: s.token });
      out = r.ok ? json({ ok: true, items: r.data }) : dbError(r);
    } else out = fail(404, 'not_found', sub ? 'Unknown admin route.' : 'Unknown admin route.');
    return attach(out);
  } catch (e) {
    if (e instanceof ValidationError) return attach(fail(400, 'validation', e.message));
    console.error('admin route failed', e);
    return attach(fail(500, 'server_error', 'Unexpected server error.'));
  }
}
