//! Desktop presence — port of `Stonic/services/desktop-presence.js` (overlay).
//!
//! When the user turns it on and the main window is minimized (or the app was
//! started quietly), a small transparent always-on-top window (`?mode=presence`)
//! stays on the desktop. The voice stays in the main window; this module only
//! forwards its state (`presence:snapshot`), its audio wave (`presence:frame`)
//! and the overlay's commands back (`presence:command`), exactly like the
//! Electron service did.
//!
//! The "living wallpaper" needs the native C# helper (`desktop-presence-native.js`)
//! that re-parents a window behind the desktop icons; it is reported as
//! unsupported instead of pretending to work.

use std::sync::Mutex;

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

use crate::util;

const PREFS_FILE: &str = "desktop-presence.json";
const STAGE_M: f64 = 210.0;
const MIN_WIDTH: f64 = 412.0;
const HIDE_ANIMATION_MS: u64 = 220;

fn box_size() -> (f64, f64) {
    let width = MIN_WIDTH.max(STAGE_M + 96.0);
    let height = STAGE_M + 4.0 + 34.0 + 52.0 + 8.0 + 6.0 + 336.0;
    (width, height)
}

// ════════════════════════════════════════════════════════════════════════════
//  Living wallpaper: desktop icons ke PEECHE window (WorkerW)
//  Port of desktop-presence-native.js (Find / Attach / Place).
// ════════════════════════════════════════════════════════════════════════════

#[cfg(windows)]
mod win {
    pub type Hwnd = isize;

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    pub struct Point { pub x: i32, pub y: i32 }

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    pub struct Rect { pub left: i32, pub top: i32, pub right: i32, pub bottom: i32 }

    #[repr(C)]
    #[derive(Default)]
    pub struct SystemPowerStatus {
        pub ac_line_status: u8,
        pub battery_flag: u8,
        pub battery_life_percent: u8,
        pub system_status_flag: u8,
        pub battery_life_time: u32,
        pub battery_full_life_time: u32,
    }

    pub type EnumProc = unsafe extern "system" fn(Hwnd, isize) -> i32;

    #[link(name = "user32")]
    extern "system" {
        pub fn FindWindowW(class: *const u16, name: *const u16) -> Hwnd;
        pub fn FindWindowExW(parent: Hwnd, after: Hwnd, class: *const u16, name: *const u16) -> Hwnd;
        pub fn SendMessageTimeoutW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize, flags: u32, timeout: u32, result: *mut usize) -> isize;
        pub fn EnumWindows(proc: EnumProc, lparam: isize) -> i32;
        pub fn SetParent(child: Hwnd, parent: Hwnd) -> Hwnd;
        pub fn GetParent(hwnd: Hwnd) -> Hwnd;
        pub fn GetWindowLongW(hwnd: Hwnd, index: i32) -> i32;
        pub fn SetWindowLongW(hwnd: Hwnd, index: i32, value: i32) -> i32;
        pub fn SetWindowPos(hwnd: Hwnd, after: Hwnd, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
        pub fn SetLayeredWindowAttributes(hwnd: Hwnd, key: u32, alpha: u8, flags: u32) -> i32;
        pub fn GetWindow(hwnd: Hwnd, cmd: u32) -> Hwnd;
        pub fn IsWindow(hwnd: Hwnd) -> i32;
        pub fn ScreenToClient(hwnd: Hwnd, point: *mut Point) -> i32;
        pub fn GetSystemMetrics(index: i32) -> i32;
        pub fn RedrawWindow(hwnd: Hwnd, rect: *const Rect, region: isize, flags: u32) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        pub fn GetSystemPowerStatus(status: *mut SystemPowerStatus) -> i32;
    }

