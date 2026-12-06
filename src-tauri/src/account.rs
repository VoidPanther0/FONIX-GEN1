//! Account / session / access layer (port of the auth + access parts of
//! Stonic/main/ipc/app-handlers.js). Reads and writes the same files in
//! `%APPDATA%\Fonix_Gen1`, so an existing sign-in and device id carry over.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use tauri::async_runtime::Mutex as AsyncMutex;
use tauri::{AppHandle, Emitter};

const DEFAULT_API_BASE: &str = "https://fonix-ai-webside.sachin-sapkota-dev.workers.dev";
const LOGIN_TTL_MS: u128 = 10 * 60 * 1000;

// ── paths ────────────────────────────────────────────────────────────────────

/// Electron's `userData` for this app: `%APPDATA%\Fonix_Gen1`.
pub fn user_data_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("Fonix_Gen1")
}

fn session_path() -> PathBuf { user_data_dir().join("supabase-session.json") }

fn now_ms() -> u128 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0) }

// ── worker (website API) client ──────────────────────────────────────────────

pub(crate) fn api_base() -> String {
    let raw = std::env::var("STONIC_API_BASE").unwrap_or_else(|_| DEFAULT_API_BASE.to_string());
    let raw = raw.trim().trim_end_matches('/').to_string();
    let lower = raw.to_ascii_lowercase();
    let local = ["http://localhost", "http://127.0.0.1"].iter().any(|p| {
        lower.strip_prefix(p).map(|r| r.is_empty() || r.starts_with(':') || r.starts_with('/')).unwrap_or(false)
    });
    if lower.starts_with("https://") || local { raw } else { DEFAULT_API_BASE.to_string() }
}

fn client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| reqwest::Client::builder().timeout(Duration::from_secs(15)).build().unwrap())
}

pub struct WorkerResp {
    pub ok: bool,
    pub status: u16,
    pub data: Option<Value>,
}

/// Never fails: a network error is `ok:false, status:0` (same contract as workerRequest in JS).
async fn worker_request(path: &str, method: &str, body: Option<Value>, token: Option<&str>, headers: &[(&str, String)]) -> WorkerResp {
    let m = reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::GET);
    let mut req = client().request(m, format!("{}{}", api_base(), path)).header("Accept", "application/json");
    if let Some(t) = token { req = req.bearer_auth(t); }
    for (k, v) in headers { req = req.header(*k, v); }
    if let Some(b) = body { req = req.json(&b); }
    match req.send().await {
        Ok(res) => {
            let status = res.status().as_u16();
            let ok = res.status().is_success();
            let text = res.text().await.unwrap_or_default();
            WorkerResp { ok, status, data: serde_json::from_str(&text).ok() }
        }
        Err(_) => WorkerResp { ok: false, status: 0, data: None },
    }
}

// ── session storage ──────────────────────────────────────────────────────────

fn session_cell() -> &'static Mutex<(bool, Option<Value>)> {
    static S: OnceLock<Mutex<(bool, Option<Value>)>> = OnceLock::new();
    S.get_or_init(|| Mutex::new((false, None)))
}

pub(crate) fn load_session() -> Option<Value> {
    let mut g = session_cell().lock().unwrap();
    if !g.0 {
        g.0 = true;
        g.1 = std::fs::read_to_string(session_path()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).filter(|v| v.is_object());
    }
    g.1.clone()
}

fn persist_session(next: Value) {
    let _ = std::fs::create_dir_all(user_data_dir());
    if let Ok(t) = serde_json::to_string_pretty(&next) { let _ = std::fs::write(session_path(), t); }
    *session_cell().lock().unwrap() = (true, Some(next));
}

