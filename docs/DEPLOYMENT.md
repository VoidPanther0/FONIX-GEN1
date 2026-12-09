# Deployment, environments and recovery

Status: staging is provisioned, deployed and tested (2026-12-09). The backup/restore drill has still not been executed against a real branch in this phase; do not treat it as verified until it is.

## Environments

| Environment | Worker | Database | Secrets |
|---|---|---|---|
| Local | `wrangler dev` from `Fonix Ai Webside/` | root `.env` (usually a disposable Neon branch) | `.dev.vars` (git-ignored) or `wrangler secret` for remote |
| Staging | `wrangler deploy --env staging` (`env.staging` in `wrangler.jsonc`, Worker `fonix-ai-webside-staging`) | dedicated Neon project `fonix-staging` (`autumn-math-58352683`), branch `br-ancient-king-beaoznig` | staging-only secrets; never production values |
| Production | `wrangler deploy` | the production Neon branch | `wrangler secret put` values; never in the repo |

The desktop app reads its API base from `STONIC_API_BASE` (`Fonix/services/local-api.js`) and its database settings from the root `.env` for development only - `.env` is not packaged.

Required Worker secrets: `DATABASE_URL`, `APP_TICKET_KEY`, `UPDATE_SIGNING_KEY`, `NEON_AUTH_BASE_URL` (var), `ADMIN_EMAILS` (var). `SUPABASE_URL` / `SUPABASE_PUBLISHABLE_KEY` remain only while the Supabase storage/admin paths are still used.

## Database migrations

```
npm run neon:migrate
```

Applies `Fonix/services/neon/migrations/*.sql` and `Fonix Ai Webside/neon/migrations/*.sql` in filename order, tracked in `_fonix_neon_migrations`. Always run it against a disposable branch first, then the target branch. Migrations are additive (`IF NOT EXISTS` / `CREATE OR REPLACE`); take a branch snapshot before any migration that rewrites data.

Production's ledger is incomplete: it records only `0001_fonix_neon_events.sql` even though `website/0001` is fully applied. The reconciliation and rehearsal procedure is in "Production readiness audit (Phase 1.6)" below. Do not hand-insert ledger rows.

## Signed updates

The desktop accepts update metadata only when it verifies against a public key shipped with the app (`Fonix/services/update-verify.js`). Provision it once:

1. `node scripts/generate-update-keys.js` — writes `Fonix/config/update-public-key.txt` (commit it) and prints the PKCS#8 private key once.
2. `cd "Fonix Ai Webside" && npx wrangler secret put UPDATE_SIGNING_KEY` and paste the private key. Keep `UPDATE_KEY_ID` in `wrangler.jsonc` in sync (default `k1`).
3. Deploy, then compare `GET /api/update/pubkey` with the committed public key: they must match.
4. Publish a release through the admin panel and check `/api/update/exe?current=<old>&platform=win32` returns a `signed` block whose payload verifies against the shipped key (`Fonix/services/update-verify.test.js` covers the verification itself).
5. Negative check: tamper with the payload in a test client and confirm the desktop treats it as "no update".

Without a provisioned key the desktop accepts no update at all (fail closed). Staging now has its own key and the flow was verified against the deployed Worker; production still has **no** signing key, so production updates remain disabled.

## Backup and restore

Neon branches are copy-on-write and the project keeps a restore window. A branch or a point-in-time branch is the backup primitive:

1. **Before risky work:** create a branch from the target branch (Neon console/CLI/MCP) or take a snapshot. Record its id.
2. **Restore:** create a new branch at the desired timestamp/LSN from the backup, then verify it:
   - apply migrations: `DATABASE_URL=<branch> npm run neon:migrate` (expect "skip" for everything already applied);
   - run the read-only-ish isolation probes: `FONIX_DB_TEST=1 DATABASE_URL_UNPOOLED=<branch> node scripts/neon-isolation-check.js` (all probes roll back);
   - spot-check `select count(*)` on `profiles`, `license_keys`, `device_sessions` against expectations.
3. **Promote:** point the Worker's `DATABASE_URL` secret at the restored branch only after verification, then redeploy. Keep the old branch until the new one has served traffic.

Never point a restore drill at the production branch. A drill on a restored disposable branch passed in Phase 1.2 (13/13 probes); re-run the steps above before any real restore.

## Staging environment (provisioned 2026-12-09)

Staging is a separate Neon project and a separate Worker. It shares nothing with production except the Cloudflare account and the Astro build output.

| Resource | Value |
|---|---|
| Worker | `fonix-ai-webside-staging` at `https://fonix-ai-webside-staging.sachin-sapkota-dev.workers.dev` |
| Neon project | `autumn-math-58352683` (`fonix-staging`), region `aws-us-east-2`, PostgreSQL 18 |
| Branch / database | `br-ancient-king-beaoznig` / `neondb` |
| Neon Auth | independent endpoint `ep-hidden-lab-ben5pqdl.neonauth.c-9.us-east-2.aws.neon.tech/neondb/auth`; staging trusted origin is the staging Worker URL |
| Runtime role | `fonix_staging_runtime` |
| Secrets (names only) | `DATABASE_URL`, `APP_TICKET_KEY`, `UPDATE_SIGNING_KEY` |

The first attempt created a `staging` *branch* of production; it copied production rows and Auth records, so it was deleted (after confirming it was not the default branch and no deployment used it) and replaced by the dedicated project above.

### Runtime role audit

`fonix_staging_runtime` has: superuser false, createdb false, createrole false, bypassRLS false, no role memberships, owns no relations or schemas, no default ACLs. It has CONNECT but not CREATE/TEMP on `neondb`; USAGE but not CREATE on `public`; no `neon_auth` usage; SELECT/INSERT/UPDATE/DELETE on 24 `public` tables and USAGE on the 5 identity sequences. `TEMP` was inherited from the default `PUBLIC` grant and was revoked on the staging database. Its password was rotated once after an accidental exposure in tool output; the old value is invalid.

### Migration state

Applied in order and tracked in `_fonix_neon_migrations`: `0001_fonix_neon_events.sql`, `website/0001_fonix_schema.sql`, `website/0002_phase1_security.sql`, `website/0003_phase1_device_rotation.sql`, `website/0004_phase1_admin_user_list.sql`, `website/0005_phase18_tenant_rls.sql`.

- `0003` adds `device_sessions.rotated_from`. The Worker wrote that column but no migration created it, so every device-token rotation failed with a 500. Fixed in the repository and on staging.
- `0004` rewrites `fonix_admin_list_users` to read `profiles.last_sign_in_at` instead of joining `neon_auth."user"`, so the admin page works without granting `neon_auth` access to the runtime role.
- `0005` (tenant RLS) was applied to staging on 2026-12-09 through the official migrator (`npm run neon:migrate`, direct URL). Verified afterwards: ledger 6 rows, 24 public tables, 62 policies on 22 RLS-enabled tables, 25 `fonix_*` functions. The Phase 1.9 audit findings (PUBLIC EXECUTE revoke, `entitlements` tenant write policies, definer caller-id guards) are still unfixed in the migration file and should be resolved before the production apply.

