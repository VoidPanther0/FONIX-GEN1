//! Gesture control — port of `Stonic/services/gesture-control.js` and
//! `Stonic/services/gesture-motor.js`.
//!
//! The camera, MediaPipe and the gesture machine live in the renderer HUD
//! (`?mode=gesture`). This module owns the HUD window, the mouse/keyboard motor
//! (Windows `SetCursorPos` / `mouse_event` / `keybd_event` instead of robotjs),
//! the Ctrl+Alt+G stop shortcut and the state the Settings panel reads.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Value};
use tauri::{AppHandle, Manager, WebviewWindow};

use crate::util;

const HUD_SIZE: f64 = 320.0;
const PREFS_FILE: &str = "gesture-control.json";
const START_TIMEOUT_MS: u64 = 30_000;
const TICK_MS: u64 = 16;
const GLIDE_TAU_MS: f64 = 34.0;
const IDLE_STOP_MS: i64 = 250;
const YIELD_DIP: f64 = 10.0;
const BUTTON_WATCHDOG_MS: i64 = 1500;
const TELEMETRY_MIN_MS: i64 = 80;

// ── Windows FFI ────────────────────────────────────────────────────────────

#[cfg(windows)]
mod win {
    use std::ffi::c_void;

    #[repr(C)] pub struct Point { pub x: i32, pub y: i32 }
    #[repr(C)] pub struct Rect { pub left: i32, pub top: i32, pub right: i32, pub bottom: i32 }
    #[repr(C)] pub struct MonitorInfo { pub cb_size: u32, pub rc_monitor: Rect, pub rc_work: Rect, pub dw_flags: u32 }
    #[repr(C)] pub struct Msg {
        pub hwnd: *mut c_void, pub message: u32, pub w_param: usize, pub l_param: isize,
        pub time: u32, pub pt: Point, pub private: u32,
    }

    #[link(name = "user32")]
    extern "system" {
        pub fn SetCursorPos(x: i32, y: i32) -> i32;
        pub fn GetCursorPos(pt: *mut Point) -> i32;
        pub fn mouse_event(flags: u32, dx: i32, dy: i32, data: i32, extra: usize);
        pub fn keybd_event(vk: u8, scan: u8, flags: u32, extra: usize);
        pub fn MonitorFromPoint(pt: Point, flags: u32) -> *mut c_void;
        pub fn GetMonitorInfoW(monitor: *mut c_void, info: *mut MonitorInfo) -> i32;
        pub fn RegisterHotKey(hwnd: *mut c_void, id: i32, mods: u32, vk: u32) -> i32;
        pub fn UnregisterHotKey(hwnd: *mut c_void, id: i32) -> i32;
        pub fn PeekMessageW(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32, remove: u32) -> i32;
    }

    pub const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
    pub const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
    pub const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
    pub const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
    pub const MOUSEEVENTF_WHEEL: u32 = 0x0800;
    pub const MOUSEEVENTF_HWHEEL: u32 = 0x0100;
    pub const KEYEVENTF_KEYUP: u32 = 0x0002;
    pub const MONITOR_DEFAULTTONEAREST: u32 = 2;
    pub const WM_HOTKEY: u32 = 0x0312;
    pub const PM_REMOVE: u32 = 1;

    pub fn cursor() -> (f64, f64) {
        let mut p = Point { x: 0, y: 0 };
        unsafe { GetCursorPos(&mut p); }
        (p.x as f64, p.y as f64)
    }

    /// Physical bounds of the monitor containing (x, y).
    pub fn monitor_bounds(x: f64, y: f64) -> (f64, f64, f64, f64) {
        let pt = Point { x: x.round() as i32, y: y.round() as i32 };
        unsafe {
            let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let mut info: MonitorInfo = std::mem::zeroed();
            info.cb_size = std::mem::size_of::<MonitorInfo>() as u32;
            if !monitor.is_null() && GetMonitorInfoW(monitor, &mut info) != 0 {
                let r = info.rc_monitor;
                return (r.left as f64, r.top as f64, (r.right - r.left) as f64, (r.bottom - r.top) as f64);
            }
        }
        (0.0, 0.0, 1920.0, 1080.0)
    }
}

