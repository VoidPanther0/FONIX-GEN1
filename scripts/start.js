// The only script in scripts/. `node scripts/start.js [command]`
//   (none) | app   launch the Electron app            (npm run start:node)
//   test           smoke test, no network/app launch  (npm test)
//   python-runtime verify base CPython, refresh runtime.json
//   python-embed   fill python-embedded/Lib, fix python311._pth
//   voice-runtime  build voice venv (add --if-missing to skip when present)
//   computer-runtime build computer venv + bundle Tesseract OCR
//   bytecode       precompile .pyc, write voice-runtime/bytecode.json
//   prebuild       python-runtime + python-embed + voice-runtime --if-missing + bytecode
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
  for (const f of [...walk(path.join(root, 'Fonix')), ...walk(path.join(root, 'scripts'))]) {
    if (sh(process.execPath, ['--check', f]).status !== 0) bad.push(path.relative(root, f));
  }
  check('JS syntax (Fonix/, scripts/)', bad.length === 0, bad.join(', '));

  // Module resolution: every relative require() must point at a real file.
  // (Syntax checks cannot catch a require of a deleted module - the app would
  // only crash at startup.) Scoped to Fonix/: build scripts contain generated
  // loader strings such as require('./main.jsc') that are not real imports here.
  const missingRequires = [];
  for (const f of walk(path.join(root, 'Fonix'))) {
    const source = fs.readFileSync(f, 'utf8');
    for (const m of source.matchAll(/require\(\s*['"](\.[^'"]+)['"]\s*\)/g)) {
      const base = path.resolve(path.dirname(f), m[1]);
      if (![base, `${base}.js`, `${base}.json`, path.join(base, 'index.js')].some((c) => fs.existsSync(c))) {
        missingRequires.push(`${path.relative(root, f)} -> ${m[1]}`);
      }
    }
  }
  check('local require targets exist', missingRequires.length === 0, missingRequires.join(', '));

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
    const { tutorialVideoPath } = require(path.join(root, 'Fonix', 'main', 'ipc', 'tutorial-handlers.js'));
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

  // Existing unit suites: these files were in the repo but `npm test` never ran them.
  for (const testFile of ['Fonix/services/routines.test.js', 'Fonix/services/subagents.test.js', 'Fonix/services/ipc-policy.test.js', 'Fonix/services/session-store.test.js', 'Fonix/services/update-verify.test.js']) {
    const r = sh(process.execPath, [testFile]);
    check(`unit ${testFile}`, r.status === 0, r.status === 0 ? '' : String(r.stderr || '').split('\n').filter((l) => /fail/i.test(l)).slice(0, 3).join(' '));
  }
  const voiceVenv = py('voice-runtime/venv');
  if (fs.existsSync(voiceVenv)) {
    const r = sh(voiceVenv, ['-m', 'unittest', 'discover', '-s', path.join(res, 'stonic-voice', 'tests'), '-p', 'test_desktop.py']);
    check('stonic-voice unit tests', r.status === 0);
  } else {
    console.log('SKIP  stonic-voice unit tests (voice-runtime venv not built)');
  }

  // Bundled Tesseract
  const tess = path.join(res, 'computer-runtime', 'tesseract', 'tesseract.exe');
  if (fs.existsSync(tess)) check('bundled tesseract runs', sh(tess, ['--version']).status === 0);
  else console.log('SKIP  bundled tesseract missing (npm run build:computer-runtime)');

  console.log(fail ? `\n${fail} check(s) failed` : '\nall checks passed');
  return fail;
}

// ---------- dispatch ----------

const commands = {
  app,
  test: () => process.exit(smokeTest() ? 1 : 0),
  'python-runtime': pythonRuntime,
  'python-embed': pythonEmbed,
  'voice-runtime': () => voiceRuntime(),
  'computer-runtime': () => computerRuntime(),
  bytecode: () => process.exit(bytecode() ? 1 : 0),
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
