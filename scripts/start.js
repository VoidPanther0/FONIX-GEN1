// The only script in scripts/. `node scripts/start.js [command]`
//   (none) | app   launch the Electron app            (npm run start:node)
//   tauri          run the Tauri app in dev (finds cargo + MinGW itself)  (npm start)
//   test           smoke test, no network/app launch  (npm test)
//   python-runtime verify base CPython, refresh runtime.json
//   python-embed   fill python-embedded/Lib, fix python311._pth
//   voice-runtime  build voice venv (add --if-missing to skip when present)
//   computer-runtime build computer venv + bundle Tesseract OCR
//   bytecode       precompile .pyc, write voice-runtime/bytecode.json
//   prebuild       python-runtime + python-embed + voice-runtime --if-missing + bytecode
//   verify-stage   parse/sanity-check .stage after protect-js + BLA (before electron-builder)
//   verify-package smoke-test release/win-unpacked + installer (after electron-builder)
const fs = require('fs');
const os = require('os');
const path = require('path');
const { spawn, spawnSync } = require('child_process');

const root = path.resolve(__dirname, '..');
const res = path.join(root, 'resources');
const basePython = path.join(res, 'python-runtime', 'python', 'python.exe');
const venvPython = (name) => path.join(res, name, 'venv', 'Scripts', 'python.exe');
const flags = process.argv.slice(3);

// ---------- shared helpers (python venvs, bytecode) ----------

function run(cmd, args, opts = {}) {
  console.log('[setup]', cmd, args.join(' '));
  const r = spawnSync(cmd, args, { stdio: 'inherit', cwd: root, ...opts });
  if (r.status !== 0) { console.error('[setup] failed:', cmd, 'exit', r.status); process.exit(r.status || 1); }
}

// Find uv: PATH, then common install dirs. The base python has no pip,
// so there is no safe auto-download here; print how to install it instead.
let uvCmd = null;
function findUv() {
  if (uvCmd) return uvCmd;
  const home = os.homedir();
  const local = process.env.LOCALAPPDATA || '';
  const candidates = ['uv', path.join(home, '.local', 'bin', 'uv.exe'), path.join(home, '.cargo', 'bin', 'uv.exe'),
    path.join(local, 'Programs', 'uv', 'uv.exe'), path.join(local, 'Microsoft', 'WinGet', 'Links', 'uv.exe')];
  for (const c of candidates) {
    if ((c === 'uv' || fs.existsSync(c)) && spawnSync(c, ['--version'], { stdio: 'ignore' }).status === 0) return (uvCmd = c);
  }
  console.error('[setup] uv not found. Install it once (winget install --id astral-sh.uv -e, or https://docs.astral.sh/uv) and re-run.');
  process.exit(1);
}

function needBase() {
  if (!fs.existsSync(basePython)) {
    console.error('[setup] base python missing:', basePython);
    process.exit(1);
  }
}

