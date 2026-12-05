var __defProp = Object.defineProperty;
var __name = (target, value) => __defProp(target, "name", { value, configurable: true });

// worker/lib/http.ts
var JSON_HEADERS = { "content-type": "application/json; charset=utf-8" };
function json(data, status = 200, headers = {}) {
  return new Response(JSON.stringify(data), {
    status,
    headers: { ...JSON_HEADERS, "cache-control": "no-store", ...headers }
  });
}
__name(json, "json");
function fail(status, error, message, headers = {}) {
  return json({ ok: false, success: false, error, message: message ?? error }, status, headers);
}
__name(fail, "fail");
var PUBLIC_CORS = {
  "access-control-allow-origin": "*",
  "access-control-allow-methods": "GET, POST, OPTIONS",
  "access-control-allow-headers": "content-type",
  "access-control-max-age": "86400"
};
function parseCookies(req) {
  const out = {};
  const header = req.headers.get("cookie");
  if (!header) return out;
  for (const part of header.split(";")) {
    const i = part.indexOf("=");
    if (i < 0) continue;
    const k = part.slice(0, i).trim();
    const v = part.slice(i + 1).trim();
    if (k) {
      try {
        out[k] = decodeURIComponent(v);
      } catch {
        out[k] = v;
      }
    }
  }
  return out;
}
__name(parseCookies, "parseCookies");
function serializeCookie(name, value, o) {
  let s = `${name}=${encodeURIComponent(value)}; Path=${o.path ?? "/"}; HttpOnly; SameSite=Lax`;
  if (o.secure) s += "; Secure";
  if (o.maxAge !== void 0) s += `; Max-Age=${Math.max(0, Math.floor(o.maxAge))}`;
  return s;
}
__name(serializeCookie, "serializeCookie");
function clearCookie(name, secure, path = "/") {
  return serializeCookie(name, "", { maxAge: 0, path, secure });
}
__name(clearCookie, "clearCookie");
async function readJson(req, maxBytes = 64 * 1024) {
  const len = Number(req.headers.get("content-length") || 0);
  if (len > maxBytes) return null;
  try {
    const text = await req.text();
    if (text.length > maxBytes) return null;
    const v = JSON.parse(text);
    return v && typeof v === "object" ? v : null;
  } catch {
    return null;
  }
}
__name(readJson, "readJson");
function isSameSiteRequest(req, url) {
  const origin = req.headers.get("origin");
  if (origin) return origin === url.origin;
  const site = req.headers.get("sec-fetch-site");
  return site === "same-origin" || site === "none";
}
__name(isSameSiteRequest, "isSameSiteRequest");
function clientIp(req) {
  return req.headers.get("cf-connecting-ip") || "unknown";
}
__name(clientIp, "clientIp");
var buckets = /* @__PURE__ */ new Map();
function rateLimited(key, limit, windowMs) {
  const now = Date.now();
  if (buckets.size > 5e3) {
    for (const [k, b2] of buckets) if (b2.reset < now) buckets.delete(k);
    if (buckets.size > 5e3) buckets.clear();
  }
  const b = buckets.get(key);
  if (!b || b.reset < now) {
    buckets.set(key, { n: 1, reset: now + windowMs });
    return false;
  }
  b.n += 1;
  return b.n > limit;
}
__name(rateLimited, "rateLimited");
function safeNextPath(v, fallback = "/account") {
  if (!v || !v.startsWith("/") || v.startsWith("//") || v.includes("\\") || v.includes("\n")) return fallback;
  return v;
}
__name(safeNextPath, "safeNextPath");
function b64encode(bytes) {
  let s = "";
  for (let i = 0; i < bytes.length; i++) s += String.fromCharCode(bytes[i]);
  return btoa(s);
}
__name(b64encode, "b64encode");
function b64decode(b64) {
  const bin = atob(b64.replace(/\s+/g, ""));
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}
__name(b64decode, "b64decode");
function b64url(bytes) {
  return b64encode(bytes).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}
__name(b64url, "b64url");
function hex(bytes) {
  return [...new Uint8Array(bytes)].map((b) => b.toString(16).padStart(2, "0")).join("");
}
__name(hex, "hex");

// worker/lib/supabase.ts
async function call(env, path, o = {}) {
  const headers = {
    apikey: env.SUPABASE_PUBLISHABLE_KEY,
    authorization: `Bearer ${o.token || env.SUPABASE_PUBLISHABLE_KEY}`,
    accept: "application/json",
    ...o.headers || {}
  };
  let body = o.rawBody;
  if (o.body !== void 0) {
    headers["content-type"] = "application/json";
    body = JSON.stringify(o.body);
  }
  let res;
  try {
    res = await fetch(`${env.SUPABASE_URL}${path}`, { method: o.method || "GET", headers, body });
  } catch {
    return { ok: false, status: 502, data: null, headers: new Headers() };
  }
  let data = null;
  const text = await res.text();
  if (text) {
    try {
      data = JSON.parse(text);
    } catch {
      data = text;
    }
  }
  return { ok: res.ok, status: res.status, data, headers: res.headers };
}
__name(call, "call");
var rest = /* @__PURE__ */ __name((env, path, o = {}) => call(env, `/rest/v1/${path}`, o), "rest");
var auth = /* @__PURE__ */ __name((env, path, o = {}) => call(env, `/auth/v1/${path}`, o), "auth");
var storage = /* @__PURE__ */ __name((env, path, o = {}) => call(env, `/storage/v1/${path}`, o), "storage");
async function count(env, table, filter, token) {
  const r = await rest(env, `${table}?select=id${filter ? `&${filter}` : ""}&limit=1`, {
    token,
    headers: { prefer: "count=exact" }
  });
  if (!r.ok) return null;
  const range = r.headers.get("content-range") || "";
  const total = Number(range.split("/")[1]);
  return Number.isFinite(total) ? total : null;
}
__name(count, "count");

// worker/lib/session.ts
var AT_COOKIE = "sb_at";
var RT_COOKIE = "sb_rt";
var REFRESH_MAX_AGE = 60 * 60 * 24 * 30;
var isSecure = /* @__PURE__ */ __name((url) => url.protocol === "https:", "isSecure");
function sessionCookies(s, url) {
  const secure = isSecure(url);
  return [
    serializeCookie(AT_COOKIE, s.access_token, { maxAge: Math.min(s.expires_in || 3600, 3600), secure }),
    serializeCookie(RT_COOKIE, s.refresh_token, { maxAge: REFRESH_MAX_AGE, secure, path: "/" })
  ];
}
__name(sessionCookies, "sessionCookies");
function clearSessionCookies(url) {
  const secure = isSecure(url);
  return [clearCookie(AT_COOKIE, secure), clearCookie(RT_COOKIE, secure)];
}
__name(clearSessionCookies, "clearSessionCookies");
var verified = /* @__PURE__ */ new Map();
async function verifyToken(env, token) {
  const hit = verified.get(token);
  if (hit && hit.until > Date.now()) return hit.user;
  const r = await auth(env, "user", { token });
  if (!r.ok || !r.data || !r.data.id) {
    verified.delete(token);
    return null;
  }
  if (verified.size > 500) verified.clear();
  verified.set(token, { user: r.data, until: Date.now() + 2e4 });
  return r.data;
}
__name(verifyToken, "verifyToken");
async function getSession(req, env, url) {
  const cookies = parseCookies(req);
  const at = cookies[AT_COOKIE];
  if (at) {
    const user2 = await verifyToken(env, at);
    if (user2) return { user: user2, token: at, setCookies: [] };
  }
  const rt = cookies[RT_COOKIE];
  if (!rt) return null;
  const r = await auth(env, "token?grant_type=refresh_token", { method: "POST", body: { refresh_token: rt } });
  if (!r.ok || !r.data || !r.data.access_token) return null;
  const user = r.data.user ?? await verifyToken(env, r.data.access_token);
  if (!user) return null;
  return { user, token: r.data.access_token, setCookies: sessionCookies(r.data, url) };
}
__name(getSession, "getSession");
async function getBearerSession(req, env) {
  const h = req.headers.get("authorization") || "";
  const m = /^Bearer\s+([A-Za-z0-9._-]{20,4096})$/.exec(h);
  if (!m) return null;
  const user = await verifyToken(env, m[1]);
  return user ? { user, token: m[1], setCookies: [] } : null;
}
__name(getBearerSession, "getBearerSession");
function adminEmails(env) {
  return (env.ADMIN_EMAILS || "").split(",").map((s) => s.trim().toLowerCase()).filter(Boolean);
}
__name(adminEmails, "adminEmails");
function isAdmin(env, user) {
  const email = (user.email || "").toLowerCase();
  const confirmed = Boolean(user.email_confirmed_at || user.confirmed_at);
  return Boolean(email) && confirmed && adminEmails(env).includes(email);
}
__name(isAdmin, "isAdmin");
function publicUser(env, user) {
  const meta = user.user_metadata || {};
  const str2 = /* @__PURE__ */ __name((v) => typeof v === "string" && v ? v.slice(0, 200) : null, "str");
  const avatar = str2(meta.avatar_url) || str2(meta.picture);
  return {
    id: user.id,
    email: user.email || "",
    name: str2(meta.full_name) || str2(meta.name),
    avatarUrl: avatar && avatar.startsWith("https://") ? avatar : null,
    isAdmin: isAdmin(env, user)
  };
}
__name(publicUser, "publicUser");

