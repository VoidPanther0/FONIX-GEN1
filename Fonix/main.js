const { app, BrowserWindow, ipcMain, nativeImage, clipboard, powerMonitor, Tray, Menu, protocol, net, shell } = require('electron');
const path = require('path');

// Local dev secrets: the root .env is git-ignored. Account, licence and update
// traffic goes through the Fonix website Worker backed by Neon (see
// services/local-api.js and services/neon/).
try { require('dotenv').config({ path: path.join(__dirname, '..', '.env'), quiet: true }); } catch { /* optional */ }

const http = require('http');
const fs = require('fs');
const { fileURLToPath } = require('url');
const os = require('os');

const { ensureStonicDirectories } = require('./main/bootstrap/stonic-bootstrap');
const { migrateFonixData } = require('./main/bootstrap/fonix-migrate');

// Fonix rebrand: pin userData to %APPDATA%/Fonix_Gen1 and copy old Stonic data once (before app ready).
app.setName('Fonix');
migrateFonixData(app);
const {
  registerDomainHandlers,
  setMainWindow,
  setComputerManager,
  setAwarenessManager,
  setMemoryService,
  setFaceLockManager,
  setVoiceBetaManager,
  setFileMemoryService,
  setVisualMemoryService,
  setSubagentManager,
  setRoutineEngine,
} = require('./main/ipc/index');
const { registerAppHandlers } = require('./main/ipc/app-handlers');
const { createStaticHandler, registerMediaScheme, registerMediaProtocol } = require('./services/static-server');
const { createLocalApi } = require('./services/local-api');
const { ComputerManager } = require('./services/computer-manager');
const { ComputerOverlay } = require('./services/computer-overlay');
const { shouldBlockFrameNavigation, installIpcSenderGuard } = require('./services/frame-guard');
const { AwarenessManager } = require('./services/awareness-manager');
const { FaceLockManager } = require('./services/facelock-manager');
const { MemoryService } = require('./services/memory/service');
const { FileMemoryService, memoryRootFor } = require('./services/file-memory/service');
const { VisualMemoryService } = require('./services/visual-memory/service');
const { facesRootFor } = require('./services/visual-memory/faces');
const { VoiceBetaManager } = require('./services/voice-beta-manager');
const { createSubagentManager } = require('./services/subagents');
const { createRoutineEngine } = require('./services/routines');
const { PushToTalk } = require('./services/push-to-talk');
const { LaunchAtLogin, RENDERER_QUIET_ARG, isQuietLaunch } = require('./services/launch-at-login');
const { DesktopPresence } = require('./services/desktop-presence');
const { GestureControl } = require('./services/gesture-control');
const { WakeWordService } = require('./services/wake-word');
const { setupStagedUpdater, recoverAfterBoot } = require('./services/staged-updater');
const keyStore = require('./services/key-store');
const telemetry = require('./services/telemetry');
const voiceRuntime = require('./services/voice-runtime');
const neon = require('./services/neon');
const { createPaths } = require('./main/shared/paths');
const { createSessionStore } = require('./services/session-store');

// Renderer build and its media live outside each other (same layout as the
// packaged app): the UI is loaded over a local HTTP server, not file://, so
// root-relative assets like /audio/button.wav and /mediapipe/... resolve.
// UI folder: STONIC_UI_DIR override, else the freshly built React UI (Desktop UI/dist), else the original bundle.
const UI_DIR = (() => {
  const fs0 = require('fs');
  const cands = [process.env.STONIC_UI_DIR, path.join(__dirname, 'Desktop UI', 'dist'), path.join(__dirname, 'Desktop UI (old bundle)')];
  return cands.find((d) => d && fs0.existsSync(path.join(d, 'index.html'))) || cands[2];
})();
// Packaged: electron-builder extraResources puts videos in <install>/resources/videos
// (outside app.asar, so shell.openPath and Range streaming see real files).
const MEDIA_DIR = app.isPackaged
  ? path.join(process.resourcesPath, 'videos')
  : path.join(__dirname, '..', 'resources', 'videos');
const UI_PORT = 45678;
registerMediaScheme(protocol); // must run before app 'ready'

// The boot sound plays before the user has clicked anything. Chromium's
// default autoplay policy blocks that first Audio.play() with a DOMException,
// which is why the app opened silently.
app.commandLine.appendSwitch('autoplay-policy', 'no-user-gesture-required');

// Sirf EK Stonic chale: login par Run entry + shortcut + dobara click se pehle
// 6 copies khul jati thin (har ek apna voice engine aur port 45678 maangti).
// Dusri copy foran band; pehli wali ko bata deti hai (second-instance).
const gotSingleInstanceLock = app.requestSingleInstanceLock();
if (!gotSingleInstanceLock) {
  app.quit();
} else {
  app.on('second-instance', (_event, argv) => {
    // fonix://auth?... (Google sign-in coming back from the browser) always wins over quiet launch.
    if (handleDeepLinkArgs(argv)) return;
    // Login wali launch (--stonic-startup) chupchaap rahe; user ka click window dikhaye.
    if (isQuietLaunch(argv)) return;
    showMainWindow();
  });
  // macOS delivers custom-protocol URLs here instead of argv.
  app.on('open-url', (event, url) => { event.preventDefault(); handleDeepLink(url); });
}

