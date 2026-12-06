#!/usr/bin/env node
/*
 * protect-js.js: production hardening of the Electron JS (run by `npm run build:win`).
 *
 *   Stonic/  --copy-->  .stage/Stonic/
 *     main-process .js (main.js, main/**, services/**)  -> V8 bytecode (.jsc), .js removed
 *     main.js                                           -> tiny loader stub
 *     preload.js                                        -> javascript-obfuscator (stays .js:
 *                                                          a sandboxed preload cannot load .jsc)
 *     Destop UI/, pwa/                                  -> copied as is (served over HTTP;
 *                                                          the UI bundle is already minified)
 *
 * electron-builder then packs `.stage/Stonic` (see package.json build.files).
 * Bytecode must be compiled by the SAME Electron the app ships with, so this script
 * re-launches itself under electron.exe with ELECTRON_RUN_AS_NODE=1.
 */
'use strict';

const fs = require('fs');
const path = require('path');
const { spawnSync } = require('child_process');

const ROOT = path.resolve(__dirname, '..');
const SRC = path.join(ROOT, 'Stonic');
const STAGE = path.join(ROOT, '.stage');
const OUT = path.join(STAGE, 'Stonic');

// Never compiled: loaded by the renderer / phone browser / sandboxed preload.
const KEEP_PLAIN = [/^Desktop UI[\\/]/, /^pwa[\\/]/, /^preload\.js$/];

function walk(dir, base = dir, acc = []) {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, e.name);
    if (e.isDirectory()) walk(full, base, acc);
    else acc.push(path.relative(base, full));
  }
  return acc;
}

function relaunchUnderElectron() {
  const electron = require('electron'); // path to electron.exe
  const r = spawnSync(electron, [__filename, ...process.argv.slice(2)], {
    stdio: 'inherit',
    env: { ...process.env, ELECTRON_RUN_AS_NODE: '1', STONIC_PROTECT_INNER: '1' },
  });
  process.exit(r.status === null ? 1 : r.status);
}

