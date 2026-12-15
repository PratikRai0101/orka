create table if not exists orka.hosted_mcp_project_access (
    project_id uuid primary key references orka.projects on delete cascade,
    enabled boolean not null,
    changed_at timestamptz not null
);

alter table orka.hosted_mcp_authorizations add column if not exists consented_at timestamptz;
alter table orka.hosted_mcp_connections add column if not exists consented_at timestamptz;
