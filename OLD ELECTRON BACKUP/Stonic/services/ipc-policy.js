'use strict';
// Input validation and approval policy for the privileged IPC handlers in
// main/ipc/system-handlers.js (shell, filesystem, open, fetch, kill).
// No existing module covers this; keeping it separate lets plain Node test it.

const fs = require('fs');
const path = require('path');
const os = require('os');

const MAX_PATH = 4096;
const MAX_COMMAND = 16000;
const MAX_CONTENT = 50 * 1024 * 1024;

function fail(message) {
  const e = new Error(message);
  e.code = 'E_STONIC_POLICY';
  return e;
}

function asObject(v, name) {
  if (!v || typeof v !== 'object' || Array.isArray(v)) throw fail(`${name}: payload must be an object`);
  return v;
}

function asString(v, name, { max = MAX_PATH, optional = false } = {}) {
  if (v === undefined || v === null || v === '') {
    if (optional) return undefined;
    throw fail(`${name} is required`);
  }
  if (typeof v !== 'string') throw fail(`${name} must be a string`);
  if (v.length > max) throw fail(`${name} is too long`);
  if (v.includes('\0')) throw fail(`${name} contains an invalid character`);
  return v;
}

// ── Paths ─────────────────────────────────────────────────────────────────
const norm = (p) => (process.platform === 'win32' ? p.toLowerCase() : p);

function isInside(child, parent) {
  const c = norm(path.resolve(child));
  const p = norm(path.resolve(parent));
  return c === p || c.startsWith(p.endsWith(path.sep) ? p : p + path.sep);
}

// Resolve symlinks / junctions on the deepest existing ancestor so a link
// inside an allowed folder cannot point a write at a protected one.
function realResolve(p) {
  let cur = path.resolve(p);
  const tail = [];
  for (let i = 0; i < 64; i += 1) {
    try {
      const real = fs.realpathSync.native(cur);
      return tail.length ? path.join(real, ...tail.reverse()) : real;
    } catch {
      const parent = path.dirname(cur);
      if (parent === cur) break;
      tail.push(path.basename(cur));
      cur = parent;
    }
  }
  return path.resolve(p);
}

function protectedRoots(app) {
  const roots = [];
  const env = process.env;
  for (const k of ['SystemRoot', 'windir', 'ProgramFiles', 'ProgramFiles(x86)', 'ProgramW6432']) {
    if (env[k]) roots.push(env[k]);
  }
  try { roots.push(path.dirname(process.execPath)); } catch { /* ignore */ }
  try { if (process.resourcesPath) roots.push(process.resourcesPath); } catch { /* ignore */ }
  try { roots.push(app.getAppPath()); } catch { /* ignore */ }
  if (env.APPDATA) roots.push(path.join(env.APPDATA, 'Microsoft', 'Windows', 'Start Menu', 'Programs', 'Startup'));
  return roots.filter(Boolean);
}

// Folders whose contents hold credentials; neither read nor written by file ops.
function secretRoots(app) {
  const roots = [];
  try { roots.push(app.getPath('userData')); } catch { /* ignore */ }
  try { roots.push(path.join(os.homedir(), '.ssh')); } catch { /* ignore */ }
  return roots;
}

/**
 * Throws if `resolved` may not be touched by `operation`.
 * Mutating ops are barred from system/install folders; every op is barred from
 * credential stores.
 */
function assertFsAllowed(app, resolved, operation) {
  const real = realResolve(resolved);
  for (const root of secretRoots(app)) {
    if (isInside(real, realResolve(root))) throw fail('Access to application credential storage is blocked');
  }
  const mutating = operation !== 'read-dir' && operation !== 'read-file' && operation !== 'exists';
  if (mutating) {
    for (const root of protectedRoots(app)) {
      if (isInside(real, realResolve(root))) throw fail('Modifying system or application folders is blocked');
    }
    const parsed = path.parse(real);
    if (real === parsed.root) throw fail('Refusing to modify a drive root');
  }
  return real;
}

// ── Approval ──────────────────────────────────────────────────────────────
// Matches commands that destroy data, change system state, or fetch-and-run.
const DANGEROUS_COMMAND = [
  /\bremove-item\b/i, /\bri\s+-r/i, /\brm\s+-[a-z]*r/i, /\brmdir\b/i, /\brd\s+\/s/i,
  /\bdel(ete)?\s+(\/[a-z]\s+)*[^\s|&]/i, /\berase\b/i,
  /\bformat(-volume)?\b/i, /\bdiskpart\b/i, /\bclear-disk\b/i, /\bcipher\s+\/w/i,
  /\breg(\.exe)?\s+(delete|add|import|load)/i, /\bset-itemproperty\b.*\\(run|policies)/i,
  /\bshutdown\b/i, /\brestart-computer\b/i, /\bstop-computer\b/i,
  /\bbcdedit\b/i, /\bvssadmin\b/i, /\bwbadmin\b/i, /\btakeown\b/i, /\bicacls\b/i,
  /\bnet\s+(user|localgroup)\b/i, /\bschtasks\b.*\/create/i, /\bsc(\.exe)?\s+(create|delete|config)/i,
  /\bnetsh\b.*(firewall|advfirewall)/i, /\bset-mppreference\b/i, /\bdisable-windowsoptionalfeature\b/i,
  /(-enc|-encodedcommand)\b/i, /\b(iex|invoke-expression)\b/i,
  /\b(invoke-webrequest|iwr|invoke-restmethod|irm|curl|wget|bitsadmin|certutil)\b[^|]*\|\s*(iex|invoke-expression|powershell|cmd|sh|bash)/i,
  /\bstop-process\b|\btaskkill\b|\bkill\b/i, /\bstart-process\b.*-verb\s+runas/i,
];

