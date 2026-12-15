-- Older binaries continue writing NULL for grants bound to the original API endpoint.
alter table orka.hosted_mcp_authorizations add column if not exists resource_uri text;
alter table orka.hosted_mcp_connections add column if not exists resource_uri text;
