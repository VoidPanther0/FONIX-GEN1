# Fonix AI — Product & Engineering Roadmap

**Repository:** `VoidPanther0/FONIX-GEN1`  
**Status:** Proposed roadmap; implementation status must be verified against source code and tests.  
**Principle:** Complete and verify each phase before beginning dependent work. A visible screen or successful prompt submission does not count as a working feature.

## 1. Product vision

Fonix is a personal AI operating companion across desktop, phone and web. It combines a conversational assistant, configurable character, voice, long-term memory, agent orchestration, skills, MCP connectors, browser automation and user-approved device control.

The product should be powerful without pretending that cloud services can replace local device permissions, that client software can be made uncrackable, or that unlimited AI usage can be funded by a small one-time payment.

## 2. Current repository baseline

The latest inspected commit on `main` is `44a008774` (2026-12-08), titled “docs: add phased Fonix product and engineering roadmap”.

Verified observations from the repository at inspection time:

- Root `README.md` still describes a Windows Electron application.
- Root `package.json` still starts Electron 34.5.8 and builds a Windows NSIS installer.
- Desktop UI is React/Vite under `Fonix/Desktop UI/`.
- Existing code includes Python voice/computer-use runtimes, Electron main/preload/IPC services, skills, subagents, MCP-related IPC, memory, awareness and remote-control code.
- Neon-related dependencies, service modules, migration scripts and smoke-test scripts are present. This proves partial integration, not that all Neon services or production data flows are correctly configured.
- `AGENTS.md` is the canonical repository contract and `CLAUDE.md` imports it. The earlier note that backend and Python engines were out of scope no longer matches the file.
- `CLAUDE.md` currently imports `AGENTS.md`.
- The latest commit reports no combined status entries through the inspected GitHub status endpoint. This is not proof that every CI workflow passed.
- The website is Astro-based at `Fonix Ai Webside/` with a Cloudflare Worker API in `worker/`; it must remain a distinct Astro application.

This baseline is not a full source audit. The first phase must map the complete repository, run the available checks and record reproducible bugs before architecture work begins.

## 3. Architecture decisions and constraints

### 3.1 Client, cloud and local execution

Use a hybrid architecture rather than forcing every operation into one location:

- **Cloudflare control plane:** authenticated API, authorization, usage limits, orchestration endpoints, webhook handling, scheduled jobs, update metadata and secure remote-session coordination. Select Workers, Queues, Durable Objects, R2 and other products only when the use case justifies them.
- **Neon Postgres:** primary relational database for users, device registrations, connector metadata, skill/agent metadata, preferences, permissions, usage records, marketplace records and audit metadata. Use versioned SQL migrations, row-level/user-scoped authorization in the API layer, backups and tested restore procedures.
- **Desktop/mobile clients:** UI, local model execution when configured, OS integration, file operations, microphone/camera access and computer control. These operations cannot be moved fully to a cloud server without a local device agent.
- **Provider APIs:** route through a secure provider abstraction. Use server-side credentials only for services Fonix is authorized to operate; support BYOK with encrypted local storage or an approved server-side vault model.
- **Local-first resilience:** core settings, local files and safe basic functions should remain usable during network outages where practical.

The target is a thin, maintainable cloud control plane and a capable client, not an arbitrary “90% client / 10% server” quota. Place each operation where its security, latency, cost and device access requirements make sense.

### 3.2 Desktop runtime migration

The current default branch is still Electron. The target runtime must be decided and migrated with parity gates. If Tauri 2 remains the selected target:

1. Inventory every Electron API, window, tray, updater, protocol handler, IPC channel, native dependency and packaged resource.
2. Define equivalent Tauri commands/events and explicit capability permissions.
3. Keep Python voice and computer-use engines working as supervised sidecars initially.
4. Move suitable native/system services to Rust incrementally, not by mechanically translating Python.
5. Rebuild packaging, auto-update, startup, permissions, crash reporting and recovery.
6. Remove Electron only after feature parity, security review and supported build matrix pass.

Do not mix a runtime migration with a broad UI rewrite in one unreviewable change.

### 3.3 Website

The marketing/product website remains Astro. Rebuild its information architecture and visual system after product capabilities and pricing are real. The website and desktop app may share design tokens and API contracts, but must not become a second unrelated application stack.

### 3.4 Security reality

No desktop application can be guaranteed “uncrackable”. Obfuscation and packaging only raise the effort required to inspect a client; they do not protect embedded secrets. Security must come from server-side authorization, least privilege, signed updates, secret isolation, sandboxing, consent, auditability and rapid patching.

Never ask users to hand over their email password so Fonix can log into AI websites, scrape dashboards or automatically create unofficial API keys. Never bypass provider verification, evade quotas or rotate accounts/keys to defeat rate limits. Use official OAuth/API-key flows and provider-supported free tiers. Notify users when keys are invalid, quota-limited or available again through documented provider status.

## 4. Phased roadmap

## Phase 0 — Repository audit, stabilization and truthful status

**Priority:** P0 · **Status:** In Progress until verified

Scope:
- Map all root folders, desktop modules, Astro website source, Python runtimes, scripts, migrations, workflows, environment variables and deployment targets.
- Reconcile `README.md`, `docs/FEATURES.md`, `AGENTS.md`, `CLAUDE.md` and this roadmap with the code.
- Reproduce reported UI, prompt submission, navigation, streaming, settings persistence, model selection, skills, MCP and website errors.
- Establish baseline commands for install, lint, type-check, tests, desktop build, website build, migration validation and smoke tests.
- Audit Neon integration: connection handling, migration ordering, schema, auth, authorization, data isolation, error handling, secrets and production configuration.
- Audit existing Electron IPC boundaries, Python process lifecycle, permissions, startup behavior and remote-control authorization.
- Add regression tests for every confirmed bug before or alongside its fix.
- Create a feature-status matrix separating working, partial, broken, mock-only and unimplemented behavior.

**Exit gate:**
- Clean install and documented development startup succeed in a clean environment.
- Existing desktop and Astro builds either pass or have individually tracked, reproducible blockers.
- Critical bugs have reproduction steps, owners and regression tests.
- Neon migration and smoke checks run against a disposable test database.
- No feature is labelled Verified without end-to-end evidence.
- A written architecture decision records the desktop runtime target and the Cloudflare/Neon boundary.

No later phase starts until this gate passes.

## Phase 1 — Core architecture, identity, data and security

**Priority:** P0 · Depends on Phase 0

Scope:
- Establish one canonical user/device identity and secure session lifecycle.
- Finalize Neon schemas and migrations for users, devices, preferences, provider configurations, usage, skills, agents, connectors, permissions and audit events.
- Implement tenant isolation, server-side authorization, rate limiting, request validation, safe error handling and abuse controls.
- Move privileged credentials and provider secrets out of renderer/browser code.
- Add encrypted local secret storage for BYOK keys, with clear export/delete/rotation behavior.
- Define Cloudflare Worker API contracts and environment separation for development, staging and production.
- Add structured logs, privacy-aware diagnostics, health checks, backups and restore drills.
- Establish signed release/update metadata and dependency/license scanning.
- Define retention, deletion, export and consent controls for memory and awareness data.

**Exit gate:** auth and device registration pass integration tests; cross-user data access tests fail safely; secrets are absent from client bundles and logs; migrations are repeatable; backup/restore is demonstrated; security review has no unresolved critical/high findings.

