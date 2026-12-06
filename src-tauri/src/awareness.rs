//! Awareness — port of `Stonic/services/awareness-manager.js` and
//! `awareness-timeline.js` (the "eyes" of Proactive Presence).
//!
//! The brain still lives in the renderer (`Desktop UI` awareness lib); this
//! module provides the senses and the diary: idle time, foreground app/window,
//! lock state, battery, a screenshot on demand, the day timeline, the multi-day
//! ledger and the `awareness:event` heartbeats. Everything is local.
//!
//! Electron used `powerMonitor` + a PowerShell focus watcher. Here the same
//! signals come from plain Win32 calls (GetLastInputInfo, GetForegroundWindow,
//! OpenInputDesktop, GetSystemPowerStatus) polled on a worker thread.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Map, Value};
use tauri::{AppHandle, WebviewWindow};

use crate::util;

const TICK_MS: i64 = 10_000;
const AWAY_AFTER_S: u64 = 180;
const WATCH_AFTER_S: u64 = 120;
const WATCH_MAX_IDLE_S: u64 = 3 * 60 * 60;
const TITLE_MAX: usize = 110;
const LOG_MAX_BYTES: u64 = 1024 * 1024;
const MAX_ENTRIES: usize = 600;
const KEEP_MS: i64 = 18 * 60 * 60 * 1000;
const MIN_SEGMENT_MS: i64 = 45 * 1000;
const TITLE_SETTLE_MS: i64 = 15 * 1000;
const DAY_CUT_HOURS: i64 = 5;
const LEDGER_KEEP_DAYS: usize = 8;
const LEDGER_MAX_APPS: usize = 16;
const LEDGER_MIN_ACTIVE_MS: i64 = 5 * 60 * 1000;
const SAVE_EVERY_MS: i64 = 60 * 1000;

// ── Windows senses ─────────────────────────────────────────────────────────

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
            let app = full.rsplit(['\\', '/']).next().unwrap_or(&full).trim_end_matches(".exe").to_string();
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
struct Focus { app: String, title: String, private: bool, own: bool, since: i64 }

fn sanitize_focus(raw_app: &str, raw_title: &str) -> (String, String, bool) {
    let app: String = raw_app.trim_end_matches(".exe").trim().chars().take(60).collect();
    let title = raw_title.split_whitespace().collect::<Vec<_>>().join(" ");
    let private = private_title(&title) || PRIVATE_APPS.contains(&app.to_ascii_lowercase().as_str());
    if private { return (if app.is_empty() { "unknown".into() } else { app }, "(private)".into(), true); }
    let title = if title.chars().count() > TITLE_MAX {
        format!("{}…", title.chars().take(TITLE_MAX).collect::<String>().trim_end())
    } else { title };
    (if app.is_empty() { "unknown".into() } else { app }, title, false)
}

fn current_focus() -> Focus {
    let (app, title) = win::foreground();
    let (app, title, private) = sanitize_focus(&app, &title);
    let own_exe = std::env::current_exe().ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()))
        .unwrap_or_default();
    let own = !app.is_empty() && app.to_ascii_lowercase() == own_exe;
    Focus { app, title, private, own, since: util::now_ms_i64() }
}

// ── diary: Timeline (awareness-timeline.js) ───────────────────────────────

#[derive(Clone)]
struct Entry { t: i64, kind: String, app: String, title: String, private: bool, mins: i64 }

