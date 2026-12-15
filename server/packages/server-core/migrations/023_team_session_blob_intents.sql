create table if not exists orka.team_session_blob_intents (
  project_id uuid not null references orka.projects on delete cascade,
  author uuid not null,
  request_id uuid not null,
  device_id uuid not null,
  resource_id uuid not null,
  source_id uuid,
  provider text not null check (provider in ('codex','claude','pi')),
  title text not null,
  hash text not null,
  requires_global_opt_in boolean not null,
  primary key (project_id,author,request_id),
  foreign key (project_id,hash) references orka.blobs(project_id,hash) on delete cascade
);

create index if not exists team_session_blob_intents_hash on orka.team_session_blob_intents(project_id,hash);