**Progress (2026-12-08, Phase 1 foundation pass):**
- Verified: the website schema (`Fonix Ai Webside/neon/migrations/0001_fonix_schema.sql`) applies cleanly to a disposable Neon branch through `npm run neon:migrate`, and re-running is a no-op.
- Verified: cross-user isolation probes for `app_data`, licence status/activation and device-token lookup pass 7/7 against that branch (`FONIX_DB_TEST=1 node scripts/neon-isolation-check.js`, always rolled back).
- Verified: `npm run test:worker` (12 tests covering path/cookie/base64/rate-limit helpers and semver ordering) and `npm run typecheck:worker`.
- Fixed: semver pre-release ordering compared identifiers as text, so `1.2.3-beta.10` sorted below `1.2.3-beta.2`.
- Hardened: renderer-supplied SQL on the Realtime seal path is now restricted to the event log (`Fonix/services/neon/sql-guard.js`, 10 tests) instead of running arbitrary read-only SQL with the database owner's credentials.
- Remaining before the exit gate: remote control after the Supabase removal, a tested backup/restore drill, staging environment separation, and end-to-end sign-in/device tests against a deployed Worker.

**Phase 1.1 progress (2026-12-08):**
- Renderer-facing direct database access removed: `neon:db-health` and `neon:realtime-seal` are no longer exposed by preload or registered in main (the UI never called them). The desktop renderer can no longer reach Postgres.
- Desktop session tokens are stored through `Fonix/services/session-store.js`, which uses the Windows DPAPI key store and migrates the legacy plain `supabase-session.json` only after the protected copy is written (7 tests).
- Device sessions now have expiry, rotation with a 5-minute grace, and replay rejection; the Worker enforces them. Verified at the database layer on a disposable branch (expired / revoked / long-rotated refused, rotation is one-shot).
- Durable shared rate limiting (`public.fonix_rate_limit`) is used by the sensitive auth endpoints, with the in-memory limiter as fallback. Verified with 10 concurrent connections: exactly 5 of 10 allowed at limit 5.
- Structured auth audit events (`public.auth_events`) record sign-in success/failure, device registration, token issuance/rotation and revocation - identifiers only, never tokens or passwords.
- Update metadata verification moved to `Fonix/services/update-verify.js` and now fails closed: no provisioned public key means no update is accepted. `scripts/generate-update-keys.js` provisions the key pair (public key shipped, private key only as a Worker secret). 7 tests.
- Remote control: root cause confirmed (the Supabase Realtime URL is retired and resolves to ''), the useless reconnect timer is no longer started, and the Worker relay design is still outstanding.
- Documented in `docs/DEPLOYMENT.md`: environment separation, secrets, migration order and backup/restore procedure (the drill itself is not yet executed).

