-- RECONSTRUCTED, ALREADY APPLIED LIVE (migrations license_keys 20261205063212 + license_expiry_device_binding 20261205073031).
-- DO NOT RUN: it documents what exists. Function bodies are copied from the live database on 2026-12-05.

create table if not exists public.license_keys (
  id uuid primary key default gen_random_uuid(),
  key_hash text not null unique,
  key_hint text not null,
  status text not null default 'unused' check (status in ('unused','active','expired','revoked')),
  plan text not null default 'lifetime',
  note text,
  created_by uuid,
  created_at timestamptz not null default now(),
  user_id uuid references auth.users(id),
  email text,
  device_id text,
  device_name text,
  activated_at timestamptz,
  revoked_at timestamptz,
  bound_device_id text,      -- expiry migration
  duration_days int,         -- expiry migration (null = lifetime)
  expires_at timestamptz,    -- expiry migration
  customer_email text        -- expiry migration
);
create unique index if not exists license_keys_one_active_per_user on public.license_keys (user_id) where status = 'active';
alter table public.license_keys enable row level security;
create policy license_keys_admin_all on public.license_keys for all to authenticated using (public.is_admin()) with check (public.is_admin());

create table if not exists public.license_attempts (
  id bigint generated always as identity primary key,
  user_id uuid not null,
  at timestamptz not null default now()
);
create index if not exists license_attempts_user_at on public.license_attempts (user_id, at);
alter table public.license_attempts enable row level security;  -- no policies on purpose

create or replace function public._license_hash(p_key text) returns text language sql immutable set search_path = '' as $$
  select encode(extensions.digest(upper(regexp_replace(coalesce(p_key,''), '[\s-]', '', 'g')), 'sha256'), 'hex');
$$;

create or replace function public._license_audit(p_action text, p_target uuid, p_before jsonb, p_after jsonb) returns void
language sql security definer set search_path = '' as $$
  insert into public.admin_audit_log(admin_email, admin_user_id, action, target_type, target_id, before_json, after_json)
  select u.email, u.id, p_action, 'license_key', p_target::text, p_before, p_after from auth.users u where u.id = auth.uid();
$$;

create or replace function public.activate_license(p_key text, p_device_id text, p_device_name text default null)
returns jsonb language plpgsql security definer set search_path = '' as $function$
declare
  v_uid uuid := auth.uid();
  v_email text;
  v_row public.license_keys%rowtype;
  v_dev text := nullif(trim(p_device_id), '');
  v_exp timestamptz;
