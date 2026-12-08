const { contextBridge, ipcRenderer, webFrame } = require('electron');

// ── SECURITY: renderer -> main ka darwaza ab allowlisted hai ────────────────
//
// Pehle `invoke(channel)` har channel ko seedha main process tak pohncha deta
// tha. Renderer mein Node integration bhi ON tha. Yani page ke JS mein ek bug
// (koi injected HTML, koi ghalat link) = user ke PC par poora control.
//
// Ab:
//   1. Renderer mein Node nahi (main.js: nodeIntegration false, sandbox default).
//   2. Sirf neeche wale channels invoke/send ho sakte hain — wohi jo main
//      process asal mein handle karta hai. Anjaan channel par saaf error
//      (wohi shakl jo Electron "No handler registered" par deta hai), taake
//      purane call-sites ka catch waise hi chale.
//
// Ye list HAATH SE MAT LIKHO. `npm run ipc:allowlist` electron/ ko scan kar ke
// (ipcMain.handle / ipcMain.on / refuseKeyWrite) block dobara banata hai, aur
// `npm run ipc:check` batata hai ke renderer koi aisa channel to nahi bula
// raha jo list mein nahi. Build (build-production.js) check khud chalata hai.
//
// Renderer -> main ke `on()` (main -> renderer events) par pehra nahi hai:
// sunna koi ikhtiyar nahi deta.