**Phase 1.2 progress (2026-12-08):**
- Verified DPAPI session storage inside the real Electron runtime: encryption available, file is a `stonic-dpapi-v1` envelope, no token plaintext, round-trip succeeds (`npm run verify:session-storage`, PASS).
- Durable rate limiting extended to licence activation/request and telemetry/feedback/leads (auth endpoints were already covered).
- Device binding decision: **removed**. `device_id` / `last_ip` were never written or enforced; only expiry and rotation are enforced. A half-enforced binding is worse than none; the token is per-account and approval-based. Recorded in migration 0002 and here.
- Update signing: provisioning steps documented in `docs/DEPLOYMENT.md`; the desktop now fails closed without a key. Key-format compatibility (PKCS#8 Ed25519 from `sign.ts` verified by the desktop verifier) is covered by `update-verify.test.js`. Staging verification is **blocked** (no staging deployment or signing key in this session).
- Remote control: relay architecture designed in `docs/REMOTE-CONTROL.md` (Worker + one Durable Object per user, hibernatable WebSockets, desktop approval, revocable grants). Implementation is **blocked** on a deployed staging Worker and the phone client.
- Staging verification of auth audit events and the full signed-update flow is **blocked** for the same reason.
- Backup/restore drill executed: the disposable `migration-test` branch was restored into a new branch (`restore-drill`, `br-dark-sun-bdszdzac`). All migrations were already present (skipped) and `scripts/neon-isolation-check.js` passed 13/13 on the restored branch. Procedure in `docs/DEPLOYMENT.md`; the drill branch is left in place for the owner to remove.

**Phase 1.3 progress (2026-12-08, staging readiness):**
- Security audit executed: no secret patterns (`sk-…`, `AIza…`, `ghp_…`, `nvapi-…`, JWTs, private keys, Postgres URLs) in the desktop UI bundle, website `dist/` or the PWA; `DATABASE_URL` is read only by `Fonix/services/neon/config.js`/`postgres.js` in the main process; the only renderer log match is the PWA logging a JSON parse error (not the token). Concurrent durable rate limiting was already verified (5 of 10 allowed at limit 5).
- Fixed a startup-crashing regression found by the audit: `services/neon/realtime.js` required the removed `sql-guard` module. `npm test` now checks that every relative `require()` under `Fonix/` resolves, so this cannot silently return.
- **Blocked:** staging Worker environment, separate staging Neon branch/credentials and secrets; Google sign-in, device registration, refresh/rotation/expiry/revocation and audit-event tests against a deployed staging Worker; staging Ed25519 key provisioning and signed-update tests; auth behaviour when Neon is unavailable. No staging deployment or Cloudflare credentials exist in this environment, and no key pair is generated here because its private half must never appear in a session log.
- Remote control is explicitly **future scope**: kept disabled and unimplemented, relay design preserved in `docs/REMOTE-CONTROL.md`, and it does not block the authentication foundation.

**Phase 1.4 final review (2026-12-08, re-run against current source):**
- **Verified locally:** `npm test` (all checks), Electron DPAPI session storage, Desktop UI Vite build, Astro build, Worker typecheck, Worker unit tests (12/12).
- **Verified against disposable infrastructure:** `npm run neon:migrate` on the `migration-test` branch (all migrations already applied, no-op) and isolation/lifecycle/rate-limit probes 13/13; the earlier restored-branch drill also passed 13/13.
- **Verified against deployed staging:** none.
- **Not verified:** Google sign-in, desktop device registration, refresh/rotation/revocation, auth audit persistence and Neon-outage handling on a deployed Worker; the signed-update staging flow.
- **Requires manual owner action:** Cloudflare staging/production deploy and secrets, a staging Neon branch and credentials, Google OAuth origins, and update signing key provisioning (checklist in `docs/DEPLOYMENT.md`).
- **Fixed during review:** stale channel comments in `neon-handlers.js`; a startup-crashing `require('./sql-guard')` left in `realtime.js` (no dangling requires remain) plus a new `npm test` check that every relative require under `Fonix/` resolves.
- **Isolation / RLS evaluation:** the Worker connects as the database owner, so PostgreSQL RLS would not constrain it; isolation today rests on Worker query scoping (reviewed: every user-owned route derives the id from the server session). Recommended hardening is a non-owner runtime role with `SET LOCAL app.user_id` and RLS policies - not implemented.
- **PWA/remote token exposure:** `Fonix/pwa/app.js` reads `stonic_token` from localStorage but nothing writes it, and the website `/app` page still contains the retired Supabase transport; it fails closed because `/api/config/public` no longer exposes Supabase credentials. Both are dead code for the disabled remote feature; they should be removed when the relay is built. Browser tokens should move to HttpOnly cookies rather than localStorage.

**Phase 1.5 staging discovery (2026-12-08, no resources created):**
- Found: Cloudflare Worker `fonix-ai-webside` (account `d633…`, production deployment 2026-12-08T12:28Z) with secret names `APP_TICKET_KEY`, `DATABASE_URL`; no `UPDATE_SIGNING_KEY`. Neon project `weathered-bird-35816513` with branches `production` (default), `migration-test`, `restore-drill`, one role (`neondb_owner`) and one database (`neondb`). No staging Worker, staging branch or restricted role exists.
- Read access through both MCP servers is confirmed; write tools exist but were not exercised.
- Needed after owner approval: a `staging` Neon branch, migrations there, a restricted staging role, a staging Worker environment with its own secrets, Google OAuth staging origins, and a staging update-signing key pair. No production resource will be modified. Plan and cost notes are in `docs/DEPLOYMENT.md`.
- **Phase 1.5 remediation (owner-approved Option B):** the incorrectly created `staging` branch (`br-long-sound-bd0eeg98`, a production data copy) was deleted after confirming it was not the default/production branch and no deployment used it. A dedicated staging project `autumn-math-58352683` (`fonix-staging`, aws-us-east-2, PG 18) was created instead. Its default branch `br-ancient-king-beaoznig` has independent Neon Auth (`ep-hidden-lab-ben5pqdl…/neondb/auth`), the restricted role `fonix_staging_runtime` (read/write on `public`, no schema or database CREATE), and all three migrations applied in order (rerun is a no-op). Verification query: 0 profiles, 0 device_sessions, 0 license_keys, 0 app_data, 0 auth_events, 0 auth users. Cloudflare staging provisioning and integration tests remain.

**Phase 1.5 staging deployment and verification (2026-12-09):**
- **Deployed:** Worker `fonix-ai-webside-staging` (`https://fonix-ai-webside-staging.sachin-sapkota-dev.workers.dev`, latest deployment `e4a62997-9288-4ffd-a6b0-e34fe7be01ee`, `preview_urls` disabled). Independent `env.staging` config and secrets `DATABASE_URL` (restricted role), `APP_TICKET_KEY`, `UPDATE_SIGNING_KEY`; vars `ADMIN_EMAILS`, `NEON_AUTH_BASE_URL` (staging Auth), `UPDATE_KEY_ID=s1`. Production Worker remains unchanged and still returns `signing_not_configured`.
- **Runtime role audit:** `fonix_staging_runtime` is not superuser/createdb/createrole/bypassRLS, has no memberships, owns nothing, has no default ACLs, no `CREATE`/`TEMP` on the database and no `CREATE` on `public`/`neon_auth`; only CRUD on 24 public tables and the 5 identity sequences. `TEMP` inherited from `PUBLIC` was revoked on the staging database. The role password was rotated once after an accidental tool-output exposure; the old value is invalid.
- **Migrations:** added `website/0003_phase1_device_rotation.sql` (`device_sessions.rotated_from`) and `website/0004_phase1_admin_user_list.sql` (admin list reads `profiles.last_sign_in_at` instead of joining `neon_auth."user"`). Both applied and tracked on staging. **Defect found:** the Worker wrote `rotated_from` but no migration created it, so token rotation returned 500 on every database; rotation now passes. Production has not received either migration, so rotation is still broken there and the admin list still needs `neon_auth` access. Production's migration ledger only records `0001_fonix_neon_events.sql`; reconcile it before applying anything there.
- **Verified against deployed staging with synthetic rows:** token accepted; expired/revoked/logged-out tokens 401; cross-user isolation; rotation issues a new token, old refresh replay 401, lineage + `device_token_rotated` audit row; failed sign-in audit row; durable rate limiting 429 under a burst with persisted hits; admin list 200 with `last_sign_in_at` under the restricted role and 403 for non-admins; update signatures accepted, tampered/wrong-key/expired/missing rejected.
- **Staging signing:** independent Ed25519 key (`keyId s1`); public key `Fonix/config/update-public-key.staging.txt`; private key outside Git with restricted ACL. A staging desktop build must set `STONIC_UPDATE_PUBKEY` to that public key. Production signing remains unprovisioned.
- **Not verified:** interactive Google sign-in (needs the owner), staging database-outage recovery, and any production migration/deploy.
- **Phase 1 remains IN PROGRESS** until the production migrations (`0003`, `0004`), production signing decision, and owner sign-in test are handled.

**Phase 1.6 production readiness audit (2026-12-09, read-only):**
- **Verified production shape:** project `weathered-bird-35816513`, default branch `production` (`br-curly-sunset-bdpo4tgy`), PG 18, one login role `neondb_owner` (createdb/createrole/bypassRLS true), 22 public tables, RLS disabled everywhere and 0 policies. `PUBLIC` has CONNECT+TEMP on the database, USAGE (not CREATE) on `public`, no table DML and EXECUTE on every `fonix_*` function. The database is publicly reachable (`block_public_connections: false`, empty IP allow-list).
- **Ledger root cause:** production's `_fonix_neon_migrations` contains only `0001_fonix_neon_events.sql` (`2026-12-08T10:14:47Z`), while every `website/0001` object, index, seed and function exists. At commit `208cc7dd8` the migrator read only the desktop folder; multi-folder `website/` support first appears in `980500506` (two minutes before the production deploy). The migrator is transactional per file + ledger insert, so `website/0001` was applied out-of-band (SQL editor/MCP/manual psql), not by the migrator. The ledger is incomplete, not evidence of schema drift.
- **No unexplained drift:** per-table column/default/index/constraint signatures match staging for every shared table. Only the intended Phase 1 objects differ: `device_sessions` (7 vs 10 columns), plus `auth_events` and `rate_limits` only on staging; `fonix_admin_list_users` still joins `neon_auth."user"`; the other 15 `fonix_*` functions are byte-identical.
- **Data impact:** production has 2 profiles (both with `last_sign_in_at`), 2 entitlements, 3 device sessions (2 active, 1 revoked), 2 licence keys, 0 releases, 2 app_data, 1 admin, 1 update_settings, 1 payment_config and 2 Neon Auth users. `0002` would bound only the 2 active sessions (expiry ~2027-12-08); `0003` is a nullable self-FK; `0004` needs no backfill.
- **Production Worker is older than HEAD:** deployed `2026-12-08T12:28:14Z`, secrets only `APP_TICKET_KEY`/`DATABASE_URL`, and the downloaded bundle contains `syncProfile`/`signPayload` but no `rotated_from`, `rotated_at`, `auth_events` or `fonix_rate_limit`. The migrations are therefore backward compatible with the live Worker, but the Phase 1 security behavior (expiry, rotation, audit, durable rate limits) is not active in production until a Worker deploy.
- **Planned sequence (not executed):** branch backup → rehearse the migrator on a scratch branch (website/0001 re-runs as a no-op and self-records, then 0002–0004) → apply to production with the direct URL → verify → deploy the Phase 1 Worker → backfill `expires_at` for tokens minted during the cutover → create `fonix_prod_runtime` and switch `DATABASE_URL` → verify. Full matrix, rollback and SQL are in `docs/DEPLOYMENT.md`.
- **Restricted role plan:** no superuser/createdb/createrole/bypassRLS/ownership/DDL/TEMP/`neon_auth`; USAGE on `public`, CONNECT on the database, a per-table CRUD matrix, USAGE on the four identity sequences and EXECUTE on `fonix_*` only. One role still serves user and admin routes, so it does not replace tenant isolation; RLS needs a separate transaction/JWT/definer design and a real DB-level negative test.
- **Production signing:** `Fonix/config/update-public-key.txt` is absent, production has no `UPDATE_SIGNING_KEY`, and `/api/update/pubkey` returns 404, so updates are fail-closed. The plan is a production-only Ed25519 pair (`keyId p1`), private key only in a secret manager and the Worker secret, public key committed before the next installer, verified with real accept/reject cases. The staging `s1` key must never be reused.
- **Remaining owner-dependent verification:** interactive Google web and desktop sign-in, profile create/update, database-outage fail-closed behavior, the rotation grace window, session/expiry boundaries, and cookie-vs-Bearer admin authorization. None of these were executed in this audit and must not be marked passing.
- **Production was not modified:** only SELECT/catalog reads, read-only Neon/Cloudflare metadata calls, and `GET /api/health` + `/api/update/pubkey` were issued. No branch, migration, role, secret, deployment or Auth setting was changed. **Phase 1 remains IN PROGRESS.**

**Phase 1.7 production migration and runtime-role rehearsal (2026-12-09, disposable branches):**
- **Scope:** rehearsed the exact production sequence on disposable branches cut from production, using the real migrator and real Worker code. Production stayed read-only and was re-verified afterwards: ledger still 1 row, 22 tables, no `rate_limits`/`auth_events`, deployment still `2026-12-08T12:28:14Z`, secrets still `APP_TICKET_KEY`/`DATABASE_URL`, Auth config unchanged. No production write, deploy, secret, route or role change was made.
- **Branches:** untouched baseline `phase17-baseline` (`br-flat-brook-bd5saqep`), rehearsal `phase17-rehearsal` (`br-bold-morning-bdjuetzj`), and a throwaway rollback branch `phase17-rollback` (`br-crimson-pond-bdn08sck`). All were cut from production `br-curly-sunset-bdpo4tgy` and use distinct endpoints. The rehearsal and rollback branches were migrated; the baseline was never written to.
- **Migration result:** `npm run neon:migrate` against the rehearsal direct URL applied `website/0001`→`0004`; an immediate second run skipped all five files, so the migrator is idempotent. The ledger went from one row (`0001_fonix_neon_events.sql`) to five. `website/0001` re-ran as a no-op and self-recorded through the migrator; no ledger row was hand-inserted.
- **Schema signatures:** baseline `public` was 22 tables with column/default hash `7ac081d2c748763e5941595fb2f2ad21`; after migration it is 24 tables with hash `49748f5c4c8aeafe522cde2bb96ab0e2`, byte-equal to the verified staging hash. `device_sessions` gained `expires_at`/`rotated_at`/`rotated_from` (10 columns) with `rotated_from` an `ON DELETE SET NULL` self-FK and new `device_sessions_expiry_idx`/`device_sessions_rotated_from_idx` indexes; `rate_limits`, `auth_events`, `fonix_rate_limit` and `fonix_rate_limit_cleanup` exist; `fonix_admin_list_users` no longer references `neon_auth` and reads `profiles.last_sign_in_at`.
- **Row counts:** every production-derived count was unchanged across migration (profiles 2, device sessions 3, entitlements 2, licences 2, app_data 2, admins 1, update_settings 1, payment_config 1, releases 0, leads 15, licence requests 1, admin audit 5, feedback 0, bundle files 0). `expires_at` backfilled 2 of 3 sessions; the revoked row stayed NULL, as designed.
- **Runtime role:** created `phase17_runtime` on the rehearsal branch, then tightened it to the code-derived least-privilege matrix: LOGIN/NOINHERIT, no superuser/createdb/createrole/bypassRLS, CONNECT only with database `TEMP` revoked from `PUBLIC`, USAGE (not CREATE) on `public`, no `neon_auth` USAGE, the per-table CRUD grants, USAGE on the four identity sequences, and EXECUTE on all 18 `fonix_*` functions with `PUBLIC` EXECUTE revoked (`pgcrypto` `digest` stays executable). A 47-check SQL suite passed, including denied-DDL/owner/`neon_auth`/ledger/`SET ROLE`/`CREATE ROLE` negatives (all `42501`).
- **Grant-matrix correction (new finding):** `app_data`, `user_characters` and `onboarding` need `SELECT` in addition to INSERT/UPDATE because the Worker upserts use `ON CONFLICT DO UPDATE`, which Postgres treats as a read. Without it those three endpoints returned 500 `permission denied for table …` under the restricted role. This corrects the earlier "INSERT+UPDATE only" plan in `docs/DEPLOYMENT.md`.
- **Worker integration:** the real Worker ran locally (`wrangler dev --local`) against the rehearsal database as `phase17_runtime`, with synthetic bearer device sessions and a local-only ticket key. All 39 request-path checks passed: `/api/me/profile` GET/PATCH, `/api/me/app-data`, `/api/me/character`, `/api/me/onboarding`, `/api/leads`, `/api/me/entitlement`, `/api/license/status|request`, the three telemetry ingests, `/api/feedback`, `/api/auth/app/refresh` (rotation, replay 401, old-token grace), `/api/auth/app/logout`, admin `/api/admin/me|users|overview|audit|licenses|telemetry|settings|releases` (create 201, delete 200), and 401/403 negatives.
- **Persistence proof:** rate limits were written to `rate_limits` (7 rows), auth audit rows to `auth_events` (rotation/revoke/refresh-failed), telemetry/feedback/leads rows landed, and release create/delete plus admin audit rows persisted — all proving the DB-backed function paths rather than the in-memory fallback. `ADMIN_EMAILS` gating returned 200 for an admin bearer and 403 for a non-admin bearer on both read and mutating admin routes.
- **Cross-user isolation result:** with RLS disabled everywhere and 0 policies, `phase17_runtime` can read all 5 profiles and 32 device sessions; a `where user_id = …` query returned only the caller's 1 profile / 20 sessions. Isolation therefore still rests entirely on Worker query scoping; the restricted role bounds blast radius (no DDL, owner rights or `neon_auth`) but is not a tenant boundary.
- **Rollback rehearsal:** a throwaway branch was migrated to 24 tables (hash `49748f5c…`, 5 ledger rows) and then reset to its parent with `reset_from_parent`. It returned to the 22-table baseline (hash `7ac081d2…`), the ledger dropped back to the single `0001` row, and `rate_limits` was gone with all original counts intact. The deployed pre-Phase-1 Worker bundle contains no `rotated_at`, `rotated_from`, `auth_events` or `fonix_rate_limit` references, so restoring the branch and redeploying that known-good Worker is a valid rollback. Reversing the schema under the new Worker would still break authentication, so branch/PITR restore is the supported path.
- **Hygiene:** the project's existing `.dev.vars` was backed up, replaced only for the run and restored byte-for-byte (SHA-256 verified); the temporary listener, role/connection strings, test scripts and wrangler state were deleted; nothing was printed that contained a credential. No commit or push was made. The three scratch branches are left in place because branch deletion is destructive and was not explicitly requested.
- **Remaining risks after 1.7 (all still true for production):** production migrations `0003`/`0004` are not applied, so the Phase 1 security behavior (expiry, rotation, audit, durable rate limits) is inactive until a Worker deploy; real Google web/desktop sign-in is unverified; with 1.7 alone there is still no DB-enforced tenant isolation (single role, no RLS, Worker-side scoping only); one role serves both user and admin routes; and `digest` remains `PUBLIC`-executable. Phase 1.8 below addresses the isolation gap on a branch only. **Phase 1 remains IN PROGRESS** pending owner-approved execution on production.

**Phase 1.8 DB-enforced tenant isolation (2026-12-09, disposable branch):**
- **Scope and production state:** designed and implemented RLS plus transaction-scoped identity in `Fonix Ai Webside/neon/migrations/0005_phase18_tenant_rls.sql` and the Worker DB layer, then proved it end-to-end on a fresh branch. Production stayed read-only and was re-verified unchanged: ledger still 1 row, 22 tables, RLS 0 tables/0 policies, no `phase18_runtime` role, and no deployment, secret or Auth change. **Phase 1 remains IN PROGRESS.**
- **Branch and role:** `phase18-rls` (`br-billowing-breeze-bdcm8t03`) cut from production `br-curly-sunset-bdpo4tgy`. The real migrator applied `website/0001`→`0005` (ledger 1→6 rows, 24 tables). `phase18_runtime` (created through Neon as a read/write role) verified `rolsuper=false`, `rolbypassrls=false`, `rolcreatedb=false`, `rolcreaterole=false`, LOGIN, and owns no tables.
- **Identity model:** before protected statements the Worker opens one transaction and calls `set_config('app.user_id', $1, true)` and `set_config('app.is_admin', $2, true)` — the parameterised form of `SET LOCAL`. PostgreSQL discards both at COMMIT/ROLLBACK, so a pooled connection cannot carry one request's tenant into the next. `public.fonix_current_tenant()`/`fonix_is_admin()` read those settings; a blank/missing value yields NULL/false, so queries fail closed. Identity is derived only from the validated session (`profiles.id` or the device-token lookup); no route accepts a client-supplied user id.
- **Covered tables (22 tables, 62 policies):** user-owned `profiles`, `entitlements`, `device_sessions`, `app_data`, `user_characters`, `onboarding`, `license_requests` and own-row `license_keys`/`feedback`; insert-only attribution on `leads`; admin-only reads on `app_open_events`, `run_events`, `onboarding_step_events`, `auth_events`, `admin_audit_log` and `admins`; public read with admin write on `releases`, `dynamic_updates`, `bundle_files`, `update_settings` and `payment_config`; `rate_limits` has RLS and no policy, so only its definer functions can touch it. `feedback.user_id` was added and backfilled by email. The migrator ledger and `fonix_neon_events` keep no RLS.
- **Privileged boundary:** narrowly scoped `SECURITY DEFINER` functions (owned by the table owner, pinned `search_path`) cover operations that must legitimately cross tenants or run as system: device-token touch/rotate/revoke, auth-audit writes, rate limiting/cleanup, telemetry ingest, feedback capture and licence activation. Tenant queries, upserts and licence status/request functions stay `SECURITY INVOKER` under RLS. **Correction (Phase 1.9):** `0005` does not revoke the default `PUBLIC` EXECUTE, so "EXECUTE granted only to the app role" was aspirational; the production SQL needs the explicit revoke/grant.
- **Admin path:** `worker/routes/admin.ts` sets `{ userId, isAdmin: true }` in the same transaction for every admin read/write; the flag is still gated by the existing `ADMIN_EMAILS` check. Admin identity sees all tenants; a tenant identity calling the same `fonix_admin_*` functions sees only its own row or nothing.
- **Direct-DB negatives (branch):** no identity returned 0 rows on every user table; tenant A and B each saw exactly their own profiles/sessions/app_data/characters/onboarding/entitlements/keys; system tables returned 0 for tenants. Cross-tenant INSERT/UPDATE on `app_data`, `profiles`, `device_sessions`, `entitlements`, `license_requests`, `leads`, `feedback`, `auth_events`, `rate_limits` and `releases` was denied `42501` or affected 0 rows; moving an existing row to another `user_id` was denied; `DELETE` on `app_data` affected 0 rows; `SET row_security=off` was rejected; a `SET LOCAL` identity in one request did not leak into the next (that request saw 0 profiles and `app.user_id` reset to blank). Legitimate own-row writes still work: a brand-new tenant inserted its own `profiles` and `device_sessions` row, and an own `app_data` INSERT plus `ON CONFLICT` upsert and profile `syncProfile` upsert succeeded.
- **Definer/admin positives:** token touch returned only the token's profile while anonymous SELECT saw nothing; rate limit allowed 2 and blocked the 3rd; auth-audit, telemetry and feedback writes landed through the definer path; invalid licence activation returned `invalid_key`; `fonix_license_status(other_id)` under tenant A returned null; an admin release insert passed RLS and stopped at the table check constraint while a tenant insert was denied; `fonix_admin_list_users` returned 2 for an admin and 1 for a tenant.
- **HTTP regression:** local `wrangler dev` against the branch as `phase18_runtime` passed 27/27 checks: health, public config/releases/update, bearer `/api/me/profile` GET/PATCH, `/api/me/app-data|character|onboarding`, `/api/leads`, `/api/me/entitlement`, `/api/license/status|request`, telemetry, feedback, admin `/api/admin/users|overview|telemetry|audit` (200) and non-admin 403, and 401 without a token. Forged `userId`/`user_id` values in query strings or bodies were ignored: the profile stayed A, A's monthly licence (not O's lifetime) was returned, app-data/lead/feedback rows were attributed to A (or NULL for anonymous), and O saw none of it.
- **Rollback:** all changes are additive and reversible without data loss: `alter table … disable row level security`, drop the 62 policies, drop `fonix_current_tenant`/`fonix_is_admin`, and optionally drop `feedback.user_id` after deciding its retention. The definer functions are backward compatible with the old Worker (the 1-arg feedback handler remains). Disable RLS first, then redeploy the older Worker, or restore the branch/PITR; do not reverse the schema under the 1.8 Worker.
- **Deployment order (not executed):** branch/backup → apply `website/0005` to production in a low-traffic window → deploy the 1.8 Worker immediately → verify with the direct-DB and HTTP suites. Between the migration and the Worker deploy, authenticated/admin DB routes fail closed while public website/update routes keep working. A zero-downtime rollout needs a two-step migration (functions first, RLS second) or old-path fallbacks; that split is a recommended follow-up, not done here.
- **Limitations:** one database role still serves both user and admin requests; the admin flag is set by the Worker, not by a separate DB credential. `set_config` is a built-in any login role can call, so RLS protects against application scoping bugs and accidental cross-tenant queries, not against arbitrary SQL execution by a compromised app role; SQL injection is separately mitigated by parameterised queries and the absence of dynamic SQL on user paths. `license_keys` has no user UPDATE/DELETE policy (activation stays definer-only). Real Google sign-in and the production apply remain open.
- **Hygiene:** `.dev.vars` backed up and restored byte-for-byte (SHA-256 verified), the local listener stopped, test tokens/functions/rows removed, and row counts returned to baseline (profiles 2, sessions 3, entitlements 2, keys 2, app_data 2, leads 15, feedback/telemetry/auth/rate 0). The scratch branch `phase18-rls` and role `phase18_runtime` remain because deletion is destructive. No commit or push was made.

