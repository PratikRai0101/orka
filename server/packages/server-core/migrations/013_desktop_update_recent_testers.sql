alter table orka.desktop_update_control
  add column if not exists recent_testers text[] not null default '{}'
    check (cardinality(recent_testers) <= 50);

-- Existing audit entries describe changes to the whole list. Seed from the
-- addresses still saved on each release, ranked by its last allowlist edit.
with recent as (
  select tester.email, max(change.revision) as revision
  from orka.desktop_update_releases as release
  cross join lateral unnest(release.allowlist) as tester(email)
  left join lateral (
    select revision from orka.desktop_update_audit
    where version = release.version and action = 'allowlist'
    order by revision desc limit 1
  ) as change on true
  group by tester.email
)
update orka.desktop_update_control
set recent_testers = array(
  select email from recent order by revision desc nulls last, email collate "C" limit 50
)
where singleton and cardinality(recent_testers) = 0;

-- Keep additions atomic with the save, including writes by earlier API slots.
create or replace function orka.remember_desktop_update_testers() returns trigger
language plpgsql as $$
begin
  with added as (
    select distinct email
    from unnest(new.allowlist) as tester(email)
    where not (email = any(old.allowlist))
  )
  update orka.desktop_update_control as control
  set recent_testers = (
    array(select email from added order by email collate "C") ||
    array(
      select saved.email
      from unnest(control.recent_testers) with ordinality as saved(email, position)
      where not exists (select 1 from added where added.email = saved.email)
      order by saved.position
    )
  )[1:50]
  where control.singleton and exists (select 1 from added);
  return new;
end;
$$;

create or replace trigger remember_desktop_update_testers after update of allowlist
on orka.desktop_update_releases for each row execute function orka.remember_desktop_update_testers();
