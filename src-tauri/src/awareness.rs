//! Awareness — port of `Stonic/services/awareness-manager.js` (the "eyes").
//!
//! The brain still lives in the renderer (`Desktop UI` awareness lib); this
//! module only provides the senses: idle time, foreground app/window, lock
//! state, battery, a screenshot on demand, the day ledger, and the
//! `awareness:event` heartbeats. All of it is local — nothing is uploaded.

use std::sync::{Mutex, OnceLock};

use serde_json::{json, Map, Value};
use tauri::{AppHandle, WebviewWindow};

use crate::util;

const POLL_MS: u64 = 5_000;
const TICK_MS: u64 = 10_000;
const AWAY_AFTER_S: u64 = 180;
const WATCH_AFTER_S: u64 = 120;
const WATCH_MAX_IDLE_S: u64 = 3 * 60 * 60;
const TITLE_MAX: usize = 110;
const LOG_MAX_BYTES: u64 = 1024 * 1024;

// ── Windows senses ──────────────────────────────────────────────────────────

#[cfg(windows)]
mod win {
    use std::ffi::c_void;

    #[repr(C)]
    pub struct LastInputInfo { pub cb_size: u32, pub dw_time: u32 }

    #[repr(C)]
    pub struct SystemPowerStatus {
        pub ac_line_status: u8,
        pub battery_flag: u8,
        pub battery_life_percent: u8,
        pub system_status_flag: u8,
        pub battery_life_time: u32,
        pub battery_full_life_time: u32,
    }

    #[link(name = "user32")]
    extern "system" {
        pub fn GetLastInputInfo(plii: *mut LastInputInfo) -> i32;
        pub fn GetForegroundWindow() -> *mut c_void;
        pub fn GetWindowTextW(hwnd: *mut c_void, text: *mut u16, max: i32) -> i32;
        pub fn GetWindowThreadProcessId(hwnd: *mut c_void, pid: *mut u32) -> u32;
        pub fn OpenInputDesktop(flags: u32, inherit: i32, access: u32) -> *mut c_void;
        pub fn CloseDesktop(desktop: *mut c_void) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        pub fn GetTickCount() -> u32;
        pub fn GetSystemPowerStatus(status: *mut SystemPowerStatus) -> i32;
        pub fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        pub fn QueryFullProcessImageNameW(process: *mut c_void, flags: u32, name: *mut u16, size: *mut u32) -> i32;
        pub fn CloseHandle(handle: *mut c_void) -> i32;
    }

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const DESKTOP_SWITCHDESKTOP: u32 = 0x0100;

    pub fn idle_seconds() -> u64 {
        let mut info = LastInputInfo { cb_size: std::mem::size_of::<LastInputInfo>() as u32, dw_time: 0 };
        let ok = unsafe { GetLastInputInfo(&mut info) } != 0;
        if !ok { return 0; }
        let now = unsafe { GetTickCount() };
        (now.wrapping_sub(info.dw_time) / 1000) as u64
    }

    pub fn locked() -> bool {
        // Lock / UAC / Ctrl+Alt+Del run on a secure desktop; the input desktop
        // cannot be opened from here while it is active.
        let desktop = unsafe { OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP) };
        if desktop.is_null() { return true; }
        unsafe { CloseDesktop(desktop); }
        false
    }

    pub fn on_battery() -> bool {
        let mut status: SystemPowerStatus = unsafe { std::mem::zeroed() };
        if unsafe { GetSystemPowerStatus(&mut status) } == 0 { return false; }
        status.ac_line_status == 0
    }

    pub fn foreground() -> (String, String) {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() { return (String::new(), String::new()); }
            let mut title = vec![0u16; 1024];
            let len = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32).max(0) as usize;
            let title = String::from_utf16_lossy(&title[..len.min(title.len())]);
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == 0 { return (String::new(), title); }
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() { return (String::new(), title); }
            let mut path = vec![0u16; 2048];
            let mut size = path.len() as u32;
            let ok = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut size) != 0;
            CloseHandle(process);
            if !ok { return (String::new(), title); }
            let full = String::from_utf16_lossy(&path[..size as usize]);
            let app = full.rsplit(['\\', '/']).next().unwrap_or(&full)
                .trim_end_matches(".exe").to_string();
            (app, title)
        }
    }
}

