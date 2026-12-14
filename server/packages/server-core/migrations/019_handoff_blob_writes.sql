-- Register a file before its creation transaction writes to disk. Committing
-- that transaction replaces this cleanup record with the active handoff.
create table if not exists orka.handoff_blob_writes (
  id uuid primary key,
  payload_hash text not null check (payload_hash ~ '^[0-9a-f]{64}$'),
  cleanup_after timestamptz not null default (now() + interval '1 minute')
);

create index if not exists handoff_blob_writes_cleanup on orka.handoff_blob_writes (cleanup_after, id);