    pub const GWL_STYLE: i32 = -16;
    pub const GWL_EXSTYLE: i32 = -20;
    pub const WS_CHILD: i32 = 0x4000_0000;
    pub const WS_POPUP: i32 = -0x8000_0000;
    pub const WS_CAPTION: i32 = 0x00C0_0000;
    pub const WS_THICKFRAME: i32 = 0x0004_0000;
    pub const WS_EX_LAYERED: i32 = 0x0008_0000;
    pub const WS_EX_NOREDIRECTIONBITMAP: i32 = 0x0020_0000;
    pub const SWP_NOSIZE: u32 = 0x0001;
    pub const SWP_NOMOVE: u32 = 0x0002;
    pub const SWP_NOZORDER: u32 = 0x0004;
    pub const SWP_NOACTIVATE: u32 = 0x0010;
    pub const SWP_FRAMECHANGED: u32 = 0x0020;
    pub const SWP_SHOWWINDOW: u32 = 0x0040;
    pub const GW_HWNDLAST: u32 = 1;
    pub const GW_CHILD: u32 = 5;
    pub const LWA_ALPHA: u32 = 2;
    pub const HWND_BOTTOM: Hwnd = 1;
    pub const SM_XVIRTUALSCREEN: i32 = 76;
    pub const SM_YVIRTUALSCREEN: i32 = 77;
    pub const SM_CXVIRTUALSCREEN: i32 = 78;
    pub const SM_CYVIRTUALSCREEN: i32 = 79;

