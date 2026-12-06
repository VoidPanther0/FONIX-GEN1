//! Fonix Remote (phone -> PC) IPC: `remote-control-start`,
//! `remote-control-status`, `remote-control-stop`.
//!
//! WHAT THE ELECTRON SERVICE DID
//! -----------------------------
//! `Stonic/services/remote-control.js` opened a raw WebSocket to Supabase
//! Realtime (`wss://<ref>.supabase.co/realtime/v1/websocket`), joined the
//! private broadcast topic `realtime:remote-<userId>`, asked the user on the PC
//! to approve each phone, then relayed mouse/keyboard commands and JPEG screen
//! frames. It was never functional in this build: `supabase/` has no
//! remote-link policies yet, no UI screen calls the three channels, and the
//! service needs `ws`, `@jitsi/robotjs` and `screenshot-desktop`.
//!
//! WHAT THIS PORT DOES
//! -------------------
//! PORTING.md forbids new crates, and speaking Phoenix Realtime by hand over
//! Tauri's HTTP client is not possible (it is a WebSocket protocol). So the
//! lifecycle/state contract is kept and the relay is refused explicitly:
//!
//!   remote-control-start   -> { success: false, error: "remote_relay_unavailable" }
//!   remote-control-stop    -> { success: true }                 (idempotent, like JS)
//!   remote-control-status  -> { success: true, active: false, approved: false,
//!                              running: false, signedIn: <bool> }
//!
//! `active`/`approved` are the JS status fields (false while idle), `running`
//! is the field `ipc.rs` used as its safe default, and `signedIn` records the
//! one piece of pre-flight state the JS start() looked at (it read the session
//! and returned false when there was no access token). The JS returned no QR
//! code and no join URL, so there is nothing of that kind to port.
//!
//! When a relay exists again, `start` is the only function to implement and
//! `status` already reports the shape the Settings screen would read.

use std::sync::{Mutex, MutexGuard, OnceLock};

use serde_json::{json, Value};
use tauri::{AppHandle, WebviewWindow};

use crate::account;

#[derive(Default)]
struct RemoteState {
    active: bool,
    approved: bool,
}

fn state() -> &'static Mutex<RemoteState> {
    static STATE: OnceLock<Mutex<RemoteState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(RemoteState::default()))
}

fn lock() -> MutexGuard<'static, RemoteState> {
    state().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The JS start() bailed out early without a signed-in session; the answer is
/// the same `{ success: false }` either way, but the reason is useful in logs.
fn signed_in() -> bool {
    account::load_session().is_some()
}

pub async fn dispatch(
    _app: &AppHandle,
    _window: &WebviewWindow,
    channel: &str,
    _args: &[Value],
) -> Option<Result<Value, String>> {
    let value = match channel {
        "remote-control-start" => start(),
        "remote-control-status" => status(),
        "remote-control-stop" => stop(),
        _ => return None,
    };
    Some(Ok(value))
}

fn start() -> Value {
    // No WebSocket crate, no Realtime client: this is a hard, explicit refusal
    // rather than a success that would leave the phone waiting forever.
    if !signed_in() {
        eprintln!("[Fonix][remote] start refused: no signed-in session and no relay.");
    } else {
        eprintln!("[Fonix][remote] start refused: remote_relay_unavailable (no Realtime client in the Tauri build).");
    }
    let mut guard = lock();
    guard.active = false;
    guard.approved = false;
    json!({ "success": false, "error": "remote_relay_unavailable" })
}

fn stop() -> Value {
    let mut guard = lock();
    guard.active = false;
    guard.approved = false;
    // Electron's stop() was idempotent and always answered success.
    json!({ "success": true })
}

fn status() -> Value {
    let is_signed_in = signed_in();
    let guard = lock();
    json!({
        "success": true,
        "active": guard.active,
        "approved": guard.approved,
        "running": guard.active,
        "signedIn": is_signed_in,
    })
}

/// Called on quit by the integrator if the relay is ever implemented; with the
/// relay unavailable this only makes sure the state is idle.
#[allow(dead_code)]
pub fn shutdown() {
    let mut guard = lock();
    guard.active = false;
    guard.approved = false;
}