#[cfg(not(windows))]
mod win {
    pub const MOUSEEVENTF_LEFTDOWN: u32 = 0;
    pub const MOUSEEVENTF_LEFTUP: u32 = 0;
    pub const MOUSEEVENTF_RIGHTDOWN: u32 = 0;
    pub const MOUSEEVENTF_RIGHTUP: u32 = 0;
    pub const MOUSEEVENTF_WHEEL: u32 = 0;
    pub const MOUSEEVENTF_HWHEEL: u32 = 0;
    pub const KEYEVENTF_KEYUP: u32 = 0;
    pub const WM_HOTKEY: u32 = 0;
    pub const PM_REMOVE: u32 = 0;
    pub fn cursor() -> (f64, f64) { (0.0, 0.0) }
    pub fn monitor_bounds(_x: f64, _y: f64) -> (f64, f64, f64, f64) { (0.0, 0.0, 1920.0, 1080.0) }
}

// ── motor (gesture-motor.js) ───────────────────────────────────────────────

struct Motor {
    display: (f64, f64, f64, f64),
    engaged: bool,
    goal: Option<(f64, f64)>,
    cur: Option<(f64, f64)>,
    last_set: Option<(f64, f64)>,
    last_tick: i64,
    last_goal_at: i64,
    last_hud_at: i64,
    held: HashSet<&'static str>,
    scroll_rest: (f64, f64),
}

impl Motor {
    fn new() -> Motor {
        Motor {
            display: (0.0, 0.0, 1920.0, 1080.0), engaged: false, goal: None, cur: None,
            last_set: None, last_tick: 0, last_goal_at: 0, last_hud_at: util::now_ms_i64(),
            held: HashSet::new(), scroll_rest: (0.0, 0.0),
        }
    }

    fn to_dip(&self, nx: f64, ny: f64) -> (f64, f64) {
        let (x, y, w, h) = self.display;
        (x + nx.clamp(0.0, 1.0) * (w - 1.0), y + ny.clamp(0.0, 1.0) * (h - 1.0))
    }

    fn place(&mut self, p: (f64, f64)) {
        unsafe { win::SetCursorPos(p.0.round() as i32, p.1.round() as i32); }
        self.last_set = Some(p);
    }

    fn engage(&mut self, on: bool) {
        if on {
            self.engaged = true;
            self.cur = Some(win::cursor());
            self.goal = None;
            self.last_set = None;
        } else {
            self.engaged = false;
            self.release_all();
            self.goal = None;
            self.last_set = None;
        }
    }

    fn target(&mut self, nx: f64, ny: f64) {
        if !self.engaged || !nx.is_finite() || !ny.is_finite() { return; }
        self.goal = Some(self.to_dip(nx, ny));
        self.last_goal_at = util::now_ms_i64();
        if self.cur.is_none() { self.cur = Some(win::cursor()); }
    }

    fn down(&mut self, button: &'static str, nx: Option<f64>, ny: Option<f64>) {
        if !self.engaged { return; }
        if let (Some(nx), Some(ny)) = (nx, ny) {
            let p = self.to_dip(nx, ny);
            self.goal = Some(p);
            self.cur = Some(p);
            self.place(p);
        }
        let flag = if button == "left" { win::MOUSEEVENTF_LEFTDOWN } else { win::MOUSEEVENTF_RIGHTDOWN };
        unsafe { win::mouse_event(flag, 0, 0, 0, 0); }
        self.held.insert(button);
    }

    fn up(&mut self, button: &'static str) {
        if !self.held.remove(button) { return; }
        let flag = if button == "left" { win::MOUSEEVENTF_LEFTUP } else { win::MOUSEEVENTF_RIGHTUP };
        unsafe { win::mouse_event(flag, 0, 0, 0, 0); }
    }

    fn release_all(&mut self) {
        let held: Vec<&'static str> = self.held.iter().copied().collect();
        for b in held { self.up(b); }
    }

    fn scroll(&mut self, dx: f64, dy: f64) {
        if !self.engaged || !dx.is_finite() || !dy.is_finite() { return; }
        self.scroll_rest.0 += dx.clamp(-40.0, 40.0) * 120.0;
        self.scroll_rest.1 += dy.clamp(-40.0, 40.0) * 120.0;
        let ix = self.scroll_rest.0.trunc();
        let iy = self.scroll_rest.1.trunc();
        self.scroll_rest.0 -= ix;
        self.scroll_rest.1 -= iy;
        if ix == 0.0 && iy == 0.0 { return; }
        if iy != 0.0 { unsafe { win::mouse_event(win::MOUSEEVENTF_WHEEL, 0, 0, iy as i32, 0); } }
        if ix != 0.0 { unsafe { win::mouse_event(win::MOUSEEVENTF_HWHEEL, 0, 0, ix as i32, 0); } }
    }

