create table if not exists orka.deleted_resources (
  project_id uuid not null,
  resource_id uuid not null,
  snapshot jsonb not null,
  hashes text[] not null,
  deleted_at timestamptz not null,
  purge_after timestamptz not null,
  primary key (project_id, resource_id),
  foreign key (project_id, resource_id) references orka.resources on delete cascade
);

create index if not exists deleted_resources_expiry on orka.deleted_resources (purge_after, project_id, resource_id);
create index if not exists deleted_resources_hashes on orka.deleted_resources using gin(hashes);

-- Keep a content-free sync marker after erasure. It reserves the ID against
-- delayed publication and lets older clients remove their cached copy.
alter table orka.resources add column if not exists erased_from_revision bigint;
alter table orka.blob_file_cleanup add column if not exists erased_resource_id uuid;

-- A draining older API slot still runs its session collector. Protect its
-- deletes at the database boundary until all slots know about these roots.
create or replace function orka.guard_resource_retention_blob() returns trigger language plpgsql as $$
begin
  if exists(select 1 from orka.projects where id=old.project_id)
     and exists(select 1 from orka.deleted_resources where project_id=old.project_id and hashes @> array[old.hash]) then
    raise exception 'blob belongs to a retained resource' using errcode='foreign_key_violation';
  end if;
  return old;
end;
$$;

create or replace trigger guard_resource_retention_blob before delete on orka.blobs
for each row execute function orka.guard_resource_retention_blob();