**Production has not received `0003` or `0004`.** Device-token rotation is still broken there until migrations are applied. Production's `_fonix_neon_migrations` table records only `0001_fonix_neon_events.sql` even though the website schema exists, so reconcile the ledger (and review `website/0001`/`0002` for idempotency) before running the migration tool against production.

### Staging update signing

Generated with `node scripts/generate-update-keys.js`-equivalent key material. The private PKCS#8 key is a staging Worker secret and is kept outside Git at `%USERPROFILE%\.fonix-staging\update-signing-key.txt` (ACL restricted to the current user); move it to a proper secret manager and delete the file once it is stored there. The public key is `Fonix/config/update-public-key.staging.txt` (`keyId` `s1`), not the production/desktop default. A staging desktop build must be produced with `STONIC_UPDATE_PUBKEY` set to this value (or copy that file over `Fonix/config/update-public-key.txt` in the staging artifact only). Production remains fail-closed until its own key is provisioned.

### OAuth

The staging Auth provider is Neon's shared Google provider (`type: shared`), and the staging Worker origin is already on its trusted-domain allowlist. The routes the browser will use are:

- `https://fonix-ai-webside-staging.sachin-sapkota-dev.workers.dev/api/auth/callback`
- `https://fonix-ai-webside-staging.sachin-sapkota-dev.workers.dev/api/auth/app/callback`

If you switch staging to your own Google OAuth client, register those exact redirect URIs. Production OAuth settings were not changed. Actual Google sign-in must be completed interactively by the owner; it is not covered by automated tests.

### Deployed staging verification (2026-12-09)

Against the deployed staging Worker with synthetic rows only:

- health and public feed reachable; `GET /api/update/pubkey` returns `keyId s1` and matches the staging public key;
- device token accepted, expired rejected (401), revoked rejected (401), logout revokes (401 afterwards);
- cross-user isolation: user B's token returns only B's profile;
- token rotation issues a new token, the old refresh token is rejected on replay, lineage and a `device_token_rotated` audit event are written;
- failed sign-in writes a `sign_in_failed` audit event;
- durable rate limiting returns 429 under a burst and persists hits in `rate_limits`;
- admin user list returns 200 with `last_sign_in_at` under the restricted role; non-admin gets 403;
- signed update feed verifies with the staging key; modified payload, wrong key, expired payload and missing key are rejected; production `/api/update/pubkey` still returns `signing_not_configured`;
- all synthetic rows were deleted afterwards (profiles, sessions, licences, entitlements, releases, settings, audit rows, rate-limit rows and Auth users all 0).

Not verified: interactive Google sign-in, automatic recovery when the staging database is unavailable, and any production-side change.

## Production readiness audit (Phase 1.6, 2026-12-09)

Status: **read-only audit and plan.** No production write, migration, deploy, secret change or Auth change was made. Production is still the 2026-12-08T12:28:14Z deployment.

### Verified production state

| Item | Verified value |
|---|---|
| Neon project | `weathered-bird-35816513` ("Fonix AI"), `aws-us-east-2`, PostgreSQL 18 |
| Default branch | `production` = `br-curly-sunset-bdpo4tgy` |
| Login roles | no custom application role; `neondb_owner` is the only app role (superuser false; createdb, createrole and bypassRLS true). Neon-managed roles `cloud_admin`, `neon_service`, `neon_superuser`, `neon_auth` and `token_roles` also exist |
| Public tables | 22: the 20 `website/0001` tables, `fonix_neon_events`, `_fonix_neon_migrations` |
| Migration ledger | exactly one row: `0001_fonix_neon_events.sql`, applied `2026-12-08T10:14:47Z` |
| `device_sessions` | 3 rows (2 active, 1 revoked); columns stop at `revoked_at` (7 columns) |
| 0002 objects | absent: no `rate_limits`, `auth_events`, `fonix_rate_limit`, `fonix_rate_limit_cleanup` |
| Admin user list | still the `website/0001` body; joins `neon_auth."user"` |
| Other functions | the other 15 `fonix_*` functions are byte-identical to staging |
| Data | 2 profiles (both with `last_sign_in_at`), 2 entitlements, 2 licence keys, 0 releases, 2 app_data rows, 1 admin, 1 update_settings, 1 payment_config, 2 Neon Auth users |
| RLS | disabled on all 22 tables; 0 policies |
| `PUBLIC` grants | CONNECT + TEMP on the database; USAGE (not CREATE) on `public`; no table DML; EXECUTE on every `fonix_*` function |
| Network | `block_public_connections: false`, `allowed_ips: []` (reachable from the public internet with credentials) |
| Worker | deployed `2026-12-08T12:28:14Z`; secrets `APP_TICKET_KEY`, `DATABASE_URL`; no `UPDATE_SIGNING_KEY`; `/api/update/pubkey` returns 404 |
| Deployed code | contains `syncProfile`, `signPayload` and `device_sessions`; does **not** contain `rotated_from`, `rotated_at`, `auth_events` or `fonix_rate_limit` |
| Auth | trusted origin is the production Worker URL; `allow_localhost: true` |

The per-table column/default/index/constraint signatures match staging for every shared table. The only structural differences are the intended Phase 1 additions: `device_sessions` (10 columns on staging) and the `auth_events` / `rate_limits` tables.

### Why the ledger only records 0001

- The ledger row is timestamped `2026-12-08T10:14:47Z`.
- At commit `208cc7dd8` (author time `2026-12-08T10:26:11Z`) `scripts/neon-migrate.js` read only `Fonix/services/neon/migrations`; it could not see the website folder.
- Multi-folder support with the `website/` prefix first appears in commit `980500506` (`2026-12-08T12:26:53Z`), two minutes before the production deployment (`12:28:14Z`).
- Production has every `website/0001` object, index, seed and function, but no `website/0001...` ledger row.
- The migrator applies each file and its ledger insert in one transaction, so it cannot leave applied schema without a ledger row.

Conclusion: `website/0001` was applied out-of-band (SQL editor, MCP `run_sql` or manual psql), not by the migrator. The ledger is incomplete, not evidence of a different or drifted schema. Do not fix this by inserting a ledger row by hand.

### Safe reconciliation and migration sequence (rehearsed on branches, not run on production)

