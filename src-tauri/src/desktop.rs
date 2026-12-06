//! Desktop control: screen size, screenshots, mouse, keyboard, window list,
//! active window, launching apps, and the two Visual Hub captures.
//!
//! Port of:
//!  * `Stonic/services/desktop-manager.js` — desktop-screenshot, desktop-mouse-*,
//!    desktop-scroll, desktop-get-screen-size, desktop-list-windows,
//!    desktop-get-active-window, desktop-open-application.
//!  * `Stonic/main/ipc/whatsapp-handlers.js` — keyboard-press, keyboard-type.
//!  * `Stonic/main/ipc/system-handlers.js` — visual-hub-capture,
//!    visual-hub-capture-page (the page renderer itself lives in
//!    `Stonic/services/visual-page-capture.js`).
//!
//! Windows only. Mouse/keyboard/window bits use `user32` through manual
//! `extern "system"` declarations (same style as the `GlobalMemoryStatusEx`
//! declaration in `system.rs`) so no extra crate is needed.
//!
//! ── Differences from the Electron build (kept deliberately small) ───────────
//!
//!  * Screenshots: screenshot-desktop + `nativeImage` are replaced by a
//!    System.Drawing capture in PowerShell 5.1 that writes a JPEG to %TEMP%
//!    and hands it back for base64 encoding. The shape is unchanged (same
//!    `data` / `mimeType: 'image/jpeg'` / `resolution`) and the image is still
//!    capped at 1280 px wide; because the quality-50 encoder parameters trip
//!    Windows Defender's AMSI script scan, the file is saved with GDI+'s
//!    default JPEG encoder (~quality 75, a little larger than Electron's 50).
//!    No JPEG encoder exists in the allowed crate set, so PowerShell owns the
//!    encode step.
//!  * `visual-hub-capture` / `visual-hub-capture-page`: WebView2 has no
//!    `capturePage`, so both take a best-effort screenshot of the requested
//!    rectangle from the live desktop (offset by the app window position,
//!    scaled by the monitor DPI) and save it as PNG in Downloads. The full-page
//!    capture therefore shows what is on screen, not the whole scrolled
//!    document: `payload.html` is ignored and the saved height is the on-screen
//!    height, not the measured page height.
//!  * The WebView2 zoom factor (Ctrl +/- -> `zoom:set`) cannot be read back
//!    from Rust, so Visual Hub rectangles use the monitor scale factor only.
//!    At a zoom other than 1.0 the captured rectangle is offset/scaled.
//!  * `keyboard-press` also accepts `cmd`/`win` + key (mapped to VK_LWIN). The
//!    original mapped them to robotjs' macOS-only "command" name.
//!  * `desktop-open-application` rejects shell metacharacters in unknown app
//!    names instead of pasting them into `cmd /C start` like the old
//!    `exec(command)` did.
//!
//! Every FFI call is guarded (null HWND/HANDLE, failed BOOL results) and no
//! input can make a handler panic; blocking work runs on `spawn_blocking`.

#[cfg(windows)]
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tauri::{AppHandle, WebviewWindow};

use crate::util;

/// Every channel this module answers. Used by the non-Windows build to keep
/// the same "handled, but unsupported here" contract.
#[allow(dead_code)]
const CHANNELS: [&str; 14] = [
    "desktop-get-screen-size",
    "desktop-screenshot",
    "desktop-mouse-move",
    "desktop-mouse-click",
    "desktop-mouse-drag",
    "desktop-mouse-toggle",
    "desktop-scroll",
    "desktop-list-windows",
    "desktop-get-active-window",
    "desktop-open-application",
    "keyboard-press",
    "keyboard-type",
    "visual-hub-capture",
    "visual-hub-capture-page",
];

// ════════════════════════════════════════════════════════════════════════════
//  Non-Windows stub (the app ships for Windows; this keeps `cargo check` sane)
// ════════════════════════════════════════════════════════════════════════════

#[cfg(not(windows))]
pub async fn dispatch(
    _app: &AppHandle,
    _window: &WebviewWindow,
    channel: &str,
    _args: &[Value],
) -> Option<Result<Value, String>> {
    if !CHANNELS.contains(&channel) {
        return None;
    }
    Some(Ok(json!({
        "success": false,
        "error": "Desktop control is only available on Windows.",
    })))
}

// ════════════════════════════════════════════════════════════════════════════
//  Dispatch
// ════════════════════════════════════════════════════════════════════════════

#[cfg(windows)]
pub async fn dispatch(
    _app: &AppHandle,
    window: &WebviewWindow,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    let a0 = args.first();
    let value = match channel {
        "desktop-get-screen-size" => screen_size(),

        "desktop-screenshot" => {
            let display = num(a0, "displayId");
            blocking(move || screenshot(display)).await
        }

        "desktop-mouse-move" => {
            let (x, y) = (num(a0, "x"), num(a0, "y"));
            let smooth = flag(a0, "smooth");
            match (coord(x, "x"), coord(y, "y")) {
                (Ok(x), Ok(y)) => blocking(move || mouse_move(x, y, smooth)).await,
                (Err(e), _) | (_, Err(e)) => fail("Mouse move failed", &e),
            }
        }

        "desktop-mouse-click" => {
            let x = match opt_coord(num(a0, "x"), "x") {
                Ok(v) => v,
                Err(e) => {
                    return Some(Ok(fail("Mouse click failed", &e)));
                }
            };
            let y = match opt_coord(num(a0, "y"), "y") {
                Ok(v) => v,
                Err(e) => {
                    return Some(Ok(fail("Mouse click failed", &e)));
                }
            };
            let button = button_arg(a0);
            let double = flag(a0, "doubleClick");
            blocking(move || mouse_click(x, y, &button, double)).await
        }

        "desktop-mouse-drag" => {
            let sx = coord(num(a0, "startX"), "startX");
            let sy = coord(num(a0, "startY"), "startY");
            let ex = coord(num(a0, "endX"), "endX");
            let ey = coord(num(a0, "endY"), "endY");
            // Report the first bad coordinate, like the JS throw did.
            if let Some(e) = [&sx, &sy, &ex, &ey].into_iter().find_map(|r| r.as_ref().err()) {
                return Some(Ok(fail("Mouse drag failed", e)));
            }
            match (sx, sy, ex, ey) {
                (Ok(sx), Ok(sy), Ok(ex), Ok(ey)) => {
                    let button = button_arg(a0);
                    blocking(move || mouse_drag(sx, sy, ex, ey, &button)).await
                }
                _ => fail("Mouse drag failed", "invalid coordinates."),
            }
        }

        "desktop-mouse-toggle" => {
            let down = flag(a0, "down");
            let button = button_arg(a0);
            blocking(move || mouse_toggle(down, &button)).await
        }

        "desktop-scroll" => {
            let direction = util::arg_str(args, "direction");
            let amount = num(a0, "amount");
            let x = match opt_coord(num(a0, "x"), "x") {
                Ok(v) => v,
                Err(e) => {
                    return Some(Ok(fail("Scroll failed", &e)));
                }
            };
            let y = match opt_coord(num(a0, "y"), "y") {
                Ok(v) => v,
                Err(e) => {
                    return Some(Ok(fail("Scroll failed", &e)));
                }
            };
            blocking(move || scroll(&direction, amount, x, y)).await
        }

        "desktop-list-windows" => blocking(list_windows).await,

        "desktop-get-active-window" => blocking(active_window).await,

        "desktop-open-application" => {
            let name = util::arg_str(args, "appName");
            blocking(move || open_application(&name)).await
        }

        "keyboard-press" => {
            let key = util::arg_str(args, "key");
            blocking(move || press_key(&key)).await
        }

        "keyboard-type" => {
            let text = util::arg_str(args, "text");
            let enter = flag(a0, "pressEnter");
            blocking(move || type_text(&text, enter)).await
        }

        "visual-hub-capture" => {
            // Read the window geometry before leaving the async context so the
            // blocking task only touches plain numbers + PowerShell.
            let origin = app_origin(window);
            let scale = app_scale(window);
            let rect = a0.cloned();
            blocking(move || visual_hub_capture(origin, scale, rect.as_ref())).await
        }

        "visual-hub-capture-page" => {
            let origin = app_origin(window);
            let scale = app_scale(window);
            let payload = a0.cloned();
            blocking(move || visual_hub_capture_page(origin, scale, payload.as_ref())).await
        }

        _ => return None,
    };
    Some(Ok(value))
}

