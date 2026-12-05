-- RECONSTRUCTED, ALREADY APPLIED LIVE (admin_foundation, releases, dynamic_updates, telemetry_feedback_admin_access, feedback_uuid_fix,
-- device_bindings, user_characters, privilege_hardening, bootstrap_free_plan). DO NOT RUN. Rebuilt from the live catalog on 2026-12-05.

create table public.admins (email text primary key check (email = lower(email) and char_length(email) <= 320),
  role text not null default 'owner' check (role in ('owner','admin','release_manager','support')), active boolean not null default true, created_at timestamptz not null default now());
create or replace function public.is_admin() returns boolean language sql stable security definer set search_path = public, auth as $$
  select exists (select 1 from public.admins a join auth.users u on lower(u.email) = a.email
                 where u.id = auth.uid() and a.active and u.email_confirmed_at is not null);
$$;
create table public.admin_audit_log (id bigint generated always as identity primary key, admin_email text not null, admin_user_id uuid, action text not null,
  target_type text, target_id text, before_json jsonb, after_json jsonb, created_at timestamptz not null default now());
create index admin_audit_log_created_idx on public.admin_audit_log (created_at desc);
-- policies: admins_select_admin (SELECT is_admin()); audit_select_admin (SELECT), audit_insert_admin (INSERT with check is_admin()). No update/delete = append-only.

create table public.releases (id uuid primary key default gen_random_uuid(),
  version text not null check (version ~ '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$'),
  platform text not null default 'win32' check (platform in ('win32','darwin','linux')),
  channel text not null default 'stable' check (channel in ('stable','beta')),
  notes text not null default '' check (char_length(notes) <= 20000),
  download_url text not null check (download_url ~* '^https://' and char_length(download_url) <= 2048),
  release_page_url text check (release_page_url is null or (release_page_url ~* '^https://' and char_length(release_page_url) <= 2048)),
  file_name text check (file_name is null or char_length(file_name) <= 200), size_bytes bigint check (size_bytes is null or size_bytes >= 0),
  sha256 text check (sha256 is null or sha256 ~ '^[0-9a-f]{64}$'), mandatory boolean not null default false,
  min_supported_version text check (min_supported_version is null or min_supported_version ~ '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$'),
  rollout_percent int not null default 100 check (rollout_percent between 0 and 100), published boolean not null default false, published_at timestamptz,
  created_by text, created_at timestamptz not null default now(), updated_at timestamptz not null default now());
create unique index releases_version_platform_channel_key on public.releases (version, platform, channel);
create index releases_pub_idx on public.releases (published, platform, channel);
-- policies: releases_admin_all (ALL is_admin()), releases_public_read (SELECT anon+authenticated where published).
-- trigger releases_sync_payment_config AFTER INSERT/UPDATE/DELETE FOR EACH STATEMENT -> sync_payment_config_from_releases() (security definer; keeps payment_config.payload.latest_version in step).
-- NOTE: the "published_needs_sha" check mentioned by the Worker was not found live in the column checks; the Worker also validates it.

create table public.update_settings (id smallint primary key default 1 check (id = 1), exe_updates_enabled boolean not null default true,
  dynamic_updates_enabled boolean not null default true, message text check (message is null or char_length(message) <= 500), updated_at timestamptz not null default now(), updated_by text);
-- policies: update_settings_public_read (SELECT true), update_settings_admin_write (UPDATE is_admin()).

create table public.dynamic_updates (id uuid primary key default gen_random_uuid(), version text not null, channel text not null default 'stable',
  patch_kind text not null default 'ui-bundle' check (patch_kind in ('ui-bundle','js-patch')), target_min_app text not null, target_max_app text,
  bundle_path text check (bundle_path is null or char_length(bundle_path) <= 300), bundle_url text, sha256 text not null check (sha256 ~ '^[0-9a-f]{64}$'),
  size_bytes bigint, notes text not null default '', rollout_percent int not null default 100, enabled boolean not null default false,
  kill_switch boolean not null default false, published_at timestamptz, created_by text, created_at timestamptz not null default now(), updated_at timestamptz not null default now());
-- (version/channel/target_* have the same semver / channel checks as releases)
create unique index dynamic_updates_version_channel_key on public.dynamic_updates (version, channel);
create index dynamic_updates_idx on public.dynamic_updates (channel, enabled);
-- policies: dynamic_admin_all (ALL is_admin()), dynamic_public_read (SELECT anon+authenticated where published_at is not null).
-- storage: bucket app-updates (public, 50 MiB, zip/js/octet-stream); policies app_updates_admin_{select,insert,update,delete} (bucket_id='app-updates' and is_admin()).

create table public.feedback (id uuid primary key default gen_random_uuid(), user_id uuid references auth.users(id), email text, category text, rating int, message text,
  payload jsonb not null default '{}', created_at timestamptz not null default now(), app_version text check (app_version is null or char_length(app_version) <= 32),
  os text check (os is null or char_length(os) <= 64), status text not null default 'new' check (status in ('new','in_progress','resolved','spam')), admin_notes text);
create index feedback_status_idx on public.feedback (status, created_at desc);
-- policies: "feedback insert own" (INSERT), feedback_admin_all (ALL is_admin()). RPC submit_feedback(p jsonb) returns uuid (security definer, anon+authenticated).

create table public.app_open_events (id uuid primary key, email text, device_id text, app_version text, platform text, os_version text, opened_at timestamptz not null, session_seconds int, received_at timestamptz not null default now());
create table public.run_events (id uuid primary key, email text, device_id text, app_version text, at timestamptz not null, mode text, route text, trigger text, origin text, status text, error_kind text,
  steps int not null default 0, tool_calls int not null default 0, tool_errors int not null default 0, held int not null default 0, refused int not null default 0, duration_ms int not null default 0,
  tools jsonb not null default '[]', received_at timestamptz not null default now());
create table public.onboarding_step_events (id uuid primary key, device text, step text not null check (step ~ '^[a-z_]{1,24}$'), from_step text, from_seconds int, character text, detail text, app_version text, at timestamptz not null, received_at timestamptz not null default now());
create index app_open_events_opened_idx on public.app_open_events (opened_at desc);
create index run_events_at_idx on public.run_events (at desc);
create index onboarding_step_events_at_idx on public.onboarding_step_events (at desc);
-- RLS on, policy *_admin_all (ALL is_admin()) only. Writes go through ingest_app_events / ingest_run_events / ingest_onboarding_steps(p jsonb) returns uuid[] (security definer, anon+authenticated).

create table public.device_bindings (user_id uuid references auth.users(id), machine_id text check (char_length(machine_id) between 8 and 128), label text, platform text, app_version text,
  revoked boolean not null default false, first_seen timestamptz not null default now(), last_seen timestamptz not null default now(), primary key (user_id, machine_id));
create index device_bindings_user_idx on public.device_bindings (user_id, revoked);
-- policies: device_bindings_select_own, device_bindings_admin_all. RPC register_device(...), release_device(text), device_limit_for(uuid) (service_role only). Not used by the Worker.
create table public.user_characters (user_id uuid references auth.users(id), character_id text check (character_id ~ '^(female|male)_[a-z_]{1,30}$'), selected boolean not null default false,
  report jsonb not null default '{}', created_at timestamptz not null default now(), updated_at timestamptz not null default now(), primary key (user_id, character_id));
create unique index user_characters_one_selected on public.user_characters (user_id) where selected;
-- policies: user_characters_own, user_characters_admin_all.
