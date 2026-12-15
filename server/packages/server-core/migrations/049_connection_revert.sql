-- Accepted Team revisions published by a connection. The previous revision
-- is the version actually replaced by the write, not its submitted base.
-- A zero predecessor proves creation. NULL is unknown for older records.
create table if not exists orka.connection_writes (
  project_id uuid not null references orka.projects on delete cascade,
  resource_id uuid not null,
  revision bigint not null,
  previous_revision bigint,
  author uuid not null,
  kind text not null,
  via_id uuid not null,
  via_parent uuid,
  via_client text,
  primary key(project_id, resource_id, revision),
  check(previous_revision >= 0 and previous_revision < revision)
);
create index if not exists connection_writes_source on orka.connection_writes(project_id, via_id, resource_id, revision desc);
create index if not exists connection_writes_parent on orka.connection_writes(project_id, via_parent, resource_id, revision desc)
  where via_parent is not null;
create index if not exists connection_writes_group on orka.connection_writes(project_id, coalesce(via_parent, via_id));

-- A settled hold, reassigned retry or conflict does not prove which caller
-- authored the resulting project event. Backfill only an initially accepted
-- receipt that agrees with the original sync receipt and published event.
insert into orka.connection_writes(project_id,resource_id,revision,previous_revision,author,kind,via_id,via_parent,via_client)
select i.project_id,i.resource_id,i.result_revision,prior.revision,i.author,i.kind,i.via_id,i.via_parent,i.via_client
from orka.intake i
join orka.receipts r on r.project_id=i.project_id and r.author=i.author and r.id=i.request_id
  and r.request_hash=i.request_hash
join orka.events e on e.project_id=i.project_id and e.revision=i.result_revision
left join lateral (
  select revision from orka.snapshots
  where project_id=i.project_id and resource_id=i.resource_id and revision<i.result_revision
  order by revision desc limit 1
) prior on true
where i.audience='team' and i.via_kind in ('mcp','cli') and i.via_id is not null
  and i.status in ('kept','merged') and i.created_at=i.decided_at
  and r.payload->'event'=e.payload and coalesce(r.payload->>'conflict','false')='false'
  and e.payload->'resource'->>'resourceId'=i.resource_id::text
  and e.payload->'resource'->>'updatedBy'=i.author::text
  and coalesce(e.payload->'resource'->>'deleted','false')='false'
on conflict do nothing;

-- Exact apply retries return their original result without making new revisions.
-- This record holds resource IDs and revisions, not titles or manifest bytes.
create table if not exists orka.connection_revert_receipts (
  project_id uuid not null references orka.projects on delete cascade,
  actor uuid not null,
  id uuid not null,
  request_hash text not null,
  payload jsonb not null,
  created_at timestamptz not null default now(),
  primary key(project_id, actor, id)
);