**Phase 1.9 independent security audit and production-sequence rehearsal (2026-12-09, disposable branches):**
- **Scope and production state:** audited the 1.8 code, `0005`, all 62 policies and all privileged functions, then rehearsed the exact production sequence on branches cut from production. Production stayed read-only and was re-verified: ledger 1 row, 22 tables, RLS 0/0, 0 `SECURITY DEFINER` functions, no custom runtime role, latest Worker deployment still `2026-12-08T12:28:14Z`, no secret/Auth/route change. **Phase 1 remains IN PROGRESS.**
- **Count correction:** `0005` creates 14 functions, of which **12 are `SECURITY DEFINER`** and 2 (`fonix_current_tenant`, `fonix_is_admin`) are invoker helpers. The prompt's "14 SECURITY DEFINER functions" conflated the totals.
- **Branches and migration:** `phase19-baseline` (`br-polished-block-bdr9u92c`), `phase19-rehearsal` (`br-autumn-meadow-bdontf1z`), `phase19-rollback` (`br-empty-salad-bd0aeq39`). The real migrator took the rehearsal from 22 tables / 1 ledger row to 24 tables / 6 ledger rows with 62 policies and 12 definers; a second run skipped every file, proving idempotency without a hand-inserted ledger row.
- **Two-step rollout proven:** applying the 14 function definitions first (0 policies, 0 RLS) and the RLS/policy half second left the pre-1.8 owner-role Worker fully working at both stages (profiles 2, sessions 3, keys 2), so the Phase 1.8 fail-closed window can be removed by splitting `0005` into `0005a`/`0005b`.
- **HIGH finding — Neon `read_write` role is not least privilege:** the role created through Neon had SELECT/INSERT/UPDATE/DELETE on **all 24 tables** (including `_fonix_neon_migrations`, `rate_limits`, `auth_events`, `admins`, `license_keys`) plus default privileges granting `arwd`/`rU` on all future tables/sequences. Phase 1.8's `phase18_runtime` was created the same way, so its documented per-table matrix was inaccurate. The 1.9 rehearsal created the role without grants, applied an explicit matrix, and revoked the default privileges; a newly created table/sequence now grants the role nothing.
- **MEDIUM findings:** (1) `0005` never revokes the default `PUBLIC` EXECUTE — all 25 `fonix_*` functions were PUBLIC-executable until the explicit revoke; (2) `entitlements` keeps tenant INSERT/UPDATE policies, so a tenant identity can self-grant `lifetime` (no HTTP route does this today); (3) definer functions trust caller-supplied `p_user_id` (`fonix_activate_license`, 2-arg feedback) and caller-supplied telemetry/auth-event identifiers, with no `p_user_id = fonix_current_tenant()` guard — not HTTP-reachable, but missing defense-in-depth.
- **LOW/info:** `license_keys_own_select` exposes `key_hash`; `device_sessions` own INSERT allows NULL expiry; `license_requests` direct INSERT bypasses the cooldown; `fonix_admin_extend_license` returns ok when RLS updates 0 rows; public SELECT on global content and no-RLS ledger/events are intentional and match no-grant/definer-only access.
- **Runtime-role negatives:** attributes LOGIN, INHERIT with 0 role memberships (so inheritance grants nothing), NOSUPERUSER/NOCREATEDB/NOCREATEROLE/NOBYPASSRLS/NOREPLICATION, owns 0 relations; no USAGE on `neon_auth`; no `CREATE` on `public`; no database TEMP; no access to the ledger, `rate_limits`, `auth_events` or `license_keys` DELETE; `CREATE ROLE`, `SET ROLE neondb_owner`, `CREATE TABLE` and `TRUNCATE` all `42501`. Verified final grants: EXECUTE on 25/25 `fonix_*` for the role and 0/25 for `PUBLIC`; sequence USAGE only on the three identity sequences.
- **Direct-DB and HTTP re-verification:** no identity saw 0 tenant rows; tenant A saw 1 profile and none of O's data; cross-tenant INSERT denied `42501`; cross-tenant UPDATE affected 0 rows; admin identity saw 2 profiles/3 sessions/2 keys/5 audit rows; `SET row_security=off` rejected; identity did not leak between pooled requests. The real Worker under `wrangler dev` as `phase19_runtime` passed **22/22** routes (public, profile GET/PATCH with forged ids ignored, app-data, leads, entitlement, licence status, admin 200/403/401, expired/unknown token 401, telemetry and feedback). Typecheck passed, 12/12 unit tests passed, and the site built 26 pages.
- **Rollback:** the documented SQL rollback ran on `phase19-rollback` after a full `0005` apply — 62 policies dropped, RLS disabled on 22 tables, 2 helpers dropped, data and ledger intact (profiles 2, sessions 3, keys 2, leads 15, audit 5). `reset_from_parent` was not re-run because the project returned `branches limit exceeded`; Phase 1.7 already proved branch reset. Do not reverse the schema under the 1.8 Worker.
- **Corrected production order (not executed):** create the role without `read_write` and apply the explicit grants/revokes → apply `0005a` functions → switch `DATABASE_URL` to the runtime role and deploy the 1.8 Worker → apply `0005b` RLS → run the direct-DB/HTTP checks and rollback. Applying single-file `0005` as-is would ship the over-privileged role and PUBLIC EXECUTE.
- **Limitations and owner actions:** one role still serves users and admins; `app.is_admin` is Worker-set and a fully compromised Worker credential can read all tenants. Interactive Google web/desktop sign-in and the production apply remain unverified and need the owner (browser sign-in, production OAuth redirect URIs, then the migration/Worker sequence). `.dev.vars` was restored byte-for-byte (SHA-256, still 338 bytes), temporary runners/DSNs were removed, and the audit made no commit or push (only `docs/DEPLOYMENT.md` and `roadmap.md` are modified); the `phase19-*` branches/role remain because deletion is destructive.

