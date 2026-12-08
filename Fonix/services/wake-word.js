// ═══════════════════════════════════════════════════════════════
//  Wake Word (background) — "Stonic" / character name suno
//
//  resources/wake_word_bg.py ko background Python process ki tarah chalata hai.
//  Process stdout par JSON lines bhejta hai; WAKE_WORD aane par renderer ko
//  `wake-word-detected` event milta hai.
//
//  UI toggle/naam app-handlers mein wake_word.json mein save hote hain; ye
//  service wahi file parhta hai aur enable/disable/name change par process ko
//  start/stop/restart karti hai.
// ═══════════════════════════════════════════════════════════════

'use strict';

const fs = require('fs');
const path = require('path');
const { spawn } = require('child_process');
const readline = require('readline');

const { resolveLaunch } = require('./voice-runtime');
const { pythonSpawnEnv } = require('./python-runtime');

const RESTART_DELAY_MS = 2500;
const MAX_RESTART_DELAY_MS = 30000;
const STOP_KILL_MS = 1500;

function asBool(value, fallback = false) {
  if (typeof value === 'boolean') return value;
  if (typeof value === 'number') return value !== 0;
  if (typeof value === 'string') {
    const v = value.trim().toLowerCase();
    if (['1', 'true', 'yes', 'on'].includes(v)) return true;
    if (['0', 'false', 'no', 'off'].includes(v)) return false;
  }
  return fallback;
}

function readJson(filePath, fallback) {
  try {
    return JSON.parse(fs.readFileSync(filePath, 'utf8'));
  } catch {
    return fallback;
  }
}

function writeJson(filePath, value) {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  fs.writeFileSync(filePath, JSON.stringify(value, null, 2), 'utf8');
}

function cleanName(value) {
  const raw = typeof value === 'string' ? value.trim() : '';
  if (!raw) return '';
  // wake_word_bg.py sirf pehla lafz leta hai; yahan bhi wahi rakho taake
  // file/argv dono ek jaisi hon.
  return raw.split(/\s+/)[0].slice(0, 40);
}

class WakeWordService {
  constructor({ userDataDir, getMainWindow } = {}) {
    this.userDataDir = userDataDir;
    this.getMainWindow = typeof getMainWindow === 'function' ? getMainWindow : () => null;
    this.file = path.join(userDataDir, 'wake_word.json');
    this.proc = null;
    this.rl = null;
    this.stderrRl = null;
    this.stopping = false;
    this.restartTimer = null;
    this.restartDelay = RESTART_DELAY_MS;
    this.lastStartAt = 0;
    this.lastError = '';
  }

  _state() {
    const data = readJson(this.file, {});
    return {
      enabled: asBool(data && data.enabled, false),
      name: cleanName(data && data.name),
    };
  }

  _save(patch) {
    const cur = readJson(this.file, {});
    const next = { ...(cur && typeof cur === 'object' ? cur : {}), ...patch, updatedAt: new Date().toISOString() };
    writeJson(this.file, next);
    return next;
  }

  getEnabled() {
    return this._state().enabled;
  }

  setEnabled(value) {
    const enabled = Boolean(value);
    this._save({ enabled });
    if (enabled) this.start();
    else this.stop();
    return enabled;
  }

  setName(value) {
    const name = cleanName(value);
    const before = this._state();
    // The UI re-sends the saved name at startup; restarting the Python
    // listener for an unchanged name only spawns a second process.
    if (before.name === name) return name;
    this._save({ name });
    if (before.enabled) this.restart('name-changed');
    return name;
  }

  _scriptPath() {
    const candidates = [
      process.resourcesPath ? path.join(process.resourcesPath, 'wake_word_bg.py') : null,
      path.join(__dirname, '..', '..', 'resources', 'wake_word_bg.py'),
    ];
    for (const p of candidates) {
      try { if (p && fs.existsSync(p)) return p; } catch { /* next */ }
    }
    return null;
  }

  _send(channel, payload) {
    const win = this.getMainWindow();
    if (!win || win.isDestroyed()) return;
    try { win.webContents.send(channel, payload); } catch { /* window closing */ }
  }

  _emitStatus(extra = {}) {
    const { enabled, name } = this._state();
    this._send('wake-word-status', {
      enabled,
      name,
      running: Boolean(this.proc),
      error: this.lastError || '',
      ...extra,
    });
  }

  _handleLine(line) {
    const raw = String(line || '').trim();
    if (!raw) return;
    let msg;
    try { msg = JSON.parse(raw); } catch { return; }
    if (!msg || typeof msg !== 'object') return;

    if (msg.type === 'WAKE_WORD') {
      this.restartDelay = RESTART_DELAY_MS;
      this.lastError = '';
      const payload = {
        type: 'WAKE_WORD',
        text: typeof msg.text === 'string' ? msg.text : '',
        command: typeof msg.command === 'string' ? msg.command : '',
        at: Date.now(),
      };
      console.log('[WakeWord] detected:', payload.text);
      this._send('wake-word-detected', payload);
      return;
    }

    if (msg.type === 'ERROR') {
      const err = typeof msg.msg === 'string' ? msg.msg : 'Unknown wake word error';
      this.lastError = err;
      console.warn('[WakeWord]', err);
      this._emitStatus();
      return;
    }

    if (msg.type === 'INFO') {
      const info = typeof msg.msg === 'string' ? msg.msg : '';
      if (info) console.log('[WakeWord]', info);
    }
  }

