//! Awareness — the app's eyes (port of `Stonic/services/awareness-manager.js`,
//! `awareness-timeline.js`, `awareness-focus-watch.js` and
//! `Stonic/main/ipc/awareness-handlers.js`).
//!
//! Signals captured here: idle (GetLastInputInfo), the window in front
//! (GetForegroundWindow), lock/unlock (input desktop), sleep/wake (loop gap),
//! the mic's current users (registry) and whether an app keeps the screen awake
//! (CallNtPowerInformation). Everything is local and free; the "brain" lives in
//! the renderer (`src/lib/awareness`), which switches the senses on/off and
//! asks for a snapshot or a screenshot.
//!
//! The diary is `%APPDATA%\Fonix_Gen1\awareness\diary.json`
//! (`{ savedAt, entries, days }`, same shape and pruning as JS), the decisions
//! log is `awareness\awareness.log`, and a screenshot is one PowerShell
//! System.Drawing grab (max 1280×800, JPEG 62) returned as a data URL.
//!
//! Only one lazily started thread does the work; it stops on
//! `configure({ enabled: false })` and on [`shutdown`].

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{json, Value};
use tauri::{AppHandle, WebviewWindow};

use crate::util;

// ── timing / limits (same numbers as JS) ─────────────────────────────────────
const POLL_MS: i64 = 5 * 1000;
const TICK_MS: i64 = 10 * 1000;
const FOCUS_INTERVAL_MS: i64 = 2000;
const AWAY_AFTER_S: i64 = 180;
const WATCH_AFTER_S: i64 = 120;
const WATCH_MAX_IDLE_S: i64 = 3 * 60 * 60;
const WATCHED_SHARE: f64 = 0.6;
const LONG_AWAY_MS: i64 = 5 * 60 * 1000;
const SAVE_DEBOUNCE_MS: i64 = 30 * 1000;
const LEDGER_SAVE_MS: i64 = 2 * 60 * 1000;
/// The loop sleeps 200 ms; a gap this big means the machine slept.
const SLEEP_GAP_MS: i64 = 60 * 1000;
const LOOP_MS: u64 = 200;

const MAX_ENTRIES: usize = 600;
const KEEP_MS: i64 = 18 * 60 * 60 * 1000;
const MIN_SEGMENT_MS: i64 = 45 * 1000;
const TITLE_SETTLE_MS: i64 = 15 * 1000;
const TITLE_MAX: usize = 110;

const DAY_CUT_HOURS: i64 = 5;
const LEDGER_KEEP_DAYS: usize = 8;
const LEDGER_MAX_APPS: usize = 16;
const LEDGER_MIN_ACTIVE_MS: i64 = 5 * 60 * 1000;

const LOG_MAX_BYTES: u64 = 1024 * 1024;
const SCREENSHOT_MAX_W: f64 = 1280.0;
const SCREENSHOT_MAX_H: f64 = 800.0;
const OWN_APP_NAME: &str = "Fonix (this app)";

const PRIVATE_APPS: [&str; 8] = [
    "keepass", "keepassxc", "1password", "bitwarden", "lastpass", "dashlane", "nordpass", "enpass",
];
const PRIVATE_PHRASES: [&str; 4] = ["inprivate", "incognito", "private browsing", "private window"];
const CALL_APPS: [&str; 14] = [
    "zoom", "teams", "webex", "skype", "slack", "discord", "whatsapp", "telegram", "signal", "viber",
    "facetime", "chrome", "msedge", "firefox",
];
const CALL_APPS_MORE: [&str; 5] = ["brave", "opera", "vivaldi", "comet", "outlook"];

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

// ── time formatting (local time, no chrono) ─────────────────────────────────

fn t_ms() -> i64 {
    util::now_ms_i64()
}

fn pad2(n: i64) -> String {
    if n < 10 {
        format!("0{n}")
    } else {
        n.to_string()
    }
}

fn civil_from_days(z0: i64) -> (i64, i64, i64) {
    let z = z0 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(windows)]
