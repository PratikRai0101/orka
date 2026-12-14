create table if not exists orka.agent_seats (
  id uuid primary key,
  project_id uuid not null references orka.projects(id) on delete cascade,
  sponsor_id uuid not null,
  creation_request uuid not null,
  request_hash text not null,
  name text not null check (length(name) between 1 and 100),
  created_at timestamptz not null default clock_timestamp(),
  revoked_at timestamptz,
  check (id <> sponsor_id),
  unique (project_id, sponsor_id, creation_request)
);

create table if not exists orka.agent_seat_keys (
  id uuid primary key,
  seat_id uuid not null references orka.agent_seats(id) on delete cascade,
  issued_by uuid not null,
  issuance_request uuid not null,
  key_hash text not null unique,
  resource_uri text not null,
  write_granted boolean not null,
  created_at timestamptz not null default clock_timestamp(),
  revoked_at timestamptz,
  unique (seat_id, issued_by, issuance_request)
);

-- Removing an agent from the team revokes the seat. Removing its sponsor
-- or demoting that sponsor permanently retires their seats and memberships.
create or replace function orka.retire_agent_memberships() returns trigger language plpgsql as $$
begin
  if tg_op = 'DELETE' then
    update orka.agent_seats set revoked_at=clock_timestamp()
    where project_id=old.project_id and id=old.user_id and revoked_at is null;
  end if;
  if old.role in ('owner','admin') then
    if tg_op = 'UPDATE' and new.role in ('owner','admin') then
      return null;
    end if;
    with retired as (
      update orka.agent_seats set revoked_at=clock_timestamp()
      where project_id=old.project_id and sponsor_id=old.user_id and revoked_at is null
      returning id
    )
    delete from orka.members m using retired
    where m.project_id=old.project_id and m.user_id=retired.id;
  end if;
  return null;
end
$$;

create or replace trigger retire_agent_memberships
after delete or update of role on orka.members
for each row execute function orka.retire_agent_memberships();

create or replace function orka.revoke_retired_agent_keys() returns trigger language plpgsql as $$
begin
  update orka.agent_seat_keys set revoked_at=new.revoked_at
  where seat_id=new.id and revoked_at is null;
  return null;
end
$$;

create or replace trigger revoke_retired_agent_keys
after update of revoked_at on orka.agent_seats
for each row when (old.revoked_at is null and new.revoked_at is not null)
execute function orka.revoke_retired_agent_keys();
