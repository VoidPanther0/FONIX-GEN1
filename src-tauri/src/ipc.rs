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

#[tauri::command]
pub async fn ipc_invoke(app: AppHandle, window: WebviewWindow, channel: String, args: Vec<Value>) -> Result<Value, String> {
    if let Some(r) = dispatch(&app, &window, &channel, &args) {
        return r;
    }
    match crate::account::dispatch(&channel, &args).await {
        Some(r) => r,
        None => Err(format!("No handler registered for '{channel}'")),
    }
}

/// Fire-and-forget (`ipcRenderer.send`).
#[tauri::command]
pub async fn ipc_send(app: AppHandle, window: WebviewWindow, channel: String, args: Vec<Value>) -> Result<(), String> {
    let _ = dispatch(&app, &window, &channel, &args);
    Ok(())
}
