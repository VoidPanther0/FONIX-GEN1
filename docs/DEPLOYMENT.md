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

## Backup and restore

Neon branches are copy-on-write and the project keeps a restore window. A branch or a point-in-time branch is the backup primitive:

1. **Before risky work:** create a branch from the target branch (Neon console/CLI/MCP) or take a snapshot. Record its id.
2. **Restore:** create a new branch at the desired timestamp/LSN from the backup, then verify it:
   - apply migrations: `DATABASE_URL=<branch> npm run neon:migrate` (expect "skip" for everything already applied);
   - run the read-only-ish isolation probes: `FONIX_DB_TEST=1 DATABASE_URL_UNPOOLED=<branch> node scripts/neon-isolation-check.js` (all probes roll back);
   - spot-check `select count(*)` on `profiles`, `license_keys`, `device_sessions` against expectations.
3. **Promote:** point the Worker's `DATABASE_URL` secret at the restored branch only after verification, then redeploy. Keep the old branch until the new one has served traffic.

Never point a restore drill at the production branch. The drill has not been run yet; the steps above are the required procedure.
