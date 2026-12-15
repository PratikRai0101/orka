create table if not exists orka.handoffs (
  id uuid primary key,
  created_by uuid not null,
  request_id uuid not null,
  token_hash text not null unique check (token_hash ~ '^[0-9a-f]{64}$'),
  title text not null,
  source text not null check (source in ('claude', 'codex', 'pi')),
  include_tool_calls boolean not null default false,
  memory_count integer not null check (memory_count >= 0),
  message_count integer not null check (message_count >= 0),
  tool_call_count integer not null check (tool_call_count >= 0),
  payload_hash text not null check (payload_hash ~ '^[0-9a-f]{64}$'),
  payload_bytes integer not null check (payload_bytes > 0),
  created_at timestamptz not null default now(),
  expires_at timestamptz not null,
  revoked_at timestamptz,
  blobs_cleaned_at timestamptz,
  unique (created_by, request_id)
);

create index if not exists handoffs_creator_recent on orka.handoffs (created_by, created_at desc);
create index if not exists handoffs_pending_cleanup on orka.handoffs (expires_at, id) where blobs_cleaned_at is null;