#[cfg(not(windows))]
mod win {
    pub fn idle_seconds() -> u64 { 0 }
    pub fn locked() -> bool { false }
    pub fn on_battery() -> bool { false }
    pub fn foreground() -> (String, String) { (String::new(), String::new()) }
}

fn private_title(title: &str) -> bool {
    let lower = title.to_ascii_lowercase();
    ["inprivate", "incognito", "private browsing", "private window"].iter().any(|w| lower.contains(w))
}

const PRIVATE_APPS: &[&str] = &["keepass", "keepassxc", "1password", "bitwarden", "lastpass", "dashlane", "nordpass", "enpass"];

#[derive(Clone)]
struct Focus {
    app: String,
    title: String,
    private: bool,
    own: bool,
    since: i64,
}

fn current_focus() -> Focus {
    let (app, title) = win::foreground();
    let app = app.trim().to_string();
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let private = private_title(&title) || PRIVATE_APPS.contains(&app.to_ascii_lowercase().as_str());
    let own_exe = std::env::current_exe().ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()))
        .unwrap_or_default();
    let own = !app.is_empty() && app.to_ascii_lowercase() == own_exe;
    let shown_title = if private { "(private)".to_string() } else if title.chars().count() > TITLE_MAX {
        format!("{}…", title.chars().take(TITLE_MAX).collect::<String>().trim_end())
    } else { title };
    Focus { app: if app.is_empty() { "unknown".into() } else { app }, title: shown_title, private, own, since: util::now_ms_i64() }
}

// ── live state ──────────────────────────────────────────────────────────────

struct State {
    running: bool,
    generation: u64,
    focus: Option<Focus>,
    away: bool,
    away_since: i64,
    boot_at: i64,
    active_since: i64,
    ledger: Vec<LedgerApp>,
    ledger_day: String,
    active_ms: i64,
    first_seen: i64,
    own_pid: u32,
}

#[derive(Clone)]
struct LedgerApp { name: String, ms: i64 }

impl State {
    fn new() -> State {
        State {
            running: false, generation: 0, focus: None, away: false, away_since: 0,
            boot_at: util::now_ms_i64(), active_since: util::now_ms_i64(),
            ledger: Vec::new(), ledger_day: util::now_iso().split('T').next().unwrap_or("").to_string(),
            active_ms: 0, first_seen: 0, own_pid: std::process::id(),
        }
    }
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(State::new()))
}

fn lock() -> std::sync::MutexGuard<'static, State> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}

fn ledger_path() -> std::path::PathBuf {
    util::user_data().join("awareness").join("day.json")
}

fn load_ledger(s: &mut State) {
    let raw = util::json_read(&ledger_path(), Value::Null);
    let day = raw.get("day").and_then(|v| v.as_str()).unwrap_or("");
    if day != s.ledger_day { return; }
    s.active_ms = raw.get("activeMs").and_then(|v| v.as_i64()).unwrap_or(0);
    s.first_seen = raw.get("firstSeenAt").and_then(|v| v.as_i64()).unwrap_or(0);
    s.ledger = raw.get("apps").and_then(|v| v.as_object()).map(|o| o.iter()
        .map(|(name, ms)| LedgerApp { name: name.clone(), ms: ms.as_i64().unwrap_or(0) })
        .collect()).unwrap_or_default();
}

fn save_ledger(s: &State) {
    let mut apps = Map::new();
    for app in &s.ledger { apps.insert(app.name.clone(), json!(app.ms)); }
    util::json_write(&ledger_path(), &json!({
        "day": s.ledger_day,
        "activeMs": s.active_ms,
        "firstSeenAt": s.first_seen,
        "apps": Value::Object(apps),
    }));
}

fn note_activity(s: &mut State, focus: &Focus, delta_ms: i64) {
    let day = util::now_iso().split('T').next().unwrap_or("").to_string();
    if day != s.ledger_day {
        s.ledger_day = day;
        s.ledger.clear();
        s.active_ms = 0;
        s.first_seen = 0;
    }
    if s.first_seen == 0 { s.first_seen = util::now_ms_i64(); }
    s.active_ms = s.active_ms.saturating_add(delta_ms);
    if !focus.own && !focus.private && focus.app != "unknown" {
        if let Some(entry) = s.ledger.iter_mut().find(|a| a.name == focus.app) { entry.ms += delta_ms; }
        else { s.ledger.push(LedgerApp { name: focus.app.clone(), ms: delta_ms }); }
    }
}

fn watching(idle: u64) -> bool { idle >= WATCH_AFTER_S && idle < WATCH_MAX_IDLE_S }

