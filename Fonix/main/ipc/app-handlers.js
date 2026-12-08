'use strict';

// ─────────────────────────────────────────────────────────────────────────────
// App data + account handlers
//
// The original desktop app talked to the vendor's hosted service for auth,
// plans and a few endpoints, and the compiled main.jsc owned a large block of small handlers
// (notes, chats, tasks, tokens, settings, window controls, ...). This module
// re-implements that block locally:
//
//   - account/login now uses the user's Supabase project (email + password),
//   - data lives in userData JSON files (fast, offline) and is mirrored to
//     Supabase when a session exists,
//   - everything else is a small, safe local implementation.
//
// It is registered once from main.js after the domain handlers, and only
// registers channels that are not already owned by another module.
// ─────────────────────────────────────────────────────────────────────────────

const { app, BrowserWindow, dialog, ipcMain, shell } = require('electron');
const fs = require('fs');
const path = require('path');
const os = require('os');

const { createPaths } = require('../shared/paths');
const keyStore = require('../../services/key-store');
const { supabaseUrl, supabaseAnonKey } = require('../../services/cloud-config');
const { createChatStore } = require('../../services/chat-store');
const { profileFromAuth } = require('../../services/account-profile');
const { getApiBase, workerRequest } = require('../../services/local-api');
const { getMachineId } = require('../../services/machine-id');
const { createServerClock } = require('../../services/server-clock');
const { createCharacterReporter } = require('../../services/character-report');
const telemetry = require('../../services/telemetry');

// Device binding + server time. The id is the same one telemetry uses.
const serverClock = createServerClock();
let machineIdPromise = null;
function machineId() {
  if (!machineIdPromise) {
    machineIdPromise = getMachineId({ userDataDir: app.getPath('userData'), si: require('systeminformation') })
      .catch(() => { machineIdPromise = null; return ''; });
  }
  return machineIdPromise;
}

const SUPABASE_URL = supabaseUrl();
const SUPABASE_KEY = supabaseAnonKey();

let mainWindowGetter = () => null;
let session = null;
let sessionLoaded = false;

const nowIso = () => new Date().toISOString();
const asString = (value, fallback = '') => (typeof value === 'string' ? value : fallback);
const asBool = (value, fallback = false) => (typeof value === 'boolean' ? value : fallback);
const asObject = (value, fallback = {}) => (value && typeof value === 'object' && !Array.isArray(value) ? value : fallback);
const asArray = (value, fallback = []) => (Array.isArray(value) ? value : fallback);

function sessionPath() {
  return path.join(app.getPath('userData'), 'supabase-session.json');
}

function loadSession() {
  if (sessionLoaded) return session;
  sessionLoaded = true;
  try {
    const parsed = JSON.parse(fs.readFileSync(sessionPath(), 'utf8'));
    session = parsed && typeof parsed === 'object' ? parsed : null;
  } catch {
    session = null;
  }
  return session;
}

function persistSession(next) {
  session = next;
  sessionLoaded = true;
  try {
    fs.mkdirSync(path.dirname(sessionPath()), { recursive: true });
    fs.writeFileSync(sessionPath(), JSON.stringify(next, null, 2), 'utf8');
  } catch (error) {
    console.warn('[Auth] Could not save the Supabase session:', error && error.message);
  }
}

function clearSession() {
  const old = session;
  session = null;
  // Best effort: revoke the refresh token on the server too (fire and forget).
  if (old && old.access_token) {
    workerRequest('/api/auth/app/logout', { method: 'POST', token: old.access_token, body: {} }).catch(() => {});
  }
  sessionLoaded = true;
  try { fs.rmSync(sessionPath(), { force: true }); } catch { /* best effort */ }
}

async function sbFetch(pathname, { method = 'GET', body, token, headers = {} } = {}) {
  if (!SUPABASE_URL || !SUPABASE_KEY) {
    const error = new Error('Supabase is not configured. Set FONIX_SUPABASE_URL and FONIX_SUPABASE_ANON_KEY in .env.');
    error.status = 503;
    throw error;
  }
  const response = await fetch(SUPABASE_URL + pathname, {
    method,
    headers: {
      apikey: SUPABASE_KEY,
      Authorization: `Bearer ${token || SUPABASE_KEY}`,
      'Content-Type': 'application/json',
      ...headers,
    },
    body: body === undefined ? undefined : JSON.stringify(body),
  });

  const text = await response.text();
  let data = null;
  try { data = text ? JSON.parse(text) : null; } catch { data = text; }

  if (!response.ok) {
    const message = (data && (data.error_description || data.msg || data.message || data.error)) || `Supabase ${response.status}`;
    const error = new Error(String(message));
    error.status = response.status;
    error.data = data;
    throw error;
  }
  return data;
}

function sessionFromAuthResponse(data) {
  const expiresIn = Number(data && data.expires_in) || 3600;
  return {
    access_token: data.access_token,
    refresh_token: data.refresh_token,
    expires_at: Date.now() + expiresIn * 1000,
    user: data.user || null,
  };
}

let refreshInFlight = null;
function refreshSession() {
  // One refresh at a time: refresh tokens rotate, so two parallel calls would invalidate each other.
  if (!refreshInFlight) refreshInFlight = doRefreshSession().finally(() => { refreshInFlight = null; });
  return refreshInFlight;
}

