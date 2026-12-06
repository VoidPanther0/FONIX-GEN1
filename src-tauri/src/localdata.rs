//! Local-data IPC (port of the offline-first parts of
//! Stonic/main/ipc/app-handlers.js): JSON stores under the same userData dir
//! Electron used (%APPDATA%\Fonix_Gen1), provider keys (DPAPI via PowerShell,
//! same `stonic-dpapi-v1` file format as Electron safeStorage), settings,
//! MCP registry, vault and bootstrap files. Supabase mirroring is skipped in
//! Tauri (best-effort there too); local files are the source of truth.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::{json, Map, Value};

use crate::account;

pub const ENC_MARK: &str = "stonic-dpapi-v1";

// ── paths ────────────────────────────────────────────────────────────────────

pub fn ud() -> PathBuf { account::user_data_dir() }

pub fn documents_dir() -> PathBuf {
    if let Some(up) = std::env::var_os("USERPROFILE") {
        let d = PathBuf::from(up).join("Documents");
        if d.exists() { return d; }
    }
    if let Some(h) = std::env::var_os("HOME") { return PathBuf::from(h).join("Documents"); }
    ud().join("..").join("Documents")
}

fn downloads_dir() -> PathBuf {
    if let Some(up) = std::env::var_os("USERPROFILE") { return PathBuf::from(up).join("Downloads"); }
    documents_dir()
}

pub fn now_ms() -> u128 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0) }

pub fn now_iso() -> String {
    let secs = (now_ms() / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (mut y, m, d) = civil_from_days(days);
    if m <= 2 { y += 1; }
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.000Z", y, m, d, rem / 3600, (rem % 3600) / 60, rem % 60)
}

/// Howard Hinnant's civil_from_days (days since 1970-01-01).
fn civil_from_days(z0: i64) -> (i64, u32, u32) {
    let z = z0 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (y, m, d)
}

// ── JSON helpers (same coercions as app-handlers.js) ─────────────────────────

pub fn json_read(path: &Path, default: Value) -> Value {
    match std::fs::read_to_string(path) {
        Ok(t) => serde_json::from_str(&t).unwrap_or(default),
        Err(_) => default,
    }
}

pub fn json_write(path: &Path, value: &Value) -> bool {
    if let Some(parent) = path.parent() { let _ = std::fs::create_dir_all(parent); }
    let Ok(text) = serde_json::to_string_pretty(value) else { return false };
    static CTR: AtomicU64 = AtomicU64::new(0);
    let tmp = path.with_file_name(format!(".tmp-{}-{}.json", std::process::id(), CTR.fetch_add(1, Ordering::Relaxed)));
    if std::fs::write(&tmp, text).is_err() { return false; }
    match std::fs::rename(&tmp, path) {
        Ok(()) => true,
        Err(_) => { let _ = std::fs::remove_file(path); match std::fs::rename(&tmp, path) { Ok(()) => true, Err(_) => { let _ = std::fs::remove_file(&tmp); false } } }
    }
}

pub fn as_array(v: Option<&Value>) -> Value {
    match v { Some(Value::Array(_)) => v.unwrap().clone(), _ => json!([]) }
}
pub fn as_object(v: Option<&Value>) -> Value {
    match v { Some(Value::Object(_)) => v.unwrap().clone(), _ => json!({}) }
}
pub fn as_string(v: Option<&Value>) -> String { v.and_then(|x| x.as_str()).unwrap_or("").to_string() }
pub fn as_bool(v: Option<&Value>, dflt: bool) -> bool { v.and_then(|x| x.as_bool()).unwrap_or(dflt) }

/// Mirror of pickString(): string arg, or first string field among keys.
pub fn pick_string(v: Option<&Value>, keys: &[&str]) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Object(o)) => keys.iter().find_map(|k| o.get(*k).and_then(|x| x.as_str())).unwrap_or("").to_string(),
        _ => String::new(),
    }
}