function main() {
  if (!process.env.STONIC_PROTECT_INNER) return relaunchUnderElectron();

  const bytenode = require('bytenode');
  const JavaScriptObfuscator = require('javascript-obfuscator');

  fs.rmSync(STAGE, { recursive: true, force: true });
  fs.mkdirSync(OUT, { recursive: true });
  fs.cpSync(SRC, OUT, { recursive: true, filter: (s) => !/[\\/](node_modules|src|\.vite)([\\/]|$)/.test(s) && !/Desktop UI \(old bundle\)/.test(s) });
  // Built UI now lives at <root>/Desktop UI/dist (outside Stonic/). Copy it into
  // the stage so the packaged Electron app keeps the Stonic/Desktop UI/dist layout.
  const uiSrc = path.join(ROOT, 'Desktop UI', 'dist');
  const uiDir = path.join(OUT, 'Desktop UI');
  if (fs.existsSync(path.join(uiSrc, 'index.html'))) {
    fs.rmSync(uiDir, { recursive: true, force: true });
    fs.cpSync(uiSrc, path.join(uiDir, 'dist'), { recursive: true });
  } else if (fs.existsSync(uiDir)) {
    for (const f of fs.readdirSync(uiDir)) if (f !== 'dist') fs.rmSync(path.join(uiDir, f), { recursive: true, force: true });
  }

  // Embed the update-verification PUBLIC key (Ed25519, base64 of the 32 raw bytes) at build time.
  // Set STONIC_UPDATE_PUBKEY in CI (repository variable; a public key is not a secret). Unset = unchanged behaviour.
  const pub = (process.env.STONIC_UPDATE_PUBKEY || '').trim();
  if (pub) {
    if (Buffer.from(pub, 'base64').length !== 32) { console.error('[protect] STONIC_UPDATE_PUBKEY must be base64 of 32 raw Ed25519 public-key bytes'); process.exit(1); }
    const upd = path.join(OUT, 'services', 'staged-updater.js');
    const needle = "process.env.STONIC_UPDATE_PUBKEY || ''";
    const src = fs.readFileSync(upd, 'utf8');
    if (!src.includes(needle)) { console.error('[protect] update key anchor not found in staged-updater.js'); process.exit(1); }
    fs.writeFileSync(upd, src.replace(needle, `process.env.STONIC_UPDATE_PUBKEY || '${pub}'`));
    console.log('[protect] update public key embedded');
  }

  let compiled = 0;
  const failed = [];
  for (const rel of walk(OUT)) {
    if (!rel.endsWith('.js') || KEEP_PLAIN.some((re) => re.test(rel))) continue;
    const file = path.join(OUT, rel);
    try {
      // Hide strings (URLs, keys, messages) before compiling: .jsc keeps literals readable.
      try {
        const hidden = JavaScriptObfuscator.obfuscate(fs.readFileSync(file, 'utf8'), {
          target: 'node', compact: true, renameGlobals: false, stringArray: true,
          stringArrayThreshold: 0.8, stringArrayEncoding: ['rc4'], stringArrayRotate: true,
          stringArrayShuffle: true, selfDefending: false, debugProtection: false, sourceMap: false,
        }).getObfuscatedCode();
        fs.writeFileSync(file, hidden);
      } catch (_) { /* keep original source for this file */ }
      bytenode.compileFile({ filename: file, output: file.replace(/\.js$/, '.jsc'), compileAsModule: true });
      fs.rmSync(file);
      compiled++;
    } catch (err) {
      failed.push(`${rel}: ${err.message}`);
    }
  }
  if (failed.length) {
    console.error('[protect] compile failed:\n  ' + failed.join('\n  '));
    process.exit(1);
  }

  // Loader: bytenode registers the .jsc extension, so every `require('./x')`
  // inside the app resolves to x.jsc once x.js is gone.
  fs.writeFileSync(
    path.join(OUT, 'main.js'),
    "'use strict';\nrequire('bytenode');\nrequire('./main.jsc');\n",
  );

  // Preload: obfuscate (low-risk options only; channel names stay intact).
  const preload = path.join(OUT, 'preload.js');
  const obf = JavaScriptObfuscator.obfuscate(fs.readFileSync(preload, 'utf8'), {
    target: 'node',
    compact: true,
    simplify: true,
    renameGlobals: false,
    identifierNamesGenerator: 'hexadecimal',
    identifiersPrefix: 'f' + require('crypto').randomBytes(12).toString('hex'),
    stringArray: true,
    stringArrayThreshold: 0.75,
    stringArrayEncoding: ['base64'],
    stringArrayCallsTransform: true,
    stringArrayRotate: true,
    stringArrayShuffle: true,
    splitStrings: true,
    splitStringsChunkLength: 8,
    numbersToExpressions: true,
    transformObjectKeys: true,
    unicodeEscapeSequence: false,
    disableConsoleOutput: true,
    controlFlowFlattening: true,
    controlFlowFlatteningThreshold: 0.3,
    deadCodeInjection: true,
    deadCodeInjectionThreshold: 0.15,
    selfDefending: false, // keep off: a sandboxed Electron preload under contextIsolation
    debugProtection: false, // can crash/hang if these fight the sandbox; not worth it here
    sourceMap: false,
  });
  fs.writeFileSync(preload, obf.getObfuscatedCode());

  const left = walk(OUT).filter((r) => r.endsWith('.js') && !KEEP_PLAIN.some((re) => re.test(r)));
  console.log(`[protect] compiled=${compiled} plain-js-left=${JSON.stringify(left)} preload=obfuscated`);
  if (left.length !== 1 || left[0] !== 'main.js') {
    console.error('[protect] unexpected raw .js left in stage');
    process.exit(1);
  }
}

main();