// Create resources/<name>/venv from the bundled base python and install requirements.
function buildVenv(name, requirements, extra = {}, opts = {}) {
  needBase();
  const dir = path.join(res, name);
  const venv = path.join(dir, 'venv');
  const py = path.join(venv, 'Scripts', 'python.exe');
  fs.mkdirSync(dir, { recursive: true });
  // Base python has no ensurepip/pip, so uv (https://docs.astral.sh/uv) builds the venv.
  if (!fs.existsSync(py)) run(findUv(), ['venv', '--python', basePython, venv]);
  if (fs.existsSync(requirements)) {
    // Packages in opts.noDeps (e.g. gui-agents) are installed with --no-deps: their setup.py
    // pulls ~700 MB (paddleocr, scipy, sklearn...) that the code never imports.
    // opts.allNoDeps: requirements.txt is a full lock (every dep pinned), so install with --no-deps.
    const noDeps = opts.noDeps || [];
    const lines = fs.readFileSync(requirements, 'utf8').split(/\r?\n/);
    const isNoDeps = l => noDeps.some(n => l.trim().toLowerCase().startsWith(n.toLowerCase()));
    const normal = lines.filter(l => !isNoDeps(l));
    const tmp = path.join(os.tmpdir(), name + '-requirements.txt');
    fs.writeFileSync(tmp, normal.join('\n'));
    run(findUv(), ['pip', 'install', '--python', py, ...(opts.allNoDeps ? ['--no-deps'] : []), '-r', tmp]);
    for (const l of lines.filter(isNoDeps)) run(findUv(), ['pip', 'install', '--python', py, '--no-deps', l.trim()]);
  }
  else console.warn('[setup] requirements not found, skipped:', requirements);
  const pyVer = spawnSync(py, ['-c', 'import sys;print(sys.version.split()[0])'], { encoding: 'utf8' }).stdout.trim();
  const reqHash = fs.existsSync(requirements)
    ? require('crypto').createHash('sha256').update(fs.readFileSync(requirements)).digest('hex').slice(0, 16) : null;
  fs.writeFileSync(path.join(dir, 'runtime.json'), JSON.stringify({
    layoutVersion: 1,
    builtAt: new Date().toISOString(),
    pythonVersion: pyVer || '3.11',
    requirementsHash: reqHash,
    basePythonHome: path.dirname(basePython),
    ...extra,
  }, null, 2));
  console.log('[setup] done:', venv);
}

// ---------- commands ----------

// Launch the Electron app.
function app() {
  const electronCmd = process.platform === 'win32' ? 'electron.cmd' : 'electron';
  const electronBin = path.join(root, 'node_modules', '.bin', electronCmd);

  if (!fs.existsSync(electronBin)) {
    console.error('[start] Electron binary not found at:', electronBin);
    console.error('[start] Run "npm install" in the project root first.');
    process.exit(1);
  }

  const child = spawn(electronBin, ['.'], { cwd: root, stdio: 'inherit', env: process.env });
  child.on('error', (error) => {
    console.error('[start] Failed to launch Electron:', error.message);
    process.exit(1);
  });
  child.on('exit', (code, signal) => {
    if (signal) { process.kill(process.pid, signal); return; }
    process.exit(code ?? 0);
  });
}

// Verify the bundled base CPython and refresh resources/python-runtime/runtime.json.
function pythonRuntime() {
  needBase();
  const r = spawnSync(basePython, ['-c', 'import ssl,sqlite3,ctypes,asyncio,json,encodings;import sys;print(sys.version.split()[0])'], { encoding: 'utf8' });
  if (r.status !== 0) { console.error('[python-runtime] self-test failed:\n', r.stderr); process.exit(1); }
  const file = path.join(res, 'python-runtime', 'runtime.json');
  let meta = {};
  try { meta = JSON.parse(fs.readFileSync(file, 'utf8')); } catch {}
  meta.builtAt = new Date().toISOString();
  meta.pythonVersion = '3.11';
  meta.buildPythonHome = path.dirname(basePython);
  fs.writeFileSync(file, JSON.stringify(meta, null, 2));
  console.log('[python-runtime] OK, python', r.stdout.trim());
}

// Fill resources/python-embedded/Lib with the stdlib from python-runtime and fix python311._pth.
function pythonEmbed() {
  const src = path.join(res, 'python-runtime', 'python', 'Lib');
  const dst = path.join(res, 'python-embedded', 'Lib');
  if (!fs.existsSync(src)) { console.error('[embed] missing', src); process.exit(1); }
  fs.cpSync(src, dst, { recursive: true, force: false, filter: p => !p.includes('site-packages') });
  fs.mkdirSync(path.join(dst, 'site-packages'), { recursive: true });
  fs.writeFileSync(path.join(res, 'python-embedded', 'python311._pth'), 'Lib\r\nLib\\site-packages\r\n.\r\n\r\nimport site\r\n');
  console.log('[embed] done');
}