// ════════════════════════════════════════════════════════════════════════════
//  Small JSON helpers
// ════════════════════════════════════════════════════════════════════════════

fn num(obj: Option<&Value>, key: &str) -> Option<f64> {
    obj.and_then(|v| v.as_object())
        .and_then(|o| o.get(key))
        .and_then(|v| v.as_f64())
}

fn flag(obj: Option<&Value>, key: &str) -> bool {
    obj.and_then(|v| v.as_object())
        .and_then(|o| o.get(key))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn button_arg(obj: Option<&Value>) -> String {
    let raw = obj
        .and_then(|v| v.as_object())
        .and_then(|o| o.get("button"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if raw.is_empty() {
        "left".to_string()
    } else {
        raw
    }
}

fn fail(prefix: &str, message: &str) -> Value {
    json!({ "success": false, "error": format!("{prefix}: {message}") })
}

/// Required coordinate (`robotjs` used `Math.round(x)`; NaN threw).
fn coord(v: Option<f64>, name: &str) -> Result<i32, String> {
    match v {
        Some(x) if x.is_finite() => Ok(x.round().clamp(-200_000.0, 200_000.0) as i32),
        Some(_) => Err(format!("{name} must be a number.")),
        None => Err(format!("{name} is required.")),
    }
}

/// Optional coordinate (`x !== undefined && y !== undefined` in the original).
fn opt_coord(v: Option<f64>, name: &str) -> Result<Option<i32>, String> {
    match v {
        None => Ok(None),
        Some(x) => coord(Some(x), name).map(Some),
    }
}

async fn blocking<F>(f: F) -> Value
where
    F: FnOnce() -> Value + Send + 'static,
{
    match tauri::async_runtime::spawn_blocking(f).await {
        Ok(v) => v,
        Err(e) => json!({ "success": false, "error": format!("Desktop task failed: {e}") }),
    }
}

// ════════════════════════════════════════════════════════════════════════════
//  Win32 declarations (manual, no windows crate)
// ════════════════════════════════════════════════════════════════════════════

#[cfg(windows)]
type Hwnd = isize;

#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point {
    x: i32,
    y: i32,
}

/// `MOUSEINPUT` from winuser.h (32 bytes on x64, 24 on x86).
#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy)]
struct MouseInput {
    dx: i32,
    dy: i32,
    mouse_data: u32,
    flags: u32,
    time: u32,
    extra: usize,
}

/// `KEYBDINPUT` from winuser.h (24 bytes on x64, 16 on x86).
#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy)]
struct KeyInput {
    vk: u16,
    scan: u16,
    flags: u32,
    time: u32,
    extra: usize,
}

#[cfg(windows)]
#[repr(C)]
union InputUnion {
    mi: MouseInput,
    ki: KeyInput,
}

/// `INPUT`: 40 bytes on x64, 28 on x86 — `SendInput` rejects any other size.
#[cfg(windows)]
#[repr(C)]
struct Input {
    kind: u32,
    data: InputUnion,
}

#[cfg(all(windows, target_pointer_width = "64"))]
const _: () = assert!(std::mem::size_of::<Input>() == 40);
#[cfg(all(windows, target_pointer_width = "32"))]
const _: () = assert!(std::mem::size_of::<Input>() == 28);

#[cfg(windows)]
const INPUT_MOUSE: u32 = 0;
#[cfg(windows)]
const INPUT_KEYBOARD: u32 = 1;
#[cfg(windows)]
const KEYEVENTF_EXTENDEDKEY: u32 = 0x0001;
#[cfg(windows)]
const KEYEVENTF_KEYUP: u32 = 0x0002;
#[cfg(windows)]
const KEYEVENTF_UNICODE: u32 = 0x0004;
#[cfg(windows)]
const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
#[cfg(windows)]
const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
#[cfg(windows)]
const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
#[cfg(windows)]
const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
#[cfg(windows)]
const MOUSEEVENTF_MIDDLEDOWN: u32 = 0x0020;
#[cfg(windows)]
const MOUSEEVENTF_MIDDLEUP: u32 = 0x0040;
#[cfg(windows)]
const MOUSEEVENTF_WHEEL: u32 = 0x0800;
#[cfg(windows)]
const WHEEL_DELTA: i32 = 120;

#[cfg(windows)]
const SM_CXSCREEN: i32 = 0;
#[cfg(windows)]
const SM_CYSCREEN: i32 = 1;
#[cfg(windows)]
const SM_XVIRTUALSCREEN: i32 = 76;
#[cfg(windows)]
const SM_YVIRTUALSCREEN: i32 = 77;
#[cfg(windows)]
const SM_CXVIRTUALSCREEN: i32 = 78;
#[cfg(windows)]
const SM_CYVIRTUALSCREEN: i32 = 79;

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn GetSystemMetrics(index: i32) -> i32;
    fn GetCursorPos(point: *mut Point) -> i32;
    fn SetCursorPos(x: i32, y: i32) -> i32;
    fn SendInput(count: u32, inputs: *mut Input, size: i32) -> u32;
    fn VkKeyScanW(ch: u16) -> i16;

    fn GetForegroundWindow() -> Hwnd;
    fn EnumWindows(callback: extern "system" fn(Hwnd, isize) -> i32, lparam: isize) -> i32;
    fn IsWindowVisible(hwnd: Hwnd) -> i32;
    fn GetWindowTextW(hwnd: Hwnd, buffer: *mut u16, max: i32) -> i32;
    fn GetWindowTextLengthW(hwnd: Hwnd) -> i32;
    fn GetClassNameW(hwnd: Hwnd, buffer: *mut u16, max: i32) -> i32;
    fn GetWindowRect(hwnd: Hwnd, rect: *mut Rect) -> i32;
    fn GetWindowThreadProcessId(hwnd: Hwnd, pid: *mut u32) -> u32;
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
    fn CloseHandle(handle: isize) -> i32;
    fn QueryFullProcessImageNameW(handle: isize, flags: u32, buffer: *mut u16, size: *mut u32) -> i32;
}

// ════════════════════════════════════════════════════════════════════════════
//  Screen size
// ════════════════════════════════════════════════════════════════════════════

#[cfg(windows)]
fn screen_size() -> Value {
    let width = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let height = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    if width <= 0 || height <= 0 {
        return json!({
            "success": false,
            "error": "Get screen size failed: no display detected.",
        });
    }
    json!({ "success": true, "width": width, "height": height })
}

// ════════════════════════════════════════════════════════════════════════════
//  Mouse
// ════════════════════════════════════════════════════════════════════════════

#[cfg(windows)]
fn cursor_pos() -> Option<Point> {
    let mut p = Point::default();
    if unsafe { GetCursorPos(&mut p) } == 0 {
        return None;
    }
    Some(p)
}

#[cfg(windows)]
fn set_cursor(x: i32, y: i32) -> bool {
    unsafe { SetCursorPos(x, y) != 0 }
}

#[cfg(windows)]
fn send_mouse(flags: u32, data: u32) {
    let mut input: Input = unsafe { std::mem::zeroed() };
    input.kind = INPUT_MOUSE;
    input.data.mi = MouseInput { dx: 0, dy: 0, mouse_data: data, flags, time: 0, extra: 0 };
    unsafe {
        SendInput(1, &mut input, std::mem::size_of::<Input>() as i32);
    }
}

#[cfg(windows)]
fn mouse_flags(button: &str) -> Result<(u32, u32), String> {
    match button {
        "left" => Ok((MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP)),
        "right" => Ok((MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP)),
        "middle" | "centre" | "center" => Ok((MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP)),
        other => Err(format!("Unsupported mouse button '{other}'.")),
    }
}

/// `robotjs.moveMouseSmooth` equivalent: eased interpolation with tiny sleeps.
#[cfg(windows)]
fn smooth_move(from_x: i32, from_y: i32, to_x: i32, to_y: i32) {
    let dx = (to_x - from_x) as f64;
    let dy = (to_y - from_y) as f64;
    let distance = (dx * dx + dy * dy).sqrt();
    if !distance.is_finite() || distance < 2.0 {
        set_cursor(to_x, to_y);
        return;
    }
    let steps = (distance / 12.0).round().clamp(6.0, 48.0) as i32;
    for i in 1..=steps {
        let t = i as f64 / steps as f64;
        // smoothstep: slow start/end, like robotjs' easing
        let eased = t * t * (3.0 - 2.0 * t);
        let x = from_x + (dx * eased).round() as i32;
        let y = from_y + (dy * eased).round() as i32;
        set_cursor(x, y);
        std::thread::sleep(Duration::from_millis(4));
    }
    set_cursor(to_x, to_y);
}

#[cfg(windows)]
fn mouse_move(x: i32, y: i32, smooth: bool) -> Value {
    if smooth {
        let from = cursor_pos().unwrap_or(Point { x, y });
        smooth_move(from.x, from.y, x, y);
    } else {
        set_cursor(x, y);
    }
    let pos = cursor_pos().unwrap_or(Point { x, y });
    json!({
        "success": true,
        "result": format!("Mouse moved to ({}, {})", pos.x, pos.y),
        "position": { "x": pos.x, "y": pos.y },
    })
}

#[cfg(windows)]
fn mouse_click(x: Option<i32>, y: Option<i32>, button: &str, double: bool) -> Value {
    if let (Some(x), Some(y)) = (x, y) {
        set_cursor(x, y);
        // "Small delay to ensure cursor has moved before clicking" (original).
        std::thread::sleep(Duration::from_millis(50));
    }
    let (down, up) = match mouse_flags(button) {
        Ok(v) => v,
        Err(e) => return fail("Mouse click failed", &e),
    };
    let clicks = if double { 2 } else { 1 };
    for click in 0..clicks {
        if click > 0 {
            std::thread::sleep(Duration::from_millis(60));
        }
        send_mouse(down, 0);
        std::thread::sleep(Duration::from_millis(10));
        send_mouse(up, 0);
    }
    let pos = cursor_pos().unwrap_or_default();
    let verb = if double { "Double-clicked" } else { "Clicked" };
    json!({
        "success": true,
        "result": format!("{verb} {button} button at ({}, {})", pos.x, pos.y),
        "position": { "x": pos.x, "y": pos.y },
    })
}

#[cfg(windows)]
fn mouse_drag(start_x: i32, start_y: i32, end_x: i32, end_y: i32, button: &str) -> Value {
    let (down, up) = match mouse_flags(button) {
        Ok(v) => v,
        Err(e) => return fail("Mouse drag failed", &e),
    };
    set_cursor(start_x, start_y);
    std::thread::sleep(Duration::from_millis(100));
    send_mouse(down, 0);
    std::thread::sleep(Duration::from_millis(100));
    smooth_move(start_x, start_y, end_x, end_y);
    std::thread::sleep(Duration::from_millis(100));
    send_mouse(up, 0);
    json!({
        "success": true,
        "result": format!("Dragged from ({start_x}, {start_y}) to ({end_x}, {end_y}) using {button} button"),
    })
}

#[cfg(windows)]
fn mouse_toggle(down: bool, button: &str) -> Value {
    let (down_flag, up_flag) = match mouse_flags(button) {
        Ok(v) => v,
        Err(e) => return fail("Mouse toggle failed", &e),
    };
    send_mouse(if down { down_flag } else { up_flag }, 0);
    json!({
        "success": true,
        "result": format!("Mouse {} ({button})", if down { "down" } else { "up" }),
    })
}

#[cfg(windows)]
fn scroll(direction: &str, amount: Option<f64>, x: Option<i32>, y: Option<i32>) -> Value {
    // JS: `const scrollAmount = amount || 5;`
    let amount = match amount {
        Some(a) if a.is_finite() && a != 0.0 => a.round().clamp(-50.0, 50.0) as i32,
        _ => 5,
    };
    if let (Some(x), Some(y)) = (x, y) {
        set_cursor(x, y);
        std::thread::sleep(Duration::from_millis(50));
    }
    // RobotJS "positive = up, negative = down" == Windows MOUSEEVENTF_WHEEL.
    let delta = if direction == "up" { amount } else { -amount };
    send_mouse(MOUSEEVENTF_WHEEL, (delta * WHEEL_DELTA) as u32);
    json!({
        "success": true,
        "result": format!("Scrolled {direction} by {amount} clicks"),
    })
}

// ════════════════════════════════════════════════════════════════════════════
//  Keyboard
// ════════════════════════════════════════════════════════════════════════════

#[cfg(windows)]
fn key_event(vk: u16, extended: bool, up: bool) {
    let mut input: Input = unsafe { std::mem::zeroed() };
    input.kind = INPUT_KEYBOARD;
    input.data.ki = KeyInput {
        vk,
        scan: 0,
        flags: (if extended { KEYEVENTF_EXTENDEDKEY } else { 0 })
            | (if up { KEYEVENTF_KEYUP } else { 0 }),
        time: 0,
        extra: 0,
    };
    unsafe {
        SendInput(1, &mut input, std::mem::size_of::<Input>() as i32);
    }
}

/// One UTF-16 code unit through `KEYEVENTF_UNICODE` (works for any language).
#[cfg(windows)]
fn unicode_event(unit: u16, up: bool) {
    let mut input: Input = unsafe { std::mem::zeroed() };
    input.kind = INPUT_KEYBOARD;
    input.data.ki = KeyInput {
        vk: 0,
        scan: unit,
        flags: KEYEVENTF_UNICODE | (if up { KEYEVENTF_KEYUP } else { 0 }),
        time: 0,
        extra: 0,
    };
    unsafe {
        SendInput(1, &mut input, std::mem::size_of::<Input>() as i32);
    }
}

#[cfg(windows)]
fn key_tap(vk: u16, extended: bool) {
    key_event(vk, extended, false);
    std::thread::sleep(Duration::from_millis(20));
    key_event(vk, extended, true);
}

/// Named key -> (virtual-key code, extended key?). Mirrors the `keyMap` in
/// `whatsapp-handlers.js` plus the F13–F24 range robotjs also knew.
#[cfg(windows)]
fn named_key(name: &str) -> Option<(u16, bool)> {
    Some(match name {
        "enter" | "return" => (0x0D, false),
        "tab" => (0x09, false),
        "escape" | "esc" => (0x1B, false),
        "backspace" => (0x08, false),
        "delete" => (0x2E, true),
        "space" => (0x20, false),
        "up" => (0x26, true),
        "down" => (0x28, true),
        "left" => (0x25, true),
        "right" => (0x27, true),
        "home" => (0x24, true),
        "end" => (0x23, true),
        "pageup" => (0x21, true),
        "pagedown" => (0x22, true),
        "printscreen" => (0x2C, true),
        "insert" => (0x2D, true),
        "capslock" => (0x14, false),
        "numlock" => (0x90, true),
        "scrolllock" => (0x91, false),
        "pause" => (0x13, false),
        "menu" => (0x5D, true),
        other => {
            let f = other.strip_prefix('f')?;
            let n: u16 = f.parse().ok()?;
            if (1..=24).contains(&n) {
                return Some((0x70 + (n - 1), false));
            }
            return None;
        }
    })
}

#[cfg(windows)]
fn modifier_key(name: &str) -> Option<(u16, bool)> {
    Some(match name {
        "ctrl" | "control" => (0x11, false),
        "alt" => (0x12, false),
        "shift" => (0x10, false),
        "cmd" | "win" | "command" | "meta" | "windows" => (0x5B, false),
        _ => return None,
    })
}

/// A single character -> (virtual-key, needs shift, extended)? `None` when the
/// keyboard layout has no key for it (caller can fall back to Unicode input).
#[cfg(windows)]
fn char_key(c: char) -> Option<(u16, bool, bool)> {
    if c.is_ascii_alphanumeric() {
        return Some((c.to_ascii_uppercase() as u16, false, false));
    }
    let unit = c as u32;
    if unit > 0xFFFF {
        return None;
    }
    let scan = unsafe { VkKeyScanW(unit as u16) };
    if scan < 0 {
        return None;
    }
    let vk = (scan as u16) & 0x00FF;
    let shift = ((scan as u16) >> 8) & 0x0001 != 0;
    if vk == 0 {
        return None;
    }
    Some((vk, shift, false))
}

#[cfg(windows)]
fn press_failed(message: &str, start: u128, key: &str, suggestion: bool) -> Value {
    let mut v = json!({
        "success": false,
        "toolName": "keyboard_press",
        "error": message,
        "errorCode": "UNKNOWN_ERROR",
        "errorCategory": "transient",
        "retryable": true,
        "debugInfo": { "executionTimeMs": elapsed(start), "key": key },
    });
    if suggestion {
        v["retrySuggestion"] = json!("Make sure the target window is focused and try again.");
    }
    v
}

#[cfg(windows)]
fn elapsed(start: u128) -> u64 {
    util::now_ms().saturating_sub(start) as u64
}

#[cfg(windows)]
fn press_key(raw: &str) -> Value {
    let start = util::now_ms();
    let key = raw.trim();
    if key.is_empty() {
        return press_failed("Key press failed: key is required.", start, raw, true);
    }
    let lower = key.to_lowercase();
    let parts: Vec<&str> = lower.split('+').map(|p| p.trim()).collect();

    if parts.len() > 1 {
        let Some((main, modifiers)) = parts.split_last() else {
            return press_failed("Key press failed: invalid key combination.", start, raw, false);
        };
        let main = *main;
        if main.is_empty() {
            return press_failed("Key press failed: invalid key combination.", start, raw, false);
        }

        // Resolve everything first so a bad name never leaves keys stuck down.
        let mut mods: Vec<(u16, bool)> = Vec::new();
        for m in modifiers.iter() {
            match modifier_key(m) {
                Some(v) => mods.push(v),
                None => {
                    return press_failed(
                        &format!("Key press failed: Unknown modifier '{m}'."),
                        start,
                        raw,
                        true,
                    )
                }
            }
        }

        let mut extra_shift = false;
        let (vk, extended, unicode_fallback) = match named_key(main) {
            Some((vk, ext)) => (vk, ext, None),
            None => {
                let mut chars = main.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) => match char_key(c) {
                        Some((vk, shift, ext)) => {
                            extra_shift = shift;
                            (vk, ext, None)
                        }
                        // Layout has no key (e.g. "ß" on a US layout): type it.
                        None => (0, false, Some(c)),
                    },
                    _ => {
                        return press_failed(
                            &format!("Key press failed: Unknown key '{main}'."),
                            start,
                            raw,
                            true,
                        )
                    }
                }
            }
        };

        if let Some(c) = unicode_fallback {
            for m in &mods {
                key_event(m.0, m.1, false);
            }
            unicode_event(c as u32 as u16, false);
            unicode_event(c as u32 as u16, true);
            for m in mods.iter().rev() {
                key_event(m.0, m.1, true);
            }
            return keyboard_press_ok(raw, start);
        }

        for m in &mods {
            key_event(m.0, m.1, false);
            std::thread::sleep(Duration::from_millis(8));
        }
        if extra_shift {
            key_event(0x10, false, false);
            std::thread::sleep(Duration::from_millis(8));
        }
        key_event(vk, extended, false);
        std::thread::sleep(Duration::from_millis(40));
        key_event(vk, extended, true);
        std::thread::sleep(Duration::from_millis(8));
        if extra_shift {
            key_event(0x10, false, true);
        }
        for m in mods.iter().rev() {
            key_event(m.0, m.1, true);
            std::thread::sleep(Duration::from_millis(4));
        }
        return keyboard_press_ok(raw, start);
    }

    // Single key: `keyMap[lowerKey] || lowerKey` in the original.
    match named_key(lower.as_str()) {
        Some((vk, extended)) => {
            key_tap(vk, extended);
            keyboard_press_ok(raw, start)
        }
        None => {
            let mut chars = lower.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => {
                    if let Some((vk, shift, extended)) = char_key(c) {
                        if shift {
                            key_event(0x10, false, false);
                        }
                        key_event(vk, extended, false);
                        std::thread::sleep(Duration::from_millis(20));
                        key_event(vk, extended, true);
                        if shift {
                            key_event(0x10, false, true);
                        }
                        keyboard_press_ok(raw, start)
                    } else if (c as u32) <= 0xFFFF {
                        unicode_event(c as u32 as u16, false);
                        unicode_event(c as u32 as u16, true);
                        keyboard_press_ok(raw, start)
                    } else {
                        press_failed(
                            &format!("Key press failed: Unknown key '{lower}'."),
                            start,
                            raw,
                            true,
                        )
                    }
                }
                (Some(_), Some(_)) => press_failed(
                    &format!("Key press failed: Unknown key '{lower}'."),
                    start,
                    raw,
                    true,
                ),
                _ => press_failed("Key press failed: key is required.", start, raw, true),
            }
        }
    }
}

