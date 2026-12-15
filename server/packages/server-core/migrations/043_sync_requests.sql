-- A device that runs Orka's sync proves it is running with
-- POST /v2/sync/heartbeat, and a Hosted MCP connection can ask the account's
-- running devices to sync. Only a heartbeat sets heartbeat_at. A thencee
-- device registers through the CLI and never heartbeats. Only thencee
-- registers Linux and Windows devices, so those are marked.
alter table orka.devices
  add column if not exists heartbeat_at timestamptz,
  add column if not exists executor_version text check (char_length(executor_version) <= 64),
  add column if not exists last_run jsonb,
  add column if not exists kind text not null default 'desktop' check (kind in ('desktop','thencee'));
update orka.devices set kind='thencee' where name in ('Linux','Windows');

-- A request lives 10 minutes until its device collects it, and a week in all.
-- connection_id has no foreign key, so a revoked connection keeps its history.
-- A request that is superseded or expires is never collected, and one that
-- its device collected but never reported on times out an hour later.
create table if not exists orka.sync_requests (
  id uuid primary key default gen_random_uuid(),
  user_id uuid not null,
  device_id uuid not null references orka.devices(id) on delete cascade,
  project_ids uuid[] not null,
  full_sync boolean not null default false,
  connection_id uuid,
  created_at timestamptz not null default now(),
  expires_at timestamptz not null,
  collected_at timestamptz,
  completed_at timestamptz,
  outcome text check (outcome in ('synced','failed','expired','superseded','timed_out')),
  detail jsonb
);
create index if not exists sync_requests_open on orka.sync_requests (device_id) where collected_at is null and outcome is null;
create index if not exists sync_requests_collected on orka.sync_requests (collected_at) where collected_at is not null and outcome is null;
create index if not exists sync_requests_device on orka.sync_requests (device_id, created_at desc);
create index if not exists sync_requests_user on orka.sync_requests (user_id, created_at desc);
create index if not exists sync_requests_created on orka.sync_requests (created_at);