fn local_offset_minutes() -> i64 {
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SystemTime {
        year: u16,
        month: u16,
        dow: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        ms: u16,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct TimeZoneInformation {
        bias: i32,
        standard_name: [u16; 32],
        standard_date: SystemTime,
        standard_bias: i32,
        daylight_name: [u16; 32],
        daylight_date: SystemTime,
        daylight_bias: i32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetTimeZoneInformation(info: *mut TimeZoneInformation) -> u32;
    }
    unsafe {
        let mut info: TimeZoneInformation = std::mem::zeroed();
        let id = GetTimeZoneInformation(&mut info);
        let minutes = match id {
            2 => info.bias + info.daylight_bias,
            1 => info.bias + info.standard_bias,
            _ => info.bias,
        };
        minutes as i64
    }
}

#[cfg(not(windows))]
fn local_offset_minutes() -> i64 {
    0
}

/// (year, month, day, hour, minute, second, weekday 0=Sun).
fn local_parts(ms: i64) -> (i64, i64, i64, i64, i64, i64, usize) {
    let local = ms - local_offset_minutes() * 60_000;
    let days = local.div_euclid(86_400_000);
    let rem = local.rem_euclid(86_400_000);
    let (y, m, d) = civil_from_days(days);
    let weekday = (days + 4).rem_euclid(7) as usize;
    (y, m, d, rem / 3_600_000, (rem % 3_600_000) / 60_000, (rem % 60_000) / 1000, weekday)
}

fn clock(ms: i64) -> String {
    let (_, _, _, h, min, _, _) = local_parts(ms);
    format!("{}:{}", pad2(h), pad2(min))
}

/// A "day" runs 05:00 → 05:00, so 3 a.m. still belongs to last night.
fn day_key(ms: i64) -> String {
    let (y, m, d, _, _, _, _) = local_parts(ms - DAY_CUT_HOURS * 3_600_000);
    format!("{}-{}-{}", y, pad2(m), pad2(d))
}

fn human_minutes(ms: i64) -> String {
    let mins = (ms as f64 / 60_000.0).round() as i64;
    if mins < 1 {
        return "<1m".into();
    }
    if mins < 60 {
        return format!("{mins}m");
    }
    let h = mins / 60;
    let m = mins % 60;
    if m != 0 {
        format!("{h}h {m}m")
    } else {
        format!("{h}h")
    }
}

// ── timeline (awareness-timeline.js) ─────────────────────────────────────────

#[derive(Clone)]
struct Entry {
    t: i64,
    kind: String,
    app: String,
    title: String,
    private: bool,
    mins: i64,
}

impl Entry {
    fn plain(t: i64, kind: &str) -> Entry {
        Entry { t, kind: kind.to_string(), app: String::new(), title: String::new(), private: false, mins: 0 }
    }

    fn with_mins(t: i64, kind: &str, mins: i64) -> Entry {
        Entry { mins, ..Entry::plain(t, kind) }
    }

    fn for_app(t: i64, app: &str, title: &str, private: bool) -> Entry {
        Entry {
            t,
            kind: "app".into(),
            app: app.to_string(),
            title: title.to_string(),
            private,
            mins: 0,
        }
    }

    fn from_json(raw: &Value) -> Option<Entry> {
        let obj = raw.as_object()?;
        let t = obj.get("t")?.as_f64()?;
        if !t.is_finite() {
            return None;
        }
        let kind = obj.get("kind")?.as_str()?.to_string();
        Some(Entry {
            t: t as i64,
            kind,
            app: obj.get("app").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            title: obj.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            private: obj.get("private").and_then(|v| v.as_bool()).unwrap_or(false),
            mins: obj.get("mins").and_then(|v| v.as_f64()).unwrap_or(0.0) as i64,
        })
    }

    fn to_json(&self) -> Value {
        match self.kind.as_str() {
            "app" => json!({
                "t": self.t,
                "kind": self.kind,
                "app": self.app,
                "title": self.title,
                "private": self.private,
            }),
            "back" | "wake" => json!({ "t": self.t, "kind": self.kind, "mins": self.mins }),
            _ => json!({ "t": self.t, "kind": self.kind }),
        }
    }
}

struct Timeline {
    entries: Vec<Entry>,
}

impl Timeline {
    fn new() -> Timeline {
        Timeline { entries: Vec::new() }
    }

    fn load(&mut self, raw: Option<&Value>, now: i64) {
        let mut list: Vec<Entry> = match raw.and_then(|v| v.as_array()) {
            Some(items) => items.iter().filter_map(Entry::from_json).collect(),
            None => Vec::new(),
        };
        list.retain(|e| now - e.t < KEEP_MS && e.t <= now);
        list.sort_by_key(|e| e.t);
        if list.len() > MAX_ENTRIES {
            list.drain(..list.len() - MAX_ENTRIES);
        }
        self.entries = list;
    }

    fn to_json(&self) -> Value {
        Value::Array(self.entries.iter().map(Entry::to_json).collect())
    }

    fn add(&mut self, entry: Entry) {
        let mut at = self.entries.len();
        while at > 0 && self.entries[at - 1].t > entry.t {
            at -= 1;
        }
        self.entries.insert(at, entry);
        if self.entries.len() > MAX_ENTRIES {
            let drop = self.entries.len() - MAX_ENTRIES;
            self.entries.drain(..drop);
        }
    }

    /// A window came to the front. `true` = the diary changed.
    fn note_focus(&mut self, app: &str, title: &str, private: bool, t: i64) -> bool {
        if let Some(last) = self.entries.last_mut() {
            if last.kind == "app" && last.app == app {
                if last.title == title {
                    return false;
                }
                if t - last.t < TITLE_SETTLE_MS {
                    last.title = title.to_string();
                    last.private = private;
                    return true;
                }
            }
        }
        self.add(Entry::for_app(t, app, title, private));
        true
    }

    fn prune(&mut self, now: i64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| now - e.t < KEEP_MS);
        before != self.entries.len()
    }

    /// The diary in a handful of lines for the model to read.
    fn digest(&self, now: i64) -> Vec<String> {
        const SINCE_MS: i64 = 12 * 60 * 60 * 1000;
        const MAX_LINES: usize = 14;

        enum Row {
            App { start: i64, end: i64, app: String, titles: Vec<(String, i64)>, current: bool },
            Event { kind: String, t: i64, mins: i64 },
        }

        fn add_title(titles: &mut Vec<(String, i64)>, title: &str, ms: i64) {
            if let Some(found) = titles.iter_mut().find(|(t, _)| t == title) {
                found.1 += ms;
            } else {
                titles.push((title.to_string(), ms));
            }
        }

        fn close_seg(
            start: i64,
            end: i64,
            app: String,
            titles: Vec<(String, i64)>,
            rows: &mut Vec<Row>,
        ) {
            let dur = (end - start).max(0);
            if dur >= MIN_SEGMENT_MS {
                rows.push(Row::App { start, end, app, titles, current: false });
            }
        }

        let from = now - SINCE_MS;
        let list: Vec<&Entry> = self.entries.iter().filter(|e| e.t >= from).collect();
        let mut rows: Vec<Row> = Vec::new();
        let mut seg: Option<(i64, String, Vec<(String, i64)>)> = None;

        for i in 0..list.len() {
            let e = list[i];
            let next_t = list.get(i + 1).map(|n| n.t).unwrap_or(now);
            if e.kind == "app" {
                let mut same = false;
                if let Some((_, app, titles)) = seg.as_mut() {
                    if *app == e.app {
                        if !e.title.is_empty() {
                            add_title(titles, &e.title, next_t - e.t);
                        }
                        same = true;
                    }
                }
                if same {
                    continue;
                }
                if let Some((start, app, titles)) = seg.take() {
                    close_seg(start, e.t, app, titles, &mut rows);
                }
                let mut titles = Vec::new();
                if !e.title.is_empty() {
                    add_title(&mut titles, &e.title, next_t - e.t);
                }
                seg = Some((e.t, e.app.clone(), titles));
                continue;
            }
            if let Some((start, app, titles)) = seg.take() {
                close_seg(start, e.t, app, titles, &mut rows);
            }
            rows.push(Row::Event { kind: e.kind.clone(), t: e.t, mins: e.mins });
        }
        // The window in front right now always gets a line.
        if let Some((start, app, titles)) = seg.take() {
            rows.push(Row::App { start, end: now, app, titles, current: true });
        }

        let mut lines: Vec<String> = Vec::new();
        for row in rows {
            match row {
                Row::App { start, end, app, titles, current } => {
                    let mut sorted = titles;
                    sorted.sort_by(|a, b| b.1.cmp(&a.1));
                    let top: Vec<String> = sorted
                        .iter()
                        .take(2)
                        .map(|(title, _)| format!("\"{title}\""))
                        .collect();
                    let span = if current {
                        format!("{}–now", clock(start))
                    } else {
                        format!("{}–{}", clock(start), clock(end))
                    };
                    let tail = if top.is_empty() { String::new() } else { format!(" — {}", top.join("; ")) };
                    lines.push(format!("{} ({}) {}{}", span, human_minutes(end - start), app, tail));
                }
                Row::Event { kind, t, mins } => match kind.as_str() {
                    "away" => lines.push(format!("{} stepped away from the computer", clock(t))),
                    "back" => {
                        let after = if mins > 0 {
                            format!(" after {}", human_minutes(mins * 60_000))
                        } else {
                            String::new()
                        };
                        lines.push(format!("{} came back{}", clock(t), after));
                    }
                    "lock" => lines.push(format!("{} locked the computer", clock(t))),
                    "unlock" => lines.push(format!("{} unlocked the computer", clock(t))),
                    "sleep" => lines.push(format!("{} computer went to sleep", clock(t))),
                    "wake" => {
                        let after = if mins > 0 {
                            format!(" after {}", human_minutes(mins * 60_000))
                        } else {
                            String::new()
                        };
                        lines.push(format!("{} computer woke up{}", clock(t), after));
                    }
                    "start" => lines.push(format!("{} Fonix was opened", clock(t))),
                    _ => {}
                },
            }
        }

        if lines.len() <= MAX_LINES {
            return lines;
        }
        let dropped = lines.len() - (MAX_LINES - 1);
        let mut out = vec![format!("(earlier today: {dropped} more entries, not shown)")];
        out.extend(lines.drain(dropped..));
        out
    }
}