    pub fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() }

    #[derive(Default)]
    pub struct Desktop { pub progman: Hwnd, pub defview: Hwnd, pub workerw: Hwnd, pub raised: bool }

    unsafe extern "system" fn enum_defview(hwnd: Hwnd, lparam: isize) -> i32 {
        let host = &mut *(lparam as *mut Hwnd);
        let dv = FindWindowExW(hwnd, 0, wide("SHELLDLL_DefView").as_ptr(), std::ptr::null());
        if dv != 0 { *host = hwnd; return 0; }
        1
    }

    pub fn find_desktop() -> Desktop {
        let mut d = Desktop::default();
        unsafe {
            d.progman = FindWindowW(wide("Progman").as_ptr(), std::ptr::null());
            if d.progman == 0 { return d; }
            // Wallpaper ki WorkerW banwao (Windows ise wallpaper animation ke liye bhi banata hai).
            let mut ignored: usize = 0;
            let _ = SendMessageTimeoutW(d.progman, 0x052C, 0xD, 1, 0, 1000, &mut ignored);
            d.raised = (GetWindowLongW(d.progman, GWL_EXSTYLE) & WS_EX_NOREDIRECTIONBITMAP) != 0;
            if d.raised {
                d.defview = FindWindowExW(d.progman, 0, wide("SHELLDLL_DefView").as_ptr(), std::ptr::null());
                d.workerw = FindWindowExW(d.progman, 0, wide("WorkerW").as_ptr(), std::ptr::null());
                if d.workerw != 0 { return d; }
                d.raised = false;
            }
            let mut host: Hwnd = 0;
            EnumWindows(enum_defview, &mut host as *mut Hwnd as isize);
            if host != 0 {
                d.defview = FindWindowExW(host, 0, wide("SHELLDLL_DefView").as_ptr(), std::ptr::null());
                d.workerw = FindWindowExW(0, host, wide("WorkerW").as_ptr(), std::ptr::null());
            }
        }
        d
    }

    pub fn place(hwnd: Hwnd, parent: Hwnd) {
        unsafe {
            let mut p = Point { x: GetSystemMetrics(SM_XVIRTUALSCREEN), y: GetSystemMetrics(SM_YVIRTUALSCREEN) };
            let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            ScreenToClient(parent, &mut p);
            SetWindowPos(hwnd, 0, p.x, p.y, w, h, SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW);
        }
    }

    /// Icons ke peeche lagao. `Ok(mode)` = "raised" | "classic".
    pub fn attach(hwnd: Hwnd) -> Result<&'static str, &'static str> {
        unsafe {
            if IsWindow(hwnd) == 0 { return Err("no_window"); }
            let d = find_desktop();
            if d.progman == 0 { return Err("no_progman"); }
            let parent = if d.raised { d.progman } else if d.workerw != 0 { d.workerw } else { d.progman };

            let mut style = GetWindowLongW(hwnd, GWL_STYLE);
            style = (style & !WS_POPUP & !WS_CAPTION & !WS_THICKFRAME) | WS_CHILD;
            SetWindowLongW(hwnd, GWL_STYLE, style);

            if d.raised {
                // Raised desktop: bachchi window layered ho to hi composition mein aati hai.
                let ex = GetWindowLongW(hwnd, GWL_EXSTYLE);
                if ex & WS_EX_LAYERED == 0 {
                    SetWindowLongW(hwnd, GWL_EXSTYLE, ex | WS_EX_LAYERED);
                    SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
                }
            }

            SetParent(hwnd, parent);

            if d.raised {
                if d.defview != 0 { SetWindowPos(hwnd, d.defview, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE); }
                if d.workerw != 0 && GetWindow(GetWindow(d.progman, GW_CHILD), GW_HWNDLAST) != d.workerw {
                    SetWindowPos(d.workerw, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
            }

            SetWindowPos(hwnd, 0, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
            place(hwnd, parent);
            if GetParent(hwnd) != parent { return Err("set_parent_failed"); }
            Ok(if d.raised { "raised" } else { "classic" })
        }
    }

    pub fn on_battery() -> bool {
        let mut status = SystemPowerStatus::default();
        let ok = unsafe { GetSystemPowerStatus(&mut status) } != 0;
        ok && status.ac_line_status == 0
    }
}

struct Prefs {
    enabled: bool,
    wallpaper: bool,
}

impl Prefs {
    fn load() -> Prefs {
        let raw = util::json_read(&util::user_data().join(PREFS_FILE), Value::Null);
        Prefs {
            enabled: raw.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false),
            wallpaper: raw.get("wallpaper").and_then(|v| v.as_bool()).unwrap_or(false),
        }
    }
    fn save(&self) {
        util::json_write(&util::user_data().join(PREFS_FILE), &json!({
            "enabled": self.enabled,
            "size": "m",
            "wallpaper": self.wallpaper,
            "show": "always",
            "hideInCalls": true,
        }));
    }
}

struct State {
    prefs: Prefs,
    background: bool,
    host_ready: bool,
    want_overlay: bool,
    overlay_loaded: bool,
    overlay_on_screen: bool,
    snapshot: Option<Value>,
    pointer_inside: bool,
    wallpaper_status: String,
    wallpaper_error: Option<String>,
    wallpaper_loaded: bool,
    wallpaper_active: bool,
    wallpaper_closing: bool,
    wallpaper_retries: u32,
}

fn state() -> &'static Mutex<State> {
    static S: std::sync::OnceLock<Mutex<State>> = std::sync::OnceLock::new();
    S.get_or_init(|| Mutex::new(State {
        prefs: Prefs::load(),
        background: false,
        host_ready: false,
        want_overlay: false,
        overlay_loaded: false,
        overlay_on_screen: false,
        snapshot: None,
        pointer_inside: false,
        wallpaper_status: "off".into(),
        wallpaper_error: None,
        wallpaper_loaded: false,
        wallpaper_active: false,
        wallpaper_closing: false,
        wallpaper_retries: 0,
    }))
}

fn lock() -> std::sync::MutexGuard<'static, State> { state().lock().unwrap_or_else(|e| e.into_inner()) }

fn state_value(s: &State) -> Value {
    json!({
        "prefs": {
            "enabled": s.prefs.enabled,
            "size": "m",
            "wallpaper": s.prefs.wallpaper,
            "show": "always",
            "hideInCalls": true,
        },
        "supported": { "overlay": true, "wallpaper": cfg!(windows) },
        "overlay": s.want_overlay,
        "wallpaper": { "status": s.wallpaper_status, "error": s.wallpaper_error },
    })
}

