// Public update feeds the desktop app polls. Contract: docs/UPDATE_CONTRACT.md
//
//   GET /api/update/exe?current=1.0.3[&platform=win32][&channel=stable][&install=<id>]
//   GET /api/update/dynamic?app=1.0.3[&channel=stable][&install=<id>][&patch=<applied patch>]
//   GET /api/update/pubkey
//   GET /api/releases                      (public list, used by /releases)
//   GET /staged/latest.json                (404 on purpose: no staged feed; see docs)
//   GET /dl/dynamic/<bundle path>          (patch bundle download, proxied from Storage)
//
// Data lives in Supabase (tables `releases`, `dynamic_updates`, `update_settings`)
// and is read with the publishable key through public RLS policies.

import { fail, json, PUBLIC_CORS, type Env } from '../lib/http';
import { cmpVersion, inRange, inRollout, isNewer, isVersion } from '../lib/semver';
import { publicKeyB64, signPayload } from '../lib/sign';
import { rest } from '../lib/supabase';

const PLATFORMS = ['win32', 'darwin', 'linux'];
const CHANNELS = ['stable', 'beta'];
const INSTALL_RE = /^[A-Za-z0-9_-]{8,64}$/;
const SIGNATURE_VALIDITY_MS = 60 * 60 * 1000; // a signed answer is good for 1 hour (limits replay)

interface ReleaseRow {
  id: string; version: string; platform: string; channel: string; notes: string;
  download_url: string; release_page_url: string | null; file_name: string | null;
  size_bytes: number | null; sha256: string | null; mandatory: boolean;
  min_supported_version: string | null; rollout_percent: number; published_at: string | null;
}

interface DynamicRow {
  id: string; version: string; channel: string; patch_kind: string;
  target_min_app: string; target_max_app: string | null;
  bundle_path: string | null; bundle_url: string | null; sha256: string; size_bytes: number | null;
  notes: string; rollout_percent: number; enabled: boolean; kill_switch: boolean; published_at: string | null;
}

interface Settings { exe_updates_enabled: boolean; dynamic_updates_enabled: boolean; message: string | null }

const feedHeaders = { ...PUBLIC_CORS, 'cache-control': 'public, max-age=30, s-maxage=30' };

async function loadSettings(env: Env): Promise<Settings> {
  const r = await rest<Settings[]>(env, 'update_settings?select=exe_updates_enabled,dynamic_updates_enabled,message&id=eq.1&limit=1');
  const row = r.ok && Array.isArray(r.data) ? r.data[0] : null;
  return row ?? { exe_updates_enabled: true, dynamic_updates_enabled: true, message: null };
}

function validParams(url: URL, versionKey: 'current' | 'app') {
  const version = url.searchParams.get(versionKey) || '';
  const platform = url.searchParams.get('platform') || 'win32';
  const channel = url.searchParams.get('channel') || 'stable';
  const installRaw = url.searchParams.get('install') || url.searchParams.get('device') || '';
  const install = INSTALL_RE.test(installRaw) ? installRaw : null;
  if (!isVersion(version)) return { error: `?${versionKey}=<x.y.z> is required` as string };
  if (!PLATFORMS.includes(platform)) return { error: 'unknown platform' };
  if (!CHANNELS.includes(channel)) return { error: 'unknown channel' };
  return { version, platform, channel, install };
}

async function signedBlock(env: Env, payload: Record<string, unknown>) {
  const now = Date.now();
  const full = {
    v: 1,
    ...payload,
    issuedAt: new Date(now).toISOString(),
    validUntil: new Date(now + SIGNATURE_VALIDITY_MS).toISOString(),
  };
  return { full, signed: await signPayload(env, full) };
}