// ── day ledger (awareness-timeline.js DayLedger) ─────────────────────────────

#[derive(Clone)]
struct Day {
    first: i64,
    last: i64,
    active_ms: i64,
    apps: BTreeMap<String, i64>,
}

struct DayLedger {
    days: BTreeMap<String, Day>,
}

fn finite(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Number(n)) => n.as_f64().filter(|f| f.is_finite()),
        _ => None,
    }
}

fn is_day_key(key: &str) -> bool {
    let b = key.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[..4].iter().all(|c| c.is_ascii_digit())
        && b[5..7].iter().all(|c| c.is_ascii_digit())
        && b[8..10].iter().all(|c| c.is_ascii_digit())
}

impl DayLedger {
    fn new() -> DayLedger {
        DayLedger { days: BTreeMap::new() }
    }

    fn load(&mut self, raw: Option<&Value>, now: i64) {
        self.days.clear();
        let Some(obj) = raw.and_then(|v| v.as_object()) else { return };
        for (key, value) in obj {
            if !is_day_key(key) {
                continue;
            }
            let Some(day) = value.as_object() else { continue };
            let (Some(first), Some(last), Some(active)) = (
                finite(day.get("first")),
                finite(day.get("last")),
                finite(day.get("activeMs")),
            ) else {
                continue;
            };
            if first > now as f64 {
                continue;
            }
            let mut apps: BTreeMap<String, i64> = BTreeMap::new();
            if let Some(map) = day.get("apps").and_then(|v| v.as_object()) {
                for (name, ms) in map {
                    if let Some(ms) = finite(Some(ms)).filter(|m| *m > 0.0) {
                        let name: String = name.chars().take(60).collect();
                        apps.insert(name, ms as i64);
                    }
                }
            }
            self.days.insert(
                key.clone(),
                Day {
                    first: first as i64,
                    last: (last as i64).min(now),
                    active_ms: (active as i64).max(0),
                    apps,
                },
            );
        }
        self.prune();
    }

    fn to_json(&self) -> Value {
        let mut out = serde_json::Map::new();
        for (key, day) in &self.days {
            let mut apps = serde_json::Map::new();
            for (name, ms) in &day.apps {
                apps.insert(name.clone(), json!(ms));
            }
            out.insert(
                key.clone(),
                json!({
                    "first": day.first,
                    "last": day.last,
                    "activeMs": day.active_ms,
                    "apps": Value::Object(apps),
                }),
            );
        }
        Value::Object(out)
    }

    fn note(&mut self, t: i64, app: &str, delta_ms: i64) {
        if delta_ms <= 0 {
            return;
        }
        let key = day_key(t);
        let mut created = false;
        if !self.days.contains_key(&key) {
            self.days.insert(
                key.clone(),
                Day { first: t - delta_ms, last: t, active_ms: 0, apps: BTreeMap::new() },
            );
            created = true;
        }
        if let Some(day) = self.days.get_mut(&key) {
            day.last = day.last.max(t);
            day.active_ms += delta_ms;
            if !app.is_empty() {
                *day.apps.entry(app.to_string()).or_insert(0) += delta_ms;
                if day.apps.len() > LEDGER_MAX_APPS {
                    if let Some(smallest) =
                        day.apps.iter().min_by_key(|(_, ms)| **ms).map(|(k, _)| k.clone())
                    {
                        day.apps.remove(&smallest);
                    }
                }
            }
        }
        if created {
            self.prune();
        }
    }

    fn prune(&mut self) {
        while self.days.len() > LEDGER_KEEP_DAYS {
            let Some(oldest) = self.days.keys().next().cloned() else { break };
            self.days.remove(&oldest);
        }
    }

    /// Today so far: how long at the computer, and when the day started.
    fn today(&self, now: i64) -> Value {
        match self.days.get(&day_key(now)) {
            Some(day) => json!({
                "activeMinutes": (day.active_ms as f64 / 60_000.0).round() as i64,
                "firstSeenAt": day.first,
            }),
            None => Value::Null,
        }
    }

    fn top_apps(&self, now: i64, max: usize) -> Vec<Value> {
        let Some(day) = self.days.get(&day_key(now)) else { return Vec::new() };
        let mut list: Vec<(&String, i64)> = day
            .apps
            .iter()
            .filter(|(name, ms)| {
                !name.is_empty() && name.as_str() != "Fonix" && name.as_str() != "Stonic" && **ms >= 5 * 60 * 1000
            })
            .map(|(name, ms)| (name, *ms))
            .collect();
        list.sort_by(|a, b| b.1.cmp(&a.1));
        list.into_iter()
            .take(max)
            .map(|(name, ms)| json!({ "name": name, "minutes": (ms as f64 / 60_000.0).round() as i64 }))
            .collect()
    }