fn overlay_position(app: &AppHandle) -> (f64, f64) {
    let (w, _) = box_size();
    if let Some(main) = app.get_webview_window("main") {
        if let Ok(Some(monitor)) = main.current_monitor() {
            let size = monitor.size();
            let scale = monitor.scale_factor();
            let x = monitor.position().x as f64 / scale;
            let y = monitor.position().y as f64 / scale;
            let width = size.width as f64 / scale;
            return (x + (width - w) / 2.0, y);
        }
    }
    if let Some(monitor) = app.primary_monitor().ok().flatten() {
        let size = monitor.size();
        let scale = monitor.scale_factor();
        let x = monitor.position().x as f64 / scale;
        let y = monitor.position().y as f64 / scale;
        let width = size.width as f64 / scale;
        return (x + (width - w) / 2.0, y);
    }
    (100.0, 0.0)
}

fn ensure_overlay(app: &AppHandle) -> Option<WebviewWindow> {
    if let Some(win) = app.get_webview_window("presence") { return Some(win); }
    let (w, h) = box_size();
    let (x, y) = overlay_position(app);
    crate::shell::service_window(app, "presence", "?mode=presence&size=m", w, h, Some(x), Some(y))
}

fn send_event(app: &AppHandle, label: &str, event: &str, payload: Value) {
    if let Some(win) = app.get_webview_window(label) {
        let _ = win.emit(event, payload);
    } else {
        let _ = app.emit(event, payload);
    }
}

fn broadcast_state(app: &AppHandle) {
    let value = { state_value(&lock()) };
    for label in ["main", "presence"] {
        if let Some(win) = app.get_webview_window(label) {
            let _ = win.emit("presence:state", value.clone());
        }
    }
}

fn sync_overlay(app: &AppHandle) {
    let (want, loaded, locked) = {
        let s = lock();
        (s.want_overlay, s.overlay_loaded, crate::facelock::is_enabled_locked())
    };
    let Some(win) = app.get_webview_window("presence") else { return; };
    let should = want && loaded && !locked;
    let on_screen = lock().overlay_on_screen;
    if should && !on_screen {
        let (w, h) = box_size();
        let (x, y) = overlay_position(app);
        let _ = win.set_size(tauri::LogicalSize::new(w, h));
        let _ = win.set_position(tauri::LogicalPosition::new(x, y));
        let _ = win.show();
        let _ = win.set_always_on_top(true);
        let _ = win.set_ignore_cursor_events(true);
        lock().overlay_on_screen = true;
        send_event(app, "presence", "presence:visible", json!({ "visible": true }));
    } else if !should && on_screen {
        {
            let mut s = lock();
            s.overlay_on_screen = false;
            s.pointer_inside = false;
        }
        send_event(app, "presence", "presence:visible", json!({ "visible": false }));
        let app2 = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(HIDE_ANIMATION_MS));
            let s = lock();
            if s.overlay_on_screen { return; }
            drop(s);
            if let Some(win) = app2.get_webview_window("presence") { let _ = win.hide(); }
        });
    }
    send_wallpaper_focus(app);
    refresh_wallpaper_active(app);
}

fn set_interactive(app: &AppHandle, interactive: bool) {
    lock().pointer_inside = interactive;
    if let Some(win) = app.get_webview_window("presence") {
        let _ = win.set_ignore_cursor_events(!interactive);
    }
}

fn open_main(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
    {
        let mut s = lock();
        s.background = false;
        s.want_overlay = false;
    }
    sync_overlay(app);
}

fn present_for_background(app: &AppHandle) {
    let (background, ready, locked) = {
        let s = lock();
        (s.background, s.host_ready, crate::facelock::is_enabled_locked())
    };
    if !background || !ready || locked { return; }
    {
        let mut s = lock();
        s.want_overlay = true;
    }
    if ensure_overlay(app).is_none() {
        lock().want_overlay = false;
        return;
    }
    eprintln!("[Presence] floating overlay opened (background)");
    sync_overlay(app);
}