begin
  if v_uid is null then return jsonb_build_object('ok', false, 'code', 'not_signed_in', 'plan', null); end if;
  if v_dev is null or length(v_dev) < 6 or length(v_dev) > 128 then
    return jsonb_build_object('ok', false, 'code', 'bad_device', 'plan', null);
  end if;
  delete from public.license_attempts where at < now() - interval '1 day';
  if (select count(*) from public.license_attempts where user_id = v_uid and at > now() - interval '1 hour') >= 10 then
    return jsonb_build_object('ok', false, 'code', 'too_many_attempts', 'plan', null);
  end if;
  select * into v_row from public.license_keys where key_hash = public._license_hash(p_key) for update;
  if not found then
    insert into public.license_attempts(user_id) values (v_uid);
    return jsonb_build_object('ok', false, 'code', 'invalid_key', 'plan', null);
  end if;
  if v_row.status = 'revoked' then
    return jsonb_build_object('ok', false, 'code', 'revoked', 'plan', v_row.plan);
  end if;
  select email into v_email from auth.users where id = v_uid;
  if v_row.status in ('active', 'expired') then
    if v_row.user_id is distinct from v_uid then
      return jsonb_build_object('ok', false, 'code', 'key_in_use', 'plan', v_row.plan);
    end if;
    if v_row.bound_device_id is not null and v_row.bound_device_id <> v_dev then
      return jsonb_build_object('ok', false, 'code', 'device_mismatch', 'plan', v_row.plan);
    end if;
    if v_row.device_id is not null and v_row.device_id <> v_dev then
      return jsonb_build_object('ok', false, 'code', 'device_mismatch', 'plan', v_row.plan);
    end if;
    if v_row.status = 'expired' or (v_row.expires_at is not null and v_row.expires_at <= now()) then
      return jsonb_build_object('ok', false, 'code', 'expired', 'plan', v_row.plan);
    end if;
    if v_row.device_id is null then
      update public.license_keys set device_id = v_dev, device_name = left(p_device_name, 120) where id = v_row.id;
    end if;
    v_exp := v_row.expires_at;
  else
    if v_row.bound_device_id is not null and v_row.bound_device_id <> v_dev then
      return jsonb_build_object('ok', false, 'code', 'device_mismatch', 'plan', v_row.plan);
    end if;
    update public.license_keys set status = 'expired'
     where user_id = v_uid and status = 'active' and expires_at is not null and expires_at <= now();
    if exists (select 1 from public.license_keys where user_id = v_uid and status = 'active') then
      return jsonb_build_object('ok', false, 'code', 'already_licensed', 'plan', null);
    end if;
    v_exp := case when v_row.duration_days is null then null else now() + v_row.duration_days * interval '1 day' end;
    update public.license_keys
       set status = 'active', user_id = v_uid, email = v_email, device_id = v_dev,
           device_name = left(p_device_name, 120), activated_at = now(), expires_at = v_exp
     where id = v_row.id;
  end if;
  insert into public.entitlements(user_id, plan, status, period_end, updated_at)
  values (v_uid, v_row.plan, 'active', v_exp, now())
  on conflict (user_id) do update set plan = excluded.plan, status = 'active', period_end = excluded.period_end, updated_at = now();
  return jsonb_build_object('ok', true, 'code', 'ok', 'plan', v_row.plan);
end $function$;

create or replace function public.license_status(p_device_id text)
returns jsonb language plpgsql stable security definer set search_path = '' as $function$
declare
  v_row public.license_keys%rowtype;
  v_dev text := nullif(trim(p_device_id), '');
  v_expired boolean;
  v_left int;
begin
  select * into v_row from public.license_keys
   where user_id = auth.uid() and status in ('active', 'expired')
   order by (status = 'active') desc, activated_at desc nulls last limit 1;
  if not found then
    return jsonb_build_object('active', false, 'plan', null, 'device_match', false, 'key_hint', null, 'device_name', null,
      'expires_at', null, 'days_left', null, 'duration_days', null, 'expired', false);
  end if;
  v_expired := v_row.status = 'expired' or (v_row.expires_at is not null and v_row.expires_at <= now());
  v_left := case when v_row.expires_at is null then null
                 else greatest(0, ceil(extract(epoch from (v_row.expires_at - now())) / 86400))::int end;
  return jsonb_build_object(
    'active', not v_expired, 'plan', v_row.plan,
    'device_match', v_row.device_id is not null and v_row.device_id = v_dev,
    'key_hint', v_row.key_hint, 'device_name', v_row.device_name,
    'expires_at', v_row.expires_at, 'days_left', v_left, 'duration_days', v_row.duration_days, 'expired', v_expired);
end $function$;

create or replace function public.entitlement_for_device(p_device_id text default null)
returns jsonb language plpgsql stable security definer set search_path = '' as $function$
declare
  v_uid uuid := auth.uid();
  e public.entitlements%rowtype;
  l jsonb;
  v_plan_ok boolean;
begin
  if v_uid is null then return jsonb_build_object('approved', false, 'status', 'none'); end if;
  select * into e from public.entitlements where user_id = v_uid;
  v_plan_ok := found and e.status in ('active','trialing','lifetime')
               and (e.period_end is null or e.period_end > now() or e.plan = 'lifetime');
  l := public.license_status(coalesce(p_device_id, ''));
  return jsonb_build_object(
    'approved', v_plan_ok and (p_device_id is null or ((l->>'active')::boolean and (l->>'device_match')::boolean)),
    'plan', e.plan, 'status', coalesce(e.status, 'none'), 'period_end', e.period_end,
    'license_active', (l->>'active')::boolean, 'device_match', (l->>'device_match')::boolean, 'key_hint', l->>'key_hint');
