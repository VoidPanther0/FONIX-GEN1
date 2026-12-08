'use strict';
// Regression tests for the privileged IPC policy (plain Node: `node Fonix/services/ipc-policy.test.js`).
//
// Covers the boundary that system-handlers relies on: credential stores are
// off-limits to file reads/writes, and http-fetch can never reach a local or
// private address (including through a redirect).

const assert = require('assert');
const os = require('os');
const path = require('path');
const policy = require('./ipc-policy');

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

const userData = path.join(os.tmpdir(), 'fonix-policy-userdata');
const appRoot = path.join(os.tmpdir(), 'fonix-policy-app');
const app = {
  getPath: (name) => (name === 'userData' ? userData : os.tmpdir()),
  getAppPath: () => appRoot,
};

test('private hosts are recognised', () => {
  for (const host of ['localhost', '127.0.0.1', '10.1.2.3', '192.168.1.5', '172.20.0.1', '169.254.169.254', '::1', 'fd00::1']) {
    assert.strictEqual(policy.isPrivateHost(host), true, host);
  }
  for (const host of ['example.com', '8.8.8.8', '104.16.0.1']) {
    assert.strictEqual(policy.isPrivateHost(host), false, host);
  }
});

test('http-fetch only accepts public http(s) URLs', () => {
  assert.match(policy.assertPublicHttpUrl('https://example.com/a?b=1'), /^https:\/\/example\.com\/a\?b=1$/);
  for (const bad of ['http://localhost:45678/', 'http://127.0.0.1/', 'http://169.254.169.254/latest/meta-data', 'file:///C:/Windows/win.ini', 'javascript:alert(1)']) {
    assert.throws(() => policy.assertPublicHttpUrl(bad), undefined, bad);
  }
});

test('open targets: web allowed, dangerous schemes blocked, executables flagged', () => {
  assert.strictEqual(policy.classifyOpenTarget('https://example.com').kind, 'web');
  assert.strictEqual(policy.classifyOpenTarget('file:///C:/Windows/win.ini').kind, 'blocked');
  assert.strictEqual(policy.classifyOpenTarget('javascript:alert(1)').kind, 'blocked');
  assert.strictEqual(policy.classifyOpenTarget('C:\\tools\\setup.exe').risky, true);
  assert.strictEqual(policy.classifyOpenTarget('C:\\notes\\readme.txt').risky, false);
});

test('file access to the credential store is refused', () => {
  const inside = path.join(userData, 'supabase-session.json');
  assert.throws(() => policy.assertFsAllowed(app, inside, 'read-file'), /credential storage/);
  assert.throws(() => policy.assertFsAllowed(app, path.join(userData, 'nested', 'key.json'), 'write-file'), /credential storage/);
});

test('ordinary documents stay readable and writable', () => {
  const file = path.join(os.tmpdir(), 'fonix-policy-docs', 'notes.md');
  assert.strictEqual(policy.assertFsAllowed(app, file, 'read-file'), path.resolve(file));
  assert.strictEqual(policy.assertFsAllowed(app, file, 'write-file'), path.resolve(file));
});

test('mutating the app installation is refused, reading it is not', () => {
  const file = path.join(appRoot, 'resources', 'app.asar');
  assert.throws(() => policy.assertFsAllowed(app, file, 'write-file'), /system or application folders/);
  assert.strictEqual(policy.assertFsAllowed(app, file, 'read-file'), path.resolve(file));
});

console.log(`\n${passed} passed${process.exitCode ? ', failures above' : ''}`);
