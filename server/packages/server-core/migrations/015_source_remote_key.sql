-- A source can be pinned to one Git repository by the hashed remote of the
-- first folder connected to it. Older desktops never send it, so it stays null.
alter table orka.project_sources
  add column if not exists remote_key text
    check (remote_key is null or remote_key ~ '^[0-9a-f]{64}$');
