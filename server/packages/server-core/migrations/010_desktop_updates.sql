create table if not exists orka.desktop_update_releases (
  version text primary key,
  staged_revision bigint unique not null,
  notes text not null,
  sha256 text not null,
  manifest jsonb not null,
  status text not null check (status in ('draft', 'early', 'paused', 'public')),
  allowlist text[] not null default '{}',
  check (status <> 'early' or cardinality(allowlist) > 0)
);

create table if not exists orka.desktop_update_control (
  singleton boolean primary key default true check (singleton),
  revision bigint not null default 0,
  current_version text references orka.desktop_update_releases(version)
);
insert into orka.desktop_update_control default values on conflict (singleton) do nothing;

create table if not exists orka.desktop_update_audit (
  revision bigint primary key,
  version text not null references orka.desktop_update_releases(version),
  action text not null check (action in ('stage', 'early', 'allowlist', 'pause', 'public')),
  actor_id uuid not null,
  at timestamptz not null default clock_timestamp()
);

create index if not exists desktop_update_public_release
  on orka.desktop_update_releases (staged_revision desc) where status = 'public';
