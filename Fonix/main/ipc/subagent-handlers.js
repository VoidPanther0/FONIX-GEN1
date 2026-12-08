'use strict';

let registered = false;

function registerSubagentHandlers(options) {
  if (registered) return;
  const opts = options && typeof options === 'object' ? options : {};
  const getSubagentManager = typeof opts.getSubagentManager === 'function' ? opts.getSubagentManager : null;
  if (!getSubagentManager) {
    throw new Error('registerSubagentHandlers requires getSubagentManager');
  }

  const { ipcMain } = require('electron');

  const wrap = (handler) => async (event, ...args) => {
    try {
      const manager = getSubagentManager();
      if (!manager) return { ok: false, error: 'subagent_manager_unavailable' };
      const result = await handler(manager, event, ...args);
      return { ok: true, result };
    } catch (err) {
      const message = err && err.message ? String(err.message) : String(err);
      return { ok: false, error: message };
    }
  };

  ipcMain.handle('subagents:list', wrap((manager) => manager.list()));
  ipcMain.handle('subagents:run', wrap((manager, _event, payload) => manager.run(payload || {})));
  ipcMain.handle('subagents:cancel', wrap((manager, _event, runId) => ({ cancelled: Boolean(manager.cancel(runId)) })));
  ipcMain.handle('subagents:update', wrap((manager, _event, payload) => {
    const p = payload && typeof payload === 'object' ? payload : {};
    return manager.updateProfile(p.agentId, p.patch);
  }));
  ipcMain.handle('subagents:create', wrap((manager, _event, payload) => {
    const p = payload && typeof payload === 'object' ? payload : {};
    return manager.createProfile(p);
  }));
  ipcMain.handle('subagents:delete', wrap((manager, _event, agentId) => manager.deleteProfile(agentId)));
  ipcMain.handle('subagents:result', wrap((manager, _event, runId) => manager.result(runId)));

  registered = true;
}

module.exports = { registerSubagentHandlers };