  start() {
    const { enabled, name } = this._state();
    if (!enabled) return { ok: false, reason: 'disabled' };
    if (this.proc) return { ok: true, reason: 'already-running' };

    const script = this._scriptPath();
    if (!script) {
      this.lastError = 'wake_word_bg.py not found';
      console.warn('[WakeWord]', this.lastError);
      this._emitStatus();
      return { ok: false, reason: 'script-missing' };
    }

    const launch = resolveLaunch();
    if (!launch || !launch.python) {
      this.lastError = launch?.problem || 'Python runtime not found for wake word';
      console.warn('[WakeWord]', this.lastError);
      this._emitStatus();
      return { ok: false, reason: 'python-missing' };
    }

    const args = [script];
    if (name) args.push('--name', name);

    const env = pythonSpawnEnv(process.env, launch);
    env.PYTHONIOENCODING = env.PYTHONIOENCODING || 'utf-8';
    env.PYTHONUTF8 = env.PYTHONUTF8 || '1';

    this.stopping = false;
    this.lastStartAt = Date.now();

    let child;
    try {
      child = spawn(launch.python, args, {
        cwd: path.dirname(script),
        env,
        stdio: ['ignore', 'pipe', 'pipe'],
        windowsHide: true,
      });
    } catch (err) {
      this.lastError = err && err.message ? err.message : String(err);
      console.warn('[WakeWord] spawn failed:', this.lastError);
      this._emitStatus();
      return { ok: false, reason: 'spawn-failed' };
    }

    this.proc = child;
    console.log('[WakeWord] started', { pid: child.pid, name: name || 'Fonix' });
    this._emitStatus();

    this.rl = readline.createInterface({ input: child.stdout });
    this.rl.on('line', (line) => this._handleLine(line));

    this.stderrRl = readline.createInterface({ input: child.stderr });
    this.stderrRl.on('line', (line) => {
      const text = String(line || '').trim();
      if (text) console.warn('[WakeWord:stderr]', text);
    });

    child.on('error', (err) => {
      this.lastError = err && err.message ? err.message : String(err);
      console.warn('[WakeWord] process error:', this.lastError);
    });

    child.on('exit', (code, signal) => {
      this._cleanupProcess();
      const wasStopping = this.stopping;
      this.stopping = false;
      console.log('[WakeWord] exited', { code, signal, wasStopping });
      this._emitStatus();
      if (wasStopping) return;
      if (!this._state().enabled) return;

      // Jaldi-jaldi crash ho raha ho to backoff, warna normal restart.
      const lived = Date.now() - this.lastStartAt;
      if (lived > 30000) this.restartDelay = RESTART_DELAY_MS;
      const delay = this.restartDelay;
      this.restartDelay = Math.min(MAX_RESTART_DELAY_MS, Math.round(this.restartDelay * 1.7));
      clearTimeout(this.restartTimer);
      this.restartTimer = setTimeout(() => {
        this.restartTimer = null;
        if (this._state().enabled && !this.proc) this.start();
      }, delay);
    });

    return { ok: true, reason: 'started' };
  }

  _cleanupProcess() {
    try { this.rl?.close(); } catch { /* ignore */ }
    try { this.stderrRl?.close(); } catch { /* ignore */ }
    this.rl = null;
    this.stderrRl = null;
    this.proc = null;
  }

  stop() {
    clearTimeout(this.restartTimer);
    this.restartTimer = null;
    const child = this.proc;
    if (!child) {
      this.stopping = false;
      this._emitStatus();
      return;
    }
    this.stopping = true;
    try { child.kill(); } catch { /* ignore */ }
    setTimeout(() => {
      if (child.exitCode == null) {
        try { child.kill('SIGKILL'); } catch { /* ignore */ }
      }
    }, STOP_KILL_MS).unref?.();
  }

  restart(reason = 'restart') {
    console.log('[WakeWord] restart:', reason);
    if (this.proc) {
      this.stopping = true;
      this.stop();
      // exit handler restart karega agar enabled hai; magar enabled hai to
      // hum turant dobara start bhi kar sakte hain jab process band ho jaye.
      // Simpler: stop set karega stopping=true, exit handler dekhega wasStopping.
      // Is liye restart ke liye stopping ko clear karke seedha start karna behtar.
      clearTimeout(this.restartTimer);
      this.restartTimer = setTimeout(() => {
        this.restartTimer = null;
        this.stopping = false;
        if (!this.proc && this._state().enabled) this.start();
      }, 350);
    } else {
      this.stopping = false;
      this.start();
    }
  }

  sync() {
    const { enabled } = this._state();
    if (enabled) this.start();
    else this.stop();
  }

  registerIpc(ipcMain) {
    if (!ipcMain || this._ipcRegistered) return;
    this._ipcRegistered = true;

    ipcMain.handle('get-wake-word-enabled', async () => this.getEnabled());
    ipcMain.handle('set-wake-word-enabled', async (_event, value) => {
      this.setEnabled(value);
      return true;
    });
    ipcMain.handle('set-wake-word-name', async (_event, value) => {
      this.setName(value);
      return true;
    });
  }

  shutdown() {
    this.stopping = true;
    clearTimeout(this.restartTimer);
    this.restartTimer = null;
    this.stop();
  }
}

module.exports = { WakeWordService };
