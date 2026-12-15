create table if not exists orka.desktop_update_publications (
  version text primary key references orka.desktop_update_releases(version),
  state text not null default 'queued' check (state in ('queued', 'dispatching', 'publishing', 'failed', 'live')),
  attempt text,
  started_at timestamptz,
  run_id bigint check (run_id > 0),
  completed_at timestamptz,
  check ((attempt is null) = (started_at is null))
);

create table if not exists orka.desktop_update_public_feed (
  key_sha256 text primary key,
  sequence bigint not null check (sequence > 0),
  policy_sha256 text not null,
  version text,
  sha256 text,
  expires_at timestamptz not null,
  observed_at timestamptz not null,
  check ((version is null) = (sha256 is null))
);

alter table orka.desktop_update_audit
  alter column actor_id drop not null,
  drop constraint desktop_update_audit_action_check,
  drop constraint if exists desktop_update_audit_actor_check,
  add constraint desktop_update_audit_action_check
    check (action in ('stage', 'early', 'allowlist', 'pause', 'public', 'activate-draft', 'retry')),
  add constraint desktop_update_audit_actor_check
    check (actor_id is not null or action = 'stage');