fn set_prefs(app: &AppHandle, patch: &Value) -> Value {
    let before_enabled;
    {
        let mut s = lock();
        before_enabled = s.prefs.enabled;
        if let Some(enabled) = patch.get("enabled").and_then(|v| v.as_bool()) { s.prefs.enabled = enabled; }
        if let Some(wallpaper) = patch.get("wallpaper").and_then(|v| v.as_bool()) { s.prefs.wallpaper = wallpaper && cfg!(windows); }
        s.prefs.save();
        let turned_off = patch.get("enabled").and_then(|v| v.as_bool()) == Some(false) && (before_enabled || s.background);
        if turned_off {
            s.background = false;
            s.want_overlay = false;
        }
    }
    sync_overlay(app);
    let (want_wallpaper, status) = { let s = lock(); (s.prefs.wallpaper, s.wallpaper_status.clone()) };
    if !want_wallpaper {
        stop_wallpaper(app);
    } else if status != "on" && status != "starting" {
        start_wallpaper(app);
    }
    broadcast_state(app);
    state_value(&lock())
}

// ════════════════════════════════════════════════════════════════════════════
//  Living wallpaper lifecycle
// ════════════════════════════════════════════════════════════════════════════

fn broadcast_state_now(app: &AppHandle) { broadcast_state(app); }

fn send_wallpaper(app: &AppHandle, event: &str, payload: Value) {
    if let Some(win) = app.get_webview_window("wallpaper") {
        let _ = win.emit(event, payload);
    }
}

fn fail_wallpaper(app: &AppHandle, reason: &str) {
    let win = app.get_webview_window("wallpaper");
    {
        let mut s = lock();
        s.wallpaper_status = "error".into();
        s.wallpaper_error = Some(reason.to_string());
        s.prefs.wallpaper = false;
        s.prefs.save();
        s.wallpaper_active = false;
        s.wallpaper_loaded = false;
        s.wallpaper_closing = win.is_some();
    }
    if let Some(win) = win { let _ = win.destroy(); }
    broadcast_state_now(app);
}

fn start_wallpaper(app: &AppHandle) {
    if !cfg!(windows) { fail_wallpaper(app, "unsupported"); return; }
    let pref = lock().prefs.wallpaper;
    if !pref { return; }
    {
        let mut s = lock();
        s.wallpaper_status = "starting".into();
        s.wallpaper_error = None;
        s.wallpaper_loaded = false;
    }
    broadcast_state_now(app);
    if app.get_webview_window("wallpaper").is_none() && crate::shell::wallpaper_window(app).is_none() {
        fail_wallpaper(app, "window");
        return;
    }
    // Page load hote hi "presence:wallpaper-ready" aata hai -> attach_wallpaper.
}

fn stop_wallpaper(app: &AppHandle) {
    let win = app.get_webview_window("wallpaper");
    {
        let mut s = lock();
        s.wallpaper_closing = win.is_some();
        s.wallpaper_status = "off".into();
        s.wallpaper_error = None;
        s.wallpaper_active = false;
        s.wallpaper_loaded = false;
        s.wallpaper_retries = 0;
    }
    if let Some(win) = win { let _ = win.destroy(); }
    broadcast_state_now(app);
}

fn hwnd_of(win: &WebviewWindow) -> Option<isize> {
    #[cfg(windows)]
    {
        if let Ok(hwnd) = win.hwnd() { return Some(hwnd.0 as isize); }
    }
    let _ = win;
    None
}