    fn key_tap(&self, vk: u8, mods: &[u8]) {
        for m in mods { unsafe { win::keybd_event(*m, 0, 0, 0); } }
        unsafe {
            win::keybd_event(vk, 0, 0, 0);
            win::keybd_event(vk, 0, win::KEYEVENTF_KEYUP, 0);
        }
        for m in mods.iter().rev() { unsafe { win::keybd_event(*m, 0, win::KEYEVENTF_KEYUP, 0); } }
    }

    fn action(&self, id: &str) -> bool {
        const WIN: u8 = 0x5b;
        const SHIFT: u8 = 0x10;
        const ALT: u8 = 0x12;
        match id {
            "taskview" => self.key_tap(0x09, &[WIN]),
            "desktop" => self.key_tap(0x44, &[WIN]),
            "screenshot" => self.key_tap(0x53, &[WIN, SHIFT]),
            "back" => self.key_tap(0x25, &[ALT]),
            "forward" => self.key_tap(0x27, &[ALT]),
            "playpause" => self.key_tap(0xB3, &[]),
            "vol_up" => self.key_tap(0xAF, &[]),
            "vol_down" => self.key_tap(0xAE, &[]),
            _ => return false,
        }
        true
    }
}

fn motor() -> &'static Mutex<Motor> {
    static M: OnceLock<Mutex<Motor>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(Motor::new()))
}

fn motor_lock() -> std::sync::MutexGuard<'static, Motor> { motor().lock().unwrap_or_else(|e| e.into_inner()) }

// ── state ──────────────────────────────────────────────────────────────────

struct State {
    phase: &'static str,
    error: String,
    delegate: String,
    reach: String,
    natural_scroll: bool,
    generation: u64,
    last_telemetry: i64,
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| {
        let raw = util::json_read(&util::user_data().join(PREFS_FILE), Value::Null);
        let reach = raw.get("reach").and_then(|v| v.as_str()).unwrap_or("medium").to_string();
        let reach = if ["small", "medium", "large"].contains(&reach.as_str()) { reach } else { "medium".into() };
        Mutex::new(State {
            phase: "off", error: String::new(), delegate: String::new(),
            reach,
            natural_scroll: raw.get("naturalScroll").and_then(|v| v.as_bool()).unwrap_or(true),
            generation: 0, last_telemetry: 0,
        })
    })
}

fn lock() -> std::sync::MutexGuard<'static, State> { state().lock().unwrap_or_else(|e| e.into_inner()) }

fn save_prefs(s: &State) {
    util::json_write(&util::user_data().join(PREFS_FILE), &json!({
        "reach": s.reach,
        "naturalScroll": s.natural_scroll,
    }));
}

fn state_value(s: &State) -> Value {
    json!({
        "phase": s.phase,
        "prefs": { "reach": s.reach, "naturalScroll": s.natural_scroll },
        "error": s.error,
        "delegate": s.delegate,
    })
}

fn broadcast(app: &AppHandle) {
    let value = state_value(&lock());
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.emit("gesture:state", value);
    }
}

fn send_hud(app: &AppHandle, payload: Value) {
    if let Some(hud) = app.get_webview_window("gesture-hud") {
        let _ = hud.emit("gesture:to-hud", payload);
    }
}

fn hud_position(app: &AppHandle, p: (f64, f64)) -> (f64, f64) {
    let scale = app.get_webview_window("gesture-hud").and_then(|w| w.scale_factor().ok()).unwrap_or(1.0);
    ((p.0 - HUD_SIZE / 2.0) / scale, (p.1 - HUD_SIZE / 2.0) / scale)
}