// fonix:// links: the website hands the finished Google sign-in back to the app this way.
// Windows: the registry entry points at this executable, and browsers name the "Open ...?" prompt after
// that executable's file description. Installed build = "Fonix" (package.json build.protocols + productName);
// dev run (npm start) = electron.exe, so the prompt says "Electron" there. That cannot be changed from code.
try {
  if (!gotSingleInstanceLock) {
    // second copy is quitting: leave the registration alone
  } else if (process.defaultApp && process.argv[1]) {
    app.setAsDefaultProtocolClient('fonix', process.execPath, [path.resolve(process.argv[1])]);
  } else {
    app.setAsDefaultProtocolClient('fonix');
  }
} catch (err) { console.warn('[Main] fonix:// protocol registration failed:', err && err.message); }

function findDeepLink(argv) {
  return (argv || []).find((a) => typeof a === 'string' && /^fonix:\/\//i.test(a)) || '';
}

/** Hand a fonix:// URL to the auth code, then bring the window forward. Returns true if argv held one. */
function handleDeepLinkArgs(argv) {
  const link = findDeepLink(argv);
  if (!link) return false;
  handleDeepLink(link);
  return true;
}

function handleDeepLink(url) {
  const run = () => {
    Promise.resolve(require('./main/ipc/app-handlers').handleAuthDeepLink(url))
      .then((r) => { if (r && r.handled && r.success) showMainWindow(); })
      .catch((err) => console.warn('[Main] fonix:// handler failed:', err && err.message));
  };
  if (app.isReady()) run(); else app.once('ready', run);
}

let tray = null;
let mainWindow = null;
// X dabane par app background (tray) mein jati hai; sach mein band sirf
// requestQuit() se hoti hai — aur Face Lock chalu ho to pehchan ke baad hi.
let quitApproved = false;
let quitPending = false;

let uiServer = null;
let uiPort = UI_PORT;
// Every IPC channel registered after this point only answers the app's own UI frame.
installIpcSenderGuard(ipcMain, () => uiPort, () => path.join(UI_DIR, 'index.html'));
let managers = null;
let ptt = null;
let startup = null;
let presence = null;
let gesture = null;
let wakeWord = null;
let stagedUpdater = null;

// Start with Windows (quiet start): Windows login ne `--stonic-startup` ke saath
// chalaya. Pehli renderer load tak quiet rehta hai; `startup:used` ke baad
// (reload / dobara window) aam launch.
const QUIET_LAUNCH = isQuietLaunch(process.argv, {
  simulate: process.env.STONIC_SIMULATE_STARTUP,
});
let quietUsed = false;

function getMediaDir() {
  return MEDIA_DIR;
}

/**
 * Is waqt signed-in account ka id (`''` = koi nahi).
 *
 * Session `fonix-session.json` mein DPAPI-encrypted hoti hai (session-store.js).
 * mtime badalne par hi dobara parhte hain, taake har memory call disk na chhue.
 * Sign out par file hat jati hai → agla call khud `''` de deta hai.
 */
function createOwnerProvider(userDataDir) {
  const sessionStore = createSessionStore({ userDataDir });
  let stamp = null;
  let owner = '';

  return () => {
    const mtime = sessionStore.mtime();
    if (mtime === null) {
      stamp = null;
      owner = '';
      return owner;
    }
    if (stamp === mtime) return owner;
    try {
      const parsed = sessionStore.read();
      owner = String((parsed && parsed.user && parsed.user.id) || '');
      stamp = sessionStore.mtime() ?? mtime;
    } catch {
      // Adhoori / na khulne wali file — agli call phir koshish kare.
      stamp = null;
      owner = '';
    }
    return owner;
  };
}

/** Key file se sirf asal key (`{saved,value}` nahi). Kuch bhi ghalat ho to null. */
function readKeyValue(filePath, fields) {
  try {
    const stored = keyStore.readKey(filePath, fields);
    return stored && stored.value ? stored.value : null;
  } catch {
    return null;
  }
}

/**
 * Saare long-lived managers ek jagah.
 *
 * Pehle main.js sirf handlers register karta tha — MemoryService,
 * VoiceBetaManager waghera bante hi nahi thay, is liye Memory page
 * "not_initialised" aur Fonix Voice "not_ready" par ruk jate thay.
 */
function createManagers() {
  const userDataDir = app.getPath('userData');
  const appDataDir = app.getPath('appData');
  const documentsDir = app.getPath('documents');
  const paths = createPaths(app);
  const ownerProvider = createOwnerProvider(userDataDir);
  const hasStoredSession = () => Boolean(ownerProvider());

  const computerManager = new ComputerManager({ prewarm: false });
  // Lifetime BYOK: OpenRouter key main process mein rehti hai; renderer sirf
  // mode "byok" maangta hai.
  computerManager.setByokProvider({
    allowed: hasStoredSession,
    getKey: () => readKeyValue(paths.getOpenRouterKeyPath(), ['apiKey']),
  });

  const awarenessManager = new AwarenessManager({ userDataDir });
  const faceLockManager = new FaceLockManager({
    userDataDir,
    store: keyStore,
    now: Date.now,
    platform: process.platform,
  });
  try { faceLockManager.attachPowerMonitor(powerMonitor); } catch { /* optional */ }

  // Purani Memory Core (SQLite): <userData>/memory/<account>/memory.db
  const memoryService = new MemoryService({
    rootDir: path.join(userDataDir, 'memory-core'),
    ownerProvider,
    enabled: true,
  });

  // Nayi yaadash (files): %APPDATA%\Fonix\Memory\<account> — generation se azaad.
  // legacy: pehli dafa purani SQLite / MEMORY.md / memories.json se muntaqli.
  const fileMemoryService = new FileMemoryService({
    rootDir: memoryRootFor(appDataDir),
    ownerProvider,
    enabled: true,
    legacy: {
      memoryRoot: path.join(userDataDir, 'memory-core'),
      bootstrapMemory: path.join(documentsDir, 'Fonix Data', 'MEMORY.md'),
      memoriesJson: path.join(userDataDir, 'memories.json'),
      legacyHermesDir: process.env.LOCALAPPDATA
        ? path.join(process.env.LOCALAPPDATA, 'hermes')
        : null,
    },
  });

  const visualMemoryService = new VisualMemoryService({
    fileMemory: fileMemoryService,
    facesRoot: facesRootFor(appDataDir),
    ownerProvider,
    nativeImage,
    clipboard,
  });

  const voiceBetaManager = new VoiceBetaManager({
    userDataDir,
    // AI Engine (Settings) wali Gemini key pehle, warna Voice Beta ki apni purani key.
    getAppGeminiKey: () => readKeyValue(paths.getSecretKeyPath(), ['apiKey', 'geminiApiKey', 'geminiKey', 'key']),
    getAppOpenRouterKey: () => readKeyValue(paths.getOpenRouterKeyPath(), ['apiKey', 'key']),
    getAppGrokKey: () => readKeyValue(paths.getGrokKeyPath(), ['apiKey', 'key']),
    getAppGroqKey: () => readKeyValue(paths.getGroqKeyPath(), ['apiKey', 'key']),
    getAppNvidiaKey: () => readKeyValue(paths.getNvidiaKeyPath(), ['apiKey', 'key']),
    // Access gate: signed-in account. Cloud billing is not part of this local
    // build, is liye signed-in user apni keys (BYOK) par chalta hai.
    isAllowed: hasStoredSession,
    describeRuntime: voiceRuntime.describeRuntime,
    getCloudState: () => ({ signedIn: hasStoredSession(), active: false }),
    getCloudAccess: async () => ({ ok: false, code: 'cloud_unavailable' }),
    recordRun: (run) => {
      try { telemetry.recordRun(run); } catch { /* telemetry app ko na giraye */ }
    },
  });

  // Voice engine ko wohi yaadash ka folder mile jo Memory page dikha raha hai.
  voiceBetaManager.setFileMemory(fileMemoryService);

  // Subagents (Agent Town): user ki apni provider keys par independent workers.
  // Voice engine se alag — koi Python sidecar nahi, seedhe Node fetch.
  const subagentManager = createSubagentManager({
    dataDir: userDataDir,
    // A new install starts with an empty team: the user adds their own agents.
    defaultProfiles: [],
    getKeys: () => ({
      gemini: readKeyValue(paths.getSecretKeyPath(), ['apiKey', 'geminiApiKey', 'geminiKey', 'key']),
      openrouter: readKeyValue(paths.getOpenRouterKeyPath(), ['apiKey', 'key']),
      openai: readKeyValue(paths.getOpenAIKeyPath(), ['apiKey', 'key']),
      groq: readKeyValue(paths.getGroqKeyPath(), ['apiKey', 'key']),
      grok: readKeyValue(paths.getGrokKeyPath(), ['apiKey', 'key']),
      nvidia: readKeyValue(paths.getNvidiaKeyPath(), ['apiKey', 'key']),
    }),
    emit: (event) => {
      try {
        const win = mainWindow && !mainWindow.isDestroyed() ? mainWindow : null;
        if (win) win.webContents.send('subagent:event', event);
      } catch { /* renderer ja raha hai */ }
    },
    log: (msg) => console.log('[Subagents]', msg),
  });

  // Routines: when + what (a reminder, an instruction, a background task).
  // The scheduler lives here; the UI only reads and writes it via routines:*.
  const emitRoutine = (payload) => {
    try {
      const win = mainWindow && !mainWindow.isDestroyed() ? mainWindow : null;
      if (win) win.webContents.send('routines:event', payload);
    } catch { /* renderer ja raha hai */ }
  };
  const resolveAgent = (name) => {
    let profiles = [];
    try { profiles = subagentManager.list().profiles || []; } catch { profiles = []; }
    const wanted = String(name || '').trim().toLowerCase();
    const match =
      profiles.find((p) => String(p.id).toLowerCase() === wanted) ||
      profiles.find((p) => String(p.role || '').toLowerCase() === wanted) ||
      profiles.find((p) => p.enabled);
    return match ? match.id : null;
  };
  let routineEngine = null;
  routineEngine = createRoutineEngine({
    filePath: path.join(userDataDir, 'routines.json'),
    host: {
      ready: () => {
        const ok = voiceBetaManager.state === 'ready';
        if (ok && routineEngine) routineEngine.sessionStarted(true);
        return ok;
      },
      idleSeconds: () => {
        try { return powerMonitor.getSystemIdleTime(); } catch { return 0; }
      },
      say: (text) => {
        voiceBetaManager.cue(text)
          .then((res) => emitRoutine({ type: 'said', text: String(text || ''), delivered: Boolean(res && res.delivered) }))
          .catch(() => {});
      },
      prompt: (text) => {
        voiceBetaManager.cue(text).catch(() => {});
      },
      startTask: (text, agent) => {
        const agentId = resolveAgent(agent);
        if (!agentId) {
          console.warn('[Routines] no agent for', agent);
          emitRoutine({ type: 'task-failed', text: String(text || ''), error: 'no_agent' });
          return;
        }
        const res = subagentManager.run({ agentId, task: text });
        if (!res || !res.ok) {
          console.warn('[Routines] task not started:', res && res.error);
          emitRoutine({ type: 'task-failed', agentId, error: (res && res.error) || 'not_started' });
        } else {
          emitRoutine({ type: 'task-started', agentId, runId: res.run && res.run.id });
        }
      },
      builtin: (name) => {
        console.log('[Routines] builtin:', name);
        emitRoutine({ type: 'builtin', name: String(name || '') });
      },
      log: (text) => {
        console.log('[Routines]', text);
        emitRoutine({ type: 'log', text: String(text || '') });
      },
    },
    log: (text) => console.log('[Routines]', text),
  });

  return {
    userDataDir,
    appDataDir,
    computerManager,
    awarenessManager,
    faceLockManager,
    memoryService,
    fileMemoryService,
    visualMemoryService,
    voiceBetaManager,
    subagentManager,
    routineEngine,
  };
}

function isLocalRequestAllowed(req, port) {
  if (!port) return true;
  const hostOk = (value) => {
    try {
      const u = new URL(`http://${value}`);
      return (u.hostname === '127.0.0.1' || u.hostname === 'localhost') && Number(u.port) === Number(port);
    } catch { return false; }
  };
  if (!hostOk(String(req.headers.host || ''))) return false;
  const origin = req.headers.origin;
  if (origin && origin !== 'null') {
    try {
      const u = new URL(origin);
      if (u.protocol !== 'http:' || !hostOk(u.host)) return false;
    } catch { return false; }
  } else if (origin === 'null') return false;
  return true;
}

function startUiServer() {
  return new Promise((resolve, reject) => {
    const staticHandler = createStaticHandler({ distPath: UI_DIR, getMediaDir: () => MEDIA_DIR });
    const localApi = createLocalApi({ userDataDir: app.getPath('userData') });
    const server = http.createServer((req, res) => {
      // DNS-rebinding / cross-site guard: only loopback Host and Origin values
      // for THIS server's port are served. Anything else gets 403.
      if (!isLocalRequestAllowed(req, server.address() && server.address().port)) {
        res.writeHead(403, { 'Content-Type': 'text/plain', 'Cache-Control': 'no-store' });
        res.end('Forbidden');
        return;
      }
      res.setHeader('X-Content-Type-Options', 'nosniff');
      res.setHeader('Referrer-Policy', 'no-referrer');
      res.setHeader('Content-Security-Policy', "frame-ancestors 'none'");
      // Local API first (cloud routes, feedback, payment config); everything
      // else is the renderer bundle and its media.
      if (localApi(req, res)) return;
      staticHandler(req, res);
    });
    let settled = false;
    const ready = (port, message) => {
      if (settled) return;
      settled = true;
      uiServer = server;
      uiPort = port;
      console.log(message);
      resolve(port);
    };

    server.once('error', (error) => {
      if (error.code === 'EADDRINUSE') {
        // Another Fonix instance (or an old build) still owns the port.
        // A random free port keeps this instance usable.
        server.removeAllListeners('listening');
        server.listen(0, '127.0.0.1', () => {
          ready(
            server.address().port,
            `[UI] Port ${UI_PORT} busy — serving at http://127.0.0.1:${server.address().port}`
          );
        });
        return;
      }
      settled = true;
      reject(error);
    });

    server.listen(UI_PORT, '127.0.0.1', () => {
      ready(server.address().port, `[UI] Serving at http://127.0.0.1:${server.address().port}`);
    });
  });
}

function loadServicePage(win, query, label) {
  const suffix = typeof query === 'string' && query
    ? (query.startsWith('?') ? query : `?${query}`)
    : '';
  win.loadURL(`http://127.0.0.1:${uiPort}/${suffix}`).catch((error) => {
    console.warn(`[Main] ${label} page load failed:`, error && error.message);
  });
}

/** Bari window ko saamne lao (floating ka "open app", gesture summon, second launch). */
function showMainWindow() {
  if (presence) presence.setBackground(false);
  if (QUIET_LAUNCH && !quietUsed) {
    quietUsed = true;
    const win = mainWindow;
    if (win && !win.isDestroyed()) {
      try { win.webContents.send('startup:launch', { quiet: false }); } catch { /* window ja rahi hai */ }
    }
  }
  if (!mainWindow || mainWindow.isDestroyed()) {
    createWindow();
    return;
  }
  try {
    if (mainWindow.isMinimized()) mainWindow.restore();
    if (!mainWindow.isVisible()) mainWindow.show();
    if (process.platform === 'darwin') app.focus({ steal: true });
    else {
      const pinned = mainWindow.isAlwaysOnTop();
      mainWindow.setAlwaysOnTop(true);
      mainWindow.focus();
      if (!pinned) mainWindow.setAlwaysOnTop(false);
    }
    mainWindow.focus();
    mainWindow.moveTop();
  } catch (error) {
    console.warn('[Main] bari window khul nahi saki:', error && error.message);
  }
}

function createWindow() {
  // Start with Windows: pehli window chhupi uthti hai; floating hi Stonic ka
  // chehra hota hai. `startup:used` (ya floating se "open app") ke baad aam.
  const quiet = QUIET_LAUNCH && !quietUsed;
  mainWindow = new BrowserWindow({
    show: !quiet,
    width: 1280,
    height: 800,
    minWidth: 800,
    minHeight: 600,
    backgroundColor: '#0b0e14',
    titleBarStyle: 'hidden', // no native title bar / menu; keep Windows min/max/close
    titleBarOverlay: { color: '#00000000', symbolColor: '#cfd8e3', height: 40 },
    autoHideMenuBar: true,
    title: 'Fonix',
    icon: path.join(UI_DIR, 'logo.png'),
    webPreferences: {
      preload: path.join(__dirname, 'preload.js'),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
      webSecurity: true,
      allowRunningInsecureContent: false,
      devTools: !app.isPackaged, // production: DevTools band
      additionalArguments: quiet ? [RENDERER_QUIET_ARG] : [],
    },
  });

  mainWindow.setMenu(null); // no File/Edit/View/Window/Help bar
  mainWindow.on('page-title-updated', (e) => { e.preventDefault(); mainWindow.setTitle('Fonix'); }); // always Fonix, never the page <title>
  setMainWindow(mainWindow);

  // Navigation guard: window sirf apni local UI (127.0.0.1:uiPort) dikhaye.
  // Bahar ke http(s) links default browser mein, baqi sab band.
  const isAppUrl = (url) => {
    try {
      const u = new URL(url);
      return u.protocol === 'http:' && u.hostname === '127.0.0.1' && Number(u.port) === Number(uiPort);
    } catch { return false; }
  };
  // The file:// fallback is allowed only for our own packaged renderer entry.
  // Never trust an arbitrary local HTML file with access to the preload bridge.
  const isAppFileUrl = (url) => {
    try {
      const u = new URL(url);
      if (u.protocol !== 'file:') return false;
      const actual = path.resolve(fileURLToPath(u));
      const expected = path.resolve(path.join(UI_DIR, 'index.html'));
      return process.platform === 'win32'
        ? actual.toLowerCase() === expected.toLowerCase()
        : actual === expected;
    } catch { return false; }
  };
  mainWindow.webContents.setWindowOpenHandler(({ url }) => {
    try {
      const u = new URL(url);
      if (u.protocol === 'https:' || u.protocol === 'http:') shell.openExternal(url);
    } catch { /* bad URL: ignore */ }
    return { action: 'deny' };
  });
  mainWindow.webContents.on('will-navigate', (event, url) => {
    if (isAppUrl(url) || isAppFileUrl(url)) return;
    event.preventDefault();
    try {
      const u = new URL(url);
      if (u.protocol === 'https:') shell.openExternal(url);
    } catch { /* ignore */ }
  });

  if (app.isPackaged) {
    // Inspect / reload shortcuts production mein band.
    mainWindow.webContents.on('before-input-event', (event, input) => {
      if (input.type !== 'keyDown') return;
      const key = String(input.key || '').toLowerCase();
      const mod = input.control || input.meta;
      if (key === 'f12' || key === 'f5'
        || (mod && input.shift && (key === 'i' || key === 'j' || key === 'c'))
        || (mod && (key === 'r' || key === 'u'))) {
        event.preventDefault();
      }
    });
    mainWindow.webContents.on('devtools-opened', () => mainWindow.webContents.closeDevTools());
  }

  // Visual Hub ka designer page sandboxed srcdoc iframe mein chalta hai. Sandbox
  // location badalne se nahi rokta — woh pehra yahan hai (services/frame-guard.js).
  // App ke apne player (YouTube/TikTok) ke iframes mustasna hain.
  mainWindow.webContents.on('will-frame-navigate', (event) => {
    try {
      if (shouldBlockFrameNavigation(event)) event.preventDefault();
    } catch { /* pehra window ko kabhi na roke */ }
  });

  // Managers window ko baad mein dekhte hain (overlay, Face Lock, awareness
  // ki signals) — renderer load hone se pehle de dein.
  if (managers) {
    managers.computerManager.setWindow(mainWindow);
    managers.awarenessManager.setWindow(mainWindow);
    managers.faceLockManager.setWindow(mainWindow);
    managers.voiceBetaManager.setWindow(mainWindow);
  }
  if (ptt) ptt.setWindow(mainWindow);
  if (presence) presence.attachMainWindow(mainWindow);
  if (gesture) gesture.setWindow(mainWindow);
  if (quiet && presence) presence.setBackground(true);

  mainWindow.loadURL(`http://127.0.0.1:${uiPort}/`);

  mainWindow.on('show', () => {
    if (presence && !mainWindow.isMinimized()) presence.setBackground(false);
  });

  mainWindow.webContents.on('did-fail-load', (_event, errorCode, errorDescription, validatedURL) => {
    console.error(`Failed to load: ${validatedURL} - ${errorDescription} (${errorCode})`);
    if (validatedURL && validatedURL.startsWith('http://127.0.0.1')) {
      // Last resort if the local server died — the UI still opens, though
      // root-relative media URLs will not resolve under file://.
      mainWindow.loadFile(path.join(UI_DIR, 'index.html'));
    }
  });

  mainWindow.on('close', (event) => {
    if (quitApproved) return;
    event.preventDefault();
    hideToBackground();
  });

  mainWindow.on('closed', () => {
    if (ptt) ptt.setWindow(null);
    if (gesture) gesture.setWindow(null);
    setMainWindow(null);
    mainWindow = null;
  });

  return mainWindow;
}

// IPC tracing: preload forwards each renderer invoke here when
// STONIC_IPC_TRACE=1. The JSONL file makes it obvious which channels the UI
// really depends on (and with what payloads) without guessing from the bundle.
const IPC_TRACE_FILE = path.join(os.tmpdir(), 'stonic-ipc-trace.jsonl');
if (process.env.STONIC_IPC_TRACE === '1') {
  try { fs.writeFileSync(IPC_TRACE_FILE, ''); } catch { /* ignore */ }
  ipcMain.on('__stonic-ipc-trace', (_event, entry) => {
    try { fs.appendFileSync(IPC_TRACE_FILE, JSON.stringify(entry) + '\n'); } catch { /* ignore */ }
  });
}

/** Window band kiye bina background mein bhejo (floating Stonic chalta rahe). */
function hideToBackground() {
  try { if (mainWindow && !mainWindow.isDestroyed()) mainWindow.hide(); } catch { /* ignore */ }
  try { presence?.setBackground(true); } catch { /* ignore */ }
}

function approveQuit() {
  quitApproved = true;
  quitPending = false;
  app.quit();
}

/**
 * Stonic band karne ki har koshish (tray Quit, window X ke baad dobara quit,
 * Ctrl+Q) yahin se guzarti hai. Face Lock chalu ho to mainWindow par lock
 * screen aati hai aur sirf sahi chehra / PIN milne par app band hoti hai.
 */
function requestQuit() {
  if (quitApproved) return app.quit();
  const fl = managers && managers.faceLockManager;
  if (!fl || !fl.isEnabled()) return approveQuit();
  quitPending = true;
  fl.lock('quit-request');
  showMainWindow();
}

/** System tray (taskbar ke paas) icon: click = Stonic kholo, right-click = Open / Quit. */
function createTray() {
  if (tray) return;
  try {
    const iconPath = path.join(UI_DIR, 'logo.png');
    const image = nativeImage.createFromPath(iconPath).resize({ width: 16, height: 16 });
    tray = new Tray(image);
    tray.setToolTip('Fonix');
    tray.setContextMenu(Menu.buildFromTemplate([
      { label: 'Open Fonix', click: () => showMainWindow() },
      { type: 'separator' },
      { label: 'Quit Fonix', click: () => requestQuit('tray') },
    ]));
    tray.on('click', () => showMainWindow());
  } catch (error) {
    console.warn('[Main] Tray icon nahi ban saka:', error && error.message);
    tray = null;
  }
}

app.whenReady().then(async () => {
  if (!gotSingleInstanceLock) return; // dusri copy: app.quit() chal raha hai
  if (app.isPackaged) Menu.setApplicationMenu(null); // default menu (View > DevTools/Reload) band
  ensureStonicDirectories(app);
  try { registerMediaProtocol({ protocol, net, getMediaDir }); } catch (err) { console.warn('[Main] stonic-media protocol failed:', err && err.message); }
  try { await recoverAfterBoot(); } catch (err) { console.warn('[Main] staged-updater recover failed:', err && err.message); }

  // Managers pehle, phir handlers. Handlers lazy getters se managers parhte
  // hain, is liye tarteeb se farq nahi parta — magar Memory / Voice ko pehli
  // call par manager milna zaroori hai, warna wohi "not_initialised" / "not_ready".
  try {
    managers = createManagers();
    setComputerManager(managers.computerManager);
    setAwarenessManager(managers.awarenessManager);
    setMemoryService(managers.memoryService);
    setFaceLockManager(managers.faceLockManager);
    setVoiceBetaManager(managers.voiceBetaManager);
    setFileMemoryService(managers.fileMemoryService);
    setVisualMemoryService(managers.visualMemoryService);
    setSubagentManager(managers.subagentManager);
    setRoutineEngine(managers.routineEngine);

    // Screen-control overlay (blue border + cursor comet + HUD). Shared by the
    // computer agent and Voice Beta screen work; HUD stop routes back to both.
    try {
      const overlay = new ComputerOverlay({
        onStop: (taskId) => {
          try { managers.computerManager?.stop?.(taskId); } catch { /* ignore */ }
          try { managers.voiceBetaManager?.interruptWork?.(); } catch { /* ignore */ }
        },
      });
      managers.computerManager?.setOverlay?.(overlay);
      managers.voiceBetaManager?.setOverlay?.(overlay);
      managers.overlay = overlay;
    } catch (error) {
      console.warn('[Main] Could not start computer overlay:', error && error.message);
    }
  } catch (error) {
    console.error('[Main] Failed to initialise managers:', error);
  }

  try {
    registerDomainHandlers({ getMediaDir });
  } catch (error) {
    console.error('[Main] Failed to register domain handlers:', error);
  }

  // Neon backend (Postgres, Auth, AI Gateway, Functions, Realtime). Missing
  // vars simply leave a service off; the app keeps working with its old cloud.
  try {
    console.log('[Main] Neon services:', JSON.stringify(neon.status()));
    const selfTestMode = String(process.env.FONIX_NEON_SELF_TEST || '').trim();
    if (selfTestMode) {
      neon.selfTest({ log: console.log }).then(async (results) => {
        const failed = Object.entries(results).filter(([, result]) => !result.ok).map(([name]) => name);
        const summary = `[Main] Neon self-test done: ${failed.length ? `failed: ${failed.join(', ')}` : 'all ok'}`;
        console.log(summary);
        try {
          fs.writeFileSync(
            path.join(os.tmpdir(), 'fonix-neon-self-test.json'),
            JSON.stringify({ at: new Date().toISOString(), inApp: true, failed, results }, null, 2)
          );
        } catch { /* report only */ }
        if (selfTestMode === 'exit') {
          await neon.shutdown();
          app.exit(failed.length ? 1 : 0);
        }
      }).catch((error) => console.warn('[Main] Neon self-test crashed:', error && error.message));
    }
  } catch (error) {
    console.warn('[Main] Neon init failed:', error && error.message);
  }

  // Voice engine ko user ki skills (Settings → Skills) bhi do — wohi library
  // jo skills IPC handlers parhte hain.
  if (managers) {
    try {
      const { getSkillsLibrary } = require('./main/ipc/skills-handlers');
      managers.voiceBetaManager.setSkills(getSkillsLibrary());
    } catch (error) {
      console.warn('[Main] Could not wire skills into Fonix Voice:', error && error.message);
    }
  }

  // Account (Supabase email/password), local data stores and the small
  // utility handlers that the compiled main.jsc used to own.
  try {
    registerAppHandlers({ getMainWindow: () => mainWindow, getStagedUpdater: () => stagedUpdater });
  } catch (error) {
    console.error('[Main] Failed to register app handlers:', error);
  }

  try {
    stagedUpdater = setupStagedUpdater({
      getMainWindow: () => mainWindow,
      isAutoUpdateEnabled: () => {
        try {
          const p = path.join(app.getPath('userData'), 'auto_update.json');
          const data = JSON.parse(fs.readFileSync(p, 'utf8'));
          return data && data.enabled !== false;
        } catch { return true; }
      },
      teardown: async () => {
        try { ptt?.shutdown(); } catch { /* ignore */ }
        try { presence?.shutdown(); } catch { /* ignore */ }
        try { gesture?.shutdown(); } catch { /* ignore */ }
        try { wakeWord?.shutdown(); } catch { /* ignore */ }
        if (managers) {
          try { managers.overlay?.destroy?.(); } catch { /* ignore */ }
          try { managers.subagentManager?.shutdown?.(); } catch { /* ignore */ }
          try { managers.voiceBetaManager?.shutdown?.(); } catch { /* ignore */ }
          try { managers.fileMemoryService?.close?.(); } catch { /* ignore */ }
          try { managers.memoryService?.shutdown?.(); } catch { /* ignore */ }
          try { managers.computerManager?.shutdown?.(); } catch { /* ignore */ }
        }
      },
      quit: () => { try { approveQuit(); } catch { /* ignore */ } },
      fallback: (reason) => {
        console.warn('[Main] Staged updater handed over to fallback:', reason);
        try {
          const win = mainWindow && !mainWindow.isDestroyed() ? mainWindow : null;
          if (win) win.webContents.send('update-status', { status: 'not-available', reason: String(reason || 'fallback') });
        } catch { /* ignore */ }
      },
    });
  } catch (error) {
    console.error('[Main] Failed to initialize staged updater:', error);
    // Ensure IPC handlers exist even if staged updater failed to init.
    try {
      ipcMain.removeHandler('check-for-updates');
      ipcMain.handle('check-for-updates', async () => ({ status: 'not-available' }));
      ipcMain.removeHandler('install-update');
      ipcMain.handle('install-update', async () => ({ success: false, error: 'UPDATER_UNAVAILABLE' }));
    } catch { /* ignore */ }
  }

  // ── Settings services: push-to-talk, Start with Windows, desktop presence ──
  // The UI talks to these through the preload allowlist; keeping the real
  // services registered here is what makes the toggles actually stick.
  const userDataDir = app.getPath('userData');
  const isLocked = () => Boolean(managers && managers.faceLockManager && managers.faceLockManager.isLocked());

  try {
    ptt = new PushToTalk({ userDataDir, isLocked });
    ptt.registerIpc();
    // Voice engine asks this before every turn: 'ptt' = sirf shortcut par suno.
    if (managers) managers.voiceBetaManager.setListenMode(() => ptt.mode());
  } catch (error) {
    console.error('[Main] Failed to start push-to-talk:', error);
  }

  try {
    startup = new LaunchAtLogin({ app, userDataDir, isPackaged: app.isPackaged });
    startup.registerIpc(ipcMain);
  } catch (error) {
    console.error('[Main] Failed to start launch-at-login:', error);
  }

  // Quiet start: renderer ko batata hai ke ye Windows login wali launch hai.
  // Jab renderer tayyar ho (`startup:used`) to quiet daur khatam — aage window
  // aam tareeqe se khulti hai, boot sound / tour bhi.
  ipcMain.handle('startup:get-launch', () => ({
    success: true,
    quiet: QUIET_LAUNCH && !quietUsed,
  }));
  ipcMain.on('startup:used', (event) => {
    if (!QUIET_LAUNCH || quietUsed) return;
    if (!mainWindow || mainWindow.isDestroyed() || event.sender !== mainWindow.webContents) return;
    quietUsed = true;
    console.log('[Startup] Quiet start khatam (renderer tayyar).');
    try { event.sender.send('startup:launch', { quiet: false }); } catch { /* window ja rahi hai */ }
  });

  try {
    presence = new DesktopPresence({
      userDataDir,
      loadPage: loadServicePage,
      isLocked,
      openMain: showMainWindow,
    });
    presence.registerIpc();
    if (managers) presence.watchScreenAgent(managers.computerManager);
  } catch (error) {
    console.error('[Main] Failed to start desktop presence:', error);
  }

  try {
    gesture = new GestureControl({
      userDataDir,
      loadPage: loadServicePage,
      isLocked,
      onSummon: showMainWindow,
    });
    gesture.registerIpc();
  } catch (error) {
    console.error('[Main] Failed to start gesture control:', error);
  }

  try {
    wakeWord = new WakeWordService({
      userDataDir,
      getMainWindow: () => mainWindow,
    });
    wakeWord.registerIpc(ipcMain);
    wakeWord.sync();
  } catch (error) {
    console.error('[Main] Failed to start wake word service:', error);
  }

  // Face Lock laga: floating aur gesture turant ruk jayein (mic bhi PTT ke
  // isLocked se band rehta hai).
  if (managers) {
    try {
      managers.faceLockManager.onChange(({ type }) => {
        if (type === 'unlocked' && quitPending) { approveQuit(); return; }
        if (type !== 'locked') return;
        try { presence?.handleLock(); } catch { /* optional */ }
        try { gesture?.handleLock(); } catch { /* optional */ }
      });
    } catch { /* optional */ }
  }

  ipcMain.handle('close-window', async () => {
    if (mainWindow) mainWindow.close();
    return { success: true };
  });

  // Cloud sign-in and data now run through the Fonix website Worker backed by
  // Neon. The old renderer still asks for a Supabase config; answer honestly
  // (no URL, no key) so cloud features stay off and the app keeps working in
  // local / BYOK mode instead of talking to a retired project.
  const retiredCloudConfig = { success: false, configured: false, url: '', anonKey: '', error: 'cloud_moved_to_worker' };
  ipcMain.handle('stonic-cloud-supabase-config', async () => ({ ...retiredCloudConfig }));
  ipcMain.handle('maya-cloud-supabase-config', async () => ({ ...retiredCloudConfig }));

  try {
    await startUiServer();
  } catch (error) {
    console.error('[Main] Failed to start the UI server:', error);
  }

  createWindow();
  createTray();
  try { powerMonitor.on('shutdown', () => { quitApproved = true; }); } catch { /* optional */ }

  app.on('activate', () => {
    if (BrowserWindow.getAllWindows().length === 0) createWindow();
  });
});

app.on('before-quit', (event) => {
  if (!quitApproved) {
    const fl = managers && managers.faceLockManager;
    if (fl && fl.isEnabled()) { event.preventDefault(); requestQuit(); return; }
    quitApproved = true;
  }
  // Voice engine / SQLite / folder watcher sab saaf band hon, warna agla
  // launch "port busy" ya locked database par gir sakta hai.
  try { ptt?.shutdown(); } catch { /* already stopped */ }
  try { presence?.shutdown(); } catch { /* already stopped */ }
  try { gesture?.shutdown(); } catch { /* already stopped */ }
  try { wakeWord?.shutdown(); } catch { /* already stopped */ }
  try { require('./services/remote-control').stopRemoteControl(); } catch { /* already stopped */ }
  try { neon.shutdown().catch(() => {}); } catch { /* already stopped */ }
  if (managers) {
    try { managers.overlay?.destroy?.(); } catch { /* already stopped */ }
    try { managers.routineEngine?.shutdown?.(); } catch { /* already stopped */ }
    try { managers.subagentManager.shutdown(); } catch { /* already stopped */ }
    try { managers.voiceBetaManager.shutdown(); } catch { /* already stopped */ }
    try { managers.fileMemoryService.close(); } catch { /* already closed */ }
    try { managers.memoryService.shutdown(); } catch { /* already stopped */ }
    try { managers.computerManager.shutdown(); } catch { /* already stopped */ }
  }

  if (tray) {
    try { tray.destroy(); } catch { /* already gone */ }
    tray = null;
  }

  if (uiServer) {
    try { uiServer.close(); } catch { /* already closed */ }
    uiServer = null;
  }
});

// Window band hone par app tray mein chalti rehti hai (quit sirf requestQuit se).
app.on('window-all-closed', () => {});

// Windows band / log-off par Face Lock tang na kare.
app.on('session-end', () => { quitApproved = true; });

