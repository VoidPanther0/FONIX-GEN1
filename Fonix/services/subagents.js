'use strict';

const fs = require('fs');
const path = require('path');
const crypto = require('crypto');

const PROVIDERS = ['gemini', 'openrouter', 'openai', 'groq', 'grok', 'nvidia'];
const MAX_TASK_LENGTH = 12000;
const MAX_CONCURRENT_RUNS = 6;
const REQUEST_TIMEOUT_MS = 120000;
const FINISHED_RUN_TTL_MS = 30 * 60 * 1000;
const FINISHED_RUN_MAX = 100;
const MAX_ERROR_LENGTH = 500;

const DEFAULT_PROFILES = [
  {
    id: 'planner',
    name: 'Atlas',
    role: 'Planner',
    provider: 'gemini',
    model: 'gemini-3.8-flash',
    accent: '#22d3ee',
    enabled: true,
    systemPrompt: 'You are Atlas, a planning subagent. Break goals into clear, ordered steps, surface dependencies and risks, and produce a concise actionable plan.'
  },
  {
    id: 'researcher',
    name: 'Scout',
    role: 'Researcher',
    provider: 'gemini',
    model: 'gemini-3.5-flash-lite',
    accent: '#34d399',
    enabled: true,
    systemPrompt: 'You are Scout, a research subagent. Gather relevant facts, compare options, and report findings with clear evidence and caveats.'
  },
  {
    id: 'coder',
    name: 'Forge',
    role: 'Coder',
    provider: 'openrouter',
    model: 'anthropic/claude-sonnet-4.5',
    accent: '#fbbf24',
    enabled: true,
    systemPrompt: 'You are Forge, a coding subagent. Write correct, minimal, maintainable code and explain important implementation choices briefly.'
  },
  {
    id: 'reviewer',
    name: 'Sentinel',
    role: 'Reviewer',
    provider: 'openai',
    model: 'gpt-5.6-luna',
    accent: '#a78bfa',
    enabled: true,
    systemPrompt: 'You are Sentinel, a review subagent. Inspect work for bugs, regressions, missing edge cases, and security issues. Be direct and specific.'
  },
  {
    id: 'writer',
    name: 'Echo',
    role: 'Writer',
    provider: 'groq',
    model: 'llama-3.3-70b-versatile',
    accent: '#f472b6',
    enabled: true,
    systemPrompt: 'You are Echo, a writing subagent. Produce clear, polished, user-ready text that matches the requested tone and purpose.'
  },
  {
    id: 'analyst',
    name: 'Nova',
    role: 'Analyst',
    provider: 'grok',
    model: 'grok-4',
    accent: '#60a5fa',
    enabled: true,
    systemPrompt: 'You are Nova, an analysis subagent. Reason through data and tradeoffs, identify patterns, and give a grounded recommendation.'
  }
];

const ACCENTS = ['#22d3ee', '#34d399', '#fbbf24', '#a78bfa', '#f472b6', '#60a5fa', '#fb923c', '#f87171'];

function clone(value) {
  return JSON.parse(JSON.stringify(value));
}

function makeId(prefix) {
  return `${prefix}_${crypto.randomBytes(8).toString('hex')}`;
}

function asString(value) {
  return typeof value === 'string' ? value : '';
}

function asObject(value) {
  return value && typeof value === 'object' && !Array.isArray(value) ? value : {};
}

