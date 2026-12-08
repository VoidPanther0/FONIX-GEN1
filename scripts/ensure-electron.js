#!/usr/bin/env node
/*
 * Ensure node_modules/electron has a working binary.
 *
 * On some systems `npm install` (and electron's own install.js) silently leave
 * `node_modules/electron/dist` without `electron.exe` / `path.txt`, which makes
 * `electron .` fail with "Electron failed to install correctly". This script
 * verifies the binary and, if missing, repairs it.
 *
 * Strategy:
 *   1. Nothing to do if electron.exe + path.txt + dist/version are present.
 *   2. Try electron's own installer (`node_modules/electron/install.js`).
 *   3. Fall back to fetching the official zip via @electron/get and extracting
 *      it with the system `tar` (bsdtar ships with Windows 10+; no extra deps).
 */
'use strict';

const { execFileSync } = require('child_process');
const fs = require('fs');
const path = require('path');

const ROOT = path.resolve(__dirname, '..');
const ELECTRON_DIR = path.join(ROOT, 'node_modules', 'electron');

function platformPath(platform) {
    switch (platform) {
        case 'mas':
        case 'darwin':
            return 'Electron.app/Contents/MacOS/Electron';
        case 'freebsd':
        case 'openbsd':
        case 'linux':
            return 'electron';
        case 'win32':
            return 'electron.exe';
        default:
            throw new Error('Electron builds are not available on platform: ' + platform);
    }
}

function readVersion(electronDir) {
    return JSON.parse(fs.readFileSync(path.join(electronDir, 'package.json'), 'utf8')).version;
}

function isInstalled(electronDir, version, exeName) {
    try {
        const distVersion = fs.readFileSync(path.join(electronDir, 'dist', 'version'), 'utf8').replace(/^v/, '').trim();
        if (distVersion !== version) return false;
        if (fs.readFileSync(path.join(electronDir, 'path.txt'), 'utf8').trim() !== exeName) return false;
    } catch {
        return false;
    }
    return fs.existsSync(path.join(electronDir, 'dist', exeName));
}

async function repair(electronDir, version, exeName) {
    // 1) Try Electron's own installer first.
    try {
        execFileSync(process.execPath, [path.join(electronDir, 'install.js')], { stdio: 'inherit' });
    } catch (err) {
        // fall through to manual extraction
    }
    if (isInstalled(electronDir, version, exeName)) return;

    // 2) Manual fallback: fetch the official zip and extract with system tar.
    let downloadArtifact;
    try {
        ({ downloadArtifact } = require(require.resolve('@electron/get', { paths: [electronDir, ROOT] })));
    } catch (err) {
        throw new Error('Could not load @electron/get to download Electron: ' + err.message);
    }

    let checksums;
    try {
        checksums = JSON.parse(fs.readFileSync(path.join(electronDir, 'checksums.json'), 'utf8'));
    } catch {
        checksums = undefined;
    }

    const platform = process.platform;
    const arch = process.arch;

    const zipPath = await downloadArtifact({
        version,
        artifactName: 'electron',
        platform,
        arch,
        checksums,
    });

    const distPath = path.join(electronDir, 'dist');
    fs.rmSync(distPath, { recursive: true, force: true });
    fs.mkdirSync(distPath, { recursive: true });

    execFileSync('tar', ['-xf', zipPath, '-C', distPath], { stdio: 'inherit' });

    // electron.d.ts lives at the package root, not in dist.
    const typeDefSrc = path.join(distPath, 'electron.d.ts');
    if (fs.existsSync(typeDefSrc)) {
        fs.renameSync(typeDefSrc, path.join(electronDir, 'electron.d.ts'));
    }

    fs.writeFileSync(path.join(electronDir, 'path.txt'), exeName);

    if (!isInstalled(electronDir, version, exeName)) {
        throw new Error('Electron repair failed; ' + path.join(distPath, exeName) + ' still missing.');
    }
}

async function main() {
    if (!fs.existsSync(ELECTRON_DIR)) {
        console.error('[ensure-electron] node_modules/electron not found. Run "npm install" first.');
        process.exit(1);
    }

    const version = readVersion(ELECTRON_DIR);
    const exeName = platformPath(process.platform);

    if (isInstalled(ELECTRON_DIR, version, exeName)) {
        console.log('[ensure-electron] Electron ' + version + ' ready.');
        return;
    }

    console.log('[ensure-electron] Electron binary missing; repairing...');
    await repair(ELECTRON_DIR, version, exeName);
    console.log('[ensure-electron] Electron ' + version + ' repaired.');
}

main().catch(err => {
    console.error('[ensure-electron] ' + (err && err.message ? err.message : err));
    process.exit(1);
});