fn pick_display(app: &AppHandle) -> Value {
    let cursor = win::cursor();
    let bounds = win::monitor_bounds(cursor.0, cursor.1);
    motor_lock().display = bounds;
    let aspect = bounds.2 / bounds.3.max(1.0);
    let nx = (cursor.0 - bounds.0) / (bounds.2 - 1.0).max(1.0);
    let ny = (cursor.1 - bounds.1) / (bounds.3 - 1.0).max(1.0);
    if let Some(hud) = app.get_webview_window("gesture-hud") {
        let (x, y) = hud_position(app, cursor);
        let _ = hud.set_position(tauri::LogicalPosition::new(x, y));
    }
    json!({ "aspect": aspect, "cursor": { "x": nx, "y": ny }, "dip": { "x": cursor.0, "y": cursor.1 } })
}

fn ensure_ticker(app: AppHandle, generation: u64) {
    std::thread::spawn(move || loop {
        {
            let s = lock();
            if s.generation != generation || s.phase == "off" { return; }
        }
        std::thread::sleep(std::time::Duration::from_millis(TICK_MS));
        let now = util::now_ms_i64();
        let mut m = motor_lock();
        if !m.last_tick == 0 { m.last_tick = now; }
        let dt = if m.last_tick == 0 { TICK_MS as f64 } else { ((now - m.last_tick) as f64).min(100.0) };
        m.last_tick = now;
        if !m.held.is_empty() && now - m.last_hud_at > BUTTON_WATCHDOG_MS {
            m.release_all();
        }
        let (Some(goal), Some(cur)) = (m.goal, m.cur) else { continue };
        if !m.engaged {
            if m.held.is_empty() { continue; }
            continue;
        }
        if let Some(last) = m.last_set {
            let actual = win::cursor();
            if ((actual.0 - last.0).powi(2) + (actual.1 - last.1).powi(2)).sqrt() > YIELD_DIP {
                m.engage(false);
                drop(m);
                send_hud(&app, json!({ "t": "yield" }));
                continue;
            }
        }
        let a = 1.0 - (-dt / GLIDE_TAU_MS).exp();
        let mut next = (cur.0 + (goal.0 - cur.0) * a, cur.1 + (goal.1 - cur.1) * a);
        if (goal.0 - next.0).abs() < 0.4 && (goal.1 - next.1).abs() < 0.4 { next = goal; }
        m.cur = Some(next);
        let rounded = (next.0.round(), next.1.round());
        let changed = m.last_set.map(|l| l.0.round() != rounded.0 || l.1.round() != rounded.1).unwrap_or(true);
        if changed { m.place(rounded); }
        let settled = next == goal;
        if settled && now - m.last_goal_at > IDLE_STOP_MS && m.held.is_empty() {
            m.goal = None;
        }
    });
}

#[cfg(windows)]
fn hotkey_thread(app: AppHandle, generation: u64) {
    use win::*;
    // Ctrl + Alt + G
    let ok = unsafe { RegisterHotKey(std::ptr::null_mut(), 2, 0x0002 | 0x0001, 0x47) } != 0;
    if !ok {
        eprintln!("[Gesture] Ctrl+Alt+G is taken by another app.");
        return;
    }
    loop {
        {
            let s = lock();
            if s.generation != generation || s.phase == "off" { break; }
        }
        unsafe {
            let mut msg: Msg = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_HOTKEY { stop(&app, ""); }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    unsafe { UnregisterHotKey(std::ptr::null_mut(), 2); }
}

#[cfg(not(windows))]
fn hotkey_thread(_app: AppHandle, _generation: u64) {}

fn start(app: &AppHandle) -> Value {
    {
        let s = lock();
        if s.phase != "off" { return state_value(&s); }
    }
    if crate::facelock::is_enabled_locked() {
        let mut s = lock();
        s.error = "Unlock Fonix first.".into();
        let v = state_value(&s);
        drop(s);
        broadcast(app);
        return v;
    }
    let generation = {
        let mut s = lock();
        s.phase = "starting";
        s.error.clear();
        s.delegate.clear();
        s.generation += 1;
        s.generation
    };
    motor_lock().engage(false);
    pick_display(app);
    let cursor = win::cursor();
    let scale = 1.0;
    let (x, y) = ((cursor.0 - HUD_SIZE / 2.0) / scale, (cursor.1 - HUD_SIZE / 2.0) / scale);
    if crate::shell::service_window(app, "gesture-hud", "?mode=gesture", HUD_SIZE, HUD_SIZE, Some(x), Some(y)).is_none() {
        let mut s = lock();
        s.phase = "off";
        s.error = "Gesture control could not start.".into();
        let v = state_value(&s);
        drop(s);
        broadcast(app);
        return v;
    }
    if let Some(hud) = app.get_webview_window("gesture-hud") { let _ = hud.set_ignore_cursor_events(true); }
    let app2 = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(700));
        if let Some(hud) = app2.get_webview_window("gesture-hud") { let _ = hud.show(); }
    });
    ensure_ticker(app.clone(), generation);
    let app3 = app.clone();
    std::thread::spawn(move || hotkey_thread(app3, generation));
    let app4 = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(START_TIMEOUT_MS));
        let s = lock();
        let timeout = s.phase == "starting" && s.generation == generation;
        drop(s);
        if timeout { stop(&app4, "Gesture control took too long to start. Check the camera and try again."); }
    });
    broadcast(app);
    state_value(&lock())
}