1. **Backup:** create a branch `pre-phase1-<timestamp>` from `production` and record its id. Confirm the project's point-in-time restore window in the Neon console; that window is plan-dependent and was not verified here. An encrypted `pg_dump -Fc` kept off-repo is the fallback if branch restore is unavailable.
2. **Rehearse on a scratch branch** cut from `production` (never run the first attempt on production): `DATABASE_URL_UNPOOLED=<scratch direct URL> npm run neon:migrate`.
3. Expect `website/0001` to re-run as a no-op and self-record, then `website/0002`, `0003`, `0004` to apply. The re-run is safe because `website/0001` uses `IF NOT EXISTS` for every object, `CREATE OR REPLACE` for functions, and `ON CONFLICT DO NOTHING` for the three seed rows; production already has the unique email index and two distinct profile emails.
4. Verify the rehearsal manifest: ledger has 5 rows; `device_sessions` has 10 columns including the `rotated_from` self-FK; `rate_limits` and `auth_events` exist; `fonix_rate_limit` and `fonix_rate_limit_cleanup` exist; `fonix_admin_list_users` has no `neon_auth` reference; and the counts above are unchanged.
5. **Production:** apply the same command against the production **direct** connection string (`DATABASE_URL_UNPOOLED`), not the pooled one.
6. Verify on production, then deploy the Phase 1 Worker. The old deployed Worker ignores the new nullable columns, so migrations are backward compatible; the new Worker needs them, so database first.
7. Immediately after the Worker deploy, run the gap backfill below. The old Worker can mint tokens with `expires_at` NULL between migration and deploy, and the new Worker accepts NULL expiry as "never expires".
   ```sql
   update public.device_sessions
      set expires_at = created_at + interval '365 days'
    where expires_at is null and revoked_at is null;
   ```

Do not manually insert `website/0001` into the ledger. The migrator's own transactional insert is the only history writer; re-running the file verifies and records it without fabricating an "applied" claim.

### Data impact and rollback

- `website/0002` adds nullable columns and backfills only the 2 non-revoked sessions (`created_at` on 2026-12-08, so expiry around 2027-12-08). The 1 revoked row is excluded and stays NULL, which is harmless because `revoked_at` already rejects it.
- `website/0003` adds a nullable self-reference (`rotated_from ... on delete set null`) and an index; all existing rows are NULL and the table has 3 rows.
- `website/0004` replaces only `fonix_admin_list_users`; it reads `profiles.last_sign_in_at`, which is set on both existing profiles. Older rows with NULL would display NULL rather than an error.
- Rollback, preferred: restore the pre-migration branch (or PITR), point `DATABASE_URL` at the restored branch and redeploy the known-good Worker version.
- Schema-only rollback is only safe after reverting the Worker to the pre-Phase-1.2 version: restore the `website/0001` admin function, drop `device_sessions_rotated_from_idx` and `rotated_from`, drop the 0002 functions/tables/indexes and then the `expires_at`/`rotated_at` columns. Rolling the schema back under the new Worker breaks authentication.
- Leave the `website/0001` ledger row in place while its objects exist; remove only the rows for migrations actually reversed.

### Restricted production runtime role (plan; rehearsed on a branch)

Create `fonix_prod_runtime` only **after** `0004` is applied. It must not receive `neon_auth` usage, schema ownership, DDL, `TEMP`, or membership in `neon_superuser`.

- Attributes: LOGIN, NOSUPERUSER, NOCREATEDB, NOCREATEROLE, NOBYPASSRLS, NOINHERIT; grants given directly.
- Database: `GRANT CONNECT ON DATABASE neondb`; no CREATE; `REVOKE TEMP ON DATABASE neondb FROM PUBLIC` (matches staging).
- Schema: `GRANT USAGE ON SCHEMA public`; no CREATE; no `neon_auth`.
- Tables (current Worker code): SELECT/INSERT/UPDATE on `profiles`, `entitlements`, `device_sessions`, `payment_config`, `license_keys`, `feedback`, `app_open_events`, `rate_limits`; **SELECT/INSERT/UPDATE on `app_data`, `onboarding`, `user_characters`** (the Worker upserts use `ON CONFLICT DO UPDATE`, which requires table `SELECT`; omitted this and the restricted role returned 500 `permission denied`); INSERT on `leads`, `auth_events`; SELECT/UPDATE on `update_settings`; SELECT/INSERT on `bundle_files`, `license_requests`, `admin_audit_log`, `run_events`, `onboarding_step_events`; SELECT on `admins`; SELECT/INSERT/UPDATE/DELETE on `releases` and `dynamic_updates` (admin CRUD). No DELETE on the other tables; `rate_limits` DELETE is only needed if the unused cleanup function is scheduled.
- Sequences: USAGE on `license_keys_id_seq`, `license_requests_id_seq`, `admin_audit_log_id_seq` (and `auth_events_id_seq` after `0002`). `fonix_neon_events_id_seq` is not used by the website Worker.
- Functions: revoke EXECUTE on all `fonix_*` functions from PUBLIC and grant it to the role. `pgcrypto`'s `digest` stays executable (it is called by `fonix_key_hash` as invoker). Re-run the revoke/grant after adding new `fonix_*` functions.
- Connection: pooled host, `sslmode=require`; password only in a secret manager and the Worker secret. Rotate on any exposure and never print it.
- Verify with `has_schema_privilege`, `has_database_privilege`, `has_table_privilege`, `has_function_privilege`, `rolsuper/rolbypassrls`, and a real login smoke test (`/api/health`, `/api/me/profile`, admin list, licence flow).

This role bounds blast radius (no DDL, no `neon_auth`, no owner rights). It does **not** provide tenant isolation: one role serves user and admin routes, so the database cannot distinguish them, and every user-owned query still relies on the Worker's `where user_id = ...` scoping.

### Phase 1.7 rehearsal results (2026-12-09, disposable branches)

Executed the whole pre-production sequence on branches cut from production `br-curly-sunset-bdpo4tgy`. Production was read-only throughout and re-verified afterwards (ledger 1 row, 22 tables, no `rate_limits`/`auth_events`, deployment `2026-12-08T12:28:14Z`, secrets `APP_TICKET_KEY`/`DATABASE_URL` unchanged).