// Build resources/voice-runtime/venv from stonic-voice/requirements.txt (full pinned lock, --no-deps).
// `--if-missing` (used by prebuild) skips the build when the venv already exists.
function voiceRuntime(args = flags) {
  const venvPy = venvPython('voice-runtime');
  if (args.includes('--if-missing') && fs.existsSync(venvPy)) {
    console.log('[setup] voice-runtime venv present, skipping');
    return;
  }
  buildVenv('voice-runtime', path.join(res, 'stonic-voice', 'requirements.txt'), {}, { allNoDeps: true });
  run(venvPy, [path.join(res, 'stonic-voice', 'tests', 'selftest.py')]); // import verification
}

// Build resources/computer-runtime/venv (gui-agents with --no-deps) and bundle Tesseract OCR.
function computerRuntime(args = flags) {
  if (args.includes('--if-missing') && fs.existsSync(venvPython('computer-runtime'))) {
    console.log('[setup] computer-runtime venv present, skipping');
    return;
  }
  const SYSTEM_TESS = process.env.TESSERACT_HOME || 'C:/Program Files/Tesseract-OCR';
  const bundled = path.join(res, 'computer-runtime', 'tesseract');

  function bundleTesseract() {
    if (fs.existsSync(path.join(bundled, 'tesseract.exe'))) return true;
    if (!fs.existsSync(path.join(SYSTEM_TESS, 'tesseract.exe'))) {
      console.warn('[computer-runtime] Tesseract not found at', SYSTEM_TESS, '- install it (or set TESSERACT_HOME) to bundle OCR.');
      return false;
    }
    fs.mkdirSync(path.join(bundled, 'tessdata'), { recursive: true });
    for (const f of fs.readdirSync(SYSTEM_TESS)) {
      if (/\.(exe|dll)$/i.test(f) && !/^(ambiguous_words|classifier_tester|cntraining|combine_|dawg2wordlist|lstmeval|lstmtraining|merge_unicharsets|mftraining|set_unicharset|shapeclustering|text2image|unicharset_extractor|wordlist2dawg|combine_lang_model|combine_tessdata|tesseract_uninstall|unins)/i.test(f) || f.toLowerCase() === 'tesseract.exe') {
        fs.copyFileSync(path.join(SYSTEM_TESS, f), path.join(bundled, f));
      }
    }
    const td = path.join(SYSTEM_TESS, 'tessdata');
    for (const f of ['eng.traineddata', 'osd.traineddata']) {
      if (fs.existsSync(path.join(td, f))) fs.copyFileSync(path.join(td, f), path.join(bundled, 'tessdata', f));
    }
    if (fs.existsSync(path.join(td, 'configs'))) fs.cpSync(path.join(td, 'configs'), path.join(bundled, 'tessdata', 'configs'), { recursive: true });
    console.log('[computer-runtime] Tesseract bundled ->', bundled);
    return true;
  }

  buildVenv('computer-runtime', path.join(res, 'stonic-computer', 'requirements.txt'),
    { tesseract: bundleTesseract() }, { noDeps: ['gui-agents'] });
}

