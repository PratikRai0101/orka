alter table orka.project_sources
  add column if not exists merged_into_source_id uuid,
  drop constraint if exists project_sources_merge_target,
  drop constraint if exists project_sources_merge_distinct,
  add constraint project_sources_merge_target
    foreign key (project_id, merged_into_source_id) references orka.project_sources(project_id, id),
  add constraint project_sources_merge_distinct
    check (merged_into_source_id is distinct from id);