async function doRefreshSession() {
  const current = loadSession();
  if (!current || !current.refresh_token) throw new Error('No refresh token.');
  // Through the website Worker; the app never calls Supabase auth itself.
  const r = await workerRequest('/api/auth/app/refresh', { method: 'POST', body: { refresh_token: current.refresh_token } });
  if (!r.ok) {
    const error = new Error((r.data && r.data.message) || r.error || 'Session refresh failed.');
    error.status = r.status === 401 ? 401 : 0; // only a real "token is dead" answer signs the user out
    throw error;
  }
  const data = r.data && r.data.session;
  if (!data || !data.access_token) throw new Error('The server did not return a session.');
  const next = sessionFromAuthResponse(data);
  // The refresh response may omit the user; keep the previous one.
  if (!next.user && current.user) next.user = current.user;
  persistSession(next);
  return next;
}

// The Worker accepts device ids matching this pattern; hash anything else so it always passes.
function safeDeviceId(id) {
  const s = String(id || '');
  if (/^[A-Za-z0-9][A-Za-z0-9._:-]{5,127}$/.test(s)) return s;
  return require('crypto').createHash('sha256').update(s).digest('hex');
}

async function ensureFreshSession() {
  const current = loadSession();
  if (!current || !current.access_token) return null;
  if (current.expires_at && current.expires_at - Date.now() > 120000) return current;
  if (!current.refresh_token) return current;
  try {
    return await refreshSession();
  } catch (error) {
    console.warn('[Auth] Session refresh failed:', error && error.message);
    // Supabase explicitly rejected the refresh token (revoked / reused / expired): the stored
    // session can never work again, so sign out instead of looping on a dead login.
    // Offline or 5xx errors keep the session so the user is not logged out by a bad connection.
    if (error && (error.status === 400 || error.status === 401 || error.status === 403)) {
      clearSession();
      return null;
    }
    return current;
  }
}

async function fetchProfileRow() {
  const current = await ensureFreshSession();
  if (!current || !current.user || !current.user.id) return null;
  try {
    const rows = await sbFetch(
      `/rest/v1/profiles?id=eq.${encodeURIComponent(current.user.id)}&select=*`,
      { token: current.access_token }
    );
    return Array.isArray(rows) ? rows[0] || null : rows;
  } catch (error) {
    console.warn('[Auth] Profile fetch failed:', error && error.message);
    return null;
  }
}

// The Worker's /api/me/entitlement answer is the ONLY source of truth for access.
// Any failure (offline, 401, bad answer) means "not approved": fail closed.
let lastEnvelope = { approved: false };
async function accessEnvelope() {
  const current = await ensureFreshSession();
  if (!current || !current.user) {
    lastEnvelope = { approved: false };
    return { success: false, approved: false, error: 'Not signed in.' };
  }

  const device = await machineId();
  const r = await workerRequest('/api/me/entitlement' + (device ? `?deviceId=${encodeURIComponent(safeDeviceId(device))}` : ''), {
    token: current.access_token,
    headers: device ? { 'X-Stonic-Device': device } : {},
  });
  if (r.date) serverClock.noteDateHeader(r.date);
  if (!r.ok || !r.data || typeof r.data !== 'object') {
    lastEnvelope = { approved: false };
    const why = r.status === 401 ? 'Please sign in again.' : r.status === 0 ? 'Could not reach the Fonix server.' : `Server said ${r.status}.`;
    return { success: false, approved: false, error: 'Could not check your plan. ' + why };
  }

  const ent = r.data;
  const approved = ent.approved === true;
  const plan = approved ? asString(ent.plan, '') || null : (asString(ent.plan, '') || null);
  const status = asString(ent.status, '') || 'none';
  const periodEnd = ent.periodEnd || null;
  const email = asString(ent.email) || current.user.email || '';
  lastEnvelope = { approved, plan, status, email };

  return {
    success: true,
    approved,
    plan,
    status,
    periodEnd,
    email,
    license: {
      plan,
      status,
      periodEnd,
      includedWithLifetime: plan === 'lifetime',
      byok: asBool(ent.byok, true),
    },
    cloud: asObject(ent.cloud, { active: false, includedWithLifetime: false, lastPlan: null }),
    limits: ent.limits || null,
    models: asArray(ent.models),
    plans: asArray(ent.plans),
    device: asObject(ent.device, { current: true }),
  };
}

async function updateProfileRow(patch) {
  const current = await ensureFreshSession();
  if (!current || !current.user || !current.user.id) return false;
  try {
    await sbFetch(`/rest/v1/profiles?id=eq.${encodeURIComponent(current.user.id)}`, {
      method: 'PATCH',
      token: current.access_token,
      headers: { Prefer: 'return=minimal' },
      body: patch,
    });
    return true;
  } catch (error) {
    console.warn('[Auth] Profile update failed:', error && error.message);
    return false;
  }
}

async function upsertAppData(kind, id, payload) {
  const current = await ensureFreshSession();
  if (!current || !current.user || !current.user.id) return false;
  try {
    await sbFetch('/rest/v1/app_data?on_conflict=user_id,kind,id', {
      method: 'POST',
      token: current.access_token,
      headers: { Prefer: 'resolution=merge-duplicates,return=minimal' },
      body: { user_id: current.user.id, kind, id, payload, updated_at: nowIso() },
    });
    return true;
  } catch {
    return false;
  }
}

