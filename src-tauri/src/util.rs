//! Shared helpers for the Rust backend modules.
//!
//! Every ported service module uses these so paths, JSON files, DPAPI key
//! files, process spawning and event emission behave exactly like the
//! Electron build they replace.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::account;

// ── paths ────────────────────────────────────────────────────────────────────

/// Electron `app.getPath('userData')` equivalent: `%APPDATA%\Fonix_Gen1`.
pub fn user_data() -> PathBuf { account::user_data_dir() }

/// Electron `app.getPath('appData')` equivalent: `%APPDATA%`.
pub fn app_data() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| user_data().join(".."))
}

pub fn documents() -> PathBuf {
    if let Some(up) = std::env::var_os("USERPROFILE") {
        let d = PathBuf::from(up).join("Documents");
        if d.exists() { return d; }
    }
    if let Some(h) = std::env::var_os("HOME") { return PathBuf::from(h).join("Documents"); }
    user_data().join("..").join("Documents")
}

/// `Documents\Fonix Data` (SOUL.md / MEMORY.md / skills live here).
pub fn fonix_data() -> PathBuf { documents().join("Fonix Data") }

pub fn downloads() -> PathBuf {
    if let Some(up) = std::env::var_os("USERPROFILE") { return PathBuf::from(up).join("Downloads"); }
    documents()
}

pub fn ensure_dir(path: &Path) -> bool {
    std::fs::create_dir_all(path).is_ok()
}

pub fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

// ── time ─────────────────────────────────────────────────────────────────────

pub fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

pub fn now_ms_i64() -> i64 { now_ms() as i64 }

/// Seconds east of UTC (DST included), read from Windows once per run.
pub fn local_offset_seconds() -> i64 {
    static OFFSET: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *OFFSET.get_or_init(|| {
        powershell("(Get-Date).Offset.TotalSeconds", None, false)
            .and_then(|s| s.trim().parse::<f64>().ok())
            .map(|secs| secs as i64)
            .unwrap_or(0)
    })
}

/// Local calendar fields for an epoch-ms value: (year, month, day, hour, minute, second).
pub fn local_parts(ms: i64) -> (i64, u32, u32, u32, u32, u32) {
    let local = ms + local_offset_seconds() * 1000;
    let secs = local.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    (y, m, d, (rem / 3600) as u32, ((rem % 3600) / 60) as u32, (rem % 60) as u32)
}

/// Days since 1970-01-01 for a civil date (inverse of `civil_from_days`).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m as i64 - 3 } else { m as i64 + 9 };
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn now_iso() -> String {
    let secs = (now_ms() / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (mut y, m, d) = civil_from_days(days);
    if m <= 2 { y += 1; }
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.000Z", y, m, d, rem / 3600, (rem % 3600) / 60, rem % 60)
}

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

pub fn slug(raw: &str, max: usize) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for c in raw.chars() {
        if c.is_ascii_alphanumeric() { out.push(c.to_ascii_lowercase()); last_dash = false; }
        else if !last_dash && !out.is_empty() { out.push('-'); last_dash = true; }
        if out.len() >= max { break; }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() { "untitled".into() } else { out }
}

// ── JSON files (atomic tmp + rename, same as jsonWrite in Electron) ──────────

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
        Err(_) => {
            let _ = std::fs::remove_file(path);
            match std::fs::rename(&tmp, path) {
                Ok(()) => true,
                Err(_) => { let _ = std::fs::remove_file(&tmp); false }
            }
        }
    }
}

// ── JSON coercion (same loose shapes the React UI sends) ─────────────────────

pub fn as_str(v: Option<&Value>) -> String { v.and_then(|x| x.as_str()).unwrap_or("").to_string() }
pub fn as_bool(v: Option<&Value>, dflt: bool) -> bool { v.and_then(|x| x.as_bool()).unwrap_or(dflt) }
pub fn as_array(v: Option<&Value>) -> Value { match v { Some(Value::Array(_)) => v.unwrap().clone(), _ => json!([]) } }
pub fn as_object(v: Option<&Value>) -> Value { match v { Some(Value::Object(_)) => v.unwrap().clone(), _ => json!({}) } }

pub fn pick_string(v: Option<&Value>, keys: &[&str]) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Object(o)) => keys.iter().find_map(|k| o.get(*k).and_then(|x| x.as_str())).unwrap_or("").to_string(),
        _ => String::new(),
    }
}

