# Fonix Supabase snapshot (project iwtlrnphymficpicjohl)

Read-only snapshot taken 2026-12-05 from the live project (information_schema, pg_policies, pg_proc, advisors). The repo had no `supabase/` folder; `migrations/*reconstructed*` files document what is already live (**do not run them**). Files marked NEW are not applied yet.

## Migration status
Live `list_migrations`: stonic_core_schema, notebook_tables, create_licenses, entitlements, stonic_remote_realtime_policies, admin_foundation, releases, dynamic_updates, telemetry_feedback_admin_access, feedback_uuid_fix, device_bindings, user_characters, privilege_hardening, bootstrap_free_plan, license_keys, **license_expiry_device_binding (20261205073031)**.

**`license_expiry_device_binding` IS applied**: `license_keys.expires_at / duration_days / bound_device_id / customer_email` exist, and `admin_extend_license`, `admin_create_license_keys(p_count,p_plan,p_note,p_device_id,p_email,p_duration_days)`, `admin_list_licenses()` have the expiry/device logic. The Worker's calls match the live signatures.

Not applied (NEW, paste in the SQL editor): `20261205200000_admin_panel_rpcs.sql` (admin_list_users, admin_overview_stats) and optional `20261205200100_security_hardening_recommended.sql`.

## Counts (live)
auth.users 4 (providers: google 3, email 2) | admins 1 (owner) | profiles 3 | entitlements 3 | license_keys 1 (active, 30 days, device-bound) | licenses (legacy) 2 | leads 160 | onboarding 3 | app_data 2 | audit log 4 | payment_config 1 | update_settings 1 | releases 0 | dynamic_updates 0 | feedback 0 | app_open_events 0 | run_events 0 | onboarding_step_events 0 | device_bindings 0 | user_characters 0 | notes/tasks/interview_sessions/user_settings 0. Edge functions: none. Realtime publication supabase_realtime: no tables; private channel `remote-<uid>` via realtime.messages policies.

## Tables (public) and who touches them
| Table | Key columns | Used by |
|---|---|---|
| profiles | id (= auth.users.id), email, display_name, full_name, age, character_id, profession, location, data | app (own row), Worker admin Users |
| entitlements | user_id PK, plan, status, period_end, data | app reads own; `activate_license` writes; Worker admin grants/revokes |
| license_keys | id, key_hash (unique), key_hint, status unused/active/expired/revoked, plan, note, email, customer_email, device_id, bound_device_id, device_name, duration_days, expires_at, activated_at, revoked_at | Only through admin_* RPCs / activate_license. One active key per user (unique partial index) |
| license_attempts | user_id, at | rate limit inside activate_license; RLS on, no policy (INFO advisory, intended) |
| licenses | legacy plaintext keys (2 rows) | legacy `redeem_license`; unused by the new flow |
| payment_config | id 'default', payload jsonb | app + Worker (public config) + admin Plans. **Live payload keys**: `plans[]` (code, name, badge, months, pricePkr, priceUsd), `methods{bank,card,crypto,binance,jazzcash,redotpay,easypaisa}`, `support{email,whatsapp}`, `latest_version`, `release_url`, `app_version`, `update_checked_at`, `success`. The Worker also writes `plan`, `payments`, `supportEmail` (older shape). The new Plans screen writes `plans[]` in the live shape and keeps every other key |
| releases / dynamic_updates / update_settings | see migration | admin Releases/Dynamic, public update feeds |
| admins | email PK, role (owner/admin/release_manager/support), active | is_admin(). SELECT-only for admins (no write policy) |
| admin_audit_log | append-only (no update/delete policy) | every admin write |
| feedback (id uuid), app_open_events, run_events, onboarding_step_events | telemetry | Worker `/api/feedback`, `/api/telemetry/*` via ingest_* RPCs (anon allowed) |
| device_bindings, user_characters | present, no Worker/app use yet | - |
| leads (160), interview_sessions, notes, tasks, app_data, user_settings, onboarding | app data | desktop app |

## RPCs (public)
- `is_admin()` sql stable security definer, search_path public, auth: admins row active + confirmed email. Executable by anon (advisory).
- License (authenticated + service_role): `activate_license(p_key,p_device_id,p_device_name)`, `license_status(p_device_id)`, `entitlement_for_device(p_device_id)`, `admin_create_license_keys`, `admin_list_licenses()`, `admin_revoke_license(uuid)`, `admin_reset_license_device(uuid)`, `admin_extend_license(uuid,int)`, `redeem_license(text)` (legacy). Internals `_license_hash`, `_license_audit` service_role only. All admin_* check `is_admin()` and audit through `_license_audit`.
- Telemetry (anon + authenticated): `ingest_app_events`, `ingest_run_events`, `ingest_onboarding_steps`, `submit_feedback`.
- Devices: `register_device`, `release_device` (authenticated), `device_limit_for` (service_role). `complete_task`, `uncomplete_task`.
- Triggers: `on_auth_user_created -> bootstrap_new_user()` (live version creates profile + entitlement `free/none` + onboarding: new users do NOT get a free lifetime plan any more), `touch_*` updated_at, `releases_sync_payment_config`.

## Storage / Auth
Bucket `app-updates` (public, 50 MiB, zip/js). Policies: admin-only write. Auth: Google + email. 4 users. Extensions in use: pgcrypto, uuid-ossp, supabase_vault, pg_stat_statements.

## Security advisors (2026-12-05)
| Finding | Fix |
|---|---|
| WARN anon can execute SECURITY DEFINER: ingest_* and submit_feedback | **Intended** (public telemetry/feedback). They validate input and cap lengths. Keep. |
| WARN anon can execute `is_admin()` | Harmless (returns false). Optional revoke in `20261205200100_security_hardening_recommended.sql`. |
| WARN authenticated can execute SECURITY DEFINER (activate/admin_*/license_status/etc.) | **Intended**: each admin_* checks is_admin(); user ones use auth.uid(). |
| WARN search_path mutable: touch_updated_at, semver_key, _tz | Pin `search_path = ''` (touch_updated_at in the hardening file; check the other two first). |
| WARN leaked password protection disabled | Dashboard -> Authentication -> Providers -> Email: enable "Prevent use of leaked passwords". |
| INFO license_attempts RLS without policy | Intended; commented in the hardening file. |
| **Own finding**: `payment_config` has policy `public read using (true)`: the anon key can read the whole payload, **including the bank IBAN, JazzCash/Easypaisa numbers, account names** | Only matters if you consider these private. The desktop app reads this table directly, so do not lock it before the app switches to `/api/config/public`. Then drop the policy `payment_config public read`. |
| Own finding: legacy `licenses` table keeps plaintext keys (2 rows) | Delete the rows / table once no longer needed. |

## What the Worker uses
`/api/admin/*` (admin JWT, RLS): profiles, entitlements, releases, dynamic_updates, update_settings, payment_config, feedback, admin_audit_log, admins (read), app_open_events/run_events/onboarding_step_events (read), storage app-updates, RPCs admin_list_licenses / admin_create_license_keys / admin_revoke_license / admin_reset_license_device / admin_extend_license, and (after the NEW migration) admin_list_users / admin_overview_stats. Public: releases, dynamic_updates, update_settings, payment_config, ingest_*, submit_feedback.