fn attach_wallpaper(app: &AppHandle) {
    #[cfg(not(windows))]
    { fail_wallpaper(app, "unsupported"); }
    #[cfg(windows)]
    {
        let Some(win) = app.get_webview_window("wallpaper") else { fail_wallpaper(app, "window"); return; };
        let Some(hwnd) = hwnd_of(&win) else { fail_wallpaper(app, "no_window"); return; };
        let _ = win.show();
        let _ = win.set_ignore_cursor_events(true);
        match win::attach(hwnd) {
            Ok(mode) => {
                {
                    let mut s = lock();
                    s.wallpaper_status = "on".into();
                    s.wallpaper_retries = 0;
                    s.wallpaper_loaded = true;
                }
                let value = state_value(&lock());
                send_wallpaper(app, "presence:state", value);
                if let Some(snapshot) = lock().snapshot.clone() {
                    send_wallpaper(app, "presence:snapshot", snapshot);
                }
                send_wallpaper_layout(app);
                send_wallpaper_focus(app);
                send_wallpaper_power(app);
                refresh_wallpaper_active(app);
                broadcast_state_now(app);
                eprintln!("[Presence] Living wallpaper laga ({mode}).");
            }
            Err(error) => {
                fail_wallpaper(app, error);
            }
        }
    }
}

/// Explorer restart / wallpaper badalne par Windows hamari window bhi mita deta hai.
pub fn on_wallpaper_closed(app: &AppHandle) {
    let (closing, pref, retries) = {
        let mut s = lock();
        let closing = s.wallpaper_closing;
        s.wallpaper_closing = false;
        s.wallpaper_loaded = false;
        s.wallpaper_active = false;
        (closing, s.prefs.wallpaper, s.wallpaper_retries)
    };
    if closing { return; }
    if !pref {
        {
            let mut s = lock();
            if s.wallpaper_status != "error" { s.wallpaper_status = "off".into(); }
        }
        broadcast_state_now(app);
        return;
    }
    if retries >= 3 { fail_wallpaper(app, "lost"); return; }
    {
        let mut s = lock();
        s.wallpaper_retries += 1;
        s.wallpaper_status = "starting".into();
    }
    broadcast_state_now(app);
    let app2 = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(2500));
        start_wallpaper(&app2);
    });
}

fn virtual_screen(app: &AppHandle) -> Option<(i32, i32, i32, i32, Vec<(i32, i32, i32, i32, bool)>)> {
    let monitors = app.available_monitors().ok()?;
    if monitors.is_empty() { return None; }
    let primary = app.primary_monitor().ok().flatten().map(|m| *m.position());
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    let mut displays = Vec::new();
    for monitor in &monitors {
        let p = monitor.position();
        let s = monitor.size();
        let w = s.width as i32;
        let h = s.height as i32;
        min_x = min_x.min(p.x);
        min_y = min_y.min(p.y);
        max_x = max_x.max(p.x + w);
        max_y = max_y.max(p.y + h);
        displays.push((p.x, p.y, w, h, Some(*p) == primary));
    }
    Some((min_x, min_y, max_x - min_x, max_y - min_y, displays))
}

fn send_wallpaper_layout(app: &AppHandle) {
    let Some((vx, vy, vw, vh, displays)) = virtual_screen(app) else { return; };
    if vw <= 0 || vh <= 0 { return; }
    let displays: Vec<Value> = displays.iter().map(|(x, y, w, h, primary)| json!({
        "x": (*x - vx) as f64 / vw as f64,
        "y": (*y - vy) as f64 / vh as f64,
        "width": *w as f64 / vw as f64,
        "height": *h as f64 / vh as f64,
        "primary": primary,
    })).collect();
    send_wallpaper(app, "presence:wallpaper-layout", json!({ "width": vw, "height": vh, "displays": displays }));
}

fn send_wallpaper_focus(app: &AppHandle) {
    let Some((vx, vy, vw, vh, displays)) = virtual_screen(app) else { return; };
    if vw <= 0 || vh <= 0 { return; }
    let on_screen = lock().overlay_on_screen;
    let bounds = if on_screen {
        app.get_webview_window("presence").and_then(|win| {
            let pos = win.outer_position().ok()?;
            let size = win.outer_size().ok()?;
            Some((pos.x, pos.y, size.width as i32))
        })
    } else { None };
    let (present, fx, fy) = if let Some((x, y, w)) = bounds {
        (true, x + w / 2, y + STAGE_M as i32 / 2)
    } else {
        let (px, py, pw, ph) = displays.iter().find(|d| d.4).map(|d| (d.0, d.1, d.2, d.3))
            .unwrap_or((vx, vy, vw, vh));
        (false, px + (pw as f64 * 0.7) as i32, py + (ph as f64 * 0.42) as i32)
    };
    send_wallpaper(app, "presence:wallpaper-focus", json!({
        "present": present,
        "x": (fx - vx) as f64 / vw as f64,
        "y": (fy - vy) as f64 / vh as f64,
    }));
}