function jsonRead(file, fallback) {
  try {
    const text = fs.readFileSync(file, 'utf8');
    if (!text.trim()) return fallback;
    return JSON.parse(text);
  } catch {
    return fallback;
  }
}

function jsonWrite(file, value) {
  try {
    fs.mkdirSync(path.dirname(file), { recursive: true });
    const tmp = `${file}.tmp`;
    fs.writeFileSync(tmp, JSON.stringify(value, null, 2), 'utf8');
    fs.renameSync(tmp, file);
    return true;
  } catch (error) {
    console.warn('[Data] Could not write', file, error && error.message);
    return false;
  }
}

function pickString(value, keys = ['token', 'value', 'apiKey', 'key']) {
  if (typeof value === 'string') return value.trim();
  if (value && typeof value === 'object') {
    for (const key of keys) {
      if (typeof value[key] === 'string') return value[key].trim();
    }
  }
  return '';
}

function friendlyAuthError(error) {
  const raw = String((error && (error.message || error.data?.msg || error.data?.error_description)) || 'Sign-in failed.');
  const lower = raw.toLowerCase();
  if (lower.includes('invalid login') || lower.includes('invalid credentials')) return 'Wrong email or password.';
  if (lower.includes('email not confirmed')) return 'Email is not confirmed yet.';
  if (lower.includes('rate limit') || lower.includes('too many')) return 'Too many attempts. Wait a minute and try again.';
  if (lower.includes('fetch failed') || lower.includes('network') || lower.includes('enotfound')) {
    return 'Could not reach the Fonix server. Check your internet connection.';
  }
  return raw;
}

// ── Google sign-in through the Fonix website ────────────────────────────────
// The app never talks to Supabase auth. Flow: open ${base}/api/auth/app/start in the system
// browser -> Google -> the site hands control back with fonix://auth?ticket=..&state=.. ->
// handleAuthDeepLink() checks state and trades ticket+verifier for a session at the Worker.
const LOGIN_TTL_MS = 10 * 60 * 1000;
let pendingLogin = null; // { verifier, state, expires }

function closeLoginWindow() {
  pendingLogin = null;
}

const b64url = (buf) => buf.toString('base64').replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');

async function startGoogleLogin() {
  const crypto = require('crypto');
  const verifier = b64url(crypto.randomBytes(48));
  const challenge = b64url(crypto.createHash('sha256').update(verifier).digest());
  const state = b64url(crypto.randomBytes(24));
  pendingLogin = { verifier, state, expires: Date.now() + LOGIN_TTL_MS };
  const loginUrl = `${getApiBase()}/api/auth/app/start?challenge=${challenge}&state=${state}`;
  // The UI opens `loginUrl` itself (and offers "copy link"), so don't open it here too.
  return { success: true, loginUrl, port: 0 };
}

/** Called by main.js for every fonix:// URL (second-instance argv, open-url, first launch). */
async function handleAuthDeepLink(rawUrl) {
  let u;
  try { u = new URL(String(rawUrl)); } catch { return { handled: false }; }
  if (u.protocol !== 'fonix:' || u.hostname !== 'auth') return { handled: false };

  const pending = pendingLogin;
  const ticket = u.searchParams.get('ticket') || '';
  const state = u.searchParams.get('state') || '';
  // One shot: whatever happens next, this login attempt is used up.
  pendingLogin = null;
  if (!pending || pending.expires < Date.now() || !state || state !== pending.state || !ticket) {
    console.warn('[Auth] Ignoring fonix:// sign-in link (no matching login in progress).');
    return { handled: true, success: false };
  }

  const r = await workerRequest('/api/auth/app/exchange', { method: 'POST', body: { ticket, verifier: pending.verifier } });
  const data = r.data && r.data.session;
  if (!r.ok || !data || !data.access_token) {
    console.warn('[Auth] Sign-in exchange failed:', r.status, r.data && r.data.message);
    return { handled: true, success: false, error: (r.data && r.data.message) || 'Could not finish sign-in. Please try again.' };
  }
  const next = sessionFromAuthResponse(data);
  persistSession(next);
  const user = next.user || {};
  const meta = asObject(user.user_metadata);
  const name = meta.full_name || meta.name || (user.email || '').split('@')[0];
  updateProfileRow({ email: user.email, display_name: name }).catch(() => {});
  const win = mainWindowGetter();
  if (win && !win.isDestroyed()) {
    win.webContents.send('auth-callback-received', {
      email: user.email,
      token: next.access_token,
      refreshToken: next.refresh_token,
    });
  }
  return { handled: true, success: true };
}

