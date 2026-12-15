-- A Hosted MCP connection can sign in the thencee CLI. The assistant gets a
-- single-use ticket that the CLI exchanges for a credential lasting 30 days.
-- Only hashes are stored. Both belong to their connection, so deleting the
-- connection deletes them. A replayed ticket names the credential to revoke.
create table if not exists orka.cli_tickets (
    ticket_hash text primary key,
    connection_id uuid not null references orka.hosted_mcp_connections on delete cascade,
    user_id uuid not null,
    write boolean not null,
    label text check (char_length(label) between 1 and 64),
    created_at timestamptz not null default now(),
    expires_at timestamptz not null,
    consumed_at timestamptz,
    credential_id uuid
);

create index if not exists cli_tickets_connection on orka.cli_tickets (connection_id);
create index if not exists cli_tickets_user on orka.cli_tickets (user_id, created_at);
create index if not exists cli_tickets_expiry on orka.cli_tickets (expires_at);

create table if not exists orka.cli_credentials (
    id uuid primary key,
    connection_id uuid not null references orka.hosted_mcp_connections on delete cascade,
    user_id uuid not null,
    token_hash text not null unique,
    write boolean not null,
    label text check (char_length(label) between 1 and 64),
    platform text check (char_length(platform) between 1 and 32),
    created_at timestamptz not null default now(),
    expires_at timestamptz not null,
    last_used_at timestamptz,
    revoked_at timestamptz,
    revoked_reason text
);

create index if not exists cli_credentials_user on orka.cli_credentials (user_id, created_at);
create index if not exists cli_credentials_connection on orka.cli_credentials (connection_id);
create index if not exists cli_credentials_expiry on orka.cli_credentials (expires_at);

-- A thencee device's public name is its platform, which teammates see in
-- presence. Every other name still moves to the owner-only field, as in 011.
create or replace function orka.keep_device_name_private() returns trigger
language plpgsql as $$
begin
  if new.name not in ('Mac', 'Linux', 'Windows') then
    new.private_name := new.name;
    new.name := 'Mac';
  end if;
  return new;
end;
$$;
