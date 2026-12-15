alter table orka.cloud_session_preferences add column if not exists private_mcp_read boolean not null default true;