// worker/lib/semver.ts
var VERSION_RE = /^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$/;
function isVersion(v) {
  return typeof v === "string" && v.length <= 40 && VERSION_RE.test(v);
}
__name(isVersion, "isVersion");
function cmpVersion(a, b) {
  const [aCore, aPre = ""] = a.split(/-(.+)/);
  const [bCore, bPre = ""] = b.split(/-(.+)/);
  const pa = aCore.split(".").map((n) => parseInt(n, 10) || 0);
  const pb = bCore.split(".").map((n) => parseInt(n, 10) || 0);
  for (let i = 0; i < 3; i++) {
    const d = (pa[i] || 0) - (pb[i] || 0);
    if (d !== 0) return d < 0 ? -1 : 1;
  }
  if (aPre === bPre) return 0;
  if (!aPre) return 1;
  if (!bPre) return -1;
  return aPre < bPre ? -1 : 1;
}
__name(cmpVersion, "cmpVersion");
var isNewer = /* @__PURE__ */ __name((remote, local) => cmpVersion(remote, local) > 0, "isNewer");
function inRange(app, min, max) {
  if (min && cmpVersion(app, min) < 0) return false;
  if (max && cmpVersion(app, max) > 0) return false;
  return true;
}
__name(inRange, "inRange");
async function rolloutBucket(installId, salt) {
  const data = new TextEncoder().encode(`${salt}:${installId}`);
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", data));
  const n = (digest[0] << 24 | digest[1] << 16 | digest[2] << 8 | digest[3]) >>> 0;
  return n % 100;
}
__name(rolloutBucket, "rolloutBucket");
async function inRollout(percent, installId, salt) {
  if (percent >= 100) return true;
  if (percent <= 0 || !installId) return false;
  return await rolloutBucket(installId, salt) < percent;
}
__name(inRollout, "inRollout");

