create table if not exists orka.dashboard_access_control (
  singleton boolean primary key default true check (singleton),
  revision bigint not null default 0 check (revision >= 0)
);
insert into orka.dashboard_access_control default values on conflict (singleton) do nothing;

create table if not exists orka.dashboard_access_grants (
  email text primary key check (octet_length(email) between 3 and 254),
  releases text not null check (releases in ('none', 'view', 'manage')),
  health text not null check (health in ('none', 'view', 'manage')),
  manage text not null check (manage in ('none', 'view', 'manage')),
  check (releases <> 'none' or health <> 'none' or manage <> 'none')
);
