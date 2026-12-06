//! Push-to-talk — the shortcut and the user's preference.
//!
//! Port of `Stonic/services/push-to-talk.js`, `push-to-talk-keys.js` and
//! `push-to-talk-gesture.js` (the mic, the conversation and both voices stay
//! in the renderer, `src/lib/ptt`).
//!
//! Preferences live in `%APPDATA%\Fonix_Gen1\push-to-talk.json`:
//!
//! ```json
//! { "v": 2, "mode": "conversation", "shortcut": null }
//! ```
//!
//! The Windows-wide shortcut is watched by one lazily started polling thread
//! (`GetAsyncKeyState`), which turns key-down/key-up into the same four
//! gestures the Electron helper produced from `RegisterHotKey` auto-repeat:
//! `press`, `hold`, `tap`, `release` on `ptt:event`.
//!
//! Face Lock wins: while it holds the app shut only `release` is delivered, so
//! a held key cannot make the app listen behind the lock.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{json, Value};
use tauri::{AppHandle, WebviewWindow};

use crate::{facelock, util};

const PREFS_VERSION: i64 = 2;
const MODES: [&str; 2] = ["conversation", "ptt"];

/// First repeat of a held key may arrive a little late; same margin as JS.
const FIRST_REPEAT_MARGIN_MS: u64 = 220;
const POLL_MS: u64 = 15;

const MSG_BAD_KEY: &str = "That key can’t be used as a shortcut. Try the key below Esc, or Ctrl + Space.";
const MSG_NEEDS_MODIFIER: &str = "Add Ctrl or Alt to this key, so normal typing keeps working.";
const MSG_NEEDS_TWO: &str = "Use two keys with this one (for example Ctrl + Alt + K), so your usual shortcuts keep working.";
const MSG_BLOCKED: &str = "Windows uses this shortcut. Pick a different one.";

const MOD_ORDER: [&str; 4] = ["ctrl", "alt", "shift", "win"];
const MOD_LABEL: [&str; 4] = ["Ctrl", "Alt", "Shift", "Win"];

#[derive(Clone, Copy, PartialEq)]
enum KeyKind {
    /// Works alone (F-keys, Pause, Scroll Lock, Insert, Backquote).
    Solo,
    /// Navigation keys need at least one strong modifier.
    Nav,
    /// Typing keys need two modifiers so Ctrl+C / Alt+F stay alive.
    Type,
}

struct KeyDef {
    vk: u32,
    label: String,
    kind: KeyKind,
    /// Key *position* for layouts where the vk differs (only Backquote here).
    scan: u32,
}

