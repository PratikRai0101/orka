create table if not exists orka.feedback (
  id uuid primary key,
  project_id uuid not null references orka.projects on delete cascade,
  user_id uuid not null,
  client text not null check (char_length(client) between 1 and 100),
  text text not null check (char_length(text) between 1 and 8000),
  context text check (char_length(context) between 1 and 2000),
  created_at timestamptz not null default clock_timestamp()
);

create index if not exists feedback_project_list
  on orka.feedback (project_id, created_at desc, id desc);
