'use strict';

// Phone -> PC remote control.
//
// The relay used to run on Supabase Realtime (broadcast on the user's private
// `remote-<userId>` channel). That backend is retired, so the transport is
// disabled: the approval, command and screen-frame logic below is kept intact
// for the Neon-backed relay (/api/remote/*) when it ships. Until then start()
// returns false and Settings shows the feature as unavailable. Event name `rc`
// stays separate from the call/presence events.

const { ipcMain, BrowserWindow, nativeImage } = require('electron');

const IDLE_MS = 30 * 60 * 1000;
const FRAME_WIDTH = 800;

const ALLOWED_KEYS = new Set([
  'enter', 'escape', 'tab', 'backspace', 'delete', 'space', 'up', 'down', 'left', 'right',
  'home', 'end', 'pageup', 'pagedown', 'f5', 'audio_vol_up', 'audio_vol_down', 'audio_mute',
  'audio_play', 'audio_next', 'audio_prev',
]);
const ALLOWED_MODS = new Set(['control', 'shift', 'alt', 'command']);

let state = null; // { ws, topic, ref, hb, idle, approved, watching, frameTimer }
let getSession = null;
let autoTimer = null;
// "Stop" in Settings must stay stopped: without this the 30 s reconnect timer
// opened the socket again right after the user switched remote control off.
let stoppedByUser = false;

function send(frame) {
  // Transport disabled until the Neon relay ships; frames are dropped.
  void frame;
}

function emit(obj) {
  // Transport disabled until the Neon relay ships.
  void obj;
}


const esc = (t) => String(t).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

// Approval prompt in Stonic's dark look (frameless window, no app code exposed to the page).
function askApproval(parent, device) {
  return new Promise((resolve) => {
    const html = `<!doctype html><meta charset="utf-8"><style>
      *{box-sizing:border-box}body{margin:0;height:100vh;display:flex;align-items:center;justify-content:center;background:#0b0d11;color:#fff;font-family:'Segoe UI',system-ui,sans-serif;-webkit-user-select:none}
      .card{width:100%;height:100%;padding:26px;border:1px solid rgba(255,255,255,.1);background:radial-gradient(120% 80% at 50% 0%,#161a22 0%,#0b0d11 70%);display:flex;flex-direction:column}
      .tag{font-size:10px;letter-spacing:.18em;color:rgba(255,255,255,.4);font-weight:700}
      h1{font-size:19px;margin:10px 0 6px}p{margin:0;font-size:13px;color:rgba(255,255,255,.6);line-height:1.5}
      .dev{margin:16px 0;padding:10px 12px;border-radius:12px;background:rgba(255,255,255,.05);border:1px solid rgba(255,255,255,.08);font-size:12px;color:rgba(255,255,255,.75);word-break:break-word}
      .row{margin-top:auto;display:flex;gap:10px}a{flex:1;text-align:center;padding:12px;border-radius:12px;font-size:14px;font-weight:700;text-decoration:none}
      .deny{background:rgba(255,255,255,.06);color:#fff;border:1px solid rgba(255,255,255,.1)}.ok{background:#fff;color:#000}
    </style><div class="card"><div class="tag">FONIX REMOTE</div><h1>A phone wants to control this PC</h1>
    <p>It can see your screen and use the mouse and keyboard. Allow only if this is your phone.</p>
    <div class="dev">${esc(device)}</div>
    <div class="row"><a class="deny" href="stonic-remote://deny">Deny</a><a class="ok" href="stonic-remote://allow">Allow</a></div></div>`;
    const win = new BrowserWindow({
      width: 400, height: 330, frame: false, resizable: false, minimizable: false, maximizable: false,
      alwaysOnTop: true, skipTaskbar: true, show: false, backgroundColor: '#0b0d11',
      parent: parent || undefined, webPreferences: { sandbox: true, contextIsolation: true, nodeIntegration: false },
    });
    let done = false;
    const finish = (v) => { if (done) return; done = true; clearTimeout(t); resolve(v); if (!win.isDestroyed()) win.destroy(); };
    const t = setTimeout(() => finish(false), 60000);
    const nav = (e, url) => { if (url.startsWith('stonic-remote://')) { e.preventDefault(); finish(url.endsWith('allow')); } else e.preventDefault(); };
    win.webContents.on('will-navigate', nav);
    win.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
    win.on('closed', () => finish(false));
    win.once('ready-to-show', () => { win.show(); win.focus(); });
    win.loadURL('data:text/html;charset=utf-8,' + encodeURIComponent(html));
  });
}