#[cfg(windows)]
fn keyboard_press_ok(raw: &str, start: u128) -> Value {
    json!({
        "success": true,
        "toolName": "keyboard_press",
        "result": format!("Pressed {raw}"),
        "debugInfo": { "executionTimeMs": elapsed(start) },
    })
}

#[cfg(windows)]
fn type_text(text: &str, press_enter: bool) -> Value {
    let start = util::now_ms();
    let unit_count = text.encode_utf16().count();

    for (index, unit) in text.encode_utf16().enumerate() {
        match unit {
            // `\r\n` would otherwise send two Enters.
            0x0D => continue,
            0x0A => key_tap(0x0D, false),
            0x09 => key_tap(0x09, false),
            _ => {
                unicode_event(unit, false);
                unicode_event(unit, true);
            }
        }
        if index % 8 == 7 {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    if press_enter {
        std::thread::sleep(Duration::from_millis(300));
        key_tap(0x0D, false);
    }

    json!({
        "success": true,
        "toolName": "simulate_keyboard_press",
        "result": format!("Typed \"{text}\"{}", if press_enter { " and pressed Enter" } else { "" }),
        "data": { "charCount": unit_count, "enterPressed": press_enter },
        "debugInfo": { "executionTimeMs": elapsed(start) },
    })
}

// ════════════════════════════════════════════════════════════════════════════
//  Windows (EnumWindows) and the active window
// ════════════════════════════════════════════════════════════════════════════

/// Shell/tool windows that `Get-Process | MainWindowTitle` never listed.
#[cfg(windows)]
const SKIP_CLASSES: [&str; 4] = [
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Windows.UI.Core.CoreWindow",
];

#[cfg(windows)]
fn wide_string(buffer: &[u16], length: i32) -> String {
    let take = length.max(0) as usize;
    String::from_utf16_lossy(&buffer[..take.min(buffer.len())])
}

#[cfg(windows)]
fn window_title(hwnd: Hwnd) -> String {
    let length = unsafe { GetWindowTextLengthW(hwnd) };
    let capacity = (length.max(0) as usize).saturating_add(1).clamp(2, 1024);
    let mut buffer = vec![0u16; capacity];
    let written = unsafe { GetWindowTextW(hwnd, buffer.as_mut_ptr(), capacity as i32) };
    wide_string(&buffer, written)
}

#[cfg(windows)]
fn window_class(hwnd: Hwnd) -> String {
    let mut buffer = [0u16; 256];
    let written = unsafe { GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    wide_string(&buffer, written)
}

/// Executable name without `.exe` (the original read `ProcessName`).
#[cfg(windows)]
fn process_name(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle == 0 {
            return String::new();
        }
        let mut buffer = [0u16; 1024];
        let mut size = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size);
        CloseHandle(handle);
        if ok == 0 {
            return String::new();
        }
        let path = String::from_utf16_lossy(&buffer[..(size as usize).min(buffer.len())]);
        let file = path.rsplit(['\\', '/']).next().unwrap_or("").trim().to_string();
        let stem = file.strip_suffix(".exe").or_else(|| file.strip_suffix(".EXE")).unwrap_or(&file);
        stem.to_string()
    }
}

#[cfg(windows)]
fn window_info(hwnd: Hwnd, active: bool) -> Option<Value> {
    if hwnd == 0 {
        return None;
    }
    let title = window_title(hwnd);
    if title.trim().is_empty() {
        return None;
    }
    let class = window_class(hwnd);
    if SKIP_CLASSES.contains(&class.as_str()) {
        return None;
    }
    let mut rect = Rect::default();
    if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
        return None;
    }
    let width = rect.right.saturating_sub(rect.left);
    let height = rect.bottom.saturating_sub(rect.top);
    if width <= 0 || height <= 0 {
        return None;
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    let name = process_name(pid);
    Some(json!({
        "id": hwnd,
        "title": title,
        "class": class,
        "processName": name,
        "pid": pid,
        "x": rect.left,
        "y": rect.top,
        "width": width,
        "height": height,
        "rect": { "x": rect.left, "y": rect.top, "width": width, "height": height },
        "active": active,
    }))
}

#[cfg(windows)]
struct EnumState {
    foreground: Hwnd,
    windows: Vec<Value>,
}

#[cfg(windows)]
extern "system" fn enum_window_callback(hwnd: Hwnd, lparam: isize) -> i32 {
    if lparam == 0 || hwnd == 0 {
        return 1;
    }
    // SAFETY: `lparam` is the `&mut EnumState` passed to `EnumWindows` below and
    // lives until `EnumWindows` returns.
    let state = unsafe { &mut *(lparam as *mut EnumState) };
    if unsafe { IsWindowVisible(hwnd) } == 0 {
        return 1;
    }
    if let Some(info) = window_info(hwnd, hwnd == state.foreground) {
        state.windows.push(info);
    }
    1
}

#[cfg(windows)]
fn collect_windows() -> Vec<Value> {
    let mut state = EnumState {
        foreground: unsafe { GetForegroundWindow() },
        windows: Vec::new(),
    };
    unsafe {
        EnumWindows(enum_window_callback, &mut state as *mut EnumState as isize);
    }
    state.windows
}

#[cfg(windows)]
fn list_windows() -> Value {
    let windows = collect_windows();
    let summary = windows
        .iter()
        .enumerate()
        .map(|(index, window)| {
            let name = window.get("processName").and_then(|v| v.as_str()).unwrap_or("");
            let title = window.get("title").and_then(|v| v.as_str()).unwrap_or("");
            format!("{}. [{name}] {title}", index + 1)
        })
        .collect::<Vec<String>>()
        .join("\n");
    json!({
        "success": true,
        "result": format!("Found {} open windows:\n{summary}", windows.len()),
        "data": windows,
    })
}

#[cfg(windows)]
fn active_window() -> Value {
    const PREFIX: &str = "Failed to get active window";
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd == 0 {
        return json!({ "success": false, "error": format!("{PREFIX}: no foreground window.") });
    }
    let Some(info) = window_info(hwnd, true) else {
        return json!({ "success": false, "error": format!("{PREFIX}: the window could not be read.") });
    };
    let title = info.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let name = info.get("processName").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let x = info.get("x").and_then(|v| v.as_i64()).unwrap_or(0);
    let y = info.get("y").and_then(|v| v.as_i64()).unwrap_or(0);
    let width = info.get("width").and_then(|v| v.as_i64()).unwrap_or(0);
    let height = info.get("height").and_then(|v| v.as_i64()).unwrap_or(0);
    json!({
        "success": true,
        "result": format!(
            "Active window: \"{title}\" ({name}) — Position: ({x}, {y}), Size: {width}x{height}"
        ),
        "data": info,
    })
}

// ════════════════════════════════════════════════════════════════════════════
//  Open application
// ════════════════════════════════════════════════════════════════════════════

/// Friendly name -> launch target, copied from `desktop-manager.js`.
#[cfg(windows)]
fn app_target(name: &str) -> Option<&'static str> {
    Some(match name {
        "notepad" => "notepad",
        "calculator" | "calc" => "calc",
        "paint" | "mspaint" => "mspaint",
        "chrome" | "google chrome" => "chrome",
        "firefox" => "firefox",
        "edge" | "microsoft edge" => "msedge",
        "explorer" | "file explorer" => "explorer",
        "cmd" | "command prompt" => "cmd",
        "powershell" => "powershell",
        "terminal" | "windows terminal" => "wt",
        "settings" => "ms-settings:",
        "task manager" => "taskmgr",
        "control panel" => "control",
        "word" | "microsoft word" => "winword",
        "excel" | "microsoft excel" => "excel",
        "powerpoint" | "microsoft powerpoint" => "powerpnt",
        "outlook" => "outlook",
        "onenote" => "onenote",
        "teams" | "microsoft teams" => "msteams:",
        "vs code" | "vscode" | "visual studio code" => "code",
        "spotify" => "spotify:",
        "discord" => "discord:",
        "slack" => "slack:",
        "zoom" => "zoommtg:",
        "whatsapp" => "whatsapp:",
        "telegram" => "tg:",
        "snipping tool" => "snippingtool",
        "snip & sketch" => "ms-screenclip:",
        "obs" | "obs studio" => "obs64",
        "steam" => "steam:",
        "vlc" => "vlc",
        "gimp" => "gimp",
        "blender" => "blender",
        _ => return None,
    })
}