impl Entry {
    fn simple(kind: &str, t: i64) -> Entry { Entry { t, kind: kind.into(), app: String::new(), title: String::new(), private: false, mins: 0 } }
    fn to_json(&self) -> Value {
        let mut o = Map::new();
        o.insert("t".into(), json!(self.t));
        o.insert("kind".into(), json!(self.kind));
        if !self.app.is_empty() { o.insert("app".into(), json!(self.app)); }
        if !self.title.is_empty() { o.insert("title".into(), json!(self.title)); }
        if self.private { o.insert("private".into(), json!(true)); }
        if self.mins > 0 { o.insert("mins".into(), json!(self.mins)); }
        Value::Object(o)
    }
    fn from_json(v: &Value) -> Option<Entry> {
        Some(Entry {
            t: v.get("t")?.as_i64()?,
            kind: v.get("kind")?.as_str()?.to_string(),
            app: v.get("app").and_then(|x| x.as_str()).unwrap_or("").to_string(),
            title: v.get("title").and_then(|x| x.as_str()).unwrap_or("").to_string(),
            private: v.get("private").and_then(|x| x.as_bool()).unwrap_or(false),
            mins: v.get("mins").and_then(|x| x.as_i64()).unwrap_or(0),
        })
    }
}

fn clock(t: i64) -> String {
    let (_, _, _, h, m, _) = util::local_parts(t);
    format!("{h:02}:{m:02}")
}

/// 95 minutes → "1h 35m", 7 → "7m", 0 → "<1m".
fn human_minutes(ms: i64) -> String {
    let mins = ((ms as f64) / 60_000.0).round() as i64;
    if mins < 1 { return "<1m".into(); }
    if mins < 60 { return format!("{mins}m"); }
    let (h, m) = (mins / 60, mins % 60);
    if m > 0 { format!("{h}h {m}m") } else { format!("{h}h") }
}

#[derive(Default)]
struct Timeline { entries: Vec<Entry> }

impl Timeline {
    fn load(&mut self, list: &Value, now: i64) {
        let mut entries: Vec<Entry> = list.as_array().map(|a| a.iter().filter_map(Entry::from_json)
            .filter(|e| now - e.t < KEEP_MS && e.t <= now).collect()).unwrap_or_default();
        entries.sort_by_key(|e| e.t);
        if entries.len() > MAX_ENTRIES { entries.drain(0..entries.len() - MAX_ENTRIES); }
        self.entries = entries;
    }

    fn to_json(&self) -> Value { Value::Array(self.entries.iter().map(|e| e.to_json()).collect()) }

    fn add(&mut self, entry: Entry) {
        let mut i = self.entries.len();
        while i > 0 && self.entries[i - 1].t > entry.t { i -= 1; }
        self.entries.insert(i, entry);
        if self.entries.len() > MAX_ENTRIES { let extra = self.entries.len() - MAX_ENTRIES; self.entries.drain(0..extra); }
    }

    /// `true` when something new was written to the diary.
    fn note_focus(&mut self, focus: &Focus, t: i64) -> bool {
        if let Some(last) = self.entries.last_mut() {
            if last.kind == "app" && last.app == focus.app {
                if last.title == focus.title { return false; }
                if t - last.t < TITLE_SETTLE_MS {
                    last.title = focus.title.clone();
                    last.private = focus.private;
                    return true;
                }
            }
        }
        self.add(Entry { t, kind: "app".into(), app: focus.app.clone(), title: focus.title.clone(), private: focus.private, mins: 0 });
        true
    }

    fn prune(&mut self, now: i64) {
        self.entries.retain(|e| now - e.t < KEEP_MS);
    }

