-- NEW (not yet applied). Paste into the Supabase SQL editor. Idempotent.
-- Adds the read-only RPCs the Fonix admin panel uses for Overview and Users.
-- Every function: security definer, search_path = '', is_admin() check inside, execute for authenticated only.

create or replace function public.admin_list_users(p_q text default null, p_limit int default 50, p_offset int default 0)
returns table(
  id uuid, email text, display_name text, created_at timestamptz, last_sign_in_at timestamptz, provider text,
  plan text, status text, period_end timestamptz,
  license_id uuid, license_hint text, license_status text, license_expires_at timestamptz, license_days_left int,
  bound_device_id text, device_name text,
  last_open_at timestamptz, last_device_id text, last_app_version text
)
language plpgsql stable security definer set search_path = ''
as $$
begin
  if not public.is_admin() then raise exception 'forbidden' using errcode = '42501'; end if;
  return query
    select u.id, u.email::text, p.display_name, u.created_at, u.last_sign_in_at,
           coalesce(u.raw_app_meta_data->>'provider', 'email'),
           e.plan, e.status, e.period_end,
           k.id, k.key_hint,
           case when k.status = 'active' and k.expires_at is not null and k.expires_at <= now() then 'expired' else k.status end,
           k.expires_at,
           case when k.expires_at is null then null else greatest(0, ceil(extract(epoch from (k.expires_at - now())) / 86400))::int end,
           k.bound_device_id, k.device_name,
           o.opened_at, o.device_id, o.app_version
      from auth.users u
      left join public.profiles p on p.id = u.id
      left join public.entitlements e on e.user_id = u.id
      left join lateral (select * from public.license_keys lk where lk.user_id = u.id and lk.status in ('active','expired')
                          order by (lk.status = 'active') desc, lk.activated_at desc nulls last limit 1) k on true
      left join lateral (select ev.opened_at, ev.device_id, ev.app_version from public.app_open_events ev
                          where lower(ev.email) = lower(u.email) order by ev.opened_at desc limit 1) o on true
     where p_q is null or p_q = '' or u.email ilike '%' || replace(replace(left(p_q, 100), '%', ''), '_', '\_') || '%'
     order by u.created_at desc
     limit least(greatest(p_limit, 1), 200) offset greatest(p_offset, 0);
end $$;

create or replace function public.admin_overview_stats()
returns jsonb
language plpgsql stable security definer set search_path = ''
as $$
declare r jsonb;
begin
  if not public.is_admin() then raise exception 'forbidden' using errcode = '42501'; end if;
  select jsonb_build_object(
    'users_total', (select count(*) from auth.users),
    'new_users_7d', (select count(*) from auth.users where created_at > now() - interval '7 days'),
    'licenses_unused', (select count(*) from public.license_keys where status = 'unused'),
    'licenses_active', (select count(*) from public.license_keys where status = 'active' and (expires_at is null or expires_at > now())),
    'licenses_expiring_7d', (select count(*) from public.license_keys where status = 'active' and expires_at > now() and expires_at <= now() + interval '7 days'),
    'licenses_expired', (select count(*) from public.license_keys where status = 'expired' or (status = 'active' and expires_at <= now())),
    'licenses_revoked', (select count(*) from public.license_keys where status = 'revoked'),
    'signups_by_day', coalesce((select jsonb_agg(jsonb_build_object('day', d::date, 'n', coalesce(c.n, 0)) order by d)
        from generate_series(current_date - 29, current_date, interval '1 day') d
        left join (select created_at::date day, count(*) n from auth.users group by 1) c on c.day = d::date), '[]'::jsonb),
    'activations_by_day', coalesce((select jsonb_agg(jsonb_build_object('day', d::date, 'n', coalesce(c.n, 0)) order by d)
        from generate_series(current_date - 29, current_date, interval '1 day') d
        left join (select activated_at::date day, count(*) n from public.license_keys where activated_at is not null group by 1) c on c.day = d::date), '[]'::jsonb)
  ) into r;
  return r;
end $$;

revoke all on function public.admin_list_users(text, int, int) from public, anon;
revoke all on function public.admin_overview_stats() from public, anon;
grant execute on function public.admin_list_users(text, int, int) to authenticated;
grant execute on function public.admin_overview_stats() to authenticated;