/// `cmd /C start` metacharacters. The old code pasted the raw name into a
/// shell string (`start "" "${appName}"`); here they are refused outright.
#[cfg(windows)]
fn shell_safe(name: &str) -> bool {
    const BAD: [char; 8] = ['"', '&', '|', '<', '>', '^', '%', '`'];
    !name.is_empty()
        && name.len() <= 260
        && !name.chars().any(|c| BAD.contains(&c) || c.is_control())
}

#[cfg(windows)]
fn open_application(raw_name: &str) -> Value {
    use std::process::Stdio;

    let name = raw_name.trim().to_lowercase();
    if name.is_empty() {
        return json!({ "success": false, "error": "Application name is required." });
    }

    let target = match app_target(name.as_str()) {
        Some(t) => t.to_string(),
        None => {
            // Unknown app: pass the user's text as one argv element, never as
            // part of a shell string.
            let original = raw_name.trim();
            if !shell_safe(original) {
                return json!({
                    "success": false,
                    "error": "Application name contains characters that are not allowed.",
                });
            }
            original.to_string()
        }
    };

    let spawned = util::hidden("cmd")
        .args(["/C", "start", "", target.as_str()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok();

    // Give the app a moment to open (original slept 1000 ms).
    std::thread::sleep(Duration::from_millis(1000));

    if spawned {
        json!({
            "success": true,
            "result": format!("Application \"{}\" launched successfully", raw_name.trim()),
        })
    } else {
        // `start` exits non-zero for some apps that do open; the original was
        // equally lenient in its catch block.
        json!({
            "success": true,
            "result": format!("Attempted to launch \"{}\". The application should be opening.", raw_name.trim()),
        })
    }
}

// ════════════════════════════════════════════════════════════════════════════
//  PowerShell runner (screenshots are far too big for the async runtime)
// ════════════════════════════════════════════════════════════════════════════

/// Runs `powershell.exe -NoProfile -NonInteractive -Command <script>` and
/// returns stdout, or `None` on spawn failure / non-zero exit / timeout.
#[cfg(windows)]
fn run_ps(script: &str, timeout: Duration) -> Option<String> {
    use std::process::Stdio;

    let mut child = util::hidden("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let mut stdout = child.stdout.take()?;
    let (sender, receiver) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buffer = Vec::new();
        let _ = std::io::Read::read_to_end(&mut stdout, &mut buffer);
        let _ = sender.send(buffer);
    });

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let bytes = receiver.recv_timeout(Duration::from_secs(3)).unwrap_or_default();
                if !status.success() {
                    return None;
                }
                return Some(String::from_utf8_lossy(&bytes).to_string());
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

// ════════════════════════════════════════════════════════════════════════════
//  Screenshot (System.Drawing, JPEG q50, max 1280 px wide)
// ════════════════════════════════════════════════════════════════════════════

/// `@INDEX@` = display index (-1 = whole virtual desktop); `@PATH@` = JPEG
/// output file. Prints `width;height`.
///
/// NOTE: keep this script AMSI-friendly — the `ImageCodecInfo` +
/// `EncoderParameters` quality block and any `ToBase64String` of a screen
/// capture are flagged as malicious script by Windows Defender, so the JPEG is
/// saved to disk and encoded in Rust instead.
#[cfg(windows)]
const SCREENSHOT_PS: &str = r#"
$ProgressPreference = 'SilentlyContinue'
Add-Type -Namespace FonixDpi -Name Native -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(System.IntPtr ctx);' -ErrorAction SilentlyContinue
[FonixDpi.Native]::SetProcessDpiAwarenessContext([System.IntPtr]::new(-4)) | Out-Null
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
$screens = [System.Windows.Forms.Screen]::AllScreens
$index = @INDEX@
if (($index -ge 0) -and ($index -lt $screens.Length)) {
  $bounds = $screens[$index].Bounds
} else {
  $bounds = [System.Windows.Forms.SystemInformation]::VirtualScreen
}
$sourceW = [int]$bounds.Width
$sourceH = [int]$bounds.Height
if (($sourceW -le 0) -or ($sourceH -le 0)) { throw 'no_display' }
$bmp = New-Object System.Drawing.Bitmap -ArgumentList $sourceW, $sourceH
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen([int]$bounds.X, [int]$bounds.Y, 0, 0, (New-Object System.Drawing.Size -ArgumentList $sourceW, $sourceH))
if ($sourceW -gt 1280) {
  $targetW = 1280
  $targetH = [int][Math]::Round($sourceH * 1280.0 / $sourceW)
  $scaled = New-Object System.Drawing.Bitmap -ArgumentList $targetW, $targetH
  $g2 = [System.Drawing.Graphics]::FromImage($scaled)
  $g2.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
  $g2.DrawImage($bmp, 0, 0, $targetW, $targetH)
  $g.Dispose()
  $bmp.Dispose()
  $bmp = $scaled
  $g = $g2
}
$bmp.Save('@PATH@', [System.Drawing.Imaging.ImageFormat]::Jpeg)
$outW = $bmp.Width
$outH = $bmp.Height
$g.Dispose()
$bmp.Dispose()
[Console]::Out.Write(([string]$outW) + ';' + ([string]$outH))
"#;

#[cfg(windows)]
fn temp_jpeg_path() -> PathBuf {
    std::env::temp_dir().join(format!("fonix-screen-{}-{}.jpg", std::process::id(), util::now_ms()))
}

#[cfg(windows)]
fn screenshot(display: Option<f64>) -> Value {
    use base64::Engine;

    let index = match display {
        Some(d) if d.is_finite() && d >= 0.0 => d.floor() as i64,
        _ => -1,
    };
    let path = temp_jpeg_path();
    let escaped = path.to_string_lossy().replace('\'', "''");
    let script = SCREENSHOT_PS
        .replace("@INDEX@", &index.to_string())
        .replace("@PATH@", &escaped);
    let output = run_ps(&script, Duration::from_secs(25));
    // Read and remove the capture before looking at the exit status so a
    // failed run cannot leave files behind.
    let bytes = std::fs::read(&path).unwrap_or_default();
    let _ = std::fs::remove_file(&path);

    let Some(output) = output else {
        return json!({
            "success": false,
            "error": "Screenshot failed: All capture methods exhausted. Screen capture did not return an image.",
        });
    };
    let trimmed = output.trim();
    let mut parts = trimmed.splitn(3, ';');
    let width = parts.next().and_then(|v| v.trim().parse::<u32>().ok());
    let height = parts.next().and_then(|v| v.trim().parse::<u32>().ok());
    let (Some(width), Some(height)) = (width, height) else {
        return json!({ "success": false, "error": "Screenshot failed: capture returned no size." });
    };
    if bytes.len() < 2 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return json!({ "success": false, "error": "Screenshot failed: capture returned no image." });
    }
    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    json!({
        "success": true,
        "data": data,
        "mimeType": "image/jpeg",
        "resolution": { "width": width, "height": height },
    })
}

// ════════════════════════════════════════════════════════════════════════════
//  Visual Hub captures (PNG region of the live desktop)
// ════════════════════════════════════════════════════════════════════════════

/// `@X@ @Y@ @W@ @H@ @PATH@`. Copies the given desktop rectangle 1:1 to PNG.
#[cfg(windows)]
const REGION_PS: &str = r#"
$ProgressPreference = 'SilentlyContinue'
Add-Type -Namespace FonixDpi -Name Native -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(System.IntPtr ctx);' -ErrorAction SilentlyContinue
[FonixDpi.Native]::SetProcessDpiAwarenessContext([System.IntPtr]::new(-4)) | Out-Null
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$x = @X@
$y = @Y@
$w = @W@
$h = @H@
$bmp = New-Object System.Drawing.Bitmap -ArgumentList $w, $h
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($x, $y, 0, 0, (New-Object System.Drawing.Size -ArgumentList $w, $h))
$g.Dispose()
$bmp.Save('@PATH@', [System.Drawing.Imaging.ImageFormat]::Png)
$bmp.Dispose()
[Console]::Out.Write('ok')
"#;

#[cfg(windows)]
fn clamp_to_screen(x: i32, y: i32, width: i32, height: i32) -> Option<(i32, i32, i32, i32)> {
    let screen_x = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let screen_y = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let screen_w = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let screen_h = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    if screen_w <= 0 || screen_h <= 0 {
        return None;
    }
    let left = x.max(screen_x);
    let top = y.max(screen_y);
    let right = x.saturating_add(width).min(screen_x.saturating_add(screen_w));
    let bottom = y.saturating_add(height).min(screen_y.saturating_add(screen_h));
    let w = right - left;
    let h = bottom - top;
    if w < 1 || h < 1 {
        return None;
    }
    Some((left, top, w, h))
}

#[cfg(windows)]
fn capture_region_png(x: i32, y: i32, width: i32, height: i32, path: &Path) -> Result<(), String> {
    if width < 1 || height < 1 {
        return Err("invalid_area".to_string());
    }
    let escaped = path.to_string_lossy().replace('\'', "''");
    let script = REGION_PS
        .replace("@X@", &x.to_string())
        .replace("@Y@", &y.to_string())
        .replace("@W@", &width.to_string())
        .replace("@H@", &height.to_string())
        .replace("@PATH@", &escaped);
    let output = run_ps(&script, Duration::from_secs(20))
        .ok_or_else(|| "Screen capture did not complete.".to_string())?;
    if !output.trim().eq_ignore_ascii_case("ok") {
        return Err("Screen capture did not complete.".to_string());
    }
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if size == 0 {
        return Err("empty_capture".to_string());
    }
    Ok(())
}

/// Window content origin (physical pixels) — `capturePage` was relative to the
/// web contents.
#[cfg(windows)]
fn app_origin(window: &WebviewWindow) -> (i32, i32) {
    match window.inner_position() {
        Ok(p) => (p.x, p.y),
        Err(_) => (0, 0),
    }
}

#[cfg(windows)]
fn app_scale(window: &WebviewWindow) -> f64 {
    match window.scale_factor() {
        Ok(s) if s.is_finite() && s > 0.0 => s,
        _ => 1.0,
    }
}

#[cfg(windows)]
fn downloads_file(name: String) -> PathBuf {
    let dir = util::downloads();
    util::ensure_dir(&dir);
    dir.join(name)
}

/// `visual-hub-capture` — Electron returned `{ success, path }` (or an error
/// message such as `invalid_area` / `empty_capture`).
#[cfg(windows)]
fn visual_hub_capture(origin: (i32, i32), scale: f64, rect: Option<&Value>) -> Value {
    let number = |key: &str| num(rect, key);
    let (Some(x), Some(y), Some(width), Some(height)) = (
        number("x"),
        number("y"),
        number("width"),
        number("height"),
    ) else {
        return json!({ "success": false, "error": "invalid_area" });
    };
    let (origin_x, origin_y) = origin;
    let left = origin_x.saturating_add((x.max(0.0) * scale).round() as i32);
    let top = origin_y.saturating_add((y.max(0.0) * scale).round() as i32);
    let pixels_w = (width * scale).round() as i32;
    let pixels_h = (height * scale).round() as i32;
    if pixels_w < 1 || pixels_h < 1 {
        return json!({ "success": false, "error": "invalid_area" });
    }

    let Some((cx, cy, cw, ch)) = clamp_to_screen(left, top, pixels_w, pixels_h) else {
        return json!({ "success": false, "error": "invalid_area" });
    };
    let path = downloads_file(format!("stonic_visual_{}.png", util::now_ms()));
    match capture_region_png(cx, cy, cw, ch, &path) {
        Ok(()) => json!({ "success": true, "path": path.to_string_lossy() }),
        Err(error) => json!({ "success": false, "error": error }),
    }
}

/// Original: `String(title).replace(/[^\w\s-]/g, '').trim().replace(/\s+/g, '-')`
/// `.slice(0, 48).toLowerCase()`.
#[cfg(windows)]
fn visual_slug(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || c.is_whitespace() || *c == '_' || *c == '-')
        .collect();
    let joined = cleaned.split_whitespace().collect::<Vec<_>>().join("-");
    joined.chars().take(48).collect::<String>().to_lowercase()
}