// ── DPAPI keys (Electron safeStorage-compatible file format) ─────────────────

fn dpapi_run(script: &str, file: &Path) -> Option<String> {
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("FONIX_DPAPI_FILE", file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() { return None; }
    let s = String::from_utf8(out.stdout).ok()?;
    let t = s.trim();
    if t.is_empty() { None } else { Some(t.to_string()) }
}

fn dpapi_tmp(bytes: &[u8]) -> Option<PathBuf> {
    let _ = std::fs::create_dir_all(ud());
    static CTR: AtomicU64 = AtomicU64::new(0);
    let p = ud().join(format!(".dpapi-{}-{}.tmp", std::process::id(), CTR.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(&p, bytes).ok()?;
    Some(p)
}

/// Byte-compatible with CryptProtectData (no optional entropy) via .NET
/// ProtectedData in Windows PowerShell 5.1. None when PowerShell is missing.
pub fn dpapi_encrypt(plain: &[u8]) -> Option<String> {
    let f = dpapi_tmp(plain)?;
    let script = "Add-Type -AssemblyName System.Security; $d=[IO.File]::ReadAllBytes($env:FONIX_DPAPI_FILE); $e=[System.Security.Cryptography.ProtectedData]::Protect($d,$null,[System.Security.Cryptography.DataProtectionScope]::CurrentUser); [Console]::Out.Write([Convert]::ToBase64String($e))";
    let r = dpapi_run(script, &f);
    let _ = std::fs::remove_file(&f);
    r
}

pub fn dpapi_decrypt(b64: &str) -> Option<Vec<u8>> {
    let f = dpapi_tmp(b64.as_bytes())?;
    let script = "Add-Type -AssemblyName System.Security; $b=[Convert]::FromBase64String([IO.File]::ReadAllText($env:FONIX_DPAPI_FILE).Trim()); $d=[System.Security.Cryptography.ProtectedData]::Unprotect($b,$null,[System.Security.Cryptography.DataProtectionScope]::CurrentUser); [Console]::Out.Write([Convert]::ToBase64String($d))";
    let r = dpapi_run(script, &f).and_then(|s| STANDARD.decode(s.trim()).ok());
    let _ = std::fs::remove_file(&f);
    r
}

/// Whole DPAPI-protected object (used by face lock, which stores arrays too).
pub fn read_key_object(file: &Path) -> Option<Map<String, Value>> {
    let text = std::fs::read_to_string(file).ok()?;
    let parsed: Value = serde_json::from_str(&text).ok()?;
    let obj = parsed.as_object()?;
    if obj.get("enc").and_then(|v| v.as_str()) == Some(ENC_MARK) {
        let data = obj.get("data").and_then(|v| v.as_str())?;
        let plain = dpapi_decrypt(data)?;
        let decrypted: Value = serde_json::from_slice(&plain).ok()?;
        return decrypted.as_object().cloned();
    }
    Some(obj.clone())
}

/// `{ saved, value }` → the plain value string ('' when never saved).
pub fn read_key_value(file: &Path, fields: &[&str]) -> String {
    let Some(data) = read_key_object(file) else { return String::new() };
    for f in fields {
        if let Some(v) = data.get(*f) {
            let s = v.as_str().unwrap_or("");
            return if s.trim().is_empty() { String::new() } else { s.trim().to_string() };
        }
    }
    String::new()
}

pub fn write_keys(file: &Path, fields: &Map<String, Value>) -> bool {
    let mut next = read_key_object(file).unwrap_or_default();
    for (k, v) in fields { next.insert(k.clone(), json!(v.as_str().unwrap_or("").trim())); }
    next.insert("updatedAt".into(), json!(now_ms()));
    let value = Value::Object(next);
    let Ok(text) = serde_json::to_string_pretty(&value) else { return false };
    // Prefer DPAPI (same as Electron); plain JSON only if PowerShell/DPAPI is unavailable.
    let stored = match dpapi_encrypt(text.as_bytes()) {
        Some(blob) => serde_json::to_string(&json!({ "enc": ENC_MARK, "data": blob })).unwrap_or(text.clone()),
        None => text,
    };
    if let Some(parent) = file.parent() { let _ = std::fs::create_dir_all(parent); }
    std::fs::write(file, stored).is_ok()
}

/// Writes a whole object with the same DPAPI envelope `write_keys` uses.
pub fn write_key_object(file: &Path, value: &Value) -> bool {
    let Ok(text) = serde_json::to_string_pretty(value) else { return false };
    let stored = match dpapi_encrypt(text.as_bytes()) {
        Some(blob) => serde_json::to_string(&json!({ "enc": ENC_MARK, "data": blob })).unwrap_or(text.clone()),
        None => text,
    };
    if let Some(parent) = file.parent() { let _ = std::fs::create_dir_all(parent); }
    std::fs::write(file, stored).is_ok()
}

fn key_write(file: &Path, arg: Option<&Value>, field: &str) -> bool {
    let mut m = Map::new();
    m.insert(field.to_string(), json!(pick_string(arg, &[field, "token", "value", "apiKey", "key"])));
    write_keys(file, &m)
}

// ── external open ────────────────────────────────────────────────────────────

/// `ShellExecuteW` = what Electron's `shell.openExternal` used. Going through
/// `cmd /C start` used to cut URLs at `&` (the login URL is `?challenge=..&state=..`),
/// so the browser only got half of it.
#[cfg(windows)]
fn shell_execute(target: &str) -> bool {
    use std::ffi::c_void;
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(hwnd: *mut c_void, op: *const u16, file: *const u16, params: *const u16, dir: *const u16, show: i32) -> isize;
    }
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let op = wide("open");
    let file = wide(target);
    // > 32 means success (0..=32 are error codes).
    unsafe { ShellExecuteW(std::ptr::null_mut(), op.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), 1) > 32 }
}

pub fn open_url(url: &str) -> bool {
    let u = url.trim();
    let ok_scheme = ["http://", "https://", "mailto:"].iter().any(|p| u.to_ascii_lowercase().starts_with(p));
    if !ok_scheme || u.len() > 4096 || u.chars().any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`') || c.is_control()) {
        return false;
    }
    #[cfg(windows)]
    {
        return shell_execute(u);
    }
    #[cfg(not(windows))]
    {
        return Command::new("xdg-open").arg(u).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().is_ok();
    }
}

pub fn open_path(path: &Path) -> bool {
    #[cfg(windows)]
    {
        return shell_execute(&path.to_string_lossy());
    }
    #[cfg(not(windows))]
    {
        return Command::new("xdg-open").arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().is_ok();
    }
}

pub(crate) fn downloads() -> PathBuf { downloads_dir() }

// ── dispatch ─────────────────────────────────────────────────────────────────

async fn plan_menu() -> Value {
    let env = account::access_envelope().await;
    if env.get("success").and_then(|v| v.as_bool()) != Some(true) {
        return json!({ "success": false, "error": env.get("error").and_then(|v| v.as_str()).unwrap_or("Could not check your plan.") });
    }
    let approved = env.get("approved").and_then(|v| v.as_bool()).unwrap_or(false);
    let plan = if approved { env.get("plan").cloned().unwrap_or(Value::Null) } else { Value::Null };
    json!({ "success": true, "menu": { "plan": plan.clone(), "code": plan, "defaultLane": "standard", "approved": approved } })
}

async fn mcp_test(arg: Option<&Value>) -> Value {
    let mcp_file = ud().join("mcp_servers.json");
    let servers = as_array(Some(&json_read(&mcp_file, json!([]))));
    let name = pick_string(arg, &["name", "id", "value"]);
    let stored = servers.as_array().and_then(|a| a.iter().find(|it| {
        let n = it.get("name").or_else(|| it.get("id")).and_then(|v| v.as_str()).unwrap_or("");
        n == name
    })).cloned();
    let entry = stored.or_else(|| arg.filter(|v| v.is_object()).cloned());
    let Some(entry) = entry else { return json!({ "success": false, "error": "MCP server not found." }); };
    let url = as_string(entry.get("url"));
    if !url.is_empty() {
        let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(5)).build();
        return match client {
            Ok(c) => match c.get(&url).send().await {
                Ok(r) => json!({ "success": true, "message": format!("Reachable (HTTP {}).", r.status().as_u16()) }),
                Err(e) => json!({ "success": false, "error": format!("Cannot reach {url}: {e}") }),
            },
            Err(e) => json!({ "success": false, "error": format!("Cannot reach {url}: {e}") }),
        };
    }
    let command = as_string(entry.get("command"));
    if command.is_empty() { return json!({ "success": false, "error": "No command or url configured." }); }
    let mut found = Path::new(&command).exists();
    if !found {
        let exts: Vec<String> = if cfg!(windows) {
            let mut v = vec![String::new()];
            v.extend(std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT".into()).split(';').map(|s| s.to_ascii_lowercase()));
            v
        } else { vec![String::new()] };
        if let Ok(path_var) = std::env::var("PATH") {
            found = std::env::split_paths(&path_var).any(|d| exts.iter().any(|x| d.join(format!("{command}{x}")).exists()));
        }
    }
    if found { json!({ "success": true, "message": "Command found (server was not launched)." }) }
    else { json!({ "success": false, "error": format!("Command not found: {command}") }) }
}

fn append_lead(row: Value) {
    let file = ud().join("leads.json");
    let mut arr = as_array(Some(&json_read(&file, json!([]))));
    if let Some(a) = arr.as_array_mut() { a.push(row); json_write(&file, &Value::Array(a.clone())); }
}

/// `Some(result)` if this module owns the channel.
pub async fn dispatch(channel: &str, args: &[Value]) -> Option<Result<Value, String>> {
    let a0 = args.first();
    let v: Value = match channel {
        // ── local JSON stores (Electron file names, same userData dir) ──
        "load-user-profile" => as_object(Some(&json_read(&ud().join("user_profile.json"), json!({})))),
        "save-user-profile" => { json_write(&ud().join("user_profile.json"), &as_object(a0)); json!(true) }
        "load-notes" => as_array(Some(&json_read(&ud().join("notes.json"), json!([])))),
        "save-notes" => { json_write(&ud().join("notes.json"), &as_array(a0)); json!(true) }
        "load-tasks" => as_array(Some(&json_read(&ud().join("tasks.json"), json!([])))),
        "save-tasks" => { json_write(&ud().join("tasks.json"), &as_array(a0)); json!(true) }
        "load-memories" => as_array(Some(&json_read(&ud().join("memories.json"), json!([])))),
        "save-memories" => { json_write(&ud().join("memories.json"), &as_array(a0)); json!(true) }
        "load-dashboard-settings" => as_object(Some(&json_read(&ud().join("dashboard_settings.json"), json!({})))),
        "save-dashboard-settings" => { json_write(&ud().join("dashboard_settings.json"), &as_object(a0)); json!(true) }
        "load-imported-folders" => as_array(Some(&json_read(&ud().join("imported_folders.json"), json!([])))),
        "save-imported-folders" => { json_write(&ud().join("imported_folders.json"), &as_array(a0)); json!(true) }
        "load-contacts" => as_array(Some(&json_read(&ud().join("contacts.json"), json!([])))),
        "save-contacts" => { json_write(&ud().join("contacts.json"), &as_array(a0)); json!(true) }
        "load-history" => as_array(Some(&json_read(&ud().join("history.json"), json!([])))),
        "save-history" => { json_write(&ud().join("history.json"), &as_array(a0)); json!(true) }
        "clear-history" => { json_write(&ud().join("history.json"), &json!([])); json!(true) }
        "load-history-settings" => as_object(Some(&json_read(&ud().join("history_settings.json"), json!({})))),
        "save-history-settings" => { json_write(&ud().join("history_settings.json"), &as_object(a0)); json!(true) }
        "load-chats" => {
            let raw = json_read(&ud().join("chats.json"), json!([]));
            match &raw {
                Value::String(s) => match serde_json::from_str::<Value>(s) { Ok(v) if v.is_array() => v, _ => json!([]) },
                Value::Array(_) => raw.clone(),
                _ => json!([]),
            }
        }
        "save-chats" => { let ok = json_write(&ud().join("chats.json"), &a0.cloned().unwrap_or(json!([]))); json!(ok) }
        "get-notes-path" => json!(ud().join("notes.json").to_string_lossy()),
        "get-stonic-data-path" => json!(documents_dir().join("Fonix Data").to_string_lossy()),
        "get-documents-path" => json!(documents_dir().to_string_lossy()),
        "get-stored-user" => {
            let profile = as_object(Some(&json_read(&ud().join("user_profile.json"), json!({}))));
            match account::load_session() {
                Some(cur) if cur.get("user").map(|u| !u.is_null()).unwrap_or(false) => {
                    let mut p = profile.as_object().cloned().unwrap_or_default();
                    p.insert("email".into(), cur["user"].get("email").cloned().unwrap_or(json!("")));
                    let name = p.get("name").and_then(|n| n.as_str()).filter(|s| !s.is_empty()).map(String::from)
                        .unwrap_or_else(|| cur["user"].get("user_metadata").and_then(|m| m.get("full_name")).and_then(|n| n.as_str()).unwrap_or("").to_string());
                    p.insert("name".into(), json!(name));
                    Value::Object(p)
                }
                _ => if profile.as_object().map(|o| !o.is_empty()).unwrap_or(false) { profile } else { Value::Null },
            }
        }
        "fetch-dashboard-data" => json!({ "success": true, "data": {} }),
        "found-us:config" => Value::Null, // null → UI uses its built-in options
        "found-us:save" => {
            let data = as_object(a0);
            let cur = account::load_session();
            append_lead(json!({
                "user_id": cur.as_ref().and_then(|c| c.get("user")).and_then(|u| u.get("id")).cloned().unwrap_or(Value::Null),
                "email": cur.as_ref().and_then(|c| c.get("user")).and_then(|u| u.get("email")).cloned().unwrap_or(data.get("email").cloned().unwrap_or(Value::Null)),
                "source": data.get("source").cloned().unwrap_or(Value::Null),
                "payload": data,
            }));
            json!({ "success": true })
        }
        "save-lead" => {
            let data = as_object(a0);
            let cur = account::load_session();
            append_lead(json!({
                "user_id": cur.as_ref().and_then(|c| c.get("user")).and_then(|u| u.get("id")).cloned().unwrap_or(Value::Null),
                "email": data.get("email").cloned().unwrap_or(cur.as_ref().and_then(|c| c.get("user")).and_then(|u| u.get("email")).cloned().unwrap_or(Value::Null)),
                "source": data.get("source").cloned().unwrap_or(Value::Null),
                "payload": data,
            }));
            json!({ "success": true })
        }
        "onboarding:step" => {
            let data = as_object(a0);
            json_write(&ud().join("onboarding_step.json"), &json!({ "step": data.get("step").cloned().unwrap_or(Value::Null), "payload": data, "updatedAt": now_iso() }));
            json!({ "success": true })
        }
        // ── provider keys / settings ──
        "get-gemini-token" => json!(read_key_value(&ud().join("secret_key.json"), &["apiKey", "geminiApiKey", "key"])),
        "save-gemini-token" => json!(key_write(&ud().join("secret_key.json"), a0, "apiKey")),
        "get-gemini-token-backup" => json!(read_key_value(&ud().join("secret_key.json"), &["backupApiKey"])),
        "save-gemini-token-backup" => json!(key_write(&ud().join("secret_key.json"), a0, "backupApiKey")),
        "get-groq-token" => json!(read_key_value(&ud().join("groq_key.json"), &["apiKey"])),
        "save-groq-token" => json!(key_write(&ud().join("groq_key.json"), a0, "apiKey")),
        "get-grok-token" => json!(read_key_value(&ud().join("grok_key.json"), &["apiKey"])),
        "save-grok-token" => json!(key_write(&ud().join("grok_key.json"), a0, "apiKey")),
        "get-openai-token" => json!(read_key_value(&ud().join("openai_key.json"), &["apiKey"])),
        "save-openai-token" => json!(key_write(&ud().join("openai_key.json"), a0, "apiKey")),
        "get-openrouter-token" => json!(read_key_value(&ud().join("openrouter_key.json"), &["apiKey"])),
        "save-openrouter-token" => json!(key_write(&ud().join("openrouter_key.json"), a0, "apiKey")),
        "get-prefer-direct-gemini" => json!(as_bool(json_read(&ud().join("gemini_preference.json"), json!({})).get("preferDirect"), false)),
        "save-prefer-direct-gemini" => { json_write(&ud().join("gemini_preference.json"), &json!({ "preferDirect": a0.and_then(|v| v.as_bool()).unwrap_or(false), "updatedAt": now_iso() })); json!(true) }
        "get-voice-assistant-mode" => {
            let d = json_read(&ud().join("voice_assistant_mode.json"), json!({}));
            let m = as_string(d.get("mode"));
            json!(if m.is_empty() { "unified".to_string() } else { m })
        }
        "save-voice-assistant-mode" => { let m = pick_string(a0, &["mode", "value"]); json_write(&ud().join("voice_assistant_mode.json"), &json!({ "mode": if m.is_empty() { "unified" } else { &m }, "updatedAt": now_iso() })); json!(true) }
        "get-voice-provider" => {
            let d = json_read(&ud().join("voice_provider_preference.json"), json!({}));
            let m = as_string(d.get("provider"));
            json!(if m.is_empty() { "gemini".to_string() } else { m })
        }
        "save-voice-provider" => { let m = pick_string(a0, &["provider", "value"]); json_write(&ud().join("voice_provider_preference.json"), &json!({ "provider": if m.is_empty() { "gemini" } else { &m }, "updatedAt": now_iso() })); json!(true) }
        "get-custom-models" => as_array(Some(&json_read(&ud().join("custom_models.json"), json!([])))),
        "save-custom-models" => { json_write(&ud().join("custom_models.json"), &as_array(a0)); json!(true) }
        "get-sub-agent-config" => as_object(Some(&json_read(&ud().join("sub_agent_config.json"), json!({})))),
        "save-sub-agent-config" => { json_write(&ud().join("sub_agent_config.json"), &as_object(a0)); json!(true) }
        "get-auto-update-enabled" => json!(as_bool(json_read(&ud().join("auto_update.json"), json!({})).get("enabled"), true)),
        "save-auto-update-enabled" => { json_write(&ud().join("auto_update.json"), &json!({ "enabled": a0.and_then(|v| v.as_bool()).unwrap_or(false), "updatedAt": now_iso() })); json!(true) }
        "register-vertex-token" => { json_write(&ud().join("vertex_token.json"), &json!({ "token": pick_string(a0, &["token", "value", "apiKey", "key"]), "updatedAt": now_iso() })); json!({ "success": true }) }
        "get-app-version" => json!(env!("CARGO_PKG_VERSION")),
        // ── window / shell misc ──
        "open-external-link" => {
            let url = as_string(a0).trim().to_string();
            if url.is_empty() { json!({ "success": false, "error": "Empty link." }) }
            else if open_url(&url) { json!({ "success": true }) }
            else { json!({ "success": false, "error": "Blocked link." }) }
        }
        "open-neural-browser" => {
            let url = as_string(a0);
            if url.to_ascii_lowercase().starts_with("http") && open_url(url.trim()) { json!({ "success": true }) }
            else { json!({ "success": false, "error": "No URL." }) }
        }
        "play-youtube-video" => {
            let raw = as_string(a0);
            let target = if raw.to_ascii_lowercase().starts_with("http") { raw.clone() } else {
                let q: String = raw.chars().map(|c| match c { ' ' => "%20".to_string(), c => c.to_string() }).collect();
                format!("https://www.youtube.com/results?search_query={}", if q.is_empty() { "Fonix".into() } else { q })
            };
            if open_url(&target) { json!({ "success": true }) } else { json!({ "success": false, "error": "Could not open the link." }) }
        }
        // No native folder dialog in the Tauri shell yet — null = user cancelled (Electron contract).
        "pick-folder" => Value::Null,
        "initialize-vault" => {
            let vault = documents_dir().join("Fonix_Vault");
            let _ = std::fs::create_dir_all(&vault);
            json!(vault.to_string_lossy())
        }
        "open-vault-folder" => {
            let vault = documents_dir().join("Fonix_Vault");
            let _ = std::fs::create_dir_all(&vault);
            if open_path(&vault) { json!({ "success": true, "path": vault.to_string_lossy() }) } else { json!({ "success": false, "error": "Could not open the vault folder." }) }
        }
        "open-info-panel" | "close-info-panel" | "support-contact" => json!({ "success": true }),
        "get-info-panel-data" => json!({ "success": true, "data": null }),
        "download-update" => {
            let url = format!("{}/download", account::api_base());
            if open_url(&url) { json!({ "success": true, "url": url }) } else { json!({ "success": false, "error": "Could not open the download page." }) }
        }
        "plan-menu" => plan_menu().await,
        "polar-checkout" => open_website("/checkout"),
        "subscription-portal" => open_website("/account"),
        "payment-claim-status" | "payment-claim-submit" => {
            // Fail closed, same as Electron when the Worker route is unavailable.
            if account::load_session().is_none() { json!({ "success": false, "error": "Not signed in." }) }
            else { json!({ "success": false, "error": "payment_claim_unavailable" }) }
        }
        "report-character" => json!({ "success": true }),
        "read-bootstrap-files" => {
            let dir = documents_dir().join("Fonix Data");
            let mut files = Map::new();
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.flatten() {
                    let p = e.path();
                    let name = e.file_name().to_string_lossy().to_string();
                    let lower = name.to_ascii_lowercase();
                    if !(lower.ends_with(".md") || lower.ends_with(".txt") || lower.ends_with(".json")) { continue; }
                    if let Ok(m) = e.metadata() { if !m.is_file() || m.len() > 512 * 1024 { continue; } }
                    if let Ok(t) = std::fs::read_to_string(&p) { files.insert(name, json!(t)); }
                }
            }
            json!({ "success": true, "files": files })
        }
        "write-bootstrap-file" => {
            let data = as_object(a0);
            let raw = pick_string(a0, &["name", "file"]);
            let name = Path::new(if raw.is_empty() { "MEMORY.md" } else { &raw })
                .file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "MEMORY.md".into());
            let name = if name.is_empty() { "MEMORY.md".to_string() } else { name };
            let dir = documents_dir().join("Fonix Data");
            let path = dir.join(&name);
            let content = as_string(data.get("content"));
            match std::fs::create_dir_all(&dir).and_then(|_| {
                let mut f = std::fs::File::create(&path)?;
                f.write_all(content.as_bytes())
            }) {
                Ok(()) => json!({ "success": true, "path": path.to_string_lossy() }),
                Err(e) => json!({ "success": false, "error": e.to_string() }),
            }
        }
        // ── device key (Fonix Remote pairing) ──
        "stonic-cloud-device-key-get" => {
            let d = json_read(&ud().join("device_key.json"), json!({}));
            json!({ "success": true, "key": as_string(d.get("key")), "deviceId": as_string(d.get("deviceId")) })
        }
        "stonic-cloud-device-key-save" => {
            let data = as_object(a0);
            let key = pick_string(a0, &["key", "deviceKey"]);
            let _ = data;
            json_write(&ud().join("device_key.json"), &json!({ "key": key, "deviceId": as_string(as_object(a0).get("deviceId")), "updatedAt": now_iso() }));
            json!({ "success": true })
        }
        "stonic-cloud-device-key-clear" => { let _ = std::fs::remove_file(ud().join("device_key.json")); json!({ "success": true }) }
        // ── MCP registry ──
        "mcp-list" => as_array(Some(&json_read(&ud().join("mcp_servers.json"), json!([])))),
        "mcp-add" => {
            let file = ud().join("mcp_servers.json");
            let mut servers = as_array(Some(&json_read(&file, json!([]))));
            let entry = as_object(a0);
            let name = pick_string(Some(&entry), &["name", "id"]);
            if name.is_empty() { json!({ "success": false, "error": "A server name is required." }) }
            else {
                if let Some(arr) = servers.as_array_mut() {
                    arr.retain(|it| pick_string(Some(it), &["name", "id"]) != name);
                    arr.push(entry);
                }
                json_write(&file, &servers);
                json!({ "success": true, "servers": servers })
            }
        }
        "mcp-remove" => {
            let file = ud().join("mcp_servers.json");
            let name = pick_string(a0, &["name", "id", "value"]);
            let mut servers = as_array(Some(&json_read(&file, json!([]))));
            if let Some(arr) = servers.as_array_mut() { arr.retain(|it| pick_string(Some(it), &["name", "id"]) != name); }
            json_write(&file, &servers);
            json!({ "success": true, "servers": servers })
        }
        "mcp-test" => mcp_test(a0).await,
        _ => return None,
    };
    Some(Ok(v))
}

fn open_website(pathname: &str) -> Value {
    let sess = account::load_session();
    let email = sess.as_ref()
        .and_then(|c| c.get("user")).and_then(|u| u.get("email")).and_then(|e| e.as_str()).unwrap_or("")
        .to_string();
    let url = format!("{}{}?from=app{}", account::api_base(), pathname, if email.is_empty() { String::new() } else { format!("&email={}", percent_encoding::utf8_percent_encode(&email, percent_encoding::NON_ALPHANUMERIC)) });
    if open_url(&url) { json!({ "success": true, "url": url }) } else { json!({ "success": false, "error": "Could not open the page." }) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression: URLs were opened through `cmd /C start`, which cuts them at
    /// `&` - the login URL is `?challenge=..&state=..`, so the app-signin page saw
    /// no state and answered "This link is not valid". Opens a browser tab.
    #[test]
    #[ignore = "opens a browser tab"]
    fn open_url_keeps_the_whole_query() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            for _ in 0..4 {
                let Ok((mut stream, _)) = listener.accept() else { break };
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(3)));
                let mut buf = [0u8; 2048];
                let n = std::io::Read::read(&mut stream, &mut buf).unwrap_or(0);
                let text = String::from_utf8_lossy(&buf[..n]).to_string();
                let _ = std::io::Write::write_all(&mut stream, b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
                if text.contains("/probe") { return text; }
            }
            String::new()
        });
        assert!(open_url(&format!("http://127.0.0.1:{port}/probe?a=1&b=2")));
        let request = handle.join().unwrap();
        assert!(request.contains("/probe?a=1&b=2"), "request was: {request}");
    }
}
