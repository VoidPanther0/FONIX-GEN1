'use strict';

const path = require('path');
const { fileURLToPath } = require('url');
// ═══════════════════════════════════════════════════════════════
//  Visual Hub ke page ka pehra (main.js `will-frame-navigate`)
//
//  Hub ka page (designer ka likha HTML) sandboxed srcdoc iframe mein chalta
//  hai (src/lib/visual/frame.ts). Sandbox aur us ka CSP har cheez rokte hain
//  siwaye ek ke — page khud ko kisi aur URL par le jaye (`location = ...`).
//  Yahan wo bhi band: warna hub ke andar koi bhi website khul sakti, aur page
//  apna data URL mein rakh kar bahar bhej sakta.
//
//  Pehchan: be-naam (opaque, "null") origin wala frame jo seedha app ki window
//  ke neeche ho, ya aise hi kisi frame ke andar. URL se pehchan nahi hoti —
//  Electron srcdoc frame ka `url` khali deta hai.
//
//  APP KE APNE IFRAME MUSTASNA (Stonic Player ka YouTube / TikTok waghera):
//  naya iframe apni pehli navigation tak "null" origin dikhata hai (Electron 34
//  mein naapa). Is liye pehra use bhi hub ka page samajhta tha, YouTube kabhi
//  load hi nahi hota tha, aur player 15 s baad "YouTube is not responding"
//  dikhata. Farq: aisi navigation app ki apni top window shuru karti hai
//  (iframe ka `src`). Hub ka sandbox sirf `allow-scripts` hai — wo upar ki
//  window ko chhoo nahi sakta — to top window ki shuru ki hui navigation
//  hamesha app ki apni hai. Hub ka page jo bhi navigation kare, us ka
//  initiator wo khud (ya us ke andar ka frame) hota hai, jo pehle ki tarah
//  rokta hai.
// ═══════════════════════════════════════════════════════════════

/** Be-naam origin wala frame, seedha app ki window ke neeche (ya aise frame ke andar). */
function isHubPageFrame(frame) {
  try {
    if (!frame || frame.origin !== 'null') return false;
    for (let up = frame.parent; up; up = up.parent) {
      if (!up.parent) return true;
      if (up.origin !== 'null') return false;
    }
    return false;
  } catch {
    return false;
  }
}

/**
 * App ki apni top window. `will-navigate` pehra top frame ko app se bahar
 * jane nahi deta, to asli (be-naam nahi) origin wala top frame = app khud.
 */
function isAppTopFrame(frame) {
  try {
    return Boolean(frame) && !frame.parent && frame.origin !== 'null';
  } catch {
    return false;
  }
}

/** `will-frame-navigate` ka faisla: true = roko. */
function shouldBlockFrameNavigation(event) {
  if (!event || event.isMainFrame) return false;
  if (String(event.url || '').startsWith('about:')) return false;
  if (isAppTopFrame(event.initiator)) return false;
  return isHubPageFrame(event.frame) || isHubPageFrame(event.initiator);
}

/**
 * IPC sender guard. Wraps ipcMain.handle / ipcMain.on ONCE (before any handler
 * is registered) so every channel refuses callers whose frame is not the app's
 * own UI (http://127.0.0.1:<uiPort>, or the exact index.html fallback file).
 * Stops a foreign page or sub-frame that ends up in a window from reaching
 * privileged handlers. `getUiPort` is a getter because the port is chosen late.
 * Untrusted calls are dropped (invoke rejects, send is ignored) and logged.
 */
function installIpcSenderGuard(ipcMain, getUiPort, getUiFile) {
  if (!ipcMain || ipcMain.__stonicGuarded) return;
  const isTrusted = (event) => {
    try {
      const frame = event && event.senderFrame;
      if (!frame || frame.parent) return false; // top frames only
      const raw = String(frame.url || '');
      if (raw.startsWith('file://')) {
        if (typeof getUiFile !== 'function') return false;
        const actual = path.resolve(fileURLToPath(raw));
        const expected = path.resolve(getUiFile());
        return process.platform === 'win32'
          ? actual.toLowerCase() === expected.toLowerCase()
          : actual === expected;
      }
      const u = new URL(raw);
      return u.protocol === 'http:' && u.hostname === '127.0.0.1' && Number(u.port) === Number(getUiPort());
    } catch {
      return false;
    }
  };
  const denied = (channel, event) => {
    let where = 'unknown';
    try { where = new URL(String(event && event.senderFrame && event.senderFrame.url)).origin; } catch { /* ignore */ }
    console.warn(`[IPC] blocked "${channel}" from untrusted frame (${where})`);
  };
  const origHandle = ipcMain.handle.bind(ipcMain);
  const origOn = ipcMain.on.bind(ipcMain);
  const origOnce = ipcMain.once.bind(ipcMain);
  ipcMain.handle = (channel, listener) => origHandle(channel, (event, ...args) => {
    if (!isTrusted(event)) { denied(channel, event); throw new Error('IPC sender not allowed'); }
    return listener(event, ...args);
  });
  ipcMain.on = (channel, listener) => origOn(channel, (event, ...args) => {
    if (!isTrusted(event)) { denied(channel, event); return undefined; }
    return listener(event, ...args);
  });
  ipcMain.once = (channel, listener) => origOnce(channel, (event, ...args) => {
    if (!isTrusted(event)) { denied(channel, event); return undefined; }
    return listener(event, ...args);
  });
  ipcMain.__stonicGuarded = true;
}

module.exports = { shouldBlockFrameNavigation, isHubPageFrame, isAppTopFrame, installIpcSenderGuard };
