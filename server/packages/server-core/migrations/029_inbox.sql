create table if not exists orka.inbox_messages (
  id uuid primary key,
  request_id uuid not null,
  author_id uuid not null,
  project_id uuid references orka.projects on delete cascade,
  title text not null check (char_length(title) between 1 and 160),
  body text not null check (char_length(body) between 1 and 8000),
  created_at timestamptz not null default clock_timestamp(),
  status text not null default 'open' check (status in ('open', 'claimed', 'done')),
  claimed_by uuid,
  revision bigint not null default 1 check (revision > 0),
  unique (author_id, request_id),
  check ((status = 'open') = (claimed_by is null))
);

create index if not exists inbox_private_list on orka.inbox_messages (author_id, created_at desc, id desc)
  where project_id is null;
create index if not exists inbox_project_list on orka.inbox_messages (project_id, created_at desc, id desc)
  where project_id is not null;

create index if not exists inbox_project_claimant on orka.inbox_messages (project_id, claimed_by)
  where status = 'claimed';

create or replace function orka.reopen_inbox_claims_for_removed_member() returns trigger
language plpgsql as $$
begin
  update orka.inbox_messages
  set status = 'open', claimed_by = null, revision = revision + 1
  where project_id = old.project_id and claimed_by = old.user_id and status = 'claimed';
  return null;
end;
$$;

create or replace trigger reopen_inbox_claims_for_removed_member
  after delete on orka.members
  for each row execute function orka.reopen_inbox_claims_for_removed_member();
