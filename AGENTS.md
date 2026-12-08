# Fonix (folder: Stonic V3): agent guide

Version 1.0.3. Run: `npm start` (builds UI, opens Electron). Build exe: `npm run build:win` (CI: .github/workflows).

Windows desktop AI assistant. Rebuild of the Fonix app (formerly Stonic).

## Layout

- `Fonix/`: application code. `Fonix/Desktop UI/` is the React (Vite) desktop UI.
- `resources/`: runtime resources (voice, computer-use, Python runtimes), copied from Stonic V2 (old folder name).
- `scripts/`: build and helper scripts.
- `supabase/`: backend (migrations, functions) - to be added.
- `.github/`: CI workflows.

## Rules

- Reuse first, repair second, extend third. Edit existing files; no `-v2` / `-new` copies.
- Check `docs/FEATURES.md` before building a feature; update it after.
- Change only what is needed. Search first, read only matching lines.
- Backend, Electron main process and Python engines are out of scope for now.
