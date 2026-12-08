'use strict';

// Routines: user-set reminders and recurring instructions.
//
// Port of the Mark-LVIII Python routines engine (core/routines/rules.py and
// core/routines/engine.py) to the Fonix main process.
//
// Timestamps in this JS port are epoch milliseconds (what Date.now and
// Date#getTime return); the Python original stored epoch seconds. Durations
// (grace, idle minutes, cooldowns) keep their original units: seconds where
// the Python used seconds, minutes where it used minutes.
//
// A routine is data, and nextFire always answers "the first moment strictly
// after this one", so a scheduler that was not running at 08:00 still knows
// at 08:20 that an 08:00 routine is due, and how late it is.

const fs = require('fs');
const path = require('path');
const crypto = require('crypto');

const ALL_DAYS = [1, 2, 3, 4, 5, 6, 7];
const KINDS = ['say', 'prompt', 'task', 'builtin'];
const GRACE = { say: 2 * 3600, prompt: 45 * 60, builtin: 45 * 60, task: 6 * 3600 };
const STARTUP_WINDOW = 3 * 60; // a startup routine that could not speak by then is skipped
const CALM_SECONDS = 10; // a timed routine does not cut into what the user is saying

const WEEKDAYS = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];
const MONTHS = ['January', 'February', 'March', 'April', 'May', 'June',
  'July', 'August', 'September', 'October', 'November', 'December'];

// ── helpers ────────────────────────────────────────────────────────────────

function pad2(value) {
  return String(value).padStart(2, '0');
}

function clone(value) {
  return JSON.parse(JSON.stringify(value));
}

function newId() {
  return 'r' + crypto.randomBytes(3).toString('hex');
}

function errorText(err) {
  if (err && err.message !== undefined && err.message !== null) return String(err.message);
  return String(err);
}

// Python int(): whole numbers only, no trailing garbage.
function parseIntText(text) {
  const value = String(text).trim();
  if (!/^[+-]?\d+$/.test(value)) return null;
  return parseInt(value, 10);
}

function intValue(value) {
  if (typeof value === 'number' && Number.isFinite(value)) return Math.trunc(value);
  const parsed = parseIntText(value);
  if (parsed === null) throw new Error(`'${value}' is not a whole number`);
  return parsed;
}

// ISO weekday: 1 = Monday ... 7 = Sunday.
function isoWeekday(date) {
  const day = date.getDay();
  return day === 0 ? 7 : day;
}

function sameDays(days, other) {
  return days.length === other.length && days.every((day, i) => day === other[i]);
}