- **Branches:** untouched baseline `phase17-baseline` (`br-flat-brook-bd5saqep`), migrated rehearsal `phase17-rehearsal` (`br-bold-morning-bdjuetzj`), and throwaway rollback `phase17-rollback` (`br-crimson-pond-bdn08sck`). Distinct endpoints from production and from each other.
- **Migrator:** `DATABASE_URL_UNPOOLED=<direct URL> npm run neon:migrate` applied `website/0001`→`0004`; an immediate re-run skipped all five files. Ledger went 1 → 5 rows. `website/0001` re-ran as a no-op and recorded itself transactionally; nothing was hand-inserted.
- **Schema before → after:** 22 tables / hash `7ac081d2c748763e5941595fb2f2ad21` → 24 tables / hash `49748f5c4c8aeafe522cde2bb96ab0e2` (equals staging). `device_sessions` 7 → 10 columns with the `rotated_from` self-FK (`ON DELETE SET NULL`); `rate_limits`, `auth_events`, `fonix_rate_limit`, `fonix_rate_limit_cleanup` added; `fonix_admin_list_users` no longer reads `neon_auth`.
- **Row counts:** unchanged (profiles 2, sessions 3, entitlements 2, licences 2, app_data 2, admins 1, update_settings 1, payment_config 1, releases 0, leads 15, licence requests 1, admin audit 5, feedback 0, bundle files 0). `expires_at` backfilled 2 of 3 sessions; the revoked one stayed NULL.
- **Runtime role `phase17_runtime`:** LOGIN/NOINHERIT, no superuser/createdb/createrole/bypassRLS, CONNECT only, database `TEMP` revoked from `PUBLIC`, USAGE (not CREATE) on `public`, no `neon_auth`, the per-table matrix above, USAGE on the four identity sequences, EXECUTE on all 18 `fonix_*` functions with `PUBLIC` EXECUTE revoked. A 47-check SQL suite passed; DDL, ledger read, `neon_auth` read, profile DELETE/TRUNCATE/ALTER, admins UPDATE, `SET ROLE` and `CREATE ROLE` were all denied `42501`.
- **Grant-matrix correction:** `app_data`, `user_characters` and `onboarding` require `SELECT` as well as INSERT/UPDATE because `ON CONFLICT DO UPDATE` performs a read. Without it the three upsert endpoints failed 500 under the restricted role. The matrix above is updated; apply this when creating the production role.
- **Worker integration:** real Worker run locally with `wrangler dev --local` against the rehearsal database as `phase17_runtime`, using synthetic bearer device sessions and a local-only ticket key. 39/39 checks passed across user routes, telemetry, feedback, licence status/request, refresh rotation + replay rejection + old-token grace, logout, admin read routes, admin release create (201)/delete (200), and 401/403 negatives. Rate limits (7 rows) and auth audit rows persisted in the database, proving the DB-backed paths rather than the in-memory fallback.
- **Isolation evidence:** RLS is disabled on every `public` table and there are 0 policies; `phase17_runtime` can read all 5 profiles and 32 sessions, while a `where user_id = …` query returns only the caller's rows. The restricted role is not a tenant boundary — isolation remains Worker query scoping.
- **Rollback rehearsal:** migrated throwaway branch (24 tables, hash `49748f5c…`, 5 ledger rows) → `reset_from_parent` → 22 tables, hash `7ac081d2…`, ledger back to one `0001` row, `rate_limits` gone, original counts intact. The deployed pre-Phase-1 Worker bundle references none of `rotated_at`, `rotated_from`, `auth_events` or `fonix_rate_limit`, so branch/PITR restore plus redeploying that known-good Worker is a valid rollback. Do not reverse schema under the new Worker.
- **Hygiene:** `.dev.vars` backed up and restored byte-for-byte (SHA-256 verified); temporary listener, connection strings, test scripts and wrangler state deleted; no credential printed; no commit/push. The three scratch branches remain (deletion is destructive and was not explicitly requested).

### Phase 1.8 tenant-isolation rehearsal (2026-12-09, disposable branch)

Designed and verified database-enforced tenant isolation on `phase18-rls` (`br-billowing-breeze-bdcm8t03`), a fresh branch cut from production `br-curly-sunset-bdpo4tgy`. Production stayed read-only and was re-verified afterwards: ledger 1 row, 22 tables, RLS 0 tables / 0 policies, no `phase18_runtime` role, and no deployment or secret change. **Phase 1 remains IN PROGRESS.**

**Migration `Fonix Ai Webside/neon/migrations/0005_phase18_tenant_rls.sql`**

- Applied through the real migrator: `website/0001`→`0005`, ledger 1 → 6 rows, 24 tables. `feedback.user_id` was added and backfilled by the email captured at submission.
- RLS was enabled on 22 tables with 62 policies; the ledger and `fonix_neon_events` are intentionally left without RLS.

| Table group | Tables | Tenant access | Admin/system access |
|---|---|---|---|
| User-owned | `profiles`, `entitlements`, `device_sessions`, `app_data`, `user_characters`, `onboarding`, `license_requests` | own rows (`user_id = app.user_id`) | admin read/write where the route needs it |
| User-owned, read-only | `license_keys`, `feedback` | own `SELECT` only | admin read/write |
| Attribution only | `leads` | `INSERT` with `user_id` NULL or own id; no user read | admin read |
| System telemetry/audit | `app_open_events`, `run_events`, `onboarding_step_events`, `auth_events`, `admin_audit_log`, `admins` | no access | admin read; writes through definer functions |
| Global content | `releases`, `dynamic_updates`, `bundle_files`, `update_settings`, `payment_config` | public `SELECT` (the website/desktop have no session) | admin write |
| Infrastructure | `rate_limits` | no access (RLS with no policy) | definer functions only |

**Identity and transaction safety**

- `worker/lib/neon.ts` now exposes `sqlAs`/`oneAs`, which run the identity statement and the protected statement through the Neon driver's `transaction()` API, so both execute in the same server-side transaction.
- Identity is `select set_config('app.user_id', $1, true), set_config('app.is_admin', $2, true)` — the parameterised form of `SET LOCAL`. Values are always written (empty string when absent), and PostgreSQL discards them at COMMIT/ROLLBACK, so a pooled connection cannot leak a tenant into the next request.
- `public.fonix_current_tenant()` and `public.fonix_is_admin()` read the settings through `current_setting(..., true)` and `nullif(...)`; missing/blank identity fails closed (no rows, not all rows).
- Identity comes only from the validated session (`profiles.id`) or the device-token lookup. Every user route uses `s.user.id`; no route reads a user id from the query string or body. Admin routes set `{ userId, isAdmin: true }` only after the `ADMIN_EMAILS` check.

**Privileged boundary**

These are `SECURITY DEFINER`, owned by the table owner, with `search_path = pg_catalog, public`. **Correction (Phase 1.9):** `0005` does not revoke the default `PUBLIC` EXECUTE grant, so on the 1.8 branch every `fonix_*` function was PUBLIC-executable. The production SQL must include the `REVOKE EXECUTE ON ALL FUNCTIONS IN SCHEMA public FROM PUBLIC` and the explicit grant to the runtime role described in the Phase 1.9 section.

- `fonix_touch_device_session`, `fonix_rotate_device_session`, `fonix_revoke_device_session` — token authentication happens before the user is known.
- `fonix_log_auth_event` — structured auth audit is system data.
- `fonix_rate_limit`, `fonix_rate_limit_cleanup` — global counters.
- `fonix_ingest_app_events`, `fonix_ingest_run_events`, `fonix_ingest_onboarding` — telemetry is write-only from the app.
- `fonix_submit_feedback` (1-arg and 2-arg) — anonymous feedback and signed-in attribution.
- `fonix_activate_license` — must find and claim an unowned key.

Tenant CRUD, upserts, `fonix_license_status`, `fonix_request_status`, `fonix_request_license` and the `fonix_admin_*` readers stay `SECURITY INVOKER` and are constrained by RLS.

**Direct-DB evidence on `phase18_runtime`**

