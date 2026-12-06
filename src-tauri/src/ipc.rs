//! IPC bridge: the UI's `window.electronAPI.invoke/send/on` (see shim.js) lands here.
//! Channels are the same names the Electron main process registered, so the React UI
//! does not change. Each stage ports more channels into `dispatch`.

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

use crate::shell::AppState;

pub const SUPABASE_URL: &str = "https://iwtlrnphymficpicjohl.supabase.co";
pub const SUPABASE_ANON_KEY: &str = "sb_publishable_pv-bSSzJIZ2z805mzgDivg_oJb49Bai";

/// `Some(result)` when the channel is handled, `None` when no handler exists yet.
fn dispatch(app: &AppHandle, window: &WebviewWindow, channel: &str, args: &[Value]) -> Option<Result<Value, String>> {
    let ok = |v: Value| Some(Ok(v));
    match channel {
        "close-window" => {
            crate::shell::hide_to_background(app);
            ok(json!({ "success": true }))
        }
        "minimize-window" => {
            let _ = window.minimize();
            ok(json!({ "success": true }))
        }
        "window-control" => {
            let action = args.first().and_then(|a| a.get("action")).and_then(|a| a.as_str()).unwrap_or("");
            match action {
                "minimize" => { let _ = window.minimize(); }
                "maximize" => {
                    if window.is_maximized().unwrap_or(false) { let _ = window.unmaximize(); } else { let _ = window.maximize(); }
                }
                "close" => crate::shell::hide_to_background(app),
                "fullscreen" => {
                    let on = window.is_fullscreen().unwrap_or(false);
                    let _ = window.set_fullscreen(!on);
                }
                // Query only: lets the title bar swap its maximize/restore icon.
                "is-maximized" => {}
                _ => {}
            }
            ok(json!({ "success": true, "maximized": window.is_maximized().unwrap_or(false) }))
        }
        "startup:get-launch" => {
            let st = app.state::<AppState>();
            ok(json!({ "success": true, "quiet": st.quiet_active() }))
        }
        "startup:used" => {
            let st = app.state::<AppState>();
            if st.quiet_active() {
                st.end_quiet();
                let _ = app.emit("startup:launch", json!({ "quiet": false }));
            }
            ok(Value::Null)
        }
        "stonic-cloud-supabase-config" | "maya-cloud-supabase-config" => {
            ok(json!({ "success": true, "url": SUPABASE_URL, "anonKey": SUPABASE_ANON_KEY }))
        }
        "zoom:set" => {
            let f = args.first().and_then(|v| v.as_f64()).unwrap_or(1.0);
            crate::system::set_zoom(f);
            let _ = window.set_zoom(f);
            ok(Value::Null)
        }
        "ui-error" => {
            let obj = args.first().cloned().unwrap_or(Value::Null);
            let kind = obj.get("kind").and_then(|v| v.as_str()).unwrap_or("error");
            let message = obj.get("message").and_then(|v| v.as_str()).unwrap_or("");
            let stack = obj.get("stack").and_then(|v| v.as_str()).unwrap_or("");
            eprintln!("[Fonix][ui] {kind}: {message}");
            if !stack.is_empty() { eprintln!("[Fonix][ui] {stack}"); }
            ok(Value::Null)
        }
        _ => None,
    }
}

/// Graceful defaults for channels whose Electron service is not ported to
/// Rust yet. Returning a paused/empty shape keeps the UI alive instead of
/// rejecting every call; each channel is logged once so the remaining port
/// work stays visible. `None` = really unknown → error.
fn fallback(channel: &str) -> Option<Value> {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let first = SEEN.get_or_init(|| Mutex::new(HashSet::new()))
        .lock().map(|mut s| s.insert(channel.to_string())).unwrap_or(false);
    if first {
        eprintln!("[Fonix][ipc] not ported to Tauri yet, answering with a safe default: {channel}");
    }
    let not_ported = || json!({ "success": false, "ok": false, "error": crate::system::NOT_PORTED, "code": "tauri_not_ported", "running": false });
    Some(match channel {
        _ if channel.contains("get-state") => json!({ "success": true, "enabled": false, "running": false, "started": false }),
        _ if channel.ends_with(":list") || channel.ends_with("get-all") || channel.starts_with("load-") => json!([]),
        _ if channel.contains("get-config") => json!({}),
        _ if channel.contains(':') || channel.contains('-') => not_ported(),
        _ => return None,
    })
}

/// Runs the whole dispatch chain: local matches first, then every module.
async fn route(app: &AppHandle, window: &WebviewWindow, channel: &str, args: &[Value]) -> Option<Result<Value, String>> {
    let trace = std::env::var("FONIX_IPC_TRACE").map(|v| v == "1").unwrap_or(false);
    let answer = route_inner(app, window, channel, args).await;
    if trace {
        let what = match &answer {
            Some(Ok(_)) => "ok",
            Some(Err(e)) => e.as_str(),
            None => "no-handler",
        };
        eprintln!("[Fonix][ipc] {channel} -> {what}");
    }
    answer
}

async fn route_inner(app: &AppHandle, window: &WebviewWindow, channel: &str, args: &[Value]) -> Option<Result<Value, String>> {
    if let Some(r) = dispatch(app, window, channel, args) {
        return Some(r);
    }
    if let Some(r) = crate::account::dispatch(channel, args).await {
        return Some(r);
    }
    if let Some(r) = crate::localdata::dispatch(channel, args).await {
        return Some(r);
    }
    if let Some(r) = crate::system::dispatch(app, window, channel, args).await {
        return Some(r);
    }
    macro_rules! try_module {
        ($dispatch:path) => {
            if let Some(r) = $dispatch(app, window, channel, args).await {
                return Some(r);
            }
        };
    }
    try_module!(crate::desktop::dispatch);
    try_module!(crate::file_memory::dispatch);
    try_module!(crate::memory_core::dispatch);
    try_module!(crate::skills::dispatch);
    try_module!(crate::visual_memory::dispatch);
    try_module!(crate::media::dispatch);
    try_module!(crate::ptt::dispatch);
    try_module!(crate::facelock::dispatch);
    try_module!(crate::awareness::dispatch);
    try_module!(crate::voice::dispatch);
    try_module!(crate::computer::dispatch);
    try_module!(crate::wake_word::dispatch);
    try_module!(crate::presence::dispatch);
    try_module!(crate::gesture::dispatch);
    try_module!(crate::search::dispatch);
    try_module!(crate::updater::dispatch);
    try_module!(crate::remote::dispatch);
    fallback(channel).map(Ok)
}

#[tauri::command]
pub async fn ipc_invoke(app: AppHandle, window: WebviewWindow, channel: String, args: Vec<Value>) -> Result<Value, String> {
    match route(&app, &window, &channel, &args).await {
        Some(r) => r,
        None => Err(format!("No handler registered for '{channel}'")),
    }
}

/// Fire-and-forget (`ipcRenderer.send`). The same chain runs; only the answer is dropped.
#[tauri::command]
pub async fn ipc_send(app: AppHandle, window: WebviewWindow, channel: String, args: Vec<Value>) -> Result<(), String> {
    let _ = route(&app, &window, &channel, &args).await;
    Ok(())
}