fn clear_session() {
    let old = {
        let mut g = session_cell().lock().unwrap();
        g.0 = true;
        g.1.take()
    };
    let _ = std::fs::remove_file(session_path());
    // Best effort: revoke the refresh token on the server too (fire and forget).
    if let Some(tok) = old.as_ref().and_then(|s| s.get("access_token")).and_then(|t| t.as_str()).map(String::from) {
        tauri::async_runtime::spawn(async move {
            let _ = worker_request("/api/auth/app/logout", "POST", Some(json!({})), Some(&tok), &[]).await;
        });
    }
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str { v.get(key).and_then(|x| x.as_str()).unwrap_or("") }

fn session_from_auth(data: &Value) -> Value {
    let expires_in = data.get("expires_in").and_then(|x| x.as_f64()).filter(|n| *n > 0.0).unwrap_or(3600.0);
    json!({
        "access_token": data.get("access_token").cloned().unwrap_or(Value::Null),
        "refresh_token": data.get("refresh_token").cloned().unwrap_or(Value::Null),
        "expires_at": now_ms() as f64 + expires_in * 1000.0,
        "user": data.get("user").cloned().unwrap_or(Value::Null),
    })
}

struct RefreshError { status: u16, message: String }

async fn refresh_session() -> Result<Value, RefreshError> {
    // One refresh at a time: refresh tokens rotate, so two parallel calls would invalidate each other.
    static LOCK: OnceLock<AsyncMutex<()>> = OnceLock::new();
    let _g = LOCK.get_or_init(|| AsyncMutex::new(())).lock().await;
    let current = load_session().ok_or(RefreshError { status: 0, message: "No refresh token.".into() })?;
    // Another caller may have refreshed while we waited.
    if current.get("expires_at").and_then(|v| v.as_f64()).map(|e| e - now_ms() as f64 > 120_000.0).unwrap_or(false) {
        return Ok(current);
    }
    let rt = s(&current, "refresh_token").to_string();
    if rt.is_empty() { return Err(RefreshError { status: 0, message: "No refresh token.".into() }); }
    let r = worker_request("/api/auth/app/refresh", "POST", Some(json!({ "refresh_token": rt })), None, &[]).await;
    if !r.ok {
        let msg = r.data.as_ref().and_then(|d| d.get("message")).and_then(|m| m.as_str()).unwrap_or("Session refresh failed.").to_string();
        // only a real "token is dead" answer signs the user out
        return Err(RefreshError { status: if r.status == 401 { 401 } else { 0 }, message: msg });
    }
    let data = r.data.as_ref().and_then(|d| d.get("session")).cloned().unwrap_or(Value::Null);
    if data.get("access_token").and_then(|t| t.as_str()).is_none() {
        return Err(RefreshError { status: 0, message: "The server did not return a session.".into() });
    }
    let mut next = session_from_auth(&data);
    if next.get("user").map(|u| u.is_null()).unwrap_or(true) {
        if let Some(u) = current.get("user") { next["user"] = u.clone(); }
    }
    persist_session(next.clone());
    Ok(next)
}

pub(crate) async fn ensure_fresh_session() -> Option<Value> {
    let current = load_session()?;
    if s(&current, "access_token").is_empty() { return None; }
    if current.get("expires_at").and_then(|v| v.as_f64()).map(|e| e - now_ms() as f64 > 120_000.0).unwrap_or(false) {
        return Some(current);
    }
    if s(&current, "refresh_token").is_empty() { return Some(current); }
    match refresh_session().await {
        Ok(n) => Some(n),
        Err(e) => {
            eprintln!("[Auth] Session refresh failed: {}", e.message);
            if matches!(e.status, 400 | 401 | 403) { clear_session(); None } else { Some(current) }
        }
    }
}

// ── machine id ───────────────────────────────────────────────────────────────

fn hash32(raw: &str) -> String {
    let d = Sha256::digest(raw.as_bytes());
    d.iter().map(|b| format!("{:02x}", b)).collect::<String>()[..32].to_string()
}

/// Same persisted id Electron used (`machine-id.json`). Without that file the id falls back to the
/// hostname/CPU formula and is NOT saved: the disk-serial formula is ported with the device stage.
fn machine_id() -> String {
    static ID: OnceLock<String> = OnceLock::new();
    ID.get_or_init(|| {
        let cached = std::fs::read_to_string(user_data_dir().join("machine-id.json")).ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v.get("id").and_then(|i| i.as_str()).map(String::from))
            .filter(|i| i.len() == 32 && i.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        cached.unwrap_or_else(|| {
            let host = std::env::var("COMPUTERNAME").unwrap_or_default();
            let cpu = std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_default();
            hash32(&format!("{host}{cpu}"))
        })
    }).clone()
}

/// The Worker accepts device ids matching this pattern; hash anything else so it always passes.
fn safe_device_id(id: &str) -> String {
    let b = id.as_bytes();
    let ok = (6..=128).contains(&b.len())
        && b[0].is_ascii_alphanumeric()
        && b.iter().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b':' | b'-'));
    if ok { id.to_string() } else { Sha256::digest(id.as_bytes()).iter().map(|x| format!("{:02x}", x)).collect() }
}

