'use strict';

// Neon AI Gateway: OpenAI-compatible chat completions on the branch's gateway
// host. One Neon credential reaches every model in the catalog, so the app
// does not need a provider key per vendor.
//
//   GET  <base>/v1/models            → live catalog for this branch
//   POST <base>/v1/chat/completions  → chat (also supports SSE streaming)

const config = require('./config');

function requireConfigured() {
  if (!config.has('aiGateway')) {
    throw new Error('Neon AI Gateway is not configured (NEON_AI_GATEWAY_BASE_URL / NEON_AI_GATEWAY_TOKEN missing)');
  }
}

function headers() {
  return {
    Authorization: `Bearer ${config.aiGatewayToken()}`,
    'Content-Type': 'application/json',
  };
}

async function request(path, init) {
  requireConfigured();
  const response = await fetch(`${config.aiGatewayBaseUrl()}${path}`, {
    ...init,
    headers: { ...headers(), ...(init && init.headers) },
  });
  const text = await response.text();
  let body = null;
  try { body = text ? JSON.parse(text) : null; } catch { body = text; }
  if (!response.ok) {
    const detail = body && typeof body === 'object'
      ? (body.error && (body.error.message || body.error.code)) || body.message || response.statusText
      : response.statusText;
    const error = new Error(`Neon AI Gateway ${path} → ${response.status} ${detail}`);
    error.status = response.status;
    error.body = body;
    throw error;
  }
  return body;
}

/** Models this branch serves, with enabled/unavailable_reason per model. */
async function listModels() {
  const body = await request('/v1/models');
  const models = Array.isArray(body && body.data) ? body.data : [];
  return models.map((model) => ({
    id: model.id,
    name: model.name || model.id,
    ownedBy: model.owned_by || null,
    enabled: model.enabled !== false,
    unavailableReason: model.unavailable_reason || null,
  }));
}

/**
 * Chat completion.
 * @param {{ model?: string, messages: Array<{role: string, content: string}>, maxTokens?: number, temperature?: number }} args
 */
async function chat({ model, messages, maxTokens, temperature } = {}) {
  if (!Array.isArray(messages) || messages.length === 0) throw new Error('chat needs a non-empty messages array');
  const body = {
    model: model || 'gpt-5-mini',
    messages,
  };
  if (maxTokens) body.max_tokens = maxTokens;
  if (typeof temperature === 'number') body.temperature = temperature;
  return request('/v1/chat/completions', { method: 'POST', body: JSON.stringify(body) });
}

module.exports = { listModels, chat };