    /// The diary in a few readable lines for the model.
    fn digest(&self, now: i64, max_lines: usize) -> Vec<String> {
        enum Row { App { start: i64, end: i64, app: String, titles: HashMap<String, i64>, current: bool }, Other { kind: String, t: i64, mins: i64 } }
        let from = now - 12 * 60 * 60 * 1000;
        let list: Vec<&Entry> = self.entries.iter().filter(|e| e.t >= from).collect();
        let mut rows: Vec<Row> = Vec::new();
        let mut seg: Option<(i64, String, HashMap<String, i64>)> = None;
        let close = |seg: &mut Option<(i64, String, HashMap<String, i64>)>, end: i64, rows: &mut Vec<Row>| {
            if let Some((start, app, titles)) = seg.take() {
                if end - start >= MIN_SEGMENT_MS {
                    rows.push(Row::App { start, end, app, titles, current: false });
                }
            }
        };
        for (i, e) in list.iter().enumerate() {
            let next_t = list.get(i + 1).map(|n| n.t).unwrap_or(now);
            if e.kind == "app" {
                if let Some((_, app, titles)) = seg.as_mut() {
                    if *app == e.app {
                        if !e.title.is_empty() {
                            *titles.entry(e.title.clone()).or_insert(0) += next_t - e.t;
                        }
                        continue;
                    }
                }
                close(&mut seg, e.t, &mut rows);
                let mut titles = HashMap::new();
                if !e.title.is_empty() { titles.insert(e.title.clone(), next_t - e.t); }
                seg = Some((e.t, e.app.clone(), titles));
                continue;
            }
            close(&mut seg, e.t, &mut rows);
            rows.push(Row::Other { kind: e.kind.clone(), t: e.t, mins: e.mins });
        }
        if let Some((start, app, titles)) = seg.take() {
            rows.push(Row::App { start, end: now, app, titles, current: true });
        }
        let mut lines: Vec<String> = rows.iter().filter_map(|r| match r {
            Row::App { start, end, app, titles, current } => {
                let mut sorted: Vec<(&String, &i64)> = titles.iter().collect();
                sorted.sort_by(|a, b| b.1.cmp(a.1));
                let shown: Vec<String> = sorted.iter().take(2).map(|(t, _)| format!("\"{t}\"")).collect();
                let span = if *current { format!("{}–now", clock(*start)) } else { format!("{}–{}", clock(*start), clock(*end)) };
                Some(format!("{span} ({}) {app}{}", human_minutes(end - start), if shown.is_empty() { String::new() } else { format!(" — {}", shown.join("; ")) }))
            }
            Row::Other { kind, t, mins } => match kind.as_str() {
                "away" => Some(format!("{} stepped away from the computer", clock(*t))),
                "back" => Some(format!("{} came back{}", clock(*t), if *mins > 0 { format!(" after {}", human_minutes(mins * 60_000)) } else { String::new() })),
                "lock" => Some(format!("{} locked the computer", clock(*t))),
                "unlock" => Some(format!("{} unlocked the computer", clock(*t))),
                "sleep" => Some(format!("{} computer went to sleep", clock(*t))),
                "wake" => Some(format!("{} computer woke up{}", clock(*t), if *mins > 0 { format!(" after {}", human_minutes(mins * 60_000)) } else { String::new() })),
                "start" => Some(format!("{} Fonix was opened", clock(*t))),
                _ => None,
            },
        }).collect();
        if lines.len() > max_lines {
            let dropped = lines.len() - (max_lines - 1);
            let mut out = vec![format!("(earlier today: {dropped} more entries, not shown)")];
            out.extend(lines.drain(dropped..));
            return out;
        }
        lines
    }
}

// ── multi-day ledger ──────────────────────────────────────────────────────

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// This moment's "day": YYYY-MM-DD, from 5 am to the next 5 am.
fn day_key(t: i64) -> String {
    let (y, m, d, _, _, _) = util::local_parts(t - DAY_CUT_HOURS * 3_600_000);
    format!("{y:04}-{m:02}-{d:02}")
}

#[derive(Clone, Default)]
struct Day { first: i64, last: i64, active_ms: i64, apps: BTreeMap<String, i64> }

#[derive(Default)]
struct Ledger { days: BTreeMap<String, Day> }

