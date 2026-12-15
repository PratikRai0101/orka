-- Older sync readers select devices.name directly for shared session presence.
-- Keep that column generic even while older API processes are still writing.
alter table orka.devices add column if not exists private_name text;
update orka.devices set private_name=name, name='Mac' where name <> 'Mac';

create or replace function orka.keep_device_name_private() returns trigger
language plpgsql as $$
begin
  if new.name <> 'Mac' then
    new.private_name := new.name;
    new.name := 'Mac';
  end if;
  return new;
end;
$$;

create or replace trigger keep_device_name_private before insert or update of name
on orka.devices for each row execute function orka.keep_device_name_private();