## Phase 2 — Runtime reliability and cross-platform foundation

**Priority:** P0 · Depends on Phase 1

Scope:
- Complete the selected desktop runtime migration only after a full Electron feature inventory.
- Preserve existing React/Vite UI behavior while replacing the shell and IPC in controlled slices.
- Keep Python engines as managed sidecars until equivalent native implementations are proven.
- Standardize service lifecycle, cancellation, timeouts, crash recovery, logging and inter-process contracts.
- Support Windows first, then macOS and Linux with explicit feature capability differences.
- Establish Android/iOS companion app architecture and secure device pairing.
- Make installation, first-run setup, updates, rollback and uninstall predictable.
- Optimize memory, CPU, startup time and idle usage for low-end PCs.

**Exit gate:** installer and upgrade/rollback work on clean test machines; critical existing workflows pass parity tests; supported OS builds pass CI; no orphaned background processes; resource budgets are measured and documented.

## Phase 3 — New interface, settings and character experience

**Priority:** P1 · Depends on Phase 2

Scope:
- Redesign the desktop UI around a clear home, chat, voice, agents, skills, connectors, memory, activity and settings information architecture.
- Build a consistent design system with accessible components, keyboard navigation, responsive layouts and reduced-motion support.
- Make theme, layout, density, accent, panels and dashboard widgets configurable.
- Consolidate sub-agent, model, provider, voice, privacy, startup, device and automation controls in a coherent Settings area.
- Rebuild the Fonix wave/assistant presence with configurable animation and performance settings.
- Add configurable assistant personas and interaction styles, such as Jarvis, Friday, Ultron-inspired and companion modes. Avoid copyrighted character assets, voices or branding.
- Keep separate Text Mode and Voice Mode with shared conversation state and consistent permissions.
- Every visible control must have a real state transition, persistence and error state. Remove dead buttons and misleading placeholders.

