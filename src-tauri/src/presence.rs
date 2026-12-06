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
        "supported": { "overlay": true, "wallpaper": false },
        "overlay": s.want_overlay,
        "wallpaper": { "status": "unsupported", "error": "The living wallpaper helper is not ported." },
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
    let before_wallpaper;
    {
        let mut s = lock();
        before_enabled = s.prefs.enabled;
        before_wallpaper = s.prefs.wallpaper;
        if let Some(enabled) = patch.get("enabled").and_then(|v| v.as_bool()) { s.prefs.enabled = enabled; }
        if let Some(wallpaper) = patch.get("wallpaper").and_then(|v| v.as_bool()) { s.prefs.wallpaper = wallpaper && false; }
        s.prefs.save();
        let turned_off = patch.get("enabled").and_then(|v| v.as_bool()) == Some(false) && (before_enabled || s.background);
        if turned_off {
            s.background = false;
            s.want_overlay = false;
        }
    }
    let _ = (before_wallpaper,);
    sync_overlay(app);
    broadcast_state(app);
    state_value(&lock())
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
        "presence:wallpaper-ready" => Some(Ok(json!({ "ok": false, "reason": "unsupported" }))),
        _ => None,
    }
}

/// Watches the main window's minimized state (Tauri has no minimize event) and
/// shows/hides the floating overlay accordingly. Called once from the shell.
pub fn boot(app: &AppHandle) {
    let handle = app.clone();
    std::thread::spawn(move || {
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
    if let Some(win) = app.get_webview_window("presence") { let _ = win.close(); }
}