    /// Previous days, newest first — for the model.
    fn lines(&self, now: i64) -> Vec<String> {
        let today = day_key(now);
        let yesterday = day_key(now - 24 * 60 * 60 * 1000);
        let mut keys: Vec<&String> = self
            .days
            .iter()
            .filter(|(key, day)| key.as_str() < today.as_str() && day.active_ms >= LEDGER_MIN_ACTIVE_MS)
            .map(|(key, _)| key)
            .collect();
        keys.sort();
        keys.reverse();
        keys.into_iter()
            .take(3)
            .filter_map(|key| {
                let day = self.days.get(key)?;
                let parts: Vec<i64> = key.split('-').filter_map(|p| p.parse::<i64>().ok()).collect();
                if parts.len() != 3 {
                    return None;
                }
                let (y, m, d) = (parts[0], parts[1], parts[2]);
                let weekday = WEEKDAYS[((days_from_civil(y, m, d)) + 4).rem_euclid(7) as usize];
                let label = if *key == yesterday {
                    format!("Yesterday ({weekday})")
                } else {
                    let month = MONTHS.get((m - 1).max(0) as usize).copied().unwrap_or("");
                    format!("{weekday} {d} {month}")
                };
                let mut apps: Vec<(&String, i64)> = day.apps.iter().map(|(n, ms)| (n, *ms)).collect();
                apps.sort_by(|a, b| b.1.cmp(&a.1));
                let names: Vec<String> = apps.iter().take(3).map(|(n, _)| (*n).clone()).collect();
                let mostly = if names.is_empty() {
                    String::new()
                } else {
                    format!(" — mostly {}", names.join(", "))
                };
                Some(format!(
                    "{label}: at the computer {}–{}, about {} of it active{}.",
                    clock(day.first),
                    clock(day.last),
                    human_minutes(day.active_ms),
                    mostly
                ))
            })
            .collect()
    }
}

// ── focus / privacy ──────────────────────────────────────────────────────────

fn is_private_title(title: &str, lower: &str) -> bool {
    let _ = title;
    let boundary = |c: Option<char>| c.map(|c| !(c.is_alphanumeric() || c == '_')).unwrap_or(true);
    for phrase in PRIVATE_PHRASES {
        let mut start = 0usize;
        while start <= lower.len() {
            let Some(pos) = lower[start..].find(phrase) else { break };
            let at = start + pos;
            let before = lower[..at].chars().last();
            let after = lower[at + phrase.len()..].chars().next();
            if boundary(before) && boundary(after) {
                return true;
            }
            start = at + phrase.len();
        }
    }
    false
}

/// Window name/title cleaned; private windows keep neither title nor app.
fn sanitize_focus(raw_app: &str, raw_title: &str) -> (String, String, bool) {
    let trimmed = raw_app.trim();
    let mut app = trimmed.to_string();
    if app.len() >= 4 && app[app.len() - 4..].eq_ignore_ascii_case(".exe") {
        app.truncate(app.len() - 4);
    }
    let app: String = app.chars().take(60).collect();
    let title = raw_title.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower_app = app.to_ascii_lowercase();
    let private = is_private_title(&title, &title.to_lowercase())
        || PRIVATE_APPS.contains(&lower_app.as_str());
    if private {
        let app = if app.is_empty() { "unknown".to_string() } else { app };
        return (app, "(private)".to_string(), true);
    }
    let title = if title.chars().count() > TITLE_MAX {
        let cut: String = title.chars().take(TITLE_MAX).collect();
        format!("{}…", cut.trim_end())
    } else {
        title
    };
    (if app.is_empty() { "unknown".to_string() } else { app }, title, false)
}

fn is_call_app(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    CALL_APPS.iter().chain(CALL_APPS_MORE.iter()).any(|a| lower.contains(a))
}

fn own_exe_name() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()))
        .unwrap_or_else(|| "fonix.exe".into())
}

fn strip_suffix_hash(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    if let Some(pos) = name.rfind('_') {
        let tail = &bytes[pos + 1..];
        if tail.len() >= 10 && tail.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()) {
            return name[..pos].to_string();
        }
    }
    name.to_string()
}