/// `code` → virtual key + label + rules (push-to-talk-keys.js KEYS).
fn keys() -> &'static HashMap<String, KeyDef> {
    static K: OnceLock<HashMap<String, KeyDef>> = OnceLock::new();
    K.get_or_init(|| {
        let mut m: HashMap<String, KeyDef> = HashMap::new();
        {
            let mut add = |code: &str, vk: u32, label: &str, kind: KeyKind, scan: u32| {
                m.insert(
                    code.to_string(),
                    KeyDef { vk, label: label.to_string(), kind, scan },
                );
            };
            for i in 0..26u32 {
                let c = char::from(b'A' + i as u8);
                add(&format!("Key{c}"), 0x41 + i, &c.to_string(), KeyKind::Type, 0);
            }
            for i in 0..10u32 {
                add(&format!("Digit{i}"), 0x30 + i, &i.to_string(), KeyKind::Type, 0);
            }
            for i in 1..=24u32 {
                add(&format!("F{i}"), 0x6f + i, &format!("F{i}"), KeyKind::Solo, 0);
            }
            add("Pause", 0x13, "Pause", KeyKind::Solo, 0);
            add("ScrollLock", 0x91, "Scroll Lock", KeyKind::Solo, 0);
            add("Insert", 0x2d, "Insert", KeyKind::Solo, 0);
            add("Space", 0x20, "Space", KeyKind::Nav, 0);
            add("Home", 0x24, "Home", KeyKind::Nav, 0);
            add("End", 0x23, "End", KeyKind::Nav, 0);
            add("PageUp", 0x21, "Page Up", KeyKind::Nav, 0);
            add("PageDown", 0x22, "Page Down", KeyKind::Nav, 0);
            add("ArrowUp", 0x26, "Up", KeyKind::Nav, 0);
            add("ArrowDown", 0x28, "Down", KeyKind::Nav, 0);
            add("ArrowLeft", 0x25, "Left", KeyKind::Nav, 0);
            add("ArrowRight", 0x27, "Right", KeyKind::Nav, 0);
            for i in 0..10u32 {
                add(&format!("Numpad{i}"), 0x60 + i, &format!("Num {i}"), KeyKind::Type, 0);
            }
            add("NumpadMultiply", 0x6a, "Num *", KeyKind::Type, 0);
            add("NumpadAdd", 0x6b, "Num +", KeyKind::Type, 0);
            add("NumpadSubtract", 0x6d, "Num -", KeyKind::Type, 0);
            add("NumpadDecimal", 0x6e, "Num .", KeyKind::Type, 0);
            add("NumpadDivide", 0x6f, "Num /", KeyKind::Type, 0);
            // The key below Esc: types ` on a US keyboard, a letter on some
            // layouts (Arabic ذ) — the default only if it types no letter.
            add("Backquote", 0xc0, "`", KeyKind::Solo, 0x29);
            add("Minus", 0xbd, "-", KeyKind::Type, 0);
            add("Equal", 0xbb, "=", KeyKind::Type, 0);
            add("BracketLeft", 0xdb, "[", KeyKind::Type, 0);
            add("BracketRight", 0xdd, "]", KeyKind::Type, 0);
            add("Backslash", 0xdc, "\\", KeyKind::Type, 0);
            add("Semicolon", 0xba, ";", KeyKind::Type, 0);
            add("Quote", 0xde, "'", KeyKind::Type, 0);
            add("Comma", 0xbc, ",", KeyKind::Type, 0);
            add("Period", 0xbe, ".", KeyKind::Type, 0);
            add("Slash", 0xbf, "/", KeyKind::Type, 0);
        }
        m
    })
}

/// Never allowed: Windows / every app needs these.
fn is_blocked(id: &str) -> bool {
    matches!(
        id,
        "alt+KeyF4"
            | "ctrl+KeyF4"
            | "alt+Tab"
            | "ctrl+alt+Delete"
            | "win+KeyL"
            | "win+KeyD"
            | "win+KeyE"
            | "win+KeyR"
    )
}

fn normalize_mods(raw: Option<&Value>) -> Vec<String> {
    let mut set: Vec<String> = Vec::new();
    if let Some(Value::Array(items)) = raw {
        for item in items {
            if let Some(s) = item.as_str() {
                let low = s.to_ascii_lowercase();
                if MOD_ORDER.contains(&low.as_str()) && !set.contains(&low) {
                    set.push(low);
                }
            }
        }
    }
    MOD_ORDER.iter().filter(|m| set.iter().any(|s| s == *m)).map(|m| m.to_string()).collect()
}

fn mod_bits_of(mods: &[String]) -> u32 {
    mods.iter().fold(0u32, |bits, m| {
        bits | match m.as_str() {
            "alt" => 0x1,
            "ctrl" => 0x2,
            "shift" => 0x4,
            "win" => 0x8,
            _ => 0,
        }
    })
}

#[derive(Clone)]
struct Shortcut {
    code: String,
    mods: Vec<String>,
    vk: u32,
    scan: u32,
    mod_bits: u32,
    label: String,
}

