alter table orka.inbox_messages
  add column if not exists assigned_agent_id uuid,
  add column if not exists assigned_agent_name text,
  drop constraint if exists inbox_messages_assigned_agent_check,
  add constraint inbox_messages_assigned_agent_check check (
    (assigned_agent_id is null) = (assigned_agent_name is null)
    and (assigned_agent_id is null or (status <> 'open' and length(assigned_agent_name) > 0))
  );

create index if not exists inbox_agent_assignments on orka.inbox_messages (assigned_agent_id)
  where assigned_agent_id is not null;

-- Membership removal and earlier API versions can reopen claims directly.
create or replace function orka.clear_reopened_inbox_assignment() returns trigger
language plpgsql as $$
begin
  if new.status = 'open' then
    new.assigned_agent_id := null;
    new.assigned_agent_name := null;
  end if;
  return new;
end;
$$;

create or replace trigger clear_reopened_inbox_assignment
  before update of status on orka.inbox_messages
  for each row execute function orka.clear_reopened_inbox_assignment();