/// The one app in the mic list that really is a call (messengers, meetings,
/// browsers) — never our own app.
fn pick_caller(list: &str) -> Option<String> {
    let own = own_exe_name();
    let mut found: Option<String> = None;
    for raw in list.split('|') {
        let name = raw.trim();
        if name.is_empty() {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if lower == own || lower.contains("stonic") || lower.contains("fonix") {
            continue;
        }
        if is_call_app(name) {
            found = Some(name.to_string());
            break;
        }
    }
    found.map(|name| {
        let name = if name.len() >= 4 && name[name.len() - 4..].eq_ignore_ascii_case(".exe") {
            name[..name.len() - 4].to_string()
        } else {
            name
        };
        strip_suffix_hash(&name)
    })
}

// ── Windows sensors ──────────────────────────────────────────────────────────

#[cfg(windows)]
mod win {
    #[repr(C)]
    pub struct LastInputInfo {
        pub cb_size: u32,
        pub time: u32,
    }

    #[repr(C)]
    pub struct PowerStatus {
        pub ac_line: u8,
        pub battery_flag: u8,
        pub battery_percent: u8,
        pub reserved: u8,
        pub battery_life: u32,
        pub battery_full: u32,
    }

    #[link(name = "user32")]
    extern "system" {
        pub fn GetForegroundWindow() -> isize;
        pub fn GetWindowTextW(hwnd: isize, text: *mut u16, max: i32) -> i32;
        pub fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
        pub fn OpenInputDesktop(flags: u32, inherit: i32, access: u32) -> isize;
        pub fn CloseDesktop(handle: isize) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        pub fn GetTickCount() -> u32;
        pub fn GetLastInputInfo(info: *mut LastInputInfo) -> i32;
        pub fn GetSystemPowerStatus(status: *mut PowerStatus) -> i32;
        pub fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        pub fn CloseHandle(handle: isize) -> i32;
        pub fn QueryFullProcessImageNameW(process: isize, flags: u32, name: *mut u16, size: *mut u32) -> i32;
    }

    #[link(name = "powrprof")]
    extern "system" {
        pub fn CallNtPowerInformation(
            level: i32,
            input: *mut u8,
            input_len: u32,
            output: *mut u32,
            output_len: u32,
        ) -> u32;
    }

    #[link(name = "advapi32")]
    extern "system" {
        pub fn RegOpenKeyExW(key: isize, sub: *const u16, options: u32, rights: u32, out: *mut isize) -> i32;
        pub fn RegEnumKeyExW(
            key: isize,
            index: u32,
            name: *mut u16,
            name_len: *mut u32,
            reserved: *mut u32,
            class: *mut u16,
            class_len: *mut u32,
            last_write: *mut u8,
        ) -> i32;
        pub fn RegQueryValueExW(
            key: isize,
            name: *const u16,
            reserved: *mut u32,
            value_type: *mut u32,
            data: *mut u8,
            len: *mut u32,
        ) -> i32;
        pub fn RegCloseKey(key: isize) -> i32;
    }
}

fn idle_seconds() -> i64 {
    #[cfg(windows)]
    unsafe {
        let mut info = win::LastInputInfo {
            cb_size: std::mem::size_of::<win::LastInputInfo>() as u32,
            time: 0,
        };
        if win::GetLastInputInfo(&mut info) == 0 {
            return 0;
        }
        let now = win::GetTickCount();
        (now.wrapping_sub(info.time) / 1000) as i64
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// Windows IsLocked: the input desktop is not ours any more.
fn desktop_locked() -> bool {
    #[cfg(windows)]
    unsafe {
        const DESKTOP_SWITCHDESKTOP: u32 = 0x0100;
        let handle = win::OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP);
        if handle == 0 {
            return true;
        }
        win::CloseDesktop(handle);
        false
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn on_battery() -> bool {
    #[cfg(windows)]
    unsafe {
        let mut status: win::PowerStatus = std::mem::zeroed();
        if win::GetSystemPowerStatus(&mut status) == 0 {
            return false;
        }
        status.ac_line == 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Some app is keeping the screen awake (video, call, presentation).
fn screen_kept_awake() -> bool {
    #[cfg(windows)]
    unsafe {
        const SYSTEM_EXECUTION_STATE: i32 = 16;
        const DISPLAY_REQUIRED: u32 = 2;
        let mut state: u32 = 0;
        if win::CallNtPowerInformation(
            SYSTEM_EXECUTION_STATE,
            std::ptr::null_mut(),
            0,
            &mut state,
            4,
        ) != 0
        {
            return false;
        }
        state & DISPLAY_REQUIRED != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn process_name(pid: u32) -> String {
    #[cfg(windows)]
    unsafe {
        if pid == 0 {
            return String::new();
        }
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        let handle = win::OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle == 0 {
            return String::new();
        }
        let mut buffer = [0u16; 1024];
        let mut size = buffer.len() as u32;
        let ok = win::QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size);
        win::CloseHandle(handle);
        if ok == 0 || size == 0 {
            return String::new();
        }
        let path = String::from_utf16_lossy(&buffer[..(size as usize).min(buffer.len())]);
        let base = path.rsplit(|c| c == '\\' || c == '/').next().unwrap_or("");
        let base = if base.len() >= 4 && base[base.len() - 4..].eq_ignore_ascii_case(".exe") {
            &base[..base.len() - 4]
        } else {
            base
        };
        base.to_string()
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        String::new()
    }
}

/// (app name, title, pid) of the window in front.
fn foreground() -> (String, String, u32) {
    #[cfg(windows)]
    unsafe {
        let hwnd = win::GetForegroundWindow();
        if hwnd == 0 {
            return (String::new(), String::new(), 0);
        }
        let mut buffer = [0u16; 512];
        let len = win::GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32);
        let title = if len > 0 {
            String::from_utf16_lossy(&buffer[..(len as usize).min(buffer.len())])
        } else {
            String::new()
        };
        let mut pid = 0u32;
        win::GetWindowThreadProcessId(hwnd, &mut pid);
        let name = process_name(pid);
        (name, title, pid)
    }
    #[cfg(not(windows))]
    {
        (String::new(), String::new(), 0)
    }
}

// Registry: `LastUsedTimeStop == 0` means the app is using the mic right now.
#[cfg(windows)]
fn reg_open(parent: isize, name: &str) -> Option<isize> {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mut out: isize = 0;
        if win::RegOpenKeyExW(parent, wide.as_ptr(), 0, 0x20019 /* READ */, &mut out) == 0 && out != 0 {
            Some(out)
        } else {
            None
        }
    }
}

#[cfg(windows)]
fn reg_last_used_stop(key: isize) -> Option<u64> {
    let name: Vec<u16> = "LastUsedTimeStop".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mut kind: u32 = 0;
        let mut data = [0u8; 8];
        let mut len: u32 = data.len() as u32;
        if win::RegQueryValueExW(key, name.as_ptr(), std::ptr::null_mut(), &mut kind, data.as_mut_ptr(), &mut len) != 0
        {
            return None;
        }
        if len < 8 {
            return None;
        }
        Some(u64::from_le_bytes(data))
    }
}

#[cfg(windows)]
fn collect_busy(root: isize, non_packaged: bool, out: &mut Vec<String>) {
    const HKEY_CURRENT_USER: isize = -2_147_483_647; // 0x80000001, sign-extended
    let _ = HKEY_CURRENT_USER;
    let mut index = 0u32;
    loop {
        let mut name = [0u16; 512];
        let mut len = name.len() as u32;
        let mut last_write = [0u8; 8];
        let rc = unsafe {
            win::RegEnumKeyExW(
                root,
                index,
                name.as_mut_ptr(),
                &mut len,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                last_write.as_mut_ptr(),
            )
        };
        if rc != 0 {
            break;
        }
        index += 1;
        let sub = String::from_utf16_lossy(&name[..(len as usize).min(name.len())]);
        if !non_packaged && sub == "NonPackaged" {
            continue;
        }
        let Some(key) = reg_open(root, &sub) else { continue };
        let stop = reg_last_used_stop(key);
        unsafe { win::RegCloseKey(key) };
        if stop != Some(0) {
            continue;
        }
        if non_packaged {
            if let Some(pos) = sub.rfind('#') {
                out.push(sub[pos + 1..].to_string());
            } else {
                out.push(sub);
            }
        } else {
            out.push(sub);
        }
    }
}

fn mic_users() -> String {
    #[cfg(windows)]
    unsafe {
        const HKEY_CURRENT_USER: isize = -2_147_483_647;
        let path = "Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\microphone";
        let Some(root) = reg_open(HKEY_CURRENT_USER, path) else { return String::new() };
        let mut busy: Vec<String> = Vec::new();
        collect_busy(root, false, &mut busy);
        if let Some(non_packaged) = reg_open(root, "NonPackaged") {
            collect_busy(non_packaged, true, &mut busy);
            win::RegCloseKey(non_packaged);
        }
        win::RegCloseKey(root);
        busy.join("|")
    }
    #[cfg(not(windows))]
    {
        String::new()
    }
}

// ── manager state ────────────────────────────────────────────────────────────

struct Focus {
    app: String,
    title: String,
    private: bool,
    own: bool,
    since: i64,
}

struct Manager {
    running: bool,
    dir: PathBuf,
    diary: PathBuf,
    timeline: Timeline,
    ledger: DayLedger,
    boot_at: i64,
    start_logged: bool,
    active_since: i64,
    away: bool,
    away_since: i64,
    locked: bool,
    suspended_at: i64,
    focus: Option<Focus>,
    mic_in_call: Option<String>,
    screen_awake: bool,
    idle_ticks: i64,
    idle_awake_ticks: i64,
    last_poll_at: i64,
    last_focus_at: i64,
    last_tick_at: i64,
    last_save_at: i64,
    ledger_saved_at: i64,
    prev_loop_at: i64,
    dirty: bool,
    stop: Option<Arc<AtomicBool>>,
    thread: Option<JoinHandle<()>>,
}

impl Manager {
    fn new() -> Manager {
        let dir = util::user_data().join("awareness");
        let diary = dir.join("diary.json");
        let now = t_ms();
        Manager {
            running: false,
            dir,
            diary,
            timeline: Timeline::new(),
            ledger: DayLedger::new(),
            boot_at: now,
            start_logged: false,
            active_since: now,
            away: false,
            away_since: 0,
            locked: false,
            suspended_at: 0,
            focus: None,
            mic_in_call: None,
            screen_awake: false,
            idle_ticks: 0,
            idle_awake_ticks: 0,
            last_poll_at: now,
            last_focus_at: 0,
            last_tick_at: now,
            last_save_at: 0,
            ledger_saved_at: now,
            prev_loop_at: now,
            dirty: false,
            stop: None,
            thread: None,
        }
    }
}

fn state() -> &'static Mutex<Manager> {
    static STATE: OnceLock<Mutex<Manager>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(Manager::new()))
}

fn lock_state() -> MutexGuard<'static, Manager> {
    match state().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn watching(m: &Manager, idle: i64) -> bool {
    m.screen_awake && idle >= WATCH_AFTER_S && idle < WATCH_MAX_IDLE_S
}

fn watched_while_idle(m: &Manager) -> bool {
    m.idle_ticks > 0 && (m.idle_awake_ticks as f64 / m.idle_ticks as f64) >= WATCHED_SHARE
}

fn focus_app_name(m: &Manager) -> String {
    match &m.focus {
        Some(f) if f.own => "Fonix".to_string(),
        Some(f) => f.app.clone(),
        None => String::new(),
    }
}

fn save(m: &mut Manager) {
    if !m.dirty {
        return;
    }
    let _ = std::fs::create_dir_all(&m.dir);
    let payload = json!({
        "savedAt": t_ms(),
        "entries": m.timeline.to_json(),
        "days": m.ledger.to_json(),
    });
    if util::json_write(&m.diary, &payload) {
        m.dirty = false;
        m.last_save_at = t_ms();
    }
}

fn come_back(m: &mut Manager, now: i64, kind: &str, events: &mut Vec<Value>) {
    let away_ms = if m.away_since != 0 { (now - m.away_since).max(0) } else { 0 };
    let mins = (away_ms as f64 / 60_000.0).round() as i64;
    let watched = watched_while_idle(m);
    m.away = false;
    m.away_since = 0;
    m.idle_ticks = 0;
    m.idle_awake_ticks = 0;
    m.timeline.add(Entry::with_mins(now, "back", mins));
    if away_ms >= LONG_AWAY_MS {
        m.active_since = now;
    }
    m.dirty = true;
    events.push(json!({ "type": kind, "awayMinutes": mins, "watched": watched }));
}

fn on_focus(m: &mut Manager, now: i64, events: &mut Vec<Value>) {
    let (raw_app, raw_title, pid) = foreground();
    let own = pid != 0 && pid == std::process::id();
    let (app, title, private) = if own {
        (OWN_APP_NAME.to_string(), String::new(), false)
    } else {
        sanitize_focus(&raw_app, &raw_title)
    };
    let same_app = m.focus.as_ref().map(|f| f.app == app).unwrap_or(false);
    let changed = !same_app || m.focus.as_ref().map(|f| f.title != title).unwrap_or(true);
    let since = match &m.focus {
        Some(f) if same_app => f.since,
        _ => now,
    };
    m.focus = Some(Focus { app: app.clone(), title: title.clone(), private, own, since });
    if m.timeline.note_focus(&app, &title, private, now) {
        m.dirty = true;
    }
    if changed {
        events.push(json!({ "type": "focus", "own": own, "appChanged": !same_app }));
    }
}

fn tick_payload(m: &Manager, now: i64) -> Value {
    let idle = idle_seconds();
    json!({
        "type": "tick",
        "idleSeconds": idle,
        "away": m.away,
        "locked": m.locked,
        "watching": watching(m, idle),
        "micInCallBy": m.mic_in_call,
        "screenAwake": m.screen_awake,
        "stretchMinutes": ((now - m.active_since) / 60_000).max(0),
    })
}

fn poll(m: &mut Manager, now: i64, events: &mut Vec<Value>) {
    let idle = idle_seconds();
    let delta = (now - m.last_poll_at).clamp(0, 3 * POLL_MS);
    m.last_poll_at = now;

    // Sensors the old PowerShell watcher reported alongside the window name.
    m.screen_awake = screen_kept_awake();
    let mic_list = mic_users();
    m.mic_in_call = pick_caller(&mic_list);

    let locked = desktop_locked();
    if locked != m.locked {
        m.locked = locked;
        if locked {
            m.timeline.add(Entry::plain(now, "lock"));
            m.dirty = true;
        } else {
            m.timeline.add(Entry::plain(now, "unlock"));
            if m.away {
                come_back(m, now, "unlock", events);
            } else {
                events.push(json!({ "type": "unlock", "awayMinutes": 0 }));
            }
            m.dirty = true;
        }
    }

    if idle >= AWAY_AFTER_S {
        m.idle_ticks += 1;
        if m.screen_awake {
            m.idle_awake_ticks += 1;
        }
    } else if !m.away {
        m.idle_ticks = 0;
        m.idle_awake_ticks = 0;
    }

    let is_watching = m.screen_awake && idle < WATCH_MAX_IDLE_S;
    if !m.away && idle >= AWAY_AFTER_S && !is_watching {
        m.away = true;
        // A video that just stopped was still being watched: absence started then.
        m.away_since = if watched_while_idle(m) { now } else { now - idle * 1000 };
        m.timeline.add(Entry::plain(m.away_since, "away"));
        m.dirty = true;
    } else if m.away && idle < 10 && !m.locked {
        come_back(m, now, "back", events);
    }

    if !m.locked && !m.away && (idle < AWAY_AFTER_S || is_watching) {
        let app = focus_app_name(m);
        m.ledger.note(now, &app, delta);
        if now - m.ledger_saved_at >= LEDGER_SAVE_MS {
            m.ledger_saved_at = now;
            m.dirty = true;
        }
    }
    if m.timeline.prune(now) {
        m.dirty = true;
    }
}

fn stamp(mut payload: Value) -> Value {
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("at".into(), json!(t_ms()));
    }
    payload
}

fn run_loop(app: AppHandle, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::SeqCst) {
        let mut events: Vec<Value> = Vec::new();
        {
            let mut guard = lock_state();
            let m = &mut *guard;
            if !m.running {
                break;
            }
            let now = t_ms();

            // A gap this big is the machine sleeping, not a slow loop.
            if m.prev_loop_at > 0 && now - m.prev_loop_at > SLEEP_GAP_MS {
                let slid = now - m.prev_loop_at;
                m.timeline.add(Entry::plain(m.prev_loop_at, "sleep"));
                let mins = (slid as f64 / 60_000.0).round() as i64;
                m.timeline.add(Entry::with_mins(now, "wake", mins));
                m.suspended_at = 0;
                if slid >= LONG_AWAY_MS {
                    m.active_since = now;
                }
                m.away = false;
                m.away_since = 0;
                m.idle_ticks = 0;
                m.idle_awake_ticks = 0;
                m.last_poll_at = now;
                m.dirty = true;
                events.push(json!({ "type": "wake", "awayMinutes": mins }));
            }
            m.prev_loop_at = now;

            if now - m.last_focus_at >= FOCUS_INTERVAL_MS {
                m.last_focus_at = now;
                on_focus(m, now, &mut events);
            }
            if now - m.last_poll_at >= POLL_MS {
                poll(m, now, &mut events);
            }
            if now - m.last_tick_at >= TICK_MS {
                m.last_tick_at = now;
                events.push(tick_payload(m, now));
            }
            if m.dirty && now - m.last_save_at >= SAVE_DEBOUNCE_MS {
                save(m);
            }
        }
        for event in events {
            util::emit(&app, "awareness:event", stamp(event));
        }
        std::thread::sleep(Duration::from_millis(LOOP_MS));
    }
}

