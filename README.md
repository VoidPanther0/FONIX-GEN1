# Fonix

Windows desktop AI assistant — **Tauri** shell (Rust) + React UI (`Desktop UI/`) + Python voice/computer runtimes under `resources/`.

## Layout

- `Desktop UI/` — the React/Vite UI (moved out of `Stonic/`; this is the folder `npm run build:ui` builds).
- `src-tauri/` — the Tauri app: window/tray/deep-link shell, the loopback UI server (`127.0.0.1:45678`, same origin as Electron had), and the Rust ports of the Electron IPC handlers (`account`, `localdata`, `system`). User data stays in `%APPDATA%\Fonix_Gen1`, so existing Electron sign-ins, notes and API keys carry over (keys are DPAPI-encrypted in the same `stonic-dpapi-v1` format).
- `Stonic/` — the old Electron main process, kept as the fallback (`npm run start:electron`). Not launched by `npm start` any more.
- `resources/` — Python runtimes (voice/computer), videos, helpers.

## Run (Tauri)

Prerequisites (once): Node 20+, Rust (`https://rustup.rs`), MinGW
(`winget install BrechtSanders.WinLibs.POSIX.UCRT`), WebView2 (preinstalled on Windows 11).

```
npm install
npm start
```

`npm start` builds the UI (`Desktop UI/dist`) and runs the Tauri app with `cargo run` from `src-tauri/` (`scripts/start.js` finds cargo/MinGW even in an older terminal). Or double-click `Fonix-Launcher.bat`.

Release binary: `npm run tauri:build` (builds the UI, then `cargo build --release`; exe in `src-tauri/target/release/`).

Electron fallback (old shell, still works against the same `Desktop UI/dist`):

```
npm run start:electron
```

## Status of the Tauri port

Ported: window/tray/single-instance/deep-link, Google sign-in + access/license checks, all local-data stores (notes, tasks, chats, memories, history, contacts, dashboard, profile), provider keys + settings (DPAPI), onboarding machine scan, clipboard, processes, http-fetch, weather, world feed, tutorials, Start-with-Windows, MCP registry.

Not ported yet (the UI gets a safe "paused" answer for these instead of errors — watch the console log line `[Fonix][ipc] not ported to Tauri yet`): voice beta, computer-use, Memory Core (SQLite), file-memory/skills services, Face Lock, gestures, awareness, desktop presence, push-to-talk, wake word, screen/mouse control (robotjs), shell execution, auto-updater.

DEV SACHIN DEV
MOD FZ
TESTER VOIDPANTER
