create table if not exists orka.hosted_mcp_clients (
    id uuid primary key,
    registration_hash text not null unique,
    name text not null,
    redirect_uris text[] not null,
    created_at timestamptz not null default now(),
    last_registered_at timestamptz not null default now()
);

create table if not exists orka.hosted_mcp_authorizations (
    transaction_hash text primary key,
    code_hash text unique,
    client_id uuid not null references orka.hosted_mcp_clients on delete cascade,
    redirect_uri text not null,
    challenge text not null,
    state text not null,
    user_id uuid,
    project_ids uuid[],
    data_types text[],
    personal_cloud boolean,
    expires_at timestamptz not null
);

create index if not exists hosted_mcp_authorizations_expiry on orka.hosted_mcp_authorizations (expires_at);
create index if not exists hosted_mcp_authorizations_client on orka.hosted_mcp_authorizations (client_id, expires_at);

create table if not exists orka.hosted_mcp_connections (
    id uuid primary key,
    user_id uuid not null,
    client_id uuid not null references orka.hosted_mcp_clients,
    redirect_uri text not null,
    project_ids uuid[] not null,
    data_types text[] not null,
    personal_cloud boolean not null,
    access_hash text not null unique,
    refresh_hash text not null unique,
    access_expires_at timestamptz not null,
    expires_at timestamptz not null,
    created_at timestamptz not null default now(),
    last_used_at timestamptz,
    revoked_at timestamptz
);
create index if not exists hosted_mcp_connections_user on orka.hosted_mcp_connections (user_id, created_at desc);

create index if not exists hosted_mcp_connections_client on orka.hosted_mcp_connections (client_id);
create index if not exists hosted_mcp_connections_expiry on orka.hosted_mcp_connections (expires_at);

create table if not exists orka.hosted_mcp_refresh_history (
    refresh_hash text primary key,
    connection_id uuid not null references orka.hosted_mcp_connections on delete cascade
);
create index if not exists hosted_mcp_refresh_connection on orka.hosted_mcp_refresh_history (connection_id);
