create table if not exists orka.cloud_session_preferences (
  owner_id uuid primary key,
  include_tool_calls boolean not null default false
);

create table if not exists orka.private_cloud_items (
  owner_id uuid not null,
  id uuid not null,
  revision bigint not null check (revision > 0),
  updated_at timestamptz not null default clock_timestamp(),
  kind text not null check (kind in ('memory', 'instructions', 'plan', 'skill', 'session')),
  title text,
  encoding text,
  content bytea,
  content_bytes integer,
  content_hash text,
  primary key (owner_id, id),
  check (
    (title is null and encoding is null and content is null and content_bytes is null and content_hash is null)
    or
    (title is not null and encoding is not null and encoding = 'gzip-v1' and content is not null
      and content_bytes is not null and content_bytes between 1 and 32000000
      and content_hash is not null and content_hash ~ '^[0-9a-f]{64}$')
  )
);

create index if not exists private_cloud_items_list on orka.private_cloud_items (owner_id, updated_at desc, id desc) where content is not null;