fn tick(app: &AppHandle, generation: u64) {
    let mut s = lock();
    if !s.running || s.generation != generation { return; }
    let idle = win::idle_seconds();
    let locked = win::locked();
    let focus = current_focus();
    let now = util::now_ms_i64();
    let away = idle >= AWAY_AFTER_S || locked;
    if away && !s.away {
        s.away = true;
        s.away_since = now - (idle as i64 * 1000);
    }
    let was_away = s.away && !away;
    if !away { s.away = false; }
    if !away {
        note_activity(&mut s, &focus, TICK_MS as i64);
        if s.focus.as_ref().map(|f| f.app != focus.app || f.title != focus.title).unwrap_or(true) {
            s.focus = Some(focus.clone());
        }
    }
    let watching_now = watching(idle);
    let payload = json!({
        "type": if was_away { "back" } else { "tick" },
        "idleSeconds": idle,
        "away": away,
        "locked": locked,
        "watching": watching_now,
        "micInCallBy": "",
        "screenAwake": false,
        "stretchMinutes": (now - s.active_since) / 60_000,
        "awayMinutes": if was_away { (now - s.away_since) / 60_000 } else { 0 },
        "at": now,
    });
    let save = s.active_ms % (2 * 60 * 1000) < TICK_MS as i64;
    if save { save_ledger(&s); }
    drop(s);
    util::emit(app, "awareness:event", payload);
}

fn spawn_ticks(app: AppHandle, generation: u64) {
    std::thread::spawn(move || loop {
        {
            let s = lock();
            if !s.running || s.generation != generation { return; }
        }
        std::thread::sleep(std::time::Duration::from_millis(TICK_MS));
        tick(&app, generation);
    });
}

// ── snapshot / status ───────────────────────────────────────────────────────

fn status() -> Value {
    let s = lock();
    json!({ "ok": true, "running": s.running, "focusWatcher": cfg!(windows) })
}

fn snapshot() -> Value {
    let idle = win::idle_seconds();
    let locked = win::locked();
    let on_battery = win::on_battery();
    let focus = current_focus();
    let mut s = lock();
    if s.running {
        let now = util::now_ms_i64();
        if s.focus.is_none() || s.focus.as_ref().map(|f| f.app != focus.app || f.title != focus.title).unwrap_or(false) {
            s.focus = Some(focus.clone());
            if !focus.own && !focus.private { s.active_since = now; }
        }
    }
    let active = if s.running {
        s.focus.as_ref().map(|f| json!({
            "app": f.app, "title": f.title, "private": f.private, "own": f.own,
            "since": if f.since > 0 { f.since } else { util::now_ms_i64() },
        })).unwrap_or(Value::Null)
    } else { Value::Null };
    let top_apps: Vec<Value> = {
        let mut apps: Vec<&LedgerApp> = s.ledger.iter().filter(|a| a.ms >= 5 * 60 * 1000).collect();
        apps.sort_by(|a, b| b.ms.cmp(&a.ms));
        apps.into_iter().take(3).map(|a| json!({ "name": a.name, "minutes": a.ms / 60_000 })).collect()
    };
    let today = if s.running && s.active_ms > 0 {
        json!({ "activeMinutes": s.active_ms / 60_000, "firstSeenAt": s.first_seen })
    } else if !s.running { Value::Null } else { json!({ "activeMinutes": 0, "firstSeenAt": 0 }) };
    json!({
        "ok": true,
        "running": s.running,
        "now": util::now_ms_i64(),
        "idleSeconds": idle,
        "away": idle >= AWAY_AFTER_S || locked,
        "locked": locked,
        "watching": watching(idle),
        "onBattery": on_battery,
        "active": active,
        "micInCallBy": "",
        "focusWatcher": cfg!(windows),
        "activeStretchMinutes": ((util::now_ms_i64() - s.active_since) / 60_000).max(0),
        "appOpenMinutes": ((util::now_ms_i64() - s.boot_at) / 60_000).max(0),
        "digest": [],
        "today": today,
        "todayApps": top_apps,
        "recentDays": [],
    })
}

// ── screenshot + log ────────────────────────────────────────────────────────

