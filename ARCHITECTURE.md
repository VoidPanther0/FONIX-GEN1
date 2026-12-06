# Fonix: future architecture (Rust backend plan)

Status: plan only. Nothing here is implemented. Today: Electron main (Node, Bytenode) + React UI + Python voice/computer runtimes.

## Why
- Lag and RAM on low-end PCs come from Node main + 2 Python venvs + Chromium.
- Rust gives small native binaries, no GC pauses, no bundled interpreter, and compiled code is much harder to read than JS/Python.
- Entitlement/licence logic belongs on a server, not in the client.

## Target layout
```
Fonix.exe (Electron shell, UI only)
  |-- preload (typed IPC bridge, sender-checked; already enforced by services/frame-guard.js)
  |-- fonix-core.exe (Rust, local service, named pipe / 127.0.0.1 with per-launch token)
        |-- db (rusqlite)         replaces better-sqlite3 use in main
        |-- secrets (Windows DPAPI / Credential Manager)   replaces Electron safeStorage
        |-- voice (cpal + VAD + STT client)                replaces python voice runtime
        |-- computer (windows-rs, UI Automation, screenshots) replaces python computer runtime
        |-- updater (Ed25519 verify, staged install)       replaces services/staged-updater.js
Cloud backend (Supabase now, Rust service later): auth, entitlements, short-lived tokens, revocation, update feed.
```

## Migration order (each step ships alone and keeps the app working)
1. fonix-core skeleton + health IPC; Electron launches it and falls back to current code if absent.
2. SQLite + secrets move (smallest, measurable).
3. Updater verification (Ed25519 already used; key embedded at build via STONIC_UPDATE_PUBKEY).
4. Computer-control (replace pyautogui/cv2/pytesseract).
5. Voice (replace pipecat/pyaudio), then drop python-runtime from the installer (biggest size/RAM win).
6. Server-side entitlements with short-lived tokens; client only caches, never decides.

## Rules
- Define IPC/protocol first (JSON schema), then implement on either side.
- Every step: benchmark RAM/startup on a 4 GB, 2-core machine before and after.
- Release gates (scripts/start.js verify-stage / verify-package) must keep passing.
- No claim of uncrackable: client code is always inspectable; secrets and licence checks stay server-side.
