-- A receipt for every upload of an item: what the server decided, why, and
-- what sent it. Team pushes, selected sharing, suggestions, Hosted MCP and
-- thencee writes, and Only me saves each record one. A row stays 90 days after
-- its last decision.
--
-- A public receipt ID identifies one upload across projects. Request IDs
-- identify retries within a project and audience. Only me saves get generated
-- request IDs. project_id is null in the personal space. via_id is the device,
-- the Hosted MCP connection or the
-- thencee credential, and via_parent the connection behind a credential.
-- Neither has a foreign key, so a revoked connection keeps its history.
-- notify_device is the Orka app that asked for receipts through its heartbeat.
-- An acknowledgement covers one decision. A new decision replaces its token.
create table if not exists orka.intake (
  author uuid not null,
  id uuid primary key default gen_random_uuid(),
  request_id uuid not null,
  project_id uuid,
  audience text not null check (audience in ('team','personal')),
  resource_id uuid not null,
  kind text not null,
  base_revision bigint not null default 0,
  request_hash text not null,
  via_kind text not null check (via_kind in ('device','mcp','cli')),
  via_id uuid,
  via_parent uuid,
  via_client text,
  status text not null check (status in ('kept','merged','held','dropped','rejected')),
  reason text,
  secret_kind text,
  result_revision bigint,
  review_request uuid,
  notify_device uuid,
  ack_token uuid not null default gen_random_uuid(),
  acknowledged_at timestamptz,
  created_at timestamptz not null default now(),
  decided_at timestamptz not null default now(),
  unique nulls not distinct (author, project_id, audience, request_id)
);
create index if not exists intake_author on orka.intake (author, decided_at desc);
create index if not exists intake_undelivered on orka.intake (notify_device, decided_at)
  where notify_device is not null and acknowledged_at is null;
create index if not exists intake_decided on orka.intake (decided_at);

-- A blob's high-confidence credential scan: null until it is scanned, empty
-- when it holds none, otherwise the kind. Uploads scan blobs of up to 1 MB,
-- the largest file a memory, plan or skill may hold, so a push of one reads
-- the result instead of the file.
alter table orka.blobs add column if not exists secret_kind text;