// worker/routes/admin.ts
var MAX_UPLOAD = 40 * 1024 * 1024;
var isObj = /* @__PURE__ */ __name((v) => Boolean(v) && typeof v === "object" && !Array.isArray(v), "isObj");
var strField = /* @__PURE__ */ __name((v, max) => typeof v === "string" ? v.trim().slice(0, max) : null, "strField");
var httpsUrl = /* @__PURE__ */ __name((v) => {
  if (typeof v !== "string") return null;
  const s = v.trim();
  try {
    return new URL(s).protocol === "https:" && s.length <= 2048 ? s : null;
  } catch {
    return null;
  }
}, "httpsUrl");
var pct = /* @__PURE__ */ __name((v) => {
  const n = Number(v);
  return Number.isInteger(n) && n >= 0 && n <= 100 ? n : null;
}, "pct");
var UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
var ValidationError = class extends Error {
  static {
    __name(this, "ValidationError");
  }
};
function need(v, msg) {
  if (v === null || v === void 0 || v === "") throw new ValidationError(msg);
  return v;
}
__name(need, "need");
function releaseRow(b, partial) {
  const row = {};
  const has = /* @__PURE__ */ __name((k) => b[k] !== void 0, "has");
  if (!partial || has("version")) {
    const v = strField(b.version, 40);
    if (!isVersion(v)) throw new ValidationError("Version must look like 1.2.3 (optionally -beta.1).");
    row.version = v;
  }
  if (has("platform")) row.platform = need(["win32", "darwin", "linux"].includes(String(b.platform)) ? b.platform : null, "Unknown platform.");
  if (has("channel")) row.channel = need(["stable", "beta"].includes(String(b.channel)) ? b.channel : null, "Unknown channel.");
  if (has("notes")) row.notes = strField(b.notes, 2e4) ?? "";
  if (!partial || has("download_url")) row.download_url = need(httpsUrl(b.download_url), "Download URL must be an https:// link (e.g. a GitHub release asset).");
  if (has("release_page_url")) row.release_page_url = b.release_page_url ? need(httpsUrl(b.release_page_url), "Release page URL must be https://.") : null;
  if (has("file_name")) row.file_name = strField(b.file_name, 200) || null;
  if (has("size_bytes")) row.size_bytes = b.size_bytes === null || b.size_bytes === "" ? null : need(Number.isFinite(Number(b.size_bytes)) && Number(b.size_bytes) >= 0 ? Math.floor(Number(b.size_bytes)) : null, "Invalid size.");
  if (has("sha256")) {
    const s = b.sha256 === null || b.sha256 === "" ? null : String(b.sha256).trim().toLowerCase();
    if (s !== null && !/^[0-9a-f]{64}$/.test(s)) throw new ValidationError("SHA-256 must be 64 hex characters.");
    row.sha256 = s;
  }
  if (has("mandatory")) row.mandatory = b.mandatory === true;
  if (has("min_supported_version")) {
    const m = b.min_supported_version === null || b.min_supported_version === "" ? null : strField(b.min_supported_version, 40);
    if (m !== null && !isVersion(m)) throw new ValidationError("Minimum supported version must look like 1.2.3.");
    row.min_supported_version = m;
  }
  if (has("rollout_percent")) row.rollout_percent = need(pct(b.rollout_percent), "Rollout must be a whole number 0-100.");
  if (has("published")) row.published = b.published === true;
  return row;
}
__name(releaseRow, "releaseRow");
function dynamicRow(b, partial) {
  const row = {};
  const has = /* @__PURE__ */ __name((k) => b[k] !== void 0, "has");
  if (!partial || has("version")) {
    const v = strField(b.version, 40);
    if (!isVersion(v)) throw new ValidationError("Patch version must look like 1.2.3.");
    row.version = v;
  }
  if (has("channel")) row.channel = need(["stable", "beta"].includes(String(b.channel)) ? b.channel : null, "Unknown channel.");
  if (has("patch_kind")) row.patch_kind = need(["ui-bundle", "js-patch"].includes(String(b.patch_kind)) ? b.patch_kind : null, "Unknown patch kind.");
  if (!partial || has("target_min_app")) {
    const v = strField(b.target_min_app, 40);
    if (!isVersion(v)) throw new ValidationError("Minimum app version must look like 1.0.0.");
    row.target_min_app = v;
  }
  if (has("target_max_app")) {
    const v = b.target_max_app === null || b.target_max_app === "" ? null : strField(b.target_max_app, 40);
    if (v !== null && !isVersion(v)) throw new ValidationError("Maximum app version must look like 1.0.9.");
    row.target_max_app = v;
  }
  if (has("bundle_path")) row.bundle_path = b.bundle_path ? need(/^[A-Za-z0-9][A-Za-z0-9._\-/]{0,299}$/.test(String(b.bundle_path)) && !String(b.bundle_path).includes("..") ? String(b.bundle_path) : null, "Invalid bundle path.") : null;
  if (has("bundle_url")) row.bundle_url = b.bundle_url ? need(httpsUrl(b.bundle_url), "Bundle URL must be https://.") : null;
  if (!partial || has("sha256")) {
    const s = String(b.sha256 || "").trim().toLowerCase();
    if (!/^[0-9a-f]{64}$/.test(s)) throw new ValidationError("SHA-256 must be 64 hex characters.");
    row.sha256 = s;
  }
  if (has("size_bytes")) row.size_bytes = b.size_bytes === null || b.size_bytes === "" ? null : Math.max(0, Math.floor(Number(b.size_bytes)) || 0);
  if (has("notes")) row.notes = strField(b.notes, 2e4) ?? "";
  if (has("rollout_percent")) row.rollout_percent = need(pct(b.rollout_percent), "Rollout must be a whole number 0-100.");
  if (has("enabled")) row.enabled = b.enabled === true;
  if (has("kill_switch")) row.kill_switch = b.kill_switch === true;
  if (!partial && !row.bundle_path && !row.bundle_url) throw new ValidationError("Upload a bundle or give a bundle URL.");
  return row;
}
__name(dynamicRow, "dynamicRow");
function dbError(r) {
  const d = isObj(r.data) ? r.data : {};
  const code = String(d.code || "");
  const raw = String(d.message || "Database error");
  let message = raw;
  if (code === "23505") message = "That version already exists for this platform/channel.";
  else if (code === "23514") message = /published_needs_sha/.test(raw) ? "A published release needs its SHA-256 checksum." : `Rejected by a database check: ${raw}`;
  else if (code === "PGRST205" || code === "42P01") message = "A database table is missing. Apply the SQL migrations first (see docs/ADMIN_SETUP.md).";
  else if (r.status === 401 || r.status === 403 || code === "42501") message = "The database refused this action (RLS). Is the admin row present and your email confirmed?";
  return fail(r.status >= 400 && r.status < 500 ? r.status === 401 ? 403 : r.status : 502, code || "db_error", message);
}
__name(dbError, "dbError");
async function audit(env, s, action, targetType, targetId, before, after) {
  await rest(env, "admin_audit_log", {
    method: "POST",
    token: s.token,
    headers: { prefer: "return=minimal" },
    body: {
      admin_email: s.user.email,
      admin_user_id: s.user.id,
      action,
      target_type: targetType,
      target_id: targetId,
      before_json: before ?? null,
      after_json: after ?? null
    }
  });
}
__name(audit, "audit");
var one = /* @__PURE__ */ __name((d) => Array.isArray(d) && isObj(d[0]) ? d[0] : null, "one");
async function crud(env, s, req, table, id, label, mapRow, order) {
  if (req.method === "GET" && !id) {
    const r = await rest(env, `${table}?select=*&order=${order}&limit=300`, { token: s.token });
    return r.ok ? json({ ok: true, items: r.data }) : dbError(r);
  }
  if (req.method === "POST" && !id) {
    const body = await readJson(req);
    if (!body) return fail(400, "bad_request", "Invalid body.");
    const row = mapRow(body, false);
    row.created_by = s.user.email;
    if (row.published === true || row.enabled === true) row.published_at = (/* @__PURE__ */ new Date()).toISOString();
    const r = await rest(env, table, { method: "POST", token: s.token, body: row, headers: { prefer: "return=representation" } });
    if (!r.ok) return dbError(r);
    const created = one(r.data);
    await audit(env, s, `${label}.create`, table, String(created?.id ?? ""), null, created);
    return json({ ok: true, item: created }, 201);
  }
  if (id && !UUID_RE.test(id)) return fail(400, "bad_request", "Bad id.");
  const before = await rest(env, `${table}?id=eq.${id}&select=*&limit=1`, { token: s.token });
  if (!before.ok) return dbError(before);
  const prev = one(before.data);
  if (!prev) return fail(404, "not_found", "Not found.");
  if (req.method === "PATCH") {
    const body = await readJson(req);
    if (!body) return fail(400, "bad_request", "Invalid body.");
    const row = mapRow(body, true);
    if (!Object.keys(row).length) return fail(400, "bad_request", "Nothing to change.");
    if (table === "dynamic_updates" && row.kill_switch === true) row.enabled = false;
    if ((row.published === true || row.enabled === true) && !prev.published_at) row.published_at = (/* @__PURE__ */ new Date()).toISOString();
    if (table === "dynamic_updates" && row.enabled === true && prev.kill_switch === true && row.kill_switch === void 0) {
      return fail(409, "killed", "This patch was killed. Restore it first (clear the kill switch) or publish a new version.");
    }
    const r = await rest(env, `${table}?id=eq.${id}`, { method: "PATCH", token: s.token, body: row, headers: { prefer: "return=representation" } });
    if (!r.ok) return dbError(r);
    const after = one(r.data);
    const action = row.kill_switch === true ? `${label}.kill` : `${label}.update`;
    await audit(env, s, action, table, id, prev, after);
    return json({ ok: true, item: after });
  }
  if (req.method === "DELETE") {
    if (prev.published_at && (prev.published === true || prev.enabled === true)) {
      return fail(409, "still_live", "Unpublish / disable it first, then delete.");
    }
    const r = await rest(env, `${table}?id=eq.${id}`, { method: "DELETE", token: s.token, headers: { prefer: "return=minimal" } });
    if (!r.ok) return dbError(r);
    await audit(env, s, `${label}.delete`, table, id, prev, null);
    return json({ ok: true });
  }
  return fail(405, "method_not_allowed");
}
__name(crud, "crud");
async function upload(env, s, req, url) {
  const version = url.searchParams.get("version") || "";
  const channel = url.searchParams.get("channel") || "stable";
  const name = (url.searchParams.get("name") || "bundle.zip").replace(/[^A-Za-z0-9._-]/g, "_").slice(0, 100) || "bundle.zip";
  if (!isVersion(version)) return fail(400, "bad_request", "Set the patch version first (e.g. 1.0.3).");
  if (!["stable", "beta"].includes(channel)) return fail(400, "bad_request", "Unknown channel.");
  const declared = Number(req.headers.get("content-length") || 0);
  if (declared > MAX_UPLOAD) return fail(413, "too_large", "Bundle is larger than 40 MB.");
  const buf = await req.arrayBuffer();
  if (!buf.byteLength) return fail(400, "bad_request", "Empty file.");
  if (buf.byteLength > MAX_UPLOAD) return fail(413, "too_large", "Bundle is larger than 40 MB.");
  const sha256 = hex(await crypto.subtle.digest("SHA-256", buf));
  const path = `${channel}/${version}/${name}`;
  const mime = name.endsWith(".zip") ? "application/zip" : name.endsWith(".js") ? "application/javascript" : "application/octet-stream";
  const r = await storage(env, `object/app-updates/${path.split("/").map(encodeURIComponent).join("/")}`, {
    method: "POST",
    token: s.token,
    rawBody: buf,
    headers: { "content-type": mime, "cache-control": "max-age=3600" }
  });
  if (!r.ok) {
    const msg = isObj(r.data) ? String(r.data.message || r.data.error || "") : "";
    if (r.status === 409 || /exists|duplicate/i.test(msg)) return fail(409, "exists", "A file with this version/name already exists. Use a new version (bundles are immutable).");
    if (/bucket not found/i.test(msg)) return fail(502, "no_bucket", 'Storage bucket "app-updates" is missing. Apply the SQL migrations first.');
    return fail(r.status >= 400 && r.status < 500 ? 403 : 502, "upload_failed", msg || "Upload failed.");
  }
  await audit(env, s, "dynamic.upload", "storage", path, null, { sha256, sizeBytes: buf.byteLength });
  return json({ ok: true, bundle_path: path, sha256, size_bytes: buf.byteLength });
}
__name(upload, "upload");
async function overview(env, s) {
  const since = new Date(Date.now() - 7 * 864e5).toISOString();
  const [rel, relPub, dyn, dynOn, fbNew, entActive, opens, latest] = await Promise.all([
    count(env, "releases", "", s.token),
    count(env, "releases", "published=eq.true", s.token),
    count(env, "dynamic_updates", "", s.token),
    count(env, "dynamic_updates", "enabled=eq.true&kill_switch=eq.false", s.token),
    count(env, "feedback", "status=eq.new", s.token),
    count(env, "entitlements", "status=in.(active,trialing,lifetime)", s.token),
    count(env, "app_open_events", `opened_at=gte.${encodeURIComponent(since)}`, s.token),
    rest(env, "releases?published=eq.true&platform=eq.win32&channel=eq.stable&select=version&limit=100", { token: s.token })
  ]);
  const versions = (latest.ok && Array.isArray(latest.data) ? latest.data : []).map((x) => x.version).sort(cmpVersion);
  return json({
    ok: true,
    releases: { total: rel, published: relPub, latestStable: versions.length ? versions[versions.length - 1] : null },
    dynamic: { total: dyn, live: dynOn },
    feedbackNew: fbNew,
    activeEntitlements: entActive,
    appOpens7d: opens
  });
}
__name(overview, "overview");
async function users(env, s, url) {
  const q = (url.searchParams.get("q") || "").replace(/[*,()%\\"']/g, "").trim().slice(0, 100);
  const filter = q ? `&email=ilike.*${encodeURIComponent(q)}*` : "";
  const p = await rest(env, `profiles?select=id,email,display_name,created_at&order=created_at.desc&limit=25${filter}`, { token: s.token });
  if (!p.ok) return dbError(p);
  const list = Array.isArray(p.data) ? p.data : [];
  const ids = list.map((u) => String(u.id)).filter((i) => UUID_RE.test(i));
  let ents = [];
  if (ids.length) {
    const e = await rest(env, `entitlements?user_id=in.(${ids.join(",")})&select=user_id,plan,status,period_end,updated_at`, { token: s.token });
    if (e.ok && Array.isArray(e.data)) ents = e.data;
  }
  return json({ ok: true, users: list.map((u) => ({ ...u, entitlement: ents.find((x) => x.user_id === u.id) ?? null })) });
}
__name(users, "users");
async function setEntitlement(env, s, req, userId) {
  if (!UUID_RE.test(userId)) return fail(400, "bad_request", "Bad user id.");
  const b = await readJson(req);
  if (!b) return fail(400, "bad_request", "Invalid body.");
  const plan = typeof b.plan === "string" && /^[a-z0-9_-]{1,32}$/.test(b.plan) ? b.plan : null;
  const status = ["active", "trialing", "lifetime", "canceled", "expired", "revoked", "none"].includes(String(b.status)) ? String(b.status) : null;
  if (!plan || !status) return fail(400, "bad_request", "Plan and status are required.");
  let periodEnd = null;
  if (b.period_end) {
    const t = Date.parse(String(b.period_end));
    if (Number.isNaN(t)) return fail(400, "bad_request", "Invalid period end date.");
    periodEnd = new Date(t).toISOString();
  }
  const prev = await rest(env, `entitlements?user_id=eq.${userId}&select=*&limit=1`, { token: s.token });
  if (!prev.ok) return dbError(prev);
  const before = one(prev.data);
  const row = { plan, status, period_end: periodEnd, updated_at: (/* @__PURE__ */ new Date()).toISOString() };
  const r = before ? await rest(env, `entitlements?user_id=eq.${userId}`, { method: "PATCH", token: s.token, body: row, headers: { prefer: "return=representation" } }) : await rest(env, "entitlements", { method: "POST", token: s.token, body: { user_id: userId, ...row }, headers: { prefer: "return=representation" } });
  if (!r.ok) return dbError(r);
  await audit(env, s, "entitlement.set", "entitlements", userId, before, one(r.data));
  return json({ ok: true, entitlement: one(r.data) });
}
__name(setEntitlement, "setEntitlement");
async function settings(env, s, req) {
  if (req.method === "GET") {
    const r2 = await rest(env, "update_settings?select=*&id=eq.1&limit=1", { token: s.token });
    return r2.ok ? json({ ok: true, settings: one(r2.data) }) : dbError(r2);
  }
  if (req.method !== "PATCH") return fail(405, "method_not_allowed");
  const b = await readJson(req);
  if (!b) return fail(400, "bad_request", "Invalid body.");
  const row = { updated_at: (/* @__PURE__ */ new Date()).toISOString(), updated_by: s.user.email };
  if (b.exe_updates_enabled !== void 0) row.exe_updates_enabled = b.exe_updates_enabled === true;
  if (b.dynamic_updates_enabled !== void 0) row.dynamic_updates_enabled = b.dynamic_updates_enabled === true;
  if (b.message !== void 0) row.message = b.message ? strField(b.message, 500) : null;
  const before = await rest(env, "update_settings?select=*&id=eq.1&limit=1", { token: s.token });
  const r = await rest(env, "update_settings?id=eq.1", { method: "PATCH", token: s.token, body: row, headers: { prefer: "return=representation" } });
  if (!r.ok) return dbError(r);
  await audit(env, s, "settings.update", "update_settings", "1", one(before.data), one(r.data));
  return json({ ok: true, settings: one(r.data) });
}
__name(settings, "settings");
async function feedbackAdmin(env, s, req, id) {
  if (req.method === "GET") {
    const r = await rest(env, "feedback?select=*&order=created_at.desc&limit=100", { token: s.token });
    return r.ok ? json({ ok: true, items: r.data }) : dbError(r);
  }
  if (req.method === "PATCH" && id && UUID_RE.test(id)) {
    const b = await readJson(req);
    if (!b) return fail(400, "bad_request", "Invalid body.");
    const row = {};
    if (b.status !== void 0) {
      if (!["new", "in_progress", "resolved", "spam"].includes(String(b.status))) return fail(400, "bad_request", "Unknown status.");
      row.status = b.status;
    }
    if (b.admin_notes !== void 0) row.admin_notes = b.admin_notes ? strField(b.admin_notes, 5e3) : null;
    if (!Object.keys(row).length) return fail(400, "bad_request", "Nothing to change.");
    const r = await rest(env, `feedback?id=eq.${id}`, { method: "PATCH", token: s.token, body: row, headers: { prefer: "return=representation" } });
    if (!r.ok) return dbError(r);
    await audit(env, s, "feedback.update", "feedback", id, null, row);
    return json({ ok: true, item: one(r.data) });
  }
  return fail(405, "method_not_allowed");
}
__name(feedbackAdmin, "feedbackAdmin");
async function handleAdmin(req, env, url) {
  if (!url.pathname.startsWith("/api/admin/")) return null;
  const s = await getSession(req, env, url);
  const attach = /* @__PURE__ */ __name((res2) => {
    if (s) for (const c of s.setCookies) res2.headers.append("set-cookie", c);
    return res2;
  }, "attach");
  if (!s) return fail(401, "not_signed_in", "Sign in required.");
  if (!isAdmin(env, s.user)) return attach(fail(403, "forbidden", "This account is not an administrator."));
  if (req.method !== "GET" && !isSameSiteRequest(req, url)) return attach(fail(403, "bad_origin", "Cross-site request blocked."));
  const parts = url.pathname.slice("/api/admin/".length).split("/").filter(Boolean);
  const [res, id, sub] = parts;
  try {
    let out;
    if (res === "me") out = json({ ok: true, user: publicUser(env, s.user) });
    else if (res === "overview" && req.method === "GET") out = await overview(env, s);
    else if (res === "releases") out = await crud(env, s, req, "releases", id ?? null, "release", releaseRow, "created_at.desc");
    else if (res === "dynamic" && id === "upload" && req.method === "POST") out = await upload(env, s, req, url);
    else if (res === "dynamic") out = await crud(env, s, req, "dynamic_updates", id ?? null, "dynamic", dynamicRow, "created_at.desc");
    else if (res === "settings") out = await settings(env, s, req);
    else if (res === "users" && req.method === "GET") out = await users(env, s, url);
    else if (res === "entitlements" && id && req.method === "PUT") out = await setEntitlement(env, s, req, id);
    else if (res === "feedback") out = await feedbackAdmin(env, s, req, id ?? null);
    else if (res === "audit" && req.method === "GET") {
      const r = await rest(env, "admin_audit_log?select=*&order=created_at.desc&limit=100", { token: s.token });
      out = r.ok ? json({ ok: true, items: r.data }) : dbError(r);
    } else out = fail(404, "not_found", sub ? "Unknown admin route." : "Unknown admin route.");
    return attach(out);
  } catch (e) {
    if (e instanceof ValidationError) return attach(fail(400, "validation", e.message));
    console.error("admin route failed", e);
    return attach(fail(500, "server_error", "Unexpected server error."));
  }
}
__name(handleAdmin, "handleAdmin");

// worker/routes/app.ts
var UUID_RE2 = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
var STEP_RE = /^[a-z_]{1,24}$/;
var DETAIL_RE = /^[a-z0-9_]{1,24}$/;
var CHARACTER_RE = /^(female|male)_[a-z_]{1,30}$/;
var MAX_BODY = 256 * 1024;
var MAX_EVENTS = 50;
var isObj2 = /* @__PURE__ */ __name((v) => Boolean(v) && typeof v === "object" && !Array.isArray(v), "isObj");
var str = /* @__PURE__ */ __name((v, max) => typeof v === "string" && v ? v.replace(/[\u0000-\u001f]/g, " ").slice(0, max) : void 0, "str");
var int = /* @__PURE__ */ __name((v, max = 2e9) => {
  const n = Math.floor(Number(v));
  return Number.isFinite(n) && n > 0 ? Math.min(n, max) : 0;
}, "int");
var iso = /* @__PURE__ */ __name((v) => {
  if (typeof v !== "string") return void 0;
  const t = Date.parse(v);
  return Number.isNaN(t) ? void 0 : new Date(t).toISOString();
}, "iso");
var prune = /* @__PURE__ */ __name((o) => Object.fromEntries(Object.entries(o).filter(([, v]) => v !== void 0)), "prune");
function cleanOpen(e) {
  if (typeof e.id !== "string" || !UUID_RE2.test(e.id)) return null;
  if (e.type === "close") return { id: e.id, type: "close", sessionSeconds: Math.min(int(e.sessionSeconds), 31536e3) };
  if (e.type !== "open") return null;
  return prune({
    id: e.id,
    type: "open",
    email: str(e.email, 320),
    deviceId: str(e.deviceId, 64),
    appVersion: str(e.appVersion, 32),
    platform: str(e.platform, 16),
    osVersion: str(e.osVersion, 64),
    openedAt: iso(e.openedAt)
  });
}
__name(cleanOpen, "cleanOpen");
function cleanRun(e) {
  if (typeof e.id !== "string" || !UUID_RE2.test(e.id)) return null;
  const mode = str(e.mode, 40);
  const status = str(e.status, 40);
  if (!mode || !status) return null;
  const tools = (Array.isArray(e.tools) ? e.tools : []).slice(0, 20).filter((t) => isObj2(t) && typeof t.name === "string" && t.name.length > 0).map((t) => ({ name: String(t.name).slice(0, 64), calls: int(t.calls, 1e5), errors: int(t.errors, 1e5) }));
  return prune({
    id: e.id,
    email: str(e.email, 320),
    deviceId: str(e.deviceId, 64),
    appVersion: str(e.appVersion, 32),
    at: iso(e.at),
    mode,
    route: str(e.route, 40),
    trigger: str(e.trigger, 40),
    origin: str(e.origin, 40),
    status,
    errorKind: str(e.errorKind, 40) ?? "",
    steps: int(e.steps, 1e5),
    toolCalls: int(e.toolCalls, 1e5),
    toolErrors: int(e.toolErrors, 1e5),
    held: int(e.held, 1e5),
    refused: int(e.refused, 1e5),
    durationMs: int(e.durationMs, 864e5 * 2),
    tools
  });
}
__name(cleanRun, "cleanRun");
function cleanStep(e) {
  if (typeof e.id !== "string" || !UUID_RE2.test(e.id)) return null;
  if (typeof e.step !== "string" || !STEP_RE.test(e.step)) return null;
  const from = typeof e.from === "string" && STEP_RE.test(e.from) ? e.from : void 0;
  return prune({
    id: e.id,
    step: e.step,
    from,
    fromSeconds: from ? Math.min(int(e.fromSeconds), 21600) : void 0,
    detail: typeof e.detail === "string" && DETAIL_RE.test(e.detail) ? e.detail : void 0,
    character: typeof e.character === "string" && CHARACTER_RE.test(e.character) ? e.character : void 0,
    device: str(e.device ?? e.deviceId, 64),
    appVersion: str(e.appVersion, 32),
    at: iso(e.at)
  });
}
__name(cleanStep, "cleanStep");
async function ingest(req, env, key, rpc, clean) {
  if (rateLimited(`ingest:${clientIp(req)}`, 120, 6e4)) return fail(429, "rate_limited", void 0, PUBLIC_CORS);
  const body = await readJson(req, MAX_BODY);
  const list = body && Array.isArray(body[key]) ? body[key] : null;
  if (!list) return fail(400, "bad_request", `Expected { ${key}: [...] }`, PUBLIC_CORS);
  const cleaned = list.slice(0, MAX_EVENTS).filter(isObj2).map(clean).filter((x) => x !== null);
  const rejected = list.slice(0, MAX_EVENTS).filter((e) => isObj2(e) && typeof e.id === "string" && !cleaned.some((c) => c.id === e.id)).map((e) => e.id);
  if (!cleaned.length) return json({ success: true, done: rejected }, 200, PUBLIC_CORS);
  const r = await rest(env, `rpc/${rpc}`, { method: "POST", body: { p: cleaned } });
  if (!r.ok || !Array.isArray(r.data)) {
    return json({ success: false, error: "ingest_unavailable", done: [] }, 503, PUBLIC_CORS);
  }
  return json({ success: true, done: [...r.data, ...rejected] }, 200, PUBLIC_CORS);
}
__name(ingest, "ingest");
async function feedback(req, env) {
  if (rateLimited(`feedback:${clientIp(req)}`, 10, 10 * 6e4)) return fail(429, "rate_limited", "Too many messages. Try again later.", PUBLIC_CORS);
  const b = await readJson(req, 32 * 1024);
  const nested = b && isObj2(b.payload) ? b.payload : b;
  const message = nested ? str(nested.message ?? nested.text ?? nested.feedback, 5e3) : void 0;
  if (!nested || !message) return fail(400, "bad_request", "A message is required.", PUBLIC_CORS);
  const email = str(nested.email, 320);
  const row = prune({
    message,
    category: str(nested.category ?? nested.type, 40),
    email: email && /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email) ? email : void 0,
    appVersion: str(nested.appVersion ?? nested.app_version, 32),
    os: str(nested.os, 64)
  });
  const r = await rest(env, "rpc/submit_feedback", { method: "POST", body: { p: row } });
  if (!r.ok) return json({ success: false, error: "feedback_unavailable" }, 503, PUBLIC_CORS);
  return json({ success: true, stored: true }, 200, PUBLIC_CORS);
}
__name(feedback, "feedback");
async function publicConfig(env) {
  const [cfg, settings2] = await Promise.all([
    rest(env, "payment_config?select=payload&id=eq.default&limit=1"),
    rest(env, "update_settings?select=exe_updates_enabled,dynamic_updates_enabled,message&id=eq.1&limit=1")
  ]);
  const config = cfg.ok && Array.isArray(cfg.data) ? cfg.data[0]?.payload ?? {} : {};
  const sw = settings2.ok && Array.isArray(settings2.data) ? settings2.data[0] ?? null : null;
  return json({ success: true, ok: true, config, ...config, updates: sw, serverTime: (/* @__PURE__ */ new Date()).toISOString() }, 200, {
    ...PUBLIC_CORS,
    "cache-control": "public, max-age=60, s-maxage=60"
  });
}
__name(publicConfig, "publicConfig");
async function entitlement(req, env, url) {
  const s = await getBearerSession(req, env) ?? await getSession(req, env, url);
  if (!s) return fail(401, "not_signed_in", "Sign in required.");
  const r = await rest(
    env,
    `entitlements?user_id=eq.${encodeURIComponent(s.user.id)}&select=plan,status,period_end&limit=1`,
    { token: s.token }
  );
  if (!r.ok) return fail(502, "entitlement_unavailable", "Could not read your plan.");
  const ent = Array.isArray(r.data) ? r.data[0] ?? null : null;
  const plan = ent?.plan ?? null;
  const status = ent?.status ?? "none";
  const periodEnd = ent?.period_end ?? null;
  const notExpired = !periodEnd || new Date(periodEnd).getTime() > Date.now() || plan === "lifetime";
  const approved = Boolean(ent) && notExpired && ["active", "trialing", "lifetime"].includes(status);
  return json({ success: true, ok: true, approved, plan, status, periodEnd, email: s.user.email || "" });
}
__name(entitlement, "entitlement");
async function handleApp(req, env, url) {
  const p = url.pathname;
  if (p === "/api/health") return json({ ok: true, service: "stonic-web", time: (/* @__PURE__ */ new Date()).toISOString() }, 200, PUBLIC_CORS);
  if (p === "/api/time") return json({ ok: true, now: Date.now(), iso: (/* @__PURE__ */ new Date()).toISOString() }, 200, PUBLIC_CORS);
  if (p === "/api/config/public" && req.method === "GET") return publicConfig(env);
  if (p === "/api/me/entitlement" && req.method === "GET") return entitlement(req, env, url);
  if (req.method !== "POST") return null;
  if (p === "/api/telemetry/app-open") return ingest(req, env, "events", "ingest_app_events", cleanOpen);
  if (p === "/api/telemetry/runs") return ingest(req, env, "runs", "ingest_run_events", cleanRun);
  if (p === "/api/telemetry/onboarding") return ingest(req, env, "steps", "ingest_onboarding_steps", cleanStep);
  if (p === "/api/feedback") return feedback(req, env);
  return null;
}
__name(handleApp, "handleApp");

// worker/routes/auth.ts
var EMAIL_RE = /^[^\s@]{1,64}@[^\s@]{1,255}\.[^\s@]{2,}$/;
function withCookies(res, cookies) {
  for (const c of cookies) res.headers.append("set-cookie", c);
  return res;
}
__name(withCookies, "withCookies");
function authError(status, data) {
  const d = data && typeof data === "object" ? data : {};
  const code = String(d.error_code || d.code || d.error || "auth_error");
  let message = String(d.error_description || d.msg || d.message || "Request failed.");
  if (code === "invalid_credentials" || /invalid login credentials/i.test(message)) message = "Wrong email or password.";
  if (code === "email_not_confirmed") message = "Please confirm your email first (check your inbox), then sign in.";
  const s = status >= 400 && status < 500 ? status : 502;
  return fail(s === 400 ? 401 : s, code, message);
}
__name(authError, "authError");
async function handleAuth(req, env, url) {
  const path = url.pathname;
  const ip = clientIp(req);
  if (path === "/api/auth/session" && req.method === "GET") {
    const s = await getSession(req, env, url);
    if (!s) return json({ ok: true, signedIn: false });
    return withCookies(json({ ok: true, signedIn: true, user: publicUser(env, s.user) }), s.setCookies);
  }
  if (path === "/api/me" && req.method === "GET") {
    const s = await getSession(req, env, url);
    if (!s) return fail(401, "not_signed_in", "Sign in required.");
    const ent = await rest(
      env,
      `entitlements?user_id=eq.${encodeURIComponent(s.user.id)}&select=plan,status,period_end,updated_at&limit=1`,
      { token: s.token }
    );
    return withCookies(
      json({ ok: true, user: publicUser(env, s.user), entitlement: ent.ok && ent.data ? ent.data[0] ?? null : null }),
      s.setCookies
    );
  }
  if (path === "/api/auth/google" && req.method === "GET") {
    const verifierBytes = crypto.getRandomValues(new Uint8Array(48));
    const verifier = b64url(verifierBytes);
    const challenge = b64url(new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier))));
    const secure = isSecure(url);
    const next = safeNextPath(url.searchParams.get("next"));
    const authorize = `${env.SUPABASE_URL}/auth/v1/authorize?provider=google&redirect_to=${encodeURIComponent(`${url.origin}/api/auth/callback`)}&code_challenge=${challenge}&code_challenge_method=s256`;
    const res = new Response(null, { status: 302, headers: { location: authorize, "cache-control": "no-store" } });
    res.headers.append("set-cookie", serializeCookie("sb_pkce", verifier, { maxAge: 600, secure, path: "/api/auth" }));
    res.headers.append("set-cookie", serializeCookie("sb_next", next, { maxAge: 600, secure, path: "/api/auth" }));
    return res;
  }
  if (path === "/api/auth/callback" && req.method === "GET") {
    const secure = isSecure(url);
    const cookies = parseCookies(req);
    const fin = /* @__PURE__ */ __name((location, extra = []) => {
      const r2 = new Response(null, { status: 302, headers: { location, "cache-control": "no-store" } });
      for (const c of extra) r2.headers.append("set-cookie", c);
      r2.headers.append("set-cookie", clearCookie("sb_pkce", secure, "/api/auth"));
      r2.headers.append("set-cookie", clearCookie("sb_next", secure, "/api/auth"));
      return r2;
    }, "fin");
    const code = url.searchParams.get("code");
    const verifier = cookies.sb_pkce;
    if (!code || !verifier) {
      const msg = url.searchParams.get("error_description") || "Sign-in was cancelled.";
      return fin(`/login?error=${encodeURIComponent(msg.slice(0, 200))}`);
    }
    const r = await auth(env, "token?grant_type=pkce", {
      method: "POST",
      body: { auth_code: code, code_verifier: verifier }
    });
    if (!r.ok || !r.data?.access_token) return fin("/login?error=" + encodeURIComponent("Google sign-in failed. Please try again."));
    return fin(safeNextPath(cookies.sb_next), sessionCookies(r.data, url));
  }
  if (!path.startsWith("/api/auth/") || req.method !== "POST") return null;
  if (!isSameSiteRequest(req, url)) return fail(403, "bad_origin", "Cross-site request blocked.");
  if (path === "/api/auth/logout") {
    const s = await getSession(req, env, url);
    if (s) await auth(env, "logout", { method: "POST", token: s.token });
    return withCookies(json({ ok: true }), clearSessionCookies(url));
  }
  const body = await readJson(req);
  if (!body) return fail(400, "bad_request", "Invalid request body.");
  const email = typeof body.email === "string" ? body.email.trim().toLowerCase() : "";
  const password = typeof body.password === "string" ? body.password : "";
  if (path === "/api/auth/login") {
    if (rateLimited(`login:${ip}`, 12, 6e4)) return fail(429, "rate_limited", "Too many attempts. Wait a minute.");
    if (!EMAIL_RE.test(email) || !password || password.length > 200) return fail(400, "bad_request", "Enter your email and password.");
    const r = await auth(env, "token?grant_type=password", {
      method: "POST",
      body: { email, password }
    });
    if (!r.ok || !r.data?.access_token) return authError(r.status, r.data);
    const user = r.data.user || {};
    return withCookies(json({ ok: true, user: publicUser(env, user) }), sessionCookies(r.data, url));
  }
  if (path === "/api/auth/signup") {
    if (rateLimited(`signup:${ip}`, 6, 10 * 6e4)) return fail(429, "rate_limited", "Too many attempts. Try again later.");
    if (!EMAIL_RE.test(email)) return fail(400, "bad_request", "Enter a valid email address.");
    if (password.length < 8 || password.length > 200) return fail(400, "weak_password", "Password must be at least 8 characters.");
    const r = await auth(
      env,
      `signup?redirect_to=${encodeURIComponent(`${url.origin}/login`)}`,
      { method: "POST", body: { email, password } }
    );
    if (!r.ok) return authError(r.status, r.data);
    if (r.data?.access_token) {
      return withCookies(json({ ok: true, needsConfirmation: false, user: publicUser(env, r.data.user || {}) }), sessionCookies(r.data, url));
    }
    return json({ ok: true, needsConfirmation: true });
  }
  if (path === "/api/auth/forgot") {
    if (rateLimited(`forgot:${ip}`, 5, 10 * 6e4)) return fail(429, "rate_limited", "Too many attempts. Try again later.");
    if (EMAIL_RE.test(email)) {
      await auth(env, `recover?redirect_to=${encodeURIComponent(`${url.origin}/reset-password`)}`, { method: "POST", body: { email } });
    }
    return json({ ok: true });
  }
  if (path === "/api/auth/reset") {
    const token = typeof body.access_token === "string" ? body.access_token : "";
    if (!/^[A-Za-z0-9._-]{20,4096}$/.test(token)) return fail(400, "bad_request", "This reset link is not valid.");
    if (password.length < 8 || password.length > 200) return fail(400, "weak_password", "Password must be at least 8 characters.");
    const r = await auth(env, "user", { method: "PUT", token, body: { password } });
    if (!r.ok) return authError(r.status, r.data);
    return json({ ok: true });
  }
  return null;
}
__name(handleAuth, "handleAuth");