// ── access envelope ──────────────────────────────────────────────────────────

fn last_envelope() -> &'static Mutex<Value> {
    static E: OnceLock<Mutex<Value>> = OnceLock::new();
    E.get_or_init(|| Mutex::new(json!({ "approved": false })))
}

/// The Worker's /api/me/entitlement answer is the ONLY source of truth for access.
/// Any failure (offline, 401, bad answer) means "not approved": fail closed.
pub(crate) async fn access_envelope() -> Value {
    let Some(current) = ensure_fresh_session().await.filter(|c| c.get("user").map(|u| !u.is_null()).unwrap_or(false)) else {
        *last_envelope().lock().unwrap() = json!({ "approved": false });
        return json!({ "success": false, "approved": false, "error": "Not signed in." });
    };
    let device = machine_id();
    let path = format!("/api/me/entitlement?deviceId={}", urlenc(&safe_device_id(&device)));
    let r = worker_request(&path, "GET", None, Some(s(&current, "access_token")), &[("X-Stonic-Device", device)]).await;
    let ent = match (&r.data, r.ok) {
        (Some(d), true) if d.is_object() => d.clone(),
        _ => {
            *last_envelope().lock().unwrap() = json!({ "approved": false });
            let why = match r.status { 401 => "Please sign in again.".to_string(), 0 => "Could not reach the Fonix server.".to_string(), n => format!("Server said {n}.") };
            return json!({ "success": false, "approved": false, "error": format!("Could not check your plan. {why}") });
        }
    };
    let approved = ent.get("approved") == Some(&Value::Bool(true));
    let plan = ent.get("plan").and_then(|p| p.as_str()).filter(|p| !p.is_empty()).map(String::from);
    let status = ent.get("status").and_then(|p| p.as_str()).filter(|p| !p.is_empty()).unwrap_or("none").to_string();
    let period_end = ent.get("periodEnd").cloned().filter(|p| !p.is_null()).unwrap_or(Value::Null);
    let email = ent.get("email").and_then(|e| e.as_str()).filter(|e| !e.is_empty())
        .or_else(|| current.get("user").and_then(|u| u.get("email")).and_then(|e| e.as_str())).unwrap_or("").to_string();
    *last_envelope().lock().unwrap() = json!({ "approved": approved, "plan": plan, "status": status, "email": email });
    let arr = |k: &str| ent.get(k).filter(|v| v.is_array()).cloned().unwrap_or(json!([]));
    json!({
        "success": true, "approved": approved, "plan": plan, "status": status, "periodEnd": period_end, "email": email,
        "license": {
            "plan": plan, "status": status, "periodEnd": period_end,
            "includedWithLifetime": plan.as_deref() == Some("lifetime"),
            "byok": ent.get("byok").and_then(|b| b.as_bool()).unwrap_or(true),
        },
        "cloud": ent.get("cloud").filter(|v| v.is_object()).cloned().unwrap_or(json!({ "active": false, "includedWithLifetime": false, "lastPlan": null })),
        "limits": ent.get("limits").cloned().unwrap_or(Value::Null),
        "models": arr("models"), "plans": arr("plans"),
        "device": ent.get("device").filter(|v| v.is_object()).cloned().unwrap_or(json!({ "current": true })),
    })
}

fn urlenc(v: &str) -> String { percent_encoding::utf8_percent_encode(v, percent_encoding::NON_ALPHANUMERIC).to_string() }

// ── profile ──────────────────────────────────────────────────────────────────

const SUPABASE_URL: &str = crate::ipc::SUPABASE_URL;
const SUPABASE_KEY: &str = crate::ipc::SUPABASE_ANON_KEY;

async fn supabase_get(path: &str, token: &str) -> Option<Value> {
    let r = client().get(format!("{SUPABASE_URL}{path}")).header("apikey", SUPABASE_KEY).bearer_auth(token).send().await.ok()?;
    if !r.status().is_success() { return None; }
    r.json::<Value>().await.ok()
}