// @generated-ipc-allowlist:start
const INVOKE_CHANNELS = new Set([
    'access-check',
    'access-get-envelope',
    'auth-delete',
    'auth-get-profile',
    'auth-get-stored',
    'auth-logout-device',
    'auth-save',
    'auth-start-callback-server',
    'auth-stop-callback-server',
    'awareness:configure',
    'awareness:log',
    'awareness:screenshot',
    'awareness:snapshot',
    'check-for-updates',
    'clear-history',
    'clipboard-read',
    'clipboard-write',
    'close-info-panel',
    'close-window',
    'computer:configure',
    'computer:result',
    'computer:run',
    'computer:status',
    'computer:stop',
    'desktop-get-active-window',
    'desktop-get-screen-size',
    'desktop-list-windows',
    'desktop-mouse-click',
    'desktop-mouse-drag',
    'desktop-mouse-move',
    'desktop-mouse-toggle',
    'desktop-open-application',
    'desktop-screenshot',
    'desktop-scroll',
    'download-update',
    'facelock:change-pin',
    'facelock:disable',
    'facelock:enroll',
    'facelock:lock-now',
    'facelock:status',
    'facelock:verify-face',
    'facelock:verify-pin',
    'fetch-dashboard-data',
    'file-memory:agent',
    'file-memory:card',
    'file-memory:delete',
    'file-memory:grep',
    'file-memory:list',
    'file-memory:open-folder',
    'file-memory:read',
    'file-memory:save',
    'file-memory:status',
    'file-memory:tool',
    'found-us:config',
    'found-us:save',
    'gesture:get-state',
    'gesture:hud',
    'gesture:hud-init',
    'gesture:set-prefs',
    'gesture:start',
    'gesture:stop',
    'get-app-version',
    'get-auto-update-enabled',
    'get-custom-models',
    'get-detailed-system-info',
    'get-documents-path',
    'get-gemini-token',
    'get-gemini-token-backup',
    'get-groq-token',
    'get-grok-token',
    'get-info-panel-data',
    'get-notes-path',
    'get-nvidia-token',
    'get-openai-token',
    'get-openrouter-models',
    'get-openrouter-token',
    'get-prefer-direct-gemini',
    'get-processes',
    'get-stonic-data-path',
    'get-stored-user',
    'get-sub-agent-config',
    'get-voice-assistant-mode',
    'get-voice-provider',
    'get-wake-word-enabled',
    'http-fetch',
    'initialize-vault',
    'install-update',
    'keyboard-press',
    'keyboard-type',
    'kill-process',
    'license-passed',
    'license-activate',
    'license-status',
    'neon:ai-chat',
    'neon:ai-models',
    'neon:auth-config',
    'neon:auth-session',
    'neon:auth-verify',
    'neon:db-health',
    'neon:function-call',
    'neon:realtime-seal',
    'neon:status',
    'remote-control-start',
    'remote-control-status',
    'remote-control-stop',
    'load-chats',
    'load-contacts',
    'load-dashboard-settings',
    'load-history',
    'load-history-settings',
    'load-imported-folders',
    'load-memories',
    'load-notes',
    'load-tasks',
    'load-user-profile',
    'mcp-add',
    'mcp-list',
    'mcp-remove',
    'mcp-test',
    'media:control',
    'media:play',
    'memory:append-turns',
    'memory:backup',
    'memory:character-event',
    'memory:character-events',
    'memory:context',
    'memory:detail',
    'memory:due',
    'memory:export',
    'memory:follow-up',
    'memory:forget',
    'memory:forget-query',
    'memory:intention-add',
    'memory:intention-resolve',
    'memory:intentions',
    'memory:list',
    'memory:llm-ready',
    'memory:llm-reply',
    'memory:pin',
    'memory:recall',
    'memory:recall-finish',
    'memory:recall-pack',
    'memory:recall-usage',
    'memory:remember',
    'memory:session-ended',
    'memory:session-turns',
    'memory:sessions',
    'memory:set-busy',
    'memory:set-digest',
    'memory:set-paused',
    'memory:status',
    'memory:update',
    'minimize-window',
    'onboarding:machine-scan',
    'onboarding:step',
    'open-external-link',
    'open-info-panel',
    'open-neural-browser',
    'open-vault-folder',
    'payment-claim-status',
    'payment-claim-submit',
    'pick-and-read-files',
    'pick-folder',
    'plan-menu',
    'play-youtube-video',
    'polar-checkout',
    'presence:command',
    'presence:frame',
    'presence:get-state',
    'presence:go-desktop',
    'presence:hit',
    'presence:host-ready',
    'presence:open-main',
    'presence:overlay-ready',
    'presence:set-prefs',
    'presence:snapshot',
    'presence:wallpaper-ready',
    'ptt:get-state',
    'ptt:recording',
    'ptt:set-prefs',
    'read-bootstrap-files',
    'read-file-content',
    'register-vertex-token',
    'report-character',
    'routines:add',
    'routines:get-quiet-hours',
    'routines:list',
    'routines:remove',
    'routines:run-now',
    'routines:set-quiet-hours',
    'routines:update',
    'save-auto-update-enabled',
    'save-chats',
    'save-contacts',
    'save-custom-models',
    'save-dashboard-settings',
    'save-gemini-token',
    'save-gemini-token-backup',
    'save-groq-token',
    'save-grok-token',
    'save-history',
    'save-history-settings',
    'save-image',
    'save-imported-folders',
    'save-lead',
    'save-memories',
    'save-notes',
    'save-nvidia-token',
    'save-openai-token',
    'save-openrouter-token',
    'save-prefer-direct-gemini',
    'save-sub-agent-config',
    'save-tasks',
    'save-user-profile',
    'save-voice-assistant-mode',
    'save-voice-provider',
    'search-files-content',
    'send-notification',
    'set-wake-word-enabled',
    'set-wake-word-name',
    'skills-delete',
    'skills-get-all',
    'skills-load-content',
    'skills-open-folder',
    'skills-save',
    'skills-toggle',
    'startup:get-launch',
    'startup:get-state',
    'startup:set-enabled',
    'startup:used',
    'subagents:cancel',
    'subagents:create',
    'subagents:delete',
    'subagents:list',
    'subagents:result',
    'subagents:run',
    'subagents:update',
    'stonic-cloud-device-key-clear',
    'stonic-cloud-device-key-get',
    'stonic-cloud-device-key-save',
    'stonic-cloud-supabase-config',
    'stonic-cloud-token',
    'subscription-portal',
    'support-contact',
    'system-cancel-command',
    'system-exec-command',
    'system-fs-op',
    'system-open',
    'tutorial-video:info',
    'tutorial-video:open-external',
    'visual-hub-capture',
    'visual-hub-capture-page',
    'visual-memory:face-enroll',
    'visual-memory:face-forget',
    'visual-memory:face-identify',
    'visual-memory:face-photo',
    'visual-memory:face-rename',
    'visual-memory:face-status',
    'visual-memory:forget',
    'visual-memory:open',
    'visual-memory:photos',
    'visual-memory:save',
    'visual-memory:status',
    'visual-memory:thumb',
    'visual-memory:update',
    'voice-beta:check-provider',
    'voice-beta:forget-session',
    'voice-beta:get-config',
    'voice-beta:hangup',
    'voice-beta:leave',
    'voice-beta:reminders',
    'voice-beta:save-config',
    'voice-beta:soul-stop',
    'voice-beta:soul-think',
    'voice-beta:stage-files',
    'voice-beta:start',
    'voice-beta:status',
    'voice-beta:visual-run',
    'voice-beta:visual-stop',
    'voice-beta:visual-warm',
    'voice-beta:web-search',
    'voice-beta:work-close',
    'voice-beta:work-idle',
    'voice-beta:work-status',
    'voice-beta:work-stop',
    'voice-beta:work-task',
    'voice-beta:work-warm',
    'voice-beta:world-run',
    'voice-beta:world-stop',
    'weather:get',
    'web-search',
    'window-control',
    'world-feed:get',
    'world-feed:open',
    'write-bootstrap-file',
]);
// @generated-ipc-allowlist:end