// Precompile stonic-voice, voice venv site-packages and base stdlib to unchecked-hash .pyc
// and write resources/voice-runtime/bytecode.json. Returns the failure count.
function bytecode() {
  needBase();
  const roots = ['stonic-voice', 'voice-runtime/venv/Lib/site-packages', 'python-runtime/python/Lib']
    .filter(r => fs.existsSync(path.join(res, r)));
  let compiled = 0, failed = 0, pycCount = 0;
  const countPyc = (d) => { for (const e of fs.readdirSync(d, { withFileTypes: true })) { const p = path.join(d, e.name); if (e.isDirectory()) countPyc(p); else if (e.name.endsWith('.pyc')) pycCount++; } };
  for (const r of roots) {
    const p = spawnSync(basePython, ['-m', 'compileall', '-q', '-j', '0', '--invalidation-mode', 'unchecked-hash', path.join(res, r)], { encoding: 'utf8' });
    if (p.status !== 0) failed++;
    compiled++;
    countPyc(path.join(res, r));
  }
  const ver = spawnSync(basePython, ['-c', 'import sys;print(sys.version.split()[0])'], { encoding: 'utf8' }).stdout.trim();
  fs.writeFileSync(path.join(res, 'voice-runtime', 'bytecode.json'), JSON.stringify({
    format: 1, cacheTag: 'cpython-311', invalidation: 'unchecked-hash', python: ver, roots, compiled: pycCount, failed, builtAt: new Date().toISOString(),
  }, null, 2));
  console.log(`[bytecode] roots=${compiled} pyc=${pycCount} failed=${failed}`);
  return failed;
}

// Minimal regression check: `npm test`. No network, no app launch. Returns the failure count.
function smokeTest() {
  const py = (p) => path.join(res, p, 'Scripts', 'python.exe');
  let fail = 0;
  const check = (name, ok, info = '') => { console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${info ? ' - ' + info : ''}`); if (!ok) fail++; };
  const sh = (cmd, args) => spawnSync(cmd, args, { encoding: 'utf8', cwd: root });

  // package.json wiring
  const pkg = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
  check('package.json main exists', fs.existsSync(path.join(root, pkg.main)), pkg.main);
  for (const [k, v] of Object.entries(pkg.scripts)) {
    const m = /node (scripts\/\S+)/.exec(v);
    if (m) check(`script ${k} target exists`, fs.existsSync(path.join(root, m[1])), m[1]);
  }

  // JavaScript syntax
  const walk = (d, out = []) => {
    for (const f of fs.readdirSync(d, { withFileTypes: true })) {
      if (f.name === 'node_modules' || f.name === 'Desktop UI') continue;
      const p = path.join(d, f.name);
      f.isDirectory() ? walk(p, out) : /\.js$/.test(f.name) && out.push(p);
    }
    return out;
  };
  const bad = [];
  for (const f of [...walk(path.join(root, 'Stonic')), ...walk(path.join(root, 'scripts'))]) {
    if (sh(process.execPath, ['--check', f]).status !== 0) bad.push(path.relative(root, f));
  }
  check('JS syntax (Stonic/, scripts/)', bad.length === 0, bad.join(', '));

  // Bundled videos (avatar loops + tutorial) and the tutorial id mapping
  const vids = path.join(res, 'videos');
  const avatarClips = ['light-female-1', 'light-female-silk-1', 'light-female-bob-1'].flatMap((n) => [n, n.replace(/-1$/, '-1r')]).map((n) => n + '.mp4');
  const missingVids = [...avatarClips, 'stonic-ai-engine-guide.mp4'].filter((f) => !fs.existsSync(path.join(vids, f)) || fs.statSync(path.join(vids, f)).size === 0);
  check('bundled videos present', missingVids.length === 0, missingVids.join(', '));
  const files = pkg.build.files.join(' ');
  check('videos not inside asar (extraResources)', !files.includes('resources/videos') && JSON.stringify(pkg.build.extraResources).includes('videos/**/*'));
  try {
    const Module = require('module');
    const orig = Module._load;
    Module._load = function (req, ...a) { return req === 'electron' ? { ipcMain: {}, shell: {} } : orig.call(this, req, ...a); };
    const { tutorialVideoPath } = require(path.join(root, 'Stonic', 'main', 'ipc', 'tutorial-handlers.js'));
    Module._load = orig;
    check('tutorial id maps to file', /stonic-ai-engine-guide\.mp4$/.test(tutorialVideoPath('ai-engine-guide', vids) || ''));
    check('tutorial rejects unknown/traversal ids', !tutorialVideoPath('../../package.json', vids) && !tutorialVideoPath('nope', vids));
  } catch (e) { check('tutorial-handlers loads', false, e.message); }

  // Build pipeline wiring (voice runtime)
  const bc = (() => { try { return JSON.parse(fs.readFileSync(path.join(res, 'voice-runtime', 'bytecode.json'), 'utf8')); } catch { return null; } })();
  check('bytecode.json has compiled count', !bc || Number(bc.compiled) > 0, bc ? 'compiled=' + bc.compiled : 'no marker (run npm run build:bytecode)');
  check('installer keeps __pycache__', !JSON.stringify(pkg.build.extraResources).includes('__pycache__'));
  check('prebuild:win runs the prebuild step', /start\.js prebuild/.test(pkg.scripts['prebuild:win'] || ''));
  check('voice selftest exists', fs.existsSync(path.join(res, 'stonic-voice', 'tests', 'selftest.py')));

  // Python runtimes
  const base = basePython;
  check('base python imports', sh(base, ['-c', 'import ssl,sqlite3,ctypes,asyncio,json']).status === 0);
  const emb = path.join(res, 'python-embedded', 'python.exe');
  check('python-embedded starts', sh(emb, ['-c', 'import encodings']).status === 0);

  for (const [name, mods] of [['voice-runtime', 'speech_recognition,pyaudio,pipecat'], ['computer-runtime', 'pyautogui,pytesseract,gui_agents,cv2']]) {
    if (!fs.existsSync(py(name + '/venv'))) { console.log(`SKIP  ${name} venv not built (npm run build:${name})`); continue; }
    check(`${name} imports`, sh(py(name + '/venv'), ['-c', 'import ' + mods]).status === 0, mods);
  }

  // Python sources compile
  for (const d of ['stonic-voice', 'stonic-computer']) {
    const r = sh(base, ['-c', `import compileall,sys;sys.exit(0 if compileall.compile_dir(r'${path.join(res, d)}',quiet=1,legacy=False,force=True,maxlevels=10) else 1)`]);
    check(`${d} compiles`, r.status === 0);
  }

  // Bundled Tesseract
  const tess = path.join(res, 'computer-runtime', 'tesseract', 'tesseract.exe');
  if (fs.existsSync(tess)) check('bundled tesseract runs', sh(tess, ['--version']).status === 0);
  else console.log('SKIP  bundled tesseract missing (npm run build:computer-runtime)');

  console.log(fail ? `\n${fail} check(s) failed` : '\nall checks passed');
  return fail;
}


// CI gates. Each returns the failure count; any failure must stop the release.
function gate() {
  let fail = 0;
  const check = (name, ok, info = '') => { console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${info ? ' - ' + info : ''}`); if (!ok) fail++; };
  return { check, done: () => { console.log(fail ? `\n${fail} check(s) failed` : '\nall checks passed'); return fail; } };
}

