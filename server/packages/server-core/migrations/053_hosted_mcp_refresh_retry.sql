alter table orka.hosted_mcp_connections
  add column if not exists refresh_retry_key bytea,
  add column if not exists refresh_retry_until timestamptz;