fn screenshot() -> Value {
    {
        let s = lock();
        if !s.running { return json!({ "ok": false, "error": "awareness_off" }); }
        if let Some(f) = &s.focus {
            if f.private { return json!({ "ok": false, "error": "private_window" }); }
            if f.own { return json!({ "ok": false, "error": "stonic_window" }); }
        }
    }
    if win::locked() { return json!({ "ok": false, "error": "locked" }); }
    let png = std::env::temp_dir().join(format!("fonix-awareness-{}-{}.png", std::process::id(), util::now_ms()));
    let script = format!(
        "Add-Type -AssemblyName System.Windows.Forms; Add-Type -AssemblyName System.Drawing; \
         $p=[System.Windows.Forms.Cursor]::Position; \
         $b=[System.Windows.Forms.Screen]::FromPoint($p).Bounds; \
         $bmp=New-Object System.Drawing.Bitmap($b.Width,$b.Height); \
         $g=[System.Drawing.Graphics]::FromImage($bmp); \
         $g.CopyFromScreen($b.Location,[System.Drawing.Point]::Empty,$b.Size); \
         $bmp.Save('{}',[System.Drawing.Imaging.ImageFormat]::Png); \
         $g.Dispose(); $bmp.Dispose()",
        png.to_string_lossy().replace('\'', "''")
    );
    let ok = util::powershell(&script, None, true).is_some();
    let bytes = std::fs::read(&png).ok();
    let _ = std::fs::remove_file(&png);
    if !ok { return json!({ "ok": false, "error": "no_screen_source" }); }
    let Some(bytes) = bytes else { return json!({ "ok": false, "error": "no_screen_source" }); };
    // Reuse visual-memory's System.Drawing pipeline for a <=1280 px JPEG.
    match crate::visual_memory::jpeg_data_url(&bytes, 1280, 62) {
        Some(data) => json!({ "ok": true, "dataUrl": data, "bytes": data.len() }),
        None => json!({ "ok": false, "error": "no_screen_source" }),
    }
}

fn write_log(mut args: Map<String, Value>) -> Value {
    let dir = util::user_data().join("awareness");
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join("awareness.log");
    if std::fs::metadata(&file).map(|m| m.len() > LOG_MAX_BYTES).unwrap_or(false) {
        let _ = std::fs::rename(&file, dir.join("awareness.log.old"));
    }
    let kind = args.get("type").and_then(|v| v.as_str()).unwrap_or("info").to_string();
    let message = args.get("message").and_then(|v| v.as_str()).unwrap_or("").chars().take(300).collect::<String>();
    let mut line = format!("{} [{}] {}", util::now_iso(), kind, message);
    if let Some(details) = args.remove("details").filter(|v| !v.is_null()) {
        let extra = match details { Value::String(s) => s, other => other.to_string() };
        let extra = extra.split_whitespace().collect::<Vec<_>>().join(" ");
        line.push_str(&format!(" | {}", extra.chars().take(600).collect::<String>()));
    }
    line.push('\n');
    use std::io::Write;
    match std::fs::OpenOptions::new().create(true).append(true).open(&file)
        .and_then(|mut f| f.write_all(line.as_bytes())) {
        Ok(()) => json!({ "ok": true }),
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    }
}

pub async fn dispatch(
    app: &AppHandle,
    _window: &WebviewWindow,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    match channel {
        "awareness:configure" => {
            let enabled = util::arg_bool(args, "enabled", false);
            let mut spawn: Option<u64> = None;
            {
                let mut s = lock();
                if enabled && !s.running {
                    s.running = true;
                    s.generation += 1;
                    s.boot_at = util::now_ms_i64();
                    s.active_since = util::now_ms_i64();
                    s.focus = Some(current_focus());
                    load_ledger(&mut s);
                    spawn = Some(s.generation);
                } else if !enabled && s.running {
                    s.running = false;
                    s.generation += 1;
                    s.focus = None;
                    save_ledger(&s);
                }
            }
            if let Some(generation) = spawn { spawn_ticks(app.clone(), generation); }
            Some(Ok(status()))
        }
        "awareness:snapshot" => Some(Ok(snapshot())),
        "awareness:screenshot" => Some(Ok(screenshot())),
        "awareness:log" => {
            let obj = util::arg_obj(args).cloned().unwrap_or_default();
            Some(Ok(write_log(obj)))
        }
        _ => None,
    }
}

/// Used by the prayer/quiet-mode code paths that need to know if the user is away.
pub fn is_running() -> bool { lock().running }

/// Whether the Windows session is locked right now (the shell re-locks Face Lock on it).
pub fn session_locked() -> bool { win::locked() }
