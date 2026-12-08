'use strict';

// Plain-node tests for the subagent manager.
// Run with: node Fonix/services/subagents.test.js

const assert = require('assert');
const fs = require('fs');
const os = require('os');
const path = require('path');

const { createSubagentManager } = require('./subagents');

let passed = 0;
const failures = [];

async function test(name, fn) {
  try {
    await fn();
    passed += 1;
    console.log(`ok - ${name}`);
  } catch (err) {
    failures.push({ name, err });
    console.error(`not ok - ${name}`);
    console.error(`  ${err && err.message}`);
  }
}

function tempDir() {
  return fs.mkdtempSync(path.join(os.tmpdir(), 'fonix-subagents-'));
}

// Resolve on the first event of `type`; rejects on timeout so a hung run fails loudly.
function waitForEvent(events, type, timeoutMs = 3000) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`timed out waiting for ${type}`)), timeoutMs);
    events.push({ type, resolve, timer });
  });
}

function dispatcher(events) {
  return (event) => {
    for (let i = events.length - 1; i >= 0; i -= 1) {
      const entry = events[i];
      if (entry.type !== event.type) continue;
      clearTimeout(entry.timer);
      events.splice(i, 1);
      entry.resolve(event);
    }
  };
}

function geminiOk(text = 'hello', usage = { promptTokenCount: 5, candidatesTokenCount: 2, totalTokenCount: 7 }) {
  return {
    ok: true,
    status: 200,
    json: async () => ({
      candidates: [{ content: { parts: [{ text }] } }],
      usageMetadata: usage,
    }),
  };
}

function makeManager(overrides = {}) {
  const events = [];
  const emitted = [];
  const manager = createSubagentManager({
    dataDir: tempDir(),
    getKeys: () => ({ gemini: 'test-gemini-key-1234567890' }),
    emit: (event) => {
      emitted.push(event);
      dispatcher(events)(event);
    },
    now: () => 1700000000000,
    fetchImpl: async () => geminiOk(),
    ...overrides,
  });
  return { manager, events, emitted };
}

