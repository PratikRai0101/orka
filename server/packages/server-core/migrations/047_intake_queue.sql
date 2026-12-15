-- A queued upload shares the same receipt throughout its lifecycle. The
-- manifest is discarded when the worker records its decision.
alter table orka.intake
  drop constraint if exists intake_status_check,
  drop constraint if exists intake_queued_work,
  add constraint intake_status_check check (status in ('queued','kept','merged','held','dropped','rejected')),
  add column if not exists attempts integer not null default 0 check (attempts >= 0),
  add column if not exists next_attempt_at timestamptz,
  add column if not exists input jsonb,
  add column if not exists protocol smallint,
  add constraint intake_queued_work check (
    (status = 'queued' and audience = 'team' and project_id is not null and via_kind = 'device' and via_id is not null
      and input is not null and protocol is not null and next_attempt_at is not null)
    or (status <> 'queued' and input is null and next_attempt_at is null)
  );

create index if not exists intake_queue_ready on orka.intake (next_attempt_at, created_at, id) where status = 'queued';
create index if not exists intake_queue_project on orka.intake (project_id, created_at, id) where status = 'queued';