// worker/lib/sign.ts
var cachedFor = null;
var cachedKey = null;
async function privateKey(env) {
  const raw = env.UPDATE_SIGNING_KEY;
  if (!raw) return null;
  if (cachedKey && cachedFor === raw) return cachedKey;
  try {
    cachedKey = await crypto.subtle.importKey("pkcs8", b64decode(raw), { name: "Ed25519" }, true, ["sign"]);
    cachedFor = raw;
    return cachedKey;
  } catch (e) {
    console.error("signing key import failed", String(e));
    return null;
  }
}
__name(privateKey, "privateKey");
async function signPayload(env, payload) {
  const key = await privateKey(env);
  if (!key) return null;
  const text = JSON.stringify(payload);
  const sig = await crypto.subtle.sign({ name: "Ed25519" }, key, new TextEncoder().encode(text));
  return { alg: "Ed25519", keyId: env.UPDATE_KEY_ID || "k1", payload: text, signature: b64encode(new Uint8Array(sig)) };
}
__name(signPayload, "signPayload");
async function publicKeyB64(env) {
  const key = await privateKey(env);
  if (!key) return null;
  const jwk = await crypto.subtle.exportKey("jwk", key);
  if (!jwk.x) return null;
  const std = jwk.x.replace(/-/g, "+").replace(/_/g, "/");
  return std + "=".repeat((4 - std.length % 4) % 4);
}
__name(publicKeyB64, "publicKeyB64");

