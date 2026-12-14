-- Automatic Only me capture, per account. The switch and the kinds it covers
-- apply on every machine. A client captures nothing until the account has seen
-- the notice, so existing rows can take the defaults: capture_notice_at stays
-- null until a person sees the notice. The constant defaults only change
-- metadata; the check reads the existing rows once.
alter table orka.cloud_session_preferences
  add column if not exists capture_items boolean not null default true,
  add column if not exists capture_kinds text[] not null default '{session,skill,memory}'
    constraint cloud_session_preferences_capture_kinds check (capture_kinds <@ '{session,skill,memory}'::text[]),
  add column if not exists capture_notice_at timestamptz;