// ------------------------------------------------------------------ EXE
async function exeFeed(env: Env, url: URL): Promise<Response> {
  const p = validParams(url, 'current');
  if ('error' in p) return fail(400, 'bad_request', p.error, feedHeaders);
  const settings = await loadSettings(env);

  const base = {
    ok: true,
    current: p.version,
    platform: p.platform,
    channel: p.channel,
    serverTime: new Date().toISOString(),
  };

  if (!settings.exe_updates_enabled) {
    return json({ ...base, updateAvailable: false, disabled: true, message: settings.message, signed: null }, 200, feedHeaders);
  }

  const channels = p.channel === 'beta' ? '(stable,beta)' : '(stable)';
  const r = await rest<ReleaseRow[]>(
    env,
    `releases?published=eq.true&platform=eq.${p.platform}&channel=in.${channels}&select=*&limit=200`,
  );

  let rows = r.ok && Array.isArray(r.data) ? r.data : [];
  rows = rows.sort((a, b) => cmpVersion(b.version, a.version));

  let latest: ReleaseRow | null = null;
  for (const row of rows) {
    if (row.mandatory || (await inRollout(row.rollout_percent, p.install, `exe:${row.version}`))) { latest = row; break; }
  }

  // Legacy fallback (no releases table / no rows): what the app has always read.
  if (!latest) {
    const legacy = await rest<Array<{ payload: Record<string, unknown> }>>(env, 'payment_config?select=payload&id=eq.default&limit=1');
    const pl = legacy.ok && Array.isArray(legacy.data) ? legacy.data[0]?.payload : null;
    const v = String(pl?.latest_version || pl?.app_version || '').trim();
    if (pl && isVersion(v)) {
      const releaseUrl = String(pl.release_url || '');
      return json({
        ...base, updateAvailable: isNewer(v, p.version), legacy: true, mandatory: false,
        latest_version: v, app_version: v, release_url: releaseUrl,
        release: { version: v, releasePageUrl: releaseUrl || null, downloadUrl: null, sha256: null },
        signed: null,
      }, 200, feedHeaders);
    }
    return json({ ...base, updateAvailable: false, signed: null }, 200, feedHeaders);
  }

  const newer = isNewer(latest.version, p.version);
  const pendingMandatory = rows.some((x) => x.mandatory && isNewer(x.version, p.version));
  const minSupported = latest.min_supported_version;
  const belowMin = Boolean(minSupported && isNewer(minSupported, p.version));
  const mandatory = newer && (pendingMandatory || belowMin);

  const release = {
    version: latest.version,
    channel: latest.channel,
    platform: latest.platform,
    notes: latest.notes,
    downloadUrl: latest.download_url,
    releasePageUrl: latest.release_page_url,
    fileName: latest.file_name,
    sizeBytes: latest.size_bytes,
    sha256: latest.sha256,
    publishedAt: latest.published_at,
  };
  const decision = {
    kind: 'exe', platform: p.platform, channel: p.channel, current: p.version,
    updateAvailable: newer, mandatory, minSupportedVersion: minSupported, belowMinSupported: belowMin,
    release: newer ? release : null,
  };
  const { signed } = await signedBlock(env, decision);

  return json({
    ...base,
    updateAvailable: newer,
    mandatory,
    minSupportedVersion: minSupported,
    belowMinSupported: belowMin,
    release,
    // Same keys the app already reads from Supabase payment_config (backwards compatible).
    latest_version: latest.version,
    app_version: latest.version,
    release_url: latest.release_page_url || latest.download_url,
    signed,
  }, 200, feedHeaders);
}

// -------------------------------------------------------------- dynamic
function bundleUrl(row: DynamicRow, url: URL): string {
  return row.bundle_url || `${url.origin}/dl/dynamic/${row.bundle_path}`;
}

async function dynamicFeed(env: Env, url: URL): Promise<Response> {
  const p = validParams(url, 'app');
  if ('error' in p) return fail(400, 'bad_request', p.error, feedHeaders);
  const applied = url.searchParams.get('patch');
  const settings = await loadSettings(env);

  const base = { ok: true, app: p.version, channel: p.channel, serverTime: new Date().toISOString() };

  if (!settings.dynamic_updates_enabled) {
    const { signed } = await signedBlock(env, {
      kind: 'dynamic', channel: p.channel, app: p.version, killAll: true, revoked: [], patch: null,
    });
    return json({ ...base, update: false, killAll: true, revoked: [], patch: null, message: settings.message, signed }, 200, feedHeaders);
  }

  const channels = p.channel === 'beta' ? '(stable,beta)' : '(stable)';
  const r = await rest<DynamicRow[]>(
    env, `dynamic_updates?published_at=not.is.null&channel=in.${channels}&select=*&limit=200`,
  );
  const rows = (r.ok && Array.isArray(r.data) ? r.data : []).filter((x) => inRange(p.version, x.target_min_app, x.target_max_app));

  const revoked = rows.filter((x) => x.kill_switch).map((x) => x.version).sort(cmpVersion);
  const candidates = rows
    .filter((x) => x.enabled && !x.kill_switch)
    .sort((a, b) => cmpVersion(b.version, a.version));

  let pick: DynamicRow | null = null;
  for (const row of candidates) {
    if (await inRollout(row.rollout_percent, p.install, `dyn:${row.version}`)) { pick = row; break; }
  }
  if (pick && applied && isVersion(applied) && cmpVersion(pick.version, applied) <= 0) pick = null;

  const patch = pick ? {
    version: pick.version,
    kind: pick.patch_kind,
    url: bundleUrl(pick, url),
    sha256: pick.sha256,
    sizeBytes: pick.size_bytes,
    notes: pick.notes,
    targetMinApp: pick.target_min_app,
    targetMaxApp: pick.target_max_app,
    rolloutPercent: pick.rollout_percent,
    publishedAt: pick.published_at,
  } : null;

  const { signed } = await signedBlock(env, {
    kind: 'dynamic', channel: p.channel, app: p.version, killAll: false, revoked, patch,
  });
  return json({ ...base, update: Boolean(patch), killAll: false, revoked, patch, signed }, 200, feedHeaders);
}