function safeErrorMessage(err, keys) {
  let msg = '';
  if (err && typeof err.message === 'string') msg = err.message;
  else if (typeof err === 'string') msg = err;
  else {
    try { msg = JSON.stringify(err); } catch { msg = String(err); }
  }
  msg = String(msg || 'Unknown error');
  // redact common key-like patterns and any literal key values
  msg = msg.replace(/Bearer\s+[A-Za-z0-9._\-]+/gi, 'Bearer [REDACTED]');
  msg = msg.replace(/(api[_-]?key|key|token|authorization)["'=:\s]+[A-Za-z0-9._\-]{12,}/gi, '$1=[REDACTED]');
  msg = msg.replace(/[?&]key=[^&\s]+/gi, '?key=[REDACTED]');
  for (const value of Object.values(keys || {})) {
    if (typeof value === 'string' && value.trim().length >= 8) {
      msg = msg.split(value).join('[REDACTED]');
    }
  }
  if (msg.length > MAX_ERROR_LENGTH) msg = msg.slice(0, MAX_ERROR_LENGTH) + '...';
  return msg;
}

function normalizeUsage(raw) {
  const usage = raw && typeof raw === 'object' ? raw : {};
  const promptTokens = Number(usage.promptTokens || usage.prompt_tokens || 0) || 0;
  const completionTokens = Number(usage.completionTokens || usage.completion_tokens || 0) || 0;
  const totalTokens = Number(usage.totalTokens || usage.total_tokens || (promptTokens + completionTokens)) || 0;
  return {
    promptTokens: Math.max(0, Math.floor(promptTokens)),
    completionTokens: Math.max(0, Math.floor(completionTokens)),
    totalTokens: Math.max(0, Math.floor(totalTokens))
  };
}

function defaultStats() {
  return { runs: 0, completed: 0, failed: 0, tokens: 0, costUsd: 0 };
}

function normalizeProfile(input, defaults) {
  const src = asObject(input);
  const base = asObject(defaults);
  const id = asString(src.id).trim() || asString(base.id).trim();
  const provider = PROVIDERS.includes(src.provider) ? src.provider : base.provider;
  const model = asString(src.model).trim() || base.model;
  const name = asString(src.name).trim() || base.name;
  const role = asString(src.role).trim() || base.role;
  const accent = asString(src.accent).trim() || base.accent;
  const systemPrompt = asString(src.systemPrompt).trim() || base.systemPrompt;
  const skills = Array.isArray(src.skills)
    ? src.skills.filter((s) => typeof s === 'string' && s.trim()).map((s) => s.trim()).slice(0, 12)
    : Array.isArray(base.skills)
      ? base.skills.filter((s) => typeof s === 'string' && s.trim()).slice(0, 12)
      : [];
  const enabled = typeof src.enabled === 'boolean' ? src.enabled : Boolean(base.enabled);
  const statsSrc = asObject(src.stats);
  const statsBase = asObject(base.stats);
  const stats = {
    runs: Math.max(0, Number(statsSrc.runs ?? statsBase.runs ?? 0) || 0),
    completed: Math.max(0, Number(statsSrc.completed ?? statsBase.completed ?? 0) || 0),
    failed: Math.max(0, Number(statsSrc.failed ?? statsBase.failed ?? 0) || 0),
    tokens: Math.max(0, Number(statsSrc.tokens ?? statsBase.tokens ?? 0) || 0),
    costUsd: Math.max(0, Number(statsSrc.costUsd ?? statsBase.costUsd ?? 0) || 0)
  };
  return { id, name, role, provider, model, accent, enabled, systemPrompt, skills, stats };
}

function buildDefaultState(defaults = DEFAULT_PROFILES) {
  return {
    version: 1,
    profiles: defaults.map((p) => normalizeProfile(p, { ...p, stats: defaultStats() }))
  };
}

function loadState(filePath, log, defaults = DEFAULT_PROFILES) {
  const base = Array.isArray(defaults) ? defaults : DEFAULT_PROFILES;
  try {
    if (!fs.existsSync(filePath)) return buildDefaultState(base);
    const raw = fs.readFileSync(filePath, 'utf8');
    const parsed = JSON.parse(raw);
    const srcProfiles = Array.isArray(parsed && parsed.profiles) ? parsed.profiles : [];
    const byId = new Map();
    for (const p of srcProfiles) {
      const obj = asObject(p);
      if (typeof obj.id === 'string' && obj.id) byId.set(obj.id, obj);
    }
    // Keep every saved profile (the user may have added their own), and fill in
    // any built-in default that was never saved.
    const profiles = [];
    for (const def of base) {
      profiles.push(normalizeProfile(byId.get(def.id) || def, { ...def, stats: defaultStats() }));
      byId.delete(def.id);
    }
    for (const saved of byId.values()) {
      profiles.push(
        normalizeProfile(saved, {
          id: saved.id,
          name: 'Agent',
          role: 'Assistant',
          provider: 'gemini',
          model: '',
          accent: '#22d3ee',
          enabled: true,
          systemPrompt: 'You are a helpful subagent.',
          stats: defaultStats()
        })
      );
    }
    return { version: 1, profiles };
  } catch (err) {
    if (typeof log === 'function') log(`[subagents] failed to load state: ${err && err.message}`);
    return buildDefaultState(base);
  }
}

function atomicWriteJson(filePath, value) {
  const dir = path.dirname(filePath);
  fs.mkdirSync(dir, { recursive: true });
  const tmp = `${filePath}.${process.pid}.${Date.now()}.tmp`;
  fs.writeFileSync(tmp, JSON.stringify(value, null, 2), 'utf8');
  fs.renameSync(tmp, filePath);
}

function providerEndpoint(provider, model, apiKey) {
  switch (provider) {
    case 'gemini':
      return `https://generativelanguage.googleapis.com/v1beta/models/${encodeURIComponent(model)}:generateContent?key=${encodeURIComponent(apiKey)}`;
    case 'openrouter':
      return 'https://openrouter.ai/api/v1/chat/completions';
    case 'openai':
      return 'https://api.openai.com/v1/chat/completions';
    case 'groq':
      return 'https://api.groq.com/openai/v1/chat/completions';
    case 'grok':
      return 'https://api.x.ai/v1/chat/completions';
    case 'nvidia':
      return 'https://integrate.api.nvidia.com/v1/chat/completions';
    default:
      throw new Error(`unsupported_provider:${provider}`);
  }
}

function buildRequest({ profile, task, apiKey }) {
  const { provider, model } = profile;
  const skillLine =
    Array.isArray(profile.skills) && profile.skills.length
      ? `Your skills: ${profile.skills.join(', ')}. Use them when they fit the task.`
      : '';
  const systemPrompt = [profile.systemPrompt, skillLine].filter(Boolean).join('\n\n');
  const url = providerEndpoint(provider, model, apiKey);
  const headers = { 'Content-Type': 'application/json' };
  let body;

  if (provider === 'gemini') {
    body = {
      systemInstruction: { parts: [{ text: systemPrompt }] },
      contents: [{ role: 'user', parts: [{ text: task }] }],
      generationConfig: { temperature: 0.4, maxOutputTokens: 2048 }
    };
  } else {
    headers.Authorization = `Bearer ${apiKey}`;
    if (provider === 'openrouter') {
      headers['HTTP-Referer'] = 'https://fonix.ai';
      headers['X-Title'] = 'Fonix';
    }
    if (provider === 'nvidia') {
      headers.Accept = 'application/json';
    }
    body = {
      model,
      messages: [
        { role: 'system', content: systemPrompt },
        { role: 'user', content: task }
      ],
      temperature: 0.4,
      max_tokens: 2048
    };
  }

  return { url, headers, body };
}

function extractGeminiText(data) {
  const candidates = Array.isArray(data && data.candidates) ? data.candidates : [];
  const first = candidates[0] && candidates[0].content;
  const parts = Array.isArray(first && first.parts) ? first.parts : [];
  const text = parts.map((p) => (p && typeof p.text === 'string' ? p.text : '')).filter(Boolean).join('');
  const usageMeta = asObject(data && data.usageMetadata);
  return {
    text,
    usage: {
      promptTokens: Number(usageMeta.promptTokenCount || 0) || 0,
      completionTokens: Number(usageMeta.candidatesTokenCount || 0) || 0,
      totalTokens: Number(usageMeta.totalTokenCount || 0) || 0
    }
  };
}

function extractChatText(data) {
  const choices = Array.isArray(data && data.choices) ? data.choices : [];
  const message = choices[0] && choices[0].message;
  let text = '';
  if (message && typeof message.content === 'string') {
    text = message.content;
  } else if (message && Array.isArray(message.content)) {
    text = message.content.map((part) => {
      if (typeof part === 'string') return part;
      if (part && typeof part.text === 'string') return part.text;
      return '';
    }).join('');
  }
  const usage = asObject(data && data.usage);
  return {
    text,
    usage: {
      promptTokens: Number(usage.prompt_tokens || 0) || 0,
      completionTokens: Number(usage.completion_tokens || 0) || 0,
      totalTokens: Number(usage.total_tokens || 0) || 0
    }
  };
}

async function readBodySnippet(response) {
  try {
    const text = await response.text();
    if (!text) return '';
    return text.length > 500 ? text.slice(0, 500) + '...' : text;
  } catch {
    return '';
  }
}

function createSubagentManager(options) {
  const opts = asObject(options);
  const dataDir = asString(opts.dataDir).trim();
  if (!dataDir) throw new Error('dataDir is required');
  const getKeys = typeof opts.getKeys === 'function' ? opts.getKeys : () => ({});
  const emit = typeof opts.emit === 'function' ? opts.emit : () => {};
  const log = typeof opts.log === 'function' ? opts.log : () => {};
  const fetchImpl = typeof opts.fetchImpl === 'function' ? opts.fetchImpl : global.fetch;
  const now = typeof opts.now === 'function' ? opts.now : () => Date.now();
  const defaults = Array.isArray(opts.defaultProfiles) ? opts.defaultProfiles : DEFAULT_PROFILES;

  if (typeof fetchImpl !== 'function') throw new Error('fetch is not available');

  const statePath = path.join(dataDir, 'subagents.json');
  const state = loadState(statePath, log, defaults);
  const activeRuns = new Map(); // runId -> { run, controller, agentId }
  const runsById = new Map(); // runId -> run (active or finished, bounded)
  const activeByAgent = new Map(); // agentId -> runId

  function persist() {
    try {
      atomicWriteJson(statePath, {
        version: 1,
        profiles: state.profiles.map((p) => normalizeProfile(p, p))
      });
    } catch (err) {
      log(`[subagents] persist failed: ${err && err.message}`);
    }
  }

  function keysSnapshot() {
    let keys = {};
    try { keys = asObject(getKeys()); } catch { keys = {}; }
    const out = {};
    for (const provider of PROVIDERS) {
      const value = keys[provider];
      out[provider] = typeof value === 'string' ? value.trim().length > 0 : Boolean(value);
    }
    return out;
  }

  function keyForProvider(provider) {
    let keys = {};
    try { keys = asObject(getKeys()); } catch { keys = {}; }
    const value = keys[provider];
    return typeof value === 'string' ? value.trim() : (value ? String(value) : '');
  }

  function pruneFinishedRuns() {
    const cutoff = now() - FINISHED_RUN_TTL_MS;
    for (const [id, run] of runsById.entries()) {
      if (activeRuns.has(id)) continue;
      const updatedAt = Number(run.updatedAt || 0) || 0;
      if (updatedAt < cutoff) runsById.delete(id);
    }
    // bound total finished runs
    const finished = [];
    for (const [id] of runsById.entries()) {
      if (!activeRuns.has(id)) finished.push(id);
    }
    if (finished.length > FINISHED_RUN_MAX) {
      const toDelete = finished.slice(0, finished.length - FINISHED_RUN_MAX);
      for (const id of toDelete) runsById.delete(id);
    }
  }

  function rememberRun(run) {
    runsById.set(run.id, run);
    pruneFinishedRuns();
  }

  function getProfile(agentId) {
    return state.profiles.find((p) => p.id === agentId) || null;
  }

  function pushMessage(run, text) {
    run.messages.push({ at: now(), text: String(text) });
    run.updatedAt = now();
  }

  function emitEvent(event) {
    try { emit(event); } catch (err) { log(`[subagents] emit error: ${err && err.message}`); }
  }

  function snapshotRun(run) {
    return clone(run);
  }

  function finalizeRun(run, status, patch) {
    Object.assign(run, patch || {}, { status, updatedAt: now() });
    activeRuns.delete(run.id);
    if (activeByAgent.get(run.agentId) === run.id) activeByAgent.delete(run.agentId);
    rememberRun(run);
    pruneFinishedRuns();
  }

  async function executeRun(run, profile, apiKey) {
    const controller = activeRuns.get(run.id) && activeRuns.get(run.id).controller;
    if (!controller) return;

    // cancel() may land between run() and this microtask; honour it before fetch.
    if (controller.signal && controller.signal.aborted) {
      pushMessage(run, 'Cancelled');
      finalizeRun(run, 'cancelled', { error: null });
      emitEvent({ type: 'subagent:cancelled', run: snapshotRun(run) });
      return;
    }

    pushMessage(run, 'Request started');
    emitEvent({ type: 'subagent:progress', run: snapshotRun(run) });

    const timeout = setTimeout(() => {
      try { controller.abort(new Error('timeout')); } catch { controller.abort(); }
    }, REQUEST_TIMEOUT_MS);

    try {
      const { url, headers, body } = buildRequest({ profile, task: run.task, apiKey });
      const response = await fetchImpl(url, {
        method: 'POST',
        headers,
        body: JSON.stringify(body),
        signal: controller.signal
      });

      if (!response || typeof response.ok !== 'boolean') {
        throw new Error(`${profile.provider}_invalid_response`);
      }

      if (!response.ok) {
        const snippet = await readBodySnippet(response);
        const err = new Error(`${profile.provider}_http_${response.status}: ${snippet}`);
        throw err;
      }

      const data = await response.json();
      const parsed = profile.provider === 'gemini' ? extractGeminiText(data) : extractChatText(data);
      const finalText = asString(parsed.text).trim() || 'No text returned.';
      const usage = normalizeUsage(parsed.usage);

      profile.stats.runs += 1;
      profile.stats.completed += 1;
      profile.stats.tokens += usage.totalTokens;
      pushMessage(run, 'Response received');
      finalizeRun(run, 'completed', { finalText, error: null, usage });
      persist();
      emitEvent({ type: 'subagent:progress', run: snapshotRun(run) });
      emitEvent({ type: 'subagent:completed', run: snapshotRun(run) });
    } catch (err) {
      const aborted = controller.signal && controller.signal.aborted;
      const reason = controller.signal && controller.signal.reason;
      const isTimeout = reason && (reason.message === 'timeout' || String(reason) === 'timeout');
      const isCancel = aborted && !isTimeout;

      if (isCancel) {
        pushMessage(run, 'Cancelled');
        finalizeRun(run, 'cancelled', { error: null });
        emitEvent({ type: 'subagent:cancelled', run: snapshotRun(run) });
        return;
      }

      const keys = { [profile.provider]: apiKey };
      const message = isTimeout ? 'Request timed out after 120 seconds.' : safeErrorMessage(err, keys);
      profile.stats.runs += 1;
      profile.stats.failed += 1;
      pushMessage(run, `Failed: ${message}`);
      finalizeRun(run, 'failed', { error: message });
      persist();
      emitEvent({ type: 'subagent:failed', run: snapshotRun(run) });
    } finally {
      clearTimeout(timeout);
    }
  }

  function list() {
    pruneFinishedRuns();
    return {
      profiles: state.profiles.map((p) => clone(p)),
      runs: Array.from(activeRuns.values()).map((entry) => snapshotRun(entry.run)),
      keys: keysSnapshot()
    };
  }

  function run(input) {
    const payload = asObject(input);
    const agentId = asString(payload.agentId).trim();
    const profile = getProfile(agentId);
    if (!profile) return { ok: false, error: 'unknown_agent' };
    if (!profile.enabled) return { ok: false, error: 'agent_disabled' };

    const task = asString(payload.task).trim();
    if (!task) return { ok: false, error: 'task_required' };
    if (task.length > MAX_TASK_LENGTH) return { ok: false, error: 'task_too_long' };

    if (activeByAgent.has(agentId)) return { ok: false, error: 'agent_busy' };
    if (activeRuns.size >= MAX_CONCURRENT_RUNS) return { ok: false, error: 'too_many_runs' };

    const apiKey = keyForProvider(profile.provider);
    if (!apiKey) return { ok: false, error: `missing_key:${profile.provider}` };

    const runObj = {
      id: makeId('run'),
      agentId: profile.id,
      agentName: profile.name,
      task,
      status: 'running',
      startedAt: now(),
      updatedAt: now(),
      messages: [],
      finalText: null,
      error: null,
      usage: { promptTokens: 0, completionTokens: 0, totalTokens: 0 }
    };

    const controller = new AbortController();
    activeRuns.set(runObj.id, { run: runObj, controller, agentId: profile.id });
    activeByAgent.set(profile.id, runObj.id);
    rememberRun(runObj);
    emitEvent({ type: 'subagent:started', run: snapshotRun(runObj) });

    // Fire-and-forget.
    Promise.resolve().then(() => executeRun(runObj, profile, apiKey)).catch((err) => {
      const message = safeErrorMessage(err, { [profile.provider]: apiKey });
      try {
        if (activeRuns.has(runObj.id)) {
          profile.stats.runs += 1;
          profile.stats.failed += 1;
          finalizeRun(runObj, 'failed', { error: message });
          persist();
          emitEvent({ type: 'subagent:failed', run: snapshotRun(runObj) });
        }
      } catch { /* never throw */ }
    });

    return { ok: true, run: snapshotRun(runObj) };
  }

  function cancel(runId) {
    const id = asString(runId).trim();
    const entry = activeRuns.get(id);
    if (!entry) return false;
    try {
      entry.controller.abort(new Error('cancelled'));
      return true;
    } catch {
      return false;
    }
  }

  function result(runId) {
    const id = asString(runId).trim();
    if (!id) return null;
    pruneFinishedRuns();
    const runObj = runsById.get(id);
    return runObj ? snapshotRun(runObj) : null;
  }

  function getRun(runId) {
    return result(runId);
  }

  function updateProfile(agentId, patch) {
    const profile = getProfile(asString(agentId).trim());
    if (!profile) return null;
    const src = asObject(patch);

    if (Object.prototype.hasOwnProperty.call(src, 'name')) {
      const name = asString(src.name).trim();
      if (name) profile.name = name;
    }
    if (Object.prototype.hasOwnProperty.call(src, 'model')) {
      const model = asString(src.model).trim();
      if (model) profile.model = model;
    }
    if (Object.prototype.hasOwnProperty.call(src, 'provider')) {
      const provider = asString(src.provider).trim();
      if (PROVIDERS.includes(provider)) profile.provider = provider;
    }
    if (Object.prototype.hasOwnProperty.call(src, 'systemPrompt')) {
      const systemPrompt = asString(src.systemPrompt).trim();
      if (systemPrompt) profile.systemPrompt = systemPrompt;
    }
    if (Object.prototype.hasOwnProperty.call(src, 'role')) {
      const role = asString(src.role).trim();
      if (role) profile.role = role;
    }
    if (Object.prototype.hasOwnProperty.call(src, 'skills')) {
      profile.skills = Array.isArray(src.skills)
        ? src.skills.filter((s) => typeof s === 'string' && s.trim()).map((s) => s.trim()).slice(0, 12)
        : [];
    }
    if (Object.prototype.hasOwnProperty.call(src, 'enabled')) {
      profile.enabled = Boolean(src.enabled);
    }

    persist();
    const next = clone(profile);
    emitEvent({ type: 'subagent:profile', profile: next });
    return next;
  }

  function createProfile(patch) {
    const src = asObject(patch);
    const name = asString(src.name).trim();
    if (!name) throw new Error('name_required');
    const provider = asString(src.provider).trim();
    if (!PROVIDERS.includes(provider)) throw new Error('unknown_provider');
    const model = asString(src.model).trim();
    if (!model) throw new Error('model_required');
    const role = (asString(src.role).trim() || 'Assistant').slice(0, 40);
    const purpose = (asString(src.systemPrompt).trim() || asString(src.purpose).trim()).slice(0, 4000);
    const skills = Array.isArray(src.skills)
      ? src.skills.filter((s) => typeof s === 'string' && s.trim()).map((s) => s.trim()).slice(0, 12)
      : [];
    const id = makeId('agent');
    const accent = asString(src.accent).trim() || ACCENTS[state.profiles.length % ACCENTS.length];
    const profile = normalizeProfile(
      {
        id,
        name,
        provider,
        model,
        role,
        accent,
        skills,
        enabled: true,
        systemPrompt:
          purpose || `You are ${name}, a ${role.toLowerCase()} subagent. Help the user with ${role.toLowerCase()} work.`
      },
      {
        id,
        name,
        provider,
        model,
        role,
        accent,
        skills,
        enabled: true,
        systemPrompt: '',
        stats: defaultStats()
      }
    );
    state.profiles.push(profile);
    persist();
    const next = clone(profile);
    emitEvent({ type: 'subagent:profile', profile: next });
    return next;
  }

  function deleteProfile(agentId) {
    const id = asString(agentId).trim();
    const index = state.profiles.findIndex((p) => p.id === id);
    if (index < 0) return null;
    const [removed] = state.profiles.splice(index, 1);
    persist();
    emitEvent({ type: 'subagent:removed', agentId: id });
    return clone(removed);
  }

  function stopAll() {
    for (const entry of activeRuns.values()) {
      try { entry.controller.abort(new Error('shutdown')); } catch { /* ignore */ }
    }
  }

  function shutdown() {
    stopAll();
    activeRuns.clear();
    activeByAgent.clear();
  }

  return {
    list,
    run,
    cancel,
    result,
    getRun,
    updateProfile,
    createProfile,
    deleteProfile,
    stopAll,
    shutdown
  };
}

module.exports = { createSubagentManager };
