const { registerSkillsHandlers } = require('./skills-handlers');
const { registerSystemHandlers } = require('./system-handlers');
const { registerWhatsAppHandlers } = require('./whatsapp-handlers');
const { registerDesktopHandlers } = require('../../services/desktop-manager');
const { registerComputerHandlers } = require('./computer-handlers');
const { registerAwarenessHandlers } = require('./awareness-handlers');
const { registerMemoryHandlers } = require('./memory-handlers');
const { registerFaceLockHandlers } = require('./facelock-handlers');
const { registerOnboardingHandlers } = require('./onboarding-handlers');
const { registerVoiceBetaHandlers } = require('./voice-beta-handlers');
const { registerFileMemoryHandlers } = require('./file-memory-handlers');
const { registerVisualMemoryHandlers } = require('./visual-memory-handlers');
const { registerWorldFeedHandlers } = require('./world-feed-handlers');
const { registerWeatherHandlers } = require('./weather-handlers');
const { registerTutorialHandlers } = require('./tutorial-handlers');
const { registerRemoteControlHandlers } = require('../../services/remote-control');
const { registerSubagentHandlers } = require('./subagent-handlers');
const { registerRoutineHandlers } = require('./routine-handlers');
const { registerNeonHandlers } = require('./neon-handlers');

// Shared state for cross-module access (set by main.js after window creation)
let _mainWindow = null;
let _computerManager = null;
let _awarenessManager = null;
let _memoryService = null;
let _faceLockManager = null;
let _voiceBetaManager = null;
let _fileMemoryService = null;
let _visualMemoryService = null;
let _subagentManager = null;
let _routineEngine = null;

function registerDomainHandlers({ getMediaDir } = {}) {
  registerSystemHandlers();
  registerSkillsHandlers();
  registerWhatsAppHandlers();
  registerDesktopHandlers();
  // Computer use (Agent S3 sidecar). Managers getter se aate hain, seedhi value
  // se nahi: ye handlers window banne se PEHLE register hote hain, aur managers
  // us waqt mojood hi nahi hote — main.js unhe baad mein set karta hai.
  registerComputerHandlers({
    getComputerManager: () => _computerManager,
  });
  // Awareness (Proactive Presence ki aankhein). Getter, same reason as above.
  registerAwarenessHandlers({
    getAwarenessManager: () => _awarenessManager,
  });
  // Memory Core (Stonic ki apni yaadash). Getter, same reason as above.
  registerMemoryHandlers({
    getMemoryService: () => _memoryService,
  });
  // Face Lock (Settings → Profile ka taala). Getter, same reason as above.
  registerFaceLockHandlers({
    getFaceLockManager: () => _faceLockManager,
  });
  // Onboarding ka system scan (is machine ke asli haqaiq, sirf screen ke liye).
  registerOnboardingHandlers();
  // Media (media:play / media:control): user ke apne browser mein gaana/video.
  try {
    require('../../services/media-browser').createMediaBrowser({
      isFaceLocked: () => Boolean(_faceLockManager && _faceLockManager.isLocked && _faceLockManager.isLocked()),
    }).register();
  } catch (err) { console.warn('[ipc] media-browser not registered:', err && err.message); }
  // Fonix Voice (Beta): doosra, alag voice assistant — user ki apni API keys par.
  // Getter, same reason as above.
  registerVoiceBetaHandlers({
    getVoiceBetaManager: () => _voiceBetaManager,
  });
  // Nayi yaadash — ek folder (%APPDATA%\Fonix\Memory). Getter, same reason as above.
  registerFileMemoryHandlers({
    getFileMemoryService: () => _fileMemoryService,
  });
  // Tasveer wali yaadein + chehre ki pehchan (sab isi PC par). Getter, same reason as above.
  registerVisualMemoryHandlers({
    getVisualMemoryService: () => _visualMemoryService,
    getMainWindow: () => _mainWindow,
  });
  // World Feed: apni khabrein (khule zariye se), main process mein cache.
  registerWorldFeedHandlers();
  // Mausam ("Around you"): MET Norway, main process mein cache.
  registerWeatherHandlers();
  // Settings → Tutorials: app ke saath aane wali videos (bahar ke player mein kholna).
  registerTutorialHandlers({ getMediaDir });
  // Phone -> PC remote control (relay disabled until the Neon relay ships, off by default).
  registerRemoteControlHandlers({ getMainWindow: () => _mainWindow, getSession: () => require('./app-handlers').ensureFreshSession() });
  // Agent Town: subagent profiles + runs, user ki apni keys par.
  registerSubagentHandlers({ getSubagentManager: () => _subagentManager });
  // Neon backend: Postgres, Auth, AI Gateway, Functions, Realtime.
  registerNeonHandlers();
  // Routines: schedule store + quiet hours. Getter, same reason as above.
  registerRoutineHandlers({
    getRoutineEngine: () => _routineEngine,
    emit: (payload) => {
      try {
        if (_mainWindow && !_mainWindow.isDestroyed()) _mainWindow.webContents.send('routines:event', payload);
      } catch { /* window ja chuki */ }
    },
  });
}

function setMainWindow(win) { _mainWindow = win; }
function getMainWindow() { return _mainWindow; }
function getComputerManager() { return _computerManager; }
function setComputerManager(mgr) { _computerManager = mgr; }
function getAwarenessManager() { return _awarenessManager; }
function setAwarenessManager(mgr) { _awarenessManager = mgr; }
function getMemoryService() { return _memoryService; }
function setMemoryService(svc) { _memoryService = svc; }
function getFaceLockManager() { return _faceLockManager; }
function setFaceLockManager(mgr) { _faceLockManager = mgr; }
function getVoiceBetaManager() { return _voiceBetaManager; }
function setVoiceBetaManager(mgr) { _voiceBetaManager = mgr; }
function getFileMemoryService() { return _fileMemoryService; }
function setFileMemoryService(svc) { _fileMemoryService = svc; }
function getVisualMemoryService() { return _visualMemoryService; }
function setVisualMemoryService(svc) { _visualMemoryService = svc; }
function getSubagentManager() { return _subagentManager; }
function setSubagentManager(mgr) { _subagentManager = mgr; }
function getRoutineEngine() { return _routineEngine; }
function setRoutineEngine(engine) { _routineEngine = engine; }

module.exports = {
  registerDomainHandlers,
  setMainWindow,
  getMainWindow,
  getComputerManager,
  setComputerManager,
  getAwarenessManager,
  setAwarenessManager,
  getMemoryService,
  setMemoryService,
  getFaceLockManager,
  setFaceLockManager,
  getVoiceBetaManager,
  setVoiceBetaManager,
  getFileMemoryService,
  setFileMemoryService,
  getVisualMemoryService,
  setVisualMemoryService,
  getSubagentManager,
  setSubagentManager,
  getRoutineEngine,
  setRoutineEngine,
};
