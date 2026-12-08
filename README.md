# Fonix

Windows desktop AI assistant. Voice, chat, memory, computer-use, gesture control and more, running as an Electron app.

## Run (Electron)

```
npm install
npm start
```

Or double-click `Fonix-Launcher.bat`. `npm start` runs a production Vite build of `Fonix/Desktop UI` (`npm run build:ui`) and then launches Electron, which loads the built UI. No exe needed; re-run `npm start` after UI changes.

## Build the Windows installer

```
npm run build:win
```

Output goes to `release/`. CI builds it too (`.github/workflows`).

## Docs

- [`docs/FEATURES.md`](docs/FEATURES.md): what every file and screen does, feature by feature.
- [`AGENTS.md`](AGENTS.md): guide for AI agents working in this repo.

## Layout

- `Fonix/`: application code (Electron main process, services, React desktop UI in `Fonix/Desktop UI`).
- `resources/`: runtime resources (voice engine, computer-use, Python runtimes, media).
- `scripts/`: build and helper scripts.
- `docs/`: project documentation.
- `.github/`: CI workflows.

---

DEV SACHIN DEV  
MOD FZ  
TESTER VOIDPANTER
