alter table orka.dashboard_access_grants
  add column if not exists metrics text not null default 'none'
    check (metrics in ('none', 'view')),
  drop constraint if exists dashboard_access_grants_check,
  drop constraint if exists dashboard_access_grants_any_access,
  add constraint dashboard_access_grants_any_access
    check (releases <> 'none' or health <> 'none' or manage <> 'none' or metrics <> 'none');