end $function$;

create or replace function public.admin_create_license_keys(p_count int default 1, p_plan text default 'lifetime', p_note text default null,
  p_device_id text default null, p_email text default null, p_duration_days int default null)
returns jsonb language plpgsql security definer set search_path = '' as $function$
declare
  alphabet constant text := 'ABCDEFGHJKLMNPQRSTUVWXYZ23456789';
  v_out jsonb := '[]'::jsonb;
  v_raw bytea; v_key text; v_id uuid; i int; j int;
  v_dev text := nullif(trim(p_device_id), '');
  v_mail text := nullif(left(trim(p_email), 320), '');
begin
  if not public.is_admin() then raise exception 'forbidden' using errcode = '42501'; end if;
  if p_count is null or p_count < 1 or p_count > 100 then raise exception 'p_count must be 1..100' using errcode = '22023'; end if;
  if v_dev is not null then
    if p_count <> 1 then raise exception 'a device-bound key must be created one at a time (count = 1)' using errcode = '22023'; end if;
    if v_dev !~ '^[A-Za-z0-9][A-Za-z0-9._:-]{5,127}$' then raise exception 'invalid device id format' using errcode = '22023'; end if;
  end if;
  if p_duration_days is not null and (p_duration_days < 1 or p_duration_days > 3650) then
    raise exception 'p_duration_days must be 1..3650 (or null for lifetime)' using errcode = '22023';
  end if;
  p_plan := coalesce(nullif(trim(p_plan), ''), 'lifetime');
  for i in 1..p_count loop
    v_raw := extensions.gen_random_bytes(16); v_key := '';
    for j in 0..15 loop
      v_key := v_key || substr(alphabet, (get_byte(v_raw, j) & 31) + 1, 1);
    end loop;
    v_key := 'FNX-' || substr(v_key,1,4) || '-' || substr(v_key,5,4) || '-' || substr(v_key,9,4) || '-' || substr(v_key,13,4);
    insert into public.license_keys(key_hash, key_hint, plan, note, created_by, bound_device_id, duration_days, customer_email)
    values (public._license_hash(v_key), right(v_key, 4), p_plan, p_note, auth.uid(), v_dev, p_duration_days, v_mail)
    returning id into v_id;
    perform public._license_audit('license.create', v_id, null, jsonb_build_object(
      'plan', p_plan, 'hint', right(v_key, 4), 'note', p_note, 'bound_device_id', v_dev,
      'duration_days', p_duration_days, 'email', v_mail));
    v_out := v_out || jsonb_build_object('id', v_id, 'key', v_key, 'key_hint', right(v_key, 4),
      'bound_device_id', v_dev, 'duration_days', p_duration_days, 'plan', p_plan);
  end loop;
  return jsonb_build_object('ok', true, 'keys', v_out);
end $function$;

create or replace function public.admin_list_licenses()
returns table(id uuid, key_hint text, status text, expired boolean, plan text, note text, email text, device_name text,
  bound_device_id text, device_id text, duration_days int, expires_at timestamptz, days_left int,
  created_at timestamptz, activated_at timestamptz, revoked_at timestamptz)
language plpgsql stable security definer set search_path = '' as $function$
begin
  if not public.is_admin() then raise exception 'forbidden' using errcode = '42501'; end if;
  return query
    select k.id, k.key_hint,
           case when k.status = 'active' and k.expires_at is not null and k.expires_at <= now() then 'expired' else k.status end,
           (k.status = 'expired' or (k.status = 'active' and k.expires_at is not null and k.expires_at <= now())),
           k.plan, k.note, coalesce(k.email, k.customer_email), k.device_name,
           k.bound_device_id, k.device_id, k.duration_days, k.expires_at,
           case when k.expires_at is null then null
                else greatest(0, ceil(extract(epoch from (k.expires_at - now())) / 86400))::int end,
           k.created_at, k.activated_at, k.revoked_at
      from public.license_keys k order by k.created_at desc;
end $function$;

