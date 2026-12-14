-- The Owner can turn off Only me saving for a project. This comes first: it
-- takes the strongest lock on projects, and the foreign key below a weaker one.
alter table orka.projects
  add column if not exists private_saving boolean not null default true;

-- An Only me item can belong to a project. It stays with its author: a purged
-- project clears the link and leaves the row.
alter table orka.private_cloud_items
  add column if not exists project_id uuid references orka.projects on delete set null;

create index if not exists private_cloud_items_project
  on orka.private_cloud_items (project_id) where project_id is not null;