async function main() {
  await test('list() returns the six default profiles and key flags', () => {
    const { manager } = makeManager({ getKeys: () => ({ gemini: 'test-gemini-key-1234567890', groq: '   ' }) });
    const snapshot = manager.list();
    assert.strictEqual(snapshot.profiles.length, 6);
    assert.deepStrictEqual(
      snapshot.profiles.map((p) => p.id),
      ['planner', 'researcher', 'coder', 'reviewer', 'writer', 'analyst']
    );
    assert.strictEqual(snapshot.keys.gemini, true);
    assert.strictEqual(snapshot.keys.groq, false);
    assert.strictEqual(snapshot.keys.nvidia, false);
    assert.deepStrictEqual(snapshot.runs, []);
  });

  await test('run() rejects unknown agent, empty task and missing key', () => {
    const { manager } = makeManager({ getKeys: () => ({}) });
    assert.deepStrictEqual(manager.run({ agentId: 'nobody', task: 'x' }), { ok: false, error: 'unknown_agent' });
    assert.deepStrictEqual(manager.run({ agentId: 'planner', task: '   ' }), { ok: false, error: 'task_required' });
    assert.deepStrictEqual(manager.run({ agentId: 'planner', task: 'x' }), { ok: false, error: 'missing_key:gemini' });
  });

  await test('run() rejects tasks longer than the limit', () => {
    const { manager } = makeManager();
    const result = manager.run({ agentId: 'planner', task: 'a'.repeat(12001) });
    assert.deepStrictEqual(result, { ok: false, error: 'task_too_long' });
  });

  await test('successful gemini run stores text, usage, stats and events', async () => {
    const { manager, events, emitted } = makeManager();
    const completed = waitForEvent(events, 'subagent:completed');
    const started = manager.run({ agentId: 'planner', task: 'say hello' });
    assert.strictEqual(started.ok, true);
    assert.strictEqual(started.run.status, 'running');
    const event = await completed;
    const run = event.run;
    assert.strictEqual(run.status, 'completed');
    assert.strictEqual(run.finalText, 'hello');
    assert.deepStrictEqual(run.usage, { promptTokens: 5, completionTokens: 2, totalTokens: 7 });
    const stored = manager.result(run.id);
    assert.strictEqual(stored.finalText, 'hello');
    const planner = manager.list().profiles.find((p) => p.id === 'planner');
    assert.strictEqual(planner.stats.runs, 1);
    assert.strictEqual(planner.stats.completed, 1);
    assert.strictEqual(planner.stats.tokens, 7);
    assert.ok(emitted.some((e) => e.type === 'subagent:started'));
  });

  await test('a second run for the same agent is refused while busy', async () => {
    let release;
    const gate = new Promise((resolve) => { release = resolve; });
    const { manager } = makeManager({
      fetchImpl: async () => {
        await gate;
        return geminiOk();
      },
    });
    const first = manager.run({ agentId: 'planner', task: 'one' });
    assert.strictEqual(first.ok, true);
    assert.deepStrictEqual(manager.run({ agentId: 'planner', task: 'two' }), { ok: false, error: 'agent_busy' });
    manager.cancel(first.run.id);
    release();
  });

  await test('http errors surface the provider status and redact the key', async () => {
    const apiKey = 'test-gemini-key-1234567890';
    const { manager, events } = makeManager({
      getKeys: () => ({ gemini: apiKey }),
      fetchImpl: async () => ({
        ok: false,
        status: 429,
        text: async () => `quota exceeded for key=${apiKey}`,
      }),
    });
    const failed = waitForEvent(events, 'subagent:failed');
    const run = manager.run({ agentId: 'planner', task: 'go' }).run;
    const event = await failed;
    assert.strictEqual(event.run.id, run.id);
    assert.strictEqual(event.run.status, 'failed');
    assert.match(event.run.error, /gemini_http_429/);
    assert.ok(!event.run.error.includes(apiKey), 'api key must be redacted');
    const planner = manager.list().profiles.find((p) => p.id === 'planner');
    assert.strictEqual(planner.stats.failed, 1);
  });

  await test('cancel() aborts an in-flight request as cancelled', async () => {
    const { manager, events } = makeManager({
      fetchImpl: (url, options) =>
        new Promise((resolve, reject) => {
          options.signal.addEventListener('abort', () => reject(new Error('cancelled')));
        }),
    });
    const cancelled = waitForEvent(events, 'subagent:cancelled');
    const run = manager.run({ agentId: 'planner', task: 'long job' }).run;
    assert.strictEqual(manager.cancel(run.id), true);
    const event = await cancelled;
    assert.strictEqual(event.run.status, 'cancelled');
    assert.strictEqual(manager.cancel('run_nope'), false);
  });

  await test('updateProfile() persists edits for the next manager', async () => {
    const dataDir = tempDir();
    const { manager, emitted } = makeManager({ dataDir });
    const updated = manager.updateProfile('planner', { name: 'Planner X', enabled: false, provider: 'openai' });
    assert.strictEqual(updated.name, 'Planner X');
    assert.strictEqual(updated.enabled, false);
    assert.strictEqual(updated.provider, 'openai');
    assert.ok(emitted.some((e) => e.type === 'subagent:profile'));
    assert.strictEqual(manager.updateProfile('nobody', { name: 'x' }), null);

    const reloaded = makeManager({ dataDir }).manager;
    const planner = reloaded.list().profiles.find((p) => p.id === 'planner');
    assert.strictEqual(planner.name, 'Planner X');
    assert.strictEqual(planner.enabled, false);
    assert.strictEqual(planner.provider, 'openai');
  });

  await test('createProfile() and deleteProfile() manage the team', () => {
    const { manager, emitted } = makeManager();
    const before = manager.list().profiles.length;
    const created = manager.createProfile({
      name: 'Nova 2',
      provider: 'nvidia',
      model: 'meta/llama-3.3-70b-instruct',
      role: 'Researcher',
      purpose: 'Find facts and cite them.',
    });
    assert.ok(created.id.startsWith('agent_'));
    assert.strictEqual(created.provider, 'nvidia');
    assert.strictEqual(created.role, 'Researcher');
    assert.strictEqual(manager.list().profiles.length, before + 1);
    assert.ok(emitted.some((e) => e.type === 'subagent:profile' && e.profile.id === created.id));
    const removed = manager.deleteProfile(created.id);
    assert.strictEqual(removed.id, created.id);
    assert.strictEqual(manager.list().profiles.length, before);
    assert.strictEqual(manager.deleteProfile('nobody'), null);
  });

  await test('result() is null for unknown ids and survives run completion', async () => {
    const { manager, events } = makeManager();
    assert.strictEqual(manager.result('run_missing'), null);
    const completed = waitForEvent(events, 'subagent:completed');
    const run = manager.run({ agentId: 'researcher', task: 'look' }).run;
    await completed;
    assert.strictEqual(manager.getRun(run.id).status, 'completed');
  });

  console.log('');
  console.log(`${passed} passed, ${failures.length} failed`);
  if (failures.length) process.exitCode = 1;
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