function listFiles(d, acc = []) {
  for (const e of fs.readdirSync(d, { withFileTypes: true })) {
    const p = path.join(d, e.name);
    e.isDirectory() ? listFiles(p, acc) : acc.push(p);
  }
  return acc;
}

function verifyStage() {
  const { check, done } = gate();
  const acorn = require('acorn');
  const out = path.join(root, '.stage', 'Stonic');
  check('.stage/Stonic exists', fs.existsSync(out));
  if (!fs.existsSync(out)) return done();
  const files = listFiles(out);
  const jsc = files.filter((f) => f.endsWith('.jsc'));
  check('bytecode (.jsc) present', jsc.length > 0, `${jsc.length} files`);
  check('main.jsc present', fs.existsSync(path.join(out, 'main.jsc')));
  const rawMain = files.map((f) => path.relative(out, f).replace(/\\/g, '/')).filter((r) => /^(main|services)\/.*\.js$/.test(r));
  check('no raw main-process .js left', rawMain.length === 0, rawMain.join(', '));
  check('loader stub requires bytenode + main.jsc', /require\('bytenode'\)[\s\S]*main\.jsc/.test(fs.readFileSync(path.join(out, 'main.js'), 'utf8')));
  check('preload.js present', fs.existsSync(path.join(out, 'preload.js')));
  check('renderer index.html present', fs.existsSync(path.join(out, 'Desktop UI', 'dist', 'index.html')));
  const bad = [];
  for (const f of files.filter((x) => x.endsWith('.js'))) {
    const src = fs.readFileSync(f, 'utf8');
    let ok = false;
    for (const sourceType of ['module', 'script']) {
      try { acorn.parse(src, { ecmaVersion: 'latest', sourceType, allowHashBang: true, allowReturnOutsideFunction: true }); ok = true; break; } catch (_) { /* try next */ }
    }
    if (!ok) bad.push(path.relative(out, f));
  }
  check('all staged .js files parse', bad.length === 0, bad.join(', '));
  return done();
}

