# Deployment, environments and recovery

Status: documented procedure. The staging deployment and the restore drill have **not** been executed in this repository yet; do not treat them as verified until they are.

## Environments

| Environment | Worker | Database | Secrets |
|---|---|---|---|
| Local | `wrangler dev` from `Fonix Ai Webside/` | root `.env` (usually a disposable Neon branch) | `.dev.vars` (git-ignored) or `wrangler secret` for remote |
| Staging | `wrangler deploy --env staging` (needs an `env.staging` block in `wrangler.jsonc`) | a dedicated Neon **branch**, not production | separate `wrangler secret put --env staging` values |
| Production | `wrangler deploy` | the production Neon branch | `wrangler secret put` values; never in the repo |

The desktop app reads its API base from `STONIC_API_BASE` (`Fonix/services/local-api.js`) and its database settings from the root `.env` for development only - `.env` is not packaged.

Required Worker secrets: `DATABASE_URL`, `APP_TICKET_KEY`, `UPDATE_SIGNING_KEY`, `NEON_AUTH_BASE_URL` (var), `ADMIN_EMAILS` (var). `SUPABASE_URL` / `SUPABASE_PUBLISHABLE_KEY` remain only while the Supabase storage/admin paths are still used.

## Database migrations

```
npm run neon:migrate
```

Applies `Fonix/services/neon/migrations/*.sql` and `Fonix Ai Webside/neon/migrations/*.sql` in filename order, tracked in `_fonix_neon_migrations`. Always run it against a disposable branch first, then the target branch. Migrations are additive (`IF NOT EXISTS` / `CREATE OR REPLACE`); take a branch snapshot before any migration that rewrites data.

## Signed updates

The desktop accepts update metadata only when it verifies against a public key shipped with the app (`Fonix/services/update-verify.js`). Provision it once:

1. `node scripts/generate-update-keys.js` — writes `Fonix/config/update-public-key.txt` (commit it) and prints the PKCS#8 private key once.
2. `cd "Fonix Ai Webside" && npx wrangler secret put UPDATE_SIGNING_KEY` and paste the private key. Keep `UPDATE_KEY_ID` in `wrangler.jsonc` in sync (default `k1`).
3. Deploy, then compare `GET /api/update/pubkey` with the committed public key: they must match.
4. Publish a release through the admin panel and check `/api/update/exe?current=<old>&platform=win32` returns a `signed` block whose payload verifies against the shipped key (`Fonix/services/update-verify.test.js` covers the verification itself).
5. Negative check: tamper with the payload in a test client and confirm the desktop treats it as "no update".

Without a provisioned key the desktop accepts no update at all (fail closed). The staging steps above are **not executed yet** in this repository.

## Backup and restore

Neon branches are copy-on-write and the project keeps a restore window. A branch or a point-in-time branch is the backup primitive:

1. **Before risky work:** create a branch from the target branch (Neon console/CLI/MCP) or take a snapshot. Record its id.
2. **Restore:** create a new branch at the desired timestamp/LSN from the backup, then verify it:
   - apply migrations: `DATABASE_URL=<branch> npm run neon:migrate` (expect "skip" for everything already applied);
   - run the read-only-ish isolation probes: `FONIX_DB_TEST=1 DATABASE_URL_UNPOOLED=<branch> node scripts/neon-isolation-check.js` (all probes roll back);
   - spot-check `select count(*)` on `profiles`, `license_keys`, `device_sessions` against expectations.
3. **Promote:** point the Worker's `DATABASE_URL` secret at the restored branch only after verification, then redeploy. Keep the old branch until the new one has served traffic.

Never point a restore drill at the production branch. The drill has not been run yet; the steps above are the required procedure.

## Owner checklist (manual actions)

Cloudflare:
- [ ] Create the staging Worker environment (`env.staging` in `wrangler.jsonc`, distinct name).
- [ ] Set staging secrets with `wrangler secret put --env staging` (never production values).
- [ ] Deploy staging, then production only after the staging checks pass.

Neon:
- [ ] Create a staging branch and note its id (the project role password is shared across branches - use a dedicated role if credentials must be truly separate).
- [ ] Put the staging pooled/direct URLs in the staging Worker secrets; never in the repo.
- [ ] Run `npm run neon:migrate` against staging, then `FONIX_DB_TEST=1 node scripts/neon-isolation-check.js`.
- [ ] Enable/configure Neon Auth for the staging origin and set `NEON_AUTH_BASE_URL`.

Google OAuth:
- [ ] Add the staging and production Worker origins as authorised redirect URIs.
- [ ] Verify Google sign-in on staging before enabling app sign-in.

Update signing:
- [ ] `node scripts/generate-update-keys.js`, commit the public key, store the private key as `UPDATE_SIGNING_KEY` on the Worker.
- [ ] Publish a release and verify `/api/update/pubkey` matches the shipped key and a signed `/api/update/exe` response verifies.
