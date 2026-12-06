# Fonix (folder: Stonic V3): agent guide

Version 1.0.3. Run: `npm start` (builds UI, opens the **Tauri** app). Tauri exe: `npm run tauri:build`. Electron fallback: `npm run start:electron`, installer build `npm run build:win` (CI: .github/workflows).

Windows desktop AI assistant. Rebuild of the Fonix app (formerly Stonic). Shell is Tauri (Rust, `src-tauri/`); the old Electron main in `Stonic/` is the fallback and must keep working against the same UI/data files.

## Layout

- `Desktop UI/`: the React (Vite) desktop UI (moved out of `Stonic/` — builds to `Desktop UI/dist`). All paths must say `Desktop UI/...`, never `Stonic/Desktop UI/...` (packaged Electron stage copies it back in, see `scripts/protect-js.js`).
- `src-tauri/`: Tauri app. `src/shell.rs` (window/tray/deep-link), `src/ui_server.rs` (loopback UI server :45678), `src/shim.js` (`window.electronAPI` over Tauri), `src/ipc.rs` (window channels + safe defaults for unported ones), `src/account.rs` (auth/access/license), `src/localdata.rs` (JSON stores + DPAPI keys), `src/system.rs` (machine scan, clipboard, processes, weather, world feed, tutorials, startup).
- `Stonic/`: legacy Electron application code (main process, services) — fallback only.
- `resources/`: runtime resources (voice, computer-use, Python runtimes), copied from Stonic V2 (old folder name).
- `scripts/`: build and helper scripts (`start.js`: `tauri` dev run, `tauri-build`, `test`, python runtimes…).
- `supabase/`: backend (migrations, functions) - to be added.
- `.github/`: CI workflows.

## Rules

- Reuse first, repair second, extend third. Edit existing files; no `-v2` / `-new` copies.
- Check `FEATURES.md` before building a feature; update it after.
- Change only what is needed. Search first, read only matching lines.
- New feature work goes in the Tauri shell (`src-tauri/`); port Electron handlers BEHAVIOUR-first (same files, same return shapes) instead of inventing new ones. Unported channels answer through `ipc.rs` fallback defaults — never let a missing handler throw into the UI boot path.
- Backend and Python engines are out of scope for now. Rust needs cargo + MinGW on PATH (`scripts/start.js` adds the usual winget/rustup locations itself).