impl Ledger {
    fn load(&mut self, raw: &Value, now: i64) {
        self.days.clear();
        let Some(obj) = raw.as_object() else { return };
        for (key, d) in obj {
            if key.len() != 10 || !d.is_object() { continue; }
            let (first, last, active) = (
                d.get("first").and_then(|v| v.as_i64()).unwrap_or(0),
                d.get("last").and_then(|v| v.as_i64()).unwrap_or(0),
                d.get("activeMs").and_then(|v| v.as_i64()).unwrap_or(0),
            );
            if first == 0 || last == 0 || first > now { continue; }
            let mut apps = BTreeMap::new();
            if let Some(list) = d.get("apps").and_then(|v| v.as_object()) {
                for (app, ms) in list {
                    let ms = ms.as_i64().unwrap_or(0);
                    if ms > 0 { apps.insert(app.chars().take(60).collect::<String>(), ms); }
                }
            }
            self.days.insert(key.clone(), Day { first, last: last.min(now), active_ms: active.max(0), apps });
        }
        self.prune();
    }

    fn to_json(&self) -> Value {
        let mut out = Map::new();
        for (key, d) in &self.days {
            out.insert(key.clone(), json!({
                "first": d.first, "last": d.last, "activeMs": d.active_ms, "apps": d.apps,
            }));
        }
        Value::Object(out)
    }

    fn note(&mut self, t: i64, app: &str, delta_ms: i64) {
        if delta_ms <= 0 { return; }
        let key = day_key(t);
        if !self.days.contains_key(&key) {
            self.days.insert(key.clone(), Day { first: t - delta_ms, last: t, active_ms: 0, apps: BTreeMap::new() });
            self.prune();
        }
        let Some(d) = self.days.get_mut(&key) else { return };
        d.last = d.last.max(t);
        d.active_ms += delta_ms;
        if !app.is_empty() {
            *d.apps.entry(app.to_string()).or_insert(0) += delta_ms;
            if d.apps.len() > LEDGER_MAX_APPS {
                if let Some(smallest) = d.apps.iter().min_by_key(|(_, v)| **v).map(|(k, _)| k.clone()) {
                    d.apps.remove(&smallest);
                }
            }
        }
    }

    fn prune(&mut self) {
        while self.days.len() > LEDGER_KEEP_DAYS {
            let oldest = self.days.keys().next().cloned();
            match oldest { Some(k) => { self.days.remove(&k); } None => break }
        }
    }

    fn today(&self, now: i64) -> Value {
        match self.days.get(&day_key(now)) {
            None => Value::Null,
            Some(d) => json!({ "activeMinutes": d.active_ms / 60_000, "firstSeenAt": d.first }),
        }
    }

    fn top_apps(&self, now: i64, max: usize) -> Value {
        let Some(d) = self.days.get(&day_key(now)) else { return json!([]) };
        let mut apps: Vec<(&String, i64)> = d.apps.iter().filter(|(name, ms)| !name.is_empty() && name.as_str() != "Fonix" && name.as_str() != "Stonic" && **ms >= 5 * 60 * 1000).map(|(n, m)| (n, *m)).collect();
        apps.sort_by(|a, b| b.1.cmp(&a.1));
        json!(apps.into_iter().take(max).map(|(name, ms)| json!({ "name": name, "minutes": ms / 60_000 })).collect::<Vec<_>>())
    }

    fn lines(&self, now: i64, max: usize) -> Value {
        let today = day_key(now);
        let yesterday = day_key(now - 24 * 60 * 60 * 1000);
        let mut keys: Vec<&String> = self.days.keys().filter(|k| **k < today && self.days[*k].active_ms >= LEDGER_MIN_ACTIVE_MS).collect();
        keys.sort();
        keys.reverse();
        json!(keys.into_iter().take(max).map(|key| {
            let d = &self.days[key];
            let parts: Vec<i64> = key.split('-').filter_map(|p| p.parse().ok()).collect();
            let (y, m, day) = (parts[0], parts[1] as u32, parts[2] as u32);
            let weekday = WEEKDAYS[((util::days_from_civil(y, m, day) + 4).rem_euclid(7)) as usize];
            let label = if key == &yesterday { format!("Yesterday ({weekday})") } else { format!("{weekday} {day} {}", MONTHS[(m as usize).saturating_sub(1)]) };
            let mut apps: Vec<(&String, i64)> = d.apps.iter().map(|(n, v)| (n, *v)).collect();
            apps.sort_by(|a, b| b.1.cmp(&a.1));
            let names: Vec<&str> = apps.iter().take(3).map(|(n, _)| n.as_str()).collect();
            format!("{label}: at the computer {}–{}, about {} of it active{}.",
                clock(d.first), clock(d.last), human_minutes(d.active_ms),
                if names.is_empty() { String::new() } else { format!(" — mostly {}", names.join(", ")) })
        }).collect::<Vec<_>>())
    }
}

