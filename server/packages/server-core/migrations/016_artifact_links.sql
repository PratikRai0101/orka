create table if not exists orka.artifact_links(
  project_id uuid not null,
  resource_id uuid not null,
  revision bigint not null check(revision > 0),
  publisher uuid not null,
  link_version uuid not null,
  token_hash text not null unique check(token_hash ~ '^[0-9a-f]{64}$'),
  primary key(project_id,resource_id),
  foreign key(project_id,resource_id) references orka.resources on delete cascade,
  foreign key(project_id,publisher) references orka.members on delete cascade
);

create index if not exists artifact_links_publisher on orka.artifact_links(project_id,publisher);
