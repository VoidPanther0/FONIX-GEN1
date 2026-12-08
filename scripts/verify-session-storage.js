'use strict';

// Verifies the DPAPI session envelope inside the real Electron runtime (key-store
// uses Electron's safeStorage, which plain Node cannot provide).
//
//   npm run verify:session-storage
//
// Writes only to a throw-away folder under the OS temp directory and removes it.

const { app, safeStorage } = require('electron');
const fs = require('fs');
const os = require('os');
const path = require('path');

app.whenReady().then(() => {
  let code = 1;
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'fonix-dpapi-'));
  try {
    const { createSessionStore } = require('../Fonix/services/session-store');
    const sessions = createSessionStore({ userDataDir: dir });
    const value = { access_token: `fnxd_${'A'.repeat(40)}`, user: { id: 'dpapi-check' } };
    sessions.write(value);

    const raw = fs.readFileSync(sessions.filePath, 'utf8');
    let envelope = {};
    try { envelope = JSON.parse(raw); } catch { /* reported below */ }
    const encrypted = envelope.enc === 'stonic-dpapi-v1' && typeof envelope.data === 'string';
    const plaintextAbsent = !raw.includes(value.access_token) && !raw.includes('dpapi-check');
    const back = sessions.read();
    const roundTrip = Boolean(back) && back.access_token === value.access_token && back.user && back.user.id === value.user.id;
    const available = safeStorage.isEncryptionAvailable();

    console.log('[verify-session-storage] encryptionAvailable =', available);
    console.log('[verify-session-storage] fileEncrypted =', encrypted, '| plaintextAbsent =', plaintextAbsent, '| roundTrip =', roundTrip);
    code = available && encrypted && plaintextAbsent && roundTrip ? 0 : 1;
  } catch (error) {
    console.error('[verify-session-storage] failed:', error && error.message);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
    console.log(code === 0 ? '[verify-session-storage] PASS' : '[verify-session-storage] FAIL');
    app.exit(code);
  }
});
