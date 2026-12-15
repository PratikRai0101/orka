alter table orka.hosted_mcp_authorizations
    add column if not exists write_requested boolean not null default false;

alter table orka.hosted_mcp_connections
    add column if not exists write_granted boolean not null default false,
    add column if not exists write_access_hash text
        constraint hosted_mcp_access_write_requires_grant check (write_access_hash is null or write_granted);
