'use strict';

// IPC surface for the Neon backend (Fonix/services/neon).
//
// Every channel returns { ok, data? , error? } so the renderer never sees a
// raw exception or a secret. Channel list (also in preload.js allowlist):
//
//   neon:status          → which services are configured
//   neon:db-health       → current_database(), version, time
//   neon:auth-config     → Auth base URL + JWKS URL (no secrets)
//   neon:auth-session    → session for a bearer token (null when signed out)
//   neon:auth-verify     → verified JWT claims
//   neon:ai-models       → live gateway model catalog
//   neon:ai-chat         → chat completion through the AI Gateway
//   neon:function-call   → call a deployed Neon Function by slug
//   neon:realtime-seal   → sealed live query for the renderer

const { ipcMain } = require('electron');
const neon = require('../../services/neon');

function errorMessage(error) {
  return String((error && error.message) || error || 'unknown error').slice(0, 300);
}

function handler(fn) {
  return async (_event, ...args) => {
    try {
      return { ok: true, data: await fn(...args) };
    } catch (error) {
      return { ok: false, error: errorMessage(error), status: (error && error.status) || null };
    }
  };
}

function registerNeonHandlers() {
  ipcMain.handle('neon:status', handler(() => neon.status()));
  ipcMain.handle('neon:db-health', handler(() => neon.postgres.health()));
  ipcMain.handle('neon:auth-config', handler(() => neon.auth.authConfig()));
  ipcMain.handle('neon:auth-session', handler((token) => neon.auth.getSession(token)));
  ipcMain.handle('neon:auth-verify', handler((token) => neon.auth.verifyToken(token)));
  ipcMain.handle('neon:ai-models', handler(() => neon.ai.listModels()));
  ipcMain.handle('neon:ai-chat', handler((args) => neon.ai.chat(args || {})));
  ipcMain.handle('neon:function-call', handler((args) => {
    const input = args || {};
    return neon.functions.call(input.slug, input);
  }));
  ipcMain.handle('neon:realtime-seal', handler(async (args) => {
    const input = args || {};
    const sealed = await neon.realtime.seal(input.sql, input.params);
    return { sealed, url: neon.config.realtimeUrl() };
  }));
}

module.exports = { registerNeonHandlers };