// worker/routes/update.ts
var PLATFORMS = ["win32", "darwin", "linux"];
var CHANNELS = ["stable", "beta"];
var INSTALL_RE = /^[A-Za-z0-9_-]{8,64}$/;
var SIGNATURE_VALIDITY_MS = 60 * 60 * 1e3;
var feedHeaders = { ...PUBLIC_CORS, "cache-control": "public, max-age=30, s-maxage=30" };
async function loadSettings(env) {
  const r = await rest(env, "update_settings?select=exe_updates_enabled,dynamic_updates_enabled,message&id=eq.1&limit=1");
  const row = r.ok && Array.isArray(r.data) ? r.data[0] : null;
  return row ?? { exe_updates_enabled: true, dynamic_updates_enabled: true, message: null };
}
__name(loadSettings, "loadSettings");
function validParams(url, versionKey) {
  const version = url.searchParams.get(versionKey) || "";
  const platform = url.searchParams.get("platform") || "win32";
  const channel = url.searchParams.get("channel") || "stable";
  const installRaw = url.searchParams.get("install") || url.searchParams.get("device") || "";
  const install = INSTALL_RE.test(installRaw) ? installRaw : null;
  if (!isVersion(version)) return { error: `?${versionKey}=<x.y.z> is required` };
  if (!PLATFORMS.includes(platform)) return { error: "unknown platform" };
  if (!CHANNELS.includes(channel)) return { error: "unknown channel" };
  return { version, platform, channel, install };
}
__name(validParams, "validParams");
async function signedBlock(env, payload) {
  const now = Date.now();
  const full = {
    v: 1,
    ...payload,
    issuedAt: new Date(now).toISOString(),
    validUntil: new Date(now + SIGNATURE_VALIDITY_MS).toISOString()
  };
  return { full, signed: await signPayload(env, full) };
}
__name(signedBlock, "signedBlock");
async function exeFeed(env, url) {
  const p = validParams(url, "current");
  if ("error" in p) return fail(400, "bad_request", p.error, feedHeaders);
  const settings2 = await loadSettings(env);
  const base = {
    ok: true,
    current: p.version,
    platform: p.platform,
    channel: p.channel,
    serverTime: (/* @__PURE__ */ new Date()).toISOString()
  };
  if (!settings2.exe_updates_enabled) {
    return json({ ...base, updateAvailable: false, disabled: true, message: settings2.message, signed: null }, 200, feedHeaders);
  }
  const channels = p.channel === "beta" ? "(stable,beta)" : "(stable)";
  const r = await rest(
    env,
    `releases?published=eq.true&platform=eq.${p.platform}&channel=in.${channels}&select=*&limit=200`
  );
  let rows = r.ok && Array.isArray(r.data) ? r.data : [];
  rows = rows.sort((a, b) => cmpVersion(b.version, a.version));
  let latest = null;
  for (const row of rows) {
    if (row.mandatory || await inRollout(row.rollout_percent, p.install, `exe:${row.version}`)) {
      latest = row;
      break;
    }
  }
  if (!latest) {
    const legacy = await rest(env, "payment_config?select=payload&id=eq.default&limit=1");
    const pl = legacy.ok && Array.isArray(legacy.data) ? legacy.data[0]?.payload : null;
    const v = String(pl?.latest_version || pl?.app_version || "").trim();
    if (pl && isVersion(v)) {
      const releaseUrl = String(pl.release_url || "");
      return json({
        ...base,
        updateAvailable: isNewer(v, p.version),
        legacy: true,
        mandatory: false,
        latest_version: v,
        app_version: v,
        release_url: releaseUrl,
        release: { version: v, releasePageUrl: releaseUrl || null, downloadUrl: null, sha256: null },
        signed: null
      }, 200, feedHeaders);
    }
    return json({ ...base, updateAvailable: false, signed: null }, 200, feedHeaders);
  }
  const newer = isNewer(latest.version, p.version);
  const pendingMandatory = rows.some((x) => x.mandatory && isNewer(x.version, p.version));
  const minSupported = latest.min_supported_version;
  const belowMin = Boolean(minSupported && isNewer(minSupported, p.version));
  const mandatory = newer && (pendingMandatory || belowMin);
  const release = {
    version: latest.version,
    channel: latest.channel,
    platform: latest.platform,
    notes: latest.notes,
    downloadUrl: latest.download_url,
    releasePageUrl: latest.release_page_url,
    fileName: latest.file_name,
    sizeBytes: latest.size_bytes,
    sha256: latest.sha256,
    publishedAt: latest.published_at
  };
  const decision = {
    kind: "exe",
    platform: p.platform,
    channel: p.channel,
    current: p.version,
    updateAvailable: newer,
    mandatory,
    minSupportedVersion: minSupported,
    belowMinSupported: belowMin,
    release: newer ? release : null
  };
  const { signed } = await signedBlock(env, decision);
  return json({
    ...base,
    updateAvailable: newer,
    mandatory,
    minSupportedVersion: minSupported,
    belowMinSupported: belowMin,
    release,
    // Same keys the app already reads from Supabase payment_config (backwards compatible).
    latest_version: latest.version,
    app_version: latest.version,
    release_url: latest.release_page_url || latest.download_url,
    signed
  }, 200, feedHeaders);
}
__name(exeFeed, "exeFeed");
function bundleUrl(row, url) {
  return row.bundle_url || `${url.origin}/dl/dynamic/${row.bundle_path}`;
}
__name(bundleUrl, "bundleUrl");
async function dynamicFeed(env, url) {
  const p = validParams(url, "app");
  if ("error" in p) return fail(400, "bad_request", p.error, feedHeaders);
  const applied = url.searchParams.get("patch");
  const settings2 = await loadSettings(env);
  const base = { ok: true, app: p.version, channel: p.channel, serverTime: (/* @__PURE__ */ new Date()).toISOString() };
  if (!settings2.dynamic_updates_enabled) {
    const { signed: signed2 } = await signedBlock(env, {
      kind: "dynamic",
      channel: p.channel,
      app: p.version,
      killAll: true,
      revoked: [],
      patch: null
    });
    return json({ ...base, update: false, killAll: true, revoked: [], patch: null, message: settings2.message, signed: signed2 }, 200, feedHeaders);
  }
  const channels = p.channel === "beta" ? "(stable,beta)" : "(stable)";
  const r = await rest(
    env,
    `dynamic_updates?published_at=not.is.null&channel=in.${channels}&select=*&limit=200`
  );
  const rows = (r.ok && Array.isArray(r.data) ? r.data : []).filter((x) => inRange(p.version, x.target_min_app, x.target_max_app));
  const revoked = rows.filter((x) => x.kill_switch).map((x) => x.version).sort(cmpVersion);
  const candidates = rows.filter((x) => x.enabled && !x.kill_switch).sort((a, b) => cmpVersion(b.version, a.version));
  let pick = null;
  for (const row of candidates) {
    if (await inRollout(row.rollout_percent, p.install, `dyn:${row.version}`)) {
      pick = row;
      break;
    }
  }
  if (pick && applied && isVersion(applied) && cmpVersion(pick.version, applied) <= 0) pick = null;
  const patch = pick ? {
    version: pick.version,
    kind: pick.patch_kind,
    url: bundleUrl(pick, url),
    sha256: pick.sha256,
    sizeBytes: pick.size_bytes,
    notes: pick.notes,
    targetMinApp: pick.target_min_app,
    targetMaxApp: pick.target_max_app,
    rolloutPercent: pick.rollout_percent,
    publishedAt: pick.published_at
  } : null;
  const { signed } = await signedBlock(env, {
    kind: "dynamic",
    channel: p.channel,
    app: p.version,
    killAll: false,
    revoked,
    patch
  });
  return json({ ...base, update: Boolean(patch), killAll: false, revoked, patch, signed }, 200, feedHeaders);
}
__name(dynamicFeed, "dynamicFeed");
async function pubkey(env) {
  const key = await publicKeyB64(env);
  if (!key) {
    return json({ ok: false, error: "signing_not_configured", message: "No signing key is configured on the server yet." }, 404, feedHeaders);
  }
  return json({ ok: true, alg: "Ed25519", keyId: env.UPDATE_KEY_ID || "k1", publicKey: key, encoding: "base64 raw 32 bytes" }, 200, feedHeaders);
}
__name(pubkey, "pubkey");
async function releaseList(env) {
  const r = await rest(
    env,
    "releases?published=eq.true&select=version,platform,channel,notes,download_url,release_page_url,file_name,size_bytes,sha256,mandatory,published_at&limit=200"
  );
  const rows = (r.ok && Array.isArray(r.data) ? r.data : []).sort((a, b) => cmpVersion(b.version, a.version));
  return json({ ok: true, releases: rows }, 200, { ...PUBLIC_CORS, "cache-control": "public, max-age=60, s-maxage=60" });
}
__name(releaseList, "releaseList");
var BUNDLE_PATH_RE = /^[A-Za-z0-9][A-Za-z0-9._\-/]{0,299}$/;
async function downloadDynamic(env, url) {
  let path = "";
  try {
    path = decodeURIComponent(url.pathname.slice("/dl/dynamic/".length));
  } catch {
  }
  if (!BUNDLE_PATH_RE.test(path) || path.includes("..") || path.includes("//")) return fail(404, "not_found");
  const upstream = await fetch(`${env.SUPABASE_URL}/storage/v1/object/public/app-updates/${path.split("/").map(encodeURIComponent).join("/")}`);
  if (!upstream.ok || !upstream.body) return fail(404, "not_found");
  const headers = new Headers({
    "content-type": "application/octet-stream",
    "content-disposition": `attachment; filename="${path.split("/").pop()}"`,
    "cache-control": "public, max-age=3600",
    "x-content-type-options": "nosniff",
    ...PUBLIC_CORS
  });
  const len = upstream.headers.get("content-length");
  if (len) headers.set("content-length", len);
  return new Response(upstream.body, { status: 200, headers });
}
__name(downloadDynamic, "downloadDynamic");
async function handleUpdate(req, env, url) {
  const p = url.pathname;
  if (req.method !== "GET" && req.method !== "HEAD") return null;
  if (p === "/api/update/exe") return exeFeed(env, url);
  if (p === "/api/update/dynamic") return dynamicFeed(env, url);
  if (p === "/api/update/pubkey") return pubkey(env);
  if (p === "/api/releases") return releaseList(env);
  if (p.startsWith("/dl/dynamic/")) return downloadDynamic(env, url);
  if (p === "/staged/latest.json") {
    return json({ ok: false, error: "no_staged_channel" }, 404, { "cache-control": "no-store" });
  }
  return null;
}
__name(handleUpdate, "handleUpdate");