// Optional boot-time IPC tracing (STONIC_IPC_TRACE=1). Writes channel names and
// small argument/result summaries to a JSONL file so the main-process side can
// be matched to what the UI actually asks for.
const IPC_TRACE = (() => {
    try { return process.env.STONIC_IPC_TRACE === '1'; } catch { return false; }
})();
const trace = (phase, channel) => {
    if (!IPC_TRACE) return;
    try {
        ipcRenderer.send('__stonic-ipc-trace', {
            at: new Date().toISOString(),
            phase,
            channel: String(channel),
        });
    } catch { /* tracing must never break the app */ }
};

const isAllowed = (channel) => typeof channel === 'string' && INVOKE_CHANNELS.has(channel);
const blocked = (kind, channel) => {
    const err = new Error(`No handler registered for '${String(channel)}' (blocked by preload allowlist, ${kind})`);
    console.warn('[Fonix][ipc]', err.message);
    return err;
};

contextBridge.exposeInMainWorld('electronAPI', {
    // ... existing apis ...
    onUpdateLog: (callback) => ipcRenderer.on('update-log', (_event, value) => callback(value)),
    // ... existing apis ...
    setZoomFactor: (factor) => webFrame.setZoomFactor(factor),
    getZoomFactor: () => webFrame.getZoomFactor(),
    // Start with Windows: ye window PC start par chupchaap uthi (main.js RENDERER_QUIET_ARG).
    // Sync chahiye — boot ki awaaz pehle hi render par bajti hai. Baad ki halat 'startup:launch' event se.
    launch: { quiet: (() => { try { return process.argv.includes('--stonic-quiet-launch'); } catch { return false; } })() },
    invoke: (channel, ...args) => {
        if (!isAllowed(channel)) {
            trace('blocked', channel);
            return Promise.reject(blocked('invoke', channel));
        }
        trace('call', channel);
        return ipcRenderer.invoke(channel, ...args).then(
            (result) => {
                trace('ok', channel);
                return result;
            },
            (error) => {
                trace('error', channel);
                throw error;
            }
        );
    },
    send: (channel, ...args) => {
        if (isAllowed(channel)) ipcRenderer.send(channel, ...args);
        else blocked('send', channel);
    },
    on: (channel, callback) => {
        if (typeof channel !== 'string' || typeof callback !== 'function') return () => {};
        const subscription = (_event, ...args) => callback(...args);
        ipcRenderer.on(channel, subscription);
        return () => ipcRenderer.removeListener(channel, subscription);
    },
    // Auto-update APIs
    onUpdateStatus: (callback) => {
        const subscription = (_event, data) => callback(data);
        ipcRenderer.on('update-status', subscription);
        return () => ipcRenderer.removeListener('update-status', subscription);
    },
    installUpdate: () => ipcRenderer.invoke('install-update'),
    checkForUpdates: () => ipcRenderer.invoke('check-for-updates'),
});
// Compat bridge for Stonic shell
try {
  contextBridge.exposeInMainWorld('stonic', {
    getHistory: () => ipcRenderer.invoke('stonic:get-history'),
  });
} catch (_) {}
