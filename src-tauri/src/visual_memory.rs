//! visual_memory service (port of the matching Stonic service). See PORTING.md.

use serde_json::Value;
use tauri::{AppHandle, WebviewWindow};

pub async fn dispatch(
    _app: &AppHandle,
    _window: &WebviewWindow,
    _channel: &str,
    _args: &[Value],
) -> Option<Result<Value, String>> {
    None
}