fn start(app: &AppHandle) {
    let mut m = lock_state();
    if m.running {
        return;
    }
    let now = t_ms();
    m.running = true;

    // Diary from disk — first time, or a broken file: start empty.
    if let Ok(text) = std::fs::read_to_string(&m.diary) {
        if let Ok(saved) = serde_json::from_str::<Value>(&text) {
            m.timeline.load(saved.get("entries"), now);
            m.ledger.load(saved.get("days"), now);
        }
    }

    // One "opened" per process, even if the setting is toggled repeatedly.
    if !m.start_logged {
        m.start_logged = true;
        let boot_at = m.boot_at;
        m.timeline.add(Entry::plain(boot_at, "start"));
    }
    m.active_since = now;
    m.away = false;
    m.away_since = 0;
    m.last_poll_at = now;
    m.last_focus_at = 0;
    m.last_tick_at = now;
    m.prev_loop_at = now;
    m.idle_ticks = 0;
    m.idle_awake_ticks = 0;
    m.focus = None;
    m.mic_in_call = None;
    m.screen_awake = false;
    m.dirty = true;

    let stop = Arc::new(AtomicBool::new(false));
    let stop_for_thread = stop.clone();
    let app_for_thread = app.clone();
    m.stop = Some(stop);
    m.thread = Some(std::thread::spawn(move || run_loop(app_for_thread, stop_for_thread)));
}

