'use strict';

// IPC surface for the routines engine.
//
// The engine itself is owned by main.js and handed in through
// getRoutineEngine, so this module only translates renderer calls into engine
// methods and engine errors into readable results.
//
// Channels:
//   routines:list              -> engine.list()
//   routines:add               <- fields object
//   routines:update            <- id, fields object
//   routines:remove            <- id
//   routines:run-now           <- id
//   routines:set-quiet-hours   <- "HH:MM-HH:MM" (empty string turns it off)
//   routines:get-quiet-hours   -> engine.quietHours()
//
// Every handler answers { ok: true, result } or { ok: false, error }. When an
// `emit` function is given, changes and manual runs are also reported through
// it as { type: 'changed' | 'ran', ... } for the renderer to show.

const ROUTINES_EVENT_CHANNEL = 'routines:event';

let registered = false;

function registerRoutineHandlers(options) {
  if (registered) return;
  const opts = options && typeof options === 'object' ? options : {};
  const getRoutineEngine = typeof opts.getRoutineEngine === 'function' ? opts.getRoutineEngine : null;
  if (!getRoutineEngine) {
    throw new Error('registerRoutineHandlers requires getRoutineEngine');
  }
  const emit = typeof opts.emit === 'function' ? opts.emit : null;

  const { ipcMain } = require('electron');

  // An event listener must never break the call that produced the event.
  const notify = (payload) => {
    if (!emit) return;
    try {
      emit(payload);
    } catch {
      // best effort
    }
  };

  const wrap = (handler) => async (event, ...args) => {
    try {
      const engine = getRoutineEngine();
      if (!engine) return { ok: false, error: 'routine_engine_unavailable' };
      const result = await handler(engine, event, ...args);
      return { ok: true, result };
    } catch (err) {
      const message = err && err.message ? String(err.message) : String(err);
      return { ok: false, error: message };
    }
  };

  ipcMain.handle('routines:list', wrap((engine) => engine.list()));

  ipcMain.handle('routines:add', wrap((engine, _event, fields) => {
    const routine = engine.add(fields || {});
    notify({ type: 'changed', action: 'add', routine });
    return routine;
  }));

  ipcMain.handle('routines:update', wrap((engine, _event, id, fields) => {
    const routine = engine.update(id, fields || {});
    notify({ type: 'changed', action: 'update', routine });
    return routine;
  }));

  ipcMain.handle('routines:remove', wrap((engine, _event, id) => {
    const removed = engine.remove(id);
    if (removed) notify({ type: 'changed', action: 'remove', id });
    return removed;
  }));

  ipcMain.handle('routines:run-now', wrap((engine, _event, id) => {
    const result = engine.runNow(id);
    notify({ type: 'ran', routine: engine.get(id), result });
    return result;
  }));

  ipcMain.handle('routines:set-quiet-hours', wrap((engine, _event, between) => {
    const quietHours = engine.setQuietHours(between);
    notify({ type: 'changed', action: 'quiet-hours', quietHours });
    return quietHours;
  }));

  ipcMain.handle('routines:get-quiet-hours', wrap((engine) => engine.quietHours()));

  registered = true;
}

module.exports = { ROUTINES_EVENT_CHANNEL, registerRoutineHandlers };
