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
                _ => {}
            }
            ok(json!({ "success": true }))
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
            let _ = window.set_zoom(f);
            ok(Value::Null)
        }
        _ => None,
    }
}

/// Graceful defaults for channels whose Electron service is not ported to
/// Rust yet (voice/computer/memory/facelock/awareness/gesture/presence/
/// desktop-control…). Returning a paused/empty shape keeps the UI alive
/// instead of rejecting every call; each channel is logged once so the
/// remaining port work stays visible. `None` = really unknown → error.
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
        "check-for-updates" => json!({ "status": "not-available" }),
        "install-update" => json!({ "success": false, "error": "UPDATER_UNAVAILABLE" }),
        "download-update" => json!({ "success": false, "error": crate::system::NOT_PORTED }),
        "get-wake-word-enabled" => json!(false),
        "set-wake-word-enabled" | "set-wake-word-name" => not_ported(),
        "memory:status" => json!({ "success": true, "ready": false, "enabled": false, "running": false, "status": "not_available" }),
        "facelock:status" => json!({ "supported": false, "enabled": false, "locked": false, "enrolled": false }),
        "computer:status" => json!({ "success": true, "running": false, "status": "idle" }),
        "voice-beta:status" => json!({ "success": true, "running": false, "ready": false }),
        "remote-control-status" => json!({ "success": true, "running": false }),
        _ if channel.contains("get-state") => json!({ "success": true, "enabled": false, "running": false, "started": false }),
        _ if channel.ends_with(":list") || channel.ends_with("get-all") || channel.starts_with("load-") => json!([]),
        _ if channel.contains("get-config") => json!({}),
        _ if channel.contains(':') || channel.contains('-') => not_ported(),
        _ => return None,
    })
}

#[tauri::command]
pub async fn ipc_invoke(app: AppHandle, window: WebviewWindow, channel: String, args: Vec<Value>) -> Result<Value, String> {
    if let Some(r) = dispatch(&app, &window, &channel, &args) {
        return r;
    }
    if let Some(r) = crate::account::dispatch(&channel, &args).await {
        return r;
    }
    if let Some(r) = crate::localdata::dispatch(&channel, &args).await {
        return r;
    }
    if let Some(r) = crate::system::dispatch(&app, &window, &channel, &args).await {
        return r;
    }
    for module in [
        crate::desktop::dispatch(&app, &window, &channel, &args),
        crate::file_memory::dispatch(&app, &window, &channel, &args),
        crate::memory_core::dispatch(&app, &window, &channel, &args),
        crate::skills::dispatch(&app, &window, &channel, &args),
        crate::visual_memory::dispatch(&app, &window, &channel, &args),
        crate::media::dispatch(&app, &window, &channel, &args),
        crate::ptt::dispatch(&app, &window, &channel, &args),
        crate::facelock::dispatch(&app, &window, &channel, &args),
        crate::awareness::dispatch(&app, &window, &channel, &args),
        crate::voice::dispatch(&app, &window, &channel, &args),
        crate::computer::dispatch(&app, &window, &channel, &args),
        crate::wake_word::dispatch(&app, &window, &channel, &args),
        crate::presence::dispatch(&app, &window, &channel, &args),
        crate::gesture::dispatch(&app, &window, &channel, &args),
        crate::search::dispatch(&app, &window, &channel, &args),
        crate::updater::dispatch(&app, &window, &channel, &args),
        crate::remote::dispatch(&app, &window, &channel, &args),
    ] {
        if let Some(r) = module.await {
            return r;
        }
    }
    match fallback(&channel) {
        Some(v) => Ok(v),
        None => Err(format!("No handler registered for '{channel}'")),
    }
}

/// Fire-and-forget (`ipcRenderer.send`).
#[tauri::command]
pub async fn ipc_send(app: AppHandle, window: WebviewWindow, channel: String, args: Vec<Value>) -> Result<(), String> {
    let _ = dispatch(&app, &window, &channel, &args);
    Ok(())
}