- Attributes: `rolsuper=false`, `rolbypassrls=false`, `rolcreatedb=false`, `rolcreaterole=false`, LOGIN, owns no relations.
- No identity → 0 rows on every user-owned table. Tenant A vs B → each saw exactly its own profile, sessions, app-data, character, onboarding, entitlement and licence rows; system tables returned 0.
- Admin identity → 2 profiles, 3 sessions, 2 entitlements, 2 licences, 15 leads, 5 audit rows. Tenant identity calling `fonix_admin_list_users` returned 1 row; admin returned 2.
- Cross-tenant INSERT/UPDATE was denied `42501` (or 0 rows when the `USING` clause filtered the target) on `app_data`, `profiles`, `device_sessions`, `entitlements`, `license_requests`, `leads`, `feedback`, `auth_events`, `rate_limits` and `releases`; moving an existing row to another `user_id` was denied; `DELETE` on `app_data` affected 0 rows.
- `SET row_security=off` was rejected (`query would be affected by row-level security policy`). A request that set tenant A saw 1 profile; the next request saw `app.user_id` blank and 0 profiles.
- A brand-new tenant identity could insert its own `profiles` and `device_sessions` row (the `WITH CHECK` clause accepted matching `user_id`), while the same tenant deleting another tenant's profile affected 0 rows. RLS blocks cross-tenant writes without blocking legitimate own-row creates.
- Definer paths worked as designed: token touch returned only the token's profile, anonymous SELECT still saw 0; rate limit allowed 2 and blocked the 3rd; audit/telemetry/feedback writes landed; invalid licence activation returned `invalid_key`; `fonix_license_status(other_id)` under tenant A returned null.

**HTTP regression**

`wrangler dev --local` ran the current Worker against the branch as `phase18_runtime` with synthetic bearer device sessions. 27/27 checks passed: health, public config/releases/update, `/api/me/profile` GET/PATCH, `/api/me/app-data|character|onboarding`, `/api/leads`, `/api/me/entitlement`, `/api/license/status|request`, telemetry, feedback, admin `/api/admin/users|overview|telemetry|audit` (200) and non-admin 403, and 401 without a token. Forged `userId`/`user_id` values in the query string or body were ignored: the profile stayed A, A's monthly licence was returned instead of O's lifetime licence, and app-data/lead/feedback rows were attributed to A (NULL for anonymous). `O` saw none of A's rows.

**Rollout and rollback**

1. Branch/backup production; apply `website/0005` with the direct URL in a low-traffic window.
2. Deploy the 1.8 Worker immediately. Between steps 1 and 2 the authenticated/admin DB routes fail closed (they see no identity) while public website/update routes keep working.
3. Verify with the direct-DB negatives and the HTTP suite before switching the runtime role / declaring Phase 1 done.

Rollback is data-preserving:

```sql
-- 1. stop enforcing RLS (fast, reversible)
alter table public.profiles disable row level security;
-- ... repeat for each of the 22 tables ...
-- 2. drop the policies
drop policy if exists profiles_own_select on public.profiles;
-- ... repeat for all 62 policies, or drop them by name from pg_policies ...
-- 3. drop the identity helpers
drop function if exists public.fonix_is_admin();
drop function if exists public.fonix_current_tenant();
-- 4. optional: drop feedback.user_id after deciding retention
-- alter table public.feedback drop column if exists user_id;
```

The definer functions are backward compatible with the old Worker (the one-argument feedback function remains), so disabling RLS/policies first and then redeploying the older Worker is a valid rollback. Do not reverse the schema while the 1.8 Worker is running; branch/PITR restore is the fallback.

**Known limitations**

- One database role still serves both user and admin requests; the admin flag comes from the Worker after the `ADMIN_EMAILS` gate, not from a separate DB credential.
- `set_config` is a built-in that any login role can call. RLS therefore protects against application scoping bugs and accidental cross-tenant queries, not against arbitrary SQL execution by a compromised application role. SQL injection is separately mitigated by parameterised statements and the absence of dynamic SQL on user paths.
- `license_keys` has no user `UPDATE`/`DELETE` policy; activation and admin changes stay definer/admin-only.
- The single-migration rollout has a short fail-closed window. A zero-downtime rollout needs a two-step migration (identity/functions first, RLS enable second) or old-path fallbacks in the Worker; that split is the recommended follow-up.
- Real Google web/desktop sign-in and the production apply are still unverified.

Still not verified for production: the actual `0003`–`0005` migration/deploy, interactive Google sign-in, and the production RLS apply.

### Phase 1.9 independent security audit and production-sequence rehearsal (2026-12-09, disposable branches)

Audited Phase 1.8 (migration `0005`, identity model, the 62 policies and the runtime role) and rehearsed the proposed production sequence on fresh branches cut from production. **Production was not modified:** ledger still 1 row, 22 tables, RLS 0 tables / 0 policies, 0 `SECURITY DEFINER` functions, no custom runtime role; the latest Worker deployment is still `2026-12-08T12:28:14Z`; no secret, Auth or route change. **Phase 1 remains IN PROGRESS.**

**Count correction.** `0005` defines 14 new functions, not 14 `SECURITY DEFINER` functions: **12 are `SECURITY DEFINER`** and 2 (`fonix_current_tenant`, `fonix_is_admin`) are `SECURITY INVOKER` helpers. Both counts are audited below.

**Branches (all cut from `production br-curly-sunset-bdpo4tgy`):** untouched baseline `phase19-baseline` (`br-polished-block-bdr9u92c`), migrated rehearsal `phase19-rehearsal` (`br-autumn-meadow-bdontf1z`), rollback throwaway `phase19-rollback` (`br-empty-salad-bd0aeq39`). Production data was copied by the branch cut only.

**Migration and idempotency.** The real migrator (`DATABASE_URL_UNPOOLED=<direct> npm run neon:migrate`) applied `website/0001`→`0005` on a fresh production-state branch: ledger 1 → 6 rows, 22 → 24 tables, 62 policies on 22 tables, 12 definer functions. A second run skipped all five website files (`up to date`), so the migrator is idempotent and no ledger row was hand-inserted.

**Two-step rollout rehearsal (new, previously only recommended).** `0005` creates all 14 functions before its first `enable row level security`, so the file can be split at that line:

| Stage | Functions | Definer | Policies | RLS tables | Owner-role reads (old Worker) |
|---|---|---|---|---|---|
| Functions only | 25 `fonix_*` | 12 | 0 | 0 | profiles 2, sessions 3, keys 2 |
| RLS + policies | 25 `fonix_*` | 12 | 62 | 22 | profiles 2, sessions 3, keys 2 |

Creating the privileged functions first is additive and the pre-1.8 Worker does not call them; enabling RLS second does not affect the old Worker because it connects as `neondb_owner` (`BYPASSRLS`). This split removes the fail-closed window described in Phase 1.8 and is the recommended production order (below).

**Runtime role (corrected least-privilege matrix).** `CREATE ROLE phase19_runtime LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS`, `search_path=pg_catalog, public`, USAGE (not CREATE) on `public`, CONNECT only (database `TEMP` revoked from `PUBLIC`), no `neon_auth` USAGE and no membership in any role. Effective grants after correction:

| Table | Runtime privilege |
|---|---|
| `profiles`, `entitlements`, `app_data`, `user_characters`, `onboarding` | SELECT, INSERT, UPDATE |
| `device_sessions`, `license_requests` | SELECT, INSERT |
| `license_keys` | SELECT, INSERT, UPDATE (admin key creation; tenant has SELECT-only policy) |
| `leads` | SELECT, INSERT |
| `feedback` | SELECT, UPDATE |
| `admin_audit_log` | SELECT, INSERT |
| `app_open_events`, `run_events`, `onboarding_step_events`, `admins` | SELECT |
| `releases`, `dynamic_updates` | SELECT, INSERT, UPDATE, DELETE |
| `bundle_files` | SELECT, INSERT |
| `update_settings`, `payment_config` | SELECT, INSERT, UPDATE |
| `rate_limits`, `auth_events`, `_fonix_neon_migrations`, `fonix_neon_events` | none (definer/admin paths only) |