fn stop() {
    // Signal and take the handle first, then join *without* the lock: the loop
    // needs that same lock to finish its current pass.
    let handle = {
        let mut m = lock_state();
        m.running = false;
        if let Some(stop) = m.stop.take() {
            stop.store(true, Ordering::SeqCst);
        }
        m.thread.take()
    };
    if let Some(handle) = handle {
        let _ = handle.join();
    }
    let mut m = lock_state();
    m.focus = None;
    m.mic_in_call = None;
    m.screen_awake = false;
    m.dirty = true;
    save(&mut m);
}

/// "Stop watching me" must also mean the old diary goes: 18 hours of grace so
/// a meeting-time toggle does not wipe the day.
fn drop_stale_diary() {
    let path = util::user_data().join("awareness").join("diary.json");
    let Ok(meta) = std::fs::metadata(&path) else { return };
    let Ok(modified) = meta.modified() else { return };
    let Ok(modified) = modified.duration_since(std::time::UNIX_EPOCH) else { return };
    let age = util::now_ms_i64() - modified.as_millis() as i64;
    if age >= KEEP_MS {
        let _ = std::fs::remove_file(&path);
    }
}

fn status() -> Value {
    let m = lock_state();
    json!({ "ok": true, "running": m.running, "focusWatcher": m.running })
}

fn snapshot() -> Value {
    let m = lock_state();
    let now = t_ms();
    let idle = idle_seconds();
    let active = match &m.focus {
        Some(f) => json!({
            "app": f.app,
            "title": f.title,
            "private": f.private,
            "own": f.own,
            "since": f.since,
        }),
        None => Value::Null,
    };
    let digest = if m.running { json!(m.timeline.digest(now)) } else { json!([]) };
    let today = if m.running { m.ledger.today(now) } else { Value::Null };
    let today_apps = if m.running { json!(m.ledger.top_apps(now, 3)) } else { json!([]) };
    let recent_days = if m.running { json!(m.ledger.lines(now)) } else { json!([]) };
    json!({
        "ok": true,
        "running": m.running,
        "now": now,
        "idleSeconds": idle,
        "away": m.away,
        "locked": m.locked,
        "watching": watching(&m, idle),
        "onBattery": on_battery(),
        "active": active,
        "micInCallBy": m.mic_in_call,
        "focusWatcher": m.running,
        "activeStretchMinutes": ((now - m.active_since) / 60_000).max(0),
        "appOpenMinutes": ((now - m.boot_at) / 60_000).max(0),
        "digest": digest,
        "today": today,
        "todayApps": today_apps,
        "recentDays": recent_days,
    })
}

