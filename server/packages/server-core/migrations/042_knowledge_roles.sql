-- A project converts to knowledge roles when its Owner confirms the preview.
-- Until then the earlier rules apply. This comes first: it takes the
-- strongest lock on projects, and the foreign key below a weaker one.
alter table orka.projects
  add column if not exists knowledge_roles boolean not null default false;

-- A contributor publishes to the team and a consumer only reads. An invite
-- carries the role its seat gets on joining.
alter table orka.members
  add column if not exists knowledge_role text check (knowledge_role in ('contributor','consumer'));
alter table orka.invites
  add column if not exists knowledge_role text check (knowledge_role in ('contributor','consumer'));

-- Each conversion keeps the rules it replaced and the roles it set.
create table if not exists orka.knowledge_role_conversions (
  project_id uuid primary key references orka.projects on delete cascade,
  author uuid not null,
  created_at timestamptz not null default now(),
  previous jsonb not null,
  roles jsonb not null
);