fn stop(app: &AppHandle, error: &str) -> Value {
    {
        let mut s = lock();
        s.generation += 1;
        if s.phase == "off" && s.error == error { return state_value(&s); }
        s.phase = "off";
        s.delegate.clear();
        s.error = error.to_string();
    }
    motor_lock().engage(false);
    if let Some(hud) = app.get_webview_window("gesture-hud") { let _ = hud.close(); }
    if let Some(main) = app.get_webview_window("main") { let _ = main.emit("gesture:telemetry", Value::Null); }
    broadcast(app);
    state_value(&lock())
}

fn run_cmd(app: &AppHandle, cmd: &Value) {
    let kind = cmd.get("t").and_then(|v| v.as_str()).unwrap_or("");
    let unit = |v: Option<&Value>| v.and_then(|x| x.as_f64()).filter(|n| n.is_finite()).map(|n| n.clamp(0.0, 1.0));
    let num = |v: Option<&Value>| v.and_then(|x| x.as_f64()).filter(|n| n.is_finite());
    match kind {
        "arm" => {
            let info = pick_display(app);
            let cursor = info.get("cursor").cloned().unwrap_or(json!({}));
            send_hud(app, json!({
                "t": "cursor",
                "x": cursor.get("x").cloned().unwrap_or(json!(0)),
                "y": cursor.get("y").cloned().unwrap_or(json!(0)),
                "aspect": info.get("aspect").cloned().unwrap_or(json!(1)),
            }));
        }
        "engage" => motor_lock().engage(cmd.get("on").and_then(|v| v.as_bool()).unwrap_or(false)),
        "target" => {
            if let (Some(x), Some(y)) = (unit(cmd.get("x")), unit(cmd.get("y"))) {
                motor_lock().target(x, y);
            }
        }
        "down" => {
            let button = match cmd.get("button").and_then(|v| v.as_str()) { Some("left") => "left", Some("right") => "right", _ => return };
            motor_lock().down(button, unit(cmd.get("x")), unit(cmd.get("y")));
        }
        "up" => {
            let button = match cmd.get("button").and_then(|v| v.as_str()) { Some("left") => "left", Some("right") => "right", _ => return };
            motor_lock().up(button);
        }
        "scroll" => {
            if let (Some(dx), Some(dy)) = (num(cmd.get("dx")), num(cmd.get("dy"))) {
                motor_lock().scroll(dx, dy);
            }
        }
        "action" => {
            let id = cmd.get("id").and_then(|v| v.as_str()).unwrap_or("");
            if id == "stonic" {
                if !crate::facelock::is_enabled_locked() { crate::shell::show_main_window(app); }
            } else {
                motor_lock().action(id);
            }
        }
        _ => {}
    }
}