fn configure(app: &AppHandle, args: &Value) -> Value {
    let enabled = args.get("enabled").and_then(|v| v.as_bool()) == Some(true);
    if enabled {
        start(app);
    } else {
        stop();
        drop_stale_diary();
    }
    status()
}

// ── screenshot (PowerShell + System.Drawing) ─────────────────────────────────

fn capture_script() -> String {
    format!(
        r#"$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
$p=[System.Windows.Forms.Cursor]::Position
$s=[System.Windows.Forms.Screen]::FromPoint($p)
$b=$s.Bounds
if ($b.Width -le 0 -or $b.Height -le 0) {{ exit 1 }}
$scale=[Math]::Min(1.0,[Math]::Min({max_w}/[double]$b.Width,{max_h}/[double]$b.Height))
$w=[int][Math]::Round($b.Width*$scale)
$h=[int][Math]::Round($b.Height*$scale)
if ($w -lt 1) {{ $w=1 }}
if ($h -lt 1) {{ $h=1 }}
$src=New-Object System.Drawing.Bitmap -ArgumentList $b.Width,$b.Height
$g=[System.Drawing.Graphics]::FromImage($src)
$g.CopyFromScreen($b.X,$b.Y,0,0,$src.Size)
$dst=New-Object System.Drawing.Bitmap -ArgumentList $w,$h
$g2=[System.Drawing.Graphics]::FromImage($dst)
$g2.InterpolationMode=[System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
$g2.DrawImage($src,0,0,$w,$h)
$codec=[System.Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object {{ $_.MimeType -eq 'image/jpeg' }}
$ep=New-Object System.Drawing.Imaging.EncoderParameters -ArgumentList 1
$ep.Param[0]=New-Object System.Drawing.Imaging.EncoderParameter -ArgumentList ([System.Drawing.Imaging.Encoder]::Quality,[long]62)
$tmp=[IO.Path]::Combine([IO.Path]::GetTempPath(),'fonix-shot-'+[Guid]::NewGuid().ToString('N')+'.jpg')
$dst.Save($tmp,$codec,$ep)
$bytes=[IO.File]::ReadAllBytes($tmp)
[IO.File]::Delete($tmp)
$g.Dispose(); $g2.Dispose(); $src.Dispose(); $dst.Dispose()
[Console]::Out.Write([Convert]::ToBase64String($bytes))"#,
        max_w = SCREENSHOT_MAX_W,
        max_h = SCREENSHOT_MAX_H
    )
}

fn base64_bytes(b64: &str) -> usize {
    let trimmed = b64.trim_end_matches('=');
    trimmed.len() / 4 * 3 + (trimmed.len() % 4) * 3 / 4
}

fn capture_screen() -> Value {
    {
        let m = lock_state();
        if !m.running {
            return json!({ "ok": false, "error": "awareness_off" });
        }
        if let Some(f) = &m.focus {
            if f.private {
                return json!({ "ok": false, "error": "private_window" });
            }
            if f.own {
                return json!({ "ok": false, "error": "stonic_window" });
            }
        }
        if m.locked {
            return json!({ "ok": false, "error": "locked" });
        }
    }
    let Some(raw) = util::powershell(&capture_script(), None, false) else {
        return json!({ "ok": false, "error": "capture_failed" });
    };
    let b64 = raw.trim().to_string();
    if b64.is_empty() || !b64.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/' || b == b'=') {
        return json!({ "ok": false, "error": "no_screen_source" });
    }
    // Awareness may have been switched off while the picture was being taken.
    if !lock_state().running {
        return json!({ "ok": false, "error": "awareness_off" });
    }
    json!({
        "ok": true,
        "dataUrl": format!("data:image/jpeg;base64,{b64}"),
        "bytes": base64_bytes(&b64),
    })
}

fn write_log(args: &Value) -> Value {
    let dir = util::user_data().join("awareness");
    if !util::ensure_dir(&dir) {
        return json!({ "ok": false, "error": "awareness_log_unavailable" });
    }
    let file = dir.join("awareness.log");
    if let Ok(meta) = std::fs::metadata(&file) {
        if meta.len() > LOG_MAX_BYTES {
            let old = dir.join("awareness.log.old");
            let _ = std::fs::remove_file(&old);
            let _ = std::fs::rename(&file, &old);
        }
    }
    let kind = args.get("type").and_then(|v| v.as_str()).unwrap_or("info");
    let message = args.get("message").and_then(|v| v.as_str()).unwrap_or("");
    let message: String = message.chars().take(300).collect();
    let mut extra = String::new();
    match args.get("details") {
        Some(Value::String(text)) => extra = text.clone(),
        Some(Value::Null) | None => {}
        Some(other) => extra = serde_json::to_string(other).unwrap_or_default(),
    }
    let extra = if extra.is_empty() {
        String::new()
    } else {
        let collapsed = extra.split_whitespace().collect::<Vec<_>>().join(" ");
        let cut: String = collapsed.chars().take(600).collect();
        format!(" | {cut}")
    };
    let line = format!("{} [{}] {}{}\n", util::now_iso(), kind, message, extra);
    match std::fs::OpenOptions::new().create(true).append(true).open(&file) {
        Ok(mut f) => {
            use std::io::Write;
            match f.write_all(line.as_bytes()) {
                Ok(()) => json!({ "ok": true }),
                Err(err) => json!({ "ok": false, "error": err.to_string() }),
            }
        }
        Err(err) => json!({ "ok": false, "error": err.to_string() }),
    }
}

// ── dispatch ─────────────────────────────────────────────────────────────────

pub async fn dispatch(
    app: &AppHandle,
    _window: &WebviewWindow,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    let value = match channel {
        "awareness:configure" => {
            let opts = args.first().cloned().unwrap_or(Value::Null);
            configure(app, &opts)
        }
        "awareness:snapshot" => snapshot(),
        "awareness:screenshot" => {
            // A screen grab is a PowerShell round trip: never on the async runtime.
            match tauri::async_runtime::spawn_blocking(capture_screen).await {
                Ok(value) => value,
                Err(_) => json!({ "ok": false, "error": "capture_failed" }),
            }
        }
        "awareness:log" => {
            let opts = args.first().cloned().unwrap_or(Value::Null);
            write_log(&opts)
        }
        _ => return None,
    };
    Some(Ok(value))
}

/// Stops the watcher and writes the diary. Wire this into quit so no thread and
/// no half-written diary outlive the app.
pub fn shutdown() {
    stop();
}
