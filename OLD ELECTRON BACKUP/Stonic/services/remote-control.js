'use strict';

// Phone -> PC remote control, relayed through Supabase Realtime (broadcast) on the
// signed-in user's own private channel `remote-<userId>` (the same channel the
// Settings -> Fonix Remote screen uses; access is limited to that account by the
// policies in supabase/remote-link.sql). Listens only while the user is signed in;
// every new phone must be approved on the PC, and a session stops after IDLE_MS
// without commands. Event name `rc` is separate from the call/presence events.

const { ipcMain, BrowserWindow, nativeImage } = require('electron');
const WebSocket = require('ws');

const SUPABASE_REF = 'iwtlrnphymficpicjohl';
const SUPABASE_KEY = 'sb_publishable_pv-bSSzJIZ2z805mzgDivg_oJb49Bai';
const WS_URL = `wss://${SUPABASE_REF}.supabase.co/realtime/v1/websocket?apikey=${SUPABASE_KEY}&vsn=1.0.0`;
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

function send(frame) {
  if (state && state.ws && state.ws.readyState === WebSocket.OPEN) state.ws.send(JSON.stringify(frame));
}

function emit(obj) {
  if (!state) return;
  send({
    topic: state.topic, event: 'broadcast', ref: String(++state.ref),
    payload: { type: 'broadcast', event: 'rc', payload: obj },
  });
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
  try { s.ws.close(); } catch { /* already closed */ }
}

function userIdFromToken(token) {
  try { return JSON.parse(Buffer.from(token.split('.')[1], 'base64url').toString('utf8')).sub || null; } catch { return null; }
}

async function start(getWindow) {
  if (state) return true;
  const sess = getSession ? await getSession() : null;
  const token = sess && sess.access_token;
  const uid = token && userIdFromToken(token);
  if (!uid) return false;
  const topic = 'realtime:remote-' + uid;
  const ws = new WebSocket(WS_URL);
  state = { ws, topic, ref: 1, approved: false, asking: false, watching: false, lastSeen: Date.now() };
  const mine = state;
  ws.on('open', () => {
    send({
      topic, event: 'phx_join', ref: '1', join_ref: '1',
      payload: { access_token: token, config: { broadcast: { self: false, ack: false }, presence: { key: '' }, private: true } },
    });
    mine.hb = setInterval(() => send({ topic: 'phoenix', event: 'heartbeat', payload: {}, ref: String(++mine.ref) }), 25000);
    mine.idle = setInterval(() => { if (Date.now() - mine.lastSeen > IDLE_MS) stop(); }, 60000);
    mine.frameTimer = setInterval(() => { if (mine.watching) sendFrame(); }, 1000);
  });
  ws.on('message', (raw) => {
    try {
      const f = JSON.parse(raw.toString());
      if (f.event === 'broadcast' && f.payload && f.payload.event === 'rc' && f.payload.payload) {
        onMessage(f.payload.payload, getWindow);
      }
    } catch { /* ignore malformed frames */ }
  });
  ws.on('close', () => { if (state === mine) stop(); });
  ws.on('error', (e) => console.warn('[Remote] socket error:', e && e.message));
  return true;
}

function registerRemoteControlHandlers({ getMainWindow, getSession: gs } = {}) {
  getSession = gs;
  // Keep a listener up while signed in; stop() clears it and the next tick reconnects.
  autoTimer = setInterval(() => { if (!state) start(getMainWindow).catch(() => {}); }, 30000);
  setTimeout(() => start(getMainWindow).catch(() => {}), 8000);
  ipcMain.handle('remote-control-start', async () => ({ success: await start(getMainWindow) }));
  ipcMain.handle('remote-control-stop', async () => { stop(); return { success: true }; });
  ipcMain.handle('remote-control-status', async () => ({
    success: true, active: !!state, approved: !!(state && state.approved),
  }));
}

module.exports = { registerRemoteControlHandlers, stopRemoteControl: () => { clearInterval(autoTimer); stop(); } };
