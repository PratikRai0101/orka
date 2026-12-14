-- PostgreSQL's fast default marks existing profiles without rewriting their rows.
-- New profiles inserted by either API slot start unclaimed.
alter table orka.env_profiles add column if not exists welcome_email_sent_at timestamptz default now();
alter table orka.env_profiles alter column welcome_email_sent_at drop default;

-- GoTrue can issue a session before the account has an Orka profile.
create table if not exists orka.welcome_email_rollout (
  singleton boolean primary key default true check (singleton),
  started_at timestamptz not null default clock_timestamp()
);
insert into orka.welcome_email_rollout default values on conflict (singleton) do nothing;