// -------------------------------------------------------------- others
async function pubkey(env: Env): Promise<Response> {
  const key = await publicKeyB64(env);
  if (!key) {
    return json({ ok: false, error: 'signing_not_configured', message: 'No signing key is configured on the server yet.' }, 404, feedHeaders);
  }
  return json({ ok: true, alg: 'Ed25519', keyId: env.UPDATE_KEY_ID || 'k1', publicKey: key, encoding: 'base64 raw 32 bytes' }, 200, feedHeaders);
}

async function releaseList(env: Env): Promise<Response> {
  const r = await rest<ReleaseRow[]>(
    env, 'releases?published=eq.true&select=version,platform,channel,notes,download_url,release_page_url,file_name,size_bytes,sha256,mandatory,published_at&limit=200',
  );
  const rows = (r.ok && Array.isArray(r.data) ? r.data : []).sort((a, b) => cmpVersion(b.version, a.version));
  return json({ ok: true, releases: rows }, 200, { ...PUBLIC_CORS, 'cache-control': 'public, max-age=60, s-maxage=60' });
}

const BUNDLE_PATH_RE = /^[A-Za-z0-9][A-Za-z0-9._\-/]{0,299}$/;

async function downloadDynamic(env: Env, url: URL): Promise<Response> {
  let path = '';
  try { path = decodeURIComponent(url.pathname.slice('/dl/dynamic/'.length)); } catch { /* invalid */ }
  if (!BUNDLE_PATH_RE.test(path) || path.includes('..') || path.includes('//')) return fail(404, 'not_found');
  const upstream = await fetch(`${env.SUPABASE_URL}/storage/v1/object/public/app-updates/${path.split('/').map(encodeURIComponent).join('/')}`);
  if (!upstream.ok || !upstream.body) return fail(404, 'not_found');
  const headers = new Headers({
    'content-type': 'application/octet-stream',
    'content-disposition': `attachment; filename="${path.split('/').pop()}"`,
    'cache-control': 'public, max-age=3600',
    'x-content-type-options': 'nosniff',
    ...PUBLIC_CORS,
  });
  const len = upstream.headers.get('content-length');
  if (len) headers.set('content-length', len);
  return new Response(upstream.body, { status: 200, headers });
}

const EXE_NAME_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,255}$/;

// Full installer EXE, served straight from the R2 bucket (no Supabase/GitHub egress limits).
// Point a release's "Download URL" at `${origin}/dl/exe/<object-name>` once the file is
// uploaded to R2 (see wrangler.jsonc for the upload command).
async function downloadExe(env: Env, url: URL): Promise<Response> {
  if (!env.RELEASES) return fail(404, 'not_found', 'R2 bucket not bound.');
  let name = '';
  try { name = decodeURIComponent(url.pathname.slice('/dl/exe/'.length)); } catch { /* invalid */ }
  if (!EXE_NAME_RE.test(name)) return fail(404, 'not_found');
  const obj = await env.RELEASES.get(name);
  if (!obj) return fail(404, 'not_found');
  const headers = new Headers({
    'content-type': 'application/octet-stream',
    'content-disposition': `attachment; filename="${name}"`,
    'cache-control': 'public, max-age=3600',
    'x-content-type-options': 'nosniff',
    'accept-ranges': 'bytes',
    ...PUBLIC_CORS,
  });
  if (obj.httpEtag) headers.set('etag', obj.httpEtag);
  headers.set('content-length', String(obj.size));
  return new Response(obj.body, { status: 200, headers });
}

export async function handleUpdate(req: Request, env: Env, url: URL): Promise<Response | null> {
  const p = url.pathname;
  if (req.method !== 'GET' && req.method !== 'HEAD') return null;
  if (p === '/api/update/exe') return exeFeed(env, url);
  if (p === '/api/update/dynamic') return dynamicFeed(env, url);
  if (p === '/api/update/pubkey') return pubkey(env);
  if (p === '/api/releases') return releaseList(env);
  if (p.startsWith('/dl/dynamic/')) return downloadDynamic(env, url);
  if (p.startsWith('/dl/exe/')) return downloadExe(env, url);
  if (p === '/staged/latest.json') {
    // The app's staged updater treats 404 as "no staged channel" and falls back to the
    // Supabase / release-page check (which the `releases` trigger keeps current).
    return json({ ok: false, error: 'no_staged_channel' }, 404, { 'cache-control': 'no-store' });
  }
  return null;
}