// ── live state ──────────────────────────────────────────────────────────────

struct State {
    running: bool,
    generation: u64,
    focus: Option<Focus>,
    away: bool,
    away_since: i64,
    locked: bool,
    boot_at: i64,
    active_since: i64,
    last_tick: i64,
    last_save: i64,
    timeline: Timeline,
    ledger: Ledger,
}

impl State {
    fn new() -> State {
        State {
            running: false, generation: 0, focus: None, away: false, away_since: 0, locked: false,
            boot_at: util::now_ms_i64(), active_since: util::now_ms_i64(), last_tick: 0, last_save: 0,
            timeline: Timeline::default(), ledger: Ledger::default(),
        }
    }
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(State::new()))
}

fn lock() -> std::sync::MutexGuard<'static, State> { state().lock().unwrap_or_else(|e| e.into_inner()) }

fn dir() -> std::path::PathBuf { util::user_data().join("awareness") }

fn save(s: &State) {
    let d = dir();
    let _ = std::fs::create_dir_all(&d);
    util::json_write(&d.join("timeline.json"), &s.timeline.to_json());
    util::json_write(&d.join("days.json"), &s.ledger.to_json());
}

fn watching(idle: u64) -> bool { idle >= WATCH_AFTER_S && idle < WATCH_MAX_IDLE_S }

fn tick(app: &AppHandle, generation: u64) {
    let mut s = lock();
    if !s.running || s.generation != generation { return; }
    let now = util::now_ms_i64();
    // A long gap between ticks = the PC slept.
    let slept = s.last_tick > 0 && now - s.last_tick > 3 * TICK_MS;
    let delta = if s.last_tick == 0 { TICK_MS } else { (now - s.last_tick).clamp(0, 3 * TICK_MS) };
    if slept {
        let slept_at = s.last_tick + TICK_MS;
        s.timeline.add(Entry::simple("sleep", slept_at));
        let mut wake = Entry::simple("wake", now);
        wake.mins = (now - s.last_tick) / 60_000;
        s.timeline.add(wake);
    }
    s.last_tick = now;

    let idle = win::idle_seconds();
    let locked = win::locked();
    let focus = current_focus();
    if locked != s.locked {
        s.timeline.add(Entry::simple(if locked { "lock" } else { "unlock" }, now));
        s.locked = locked;
    }
    let away_now = idle >= AWAY_AFTER_S || locked;
    if away_now && !s.away {
        s.away = true;
        s.away_since = now - idle as i64 * 1000;
        let since = s.away_since;
        s.timeline.add(Entry::simple("away", since));
    }
    let came_back = s.away && !away_now;
    let away_minutes = (now - s.away_since) / 60_000;
    if came_back {
        let mut back = Entry::simple("back", now);
        back.mins = away_minutes.max(0);
        s.timeline.add(back);
        s.away = false;
        s.away_since = 0;
    }
    if !away_now {
        let app_name = if focus.own { "Fonix".to_string() } else { focus.app.clone() };
        s.ledger.note(now, if focus.private { "" } else { &app_name }, delta);
        if s.focus.as_ref().map(|f| f.app != focus.app || f.title != focus.title).unwrap_or(true) {
            let changed = s.timeline.note_focus(&focus, now);
            if changed && !focus.own && !focus.private { s.active_since = now; }
            let since = s.focus.as_ref().filter(|f| f.app == focus.app).map(|f| f.since).unwrap_or(now);
            s.focus = Some(Focus { since, ..focus.clone() });
        }
    }

    if now - s.last_save > SAVE_EVERY_MS { s.last_save = now; s.timeline.prune(now); save(&s); }

    let payload = json!({
        "type": if came_back { "back" } else { "tick" },
        "idleSeconds": idle,
        "away": away_now,
        "locked": locked,
        "watching": watching(idle),
        "micInCallBy": "",
        "screenAwake": false,
        "stretchMinutes": (now - s.active_since) / 60_000,
        "awayMinutes": if came_back { away_minutes } else { 0 },
        "at": now,
    });
    drop(s);
    util::emit(app, "awareness:event", payload);
}