Sequences: USAGE only on `license_keys_id_seq`, `license_requests_id_seq`, `admin_audit_log_id_seq`. There is **no DELETE** on any tenant table and no access to the ledger, `auth_events`, `rate_limits` or `neon_auth`. Verified negatives as `phase19_runtime`: ledger read, `neon_auth.user`, `CREATE TABLE`, `CREATE ROLE`, `SET ROLE neondb_owner`, `TRUNCATE profiles`, `DELETE license_keys`, `SELECT rate_limits` all `42501`; database TEMP `false`; schema CREATE `false`.

**Findings**

| # | Severity | Finding | Evidence | Required fix |
|---|---|---|---|---|
| 1 | **HIGH** | Creating the runtime role through Neon with `access: read_write` is not least privilege: it granted SELECT/INSERT/UPDATE/DELETE on **all 24 tables** (including `_fonix_neon_migrations`, `rate_limits`, `auth_events`, `admins`, `license_keys`) and added `ALTER DEFAULT PRIVILEGES` (`arwd` on future tables, `rU` on future sequences) for `phase19_runtime`. Phase 1.8's `phase18_runtime` was created the same way, so the documented per-table matrix and "no DELETE" statement were not true of that role. | `has_table_privilege` matrix + `pg_default_acl` before/after | Do **not** use `access: read_write` for the production role. Create the role without grants (or revoke all first), grant the table/sequence matrix explicitly, then `ALTER DEFAULT PRIVILEGES FOR ROLE neondb_owner IN SCHEMA public REVOKE ALL ON TABLES/SEQUENCES FROM <role>`. Verified: a newly created table/sequence now gives the role no privilege. |
| 2 | **MEDIUM** | `0005` never revokes the default `PUBLIC` EXECUTE on functions. On the branch all 25 `fonix_*` functions (including the 12 definer functions) were executable by `PUBLIC`; the `0005` header and the Phase 1.8 docs claim "granted only to the application role". | `has_function_privilege('public', …)` = true for every `fonix_*` | Add `REVOKE EXECUTE ON ALL FUNCTIONS IN SCHEMA public FROM PUBLIC` (then grant the runtime role) to the production SQL. Re-verified after the revoke: zero `fonix_*` functions PUBLIC-executable |
| 3 | **MEDIUM** | `entitlements` has tenant `INSERT` and `UPDATE` policies (`entitlements_own_insert/update`). Any SQL executed with a tenant identity can set its own `plan='lifetime'`, `status='lifetime'`, `period_end=NULL`. No HTTP route exposes this today (activation is definer-only), but entitlement is billing-authoritative and should not be tenant-writable. | Tenant probe changed own row to `lifetime`, then restored | Remove the tenant INSERT/UPDATE policies; keep entitlement writes on `fonix_activate_license` and the admin identity. |
| 4 | **MEDIUM** | Definer functions trust caller-supplied tenant ids: `fonix_activate_license(p_user_id, …)` can bind an unowned key to **any** user id and write that user's entitlement; the 2-arg `fonix_submit_feedback(…, p_user_id)` attributes feedback to any tenant; `fonix_log_auth_event` and the three telemetry ingests accept caller-supplied `user_id`/`email`. The Worker always derives these from the session, so this is not HTTP-reachable; it is missing defense-in-depth for the "compromised app role" case. | Function bodies + probes with a mismatched identity | Add `p_user_id = public.fonix_current_tenant()` guards (or drop the parameter and read the helper) where the operation is tenant-scoped. |
| 5 | LOW | `license_keys_own_select` returns `key_hash` to the owning tenant (keys are 80-bit, so this is not brute-forceable); `device_sessions` own INSERT accepts NULL `expires_at` and any `token_hash` (self-service session, no escalation); `license_requests` direct INSERT bypasses the 3-day cooldown; `fonix_admin_extend_license` returns `ok:true` even when RLS filters the UPDATE to 0 rows. | Tenant probes | Return `key_hint` only; enforce expiry with a `WITH CHECK`; move cooldown into a definer/constraint; check `FOUND` before returning ok. |
| 6 | Info | Intentional and verified: public SELECT on `releases`, `dynamic_updates`, `bundle_files`, `update_settings`, `payment_config` (`using (true)`); ledger and `fonix_neon_events` have no RLS but no runtime grant; `rate_limits` has RLS with no policy. | Catalog | None. |
| 7 | Limitation | One database role serves user and admin requests. `app.is_admin` is a session setting written by the Worker after the `ADMIN_EMAILS` check; any holder of the role credentials can set it, and a fully compromised Worker credential can read all tenants. RLS protects against application scoping bugs, not a compromised runtime credential. | Code + direct probes | Separate admin credential/role, or DB-verified admin identity, is future work. |

**Per-function audit (all 14 functions created by `0005`)**

| Function | Mode | Owner / `search_path` | Dynamic SQL | Caller-controlled input | Authorization | Verdict |
|---|---|---|---|---|---|---|
| `fonix_current_tenant()` | INVOKER | `neondb_owner` / default | no | reads `app.user_id` only | reads own session setting; NULL when blank | OK (PUBLIC by design) |
| `fonix_is_admin()` | INVOKER | `neondb_owner` / default | no | reads `app.is_admin` only | session setting, Worker-controlled | OK as designed; see finding 7 |
| `fonix_touch_device_session(hash)` | DEFINER | owner / `pg_catalog, public` | no | token hash | pre-auth lookup; revoked/expired/rotated filtered; returns only that token's profile | OK |
| `fonix_rotate_device_session(old,new,name)` | DEFINER | owner / pinned | no | old/new hash, device name | old token must be unrevoked/unrotated/unexpired; Worker generates `new`; 5-minute grace; 365-day expiry | OK |
| `fonix_revoke_device_session(hash)` | DEFINER | owner / pinned | no | token hash | idempotent revoke by bearer hash | OK |
| `fonix_log_auth_event(7 args)` | DEFINER | owner / pinned | no | event/ids/email/ip/UA/detail | system audit; identifiers trusted (finding 4) | OK for Worker path |
| `fonix_rate_limit(key,limit,window)` | DEFINER | owner / pinned | no | key, limit, window | key 1–300 chars, limit ≥ 1, window ≥ 1 s; atomic upsert | OK |
| `fonix_rate_limit_cleanup()` | DEFINER | owner / pinned | no | none | deletes only expired buckets | OK |
| `fonix_ingest_app_events(jsonb)` | DEFINER | owner / pinned | no | array of event objects | casts can raise on invalid uuid/timestamptz (fails the request, no injection); unbounded text fields (storage abuse, LOW) | OK, add caps |
| `fonix_ingest_run_events(jsonb)` | DEFINER | owner / pinned | no | array of run objects | same as above; `tools` jsonb stored as sent | OK, add caps |
| `fonix_ingest_onboarding(jsonb)` | DEFINER | owner / pinned | no | array of step objects | same as above | OK, add caps |
| `fonix_submit_feedback(jsonb)` | DEFINER | owner / pinned | no | message/category/email/version/os | anonymous feedback; message unbounded; Worker rate-limits | OK |
| `fonix_submit_feedback(jsonb,uuid)` | DEFINER | owner / pinned | no | same + `p_user_id` | trusts caller tenant id (finding 4) | Needs guard |
| `fonix_activate_license(user,key,device,name)` | DEFINER | owner / pinned | no | user id, key, device id/name | `FOR UPDATE`; revoked/expired/in-use/device checks; upserts entitlement; trusts `p_user_id` (finding 4); NULL user id fails closed on the NOT NULL entitlement | Needs guard |