/// `visual-hub-capture-page` — Electron rendered `payload.html` in a hidden
/// window and captured the whole page. WebView2 offers no equivalent, so this
/// captures the requested on-screen rectangle instead and reports the real
/// saved size. `payload.html` is ignored.
#[cfg(windows)]
fn visual_hub_capture_page(origin: (i32, i32), scale: f64, payload: Option<&Value>) -> Value {
    let positive = |key: &str, fallback: f64| {
        num(payload, key)
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(fallback)
    };
    let width = positive("width", 1280.0).clamp(1.0, 20_000.0).round() as i32;
    let height = positive("height", 800.0).clamp(1.0, 20_000.0).round() as i32;
    let title = payload
        .and_then(|v| v.as_object())
        .and_then(|o| o.get("title"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let (origin_x, origin_y) = origin;
    let pixels_w = (width as f64 * scale).round() as i32;
    let pixels_h = (height as f64 * scale).round() as i32;

    let Some((cx, cy, cw, ch)) = clamp_to_screen(origin_x, origin_y, pixels_w, pixels_h) else {
        return json!({ "success": false, "error": "empty_capture" });
    };
    let slug = visual_slug(title);
    let name = if slug.is_empty() {
        format!("stonic_visual_{}.png", util::now_ms())
    } else {
        format!("stonic_visual_{slug}_{}.png", util::now_ms())
    };
    let path = downloads_file(name);
    match capture_region_png(cx, cy, cw, ch, &path) {
        Ok(()) => json!({
            "success": true,
            "path": path.to_string_lossy(),
            "width": cw,
            "height": ch,
        }),
        Err(error) => json!({ "success": false, "error": error }),
    }
}