function formatStamp(date) {
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ` +
    `${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
}

// ── rules (port of rules.py) ────────────────────────────────────────────────

// "8.30", "08:30", 830-ish values -> [hour, minute]. Throws a sentence the
// model can pass on to the user.
function parseHhmm(value) {
  const text = String(value == null ? '' : value).trim().replace(/\./g, ':');
  const colon = text.indexOf(':');
  const hourText = colon === -1 ? text : text.slice(0, colon);
  const minuteText = colon === -1 ? '' : text.slice(colon + 1);
  const hour = parseIntText(hourText);
  const minute = minuteText ? parseIntText(minuteText) : 0;
  if (hour === null || minute === null || hour < 0 || hour > 23 || minute < 0 || minute > 59) {
    throw new Error(`'${value}' is not a time of day (HH:MM)`);
  }
  return [hour, minute];
}

function hhmm(value) {
  const [hour, minute] = parseHhmm(value);
  return `${pad2(hour)}:${pad2(minute)}`;
}

// Days are ISO numbers, 1 = Monday ... 7 = Sunday. A day name is a word in
// exactly one language, so routines carry numbers.
function parseDays(value) {
  if (value == null || value === '' || (Array.isArray(value) && value.length === 0)) {
    return [...ALL_DAYS];
  }
  const items = Array.isArray(value) ? value : String(value).split(/[^\d]+/);
  const days = new Set();
  for (const item of items) {
    const text = String(item).trim();
    if (!/^\d+$/.test(text)) continue;
    const day = parseInt(text, 10);
    if (day >= 1 && day <= 7) days.add(day);
  }
  if (days.size === 0) throw new Error('days are numbers 1-7, where 1 is Monday');
  return [...days].sort((a, b) => a - b);
}

// The first moment strictly after `after` that `rule` fires, or null.
function nextFire(rule, after) {
  const r = rule && typeof rule === 'object' ? rule : {};
  const afterDate = after instanceof Date ? after : new Date(after);
  const afterMs = afterDate.getTime();
  const kind = r.type;

  if (kind === 'once') {
    const atMs = Number(r.at_ts);
    if (!Number.isFinite(atMs)) throw new Error("a once rule needs 'at_ts'");
    const at = new Date(atMs);
    return at.getTime() > afterMs ? at : null;
  }

  const days = new Set(Array.isArray(r.days) && r.days.length ? r.days : ALL_DAYS);

  if (kind === 'weekly') {
    const [hour, minute] = parseHhmm(r.time);
    for (let i = 0; i < 8; i += 1) {
      const cand = new Date(afterDate.getFullYear(), afterDate.getMonth(), afterDate.getDate() + i,
        hour, minute, 0, 0);
      if (cand.getTime() > afterMs && days.has(isoWeekday(cand))) return cand;
    }
    return null;
  }

  if (kind === 'monthly') {
    const [hour, minute] = parseHhmm(r.time);
    const want = intValue(r.day);
    let year = afterDate.getFullYear();
    let month = afterDate.getMonth();
    for (let i = 0; i < 14; i += 1) {
      // Day 31 means the month's last day in a shorter month.
      const lastDay = new Date(year, month + 1, 0).getDate();
      const day = Math.min(want, lastDay);
      const cand = new Date(year, month, day, hour, minute, 0, 0);
      if (cand.getTime() > afterMs) return cand;
      if (month === 11) {
        year += 1;
        month = 0;
      } else {
        month += 1;
      }
    }
    return null;
  }

  if (kind === 'interval') {
    const step = Math.max(5, intValue(r.minutes));
    const [startHour, startMinute] = parseHhmm(r.start || '00:00');
    const [endHour, endMinute] = parseHhmm(r.end || '23:59');
    for (let i = 0; i < 8; i += 1) {
      const base = new Date(afterDate.getFullYear(), afterDate.getMonth(), afterDate.getDate() + i,
        0, 0, 0, 0);
      if (!days.has(isoWeekday(base))) continue;
      const start = new Date(base.getFullYear(), base.getMonth(), base.getDate(),
        startHour, startMinute, 0, 0);
      const end = new Date(base.getFullYear(), base.getMonth(), base.getDate(),
        endHour, endMinute, 0, 0);
      let cand = start;
      if (afterMs >= start.getTime()) {
        const done = Math.floor((afterMs - start.getTime()) / (step * 60 * 1000)) + 1;
        cand = new Date(start.getTime() + step * done * 60 * 1000);
      }
      if (start.getTime() <= cand.getTime() && cand.getTime() <= end.getTime() &&
          cand.getTime() > afterMs) {
        return cand;
      }
    }
    return null;
  }

  return null;
}

function describeRule(rule) {
  const r = rule && typeof rule === 'object' ? rule : {};
  const kind = r.type;
  const days = Array.isArray(r.days) && r.days.length ? [...r.days] : [...ALL_DAYS];
  const on = sameDays(days, ALL_DAYS) ? '' : ` on days ${days.join(',')} (1=Mon)`;
  if (kind === 'once') return `once at ${formatStamp(new Date(Number(r.at_ts)))}`;
  if (kind === 'weekly') return `at ${r.time}` + (on || ' every day');
  if (kind === 'monthly') return `on day ${r.day} of every month at ${r.time}`;
  if (kind === 'interval') {
    return `every ${r.minutes} min, ${r.start || '00:00'}-${r.end || '23:59'}${on}`;
  }
  return String(kind);
}

// A tool call's WHEN fields as a rule. Throws a sentence the model can pass
// on to the user.
function ruleFromArgs(args) {
  const a = args && typeof args === 'object' ? args : {};
  const days = parseDays(a.days);
  const timeOfDay = a.time || a.daily;

  if (a.every_minutes) {
    const minutes = intValue(a.every_minutes);
    if (minutes < 5) throw new Error('every_minutes must be at least 5');
    let start = '00:00';
    let end = '23:59';
    if (a.between) {
      const text = String(a.between).replace(/ /g, '');
      const dash = text.indexOf('-');
      const first = dash === -1 ? text : text.slice(0, dash);
      const last = dash === -1 ? '' : text.slice(dash + 1);
      start = hhmm(first);
      end = hhmm(last);
    }
    return { type: 'interval', minutes, start, end, days };
  }

  if (a.monthly_day) {
    const day = intValue(a.monthly_day);
    if (!(day >= 1 && day <= 31)) throw new Error('monthly_day is 1-31');
    if (!timeOfDay) throw new Error('a monthly routine needs a time (HH:MM)');
    return { type: 'monthly', day, time: hhmm(timeOfDay) };
  }

  if (timeOfDay) {
    return { type: 'weekly', time: hhmm(timeOfDay), days };
  }

  if (a.at) {
    const text = String(a.at).trim().replace(/T/g, ' ');
    const match = /^(\d{1,4})-(\d{1,2})-(\d{1,2}) (\d{1,2}):(\d{1,2})$/.exec(text);
    if (match) {
      const year = Number(match[1]);
      const month = Number(match[2]) - 1;
      const day = Number(match[3]);
      const hour = Number(match[4]);
      const minute = Number(match[5]);
      const when = new Date(year, month, day, hour, minute, 0, 0);
      // strptime rejects impossible dates; the Date constructor rolls them over.
      if (when.getFullYear() === year && when.getMonth() === month && when.getDate() === day &&
          when.getHours() === hour && when.getMinutes() === minute) {
        return { type: 'once', at_ts: when.getTime() };
      }
    }
    throw new Error("'at' must be 'YYYY-MM-DD HH:MM'");
  }

  throw new Error("say when: 'at' for once, 'time' (+ 'days') to repeat, " +
    "'monthly_day' + 'time', 'every_minutes' (+ 'between'), or on = startup | idle");
}

// ── engine (port of engine.py) ──────────────────────────────────────────────

function createRoutineEngine(options) {
  const opts = options && typeof options === 'object' ? options : {};
  if (!opts.filePath) throw new Error('createRoutineEngine requires filePath');
  const filePath = String(opts.filePath);
  const host = opts.host && typeof opts.host === 'object' ? opts.host : {};
  const clock = typeof opts.clock === 'function' ? opts.clock : Date.now;
  const tickMs = Number.isFinite(Number(opts.tickMs)) && Number(opts.tickMs) > 0
    ? Number(opts.tickMs)
    : 5000;
  const log = typeof opts.log === 'function' ? opts.log : () => {};
  const autostart = opts.autostart !== false;

  // ── storage ──
  function loadDoc() {
    let doc = null;
    try {
      doc = JSON.parse(fs.readFileSync(filePath, 'utf8'));
    } catch {
      doc = null;
    }
    if (!doc || typeof doc !== 'object' || Array.isArray(doc)) doc = {};
    if (doc.version == null) doc.version = 1;
    if (typeof doc.quiet_hours !== 'string') doc.quiet_hours = '';
    if (!Array.isArray(doc.routines)) doc.routines = [];
    return doc;
  }

  const doc = loadDoc();

  // Atomic write: a crash mid-save leaves the old file, never half a file.
  function save() {
    const dir = path.dirname(filePath);
    fs.mkdirSync(dir, { recursive: true });
    const tmp = `${filePath}.tmp`;
    fs.writeFileSync(tmp, JSON.stringify(doc, null, 2), 'utf8');
    fs.renameSync(tmp, filePath);
  }

  function find(id) {
    return doc.routines.find((r) => r && r.id === id) || null;
  }

  // ── host calls ──
  function hostCall(method, args, fallback) {
    const fn = host && typeof host[method] === 'function' ? host[method] : null;
    if (!fn) return fallback;
    try {
      const out = fn.apply(host, args || []);
      return out === undefined ? fallback : out;
    } catch (err) {
      log(`[Routines] host.${method} failed: ${errorText(err)}`);
      return fallback;
    }
  }

  // A failure here is the routine's result, so runNow can report it.
  function hostDirect(method, args) {
    const fn = host && typeof host[method] === 'function' ? host[method] : null;
    if (!fn) throw new Error(`host.${method} is not available`);
    return fn.apply(host, args);
  }

  function grace(r) {
    return Object.prototype.hasOwnProperty.call(GRACE, r.kind) ? GRACE[r.kind] : GRACE.say;
  }

  // ── triggers ──
  function checkTrigger(trigger) {
    const t = trigger && typeof trigger === 'object' ? trigger : {};
    if (t.type === 'startup') return { type: 'startup' };
    if (t.type === 'idle') {
      return {
        type: 'idle',
        minutes: Math.max(1, intValue(t.minutes || 15)),
        cooldown: Math.max(1, intValue(t.cooldown || 20)),
      };
    }
    if (t.type === 'time' && t.rule && typeof t.rule === 'object' && !Array.isArray(t.rule)) {
      const rule = { ...t.rule };
      nextFire(rule, new Date(clock())); // raises on a malformed rule
      return { type: 'time', rule };
    }
    throw new Error('trigger must be time (with a rule), startup or idle');
  }

  function promptText(r) {
    const dt = new Date(clock());
    const stamp = `${WEEKDAYS[dt.getDay()]} ${pad2(dt.getDate())} ${MONTHS[dt.getMonth()]} ` +
      `${dt.getFullYear()}, ${pad2(dt.getHours())}:${pad2(dt.getMinutes())}`;
    return `[ROUTINE '${r.name}' — set up by the user earlier; nobody asked just now]\n` +
      `It is ${stamp} for the user.\n` +
      `${r.text}\n` +
      'Do it now. Speak to the user in their own language, and use your tools if the ' +
      'instruction needs them. Keep it brief unless it asks for detail.';
  }

  // ── firing ──
  let firingRoutine = null;

  function fire(r, manual) {
    const kind = r.kind;
    firingRoutine = r;
    let result;
    try {
      if (kind === 'say') {
        hostDirect('say', [r.text]);
      } else if (kind === 'prompt') {
        hostDirect('prompt', [promptText(r)]);
      } else if (kind === 'task') {
        const minutes = intValue(r.minutes == null || r.minutes === '' ? 10 : r.minutes);
        hostDirect('startTask', [r.text, r.agent || 'general', minutes, r.deliver || 'voice']);
      } else {
        hostDirect('builtin', [r.builtin, { ...(r.options || {}) }]);
      }
      result = 'ran';
    } catch (err) {
      const name = (err && err.name) || 'Error';
      result = `failed: ${name}: ${errorText(err)}`;
      log(`[Routines] '${r.name}' ${result}`);
    } finally {
      firingRoutine = null;
    }
    if (!r.system || manual) hostCall('log', [`SYS: Routine — ${r.name}`]);
    const live = find(r.id);
    if (live) {
      live.last_run = clock();
      live.runs = (Number(live.runs) || 0) + 1;
      live.last_result = result;
      save();
    }
    return result;
  }

  // ── scheduler ──
  function tickTime(r, now, dt, ready) {
    const nxt = Number(r.next_ts) || 0;
    if (!nxt) {
      advance(r.id, dt);
      return;
    }
    if (now < nxt) return;
    const late = now - nxt;
    if (r.quiet && inQuiet(dt)) {
      advance(r.id, dt, 'held back by quiet hours');
      return;
    }
    if (late > grace(r) * 1000) {
      advance(r.id, dt, `missed by ${Math.round(late / 60000)} min`);
      return;
    }
    if (r.kind !== 'task' && !ready) return; // wait for the assistant, within grace
    fire(r);
    advance(r.id, dt);
  }

  function advance(id, dt, note) {
    const r = find(id);
    if (!r) return;
    if (note) {
      log(`[Routines] '${r.name}' skipped — ${note}`);
      r.last_result = `skipped: ${note}`;
    }
    const nxt = nextFire(r.trigger.rule, dt);
    if (!nxt) {
      if (r.system) r.enabled = false;
      else doc.routines = doc.routines.filter((x) => x !== r); // a one-off that has happened
    } else {
      r.next_ts = nxt.getTime();
    }
    save();
  }

  let ticking = false;

  function tick() {
    if (ticking) return;
    ticking = true;
    try {
      const now = clock();
      const dt = new Date(now);
      const ready = Boolean(hostCall('ready', [], false));
      const idle = Number(hostCall('idleSeconds', [], 0)) || 0;
      for (const r of list()) {
        if (!r.enabled) continue;
        const t = r.trigger && r.trigger.type;
        if (t === 'startup') {
          if (startupDone.has(r.id) || sessionAt === null) continue;
          if (!startupAwake) {
            startupDone.add(r.id);
          } else if (ready) {
            startupDone.add(r.id);
            fire(r);
          } else if (clock() - sessionAt > STARTUP_WINDOW * 1000) {
            startupDone.add(r.id);
            log(`[Routines] '${r.name}' skipped: the assistant was not ready after start`);
          }
        } else if (t === 'idle') {
          if (!ready || (r.quiet && inQuiet(dt))) continue;
          const trig = r.trigger;
          if (idle < trig.minutes * 60) continue;
          const nowMs = clock();
          const last = idleLast.get(r.id);
          if (last !== undefined && nowMs - last < trig.cooldown * 60 * 1000) continue;
          idleLast.set(r.id, nowMs);
          fire(r);
        } else if (t === 'time') {
          tickTime(r, now, dt, ready && idle >= CALM_SECONDS);
        }
      }
    } finally {
      ticking = false;
    }
  }

  // ── lifecycle ──
  let timer = null;
  let started = false;
  let stopped = false;

  function schedule(delay) {
    if (stopped) return;
    if (timer) clearTimeout(timer);
    timer = setTimeout(loop, delay);
    if (timer && typeof timer.unref === 'function') timer.unref();
  }

  function loop() {
    timer = null;
    if (stopped) return;
    try {
      tick();
    } catch (err) {
      log(`[Routines] tick failed: ${errorText(err)}`);
    }
    if (!stopped) schedule(tickMs);
  }

  function start() {
    if (started) return;
    stopped = false;
    started = true;
    schedule(0);
  }

  function shutdown() {
    stopped = true;
    started = false;
    if (timer) clearTimeout(timer);
    timer = null;
  }

  // Look again now: the assistant just became able to speak, say.
  function poke() {
    if (!started || stopped || ticking) return;
    schedule(0);
  }

  let sessionAt = null;
  let startupAwake = false;
  const startupDone = new Set();
  const idleLast = new Map();

  // The assistant connected. Only the first connect of a run counts as
  // starting: a reconnect is not a new morning. Coming up asleep (wake-word
  // mode) skips the startup routines.
  function sessionStarted(awake) {
    if (sessionAt === null) {
      sessionAt = clock();
      startupAwake = Boolean(awake);
    }
    poke();
  }

  // ── public surface ──
  function list() {
    return doc.routines.map((r) => clone(r));
  }

  function get(id) {
    const r = find(id);
    return r ? clone(r) : null;
  }

  function findBuiltin(name) {
    const r = doc.routines.find((x) => x && x.builtin === name) || null;
    return r ? clone(r) : null;
  }

  function add(fields) {
    const f = fields && typeof fields === 'object' ? fields : {};
    const kind = String(f.kind || '');
    if (!KINDS.includes(kind)) throw new Error(`kind must be one of ${KINDS.join(', ')}`);
    const text = f.text == null ? '' : String(f.text);
    if (kind !== 'builtin' && !text.trim()) {
      throw new Error('a routine needs the text it says or the instruction it carries out');
    }
    const trigger = checkTrigger(f.trigger || {});
    const routine = {
      id: newId(),
      name: String(f.name || text || f.builtin || '').split(/\s+/).filter(Boolean).join(' ').slice(0, 80),
      kind,
      builtin: f.builtin ? String(f.builtin) : '',
      text: text.trim(),
      trigger,
      options: f.options && typeof f.options === 'object' && !Array.isArray(f.options)
        ? { ...f.options }
        : {},
      deliver: ['voice', 'panel', 'silent'].includes(f.deliver) ? f.deliver : 'voice',
      agent: f.agent ? String(f.agent) : 'general',
      minutes: Math.max(1, Math.min(720, intValue(f.minutes || 10))),
      quiet: f.quiet == null ? trigger.type === 'idle' : Boolean(f.quiet),
      system: Boolean(f.system),
      enabled: f.enabled === undefined ? true : Boolean(f.enabled),
      source: f.source ? String(f.source) : '',
      created: clock(),
      next_ts: 0,
      last_run: 0,
      runs: 0,
      last_result: '',
    };
    if (trigger.type === 'time') {
      if (f.next_ts) {
        routine.next_ts = Number(f.next_ts);
      } else {
        const nxt = nextFire(trigger.rule, new Date(clock()));
        if (!nxt) throw new Error('that time has already passed');
        routine.next_ts = nxt.getTime();
      }
    }
    doc.routines.push(routine);
    save();
    poke();
    return clone(routine);
  }

  function update(id, fields) {
    const f = fields && typeof fields === 'object' ? fields : {};
    const r = find(id);
    if (!r) throw new Error('no routine with that id');
    if (f.trigger) {
      r.trigger = checkTrigger(f.trigger);
      r.next_ts = 0;
    }
    if (f.options) {
      r.options = { ...(r.options || {}), ...(f.options && typeof f.options === 'object' ? f.options : {}) };
    }
    const wasEnabled = Boolean(f.enabled);
    for (const key of ['name', 'text', 'deliver', 'agent', 'minutes', 'quiet', 'enabled']) {
      if (f[key] !== undefined && f[key] !== null) r[key] = f[key];
    }
    if (r.trigger.type === 'time' && (!r.next_ts || wasEnabled)) {
      const nxt = nextFire(r.trigger.rule, new Date(clock()));
      if (!nxt) throw new Error('that time has already passed');
      r.next_ts = nxt.getTime();
    }
    save();
    poke();
    return clone(r);
  }

  function remove(id) {
    const r = find(id);
    if (!r) return false;
    if (r.system) throw new Error('a built-in routine can be turned off, not deleted');
    doc.routines = doc.routines.filter((x) => x !== r);
    save();
    return true;
  }

  function runNow(id) {
    const r = get(id);
    if (!r) throw new Error('no routine with that id');
    return fire(r, true);
  }

  function quietHours() {
    return doc.quiet_hours || '';
  }

  function setQuietHours(between) {
    let text = String(between == null ? '' : between).replace(/ /g, '');
    if (text) {
      const dash = text.indexOf('-');
      if (dash === -1) throw new Error("quiet hours are 'HH:MM-HH:MM'");
      text = `${hhmm(text.slice(0, dash))}-${hhmm(text.slice(dash + 1))}`;
    }
    doc.quiet_hours = text;
    save();
    return text;
  }

  // One window for the whole app, off by default. Handles a window that
  // crosses midnight (23:00-07:00).
  function inQuiet(date) {
    const q = quietHours();
    if (!q) return false;
    const dash = q.indexOf('-');
    const [startHour, startMinute] = parseHhmm(q.slice(0, dash));
    const [endHour, endMinute] = parseHhmm(q.slice(dash + 1));
    const now = date.getHours() * 60 + date.getMinutes();
    const start = startHour * 60 + startMinute;
    const end = endHour * 60 + endMinute;
    return start < end ? (now >= start && now < end) : (now >= start || now < end);
  }

  function describe(r) {
    const t = r && r.trigger ? r.trigger : {};
    if (t.type === 'startup') return 'when the assistant starts';
    if (t.type === 'idle') {
      return `after ${t.minutes} min of quiet, at most every ${t.cooldown} min`;
    }
    if (t.type === 'time') return describeRule(t.rule || {});
    return '';
  }

  function markSeeded() {
    doc.seeded = true;
    save();
  }

  function firing() {
    return firingRoutine ? clone(firingRoutine) : null;
  }

  const engine = {
    filePath,
    list,
    get,
    findBuiltin,
    add,
    update,
    remove,
    runNow,
    quietHours,
    setQuietHours,
    inQuiet,
    describe,
    tick,
    start,
    shutdown,
    poke,
    sessionStarted,
    markSeeded,
    firing,
    promptText,
  };
  Object.defineProperty(engine, 'seeded', {
    enumerable: true,
    get: () => Boolean(doc.seeded),
  });

  if (autostart) start();
  return engine;
}

module.exports = {
  ALL_DAYS,
  KINDS,
  GRACE,
  STARTUP_WINDOW,
  CALM_SECONDS,
  parseHhmm,
  hhmm,
  parseDays,
  nextFire,
  describeRule,
  ruleFromArgs,
  createRoutineEngine,
};