fn sanitize_telemetry(data: &Value) -> Value {
    let modes = ["none", "arming", "hover", "press", "right", "scroll", "wheel", "volume"];
    let mode = data.get("mode").and_then(|v| v.as_str()).unwrap_or("none");
    let mode = if modes.contains(&mode) { mode } else { "none" };
    let points = data.get("points").and_then(|v| v.as_array())
        .filter(|a| a.len() == 42 && a.iter().all(|v| v.as_f64().map(|n| n.is_finite()).unwrap_or(false)))
        .cloned();
    let box_ = data.get("box").filter(|b| ["x", "y", "w", "h"].iter().all(|k| b.get(*k).and_then(|v| v.as_f64()).map(|n| n.is_finite()).unwrap_or(false)))
        .map(|b| json!({ "x": b.get("x"), "y": b.get("y"), "w": b.get("w"), "h": b.get("h") }));
    let unit = |k: &str| data.get(k).and_then(|v| v.as_f64()).filter(|n| n.is_finite()).map(|n| n.clamp(0.0, 1.0)).unwrap_or(0.0);
    let num = |k: &str| data.get(k).and_then(|v| v.as_f64()).filter(|n| n.is_finite()).unwrap_or(0.0);
    json!({
        "mode": mode,
        "points": points,
        "box": box_,
        "pinch": unit("pinch"),
        "fps": num("fps").clamp(0.0, 120.0).round(),
        "inferMs": num("inferMs").clamp(0.0, 10_000.0),
        "action": data.get("action").and_then(|v| v.as_str()).unwrap_or("").chars().take(40).collect::<String>(),
        "actionAt": num("actionAt"),
    })
}

fn on_hud(app: &AppHandle, msg: &Value) {
    let kind = msg.get("t").and_then(|v| v.as_str()).unwrap_or("");
    motor_lock().last_hud_at = util::now_ms_i64();
    match kind {
        "ready" => {
            let mut s = lock();
            if s.phase != "starting" { return; }
            s.phase = "running";
            s.delegate = if msg.get("delegate").and_then(|v| v.as_str()) == Some("GPU") { "GPU".into() } else { "CPU".into() };
            drop(s);
            broadcast(app);
        }
        "error" => {
            let message = msg.get("message").and_then(|v| v.as_str()).unwrap_or("Gesture control stopped.").chars().take(300).collect::<String>();
            stop(app, &message);
        }
        "cmds" => {
            if let Some(list) = msg.get("list").and_then(|v| v.as_array()) {
                for cmd in list.iter().take(40) { run_cmd(app, cmd); }
            }
        }
        "telemetry" => {
            let now = util::now_ms_i64();
            {
                let mut s = lock();
                if now - s.last_telemetry < TELEMETRY_MIN_MS { return; }
                s.last_telemetry = now;
            }
            let clean = sanitize_telemetry(msg.get("data").unwrap_or(&Value::Null));
            if let Some(main) = app.get_webview_window("main") { let _ = main.emit("gesture:telemetry", clean); }
        }
        _ => {}
    }
}

pub async fn dispatch(
    app: &AppHandle,
    _window: &WebviewWindow,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    match channel {
        "gesture:get-state" => Some(Ok(state_value(&lock()))),
        "gesture:start" => Some(Ok(start(app))),
        "gesture:stop" => Some(Ok(stop(app, ""))),
        "gesture:set-prefs" => {
            let patch = args.first().cloned().unwrap_or(Value::Null);
            {
                let mut s = lock();
                if let Some(reach) = patch.get("reach").and_then(|v| v.as_str()) {
                    if ["small", "medium", "large"].contains(&reach) { s.reach = reach.to_string(); }
                }
                if let Some(natural) = patch.get("naturalScroll").and_then(|v| v.as_bool()) { s.natural_scroll = natural; }
                save_prefs(&s);
                let prefs = json!({ "reach": s.reach, "naturalScroll": s.natural_scroll });
                drop(s);
                send_hud(app, json!({ "t": "prefs", "prefs": prefs }));
            }
            broadcast(app);
            Some(Ok(state_value(&lock())))
        }
        "gesture:hud-init" => {
            let info = pick_display(app);
            let s = lock();
            Some(Ok(json!({
                "prefs": { "reach": s.reach, "naturalScroll": s.natural_scroll },
                "aspect": info.get("aspect").cloned().unwrap_or(json!(1)),
                "cursor": info.get("cursor").cloned().unwrap_or(json!({})),
            })))
        }
        "gesture:hud" => {
            let msg = args.first().cloned().unwrap_or(Value::Null);
            on_hud(app, &msg);
            Some(Ok(Value::Null))
        }
        _ => None,
    }
}

pub fn handle_lock(app: &AppHandle) {
    if lock().phase != "off" { stop(app, ""); }
}

pub fn shutdown(app: &AppHandle) {
    stop(app, "");
}
