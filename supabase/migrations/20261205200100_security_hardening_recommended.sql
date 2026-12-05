-- NEW, RECOMMENDED (not yet applied). Fixes the Supabase security advisor warnings that are safe to fix.
-- Not touched on purpose: payment_config public read (the desktop app reads it directly; see SCHEMA.md).

alter function public.touch_updated_at() set search_path = '';
-- semver_key and _tz also warn; their bodies were not inspected, so check them before pinning search_path:
-- alter function public.semver_key(text) set search_path = '';
-- alter function public._tz(text) set search_path = '';

-- is_admin() is only used inside RLS policies of role "authenticated"; anonymous callers do not need it.
revoke execute on function public.is_admin() from anon, public;
grant execute on function public.is_admin() to authenticated, service_role;

-- license_attempts has RLS on and no policy on purpose (only the security-definer function touches it). Make it explicit:
comment on table public.license_attempts is 'Rate-limit log for activate_license(). RLS on, no policies: not reachable via the API.';