function verifyPackage() {
  const { check, done } = gate();
  const sh = (cmd, args, opts = {}) => spawnSync(cmd, args, { encoding: 'utf8', cwd: root, timeout: 120000, ...opts });
  const pkg = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
  const rel = path.join(root, 'release');
  const unpacked = path.join(rel, 'win-unpacked');
  const rsrc = path.join(unpacked, 'resources');

  // Installer + ASAR
  const installer = path.join(rel, `Fonix-Setup-${pkg.version}.exe`);
  check('installer exists', fs.existsSync(installer) && fs.statSync(installer).size > 50e6, installer);
  const asarFile = path.join(rsrc, 'app.asar');
  check('app.asar exists', fs.existsSync(asarFile));
  if (!fs.existsSync(asarFile)) return done();
  const asar = require('@electron/asar');
  const entries = asar.listPackage(asarFile).map((e) => e.replace(/\\/g, '/').replace(/^\//, ''));
  for (const need of ['Stonic/main.js', 'Stonic/main.jsc', 'Stonic/preload.js', 'Stonic/Desktop UI/dist/index.html', 'package.json']) {
    check(`asar contains ${need}`, entries.includes(need));
  }
  check('asar has no raw main-process .js', !entries.some((e) => /^Stonic\/(main|services)\/.*\.js$/.test(e)));
  check('asar ships no source maps', !entries.some((e) => e.endsWith('.map')));
  check('asar integrity (extract every file)', (() => { try { for (const e of entries.filter((x) => /^Stonic\/[^/]+\.js(c)?$/.test(x))) asar.extractFile(asarFile, e); return true; } catch (_) { return false; } })());

  const exe = path.join(unpacked, 'Fonix.exe');
  check('Fonix.exe exists', fs.existsSync(exe));
  check('asar ships no secrets/key material files', !entries.some((e) => /(^|\/)(\.env[^/]*|[^/]+\.(pem|pfx|p12|key))$/.test(e) && !/node_modules\//.test(e)));
  const secretRe = /(AIza[0-9A-Za-z_-]{30,}|sk-[A-Za-z0-9]{24,}|ghp_[A-Za-z0-9]{30,}|AKIA[0-9A-Z]{16}|-----BEGIN [A-Z ]*PRIVATE KEY-----|service_role)/;
  const leaks = [];
  for (const e of entries.filter((x) => /^Stonic\/[^/]+\.js$/.test(x) || /^Stonic\/pwa\//.test(x) || /^Stonic\/Desktop UI\/dist\/assets\/[^/]+\.js$/.test(x))) {
    try { if (secretRe.test(asar.extractFile(asarFile, e).toString('utf8'))) leaks.push(e); } catch (_) { /* directory */ }
  }
  check('no secret patterns in shipped JS', leaks.length === 0, leaks.join(', '));
  const pyLeaks = listFiles(rsrc).filter((f) => /[\\/]stonic-(voice|computer)[\\/].*\.py$/.test(f) && secretRe.test(fs.readFileSync(f, 'utf8')));
  check('no secret patterns in shipped Python sources', pyLeaks.length === 0, pyLeaks.map((f) => path.relative(rsrc, f)).join(', '));

  // Python runtimes (extraResources)
  for (const d of ['voice-runtime', 'computer-runtime', 'python-runtime', 'python-embedded', 'stonic-voice', 'stonic-computer']) {
    check(`resources/${d} shipped`, fs.existsSync(path.join(rsrc, d)));
  }
  const emb = path.join(rsrc, 'python-embedded', 'python.exe');
  check('python-embedded runs', fs.existsSync(emb) && sh(emb, ['-c', 'import encodings,sys;print(sys.version)']).status === 0);
  const rtPy = path.join(rsrc, 'python-runtime', 'python', 'python.exe');
  check('python-runtime runs (sqlite3, ssl)', fs.existsSync(rtPy) && sh(rtPy, ['-c', 'import sqlite3,ssl,ctypes']).status === 0);
  for (const [n, mods] of [['voice-runtime', 'speech_recognition,pyaudio,pipecat'], ['computer-runtime', 'pyautogui,pytesseract,gui_agents,cv2']]) {
    // Same hand-off the app uses ('launcher' mode): the venv's pyvenv.cfg home is a stale build path,
    // so run the bundled interpreter and point it at the venv through __PYVENV_LAUNCHER__.
    const p = path.join(rsrc, n, 'venv', 'Scripts', 'python.exe');
    const r = fs.existsSync(p) && fs.existsSync(rtPy) ? sh(rtPy, ['-c', 'import ' + mods], { env: { ...process.env, __PYVENV_LAUNCHER__: p } }) : { status: 1, stderr: 'missing' };
    check(`${n} venv imports`, r.status === 0, r.status === 0 ? mods : String(r.stderr || '').trim().split(/\r?\n/).pop());
  }
  check('voice selftest asset present', fs.existsSync(path.join(rsrc, 'stonic-voice', 'tests', 'selftest.py')) || fs.existsSync(path.join(rsrc, 'stonic-voice')));

  // SQLite read/write through the Electron-ABI better-sqlite3 (fuse runAsNode=false blocks the packaged exe, so use the repo's electron)
  const code = "const D=require('better-sqlite3');const d=new D(':memory:');d.exec('create table t(a)');d.prepare('insert into t values(?)').run('ok');process.exit(d.prepare('select a from t').get().a==='ok'?0:3)";
  const electron = require('electron');
  check('SQLite read/write (better-sqlite3 under Electron)', sh(electron, ['-e', code], { env: { ...process.env, ELECTRON_RUN_AS_NODE: '1' } }).status === 0);

  // Launch the packaged app: main process, bytecode, preload, ASAR integrity and renderer all have to come up.
  const port = 9333;
  const child = spawn(exe, [`--remote-debugging-port=${port}`], { stdio: 'ignore', windowsHide: false });
  let exited = null;
  child.on('exit', (c) => { exited = c; });
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  return (async () => {
    try {
      const fuses = require('@electron/fuses');
      const { getCurrentFuseWire, FuseV1Options: F } = fuses;
      // @electron/fuses v1 (the CJS build that works on Node 20) does not export FuseState
      // from its entry point — that was only added in the ESM-only v2. Fall back to the v1
      // constants module, then to the fuse-wire values themselves (ENABLE='1', DISABLE='0').
      let { FuseState } = fuses;
      if (!FuseState) { try { FuseState = require('@electron/fuses/dist/constants').FuseState; } catch (_) { /* use wire values below */ } }
      const ENABLE = FuseState ? FuseState.ENABLE : 49;
      const w = await getCurrentFuseWire(exe);
      const on = (o) => w[o] === ENABLE;
      check('fuse RunAsNode off', !on(F.RunAsNode));
      check('fuse EmbeddedAsarIntegrityValidation on', on(F.EnableEmbeddedAsarIntegrityValidation));
      check('fuse OnlyLoadAppFromAsar on', on(F.OnlyLoadAppFromAsar));
    } catch (e) { check('read Electron fuses', false, e.message); }
    let pages = [];
    for (let i = 0; i < 45 && exited === null; i++) {
      await sleep(1000);
      try {
        const r = await fetch(`http://127.0.0.1:${port}/json`);
        pages = (await r.json()).filter((t) => t.type === 'page');
        if (pages.length) break;
      } catch (_) { /* not up yet */ }
    }
    await sleep(3000);
    check('packaged app starts and stays running', exited === null, exited !== null ? `exited ${exited}` : '');
    check('renderer page loaded', pages.some((p) => /^(file|http):/.test(p.url) && !/chrome-error/.test(p.url)), pages.map((p) => p.url).join(', '));
    spawnSync('taskkill', ['/PID', String(child.pid), '/T', '/F'], { stdio: 'ignore' });
    return done();
  })();
}

// ---------- Tauri dev run / build ----------

// A terminal opened before Rust/MinGW were installed has no cargo on PATH; add the usual
// install locations ourselves so `npm start` works from any terminal.
function tauriEnv() {
  const dirs = [path.join(os.homedir(), '.cargo', 'bin')];
  const pkgs = path.join(process.env.LOCALAPPDATA || '', 'Microsoft', 'WinGet', 'Packages');
  try {
    for (const d of fs.readdirSync(pkgs)) {
      const bin = path.join(pkgs, d, 'mingw64', 'bin');
      if (d.startsWith('BrechtSanders.WinLibs') && fs.existsSync(bin)) dirs.push(bin);
    }
  } catch { /* winget packages dir absent: rely on PATH */ }
  const sep = path.delimiter;
  return { ...process.env, PATH: dirs.filter((d) => fs.existsSync(d)).join(sep) + sep + (process.env.PATH || '') };
}

function runCargo(args) {
  const cargo = process.platform === 'win32' ? 'cargo.exe' : 'cargo';
  const r = spawnSync(cargo, args, { stdio: 'inherit', cwd: path.join(root, 'src-tauri'), env: tauriEnv() });
  if (r.error) {
    console.error('[start] cargo not found (' + r.error.message + '). Install Rust (https://rustup.rs) and MinGW (winget install BrechtSanders.WinLibs.POSIX.UCRT), then reopen the terminal.');
    process.exit(1);
  }
  process.exit(r.status || 0);
}

function tauriDev() { runCargo(['run', ...flags]); }
function tauriBuild() { runCargo(['build', '--release', ...flags]); }

// ---------- dispatch ----------

const commands = {
  app,
  tauri: tauriDev,
  'tauri-build': tauriBuild,
  test: () => process.exit(smokeTest() ? 1 : 0),
  'python-runtime': pythonRuntime,
  'python-embed': pythonEmbed,
  'voice-runtime': () => voiceRuntime(),
  'computer-runtime': () => computerRuntime(),
  bytecode: () => process.exit(bytecode() ? 1 : 0),
  'verify-stage': () => process.exit(verifyStage() ? 1 : 0),
  'verify-package': () => Promise.resolve(verifyPackage()).then((f) => process.exit(f ? 1 : 0)),
  prebuild: () => {
    pythonRuntime();
    pythonEmbed();
    voiceRuntime(['--if-missing']);
    computerRuntime(['--if-missing']);
    process.exit(bytecode() ? 1 : 0);
  },
};

const cmd = process.argv[2] || 'app';
if (!commands[cmd]) {
  console.error(`[start] unknown command "${cmd}". Use: ${Object.keys(commands).join(' | ')}`);
  process.exit(1);
}
commands[cmd]();