/// Renderer's `{ code, mods }` → shortcut, or `(code, message)` like JS.
fn validate_shortcut(input: Option<&Value>) -> Result<Shortcut, (String, String)> {
    let code = input
        .and_then(|v| v.get("code"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let Some(def) = keys().get(code.as_str()) else {
        return Err(("bad_key".into(), MSG_BAD_KEY.into()));
    };
    let mods = normalize_mods(input.and_then(|v| v.get("mods")));
    let strong = mods.iter().filter(|m| m.as_str() != "shift").count();
    if def.kind == KeyKind::Nav && strong == 0 {
        return Err(("needs_modifier".into(), MSG_NEEDS_MODIFIER.into()));
    }
    if def.kind == KeyKind::Type && (strong == 0 || mods.len() < 2) {
        return Err(if strong == 0 {
            ("needs_modifier".into(), MSG_NEEDS_MODIFIER.into())
        } else {
            ("needs_two".into(), MSG_NEEDS_TWO.into())
        });
    }
    let mut parts = mods.clone();
    parts.push(code.clone());
    if is_blocked(&parts.join("+")) {
        return Err(("blocked".into(), MSG_BLOCKED.into()));
    }
    let mut labels: Vec<String> = mods
        .iter()
        .filter_map(|m| MOD_ORDER.iter().position(|o| o == m).map(|i| MOD_LABEL[i].to_string()))
        .collect();
    labels.push(def.label.clone());
    Ok(Shortcut {
        mod_bits: mod_bits_of(&mods),
        label: labels.join(" + "),
        code,
        mods,
        vk: def.vk,
        scan: def.scan,
    })
}

fn same_shortcut(raw: Option<&Value>, code: &str, mods: &[&str]) -> bool {
    let Some(v) = raw else { return false };
    if v.is_null() {
        return false;
    }
    let got_code = v.get("code").and_then(|c| c.as_str()).unwrap_or("");
    if got_code != code {
        return false;
    }
    let want: Vec<String> = mods.iter().map(|m| m.to_string()).collect();
    normalize_mods(v.get("mods")) == want
}

/// Default: the single key below Esc (Usman, 14 Nov). If that key types a
/// letter on any installed layout, Ctrl + Space instead.
fn default_shortcut(blocked: bool) -> Shortcut {
    let input = if blocked {
        json!({ "code": "Space", "mods": ["ctrl"] })
    } else {
        json!({ "code": "Backquote", "mods": [] })
    };
    match validate_shortcut(Some(&input)) {
        Ok(s) => s,
        Err(_) => Shortcut {
            code: "Space".into(),
            mods: vec!["ctrl".into()],
            vk: 0x20,
            scan: 0,
            mod_bits: 0x2,
            label: "Ctrl + Space".into(),
        },
    }
}

// ── preferences (`push-to-talk.json`) ────────────────────────────────────────

struct Prefs {
    mode: String,
    custom: Option<Shortcut>,
}

fn prefs_path() -> PathBuf {
    util::user_data().join("push-to-talk.json")
}

fn load_prefs() -> Prefs {
    let raw = util::json_read(&prefs_path(), Value::Null);
    let Some(obj) = raw.as_object() else {
        return Prefs { mode: "conversation".into(), custom: None };
    };
    let version_ok = obj.get("v").and_then(|v| v.as_i64()) == Some(PREFS_VERSION);
    let raw_shortcut = obj.get("shortcut");
    // v1 wrote a shortcut every time: that value was the old default, not a
    // choice, so it must not become the user's custom shortcut.
    let old_default = !version_ok && same_shortcut(raw_shortcut, "Space", &["ctrl", "alt"]);
    let custom = match raw_shortcut {
        Some(v) if !v.is_null() && !old_default => validate_shortcut(Some(v)).ok(),
        _ => None,
    };
    let mode = obj.get("mode").and_then(|v| v.as_str()).unwrap_or("").to_string();
    Prefs {
        mode: if MODES.contains(&mode.as_str()) { mode } else { "conversation".into() },
        custom,
    }
}

fn save_prefs(prefs: &Prefs) {
    let shortcut = match &prefs.custom {
        Some(s) => json!({ "code": s.code, "mods": s.mods }),
        None => Value::Null,
    };
    util::json_write(
        &prefs_path(),
        &json!({ "v": PREFS_VERSION, "mode": prefs.mode, "shortcut": shortcut }),
    );
}

// ── Windows keyboard ─────────────────────────────────────────────────────────

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn GetAsyncKeyState(vk: i32) -> i16;
    fn SystemParametersInfoW(action: u32, param: u32, value: *mut i32, win_ini: u32) -> i32;
    fn GetKeyboardLayoutList(count: i32, list: *mut isize) -> i32;
    fn MapVirtualKeyExW(code: u32, map_type: u32, hkl: isize) -> u32;
    fn ToUnicodeEx(
        vk: u32,
        scan: u32,
        state: *const u8,
        buffer: *mut u16,
        size: i32,
        flags: u32,
        hkl: isize,
    ) -> i32;
}

fn is_key_down(vk: u32) -> bool {
    #[cfg(windows)]
    unsafe {
        return (GetAsyncKeyState(vk as i32) as u16) & 0x8000 != 0;
    }
    #[cfg(not(windows))]
    {
        let _ = vk;
        false
    }
}

fn shortcut_down(shortcut: &Shortcut) -> bool {
    if !is_key_down(shortcut.vk) {
        return false;
    }
    for m in &shortcut.mods {
        let ok = match m.as_str() {
            "ctrl" => is_key_down(0x11),
            "alt" => is_key_down(0x12),
            "shift" => is_key_down(0x10),
            "win" => is_key_down(0x5B) || is_key_down(0x5C),
            _ => true,
        };
        if !ok {
            return false;
        }
    }
    true
}

/// Windows keyboard repeat: first delay (250–1000 ms) and rate (2.5–30/s).
fn keyboard_timing() -> (u64, u64) {
    let mut delay = 1i32;
    let mut speed = 31i32;
    #[cfg(windows)]
    unsafe {
        if SystemParametersInfoW(0x0016, 0, &mut delay, 0) == 0 {
            delay = 1;
        }
        if SystemParametersInfoW(0x000A, 0, &mut speed, 0) == 0 {
            speed = 31;
        }
    }
    if !(0..=3).contains(&delay) {
        delay = 1;
    }
    if !(0..=31).contains(&speed) {
        speed = 31;
    }
    let delay_ms = ((delay + 1) * 250) as u64;
    let interval_ms = (1000.0 / (2.5 + speed as f64 * (27.5 / 31.0))).round() as u64;
    (delay_ms, interval_ms.max(10))
}

/// Which character this virtual key types on *any* installed keyboard layout
/// ('' when it types no letter or digit). A bare key that types a letter would
/// take that letter away from the user on some layouts.
fn letter_on(vk: u32) -> String {
    #[cfg(windows)]
    unsafe {
        let count = GetKeyboardLayoutList(0, std::ptr::null_mut());
        if count <= 0 {
            return String::new();
        }
        let mut layouts = vec![0isize; count as usize];
        let got = GetKeyboardLayoutList(count, layouts.as_mut_ptr());
        if got <= 0 {
            return String::new();
        }
        layouts.truncate(got as usize);
        let state = [0u8; 256];
        for layout in layouts {
            let scan = MapVirtualKeyExW(vk, 0, layout);
            let mut buffer = [0u16; 8];
            let written = ToUnicodeEx(
                vk,
                scan,
                state.as_ptr(),
                buffer.as_mut_ptr(),
                buffer.len() as i32,
                4, // TU_NO_STATE_CHANGE — leave the user's dead keys alone
                layout,
            );
            if written <= 0 {
                continue;
            }
            for ch in buffer.iter().take((written as usize).min(buffer.len())) {
                if let Some(c) = char::from_u32(*ch as u32) {
                    if c.is_alphanumeric() {
                        return c.to_string();
                    }
                }
            }
        }
    }
    String::new()
}

// ── gesture + poller ─────────────────────────────────────────────────────────

fn emit_event(app: &AppHandle, kind: &str) {
    // Face Lock is on and closed: nobody is listening (release still passes so
    // the renderer can close whatever it opened before the lock).
    if kind != "release" && facelock::is_enabled_locked() {
        return;
    }
    util::emit(app, "ptt:event", json!({ "type": kind, "at": util::now_ms_i64() }));
}

fn poll_loop(app: AppHandle, shortcut: Shortcut, stop: Arc<AtomicBool>) {
    let (delay_ms, _interval_ms) = keyboard_timing();
    let hold_after = (delay_ms + FIRST_REPEAT_MARGIN_MS) as i64;
    let mut down_at: i64 = 0;
    let mut was_down = false;
    let mut held = false;

    while !stop.load(Ordering::SeqCst) {
        let down = shortcut_down(&shortcut);
        let now = util::now_ms_i64();
        if down && !was_down {
            was_down = true;
            held = false;
            down_at = now;
            emit_event(&app, "press");
        } else if down && was_down {
            if !held && now - down_at >= hold_after {
                held = true;
                emit_event(&app, "hold");
            }
        } else if !down && was_down {
            was_down = false;
            emit_event(&app, if held { "release" } else { "tap" });
            held = false;
        }
        std::thread::sleep(Duration::from_millis(POLL_MS));
    }

    // Same as PttGesture.reset(): a key still held when we stop is "released".
    if was_down || held {
        emit_event(&app, "release");
    }
}

// ── manager state ────────────────────────────────────────────────────────────

struct Manager {
    prefs: Prefs,
    default_blocked: Option<String>,
    recording: bool,
    /// `(state, error)` — off | starting | ready | error.
    status: (String, Option<String>),
    stop: Option<Arc<AtomicBool>>,
    thread: Option<JoinHandle<()>>,
}

impl Manager {
    fn new() -> Manager {
        let prefs = load_prefs();
        // Checked once per app start, like the Electron helper's "ready" line.
        let default_blocked = if prefs.custom.is_none() {
            let ch = letter_on(0xC0);
            if ch.is_empty() {
                None
            } else {
                Some(ch)
            }
        } else {
            None
        };
        Manager {
            prefs,
            default_blocked,
            recording: false,
            status: ("off".into(), None),
            stop: None,
            thread: None,
        }
    }

    fn is_blocked_default(&self) -> bool {
        self.default_blocked.is_some()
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

fn current_shortcut(m: &Manager) -> Shortcut {
    m.prefs.custom.clone().unwrap_or_else(|| default_shortcut(m.is_blocked_default()))
}

fn state_json(m: &Manager) -> Value {
    let shortcut = current_shortcut(m);
    let default = default_shortcut(m.is_blocked_default());
    json!({
        "mode": &m.prefs.mode,
        "shortcut": {
            "code": &shortcut.code,
            "mods": &shortcut.mods,
            "label": &shortcut.label,
        },
        "defaultLabel": &default.label,
        "defaultBlockedBy": &m.default_blocked,
        "supported": { "shortcut": cfg!(windows) },
        "status": { "state": &m.status.0, "error": &m.status.1 },
    })
}

fn set_status(m: &mut Manager, state_name: &str, error: Option<&str>, app: &AppHandle) {
    let next = (state_name.to_string(), error.map(|e| e.to_string()));
    if m.status == next {
        return;
    }
    m.status = next;
    util::emit(app, "ptt:state", state_json(m));
}

fn ensure_running(app: &AppHandle) {
    let mut m = lock_state();
    if m.thread.is_some() {
        return;
    }
    let shortcut = current_shortcut(&m);
    // A shortcut the user picked themselves that types a letter is a plain
    // mistake — say so instead of stealing that letter everywhere.
    if shortcut.mods.is_empty() && m.prefs.custom.is_some() {
        let ch = letter_on(shortcut.vk);
        if !ch.is_empty() {
            set_status(&mut m, "error", Some("letter"), app);
            return;
        }
    }
    let stop = Arc::new(AtomicBool::new(false));
    let stop_for_thread = stop.clone();
    let shortcut_for_thread = shortcut.clone();
    let app_for_thread = app.clone();
    m.thread = Some(std::thread::spawn(move || {
        poll_loop(app_for_thread, shortcut_for_thread, stop_for_thread)
    }));
    m.stop = Some(stop);
    set_status(&mut m, "ready", None, app);
}

fn stop_running(app: &AppHandle) {
    let mut m = lock_state();
    if let Some(stop) = m.stop.take() {
        stop.store(true, Ordering::SeqCst);
    }
    // The poller never touches this mutex, so joining under it cannot deadlock.
    if let Some(handle) = m.thread.take() {
        let _ = handle.join();
    }
    set_status(&mut m, "off", None, app);
}

fn wanted() -> bool {
    let m = lock_state();
    cfg!(windows) && m.prefs.mode == "ptt" && !m.recording
}

fn sync(app: &AppHandle) {
    if wanted() {
        ensure_running(app);
    } else {
        stop_running(app);
    }
}

// ── channels ─────────────────────────────────────────────────────────────────

fn js_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

fn set_prefs(app: &AppHandle, patch: &Value) -> Value {
    let Some(obj) = patch.as_object() else {
        let m = lock_state();
        return json!({ "ok": false, "code": "bad_request", "state": state_json(&m) });
    };
    let mut m = lock_state();
    if let Some(mode) = obj.get("mode") {
        let mode = mode.as_str().unwrap_or("");
        if !MODES.contains(&mode) {
            return json!({ "ok": false, "code": "bad_mode", "state": state_json(&m) });
        }
        m.prefs.mode = mode.to_string();
    }
    let mut shortcut_changed = false;
    if let Some(raw) = obj.get("shortcut") {
        let before = current_shortcut(&m).label;
        if raw.as_str() == Some("default") {
            m.prefs.custom = None;
        } else {
            match validate_shortcut(Some(raw)) {
                Ok(shortcut) => m.prefs.custom = Some(shortcut),
                Err((code, message)) => {
                    return json!({
                        "ok": false,
                        "code": code,
                        "message": message,
                        "state": state_json(&m),
                    });
                }
            }
        }
        shortcut_changed = current_shortcut(&m).label != before;
    }
    save_prefs(&m.prefs);
    drop(m);

    if shortcut_changed {
        stop_running(app);
    }
    sync(app);

    let m = lock_state();
    let state = state_json(&m);
    util::emit(app, "ptt:state", state.clone());
    json!({ "ok": true, "state": state })
}

fn set_recording(app: &AppHandle, active: &Value) {
    {
        let mut m = lock_state();
        m.recording = js_truthy(active);
    }
    // Recording a new shortcut in Settings: stop listening, otherwise the old
    // shortcut would swallow the keys being recorded.
    sync(app);
}

pub async fn dispatch(
    app: &AppHandle,
    _window: &WebviewWindow,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    let value = match channel {
        "ptt:get-state" => {
            let m = lock_state();
            state_json(&m)
        }
        "ptt:set-prefs" => {
            let patch = args.first().cloned().unwrap_or(Value::Null);
            set_prefs(app, &patch)
        }
        "ptt:recording" => {
            let active = args.first().cloned().unwrap_or(Value::Null);
            set_recording(app, &active);
            Value::Null
        }
        _ => return None,
    };
    Some(Ok(value))
}

/// Current listening mode ("ptt" or "conversation") for the voice engine.
pub fn mode() -> String {
    lock_state().prefs.mode.clone()
}

/// Stops the polling thread. Wire this into quit (and any "app is closing"
/// path) so the thread does not outlive the window.
pub fn shutdown() {
    let mut m = lock_state();
    if let Some(stop) = m.stop.take() {
        stop.store(true, Ordering::SeqCst);
    }
    if let Some(handle) = m.thread.take() {
        let _ = handle.join();
    }
    m.recording = false;
    m.status = ("off".into(), None);
}
