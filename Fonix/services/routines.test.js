'use strict';

// Plain-node tests for the routines engine.
// Run with: node Fonix/services/routines.test.js

const assert = require('assert');
const fs = require('fs');
const os = require('os');
const path = require('path');

const {
  ALL_DAYS,
  parseHhmm,
  parseDays,
  nextFire,
  describeRule,
  ruleFromArgs,
  createRoutineEngine,
} = require('./routines');

let passed = 0;
const failures = [];

function test(name, fn) {
  try {
    fn();
    passed += 1;
    console.log(`ok - ${name}`);
  } catch (err) {
    failures.push({ name, err });
    console.error(`not ok - ${name}`);
  }
}

// Local date from components, so the tests read the same in every timezone.
function local(year, month, day, hour = 0, minute = 0, second = 0) {
  return new Date(year, month - 1, day, hour, minute, second, 0);
}

function withTempEngine(options, fn) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'fonix-routines-'));
  const filePath = path.join(dir, 'routines.json');
  const engine = createRoutineEngine({ filePath, autostart: false, ...(options || {}) });
  try {
    fn(engine, filePath);
  } finally {
    engine.shutdown();
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

// ── rules ──────────────────────────────────────────────────────────────────

test('parseHhmm reads HH:MM and H.MM', () => {
  assert.deepStrictEqual(parseHhmm('08:30'), [8, 30]);
  assert.deepStrictEqual(parseHhmm('8.05'), [8, 5]);
  assert.deepStrictEqual(parseHhmm('7'), [7, 0]);
  assert.throws(() => parseHhmm('24:00'), /not a time of day/);
  assert.throws(() => parseHhmm('abc'), /not a time of day/);
});

test('parseDays reads numbers and defaults to every day', () => {
  assert.deepStrictEqual(parseDays(''), ALL_DAYS);
  assert.deepStrictEqual(parseDays('1,3,5'), [1, 3, 5]);
  assert.deepStrictEqual(parseDays(['7', 2]), [2, 7]);
  assert.throws(() => parseDays('mon'), /days are numbers 1-7/);
});

test('nextFire once: strictly after', () => {
  const at = local(2026, 1, 5, 12, 0);
  const rule = { type: 'once', at_ts: at.getTime() };
  assert.strictEqual(nextFire(rule, new Date(at.getTime() - 1000)).getTime(), at.getTime());
  assert.strictEqual(nextFire(rule, at), null);
});

test('nextFire weekly honours time and days', () => {
  const rule = { type: 'weekly', time: '08:30', days: [1, 2, 3, 4, 5] };
  // Monday 5 Jan 2026.
  assert.strictEqual(nextFire(rule, local(2026, 1, 5, 8, 0)).getTime(), local(2026, 1, 5, 8, 30).getTime());
  assert.strictEqual(nextFire(rule, local(2026, 1, 5, 8, 30)).getTime(), local(2026, 1, 6, 8, 30).getTime());
  const mondays = { type: 'weekly', time: '08:30', days: [1] };
  assert.strictEqual(nextFire(mondays, local(2026, 1, 5, 9, 0)).getTime(), local(2026, 1, 12, 8, 30).getTime());
});

test('nextFire monthly: day 31 means the last day', () => {
  const rule = { type: 'monthly', day: 31, time: '09:00' };
  assert.strictEqual(nextFire(rule, local(2026, 2, 1, 0, 0)).getTime(), local(2026, 2, 28, 9, 0).getTime());
  assert.strictEqual(nextFire(rule, local(2026, 2, 28, 10, 0)).getTime(), local(2026, 3, 31, 9, 0).getTime());
});

test('nextFire interval aligns to the step inside the window', () => {
  const rule = { type: 'interval', minutes: 30, start: '08:00', end: '23:00', days: ALL_DAYS };
  assert.strictEqual(nextFire(rule, local(2026, 1, 5, 8, 0)).getTime(), local(2026, 1, 5, 8, 30).getTime());
  assert.strictEqual(nextFire(rule, local(2026, 1, 5, 8, 10)).getTime(), local(2026, 1, 5, 8, 30).getTime());
  assert.strictEqual(nextFire(rule, local(2026, 1, 5, 8, 31)).getTime(), local(2026, 1, 5, 9, 0).getTime());
  // After the window closes, the next day's window opens at 08:00.
  assert.strictEqual(nextFire(rule, local(2026, 1, 5, 23, 0)).getTime(), local(2026, 1, 6, 8, 0).getTime());
  const mondayOnly = { ...rule, days: [1] };
  assert.strictEqual(nextFire(mondayOnly, local(2026, 1, 6, 12, 0)).getTime(), local(2026, 1, 12, 8, 0).getTime());
});

test('describeRule renders each rule type', () => {
  assert.strictEqual(describeRule({ type: 'weekly', time: '08:30', days: ALL_DAYS }), 'at 08:30 every day');
  assert.strictEqual(describeRule({ type: 'weekly', time: '08:30', days: [1, 3] }), 'at 08:30 on days 1,3 (1=Mon)');
  assert.strictEqual(describeRule({ type: 'monthly', day: 31, time: '09:00' }), 'on day 31 of every month at 09:00');
  assert.strictEqual(
    describeRule({ type: 'interval', minutes: 30, start: '08:00', end: '23:00', days: [2] }),
    'every 30 min, 08:00-23:00 on days 2 (1=Mon)'
  );
  assert.strictEqual(describeRule({ type: 'once', at_ts: local(2026, 1, 5, 12, 0).getTime() }), 'once at 2026-01-05 12:00');
});

test('ruleFromArgs builds weekly, monthly and interval rules', () => {
  assert.deepStrictEqual(
    ruleFromArgs({ time: '8.30', days: '1,2' }),
    { type: 'weekly', time: '08:30', days: [1, 2] }
  );
  assert.deepStrictEqual(
    ruleFromArgs({ monthly_day: 31, time: '09:00' }),
    { type: 'monthly', day: 31, time: '09:00' }
  );
  assert.deepStrictEqual(
    ruleFromArgs({ every_minutes: 30, between: '08:00-23:00' }),
    { type: 'interval', minutes: 30, start: '08:00', end: '23:00', days: ALL_DAYS }
  );
  assert.throws(() => ruleFromArgs({ every_minutes: 2 }), /at least 5/);
  assert.throws(() => ruleFromArgs({ monthly_day: 40, time: '09:00' }), /monthly_day is 1-31/);
  assert.throws(() => ruleFromArgs({}), /say when/);
});

// ── quiet hours ────────────────────────────────────────────────────────────

test('quiet hours handle a window across midnight', () => {
  withTempEngine({ host: {} }, (engine) => {
    assert.strictEqual(engine.setQuietHours('23:00 - 07:00'), '23:00-07:00');
    assert.strictEqual(engine.inQuiet(local(2026, 1, 5, 23, 0)), true);
    assert.strictEqual(engine.inQuiet(local(2026, 1, 5, 23, 30)), true);
    assert.strictEqual(engine.inQuiet(local(2026, 1, 6, 0, 30)), true);
    assert.strictEqual(engine.inQuiet(local(2026, 1, 6, 6, 59)), true);
    assert.strictEqual(engine.inQuiet(local(2026, 1, 6, 7, 0)), false);
    assert.strictEqual(engine.inQuiet(local(2026, 1, 6, 12, 0)), false);

    assert.strictEqual(engine.setQuietHours('09:00-17:00'), '09:00-17:00');
    assert.strictEqual(engine.inQuiet(local(2026, 1, 5, 8, 59)), false);
    assert.strictEqual(engine.inQuiet(local(2026, 1, 5, 9, 0)), true);
    assert.strictEqual(engine.inQuiet(local(2026, 1, 5, 17, 0)), false);

    assert.strictEqual(engine.setQuietHours(''), '');
    assert.strictEqual(engine.inQuiet(local(2026, 1, 5, 12, 0)), false);
  });
});

// ── engine ─────────────────────────────────────────────────────────────────

test('an interval routine fires on the clock and advances', () => {
  let now = local(2026, 1, 5, 8, 0).getTime(); // Monday
  const clock = () => now;
  const said = [];
  const host = {
    ready: () => true,
    idleSeconds: () => 999,
    say: (text) => said.push(text),
    log: () => {},
  };
  withTempEngine({ host, clock }, (engine, filePath) => {
    const routine = engine.add({
      name: 'Water',
      kind: 'say',
      text: 'Drink water',
      trigger: {
        type: 'time',
        rule: { type: 'interval', minutes: 30, start: '08:00', end: '23:00', days: ALL_DAYS },
      },
    });
    assert.strictEqual(routine.next_ts, local(2026, 1, 5, 8, 30).getTime());

    now = local(2026, 1, 5, 8, 29).getTime();
    engine.tick();
    assert.deepStrictEqual(said, []);

    now = local(2026, 1, 5, 8, 30).getTime();
    engine.tick();
    assert.deepStrictEqual(said, ['Drink water']);
    assert.strictEqual(engine.get(routine.id).next_ts, local(2026, 1, 5, 9, 0).getTime());
    assert.strictEqual(engine.get(routine.id).runs, 1);
    assert.strictEqual(engine.get(routine.id).last_result, 'ran');

    // The store is on disk: a second engine sees the same routine and time.
    const reopened = createRoutineEngine({ filePath, host, clock, autostart: false });
    try {
      assert.strictEqual(reopened.list().length, 1);
      assert.strictEqual(reopened.get(routine.id).next_ts, local(2026, 1, 5, 9, 0).getTime());
    } finally {
      reopened.shutdown();
    }
  });
});

test('quiet hours hold back a quiet routine and advance it', () => {
  let now = local(2026, 1, 5, 8, 0).getTime();
  const clock = () => now;
  const said = [];
  const host = {
    ready: () => true,
    idleSeconds: () => 999,
    say: (text) => said.push(text),
    log: () => {},
  };
  withTempEngine({ host, clock }, (engine) => {
    engine.setQuietHours('08:00-09:00');
    const routine = engine.add({
      kind: 'say',
      text: 'Check in',
      quiet: true,
      trigger: {
        type: 'time',
        rule: { type: 'interval', minutes: 30, start: '08:00', end: '23:00', days: ALL_DAYS },
      },
    });

    now = local(2026, 1, 5, 8, 30).getTime();
    engine.tick();
    assert.deepStrictEqual(said, []);
    assert.strictEqual(engine.get(routine.id).last_result, 'skipped: held back by quiet hours');
    assert.strictEqual(engine.get(routine.id).next_ts, local(2026, 1, 5, 9, 0).getTime());

    now = local(2026, 1, 5, 9, 0).getTime();
    engine.tick();
    assert.deepStrictEqual(said, ['Check in']);
  });
});

test('a one-off removes itself after firing', () => {
  let now = local(2026, 1, 5, 8, 0).getTime();
  const clock = () => now;
  const said = [];
  const host = {
    ready: () => true,
    idleSeconds: () => 999,
    say: (text) => said.push(text),
    log: () => {},
  };
  withTempEngine({ host, clock }, (engine) => {
    const at = now + 60 * 1000;
    const routine = engine.add({
      kind: 'say',
      text: 'Ping',
      trigger: { type: 'time', rule: { type: 'once', at_ts: at } },
    });
    assert.strictEqual(engine.list().length, 1);

    now = at;
    engine.tick();
    assert.deepStrictEqual(said, ['Ping']);
    assert.strictEqual(engine.list().length, 0);
    assert.strictEqual(engine.get(routine.id), null);
  });
});

test('a startup routine fires once when the session starts awake', () => {
  let now = local(2026, 1, 5, 8, 0).getTime();
  const clock = () => now;
  const said = [];
  const host = {
    ready: () => true,
    idleSeconds: () => 999,
    say: (text) => said.push(text),
    log: () => {},
  };
  withTempEngine({ host, clock }, (engine) => {
    engine.add({ kind: 'say', text: 'Good morning', trigger: { type: 'startup' } });
    engine.tick(); // no session yet
    assert.deepStrictEqual(said, []);

    engine.sessionStarted(true);
    now += 1000;
    engine.tick();
    assert.deepStrictEqual(said, ['Good morning']);

    now += 60 * 1000;
    engine.tick(); // once per app run
    assert.deepStrictEqual(said, ['Good morning']);
  });
});

test('an idle routine respects its cooldown', () => {
  let now = local(2026, 1, 5, 8, 0).getTime();
  let idle = 20 * 60;
  const clock = () => now;
  const said = [];
  const host = {
    ready: () => true,
    idleSeconds: () => idle,
    say: (text) => said.push(text),
    log: () => {},
  };
  withTempEngine({ host, clock }, (engine) => {
    engine.add({ kind: 'say', text: 'Still there?', trigger: { type: 'idle', minutes: 15, cooldown: 30 } });

    engine.tick();
    assert.deepStrictEqual(said, ['Still there?']);

    now += 10 * 60 * 1000;
    idle += 10 * 60;
    engine.tick(); // inside the cooldown
    assert.deepStrictEqual(said, ['Still there?']);

    now += 21 * 60 * 1000;
    idle += 21 * 60;
    engine.tick();
    assert.deepStrictEqual(said, ['Still there?', 'Still there?']);
  });
});

// ── summary ────────────────────────────────────────────────────────────────

console.log(`\n${passed} passed, ${failures.length} failed`);
if (failures.length) {
  for (const { name, err } of failures) {
    console.error(`\nFAILED: ${name}`);
    console.error(err && err.stack ? err.stack : err);
  }
  process.exitCode = 1;
}
