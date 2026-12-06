# Porting guide: Electron → Rust (Tauri 2)

This folder is the only backend. The React UI in `../Desktop UI/dist` is served by
`ui_server.rs` and talks to Rust through `shim.js` (`window.electronAPI`), which calls
the `ipc_invoke` / `ipc_send` Tauri commands. There is no Node process at runtime.

## Non-negotiable rules

1. **One module per feature area.** Only create/edit the file(s) assigned to you.
   Never edit `main.rs`, `ipc.rs`, `Cargo.toml` or another agent's module.
2. **No new crates.** Use `std`, `serde`, `serde_json`, `reqwest`, `sha2`,
   `base64`, `getrandom`, `tiny_http`, `percent-encoding` and Tauri. If a crate is
   truly unavoidable, report it in your final message instead of editing Cargo.toml.
3. **Never panic.** No `unwrap()` on IO/JSON/network input. Bad input returns a JSON
   error; it must not crash the app.
4. **Match the Electron JSON contract.** The React bundle was written against the
   JavaScript return shapes. Port the exact field names and defaults. Read the
   original JS first (the Electron tree now lives as a backup in
   `C:\Users\sachi\Desktop\Stonic`; the web app is `../Fonix Ai Webside`).
5. **Files stay where Electron kept them** (`%APPDATA%\Fonix_Gen1`, `%APPDATA%\Fonix`,
   `Documents\Fonix Data`). Existing users must keep their data.
6. **Blocking work** (process spawn, big file walks, screenshots) must not block the
   async runtime for long: use `tauri::async_runtime::spawn_blocking` or a thread.
7. **Events**: main → renderer events use `util::emit(app, "channel", payload)`.
   Payload is the same object Electron sent.

## Module contract

Every module exposes exactly this entry point (async, no other public API required):

```rust
use serde_json::Value;
use tauri::{AppHandle, WebviewWindow};

pub async fn dispatch(
    app: &AppHandle,
    window: &WebviewWindow,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    let value = match channel {
        "some-channel" => serde_json::json!({ "success": true }),
        _ => return None,
    };
    Some(Ok(value))
}
```

- Return `None` for channels the module does not own.
- Return `Some(Ok(value))` for normal answers (including logical failures expressed
  as `{ "success": false, "error": "..." }`, exactly like Electron).
- Return `Some(Err(msg))` only for transport-level failures where the old code
  rejected the promise.
- `args` is the variadic argument list from `electronAPI.invoke(channel, ...args)`.
  Most handlers take one options object: use `util::arg_obj`, `util::arg_str`,
  `util::arg_bool`, `util::pick_string`.

## Helpers (`crate::util`)

| Helper | Purpose |
|---|---|
| `user_data()`, `app_data()`, `documents()`, `fonix_data()`, `downloads()` | Electron path equivalents |
| `json_read(path, default)`, `json_write(path, &value)` | atomic JSON store |
| `read_text(path, max)`, `list_dir(path)`, `ensure_dir(&path)` | fs helpers |
| `now_ms()`, `now_ms_i64()`, `now_iso()`, `slug(s, max)` | ids/timestamps |
| `as_str/as_bool/as_array/as_object/pick_string` | loose JS-style coercions |
| `arg_obj(args)`, `arg(args,k)`, `arg_str(args,k)`, `arg_bool(args,k,d)` | option-object access |
| `read_key(path, fields)`, `write_key(path, field, value)` | DPAPI key files (`secret_key.json`, …) |
| `hidden(program)` | `Command` with no console window / piped stdio |
| `powershell(script, stdin, sta)`, `run_capture(prog, args)` | OS integration |
| `open_url(url)`, `open_path(path)` | shell open (already allowlisted) |
| `emit(app, event, payload)` | event to renderer |
| `error(msg)`, `ok(json!({...}))` | response shapes |

Native window creation is allowed (`WebviewWindowBuilder`), use app-relative URLs
`http://127.0.0.1:{port}/?...`; the port lives in
`app.state::<crate::shell::AppState>().port`.

## State

Use a module-private `static STATE: OnceLock<Mutex<...>>` for manager state.
If a child process must be killed on quit, expose `pub fn shutdown()` and add it to
`crate::shell::request_quit` yourself? **No** — report the function name in your
final message; the integrator wires lifecycle hooks.

## Verification

`cargo check --manifest-path src-tauri/Cargo.toml` must pass for your module in
isolation as far as possible. Because sibling modules are written in parallel, a
full check may fail on files you do not own; report your own file's errors only.
Run `node --check` on no files — this is Rust.

## Current status

Every channel in the preload allowlist has a Rust handler. `FONIX_IPC_TRACE=1`
prints each channel and its outcome, and `ipc.rs` still logs any channel that
falls through to a safe default.

| Area | State |
|---|---|
| account, local data, system, desktop control, file memory, skills, Face Lock, fetch/search, updater | ported |
| awareness | ported: Win32 senses, diary timeline, multi-day ledger, screenshot, log |
| computer use | ported: sidecar supervisor + Python HUD overlay |
| presence | floating overlay ported; the living wallpaper needs the native WorkerW helper (not ported, reported `unsupported`) |
| gesture | HUD window + Win32 mouse/keyboard motor + Ctrl+Alt+G |
| push-to-talk | `RegisterHotKey` thread + hold/tap/release machine |
| wake word | Python listener process + restart backoff |
| voice beta | engine process, HTTP routes, events, settings; Cloud gateway stays unavailable (as in Electron) |
| visual memory | photo album + face store (image work through System.Drawing) |
| media | YouTube search/open + Windows media control; TikTok/Instagram search falls back to YouTube |
| memory core | JSON store with the same fields; simplified ranking and no LLM digest/consolidation jobs |
| remote control | state/lifecycle contract; the Realtime relay is refused (`remote_relay_unavailable`) like Electron without its backend |
