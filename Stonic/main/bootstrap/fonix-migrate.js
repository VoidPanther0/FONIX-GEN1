'use strict';
// One-time COPY-MERGE (never move, never overwrite) of data from every earlier
// name this app has used into the Fonix locations, so users keep chats, notes,
// keys, face-lock and memory.
//
//   %APPDATA%\{FONIX/Fonix, stonic_gen3, Stonic, stonic, Stonic AI, Fonix AI}
//        -> %APPDATA%\Fonix_Gen1 (final userData, exact name; existing content is kept)
//   Documents\{Stonic Data, Fonix Data}  -> Documents\Fonix Data
//   Documents\{Stonic_Vault}             -> Documents\Fonix_Vault
//
// Must run BEFORE app 'ready' (it also pins userData to %APPDATA%\Fonix_Gen1).
// Runs again whenever a new source folder shows up (per-source marker list).
const fs = require('fs');
const path = require('path');

const FINAL_NAME = 'Fonix_Gen1';
const MARKER = '.fonix-migrated.json';
const NAMED_SOURCES = ['Fonix', 'stonic_gen3', 'Stonic', 'stonic', 'Fonix AI', 'Stonic AI'];

function isDir(p) { try { return fs.statSync(p).isDirectory(); } catch { return false; } }
function same(a, b) { return path.resolve(a).toLowerCase() === path.resolve(b).toLowerCase(); }
function copyMerge(src, dest) {
  fs.cpSync(src, dest, { recursive: true, force: false, errorOnExist: false });
}
function readJson(p, d) { try { return JSON.parse(fs.readFileSync(p, 'utf8')); } catch { return d; } }

function findSources(appData, userData) {
  let names = [];
  try { names = fs.readdirSync(appData, { withFileTypes: true }).filter((e) => e.isDirectory()).map((e) => e.name); } catch { /* */ }
  const lower = new Map(names.map((n) => [n.toLowerCase(), n]));
  const out = [];
  const add = (n) => {
    const full = path.join(appData, n);
    if (isDir(full) && !same(full, userData) && !out.some((x) => same(x, full))) out.push(full);
  };
  for (const n of NAMED_SOURCES) { const real = lower.get(n.toLowerCase()); if (real) add(real); }
  return out;
}

function migrateFonixData(app) {
  const log = [];
  try {
    const appData = app.getPath('appData');
    const documents = app.getPath('documents');
    const userData = path.join(appData, FINAL_NAME);
    app.setPath('userData', userData);
    try { app.setPath('sessionData', userData); } catch { /* older electron */ }
    fs.mkdirSync(userData, { recursive: true });

    // Documents: merge old names into "Fonix Data" / "Fonix_Vault".
    for (const [olds, nu] of [[['Stonic Data'], 'Fonix Data'], [['Stonic_Vault'], 'Fonix_Vault']]) {
      for (const old of olds) {
        const o = path.join(documents, old);
        const n = path.join(documents, nu);
        if (isDir(o) && !same(o, n)) {
          try { copyMerge(o, n); log.push(`${old} -> ${nu}`); } catch (e) { log.push(`${old} failed: ${e.message}`); }
        }
      }
    }

    const markerFile = path.join(userData, MARKER);
    const done = new Set(readJson(markerFile, { done: [] }).done || []);
    const todo = findSources(appData, userData).filter((s) => !done.has(path.basename(s).toLowerCase()));

    for (const src of todo) {
      const base = path.basename(src);
      try {
        copyMerge(src, userData);
        log.push(`${base} -> ${FINAL_NAME}`);
        done.add(base.toLowerCase());
      } catch (e) { log.push(`${base} failed: ${e.message}`); }
    }
    // Legacy memory-core (userData/memory/<acct>/memory.db) is COPIED to memory-core
    // (the app reads that name); the original is left untouched.
    try {
      const legacy = path.join(userData, 'memory');
      const core = path.join(userData, 'memory-core');
      const hasDb = isDir(legacy) && fs.readdirSync(legacy).some((a) => fs.existsSync(path.join(legacy, a, 'memory.db')));
      if (hasDb) copyMerge(legacy, core);
    } catch (e) { log.push(`memory-core copy failed: ${e.message}`); }
    // memory-core may also arrive from a source whose "memory" is already per-account db dirs
    fs.writeFileSync(markerFile, JSON.stringify({ done: [...done], at: new Date().toISOString() }));
  } catch (e) {
    log.push(`migration error: ${e && e.message}`);
  }
  if (log.length) console.log('[Fonix] data migration:', log.join('; '));
  return log;
}

module.exports = { migrateFonixData };