async fn fetch_profile_row() -> Option<Value> {
    let cur = ensure_fresh_session().await?;
    let id = cur.get("user")?.get("id")?.as_str()?.to_string();
    let rows = supabase_get(&format!("/rest/v1/profiles?id=eq.{}&select=*", urlenc(&id)), s(&cur, "access_token")).await?;
    match rows { Value::Array(a) => a.into_iter().next(), v @ Value::Object(_) => Some(v), _ => None }
}

async fn update_profile_row(patch: Value) {
    let Some(cur) = ensure_fresh_session().await else { return };
    let Some(id) = cur.get("user").and_then(|u| u.get("id")).and_then(|i| i.as_str()) else { return };
    let _ = client().patch(format!("{SUPABASE_URL}/rest/v1/profiles?id=eq.{}", urlenc(id)))
        .header("apikey", SUPABASE_KEY).header("Prefer", "return=minimal").bearer_auth(s(&cur, "access_token")).json(&patch).send().await;
}

fn jwt_claims(jwt: &str) -> Option<Value> {
    let payload = jwt.split('.').nth(1)?;
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?).ok()
}

fn https_url(v: Option<&str>) -> Option<String> {
    v.filter(|u| u.len() <= 2048 && u.starts_with("https://")).map(String::from)
}

fn clean_name(v: Option<&str>) -> Option<String> {
    let n = v?.split_whitespace().collect::<Vec<_>>().join(" ");
    let n: String = n.chars().take(80).collect();
    if n.is_empty() { None } else { Some(n) }
}

fn friendly_error(raw: &str) -> String {
    let l = raw.to_lowercase();
    if l.contains("fetch failed") || l.contains("network") || l.contains("enotfound") { "Could not reach the Fonix server. Check your internet connection.".into() } else { raw.to_string() }
}

// ── Google sign-in (deep link) ───────────────────────────────────────────────

struct PendingLogin { verifier: String, state: String, expires: u128 }
fn pending() -> &'static Mutex<Option<PendingLogin>> {
    static P: OnceLock<Mutex<Option<PendingLogin>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(None))
}

