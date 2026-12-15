-- The managed ledger cannot add earlier versions after 040 is recorded.
-- Fail before touching handoffs if this build is deployed ahead of its dependencies.
do $$
begin
  if (select count(*) from orka.schema_migrations where name in (
    '038_snapshot_source_checks.sql', '039_private_item_projects.sql'
  )) <> 2 then
    raise exception 'Project handoffs require migrations 038 and 039 before 040';
  end if;
end $$;

-- Keep project IDs on audit rows after a project is purged. The active
-- project/membership check will keep those rows unavailable, and the
-- existing handoff expiry worker remains responsible for blob cleanup.
alter table orka.handoffs add column if not exists project_id uuid;

create index if not exists handoffs_project_recent
  on orka.handoffs (project_id, created_at desc, id) where revoked_at is null and project_id is not null;