**Exit gate:** core navigation, settings persistence, text and voice entry points pass UI and integration tests; accessibility and performance checks pass; no placeholder control is represented as a working capability.

## Phase 4 — Model gateway and coding-agent integrations

**Priority:** P1 · Depends on Phase 1 and Phase 3

Scope:
- Build a provider-neutral model gateway with capability metadata, model IDs, context limits, tool support, pricing/usage metadata and health status.
- Add official integrations for OpenAI, Anthropic/Claude, Google Gemini, DeepSeek, xAI/Grok, Kimi, OpenRouter, NVIDIA and other supported providers as contracts permit.
- Support user-owned OpenCode-compatible provider/API configuration where officially supported; do not assume OpenCode itself exposes a universal hosted API.
- Integrate coding workflows with OpenCode and Claude Code through documented CLI/API interfaces, scoped project access and user approval.
- Allow users to select a default “Brain” and configure fallback order by capability, cost, latency and availability.
- Refresh model catalog metadata on a scheduled basis with cache, source timestamps, validation and graceful fallback. Never claim that every new model is supported merely because its name appears in a list.
- Support local LLM runtimes such as Ollama and other tested compatible endpoints.
- Display key status, quota/rate-limit state, estimated usage and provider errors accurately.
- Offer BYOK as the default path for provider usage; any Fonix-funded inference must have explicit budgets and limits.