fn send_wallpaper_power(app: &AppHandle) {
    #[cfg(windows)]
    let battery = win::on_battery();
    #[cfg(not(windows))]
    let battery = false;
    send_wallpaper(app, "presence:wallpaper-power", json!({ "battery": battery }));
}

fn refresh_wallpaper_active(app: &AppHandle) {
    let active = {
        let s = lock();
        s.wallpaper_status == "on" && !crate::facelock::is_enabled_locked()
    };
    let changed = {
        let mut s = lock();
        if s.wallpaper_active == active { false } else { s.wallpaper_active = active; true }
    };
    if changed { send_wallpaper(app, "presence:wallpaper-active", json!({ "active": active })); }
}

fn main_minimized(app: &AppHandle) -> bool {
    app.get_webview_window("main").and_then(|w| w.is_minimized().ok()).unwrap_or(false)
}

/// Called by the shell whenever the main window changes (minimize / restore / show).
pub fn on_main_window_event(app: &AppHandle) {
    let minimized = main_minimized(app);
    let (enabled, ready) = { let s = lock(); (s.prefs.enabled, s.host_ready) };
    if minimized && enabled && ready && !crate::facelock::is_enabled_locked() {
        {
            let mut s = lock();
            s.want_overlay = true;
        }
        if ensure_overlay(app).is_some() {
            sync_overlay(app);
        } else {
            lock().want_overlay = false;
        }
    } else if !minimized {
        let mut s = lock();
        if s.want_overlay && !s.background {
            s.want_overlay = false;
            drop(s);
            sync_overlay(app);
            return;
        }
    }
}