function registerAppHandlers({ getMainWindow, getStagedUpdater } = {}) {
  if (typeof getMainWindow === 'function') mainWindowGetter = getMainWindow;

  const paths = createPaths(app);

  try {
    telemetry.init({ userDataDir: app.getPath('userData'), appVersion: app.getVersion(), machineIdFn: machineId });
  } catch (error) {
    console.warn('[Telemetry] init failed (ignored):', error && error.message);
  }
  const chatStore = createChatStore({ getFilePath: paths.getChatsPath });

  const handle = (channel, fn) => {
    try {
      ipcMain.handle(channel, fn);
    } catch (error) {
      console.warn(`[IPC] ${channel} already has a handler — leaving it alone.`);
    }
  };

  // ── Account / Supabase auth ───────────────────────────────────────────────

  handle('auth-get-stored', async () => {
    const current = loadSession();
    if (!current || !current.user || !current.user.email) return null;
    return {
      email: current.user.email,
      token: current.access_token || '',
      refreshToken: current.refresh_token || '',
      hasRefreshToken: Boolean(current.refresh_token),
      approved: lastEnvelope.approved === true,
      userId: current.user.id || null,
    };
  });

  handle('auth-save', async (_event, payload) => {
    const current = loadSession() || {};
    const next = { ...current, ...asObject(payload) };
    if (payload && typeof payload.token === 'string' && payload.token) next.access_token = payload.token;
    if (payload && typeof payload.refreshToken === 'string' && payload.refreshToken) next.refresh_token = payload.refreshToken;
    persistSession(next);
    return { success: true };
  });

  handle('auth-get-profile', async () => {
    const current = loadSession();
    if (!current || !current.user || !current.user.email) return null;
    const row = await fetchProfileRow();
    const profile = profileFromAuth({ email: current.user.email, token: current.access_token });
    const meta = asObject(current.user.user_metadata);
    return {
      email: current.user.email,
      name: (row && (row.display_name || row.full_name)) || meta.full_name || meta.name || profile?.name || null,
      avatarUrl: (row && row.avatar_url) || profile?.avatarUrl || null,
    };
  });

  handle('auth-delete', async () => {
    clearSession();
    closeLoginWindow();
    return { success: true };
  });

  handle('auth-logout-device', async () => {
    clearSession();
    closeLoginWindow();
    return { success: true };
  });

  handle('auth-start-callback-server', async () => {
    try {
      return await startGoogleLogin();
    } catch (error) {
      return { success: false, error: friendlyAuthError(error) };
    }
  });

  handle('auth-stop-callback-server', async () => {
    closeLoginWindow();
    return { success: true };
  });

  handle('access-check', async () => {
    try {
      return await accessEnvelope();
    } catch (error) {
      return { success: false, approved: false, error: error && error.message ? error.message : 'Could not check your plan.' };
    }
  });

  handle('access-get-envelope', async () => {
    try {
      return await accessEnvelope();
    } catch (error) {
      return { success: false, approved: false, error: error && error.message ? error.message : 'Could not check your plan.' };
    }
  });

  // Licence gate: true only when the Worker says this account is approved.
  handle('license-passed', async () => {
    try {
      const env = await accessEnvelope();
      if (env.approved === true) {
        try { telemetry.recordOpen(env.email); } catch { /* telemetry never blocks */ }
        return true;
      }
    } catch { /* fail closed */ }
    return false;
  });

  // License key activation: one key = one account = one device. The Worker (and Supabase behind it)
  // decide; the key is never logged or stored here. Any failure means "not activated".
  const deviceInfo = async () => {
    const id = await machineId();
    return { deviceId: id ? safeDeviceId(id) : '', deviceName: String(require('os').hostname() || 'This PC').slice(0, 80) };
  };

  handle('license-activate', async (_event, payload) => {
    const key = payload && typeof payload === 'object' ? String(payload.key || '').trim() : String(payload || '').trim();
    if (!/^[A-Za-z0-9][A-Za-z0-9-]{7,63}$/.test(key)) {
      return { success: false, ok: false, code: 'invalid_key', message: 'That license key is not valid. Check it and try again.' };
    }
    const current = await ensureFreshSession();
    if (!current || !current.access_token) return { success: false, ok: false, code: 'not_signed_in', message: 'Please sign in again.' };
    const { deviceId, deviceName } = await deviceInfo();
    if (!deviceId) return { success: false, ok: false, code: 'no_device', message: 'Could not read this PC’s device id.' };
    const r = await workerRequest('/api/license/activate', { method: 'POST', token: current.access_token, body: { key, deviceId, deviceName } });
    if (r.date) serverClock.noteDateHeader(r.date);
    const d = r.data && typeof r.data === 'object' ? r.data : null;
    if (d && typeof d.code === 'string') {
      return { success: d.ok === true, ok: d.ok === true, code: d.code, plan: d.plan || null, message: String(d.message || '') };
    }
    if (r.status === 0) return { success: false, ok: false, code: 'network', message: 'Could not reach the Fonix server.' };
    return { success: false, ok: false, code: 'unavailable', message: 'Activation is not available right now. Please try again later.' };
  });

  handle('license-status', async () => {
    const { deviceId, deviceName } = await deviceInfo();
    const base = { success: false, active: false, deviceMatch: false, deviceId, deviceName, device: { id: deviceId, name: deviceName } };
    const current = await ensureFreshSession();
    if (!current || !current.access_token || !deviceId) return base;
    const r = await workerRequest(`/api/license/status?deviceId=${encodeURIComponent(deviceId)}`, { token: current.access_token });
    const d = r.data && typeof r.data === 'object' ? r.data : null;
    if (!r.ok || !d) return base;
    return {
      success: true, active: d.active === true, deviceMatch: d.deviceMatch === true,
      plan: d.plan || null, keyHint: d.keyHint || null, licenseKey: typeof d.licenseKey === 'string' ? d.licenseKey : null,
      deviceId, deviceName: d.deviceName || deviceName,
      device: { id: deviceId, name: d.deviceName || deviceName },
    };
  });

  handle('stonic-cloud-token', async () => {
    if (!SUPABASE_URL || !SUPABASE_KEY) return { success: false, error: 'Supabase is not configured.' };
    const current = await ensureFreshSession();
    if (!current || !current.access_token) {
      return { success: false, error: 'Not signed in.' };
    }
    return {
      success: true,
      token: current.access_token,
      refreshToken: current.refresh_token || '',
      baseUrl: SUPABASE_URL,
      email: (current.user && current.user.email) || '',
    };
  });

  handle('stonic-cloud-device-key-get', async () => {
    const data = jsonRead(path.join(app.getPath('userData'), 'device_key.json'), {});
    return { success: true, key: asString(data.key), deviceId: asString(data.deviceId) };
  });

  handle('stonic-cloud-device-key-save', async (_event, payload) => {
    const data = asObject(payload);
    jsonWrite(path.join(app.getPath('userData'), 'device_key.json'), {
      key: asString(data.key || data.deviceKey),
      deviceId: asString(data.deviceId),
      updatedAt: nowIso(),
    });
    return { success: true };
  });

  handle('stonic-cloud-device-key-clear', async () => {
    try { fs.rmSync(path.join(app.getPath('userData'), 'device_key.json'), { force: true }); } catch { /* best effort */ }
    return { success: true };
  });

  // ── Local data (fast, offline-first; mirrored to Supabase when possible) ──

  const profileFile = paths.getUserProfilePath();
  const notesFile = paths.getNotesPath();
  const tasksFile = paths.getTasksPath();
  const memoriesFile = paths.getMemoryPath();
  const dashboardFile = paths.getDashboardSettingsPath();
  const foldersFile = paths.getFolderConfigPath();
  const contactsFile = paths.getContactsPath();
  const historyFile = paths.getHistoryPath();
  const historySettingsFile = paths.getHistorySettingsPath();

  handle('load-user-profile', async () => asObject(jsonRead(profileFile, {})));
  handle('save-user-profile', async (_event, value) => {
    const profile = asObject(value);
    jsonWrite(profileFile, profile);
    upsertAppData('user_profile', 'default', profile).catch(() => {});
    updateProfileRow({
      display_name: asString(profile.name) || undefined,
      full_name: asString(profile.name) || undefined,
      location: asString(profile.location) || undefined,
      profession: asString(profile.profession) || undefined,
      data: profile,
    }).catch(() => {});
    return true;
  });

  handle('load-notes', async () => asArray(jsonRead(notesFile, [])));
  handle('save-notes', async (_event, value) => {
    const notes = asArray(value);
    jsonWrite(notesFile, notes);
    upsertAppData('notes', 'legacy', notes).catch(() => {});
    return true;
  });

  handle('load-tasks', async () => asArray(jsonRead(tasksFile, [])));
  handle('save-tasks', async (_event, value) => {
    const tasks = asArray(value);
    jsonWrite(tasksFile, tasks);
    upsertAppData('tasks', 'legacy', tasks).catch(() => {});
    return true;
  });

  handle('load-memories', async () => asArray(jsonRead(memoriesFile, [])));
  handle('save-memories', async (_event, value) => {
    const memories = asArray(value);
    jsonWrite(memoriesFile, memories);
    upsertAppData('memories', 'legacy', memories).catch(() => {});
    return true;
  });

  handle('load-dashboard-settings', async () => asObject(jsonRead(dashboardFile, {})));
  handle('save-dashboard-settings', async (_event, value) => {
    const settings = asObject(value);
    jsonWrite(dashboardFile, settings);
    upsertAppData('dashboard_settings', 'default', settings).catch(() => {});
    return true;
  });

  handle('load-imported-folders', async () => asArray(jsonRead(foldersFile, [])));
  handle('save-imported-folders', async (_event, value) => {
    const folders = asArray(value);
    jsonWrite(foldersFile, folders);
    return true;
  });

  handle('load-contacts', async () => asArray(jsonRead(contactsFile, [])));
  handle('save-contacts', async (_event, value) => {
    jsonWrite(contactsFile, asArray(value));
    return true;
  });

  handle('load-history', async () => asArray(jsonRead(historyFile, [])));
  handle('save-history', async (_event, value) => {
    jsonWrite(historyFile, asArray(value));
    return true;
  });
  handle('clear-history', async () => {
    jsonWrite(historyFile, []);
    return true;
  });

  handle('load-history-settings', async () => asObject(jsonRead(historySettingsFile, {})));
  handle('save-history-settings', async (_event, value) => {
    jsonWrite(historySettingsFile, asObject(value));
    return true;
  });

  handle('load-chats', async () => {
    try {
      let value = jsonRead(paths.getChatsPath(), []);
      if (typeof value === 'string') {
        try { value = JSON.parse(value); } catch { value = []; }
      }
      return Array.isArray(value) ? value : [];
    } catch {
      return [];
    }
  });
  handle('save-chats', async (_event, value) => {
    const ok = await chatStore.save(value);
    return ok;
  });

  handle('get-notes-path', async () => notesFile);
  handle('get-stonic-data-path', async () => path.join(app.getPath('documents'), 'Fonix Data'));
  handle('get-documents-path', async () => app.getPath('documents'));
  handle('get-stored-user', async () => {
    const profile = asObject(jsonRead(profileFile, {}));
    const current = loadSession();
    if (current && current.user) {
      return { ...profile, email: current.user.email || '', name: profile.name || (current.user.user_metadata && current.user.user_metadata.full_name) || '' };
    }
    return Object.keys(profile).length ? profile : null;
  });

  handle('fetch-dashboard-data', async () => ({ success: true, data: {} }));
  // null => UI uses its built-in options (icons, hint, order).
  handle('found-us:config', async () => null);

  handle('found-us:save', async (_event, payload) => {
    const data = asObject(payload);
    const current = loadSession();
    const row = {
      user_id: current && current.user ? current.user.id : null,
      email: (current && current.user && current.user.email) || asString(data.email) || null,
      source: asString(data.source) || null,
      payload: data,
    };
    try {
      await sbFetch('/rest/v1/leads', {
        method: 'POST',
        token: current ? current.access_token : SUPABASE_KEY,
        headers: { Prefer: 'return=minimal' },
        body: row,
      });
    } catch (error) {
      console.warn('[Leads] Could not save found-us answer:', error && error.message);
    }
    return { success: true };
  });

  handle('save-lead', async (_event, payload) => {
    const data = asObject(payload);
    const current = loadSession();
    try {
      await sbFetch('/rest/v1/leads', {
        method: 'POST',
        token: current ? current.access_token : SUPABASE_KEY,
        headers: { Prefer: 'return=minimal' },
        body: {
          user_id: current && current.user ? current.user.id : null,
          email: asString(data.email) || (current && current.user && current.user.email) || null,
          source: asString(data.source) || null,
          payload: data,
        },
      });
      return { success: true };
    } catch (error) {
      console.warn('[Leads] Could not save lead:', error && error.message);
      return { success: false, error: error && error.message };
    }
  });

  handle('onboarding:step', async (_event, payload) => {
    const data = asObject(payload);
    const current = loadSession();
    jsonWrite(path.join(app.getPath('userData'), 'onboarding_step.json'), { step: data.step || null, payload: data, updatedAt: nowIso() });
    if (current && current.user) {
      try {
        await sbFetch('/rest/v1/onboarding?on_conflict=user_id', {
          method: 'POST',
          token: current.access_token,
          headers: { Prefer: 'resolution=merge-duplicates,return=minimal' },
          body: {
            user_id: current.user.id,
            step: asString(data.step) || null,
            progress: data,
            completed: data.step === 'done',
            updated_at: nowIso(),
          },
        });
      } catch (error) {
        console.warn('[Onboarding] Could not save step:', error && error.message);
      }
    }
    return { success: true };
  });

  // ── Provider keys / settings ──────────────────────────────────────────────

  const readKeyValue = (file, fields = ['apiKey']) => {
    const stored = keyStore.readKey(file, fields);
    return stored.saved ? (stored.value || '') : '';
  };
  const writeKeyValue = (file, value, field = 'apiKey') => {
    keyStore.writeKeys(file, { [field]: pickString(value, [field, 'token', 'value', 'apiKey', 'key']) });
    return true;
  };

  handle('get-gemini-token', async () => readKeyValue(paths.getSecretKeyPath(), ['apiKey', 'geminiApiKey', 'key']));
  handle('save-gemini-token', async (_event, value) => writeKeyValue(paths.getSecretKeyPath(), value, 'apiKey'));
  handle('get-gemini-token-backup', async () => readKeyValue(paths.getSecretKeyPath(), ['backupApiKey']));
  handle('save-gemini-token-backup', async (_event, value) => writeKeyValue(paths.getSecretKeyPath(), value, 'backupApiKey'));

  handle('get-groq-token', async () => readKeyValue(paths.getGroqKeyPath()));
  handle('save-groq-token', async (_event, value) => writeKeyValue(paths.getGroqKeyPath(), value));
  handle('get-grok-token', async () => readKeyValue(paths.getGrokKeyPath()));
  handle('save-grok-token', async (_event, value) => writeKeyValue(paths.getGrokKeyPath(), value));
  handle('get-nvidia-token', async () => readKeyValue(paths.getNvidiaKeyPath()));
  handle('save-nvidia-token', async (_event, value) => writeKeyValue(paths.getNvidiaKeyPath(), value));
  handle('get-openai-token', async () => readKeyValue(paths.getOpenAIKeyPath()));
  handle('save-openai-token', async (_event, value) => writeKeyValue(paths.getOpenAIKeyPath(), value));
  handle('get-openrouter-token', async () => readKeyValue(paths.getOpenRouterKeyPath()));
  handle('save-openrouter-token', async (_event, value) => writeKeyValue(paths.getOpenRouterKeyPath(), value));

  handle('get-prefer-direct-gemini', async () => asBool(jsonRead(paths.getGeminiPreferencePath(), {}).preferDirect, false));
  handle('save-prefer-direct-gemini', async (_event, value) => {
    jsonWrite(paths.getGeminiPreferencePath(), { preferDirect: Boolean(value), updatedAt: nowIso() });
    return true;
  });

  handle('get-voice-assistant-mode', async () => {
    const data = jsonRead(paths.getVoiceAssistantModePath(), {});
    return asString(data.mode, 'unified') || 'unified';
  });
  handle('save-voice-assistant-mode', async (_event, value) => {
    jsonWrite(paths.getVoiceAssistantModePath(), { mode: pickString(value) || 'unified', updatedAt: nowIso() });
    return true;
  });

  handle('get-voice-provider', async () => {
    const data = jsonRead(paths.getVoiceProviderPath(), {});
    return asString(data.provider, 'gemini') || 'gemini';
  });
  handle('save-voice-provider', async (_event, value) => {
    jsonWrite(paths.getVoiceProviderPath(), { provider: pickString(value) || 'gemini', updatedAt: nowIso() });
    return true;
  });

  handle('get-custom-models', async () => asArray(jsonRead(paths.getCustomModelsPath(), [])));
  handle('save-custom-models', async (_event, value) => {
    jsonWrite(paths.getCustomModelsPath(), asArray(value));
    return true;
  });

  handle('get-sub-agent-config', async () => asObject(jsonRead(path.join(app.getPath('userData'), 'sub_agent_config.json'), {})));
  handle('save-sub-agent-config', async (_event, value) => {
    jsonWrite(path.join(app.getPath('userData'), 'sub_agent_config.json'), asObject(value));
    return true;
  });

  // Wake word (background listening) IPC is registered by WakeWordService in main.js.
  // Keep these channels in preload allowlist; service owns start/stop/name.

  const autoUpdateFile = path.join(app.getPath('userData'), 'auto_update.json');
  handle('get-auto-update-enabled', async () => asBool(jsonRead(autoUpdateFile, {}).enabled, true));
  handle('save-auto-update-enabled', async (_event, value) => {
    const enabled = Boolean(value);
    jsonWrite(autoUpdateFile, { enabled, updatedAt: nowIso() });
    try { getStagedUpdater?.()?.applyPreference?.(enabled); } catch { /* updater optional */ }
    return true;
  });

  handle('register-vertex-token', async (_event, value) => {
    jsonWrite(path.join(app.getPath('userData'), 'vertex_token.json'), { token: pickString(value), updatedAt: nowIso() });
    return { success: true };
  });

  // Push-to-talk, desktop presence, gestures and Start with Windows are owned
  // by their services (services/push-to-talk.js, desktop-presence.js,
  // gesture-control.js, launch-at-login.js) and registered from main.js.

  // ── Window / shell / misc ─────────────────────────────────────────────────

  handle('get-app-version', async () => app.getVersion());

  // check-for-updates / install-update are registered by staged-updater in main.js.
  // Fallbacks are installed there too if staged updater is unavailable.

  handle('minimize-window', async () => {
    const window = mainWindowGetter();
    if (window && !window.isDestroyed()) window.minimize();
    return { success: true };
  });

  handle('open-external-link', async (_event, url) => {
    const value = asString(url).trim();
    if (!value) return { success: false, error: 'Empty link.' };
    if (!/^(https?:|mailto:)/i.test(value)) {
      return { success: false, error: 'Blocked link.' };
    }
    try {
      await shell.openExternal(value);
      return { success: true };
    } catch (error) {
      return { success: false, error: error && error.message };
    }
  });

  handle('open-neural-browser', async (_event, url) => {
    const value = asString(url).trim();
    if (/^https?:/i.test(value)) {
      try { await shell.openExternal(value); return { success: true }; } catch (error) { return { success: false, error: error && error.message }; }
    }
    return { success: false, error: 'No URL.' };
  });

  handle('play-youtube-video', async (_event, url) => {
    const value = asString(url).trim();
    const target = /^https?:/i.test(value) ? value : `https://www.youtube.com/results?search_query=${encodeURIComponent(value || 'Fonix')}`;
    try { await shell.openExternal(target); return { success: true }; } catch (error) { return { success: false, error: error && error.message }; }
  });

  handle('pick-folder', async () => {
    const window = mainWindowGetter();
    const result = await dialog.showOpenDialog(window && !window.isDestroyed() ? window : undefined, {
      properties: ['openDirectory', 'createDirectory'],
    });
    if (result.canceled || !result.filePaths.length) return null;
    return result.filePaths[0];
  });

  handle('initialize-vault', async () => {
    const vault = paths.getVaultPath();
    try { fs.mkdirSync(vault, { recursive: true }); } catch { /* best effort */ }
    return vault;
  });

  handle('open-vault-folder', async () => {
    const vault = paths.getVaultPath();
    try { fs.mkdirSync(vault, { recursive: true }); } catch { /* best effort */ }
    try { await shell.openPath(vault); return { success: true, path: vault }; } catch (error) { return { success: false, error: error && error.message }; }
  });

  handle('open-info-panel', async () => ({ success: true }));
  handle('close-info-panel', async () => ({ success: true }));
  handle('get-info-panel-data', async () => ({ success: true, data: null }));

  handle('download-update', async () => {
    const url = `${getApiBase()}/download`;
    try { await shell.openExternal(url); return { success: true, url }; } catch (error) { return { success: false, error: error && error.message }; }
  });

  handle('plan-menu', async () => {
    try {
      const env = await accessEnvelope();
      if (!env.success) return { success: false, error: env.error || 'Could not check your plan.' };
      const plan = env.approved ? env.plan : null;
      return { success: true, menu: { plan, code: plan || 'none', defaultLane: 'standard', approved: env.approved } };
    } catch (error) {
      return { success: false, error: error && error.message ? error.message : 'Could not check your plan.' };
    }
  });

  // Checkout and billing live on the website (the Worker owns prices and payments).
  const openWebsite = async (pathname) => {
    const current = loadSession();
    const email = current && current.user && current.user.email ? `&email=${encodeURIComponent(current.user.email)}` : '';
    const url = `${getApiBase()}${pathname}?from=app${email}`;
    try { await shell.openExternal(url); return { success: true, url }; } catch (error) { return { success: false, error: error && error.message }; }
  };
  handle('polar-checkout', async () => openWebsite('/checkout'));
  handle('subscription-portal', async () => openWebsite('/account'));
  handle('support-contact', async () => ({ success: true }));

  // Payment claims are stored and approved on the server only. Fail closed
  // until the Worker exposes /api/me/payment-claim.
  const claimCall = async (method, body) => {
    const current = await ensureFreshSession();
    if (!current || !current.access_token) return { success: false, error: 'Not signed in.' };
    const r = await workerRequest('/api/me/payment-claim', { method, body, token: current.access_token });
    if (r.ok && r.data && typeof r.data === 'object') return { success: true, status: 'none', ...r.data };
    return { success: false, error: (r.data && (r.data.message || r.data.error)) || 'payment_claim_unavailable' };
  };
  handle('payment-claim-status', async () => claimCall('GET'));
  handle('payment-claim-submit', async (_event, payload) => claimCall('POST', asObject(payload)));

  // Which character the (paid) user is on. Only sent once the server approved access.
  const characterReporter = createCharacterReporter({
    getBearer: async () => {
      const current = await ensureFreshSession();
      return current && current.access_token ? { token: current.access_token } : { error: 'not_signed_in' };
    },
    isApproved: () => lastEnvelope.approved === true,
  });
  handle('report-character', async (_event, payload) => {
    const data = asObject(payload);
    const id = typeof payload === 'string' ? payload : asString(data.character || data.id);
    return { success: characterReporter.report(id, data.picked === true) };
  });

  handle('read-bootstrap-files', async () => {
    const dir = path.join(app.getPath('documents'), 'Fonix Data');
    const files = {};
    try {
      for (const name of fs.readdirSync(dir)) {
        const full = path.join(dir, name);
        if (!fs.statSync(full).isFile()) continue;
        if (!/\.(md|txt|json)$/i.test(name)) continue;
        if (fs.statSync(full).size > 512 * 1024) continue;
        files[name] = fs.readFileSync(full, 'utf8');
      }
    } catch { /* no folder yet */ }
    return { success: true, files };
  });

  handle('write-bootstrap-file', async (_event, payload) => {
    const data = asObject(payload);
    const name = path.basename(asString(data.name || data.file || 'MEMORY.md')) || 'MEMORY.md';
    const dir = path.join(app.getPath('documents'), 'Fonix Data');
    try {
      fs.mkdirSync(dir, { recursive: true });
      fs.writeFileSync(path.join(dir, name), asString(data.content), 'utf8');
      return { success: true, path: path.join(dir, name) };
    } catch (error) {
      return { success: false, error: error && error.message };
    }
  });

  // ── MCP registry (local JSON) ─────────────────────────────────────────────

  const mcpFile = path.join(app.getPath('userData'), 'mcp_servers.json');
  handle('mcp-list', async () => asArray(jsonRead(mcpFile, [])));
  handle('mcp-add', async (_event, value) => {
    const servers = asArray(jsonRead(mcpFile, []));
    const entry = asObject(value);
    const name = asString(entry.name || entry.id);
    if (!name) return { success: false, error: 'A server name is required.' };
    const next = servers.filter((item) => asString(item.name || item.id) !== name);
    next.push(entry);
    jsonWrite(mcpFile, next);
    return { success: true, servers: next };
  });
  handle('mcp-remove', async (_event, value) => {
    const name = pickString(value);
    const servers = asArray(jsonRead(mcpFile, [])).filter((item) => asString(item.name || item.id) !== name);
    jsonWrite(mcpFile, servers);
    return { success: true, servers };
  });
  // Real (shallow) check: stdio server -> command resolves on PATH / exists; url server -> HTTP reachable.
  handle('mcp-test', async (_event, value) => {
    const name = pickString(value);
    const stored = asArray(jsonRead(mcpFile, [])).find((item) => asString(item.name || item.id) === name);
    const entry = stored || (value && typeof value === 'object' ? value : null);
    if (!entry) return { success: false, error: 'MCP server not found.' };
    const url = asString(entry.url);
    if (url) {
      try {
        const ctl = new AbortController();
        const timer = setTimeout(() => ctl.abort(), 5000);
        const res = await fetch(url, { method: 'GET', signal: ctl.signal });
        clearTimeout(timer);
        return { success: true, message: `Reachable (HTTP ${res.status}).` };
      } catch (error) {
        return { success: false, error: `Cannot reach ${url}: ${error && error.message}` };
      }
    }
    const command = asString(entry.command);
    if (!command) return { success: false, error: 'No command or url configured.' };
    try {
      let found = fs.existsSync(command);
      if (!found) {
        const exts = process.platform === 'win32' ? ['', ...(process.env.PATHEXT || '.EXE;.CMD;.BAT').split(';')] : [''];
        found = String(process.env.PATH || '').split(path.delimiter).some((dir) => dir && exts.some((ext) => fs.existsSync(path.join(dir, command + ext))));
      }
      return found ? { success: true, message: 'Command found (server was not launched).' } : { success: false, error: `Command not found: ${command}` };
    } catch (error) {
      return { success: false, error: error && error.message };
    }
  });
}

module.exports = { registerAppHandlers, ensureFreshSession, handleAuthDeepLink };