**Exit gate:** each listed provider has a real authentication and inference test, model refresh handles provider outages, fallback does not bypass quotas, and coding agents cannot access unrelated files or execute risky actions without approval.

## Phase 5 — Skills system and skills marketplace

**Priority:** P1 · Depends on Phases 1–4

Scope:
- Rebuild the Skills page around installed, available, disabled, update-needed and permission-required states.
- Define a versioned skill manifest, input/output contract, capability declaration, permissions, dependencies and compatibility metadata.
- Support skill creation, editing, testing, import/export, enable/disable, version pinning and rollback.
- Add searchable marketplace discovery, categories, ratings/reviews, publisher identity, release history and clear license information.
- Add safe installation, signature/hash verification, static scanning, sandboxing and permission prompts.
- Support local/private skills and published free/paid skills without silently granting system access.
- Add research-assisted skill discovery and recommendations, with citations and source provenance.

**Exit gate:** install/update/disable/uninstall works; malicious or malformed test packages are rejected or sandboxed; permissions are enforced at runtime; marketplace metadata and installed versions remain consistent.

## Phase 6 — MCP connectors and connector marketplace

**Priority:** P1 · Depends on Phases 1, 4 and 5

Scope:
- Build a dedicated Connectors tab with discover, connect, configure, test, enable/disable, reconnect, logs and revoke flows.
- Implement MCP client support with explicit server transport, authentication, tool/resource/prompt discovery and protocol version handling.
- Establish a connector SDK and compatibility test suite before scaling the catalog.
- Prioritize a verified initial set, then expand toward 100+ and later 1,000+ connectors only as quality, support and security permit.
- Cover productivity, communication, storage, development, browser, calendar, project management and smart-device services.
- Provide a connector marketplace with provider, permissions, scopes, data handling, pricing, compatibility and publisher verification.
- Support user-owned AI/provider connections as selectable brains where licensing and APIs permit.
- Require least-privilege OAuth scopes, secure token storage, per-connector revocation and tool-call audit logs.
- Treat connector output as untrusted data; do not allow tool output to override system or user instructions.

**Exit gate:** each released connector passes contract, auth, permission, timeout, error and revocation tests. Catalog size is never used as a substitute for working integrations.

## Phase 7 — Personal Jarvis agent orchestration

**Priority:** P1 · Depends on Phases 4–6

Scope:
- Build a planner/orchestrator that decomposes user requests into explicit tasks and assigns work to specialized agents.
- Add agent profiles with role, model, tools, skills, memory scope, permissions, budgets and timeout limits.
- Add task queue, progress events, cancellation, retries, checkpoints, approvals and final summaries.
- Allow parallel sub-agents only when tasks are independent and resource budgets permit.
- Add browser agent capabilities with isolated sessions, domain allowlists, download controls and visible action history.
- Build an Agent Town/visual workspace with a larger navigable world, agent status, task relationships and MCP-enabled agents. The visualization must reflect real execution state, not simulated activity.
- Add proactive suggestions only when enabled, with a clear explanation of why Fonix made the suggestion.
- Add task templates for research, coding, file organization, planning and approved workflows.

**Exit gate:** agents can complete tested multi-step tasks, report partial failure honestly, stop on request, respect tool scopes and produce an auditable action trace.

## Phase 8 — Memory, awareness and adaptive character

**Priority:** P1 · Depends on Phases 1 and 7

Scope:
- Provide user-controlled short-term and long-term memory with inspect, edit, export, delete, pause and retention controls.
- Separate facts, preferences, tasks, summaries and inferred patterns. Label inferred information and allow correction.
- Add configurable character tone, name, role, boundaries, response style and memory scope.
- Improve awareness using explicit opt-in signals, local activity context and user-defined routines.
- Add proactive reminders and contextual suggestions with quiet hours, sensitivity controls and a global pause switch.
- Allow agents to propose improvements based on task outcomes, but never silently rewrite permissions, memory rules or their own trusted code.
- Send optional, privacy-filtered diagnostics only with consent. Users can inspect and delete collected data.

**Exit gate:** memory operations are transparent and reversible; awareness can be disabled completely; no sensitive observation is collected without consent; agent self-improvement requires review and approval.

## Phase 9 — Voice platform

**Priority:** P2 · Depends on Phases 3, 4 and 8

Scope:
- Deliver reliable Text Mode and Voice Mode with interruption, cancellation, push-to-talk, wake-word options and clear microphone state.
- Add a curated voice catalog targeting at least 20 masculine-presenting and 20 feminine-presenting options, subject to provider availability and licensing.
- Show provider, language, quality, latency, cost and availability for each voice.
- Support custom voice creation/cloning only through providers' official consent and identity-verification workflows.
- Integrate providers such as ElevenLabs only through documented APIs and user-authorized credentials.
- Store voice preferences per character and device; provide preview, delete and reset controls.
- Keep a local/low-bandwidth fallback where practical.

**Exit gate:** voice latency and reliability targets are measured; interruption works; microphone permissions are explicit; custom voice consent and deletion are tested.

## Phase 10 — Desktop automation and remote device control

**Priority:** P2 · Depends on Phases 2, 7 and 8

Scope:
- Expand local PC management for files, apps, windows, clipboard, screenshots, processes and approved shell tasks.
- Provide a dedicated permission center with per-action and per-folder scopes.
- Add safe routines for startup, scheduled tasks and background jobs with visible schedules, logs, pause and revoke controls.
- Build secure phone-to-PC pairing so a user can request an approved task from outside the home network.
- Support remote task submission, progress, file transfer and result retrieval through authenticated, encrypted sessions.
- Require confirmation for destructive operations, external messages, payments, account changes and sensitive data transfers.
- Add VPS support for workloads that genuinely belong in a remote environment; separate VPS permissions and credentials from local device access.
- Support local LLMs and remote model endpoints with capability and hardware checks.