/// First arg as an object reference (most IPC handlers take one options object).
pub fn arg_obj(args: &[Value]) -> Option<&serde_json::Map<String, Value>> {
    args.first().and_then(|v| v.as_object())
}

pub fn arg(args: &[Value], key: &str) -> Value {
    arg_obj(args).and_then(|o| o.get(key)).cloned().unwrap_or(Value::Null)
}

pub fn arg_str(args: &[Value], key: &str) -> String { as_str(arg_obj(args).and_then(|o| o.get(key))) }
pub fn arg_bool(args: &[Value], key: &str, dflt: bool) -> bool { as_bool(arg_obj(args).and_then(|o| o.get(key)), dflt) }

// ── key files (DPAPI, Electron safeStorage compatible) ───────────────────────

pub fn read_key(file: &Path, fields: &[&str]) -> String {
    crate::localdata::read_key_value(file, fields)
}

pub fn write_key(file: &Path, field: &str, value: &str) -> bool {
    let mut m = serde_json::Map::new();
    m.insert(field.to_string(), json!(value.trim()));
    crate::localdata::write_keys(file, &m)
}

pub fn secret_key_path() -> PathBuf { user_data().join("secret_key.json") }
pub fn openrouter_key_path() -> PathBuf { user_data().join("openrouter_key.json") }
pub fn grok_key_path() -> PathBuf { user_data().join("grok_key.json") }
pub fn groq_key_path() -> PathBuf { user_data().join("groq_key.json") }
pub fn openai_key_path() -> PathBuf { user_data().join("openai_key.json") }

// ── processes ────────────────────────────────────────────────────────────────

/// A Command that never flashes a console window on Windows.
pub fn hidden(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Runs PowerShell 5.1 and returns stdout on success. `sta` for clipboard /
/// WinForms dialogs. `stdin_data` is piped to the script when present.
pub fn powershell(script: &str, stdin_data: Option<&str>, sta: bool) -> Option<String> {
    let mut cmd = hidden("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive"]);
    if sta { cmd.arg("-STA"); }
    cmd.args(["-Command", script]);
    if let Some(data) = stdin_data {
        cmd.stdin(Stdio::piped());
        let mut child = cmd.spawn().ok()?;
        if let Some(mut si) = child.stdin.take() {
            use std::io::Write;
            let _ = si.write_all(data.as_bytes());
        }
        let out = child.wait_with_output().ok()?;
        if !out.status.success() { return None; }
        return Some(String::from_utf8_lossy(&out.stdout).to_string());
    }
    let out = cmd.output().ok()?;
    if !out.status.success() { return None; }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

pub fn run_capture(program: &str, args: &[&str]) -> Option<(bool, String)> {
    match hidden(program).args(args).output() {
        Ok(o) => Some((o.status.success(), String::from_utf8_lossy(&o.stdout).to_string())),
        Err(_) => None,
    }
}

// ── open with the OS handler ────────────────────────────────────────────────

pub fn open_url(url: &str) -> bool {
    crate::localdata::open_url(url)
}

pub fn open_path(path: &Path) -> bool {
    crate::localdata::open_path(path)
}

// ── events ───────────────────────────────────────────────────────────────────

/// Emit a main-process event the React UI listens for (`electronAPI.on`).
pub fn emit(app: &tauri::AppHandle, event: &str, payload: Value) {
    use tauri::Emitter;
    let _ = app.emit(event, payload);
}

// ── misc ─────────────────────────────────────────────────────────────────────

pub fn error(message: impl Into<String>) -> Value {
    json!({ "success": false, "ok": false, "error": message.into() })
}

pub fn ok(extra: Value) -> Value {
    let mut o = match extra { Value::Object(o) => o, _ => serde_json::Map::new() };
    o.insert("success".into(), json!(true));
    Value::Object(o)
}

/// Reads a small UTF-8 file, returning '' when missing/too big.
pub fn read_text(path: &Path, max: u64) -> String {
    match std::fs::metadata(path) {
        Ok(m) if m.len() <= max => std::fs::read_to_string(path).unwrap_or_default(),
        _ => String::new(),
    }
}

pub fn list_dir(path: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(path) {
        for e in rd.flatten() { out.push(e.path()); }
    }
    out.sort();
    out
}
