alter table orka.inbox_messages
  add column if not exists reply_count bigint not null default 0 check (reply_count >= 0),
  add column if not exists last_reply_at timestamptz;

create table if not exists orka.inbox_replies (
  id uuid primary key,
  message_id uuid not null references orka.inbox_messages on delete cascade,
  request_id uuid not null,
  author_id uuid not null,
  body text not null check (char_length(body) between 1 and 8000),
  created_at timestamptz not null default clock_timestamp(),
  unique (author_id, request_id)
);

create index if not exists inbox_reply_list on orka.inbox_replies (message_id, created_at desc, id desc);
create index if not exists inbox_private_activity
  on orka.inbox_messages (author_id, (coalesce(last_reply_at,created_at)) desc, id desc)
  where project_id is null;
create index if not exists inbox_project_activity
  on orka.inbox_messages (project_id, (coalesce(last_reply_at,created_at)) desc, id desc)
  where project_id is not null;
