'use strict';
// Regression tests for the DPAPI-backed session file. Plain Node:
// `node Fonix/services/session-store.test.js`
//
// key-store falls back to plain JSON outside Electron, so the real DPAPI path
// cannot run here; a fake store verifies the encryption contract and migration.

const assert = require('assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { createSessionStore, SESSION_FILE, LEGACY_SESSION_FILE } = require('./session-store');

let passed = 0;
function test(name, fn) {
  try {
    fn();
    passed += 1;
    console.log(`ok - ${name}`);
  } catch (error) {
    console.error(`FAIL - ${name}: ${error.message}`);
    process.exitCode = 1;
  }
}

const dir = () => fs.mkdtempSync(path.join(os.tmpdir(), 'fonix-session-'));

/** In-memory key-store stand-in that records what was written where. */
function fakeStore(initial = {}) {
  const files = new Map(Object.entries(initial));
  return {
    files,
    readObject: (file) => (files.has(file) ? JSON.parse(files.get(file)) : null),
    writeObject: (file, value) => { files.set(file, JSON.stringify(value)); },
  };
}

const session = { access_token: 'fnxd_secret_token_value', user: { id: 'user-1' } };

test('a written session reads back through the store', () => {
  const store = fakeStore();
  const sessions = createSessionStore({ userDataDir: dir(), store });
  sessions.write(session);
  assert.deepStrictEqual(sessions.read(), session);
  assert.ok(store.files.has(sessions.filePath));
});

test('the file goes through store.writeObject, never plain fs JSON', () => {
  const store = fakeStore();
  const sessions = createSessionStore({ userDataDir: dir(), store });
  sessions.write(session);
  const raw = store.files.get(sessions.filePath);
  assert.match(raw, /fnxd_secret_token_value/); // fake store keeps it; the real one gets a DPAPI blob
  assert.notStrictEqual(raw, JSON.stringify(session, null, 2)); // not the old pretty plain format
});

test('a legacy plain session is migrated and then removed', () => {
  const root = dir();
  const sessions = createSessionStore({ userDataDir: root }); // key-store: plain fallback outside Electron
  fs.writeFileSync(sessions.legacyPath, JSON.stringify(session));
  assert.deepStrictEqual(sessions.read(), session);
  assert.ok(fs.existsSync(sessions.filePath), 'encrypted target should exist');
  assert.ok(!fs.existsSync(sessions.legacyPath), 'legacy file should be removed after migration');
});

test('a legacy file survives when the encrypted write fails', () => {
  const root = dir();
  const legacyPath = path.join(root, LEGACY_SESSION_FILE);
  fs.writeFileSync(legacyPath, JSON.stringify(session));
  const failing = {
    readObject: (file) => (file === legacyPath ? session : null),
    writeObject: () => { throw new Error('disk full'); },
  };
  const sessions = createSessionStore({ userDataDir: root, store: failing });
  assert.deepStrictEqual(sessions.read(), session);
  assert.ok(fs.existsSync(legacyPath), 'legacy file must not be deleted');
});

test('clear removes both files', () => {
  const root = dir();
  const sessions = createSessionStore({ userDataDir: root });
  sessions.write(session);
  fs.writeFileSync(sessions.legacyPath, '{}');
  sessions.clear();
  assert.ok(!fs.existsSync(sessions.legacyPath));
  assert.ok(!fs.existsSync(sessions.filePath));
});

test('a corrupt file reads as signed out instead of crashing', () => {
  const store = { readObject: () => { throw new Error('corrupt'); }, writeObject: () => {} };
  assert.strictEqual(createSessionStore({ userDataDir: dir(), store }).read(), null);
});

test('the well-known file names are stable', () => {
  assert.strictEqual(SESSION_FILE, 'fonix-session.json');
  assert.strictEqual(LEGACY_SESSION_FILE, 'supabase-session.json');
});

console.log(`\n${passed} passed${process.exitCode ? ', failures above' : ''}`);