fn rand_b64(n: usize) -> String {
    let mut buf = vec![0u8; n];
    let _ = getrandom::fill(&mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

fn start_google_login() -> Value {
    let verifier = rand_b64(48);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = rand_b64(24);
    let login_url = format!("{}/api/auth/app/start?challenge={}&state={}", api_base(), challenge, state);
    if std::env::var("FONIX_IPC_TRACE").map(|v| v == "1").unwrap_or(false) {
        eprintln!("[Auth] login URL: {login_url}");
    }
    *pending().lock().unwrap() = Some(PendingLogin { verifier, state, expires: now_ms() + LOGIN_TTL_MS });
    json!({ "success": true, "loginUrl": login_url, "port": 0 })
}

/// Called for every fonix:// URL. Returns true when a sign-in finished and the window should come forward.
pub async fn handle_auth_deep_link(app: &AppHandle, raw: &str) -> bool {
    let Some(rest) = raw.strip_prefix("fonix://").or_else(|| raw.strip_prefix("FONIX://")) else { return false };
    let (host, query) = rest.split_once('?').unwrap_or((rest, ""));
    if host.trim_end_matches('/') != "auth" { return false; }
    let param = |k: &str| query.split('&').filter_map(|p| p.split_once('=')).find(|(n, _)| *n == k)
        .map(|(_, v)| percent_encoding::percent_decode_str(v).decode_utf8_lossy().to_string()).unwrap_or_default();
    let (ticket, state) = (param("ticket"), param("state"));
    // One shot: whatever happens next, this login attempt is used up.
    let p = pending().lock().unwrap().take();
    let Some(p) = p.filter(|p| p.expires >= now_ms() && !state.is_empty() && state == p.state && !ticket.is_empty()) else {
        eprintln!("[Auth] Ignoring fonix:// sign-in link (no matching login in progress).");
        return false;
    };
    let r = worker_request("/api/auth/app/exchange", "POST", Some(json!({ "ticket": ticket, "verifier": p.verifier })), None, &[]).await;
    let Some(data) = r.data.as_ref().and_then(|d| d.get("session")).filter(|d| r.ok && d.get("access_token").is_some()) else {
        eprintln!("[Auth] Sign-in exchange failed: {}", r.status);
        return false;
    };
    let next = session_from_auth(data);
    persist_session(next.clone());
    let user = next.get("user").cloned().unwrap_or(Value::Null);
    let meta = user.get("user_metadata").cloned().unwrap_or(Value::Null);
    let email = user.get("email").and_then(|e| e.as_str()).unwrap_or("").to_string();
    let name = ["full_name", "name"].iter().find_map(|k| meta.get(*k).and_then(|v| v.as_str()).filter(|v| !v.is_empty()).map(String::from))
        .unwrap_or_else(|| email.split('@').next().unwrap_or("").to_string());
    tauri::async_runtime::spawn(update_profile_row(json!({ "email": email, "display_name": name })));
    let _ = app.emit("auth-callback-received", json!({ "email": email, "token": s(&next, "access_token"), "refreshToken": s(&next, "refresh_token") }));
    true
}

// ── IPC channels ─────────────────────────────────────────────────────────────

/// `Some(result)` if this module owns the channel.
pub async fn dispatch(channel: &str, args: &[Value]) -> Option<Result<Value, String>> {
    let v = match channel {
        "auth-get-stored" => match load_session().filter(|c| c.get("user").and_then(|u| u.get("email")).and_then(|e| e.as_str()).map(|e| !e.is_empty()).unwrap_or(false)) {
            None => Value::Null,
            Some(c) => {
                let approved = last_envelope().lock().unwrap().get("approved") == Some(&Value::Bool(true));
                json!({
                    "email": c["user"]["email"], "token": s(&c, "access_token"), "refreshToken": s(&c, "refresh_token"),
                    "hasRefreshToken": !s(&c, "refresh_token").is_empty(), "approved": approved,
                    "userId": c["user"].get("id").cloned().unwrap_or(Value::Null),
                })
            }
        },
        "auth-save" => {
            let mut next = load_session().and_then(|v| v.as_object().cloned()).unwrap_or_else(Map::new);
            if let Some(p) = args.first().and_then(|a| a.as_object()) {
                for (k, val) in p { next.insert(k.clone(), val.clone()); }
                if let Some(t) = p.get("token").and_then(|t| t.as_str()).filter(|t| !t.is_empty()) { next.insert("access_token".into(), json!(t)); }
                if let Some(t) = p.get("refreshToken").and_then(|t| t.as_str()).filter(|t| !t.is_empty()) { next.insert("refresh_token".into(), json!(t)); }
            }
            persist_session(Value::Object(next));
            json!({ "success": true })
        }
        "auth-get-profile" => {
            let Some(cur) = load_session().filter(|c| c.get("user").and_then(|u| u.get("email")).is_some()) else { return Some(Ok(Value::Null)) };
            let row = fetch_profile_row().await;
            let claims = jwt_claims(s(&cur, "access_token"));
            let cmeta = claims.as_ref().and_then(|c| c.get("user_metadata")).cloned().unwrap_or(Value::Null);
            let meta = cur["user"].get("user_metadata").cloned().unwrap_or(Value::Null);
            let pick = |v: &Value, ks: &[&str]| ks.iter().find_map(|k| v.get(*k).and_then(|x| x.as_str()).filter(|x| !x.is_empty()).map(String::from));
            let name = row.as_ref().and_then(|r| pick(r, &["display_name", "full_name"]))
                .or_else(|| pick(&meta, &["full_name", "name"])).or_else(|| clean_name(pick(&cmeta, &["full_name", "name"]).as_deref()));
            let avatar = row.as_ref().and_then(|r| r.get("avatar_url").and_then(|x| x.as_str()).filter(|x| !x.is_empty()).map(String::from))
                .or_else(|| https_url(pick(&cmeta, &["avatar_url", "picture"]).as_deref()));
            json!({ "email": cur["user"]["email"], "name": name, "avatarUrl": avatar })
        }
        "auth-delete" | "auth-logout-device" => { clear_session(); *pending().lock().unwrap() = None; json!({ "success": true }) }
        "auth-start-callback-server" => start_google_login(),
        "auth-stop-callback-server" => { *pending().lock().unwrap() = None; json!({ "success": true }) }
        "access-check" | "access-get-envelope" => access_envelope().await,
        "license-passed" => Value::Bool(access_envelope().await.get("approved") == Some(&Value::Bool(true))),
        "license-activate" => {
            let key = match args.first() {
                Some(Value::Object(o)) => o.get("key").and_then(|v| v.as_str()).unwrap_or("").trim().to_string(),
                Some(v) => v.as_str().unwrap_or("").trim().to_string(),
                None => String::new(),
            };
            let valid = (8..=64).contains(&key.len())
                && key.bytes().next().map(|b| b.is_ascii_alphanumeric()).unwrap_or(false)
                && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
            if !valid {
                json!({ "success": false, "ok": false, "code": "invalid_key", "message": "That license key is not valid. Check it and try again." })
            } else {
                match ensure_fresh_session().await {
                    None => json!({ "success": false, "ok": false, "code": "not_signed_in", "message": "Please sign in again." }),
                    Some(cur) => {
                        let device_id = safe_device_id(&machine_id());
                        let device_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "This PC".into());
                        let r = worker_request("/api/license/activate", "POST", Some(json!({ "key": key, "deviceId": device_id, "deviceName": device_name })), Some(s(&cur, "access_token")), &[]).await;
                        match r.data.as_ref().and_then(|d| d.get("code")).and_then(|c| c.as_str()) {
                            Some(code) => {
                                let ok = r.data.as_ref().and_then(|d| d.get("ok")).and_then(|v| v.as_bool()).unwrap_or(false);
                                json!({ "success": ok, "ok": ok, "code": code, "plan": r.data.as_ref().and_then(|d| d.get("plan")).cloned().unwrap_or(Value::Null), "message": r.data.as_ref().and_then(|d| d.get("message")).and_then(|m| m.as_str()).unwrap_or("") })
                            }
                            None if r.status == 0 => json!({ "success": false, "ok": false, "code": "network", "message": "Could not reach the Fonix server." }),
                            None => json!({ "success": false, "ok": false, "code": "unavailable", "message": "Activation is not available right now. Please try again later." }),
                        }
                    }
                }
            }
        }
        "license-status" => {
            let device_id = safe_device_id(&machine_id());
            let device_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "This PC".into());
            let base = json!({ "success": false, "active": false, "deviceMatch": false, "deviceId": device_id, "deviceName": device_name, "device": { "id": device_id, "name": device_name } });
            match ensure_fresh_session().await {
                None => base,
                Some(cur) => {
                    let path = format!("/api/license/status?deviceId={}", urlenc(&device_id));
                    let r = worker_request(&path, "GET", None, Some(s(&cur, "access_token")), &[]).await;
                    match (&r.data, r.ok) {
                        (Some(d), true) => json!({
                            "success": true, "active": d.get("active").and_then(|v| v.as_bool()).unwrap_or(false),
                            "deviceMatch": d.get("deviceMatch").and_then(|v| v.as_bool()).unwrap_or(false),
                            "plan": d.get("plan").cloned().unwrap_or(Value::Null),
                            "keyHint": d.get("keyHint").cloned().unwrap_or(Value::Null),
                            "licenseKey": d.get("licenseKey").cloned().unwrap_or(Value::Null),
                            "deviceId": device_id, "deviceName": d.get("deviceName").and_then(|v| v.as_str()).unwrap_or(&device_name),
                            "device": { "id": device_id, "name": d.get("deviceName").and_then(|v| v.as_str()).unwrap_or(&device_name) },
                        }),
                        _ => base,
                    }
                }
            }
        }
        "stonic-cloud-token" => match ensure_fresh_session().await {
            None => json!({ "success": false, "error": "Not signed in." }),
            Some(cur) => json!({
                "success": true, "token": s(&cur, "access_token"), "refreshToken": s(&cur, "refresh_token"),
                "baseUrl": SUPABASE_URL, "email": cur.get("user").and_then(|u| u.get("email")).and_then(|e| e.as_str()).unwrap_or(""),
            }),
        },
        _ => return None,
    };
    let _ = friendly_error; // used by the email-login path once it is ported
    Some(Ok(v))
}