create or replace function public.admin_revoke_license(p_id uuid)
returns jsonb language plpgsql security definer set search_path = '' as $function$
declare v_row public.license_keys%rowtype;
begin
  if not public.is_admin() then raise exception 'forbidden' using errcode = '42501'; end if;
  select * into v_row from public.license_keys where id = p_id for update;
  if not found then return jsonb_build_object('ok', false, 'code', 'not_found'); end if;
  update public.license_keys set status = 'revoked', revoked_at = now() where id = p_id;
  if v_row.user_id is not null and v_row.status = 'active' then
    update public.entitlements set status = 'canceled', updated_at = now() where user_id = v_row.user_id;
  end if;
  perform public._license_audit('license.revoke', p_id, jsonb_build_object('status', v_row.status, 'email', v_row.email), jsonb_build_object('status', 'revoked'));
  return jsonb_build_object('ok', true, 'code', 'ok');
end $function$;

create or replace function public.admin_reset_license_device(p_id uuid)
returns jsonb language plpgsql security definer set search_path = '' as $function$
declare v_row public.license_keys%rowtype;
begin
  if not public.is_admin() then raise exception 'forbidden' using errcode = '42501'; end if;
  select * into v_row from public.license_keys where id = p_id for update;
  if not found then return jsonb_build_object('ok', false, 'code', 'not_found'); end if;
  update public.license_keys set device_id = null, device_name = null where id = p_id;
  perform public._license_audit('license.reset_device', p_id, jsonb_build_object('device_name', v_row.device_name), jsonb_build_object('device_name', null));
  return jsonb_build_object('ok', true, 'code', 'ok');
end $function$;

create or replace function public.admin_extend_license(p_id uuid, p_days int)
returns jsonb language plpgsql security definer set search_path = '' as $function$
declare v_row public.license_keys%rowtype; v_new timestamptz; v_status text;
begin
  if not public.is_admin() then raise exception 'forbidden' using errcode = '42501'; end if;
  if p_days is null or p_days < 1 or p_days > 3650 then raise exception 'p_days must be 1..3650' using errcode = '22023'; end if;
  select * into v_row from public.license_keys where id = p_id for update;
  if not found then return jsonb_build_object('ok', false, 'code', 'not_found'); end if;
  if v_row.status = 'revoked' then return jsonb_build_object('ok', false, 'code', 'revoked'); end if;
  if v_row.status = 'unused' then
    if v_row.duration_days is null then return jsonb_build_object('ok', false, 'code', 'lifetime'); end if;
    update public.license_keys set duration_days = least(3650, v_row.duration_days + p_days) where id = p_id;
    perform public._license_audit('license.extend', p_id, jsonb_build_object('duration_days', v_row.duration_days),
      jsonb_build_object('duration_days', least(3650, v_row.duration_days + p_days), 'days', p_days));
    return jsonb_build_object('ok', true, 'code', 'ok', 'expires_at', null, 'status', 'unused');
  end if;
  if v_row.expires_at is null then return jsonb_build_object('ok', false, 'code', 'lifetime'); end if;
  v_new := greatest(v_row.expires_at, now()) + p_days * interval '1 day';
  if v_row.user_id is not null and exists (
      select 1 from public.license_keys where user_id = v_row.user_id and status = 'active' and id <> p_id) then
    return jsonb_build_object('ok', false, 'code', 'user_has_other_license');
  end if;
  v_status := 'active';
  update public.license_keys set expires_at = v_new, status = v_status,
         duration_days = coalesce(duration_days, 0) + p_days where id = p_id;
  if v_row.user_id is not null then
    update public.entitlements set status = 'active', period_end = v_new, updated_at = now() where user_id = v_row.user_id;
  end if;
  perform public._license_audit('license.extend', p_id,
    jsonb_build_object('status', v_row.status, 'expires_at', v_row.expires_at),
    jsonb_build_object('status', v_status, 'expires_at', v_new, 'days', p_days));
  return jsonb_build_object('ok', true, 'code', 'ok', 'expires_at', v_new, 'status', v_status);
end $function$;

-- Grants live: activate_license, license_status, entitlement_for_device, admin_* -> authenticated + service_role. _license_* -> service_role only.