No definer function uses dynamic SQL, string-concatenated identifiers or `EXECUTE`. All 12 are owned by `neondb_owner` with `search_path=pg_catalog, public`.

**Policy audit.** All 62 policies use `roles = {public}` (RLS applies to every non-owner role; only the runtime role holds table privileges). Per table/command:

| Table | SELECT | INSERT | UPDATE | DELETE |
|---|---|---|---|---|
| `profiles`, `app_data`, `user_characters`, `onboarding` | own + admin | own + admin | own + admin | — |
| `entitlements` | own + admin | own + admin | own + admin | — |
| `device_sessions` | own + admin | own | own | — |
| `license_keys` | own + admin | admin | admin | — |
| `license_requests` | own + admin | own | — | — |
| `feedback` | own | — | admin | — |
| `leads` | admin | own-or-NULL | — | — |
| `admin_audit_log` | admin | admin | — | — |
| `admins`, `app_open_events`, `run_events`, `onboarding_step_events`, `auth_events` | admin | — | — | — |
| `releases`, `dynamic_updates` | public | admin | admin | admin |
| `bundle_files` | public | admin | — | admin |
| `update_settings`, `payment_config` | public | admin | admin | — |
| `rate_limits` | — | — | — | — |

Identity semantics re-verified: no identity → 0 rows on every tenant table; tenant A saw 1 profile and 0 of O's rows; A's cross-tenant INSERT was denied `42501`; A's UPDATE of O's profile affected 0 rows; O's licence was invisible to A; admin identity saw 2 profiles, 3 sessions, 2 entitlements, 2 keys, 5 audit rows; `SET row_security = off` was rejected; after an admin transaction the next request read `app.user_id=''` and `app.is_admin=''` (fail-closed), so identity did not leak through pooling.

**Worker compatibility and route matrix.** Typecheck (`tsc -p worker`) passed, 12/12 unit tests passed, and `astro build` completed 26 pages. `wrangler dev` ran the current Worker against the rehearsal branch as `phase19_runtime` with temporary `.dev.vars` and synthetic bearer sessions; **22/22 checks passed**:

- `GET /api/health`, `/api/config/public`, `/api/releases` → 200.
- `/api/me/profile` GET/PATCH with bearer A → 200 and A's row; forged `userId`/`user_id` in the query string and body ignored; O's bearer saw only O.
- `/api/me/app-data` (GET is correctly 404; POST 200), `/api/leads`, `/api/me/entitlement` (monthly), `/api/license/status` (forged `userId` ignored) → 200.
- Admin `/api/admin/users|overview|audit` with the admin bearer → 200; non-admin bearer → 403; no token → 401.
- Expired and unknown bearer tokens → 401; anonymous telemetry and feedback → 200.

`.dev.vars` was restored byte-for-byte (SHA-256 `2ce1c2db…` before and after), and the temporary sessions, telemetry, lead, feedback and app-data rows were deleted. Profile names/avatars on the rehearsal branch match the baseline.

**Rollback.** The documented SQL rollback was rehearsed on `phase19-rollback` after a full `0005` apply: 22 `ALTER TABLE … DISABLE ROW LEVEL SECURITY`, 62 `DROP POLICY`, and drop of the two helpers; 23 `fonix_*` functions (the 12 definers) remain. Result: policies 0, RLS 0, profiles/sessions/keys/leads/audit unchanged (2/3/2/15/5), ledger still 6 rows. The definer functions are backward compatible with the pre-1.8 Worker, so "disable RLS and drop policies, then redeploy the old Worker" is valid. `reset_from_parent` was **not** re-run in 1.9: the project rejected it with `branches limit exceeded` (the account is at its branch quota); Phase 1.7 already proved branch reset restores the 22-table baseline. Do not reverse the schema under the 1.8 Worker.

**Corrected production sequence (recommended, not executed).** Split `0005` into two migration files before applying it (functions/helpers first, RLS/policies second) and prepare the role SQL; then:

1. Create the runtime role **without** `read_write`, apply the per-table/sequence grants, revoke `PUBLIC` EXECUTE on `fonix_*`, revoke database TEMP from `PUBLIC`, and revoke the role's default privileges; verify with `has_table_privilege` + `pg_default_acl`. No behavior change yet.
2. Apply `0005a` (functions/helpers only). Additive; the live Worker is unaffected.
3. Switch `DATABASE_URL` to the runtime role and deploy the 1.8 Worker. It now sets identity per transaction; with RLS still off, behavior is unchanged but the connection is least-privilege.
4. Apply `0005b` (RLS + policies). Tenant isolation becomes enforced; the Worker is already setting identity, so there is no fail-closed window.
5. Run the direct-DB negatives, the HTTP matrix, admin authorization checks and the rollback block; confirm row counts and ledger.

Applying single-file `0005` to production without steps 1 and 2 would leave the over-privileged role and PUBLIC EXECUTE in place, so **do not** apply it as-is.

**Google sign-in (not verified).** Interactive Google web/desktop sign-in needs the owner: complete `/login` in a browser against the deployed site (callback must set cookies, create/update `profiles`, write `sign_in_success`, and `/api/me/profile` must return 200), then complete `/app-signin` → `/api/auth/app/start` → Google → `/api/auth/app/callback` → `/api/auth/app/exchange` (device token, 365-day session, `device_registered`/`device_token_issued` audit rows). Production OAuth redirect URIs must be added before the production deploy. This audit did not execute it and does not mark it passing.

**Hygiene.** No credential was printed. `.dev.vars` was backed up and restored with a matching SHA-256 (still 338 bytes); the temporary loopback runners, listener, test DSNs and wrangler state were removed. The audit made no commit and no push: the only working-tree changes are this documentation update (`docs/DEPLOYMENT.md`, `roadmap.md`). `phase19_runtime` and the three `phase19-*` branches remain because deleting roles/branches is destructive.

### RLS and tenant isolation (implemented, not yet in production)

Phase 1.8 implemented option 1 from the earlier evaluation: per-request transaction + `SET LOCAL app.user_id` + RLS policies on every user-owned table, with narrowly scoped `SECURITY DEFINER` functions for the operations that must cross tenants. The design, evidence, rollout order and rollback SQL are in "Phase 1.8 tenant-isolation rehearsal" above. It is verified against a disposable branch, not production.