// worker/index.ts
function redirectToLogin(url) {
  const next = encodeURIComponent(url.pathname + url.search);
  return new Response(null, { status: 302, headers: { location: `/login?next=${next}`, "cache-control": "no-store" } });
}
__name(redirectToLogin, "redirectToLogin");
function deniedPage(email) {
  const esc = email.replace(/[<>&"']/g, "");
  const html = `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex"><title>Access denied</title>
<style>html,body{height:100%;margin:0}body{display:grid;place-items:center;background:#000;color:#a1a1a6;font:15px/1.6 Inter,system-ui,sans-serif;text-align:center;padding:2rem}
h1{color:#fff;font-size:1.6rem;margin:0 0 .6rem}a{color:#22d3ee}</style></head>
<body><main><h1>Access denied</h1><p>${esc} is not an administrator of this site.</p><p><a href="/account">Back to my account</a></p></main></body></html>`;
  return new Response(html, { status: 403, headers: { "content-type": "text/html; charset=utf-8", "cache-control": "no-store", "x-robots-tag": "noindex" } });
}
__name(deniedPage, "deniedPage");
async function guardedAsset(req, env, url, adminOnly) {
  const s = await getSession(req, env, url);
  if (!s) return redirectToLogin(url);
  if (adminOnly && !isAdmin(env, s.user)) return deniedPage(s.user.email || "This account");
  const res = await env.ASSETS.fetch(req);
  const out = new Response(res.body, res);
  out.headers.set("cache-control", "no-store");
  out.headers.set("x-robots-tag", "noindex, nofollow");
  for (const c of s.setCookies) out.headers.append("set-cookie", c);
  return out;
}
__name(guardedAsset, "guardedAsset");
var worker_default = {
  async fetch(req, env) {
    const url = new URL(req.url);
    const path = url.pathname;
    try {
      if (req.method === "OPTIONS" && (path.startsWith("/api/") || path.startsWith("/dl/"))) {
        return new Response(null, { status: 204, headers: PUBLIC_CORS });
      }
      if (path === "/admin" || path.startsWith("/admin/")) return await guardedAsset(req, env, url, true);
      if (path === "/account") return await guardedAsset(req, env, url, false);
      if (path.startsWith("/api/")) {
        const r = await handleAuth(req, env, url) ?? await handleAdmin(req, env, url) ?? await handleUpdate(req, env, url) ?? await handleApp(req, env, url);
        return r ?? fail(404, "not_found", "Unknown API route.");
      }
      if (path.startsWith("/dl/") || path.startsWith("/staged/")) {
        return await handleUpdate(req, env, url) ?? fail(404, "not_found");
      }
    } catch (e) {
      console.error("unhandled", e);
      return fail(500, "server_error", "Unexpected server error.");
    }
    return env.ASSETS.fetch(req);
  }
};

// node_modules/wrangler/templates/middleware/middleware-ensure-req-body-drained.ts
var drainBody = /* @__PURE__ */ __name(async (request, env, _ctx, middlewareCtx) => {
  try {
    return await middlewareCtx.next(request, env);
  } finally {
    try {
      if (request.body !== null && !request.bodyUsed) {
        const reader = request.body.getReader();
        while (!(await reader.read()).done) {
        }
      }
    } catch (e) {
      console.error("Failed to drain the unused request body.", e);
    }
  }
}, "drainBody");
var middleware_ensure_req_body_drained_default = drainBody;

// node_modules/wrangler/templates/middleware/middleware-miniflare3-json-error.ts
function reduceError(e) {
  return {
    name: e?.name,
    message: e?.message ?? String(e),
    stack: e?.stack,
    cause: e?.cause === void 0 ? void 0 : reduceError(e.cause)
  };
}
__name(reduceError, "reduceError");
var jsonError = /* @__PURE__ */ __name(async (request, env, _ctx, middlewareCtx) => {
  try {
    return await middlewareCtx.next(request, env);
  } catch (e) {
    const error = reduceError(e);
    const body = JSON.stringify(error);
    const headers = {
      "Content-Type": "application/json",
      "MF-Experimental-Error-Stack": "true"
    };
    const encoded = encodeURIComponent(body);
    if (encoded.length <= 8192) {
      headers["MF-Experimental-Error-Stack-Payload"] = encoded;
    }
    return new Response(body, { status: 500, headers });
  }
}, "jsonError");
var middleware_miniflare3_json_error_default = jsonError;

// .wrangler/tmp/bundle-K8M1OC/middleware-insertion-facade.js
var __INTERNAL_WRANGLER_MIDDLEWARE__ = [
  middleware_ensure_req_body_drained_default,
  middleware_miniflare3_json_error_default
];
var middleware_insertion_facade_default = worker_default;

// node_modules/wrangler/templates/middleware/common.ts
var __facade_middleware__ = [];
function __facade_register__(...args) {
  __facade_middleware__.push(...args.flat());
}
__name(__facade_register__, "__facade_register__");
function __facade_invokeChain__(request, env, ctx, dispatch, middlewareChain) {
  const [head, ...tail] = middlewareChain;
  const middlewareCtx = {
    dispatch,
    next(newRequest, newEnv) {
      return __facade_invokeChain__(newRequest, newEnv, ctx, dispatch, tail);
    }
  };
  return head(request, env, ctx, middlewareCtx);
}
__name(__facade_invokeChain__, "__facade_invokeChain__");
function __facade_invoke__(request, env, ctx, dispatch, finalMiddleware) {
  return __facade_invokeChain__(request, env, ctx, dispatch, [
    ...__facade_middleware__,
    finalMiddleware
  ]);
}
__name(__facade_invoke__, "__facade_invoke__");

// .wrangler/tmp/bundle-K8M1OC/middleware-loader.entry.ts
var __Facade_ScheduledController__ = class ___Facade_ScheduledController__ {
  constructor(scheduledTime, cron, noRetry) {
    this.scheduledTime = scheduledTime;
    this.cron = cron;
    this.#noRetry = noRetry;
  }
  scheduledTime;
  cron;
  static {
    __name(this, "__Facade_ScheduledController__");
  }
  #noRetry;
  noRetry() {
    if (!(this instanceof ___Facade_ScheduledController__)) {
      throw new TypeError("Illegal invocation");
    }
    this.#noRetry();
  }
};
function wrapExportedHandler(worker) {
  if (__INTERNAL_WRANGLER_MIDDLEWARE__ === void 0 || __INTERNAL_WRANGLER_MIDDLEWARE__.length === 0) {
    return worker;
  }
  for (const middleware of __INTERNAL_WRANGLER_MIDDLEWARE__) {
    __facade_register__(middleware);
  }
  const fetchDispatcher = /* @__PURE__ */ __name(function(request, env, ctx) {
    if (worker.fetch === void 0) {
      throw new Error("Handler does not export a fetch() function.");
    }
    return worker.fetch(request, env, ctx);
  }, "fetchDispatcher");
  return {
    ...worker,
    fetch(request, env, ctx) {
      const dispatcher = /* @__PURE__ */ __name(function(type, init) {
        if (type === "scheduled" && worker.scheduled !== void 0) {
          const controller = new __Facade_ScheduledController__(
            Date.now(),
            init.cron ?? "",
            () => {
            }
          );
          return worker.scheduled(controller, env, ctx);
        }
      }, "dispatcher");
      return __facade_invoke__(request, env, ctx, dispatcher, fetchDispatcher);
    }
  };
}
__name(wrapExportedHandler, "wrapExportedHandler");
function wrapWorkerEntrypoint(klass) {
  if (__INTERNAL_WRANGLER_MIDDLEWARE__ === void 0 || __INTERNAL_WRANGLER_MIDDLEWARE__.length === 0) {
    return klass;
  }
  for (const middleware of __INTERNAL_WRANGLER_MIDDLEWARE__) {
    __facade_register__(middleware);
  }
  return class extends klass {
    #fetchDispatcher = /* @__PURE__ */ __name((request, env, ctx) => {
      this.env = env;
      this.ctx = ctx;
      if (super.fetch === void 0) {
        throw new Error("Entrypoint class does not define a fetch() function.");
      }
      return super.fetch(request);
    }, "#fetchDispatcher");
    #dispatcher = /* @__PURE__ */ __name((type, init) => {
      if (type === "scheduled" && super.scheduled !== void 0) {
        const controller = new __Facade_ScheduledController__(
          Date.now(),
          init.cron ?? "",
          () => {
          }
        );
        return super.scheduled(controller);
      }
    }, "#dispatcher");
    fetch(request) {
      return __facade_invoke__(
        request,
        this.env,
        this.ctx,
        this.#dispatcher,
        this.#fetchDispatcher
      );
    }
  };
}
__name(wrapWorkerEntrypoint, "wrapWorkerEntrypoint");
var WRAPPED_ENTRY;
if (typeof middleware_insertion_facade_default === "object") {
  WRAPPED_ENTRY = wrapExportedHandler(middleware_insertion_facade_default);
} else if (typeof middleware_insertion_facade_default === "function") {
  WRAPPED_ENTRY = wrapWorkerEntrypoint(middleware_insertion_facade_default);
}
var middleware_loader_entry_default = WRAPPED_ENTRY;
export {
  __INTERNAL_WRANGLER_MIDDLEWARE__,
  middleware_loader_entry_default as default
};
//# sourceMappingURL=index.js.map
