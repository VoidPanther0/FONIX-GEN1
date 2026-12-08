'use strict';

// ─────────────────────────────────────────────────────────────────────────────
// Retired cloud config.
//
// The app used to read a Supabase project (URL + publishable key) from
// FONIX_SUPABASE_* or Fonix/config/supabase.json. Account, licence, plans,
// telemetry and updates now go through the Fonix website Worker backed by Neon
// Postgres - see services/local-api.js for the API base and request helper,
// and services/neon/ for the direct Neon integration.
//
// The functions stay so older callers degrade gracefully (empty value = that
// cloud feature is off) instead of crashing.
//
// @deprecated use services/local-api.js (getApiBase / workerRequest).
// ─────────────────────────────────────────────────────────────────────────────

function supabaseUrl() { return ''; }
function supabaseAnonKey() { return ''; }
function isConfigured() { return false; }
function supabaseRealtimeUrl() { return ''; }

module.exports = {
  supabaseUrl,
  supabaseAnonKey,
  isConfigured,
  supabaseRealtimeUrl,
  configFile: null,
};