function robot() { return require('@jitsi/robotjs'); }

async function sendFrame() {
  if (!state || !state.approved) return;
  try {
    const shot = await require('screenshot-desktop')({ format: 'png' });
    let img = nativeImage.createFromBuffer(shot);
    const { width, height } = img.getSize();
    if (width > FRAME_WIDTH) img = img.resize({ width: FRAME_WIDTH });
    emit({ t: 'frame', w: width, h: height, img: img.toJPEG(45).toString('base64') });
  } catch (e) {
    console.warn('[Remote] frame failed:', e && e.message);
  }
}

function num01(v) { const n = Number(v); return Number.isFinite(n) ? Math.min(1, Math.max(0, n)) : 0; }

function handleCommand(m) {
  const r = robot();
  const s = r.getScreenSize();
  switch (m.t) {
    case 'move': r.moveMouse(Math.round(num01(m.x) * (s.width - 1)), Math.round(num01(m.y) * (s.height - 1))); break;
    case 'click':
      r.moveMouse(Math.round(num01(m.x) * (s.width - 1)), Math.round(num01(m.y) * (s.height - 1)));
      r.mouseClick(m.button === 'right' ? 'right' : 'left', !!m.double);
      break;
    case 'scroll': r.scrollMouse(0, Math.max(-20, Math.min(20, Math.round(Number(m.dy) || 0)))); break;
    case 'type': if (typeof m.text === 'string' && m.text.length <= 500) r.typeString(m.text); break;
    case 'key': {
      const k = String(m.key || '').toLowerCase();
      const mods = (Array.isArray(m.mods) ? m.mods : []).map(String).filter((x) => ALLOWED_MODS.has(x));
      if (ALLOWED_KEYS.has(k) || /^[a-z0-9]$/.test(k)) r.keyTap(k, mods);
      break;
    }
    case 'watch': state.watching = !!m.on; if (m.on) sendFrame(); break;
    default: break;
  }
}

async function onMessage(m, getWindow) {
  if (!state) return;
  state.lastSeen = Date.now();
  if (m.t === 'hello') {
    if (state.approved) { emit({ t: 'ready' }); return; }
    if (state.asking) return;
    state.asking = true;
    const allowed = await askApproval(getWindow && getWindow(), String(m.name || 'unknown').slice(0, 60));
    if (!state) return;
    state.asking = false;
    state.approved = allowed;
    emit({ t: state.approved ? 'ready' : 'denied' });
    if (!state.approved) { const w = state; setTimeout(() => { if (state === w) stop(); }, 1500); }
    return;
  }
  if (!state.approved) return;
  if (m.t === 'bye') { stop(); return; }
  try { handleCommand(m); } catch (e) { console.warn('[Remote] command failed:', e && e.message); }
}

function stop() {
  if (!state) return;
  const s = state;
  state = null;
  clearInterval(s.hb); clearInterval(s.idle); clearInterval(s.frameTimer);
}

async function start(getWindow) {
  if (state) return true;
  if (stoppedByUser) return false;
  const sess = getSession ? await getSession() : null;
  if (!sess || !sess.access_token) return false;
  // The Neon-backed relay (/api/remote/*) is not implemented yet: stay off
  // instead of connecting to the retired Supabase Realtime endpoint.
  void getWindow;
  return false;
}

function registerRemoteControlHandlers({ getMainWindow, getSession: gs } = {}) {
  getSession = gs;
  // The relay used to be Supabase Realtime. cloud-config.js is retired, so
  // supabaseRealtimeUrl() is '' and start() cannot connect: do not keep a
  // useless reconnect timer running. A Worker/Neon Realtime relay is Phase 1
  // remaining work (see roadmap.md).
  if (supabaseRealtimeUrl()) {
    // Keep a listener up while signed in; stop() clears it and the next tick reconnects.
    autoTimer = setInterval(() => { if (!state) start(getMainWindow).catch(() => {}); }, 30000);
    setTimeout(() => start(getMainWindow).catch(() => {}), 8000);
  }
  ipcMain.handle('remote-control-start', async () => {
    stoppedByUser = false;
    return { success: await start(getMainWindow) };
  });
  ipcMain.handle('remote-control-stop', async () => { stoppedByUser = true; stop(); return { success: true }; });
  ipcMain.handle('remote-control-status', async () => ({
    success: true, active: !!state, approved: !!(state && state.approved), enabled: !stoppedByUser,
  }));
}

module.exports = { registerRemoteControlHandlers, stopRemoteControl: () => { clearInterval(autoTimer); stop(); } };
