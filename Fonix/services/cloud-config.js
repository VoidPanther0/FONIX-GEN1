'use strict';

// ─────────────────────────────────────────────────────────────────────────────
// Supabase project config for the desktop app.
//
// No key is committed to git. Values are resolved in this order:
//   1. process.env.FONIX_SUPABASE_URL / FONIX_SUPABASE_ANON_KEY  (dev: root .env)
//   2. Fonix/config/supabase.json                                (generated for builds)
//   3. empty string — callers degrade gracefully (cloud features stay off)
//
// The Supabase "publishable" key is a public client key by design (it ships in
// the app). User data is protected by RLS, never by hiding this key. A
// service_role / secret key must NEVER be placed here.
// ─────────────────────────────────────────────────────────────────────────────

const fs = require('fs');
const path = require('path');

const CONFIG_FILE = process.env.FONIX_SUPABASE_CONFIG
  || path.join(__dirname, '..', 'config', 'supabase.json');

let fileConfig;
function fromFile() {
  if (fileConfig !== undefined) return fileConfig;
  try {
    const parsed = JSON.parse(fs.readFileSync(CONFIG_FILE, 'utf8'));
    fileConfig = parsed && typeof parsed === 'object' ? parsed : {};
  } catch {
    fileConfig = {};
  }
  return fileConfig;
}

function normalizeUrl(value) {
  return String(value || '').trim().replace(/\/+$/, '');
}

function supabaseUrl() {
  return normalizeUrl(process.env.FONIX_SUPABASE_URL || fromFile().url);
}

function supabaseAnonKey() {
  return String(process.env.FONIX_SUPABASE_ANON_KEY || fromFile().anonKey || '').trim();
}

function isConfigured() {
  return Boolean(supabaseUrl() && supabaseAnonKey());
}

/** Realtime WebSocket URL used by the phone-remote relay. Empty when unconfigured. */
function supabaseRealtimeUrl() {
  const base = supabaseUrl();
  if (!base) return '';
  const ws = base.replace(/^https:/i, 'wss:').replace(/^http:/i, 'ws:');
  const key = supabaseAnonKey();
  return `${ws}/realtime/v1/websocket?vsn=1.0.0${key ? `&apikey=${encodeURIComponent(key)}` : ''}`;
}

module.exports = {
  supabaseUrl,
  supabaseAnonKey,
  isConfigured,
  supabaseRealtimeUrl,
  configFile: CONFIG_FILE,
};