fn spawn_ticks(app: AppHandle, generation: u64) {
    std::thread::spawn(move || loop {
        {
            let s = lock();
            if !s.running || s.generation != generation { return; }
        }
        std::thread::sleep(std::time::Duration::from_millis(TICK_MS as u64));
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
    let now = util::now_ms_i64();
    if s.running && !locked {
        if s.focus.as_ref().map(|f| f.app != focus.app || f.title != focus.title).unwrap_or(true) {
            let since = s.focus.as_ref().filter(|f| f.app == focus.app).map(|f| f.since).unwrap_or(now);
            s.focus = Some(Focus { since, ..focus.clone() });
        }
    }
    let active = if s.running {
        s.focus.as_ref().map(|f| json!({
            "app": f.app, "title": f.title, "private": f.private, "own": f.own,
            "since": if f.since > 0 { f.since } else { now },
        })).unwrap_or(Value::Null)
    } else { Value::Null };
    let digest = if s.running { s.timeline.digest(now, 14) } else { Vec::new() };
    let today = if s.running { s.ledger.today(now) } else { Value::Null };
    let today_apps = if s.running { s.ledger.top_apps(now, 3) } else { json!([]) };
    let recent = if s.running { s.ledger.lines(now, 3) } else { json!([]) };
    json!({
        "ok": true,
        "running": s.running,
        "now": now,
        "idleSeconds": idle,
        "away": idle >= AWAY_AFTER_S || locked,
        "locked": locked,
        "watching": watching(idle),
        "onBattery": on_battery,
        "active": active,
        "micInCallBy": "",
        "focusWatcher": cfg!(windows),
        "activeStretchMinutes": ((now - s.active_since) / 60_000).max(0),
        "appOpenMinutes": ((now - s.boot_at) / 60_000).max(0),
        "digest": digest,
        "today": today,
        "todayApps": today_apps,
        "recentDays": recent,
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
    match crate::visual_memory::jpeg_data_url(&bytes, 1280, 62) {
        Some(data) => json!({ "ok": true, "dataUrl": data, "bytes": data.len() }),
        None => json!({ "ok": false, "error": "no_screen_source" }),
    }
}

fn write_log(mut args: Map<String, Value>) -> Value {
    let d = dir();
    let _ = std::fs::create_dir_all(&d);
    let file = d.join("awareness.log");
    if std::fs::metadata(&file).map(|m| m.len() > LOG_MAX_BYTES).unwrap_or(false) {
        let _ = std::fs::rename(&file, d.join("awareness.log.old"));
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
                    s.last_tick = 0;
                    s.focus = Some(current_focus());
                    let now = util::now_ms_i64();
                    let timeline = util::json_read(&dir().join("timeline.json"), json!([]));
                    let days = util::json_read(&dir().join("days.json"), json!({}));
                    s.timeline.load(&timeline, now);
                    s.ledger.load(&days, now);
                    s.timeline.add(Entry::simple("start", now));
                    spawn = Some(s.generation);
                } else if !enabled && s.running {
                    s.running = false;
                    s.generation += 1;
                    s.focus = None;
                    let now = util::now_ms_i64();
                    s.timeline.prune(now);
                    save(&s);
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

/// Whether the Windows session is locked right now (the shell re-locks Face Lock on it).
pub fn session_locked() -> bool { win::locked() }