pub async fn dispatch(
    app: &AppHandle,
    _window: &WebviewWindow,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    match channel {
        "presence:get-state" => Some(Ok(state_value(&lock()))),
        "presence:set-prefs" => {
            let patch = args.first().cloned().unwrap_or(Value::Null);
            Some(Ok(set_prefs(app, &patch)))
        }
        "presence:go-desktop" => {
            {
                let mut s = lock();
                s.prefs.enabled = true;
                s.prefs.save();
            }
            if let Some(win) = app.get_webview_window("main") { let _ = win.minimize(); }
            on_main_window_event(app);
            Some(Ok(state_value(&lock())))
        }
        "presence:host-ready" => {
            let ready = args.first().and_then(|v| v.as_bool()).unwrap_or(false);
            let (was, want) = {
                let mut s = lock();
                let was = s.host_ready;
                s.host_ready = ready;
                if !ready && s.want_overlay { s.want_overlay = false; }
                (was, s.want_overlay)
            };
            if was != ready {
                sync_overlay(app);
                if ready {
                    let background = lock().background;
                    if background { present_for_background(app); }
                    else if main_minimized(app) { on_main_window_event(app); }
                }
            } else if !ready && want {
                sync_overlay(app);
            }
            send_event(app, "main", "presence:host-config", json!({ "hostReady": ready }));
            Some(Ok(Value::Null))
        }
        "presence:snapshot" => {
            let snapshot = args.first().cloned().unwrap_or(Value::Null);
            if snapshot.is_object() {
                lock().snapshot = Some(snapshot.clone());
                send_event(app, "presence", "presence:snapshot", snapshot);
            }
            Some(Ok(Value::Null))
        }
        "presence:frame" => {
            let frame = args.first().cloned().unwrap_or(Value::Null);
            if frame.is_object() {
                let on_screen = lock().overlay_on_screen;
                if on_screen { send_event(app, "presence", "presence:frame", frame); }
            }
            Some(Ok(Value::Null))
        }
        "presence:overlay-ready" => {
            {
                let mut s = lock();
                s.overlay_loaded = true;
            }
            send_event(app, "presence", "presence:state", state_value(&lock()));
            if let Some(snapshot) = lock().snapshot.clone() {
                send_event(app, "presence", "presence:snapshot", snapshot);
            }
            sync_overlay(app);
            Some(Ok(Value::Null))
        }
        "presence:hit" => {
            let interactive = args.first().and_then(|v| v.as_bool()).unwrap_or(false);
            set_interactive(app, interactive);
            Some(Ok(Value::Null))
        }
        "presence:command" => {
            let command = args.first().cloned().unwrap_or(Value::Null);
            let kind = command.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if !["toggle", "mute", "lane", "stop-work", "settings", "ptt"].contains(&kind) {
                return Some(Ok(Value::Null));
            }
            if kind == "settings" { open_main(app); }
            let mut forwarded = json!({ "type": kind });
            if let Some(lane) = command.get("lane") { forwarded["lane"] = lane.clone(); }
            if kind == "ptt" {
                let state = command.get("state").and_then(|v| v.as_str()).unwrap_or("");
                if state != "down" && state != "up" { return Some(Ok(Value::Null)); }
                forwarded["state"] = json!(state);
                forwarded["held"] = json!(command.get("held").and_then(|v| v.as_f64()).unwrap_or(0.0).clamp(0.0, 600_000.0));
            }
            send_event(app, "main", "presence:command", forwarded);
            Some(Ok(Value::Null))
        }
        "presence:open-main" => {
            open_main(app);
            Some(Ok(Value::Null))
        }
        "presence:wallpaper-ready" => {
            if _window.label() == "wallpaper" {
                attach_wallpaper(app);
                Some(Ok(json!({ "ok": true })))
            } else {
                Some(Ok(json!({ "ok": false, "reason": "not_wallpaper" })))
            }
        }
        _ => None,
    }
}

/// Watches the main window's minimized state (Tauri has no minimize event) and
/// shows/hides the floating overlay accordingly. Called once from the shell.
pub fn boot(app: &AppHandle) {
    let handle = app.clone();
    std::thread::spawn(move || {
        // Wallpaper ko app ke chalne ke baad thora waqt do (UI server + window).
        std::thread::sleep(std::time::Duration::from_millis(3000));
        if lock().prefs.wallpaper { start_wallpaper(&handle); }
        let mut was_minimized = main_minimized(&handle);
        loop {
            std::thread::sleep(std::time::Duration::from_millis(2000));
            let minimized = main_minimized(&handle);
            if minimized != was_minimized {
                was_minimized = minimized;
                on_main_window_event(&handle);
            }
        }
    });
}

/// Quiet start: the main window is hidden and the floating presence is the face.
pub fn set_background(app: &AppHandle, on: bool) {
    {
        let mut s = lock();
        if s.background == on { return; }
        s.background = on;
    }
    if on { present_for_background(app); }
}

/// Face Lock engaged: hide the overlay immediately.
pub fn handle_lock(app: &AppHandle) {
    {
        let mut s = lock();
        if !s.want_overlay { return; }
        s.want_overlay = false;
    }
    sync_overlay(app);
}

/// The Windows session was unlocked again: bring the floating presence back if
/// the app is still in the background or minimized.
pub fn resume_after_unlock(app: &AppHandle) {
    let (background, enabled) = { let s = lock(); (s.background, s.prefs.enabled) };
    if background {
        present_for_background(app);
    } else if enabled && main_minimized(app) {
        on_main_window_event(app);
    }
}

pub fn shutdown(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("wallpaper") { let _ = win.destroy(); }
    if let Some(win) = app.get_webview_window("presence") { let _ = win.close(); }
}