**Exit gate:** pairing/revocation, device identity, encrypted transport, replay protection, permission enforcement, offline behavior and remote task audit tests pass. No unauthenticated public PC-control endpoint is permitted.

## Phase 11 — Astro website and web product

**Priority:** P2 · Depends on Phases 1–6

Scope:
- Audit and rebuild the existing Astro website using the actual product architecture and shipped features.
- Create clear product, features, download, documentation, pricing, account, changelog, status, support and legal sections.
- Add the Skills and Connectors marketplace to the website with shared API contracts and user account state.
- Add secure authentication, account/device management and connector/skill publishing workflows.
- Add a web workspace for approved tasks and remote device requests where supported.
- Add a website builder workflow that uses the user's Startup Guide project knowledge as structured input for requirements, architecture, design, security, SEO and deployment recommendations.
- Keep generated website code in a user-controlled project/repository. Show previews, diffs, tests and deployment confirmation.
- Add SEO, accessibility, analytics with consent, performance budgets and clear legal/privacy disclosures.
- Ensure the site never claims a capability that the current release does not provide.

**Exit gate:** Astro production build passes; core pages are accessible and responsive; account and marketplace flows use authenticated APIs; no fake listing, pricing or feature status is published.

## Phase 12 — Social media and productivity workflows

**Priority:** P2 · Depends on Phases 6, 7 and 11

Scope:
- Add official connectors for supported social platforms.
- Build content research, draft generation, calendar planning, analytics summaries and performance recommendations.
- Allow users to approve each publish action and configure platform-specific limits.
- Provide brand voice, audience, campaign and content memory with user controls.
- Do not promise “10x growth”; measure outcomes and report uncertainty honestly.
- Add workflows for email, calendar, documents, project management and personal administration through official APIs.

**Exit gate:** each platform integration uses official APIs and scopes; draft and publish are separate actions; approval, audit logs, rate limits and account revocation work.

## Phase 13 — Community, open-source governance and release channels

**Priority:** P2 · Depends on Phase 0 and applies throughout

Scope:
- Publish a clear open-source license, third-party notices, attribution, contribution guide, security policy and supported component boundaries.
- Keep original Fonix code, assets and branding provenance documented. Do not claim every dependency or reused component was authored from scratch.
- Accept external issues, feature requests and pull requests through a documented review process.
- Use automated CI, static analysis, dependency/license checks, tests and AI-assisted review as support tools. A human maintainer remains responsible for merge decisions.
- Add release channels: stable/main, beta and isolated experiment branches.
- Promote changes through pull requests and CI; publish changelogs, migration notes, checksums/signatures and rollback instructions.
- Provide an opt-in update feedback channel where users can submit a bug report, logs and reproduction steps after reviewing what will be shared.
- Consider user-requested updates, but do not promise automatic acceptance or deployment of untrusted code.

**Exit gate:** contribution and release policies are documented; branch protections and CI checks are active; release artifacts are signed where supported; rollback is tested.

## Phase 14 — Pricing, sustainability and funding

**Priority:** P2 · Depends on verified usage/cost data

Proposed offer structure:
- **Free:** core assistant, local features, community skills/connectors and BYOK/local-model support with reasonable limits.
- **Basic Lifetime:** target one-time price up to US$10, with clearly defined included features and support limits.
- **Pro Lifetime:** target one-time price up to US$20, with a larger but explicitly bounded feature/support allowance.

These prices are targets, not a promise of unlimited hosted inference, storage, voice minutes or connector costs forever. Lifetime means the lifetime of the product/service under published terms, not unlimited third-party consumption. Hosted model usage must be BYOK, capped, sponsored, donated or separately funded. Validate payment fees, taxes, refunds, infrastructure, support and ongoing maintenance before launch.

Additional funding may include voluntary donations and Buy Me a Coffee-style support. Do not inject ads into a user's PC, browser or applications. Any website sponsorship must be clearly labelled and must not influence model outputs.

**Exit gate:** unit economics, provider costs, legal terms, refunds, taxes and usage caps are reviewed; pricing page matches enforceable product entitlements.

## Phase 15 — Advanced capabilities and scale

**Priority:** P3 · Depends on all relevant earlier phases

Scope:
- Expand connector catalog toward 1,000+ only with automated compatibility and security verification.
- Expand agent marketplace and advanced multi-agent collaboration.
- Improve Agent Town simulation and operational visualization without fabricating agent work.
- Add optional Web3 wallet/account integrations only when a concrete user need exists, with no custody of private keys and strong transaction confirmation.
- Add VPS orchestration, advanced local model routing and multi-device continuity.
- Improve model discovery and capability benchmarking as providers evolve.
- Add advanced personalization and optional integrations based on measured demand and support capacity.

**Exit gate:** each advanced capability has a threat model, measurable value, support plan and end-to-end tests. Scale targets do not override quality or security.

## 5. Cross-phase acceptance standard

A feature may be marked **Verified** only when all relevant conditions pass:

1. The real user flow works from UI to backend/provider/device and back.
2. Data persists and reloads correctly where persistence is expected.
3. Loading, empty, offline, permission-denied, timeout, rate-limit and failure states are handled.
4. Authorization and per-user data isolation are tested.
5. Risky actions have scoped permissions, confirmation and cancellation.
6. Automated tests, relevant lint/type checks and production builds pass.
7. Logs and diagnostics do not expose secrets or unnecessary personal data.
8. Documentation, screenshots and user-facing status match the implementation.
9. No known critical/high issue remains unresolved for the feature.
10. The tested OS, provider, model and environment are recorded.

A prompt being accepted or a page being visible is not proof of completion. If a request is accepted but execution fails, show **Failed** or **Needs attention**, preserve the error context and do not silently mark the task complete.

## 6. Delivery and branch flow

- `main`: stable, protected release branch.
- `beta`: integrated candidate features and wider regression testing.
- `experiment/<topic>`: prototypes, migrations and risky investigations.
- Feature branches should be short-lived and focused.
- Pull requests require linked issue/goal, scope, test evidence, screenshots for UI changes, migration notes and security impact.
- CI must run the checks relevant to changed paths. A green UI build alone cannot approve backend, security or migration changes.
- Promotion order: experiment → reviewed feature branch → beta → stable.
- Keep a known-good release and a documented rollback path.

## 7. Immediate next actions

1. Finish Phase 0 repository inventory and bug reproduction.
2. Confirm the actual Astro website source path and deployment project.
3. Run desktop UI build, root tests, Neon migration/smoke tests and website build in a clean environment.
4. Audit the latest commit's changed files and CI workflows; fix regressions before adding marketplace features.
5. Decide and document the desktop runtime migration target and parity plan.
6. Finalize Neon schema/auth ownership and Cloudflare Worker API boundaries.
7. Update `README.md` and `docs/FEATURES.md` only after the audit has verified current behavior.

**Roadmap governance:** this document describes intended product direction. It does not assert that planned features exist, guarantee dates or authorize unsafe automation. Update statuses only with source-level and test evidence.
