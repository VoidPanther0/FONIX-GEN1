# Fonix

Fonix is an AI-first personal assistant: a Windows desktop app (Electron shell + React/Vite UI), a separate Astro website, and a Neon Postgres backend integration.

## Layout

- `Fonix/`: application code (Electron main process, IPC, services, React desktop UI in `Fonix/Desktop UI`).
- `resources/`: Python voice/computer-use engines and the bundled Python runtimes and media.
- `Fonix Ai Webside/`: the Astro marketing site and its Cloudflare Worker API.
- `scripts/`: build, test and helper scripts.
- `docs/`: project documentation.

## Run the desktop app

```
npm install
npm start
```

`npm start` builds the React UI (`Fonix/Desktop UI`) with Vite and then launches Electron, which serves the built UI over `http://127.0.0.1:45678`. Re-run it after UI changes. `Fonix-Launcher.bat` offers the same steps as a menu (install, run, website).

## Build the Windows installer

```
npm run build:win
```

Output goes to `release/`. CI builds it too (`.github/workflows/build-windows-installer.yml`).

## Tests

```
npm test
```

Runs the repository smoke checks (JS syntax, packaged resources, Python runtimes and engines) plus the unit suites in `Fonix/services/*.test.js` and the voice-engine Python tests.

## Neon database

Neon Postgres is the primary database direction. The integration lives in `Fonix/services/neon/` and reads the `NEON_*` / `DATABASE_URL*` variables from the root `.env` (never commit it). The website Worker backend uses the same Neon project: its schema is in `Fonix Ai Webside/neon/migrations/` and sign-in is Neon Auth (Managed Better Auth), proxied by the Worker.

```
npm run neon:migrate   # apply versioned SQL from both migrations folders (direct URL)
npm run neon:smoke     # exercise every configured Neon service end to end
```

The app uses the pooled `DATABASE_URL`; migrations and dumps use `DATABASE_URL_UNPOOLED`. Run migrations and smoke tests only against a disposable/test branch - never production data.

Cross-user isolation check (runs in one transaction and rolls back):

```
FONIX_DB_TEST=1 node scripts/neon-isolation-check.js
```

## Website

```
cd "Fonix Ai Webside"
npm install
npm run build            # Astro production build -> dist/
npm run typecheck:worker # Cloudflare Worker TypeScript check
npm run test:worker      # Worker auth/HTTP and semver unit tests (Node test runner)
npm run deploy           # astro build && wrangler deploy
```

Docs: [`docs/FEATURES.md`](docs/FEATURES.md), [`AGENTS.md`](AGENTS.md), [`roadmap.md`](roadmap.md).

---

DEV SACHIN DEV  
MOD FZ  
TESTER VOIDPANTER
