// Fonix: window.electronAPI compatibility layer on top of Tauri (replaces Stonic/preload.js).
// The React UI keeps calling the same API; calls go to the Rust `ipc_invoke` command.
(function () {
  if (window.electronAPI) return;
  var T = window.__TAURI__;
  var core = function () { return window.__TAURI_INTERNALS__; };
  var zoom = 1;
  var errOf = function (e) { return e instanceof Error ? e : new Error(String(e)); };

  window.electronAPI = {
    launch: { quiet: !!window.__FONIX_QUIET__ },
    invoke: function (channel) {
      var args = Array.prototype.slice.call(arguments, 1);
      return core().invoke('ipc_invoke', { channel: channel, args: args }).catch(function (e) { throw errOf(e); });
    },
    send: function (channel) {
      var args = Array.prototype.slice.call(arguments, 1);
      core().invoke('ipc_send', { channel: channel, args: args }).catch(function () {});
    },
    on: function (channel, callback) {
      if (typeof channel !== 'string' || typeof callback !== 'function') return function () {};
      var un = null, dead = false;
      T.event.listen(channel, function (ev) {
        var p = ev.payload;
        if (Array.isArray(p)) callback.apply(null, p); else callback(p);
      }).then(function (f) { if (dead) f(); else un = f; });
      return function () { dead = true; if (un) un(); };
    },
    onUpdateLog: function (cb) { return window.electronAPI.on('update-log', cb); },
    onUpdateStatus: function (cb) { return window.electronAPI.on('update-status', cb); },
    installUpdate: function () { return window.electronAPI.invoke('install-update'); },
    checkForUpdates: function () { return window.electronAPI.invoke('check-for-updates'); },
    setZoomFactor: function (f) { zoom = f; window.electronAPI.invoke('zoom:set', f).catch(function () {}); },
    getZoomFactor: function () { return zoom; },
  };
  window.stonic = { getHistory: function () { return window.electronAPI.invoke('stonic:get-history'); } };

  // Frameless window: honour CSS `-webkit-app-region: drag` like Electron did.
  function region(el) {
    for (; el && el.nodeType === 1; el = el.parentElement) {
      var r = getComputedStyle(el).getPropertyValue('-webkit-app-region') || el.style.webkitAppRegion;
      if (r === 'drag' || r === 'no-drag') return r;
    }
    return '';
  }
  document.addEventListener('mousedown', function (e) {
    if (e.button !== 0 || region(e.target) !== 'drag') return;
    var w = core().invoke;
    if (e.detail === 2) w('plugin:window|toggle_maximize'); else w('plugin:window|start_dragging');
  }, true);

  // Renderer errors go to the Rust log (the UI has no visible console in a
  // release webview, and a silent boot failure is the hardest bug to see).
  function report(kind, detail) {
    try {
      window.electronAPI.send('ui-error', {
        kind: kind,
        message: String((detail && detail.message) || detail || '').slice(0, 500),
        stack: String((detail && detail.stack) || '').slice(0, 2000),
        at: Date.now(),
      });
    } catch (_) {}
  }
  window.addEventListener('error', function (e) { report('error', e.error || e.message); });
  window.addEventListener('unhandledrejection', function (e) { report('rejection', e.reason); });
})();