Production still has RLS disabled, 0 policies and the owner role. `neondb_owner` has `bypassRLS`, so policies only take effect after the application connection switches to a non-owner role (`phase18_runtime` on the rehearsal branch; the production equivalent must be created). A restricted role alone is still not tenant isolation; the policies and the transaction-scoped identity are the boundary.

### Production update signing (plan)

Current verified state: `Fonix/config/update-public-key.txt` does not exist, the production Worker has no `UPDATE_SIGNING_KEY`, and `/api/update/pubkey` returns 404. `staged-updater.js` reads that file at module load and `verifySignedPayload` returns null for an empty key, so production updates are fail-closed. There is no legacy production key to preserve; this will be the first production key.

1. Generate a **production-only** Ed25519 pair offline. Never reuse the staging `s1` key. Proposed `UPDATE_KEY_ID=p1`.
2. Write the raw 32-byte public key to `Fonix/config/update-public-key.txt` (commit it) and the PKCS#8 private key to a restricted file without printing it to a terminal or log; the existing `scripts/generate-update-keys.js` prints the private key, so use a hardened one-off or redirect carefully.
3. Store the private key in a secret manager and set it as the Worker secret through wrangler/stdin (the Cloudflare bulk-edit path previously echoed a staging password). Delete the local copy after verification and keep the ACL restricted.
4. Verify: `/api/update/pubkey` returns 200 with `keyId p1` and the committed key; a signed `/api/update/exe` verifies; tampered, expired, wrong-key and missing-key payloads are rejected; a real desktop build accepts a real update and rejects an unsigned one.
5. Rollback: remove the secret (or leave it unset) so `/api/update/pubkey` is 404 again; the desktop then downloads and opens nothing.
6. Rotation caveat: the desktop verifies with one shipped key and does not enforce `keyId`. A rotation requires shipping a new build with the new public key before the server switches. A multi-key keyring is future work.

### Remaining staging verification (not executed)

| Test | Method | Expected |
|---|---|---|
| Interactive Google web sign-in | Owner completes Google in a browser against `/login` | Callback sets cookies; `profiles` row created/updated; `auth_events` has `sign_in_success`; `/api/me/profile` returns 200 |
| Desktop app sign-in | Owner completes `/app-signin` → `/api/auth/app/start` → Google → `/api/auth/app/callback` → `/api/auth/app/exchange` | Device token returned; `device_sessions` row with 365-day expiry; `device_registered` and `device_token_issued` audit rows |
| Profile create/update | First and second sign-in for a fresh account | First creates the profile; second updates `last_sign_in_at` and preserves display name/avatar |
| Database outage | `wrangler dev` with an unreachable `DATABASE_URL` (or a planned staging compute stop) | `/api/health` stays 200; protected routes never return 200; refresh cannot mint; sign-in fails before a token is issued; rate limiting falls back to the in-memory counter; no partial rows |
| Rotation grace window | Rotate a token, call `/api/me/profile` with the old token immediately and after 5 minutes | Accepted within the grace window, 401 afterwards; concurrent refreshes produce one winner |
| Session lifecycle | `last_used_at`, expiry boundary, logout, multiple devices | `last_used_at` advances; expired tokens 401; logout is idempotent and revokes; devices are independent |
| Admin authorization | Unauthenticated, non-admin, cross-site cookie POST, Bearer POST, empty list | 401, 403, 403, allowed, `[]` with `rich: true`; audit rows written |

Interactive Google sign-in is owner-dependent and was not executed. Do not mark any of these rows as passing until the run is observed.

### Production unchanged in this audit

Only `SELECT`/catalog reads were issued to production, plus read-only Neon metadata calls (`list_branches`, `describe_project`, `list_postgres_roles`, `get_neon_auth_config`, `get_auth`, `list_auth_trusted_domains`). Cloudflare calls were `workers_secrets_list`, `workers_deployments_list` and a script-content GET. Production endpoints were only `GET /api/health` and `GET /api/update/pubkey`. Production deployment time and secret names are unchanged, no branch was created or deleted, and no migration, role, secret or Auth setting was modified.

## Owner checklist (manual actions)

Cloudflare:
- [x] Create and deploy the separate staging Worker `fonix-ai-webside-staging` with `preview_urls` disabled.
- [x] Provision staging-only secrets (`DATABASE_URL`, `APP_TICKET_KEY`, `UPDATE_SIGNING_KEY`).
- [ ] Deploy the Phase 1 Worker to production only after the rehearsal and production migrations in the Phase 1.6 sequence above.

Neon:
- [x] Create the dedicated staging project, apply migrations, and verify zero production records in it.
- [x] Create and audit the restricted staging runtime role.
- [ ] Reconcile the production ledger by rehearsing the migrator on a scratch branch, then running it on production. `website/0001` re-runs as a no-op and self-records; `0002`–`0005` then apply. Do not hand-insert ledger rows.
- [ ] Run the post-deploy `expires_at` backfill for tokens minted by the old Worker during the cutover.
- [ ] Create `fonix_prod_runtime` **without** Neon's `read_write` access mode (it grants DML on every table and adds `ALTER DEFAULT PRIVILEGES`), then grant only the table/sequence/function set above, revoke the role's default privileges, and verify with `has_table_privilege` + `pg_default_acl`. The 1.8 policies require this non-owner role; the owner bypasses RLS.
- [ ] Split `0005` into `0005a` (functions/helpers) and `0005b` (RLS/policies) and apply them in the Phase 1.9 order: role/grants first, then `0005a`, then deploy the 1.8 Worker with the runtime `DATABASE_URL`, then `0005b`. Do not apply single-file `0005` as-is.
- [ ] Revoke `TEMP` on the production database from `PUBLIC` and `EXECUTE ON ALL FUNCTIONS IN SCHEMA public FROM PUBLIC` before granting `fonix_*` to the runtime role. `0005` does **not** perform either revoke.
- [ ] Keep the RLS rollout reversible: disable RLS and drop the policies/helpers per the rollback block before redeploying an older Worker. Do not reverse the schema under the 1.8 Worker.
- [ ] Decide the follow-ups from the Phase 1.9 findings: remove the `entitlements` tenant INSERT/UPDATE policies, add `p_user_id = fonix_current_tenant()` guards to the definer functions, and consider a separate admin role/credential.

Google OAuth:
- [x] Add the staging Worker origin to the staging Neon Auth trusted domains.
- [ ] Sign in interactively on staging and confirm the account/profile flow.
- [ ] If using a custom Google client, add the two staging callback URIs listed above.
- [ ] Decide whether to keep `allow_localhost: true` on production Auth; turn it off for production hardening once local flows no longer need it.

Update signing:
- [x] Generate a separate staging Ed25519 pair and store the private key as a staging Worker secret.
- [x] Verify acceptance and rejection against the deployed staging Worker.
- [ ] Generate a production-only Ed25519 pair, commit `Fonix/config/update-public-key.txt`, set `UPDATE_SIGNING_KEY` and `UPDATE_KEY_ID=p1`, and verify the deployed production feed.
- [ ] Build the staging desktop artifact with `STONIC_UPDATE_PUBKEY` from `Fonix/config/update-public-key.staging.txt`.

