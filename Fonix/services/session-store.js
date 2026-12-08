'use strict';

// ─────────────────────────────────────────────────────────────────────────────
// Session file (device token + user) for the desktop app.
//
// The token is a privileged credential: it authenticates every Worker call as
// the signed-in account. It used to be plain JSON on disk; key-store now wraps
// it with Windows DPAPI (same envelope as provider API keys), so only the same
// Windows user can read it.
//
// Older builds wrote `supabase-session.json` as plain JSON. read() migrates it
// once: the encrypted copy is written first, the old file is removed only
// after that succeeds, so nobody is signed out by the migration.
// ─────────────────────────────────────────────────────────────────────────────

const fs = require('fs');
const path = require('path');
const defaultStore = require('./key-store');

const SESSION_FILE = 'fonix-session.json';
const LEGACY_SESSION_FILE = 'supabase-session.json';

/**
 * @param {object} opts
 * @param {string} opts.userDataDir
 * @param {object} [opts.store] key-store-like (`readObject`, `writeObject`) - injectable for tests
 */
function createSessionStore({ userDataDir, store = defaultStore } = {}) {
  if (!userDataDir) throw new Error('createSessionStore: userDataDir is required');
  const filePath = path.join(userDataDir, SESSION_FILE);
  const legacyPath = path.join(userDataDir, LEGACY_SESSION_FILE);

  const readFile = (file) => {
    try {
      const value = store.readObject(file);
      return value && typeof value === 'object' && !Array.isArray(value) ? value : null;
    } catch {
      return null;
    }
  };

  function write(value) {
    if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('A session must be an object');
    fs.mkdirSync(path.dirname(filePath), { recursive: true });
    store.writeObject(filePath, value);
    return true;
  }

  /** Current session, or null. A legacy plain file is migrated on first read. */
  function read() {
    const current = readFile(filePath);
    if (current) return current;
    const legacy = readFile(legacyPath);
    if (!legacy) return null;
    try {
      write(legacy);
    } catch {
      return legacy; // still usable this run; migration retried next time
    }
    try { fs.rmSync(legacyPath, { force: true }); } catch { /* retried next launch */ }
    return legacy;
  }

  function clear() {
    for (const file of [filePath, legacyPath]) {
      try { fs.rmSync(file, { force: true }); } catch { /* best effort */ }
    }
  }

  /** Modification time of the session file, or null. Lets callers avoid re-reading on every use. */
  function mtime() {
    try { return fs.statSync(filePath).mtimeMs; } catch { return null; }
  }

  return { filePath, legacyPath, read, write, clear, mtime };
}

module.exports = { createSessionStore, SESSION_FILE, LEGACY_SESSION_FILE };