function isDangerousCommand(command) {
  return DANGEROUS_COMMAND.some((re) => re.test(command));
}

const EXECUTABLE_EXT = new Set([
  '.exe', '.com', '.bat', '.cmd', '.ps1', '.psm1', '.vbs', '.vbe', '.js', '.jse', '.wsf', '.wsh',
  '.msi', '.msp', '.scr', '.lnk', '.hta', '.jar', '.reg', '.cpl', '.dll', '.appx', '.msix',
]);

/**
 * Classify a system-open target.
 * Returns { kind: 'web'|'file'|'blocked', target, risky }.
 */
function classifyOpenTarget(raw) {
  const target = asString(raw, 'target', { max: 2048 });
  if (/^[a-z][a-z0-9+.-]+:/i.test(target) && !/^[a-z]:[\\/]/i.test(target)) {
    let u;
    try { u = new URL(target); } catch { return { kind: 'blocked', target }; }
    if (u.protocol === 'http:' || u.protocol === 'https:') return { kind: 'web', target: u.toString(), risky: false };
    if (u.protocol === 'mailto:' || u.protocol === 'tel:') return { kind: 'web', target: u.toString(), risky: false };
    return { kind: 'blocked', target }; // file:, javascript:, ms-*:, custom handlers
  }
  const ext = path.extname(target).toLowerCase();
  return { kind: 'file', target, risky: EXECUTABLE_EXT.has(ext) };
}

/** Native confirmation dialog owned by the main process; renderer can't forge it. */
async function confirmAction(dialog, BrowserWindow, { title, message, detail }) {
  const win = BrowserWindow && BrowserWindow.getFocusedWindow ? BrowserWindow.getFocusedWindow() : null;
  const opts = {
    type: 'warning',
    buttons: ['Deny', 'Allow once'],
    defaultId: 0,
    cancelId: 0,
    noLink: true,
    title: title || 'Fonix needs your approval',
    message,
    detail: String(detail || '').slice(0, 1500),
  };
  const result = win ? await dialog.showMessageBox(win, opts) : await dialog.showMessageBox(opts);
  return result.response === 1;
}

// ── Network ───────────────────────────────────────────────────────────────
function isPrivateHost(hostname) {
  const h = hostname.replace(/^\[|\]$/g, '').toLowerCase();
  if (h === 'localhost' || h.endsWith('.localhost') || h.endsWith('.local') || h.endsWith('.internal')) return true;
  if (h.includes(':')) {
    if (h === '::1' || h === '::' || h.startsWith('fe80:') || h.startsWith('fc') || h.startsWith('fd')) return true;
    // IPv4-mapped (::ffff:7f00:1 or ::ffff:127.0.0.1): judge the embedded IPv4.
    const mapped = h.match(/^::ffff:(?:(\d+\.\d+\.\d+\.\d+)|([0-9a-f]{1,4}):([0-9a-f]{1,4}))$/);
    if (mapped) {
      if (mapped[1]) return isPrivateHost(mapped[1]);
      const hi = parseInt(mapped[2], 16), lo = parseInt(mapped[3], 16);
      return isPrivateHost(`${hi >> 8}.${hi & 255}.${lo >> 8}.${lo & 255}`);
    }
    return false;
  }
  const m = h.match(/^(\d+)\.(\d+)\.(\d+)\.(\d+)$/);
  if (m) {
    const [a, b] = [Number(m[1]), Number(m[2])];
    return a === 0 || a === 10 || a === 127 || (a === 169 && b === 254) ||
      (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168) || (a === 100 && b >= 64 && b <= 127);
  }
  return false;
}

/** http-fetch is for public web resources: no loopback / LAN / metadata hosts. */
function assertPublicHttpUrl(raw) {
  const s = asString(raw, 'url', { max: 4096 });
  let u;
  try { u = new URL(s); } catch { throw fail('Invalid URL'); }
  if (u.protocol !== 'http:' && u.protocol !== 'https:') throw fail('Only http(s) URLs are allowed');
  if (isPrivateHost(u.hostname)) throw fail('Requests to local or private network addresses are blocked');
  return u.toString();
}

module.exports = {
  MAX_COMMAND, MAX_CONTENT,
  fail, asObject, asString, isInside, realResolve,
  assertFsAllowed, isDangerousCommand, classifyOpenTarget,
  confirmAction, isPrivateHost, assertPublicHttpUrl,
};
